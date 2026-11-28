//! 自动浇花固件 v0.4「深度睡眠薄荷版」（esp-idf-svc / std 版）
//!
//! 接线（与 v0.1 一致）：
//!   - 土壤湿度传感器 AOUT → GPIO33（ADC1_CH5，11dB 衰减，12 位）
//!   - 水位开关（浮子开关） → GPIO25（内部上拉；高=正常，低=缺水）
//!   - 泵/继电器控制       → GPIO26（高=开泵，上电默认关）
//!   - OLED SSD1306        → SDA=GPIO21 / SCL=GPIO22（可选）
//!   - 电池电压监测         → GPIO39（VN 脚）：BAT+ 经 100k/100k 分压接入，
//!                          读数×2 即电池电压；未接线时显示为空
//!
//! 联网功能（WiFi 凭据经编译环境变量注入，未设置则纯串口模式）：
//!   WIFI_SSID / WIFI_PASS   WiFi 名称与密码（2.4G）
//!   WEATHER_LAT / WEATHER_LON  天气查询坐标（默认北京）
//!
//! 设备网页：浏览器访问设备 IP——状态页 /、JSON API /api/status、
//! OTA 触发 /update?url=http://.../watering-firmware.bin
//!
//! 深度睡眠主流程（电池长续航核心，薄荷怕涝调优）：
//!   醒着 45s 窗口内完成：初始化 → WiFi/NTP 对时 → 天气拉取一次 →
//!   网页/串口控制台可用 → 控制器循环（含分段浇水）；窗口结束时若泵
//!   正在浇水则推迟到本轮浇完，然后 GPIO26 拉低、深度睡眠 30 分钟。
//!   每日浇水计数持久化在 NVS，深度睡眠重启不丢；时间统一用 NTP 校准
//!   后的绝对时间（Unix epoch），跨睡眠唤醒的日界/间隔判断仍有效。

mod display;
mod ota_update;
mod web;
mod weather;
mod wifi;

use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use esp_idf_svc::hal::adc::attenuation::adc_atten_t_ADC_ATTEN_DB_11;
use esp_idf_svc::hal::adc::oneshot::config::{AdcChannelConfig, Calibration};
use esp_idf_svc::hal::adc::oneshot::{AdcChannelDriver, AdcDriver};
use esp_idf_svc::hal::adc::{Resolution, ADC1};
use esp_idf_svc::hal::delay::BLOCK;
use esp_idf_svc::hal::gpio::{Gpio25, Gpio26, Input, InputOutput, PinDriver, Pull};
use esp_idf_svc::hal::i2c::{I2cConfig, I2cDriver};
use esp_idf_svc::hal::peripherals::Peripherals;
use esp_idf_svc::hal::prelude::*;
use esp_idf_svc::nvs::{EspDefaultNvsPartition, EspNvs};
use esp_idf_svc::wifi::{BlockingWifi, EspWifi};
use esp_idf_svc::mqtt::client::{EspMqttClient, MqttClientConfiguration, QoS, Event};

use watering_core::{
    Clock, Controller, NonVolatileStorage, PersistedState, Pump, SoilMoistureSensor, WaterLevel,
    WaterLevelSensor, WateringConfig,
};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const WIFI_SSID: Option<&str> = option_env!("WIFI_SSID");
const WIFI_PASS: Option<&str> = option_env!("WIFI_PASS");

/// 深度睡眠时长（秒）：30 分钟醒一次检查湿度/浇水。
const SLEEP_SECS: u64 = 30 * 60;
/// 每次唤醒的醒着窗口（秒）：窗口内联网跑控制循环，窗口结束即入睡。
const AWAKE_WINDOW_SECS: u64 = 45;
/// 常开模式：false = 永不深度睡眠（网页常在，耗电 ~100mA，电池撑 1-2 天）。
/// 挂盆长期运行时改 true（每 30min 醒 45s，电池撑约 3 周）。
const DEEP_SLEEP_ENABLED: bool = false;

/// 土壤湿度读数标定（12 位 ADC 原始值），等传感器接好后实测再调。
const MOISTURE_RAW_DRY: u16 = 3500;
const MOISTURE_RAW_WET: u16 = 1500;

/// 电池分压比：BAT+ → 100k → GPIO39 → 100k → GND，故读数 ×2。
const BATTERY_DIVIDER: f32 = 2.0;
/// 低于此电压视为未接线（悬空脚噪声兜底）。
const BATTERY_NOT_WIRED_V: f32 = 1.0;

// ---------------------------------------------------------------------------
// 共享状态快照（主循环写，网页/天气线程读）
// ---------------------------------------------------------------------------

#[derive(Clone, Default)]
pub struct Snapshot {
    pub moisture: f32,
    pub level: String,
    pub state: String,
    pub pump_on: bool,
    pub daily_count: u32,
    pub daily_limit: u32,
    pub uptime_s: u64,
    pub ip: String,
    pub wifi_ok: bool,
    pub version: &'static str,
    pub city: String,
    pub weather_desc: String,
    pub temp_c: Option<f32>,
    pub rain_mm: Option<f32>,
    /// 电池电压（V），未接线为 None
    pub battery_v: Option<f32>,
    /// 电池电量百分比（按 3.0~4.2V 锂电曲线估算）
    pub battery_pct: Option<u8>,
    /// 水泵处于手动模式（非自动浇花控制）
    pub pump_manual: bool,
    /// 每次水泵开启时间（秒），用于自动与手动
    pub pump_duration_s: u64,
}

// ---------------------------------------------------------------------------
// 时钟：基于 NTP 校准后的系统绝对时间（Unix epoch）。
// 深度睡眠唤醒等同重启，开机相对时间会归零；只有绝对时间才能让
// NVS 持久化的"日界起点 / 上次浇水时间"跨睡眠唤醒仍然有意义。
// ---------------------------------------------------------------------------

struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Duration {
        // NTP 未同步时 SystemTime 从 1970 起步，unwrap 不会失败（时钟恒晚于 epoch）
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or(Duration::ZERO)
    }
}

// ---------------------------------------------------------------------------
// 真机 HAL：ADC / GPIO（实现 watering-core 的传感器/泵 trait）
// ---------------------------------------------------------------------------

struct IdfSoil {
    channel: AdcChannelDriver<'static, esp_idf_svc::hal::gpio::Gpio33, Arc<AdcDriver<'static, ADC1>>>,
}

impl SoilMoistureSensor for IdfSoil {
    fn read_moisture(&mut self) -> f32 {
        let raw = self.channel.read_raw().unwrap_or(MOISTURE_RAW_DRY);
        let raw = raw.clamp(MOISTURE_RAW_WET, MOISTURE_RAW_DRY);
        let ratio =
            (MOISTURE_RAW_DRY - raw) as f32 / (MOISTURE_RAW_DRY - MOISTURE_RAW_WET) as f32;
        ratio.clamp(0.0, 1.0)
    }
}

struct IdfWater {
    pin: PinDriver<'static, Gpio25, Input>,
}

impl WaterLevelSensor for IdfWater {
    fn read_level(&mut self) -> WaterLevel {
        // 高电平 = 水位正常；低电平 = 缺水
        if self.pin.is_high() { WaterLevel::Normal } else { WaterLevel::Low }
    }
}

struct IdfPump {
    pin: PinDriver<'static, Gpio26, InputOutput>,
}

/// 电池电压监测：GPIO39（VN），BAT+ 经 100k/100k 分压。
struct IdfBattery {
    channel: AdcChannelDriver<'static, esp_idf_svc::hal::gpio::Gpio39, Arc<AdcDriver<'static, ADC1>>>,
}

impl IdfBattery {
    /// 返回 (电池电压 V, 电量百分比)。未接线（悬空/短路）返回 None。
    fn read(&mut self) -> Option<(f32, u8)> {
        // 多次采样取均值，滤掉开关噪声
        let mut sum_mv: u32 = 0;
        for _ in 0..8 {
            sum_mv += self.channel.read().ok()? as u32;
        }
        let v = sum_mv as f32 / 8.0 / 1000.0 * BATTERY_DIVIDER;
        if v < BATTERY_NOT_WIRED_V {
            return None; // 分压没接，悬空脚
        }
        let pct = if v >= 4.2 {
            100
        } else if v >= 3.7 {
            (50.0 + (v - 3.7) / (4.2 - 3.7) * 50.0) as u8
        } else if v >= 3.3 {
            (10.0 + (v - 3.3) / (3.7 - 3.3) * 40.0) as u8
        } else if v > 3.0 {
            ((v - 3.0) / (3.3 - 3.0) * 10.0) as u8
        } else {
            0
        };
        Some((v, pct))
    }
}

impl Pump for IdfPump {
    fn set_on(&mut self, on: bool) {
        if on {
            self.pin.set_high().ok();
        } else {
            self.pin.set_low().ok();
        }
    }
    fn is_on(&self) -> bool {
        self.pin.is_set_high()
    }
}

// ---------------------------------------------------------------------------
// 水泵手动控制：网页/串口切换模式，主循环据此决定谁驱动泵
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
pub enum PumpMode {
    /// 自动浇花状态机控制（默认）
    Auto,
    /// 手动强制开（低水位时拒绝，保护泵）
    ManualOn,
    /// 手动强制关
    ManualOff,
}

/// 泵的共享包装：控制器（自动）与主循环（手动）都能安全驱动。
struct SharedPump {
    inner: Arc<Mutex<IdfPump>>,
}

impl Pump for SharedPump {
    fn set_on(&mut self, on: bool) {
        self.inner.lock().unwrap().set_on(on);
    }
    fn is_on(&self) -> bool {
        self.inner.lock().unwrap().is_on()
    }
}

// ---------------------------------------------------------------------------
// 存储：NVS 版（深度睡眠唤醒等同重启，每日计数必须落盘才不丢）。
// 键：daily_count / day_start_s / last_water_s（均为 u64 秒）。
// 与 WiFi 驱动共用默认 NVS 分区，但用独立 namespace "watering"，互不干扰。
// ---------------------------------------------------------------------------

struct NvsStorage {
    nvs: EspNvs<esp_idf_svc::nvs::NvsDefault>,
}

impl NvsStorage {
    fn new(partition: EspDefaultNvsPartition) -> Result<Self> {
        let nvs = EspNvs::new(partition, "watering", true)
            .map_err(|e| anyhow::anyhow!("open nvs ns 'watering': {e}"))?;
        Ok(Self { nvs })
    }
}

impl NonVolatileStorage for NvsStorage {
    fn load(&self) -> PersistedState {
        // 读失败（键不存在等）按 0 处理：首次上电即全新一天
        let daily_count = self.nvs.get_u64("daily_count").ok().flatten().unwrap_or(0) as u32;
        let day_start_s = self.nvs.get_u64("day_start_s").ok().flatten().unwrap_or(0);
        // 0 视为"从未浇过"（epoch 起点不可能真的浇过水）
        let last_water_s = self.nvs.get_u64("last_water_s").ok().flatten().unwrap_or(0);
        PersistedState {
            daily_count,
            current_day_start: Duration::from_secs(day_start_s),
            last_water_time: (last_water_s > 0).then(|| Duration::from_secs(last_water_s)),
        }
    }

    fn save(&mut self, state: &PersistedState) {
        let last_s = state.last_water_time.map(|t| t.as_secs()).unwrap_or(0);
        // 只在停泵/跨天等低频时机调用，NVS 写磨损可忽略；失败仅告警不中断
        let r = self
            .nvs
            .set_u64("daily_count", state.daily_count as u64)
            .and(self.nvs.set_u64("day_start_s", state.current_day_start.as_secs()))
            .and(self.nvs.set_u64("last_water_s", last_s));
        if let Err(e) = r {
            println!("[nvs] save failed: {e}");
        }
    }
}

// ---------------------------------------------------------------------------
// 入口
// ---------------------------------------------------------------------------

/// 串口控制台：`ota <url>` 触发升级 / `status` 查看快照 / `reboot` 重启
/// / `pump on|off|auto` 水泵手动控制。
/// 为无法路由到设备 LAN IP 的环境提供本地控制通道。
fn console_task(state: Arc<Mutex<Snapshot>>, manual: Arc<Mutex<PumpMode>>) {
    use std::io::Read;
    println!("[console] commands: ota <url> | status | pump on/off/auto | reboot");
    let mut stdin = std::io::stdin();
    let mut line: Vec<u8> = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        match stdin.read(&mut byte) {
            Ok(1) => {
                if byte[0] == b'\r' {
                    continue; // CR 忽略，等 LF
                }
                if byte[0] == b'\n' {
                    let cmd = String::from_utf8_lossy(&line).trim().to_string();
                    line.clear();
                    if cmd.is_empty() {
                        continue;
                    }
                    println!("[console] cmd: {cmd}");
                    if let Some(url) = cmd.strip_prefix("ota ") {
                        match ota_update::update_from_url(url, |done, total| {
                            // 串口无 UI，仅每 64KB 打一行进度
                            if total == 0 || done % (64 * 1024) < 4096 {
                                println!("[console] ota {done}/{total} bytes");
                            }
                        }) {
                            Ok(()) => {
                                println!("[console] OTA ok, rebooting into new image");
                                unsafe { esp_idf_svc::sys::esp_restart() };
                            }
                            Err(e) => println!("[console] OTA failed: {e:#}"),
                        }
                    } else if cmd == "status" {
                        let s = state.lock().unwrap();
                        let bat = match (s.battery_v, s.battery_pct) {
                            (Some(v), Some(p)) => format!("{v:.2}V/{p}%"),
                            _ => "n/a".to_string(),
                        };
                        println!(
                            "[console] v{VERSION} wifi={} ip={} city={} weather={} moisture={:.2} state={} count={}/{} battery={} uptime={}s",
                            s.wifi_ok, s.ip, s.city, s.weather_desc, s.moisture,
                            s.state, s.daily_count, s.daily_limit, bat, s.uptime_s
                        );
                    } else if let Some(url) = cmd.strip_prefix("fetch ") {
                        match weather::fetch_url(url.trim()) {
                            Ok((code, body)) => println!(
                                "[console] fetch -> HTTP {} body: {}",
                                code, &body.chars().take(200).collect::<String>()
                            ),
                            Err(e) => println!("[console] fetch failed: {e:#}"),
                        }
                    } else if cmd == "reboot" {
                        unsafe { esp_idf_svc::sys::esp_restart() };
                    } else if let Some(mode) = cmd.strip_prefix("pump ") {
                        let new_mode = match mode.trim() {
                            "on" => PumpMode::ManualOn,
                            "off" => PumpMode::ManualOff,
                            "auto" => PumpMode::Auto,
                            _ => {
                                println!("[console] usage: pump on|off|auto");
                                continue;
                            }
                        };
                        // 低水位时拒绝手动开水，保护水泵
                        if new_mode == PumpMode::ManualOn
                            && state.lock().unwrap().level == "Low"
                        {
                            println!("[console] pump ON denied: water level Low");
                        } else {
                            *manual.lock().unwrap() = new_mode;
                            println!("[console] pump mode -> {mode}");
                        }
                    } else {
                        println!("[console] unknown command (try: ota <url> | fetch <url> | status | pump on/off/auto | reboot)");
                    }
                } else {
                    line.push(byte[0]);
                    if line.len() > 256 {
                        line.clear(); // 超长行丢弃
                    }
                }
            }
            _ => thread::sleep(Duration::from_millis(100)), // EOF/错误：稍后再试
        }
    }
}

fn main() -> Result<()> {
    let boot_instant = Instant::now();
    esp_idf_svc::sys::link_patches();
    println!("[boot] watering firmware v{VERSION} (esp-idf-svc, mint edition)");
    // 唤醒原因：深度睡眠定时唤醒应为 DeepSleep/Timer，首次上电为 PowerOn
    let reason = unsafe { esp_idf_svc::sys::esp_reset_reason() };
    let wakeup = unsafe { esp_idf_svc::sys::esp_sleep_get_wakeup_cause() };
    println!("[boot] reset_reason={reason:?} wakeup_cause={wakeup:?}");

    // OTA 回滚保护：若当前运行在 OTA 槽，标记有效（新固件能跑到这里就算启动成功）
    let mut ota = esp_idf_svc::ota::EspOta::new()?;
    let slot = ota.get_running_slot()?;
    println!("[ota] running from slot '{}'", slot.label);
    if slot.label.starts_with("ota_") {
        ota.mark_running_slot_valid()?;
        println!("[ota] slot marked valid (rollback disabled)");
    }
    // EspOta 是进程级单例，必须释放，否则后续 console/web 触发 OTA 时无法再创建
    drop(ota);

    // 默认 NVS 分区（单例）：浇花计数持久化与 WiFi 驱动共用，先 take 再 clone 分发
    let nvs_partition = EspDefaultNvsPartition::take().context("take default nvs partition")?;

    let pump_dur = {
        let nvs = esp_idf_svc::nvs::EspNvs::new(nvs_partition.clone(), "watering", true)?;
        nvs.get_u64("pump_dur").ok().flatten().unwrap_or(30)
    };

    let peripherals = Peripherals::take()?;

    // —— 传感器 / 泵 ——
    let adc = Arc::new(AdcDriver::new(peripherals.adc1)?);
    let chan_cfg = AdcChannelConfig {
        attenuation: adc_atten_t_ADC_ATTEN_DB_11, // 量程约 0~3.1V
        resolution: Resolution::Resolution12Bit,
        calibration: Calibration::None,
    };
    let soil = IdfSoil {
        channel: AdcChannelDriver::new(adc.clone(), peripherals.pins.gpio33, &chan_cfg)?,
    };
    let water = IdfWater {
        pin: {
            let mut p = PinDriver::input(peripherals.pins.gpio25)?;
            p.set_pull(Pull::Up)?;
            p
        },
    };
    let pump = IdfPump {
        pin: PinDriver::input_output(peripherals.pins.gpio26)?,
    };
    // 泵共享：自动状态机与手动控制（网页/串口）都经由同一把锁驱动
    let pump_shared = Arc::new(Mutex::new(pump));
    // 水泵控制模式：默认自动浇花，网页/串口可切手动
    let pump_mode = Arc::new(Mutex::new(PumpMode::Auto));
    let mut battery = IdfBattery {
        channel: AdcChannelDriver::new(adc, peripherals.pins.gpio39, &chan_cfg)?,
    };
    println!(
        "[boot] battery monitor on GPIO39: {}",
        match battery.read() {
            Some((v, pct)) => format!("{v:.2}V ({pct}%)"),
            None => "not wired".to_string(),
        }
    );

    // —— OLED（可选）——
    let mut i2c = I2cDriver::new(
        peripherals.i2c0,
        peripherals.pins.gpio21,
        peripherals.pins.gpio22,
        &I2cConfig::new().baudrate(400.kHz().into()),
    )?;
    // I2C 总线扫描（地址探测：START+地址+STOP）。现场诊断接线/地址问题：
    // 正常应打出 "[i2c] device found at 0x3C"；一行都不打 = 总线上没认到任何设备。
    for addr in 1u8..=0x7E {
        if i2c.write(addr, &[], BLOCK).is_ok() {
            println!("[i2c] device found at 0x{addr:02X}");
        }
    }
    let mut oled = display::init(i2c);
    println!(
        "[boot] OLED {}",
        if oled.is_some() { "ready" } else { "not found (serial only)" }
    );

    // —— WiFi（凭据未配置则跳过全部联网功能）——
    let state = Arc::new(Mutex::new(Snapshot {
        version: VERSION,
        pump_duration_s: pump_dur,
        ..Default::default()
    }));
    let pump_duration_cmd: Arc<Mutex<Option<u64>>> = Arc::new(Mutex::new(None));
    let mut wifi_ok = false;
    let mut wifi_handle: Option<BlockingWifi<EspWifi<'static>>> = None;
    let mut last_reconnect = Instant::now();
    let mut _sntp = None; // Keep SNTP alive for the duration of the wake window
    if let (Some(ssid), Some(pass)) = (WIFI_SSID, WIFI_PASS) {
        // NVS 分区由 main 统一 take 后传入（分区是单例，wifi.rs 里不可再 take）
        match wifi::connect(peripherals.modem, ssid, pass, nvs_partition.clone()) {
            Ok(w) => {
                let info = w.wifi().sta_netif().get_ip_info()?;
                let ip = format!("{}", info.ip);
                println!("[wifi] connected to '{ssid}', ip {ip}");
                {
                    let mut s = state.lock().unwrap();
                    s.ip = ip;
                    s.wifi_ok = true;
                }
                wifi_ok = true;
                wifi_handle = Some(w);
                // 关闭 WiFi 省电模式：保证网页/OTA 响应及时（醒着窗口内功耗不敏感）
                unsafe {
                    esp_idf_svc::sys::esp_wifi_set_ps(
                        esp_idf_svc::sys::wifi_ps_type_t_WIFI_PS_NONE,
                    );
                }

                // NTP 对时（国内源，轮询同步状态，最多等 15 秒）。
                // 深度睡眠唤醒后必须重新对时：控制器的日界/浇水间隔
                // 判断都依赖 NTP 校准后的绝对时间。
                match esp_idf_svc::sntp::EspSntp::new(&esp_idf_svc::sntp::SntpConf {
                    servers: ["ntp.aliyun.com", "ntp.tencent.com", "cn.pool.ntp.org"],
                    ..Default::default()
                }) {
                    Ok(sntp) => {
                        let deadline = Instant::now() + Duration::from_secs(15);
                        loop {
                            if sntp.get_sync_status()
                                == esp_idf_svc::sntp::SyncStatus::Completed
                            {
                                println!("[time] synced: {:?}", std::time::SystemTime::now());
                                break;
                            }
                            if Instant::now() > deadline {
                                println!("[time] sync timeout (15s)");
                                break;
                            }
                            thread::sleep(Duration::from_millis(500));
                        }
                        _sntp = Some(sntp); // 保持存活，窗口内后台持续对时
                    }
                    Err(e) => println!("[time] sntp init failed: {e}"),
                }

                // 天气：本唤醒窗口内同步拉取一次（IP 定位 → Open-Meteo）。
                // 不再驻留后台 30 分钟刷新线程——深度睡眠下进程直接断电，
                // 线程既等不到下一轮刷新，还可能在入睡时持锁睡死。
                match weather::locate() {
                    Ok(l) => {
                        println!("[geo] {} ({:.3},{:.3})", l.city, l.lat, l.lon);
                        state.lock().unwrap().city = l.city.clone();
                        match weather::fetch(l.lat, l.lon) {
                            Ok(w) => {
                                println!(
                                    "[weather] {} {:.0}°C 降水 {:.1}mm (code {})",
                                    w.desc, w.temp_c, w.rain_mm, w.code
                                );
                                let mut s = state.lock().unwrap();
                                s.weather_desc = w.desc;
                                s.temp_c = Some(w.temp_c);
                                s.rain_mm = Some(w.rain_mm);
                            }
                            Err(e) => println!("[weather] failed: {e:#}"),
                        }
                    }
                    Err(e) => println!("[geo] locate failed: {e:#}"),
                }
            }
            Err(e) => println!("[wifi] connect failed: {e:#} (serial-only mode)"),
        }
    } else {
        println!("[wifi] no credentials (set WIFI_SSID/WIFI_PASS at build), serial-only mode");
    }

    // —— 设备网页 ——
    // 必须在 if 外声明持有：EspHttpServer 被 drop 时会停止 httpd
    // （此前声明在 if 块内，出了块服务就被销毁，网页从未真正监听）
    let mut _web_server = None;
    if wifi_ok {
        let ota_progress = Arc::new(Mutex::new(web::OtaProgress::default()));
        _web_server = Some(
            web::start(state.clone(), ota_progress, pump_mode.clone(), pump_duration_cmd.clone())
                .context("start web server")?,
        );
        println!("[web] status page on http://{}:8080/", state.lock().unwrap().ip);
    }

    // —— MQTT (连接到 Hub) ——
    let mut mqtt_client = None;
    if wifi_ok {
        let mqtt_cfg = MqttClientConfiguration {
            client_id: Some("watering_device"),
            ..Default::default()
        };
        match EspMqttClient::new("mqtt://192.168.31.69:1883", &mqtt_cfg) {
            Ok((mut client, mut conn)) => {
                println!("[mqtt] connected to hub (192.168.31.69)");
                
                // 上报设备能力
                let cap_json = r#"{"type": "smart_watering", "capabilities": ["moisture_sensor", "water_pump", "battery_monitor"], "commands": {"pump": ["on", "off", "auto"], "set_pump_duration": "number"}}"#;
                let _ = client.publish("devices/watering/announce", QoS::AtMostOnce, true, cap_json.as_bytes());

                std::thread::spawn(move || {
                    while let Ok(event) = conn.next() {
                        // 在此处理来自 Hub 的命令，例如更新配置或手动控制
                        // 当前版本仅记录连接状态
                        println!("[mqtt] recv event: {:?}", event.payload());
                    }
                });
                mqtt_client = Some(client);
            }
            Err(e) => println!("[mqtt] failed to connect: {e}"),
        }
    }

    // —— 串口控制台（本地运维通道，不依赖局域网路由）——
    {
        let st = state.clone();
        let pm = pump_mode.clone();
        let _ = thread::Builder::new()
            .stack_size(16 * 1024)
            .spawn(move || console_task(st, pm));
    }

    // —— 控制器（核心浇花逻辑，与平台无关）——
    // 时钟用 NTP 校准后的绝对时间，存储用 NVS：深度睡眠重启后
    // 每日计数/日界/浇水间隔判断都跨唤醒持续有效。
    let clock = SystemClock;
    let storage = NvsStorage::new(nvs_partition.clone())?;
    // 薄荷参数：阈值 0.50（喜湿怕涝），单轮 30s + 渗透等待 3min 少量多次
    let config = WateringConfig {
        moisture_threshold: 0.50,
        min_watering_interval: Duration::from_secs(60 * 60),
        max_single_water_time: Duration::from_secs(pump_dur),
        soak_duration: Duration::from_secs(3 * 60),
        daily_watering_limit: 5,
        day_duration: Duration::from_secs(24 * 60 * 60),
        low_water_protection: true,
    };
    let daily_limit = config.daily_watering_limit;

    let mut controller = Controller::new(
        clock,
        soil,
        water,
        SharedPump { inner: pump_shared.clone() },
        storage,
        config,
    );
    println!(
        "[boot] controller ready (daily_count restored = {}), awake window {AWAKE_WINDOW_SECS}s",
        controller.daily_count()
    );

    // —— 醒着窗口内的控制循环 ------
    let awake_deadline = boot_instant + Duration::from_secs(AWAKE_WINDOW_SECS);
    let mut last_status = u64::MAX;
    let mut manual_start_time: Option<Instant> = None;
    loop {
        if let Some(new_dur) = pump_duration_cmd.lock().unwrap().take() {
            println!("[config] updating pump_duration to {}s", new_dur);
            controller.config_mut().max_single_water_time = Duration::from_secs(new_dur);
            state.lock().unwrap().pump_duration_s = new_dur;
            // Write to NVS
            let _ = esp_idf_svc::nvs::EspNvs::new(nvs_partition.clone(), "watering", true)
                .and_then(|n| n.set_u64("pump_dur", new_dur));
        }

        let t = boot_instant.elapsed().as_secs();
        let mode = *pump_mode.lock().unwrap();
        if mode == PumpMode::Auto {
            manual_start_time = None;
            match controller.update() {
                watering_core::Action::PumpOn => {
                    println!("[{t:>4}s] PUMP ON  moisture={:.2}", controller.last_moisture())
                }
                watering_core::Action::PumpOff => println!(
                    "[{t:>4}s] PUMP OFF moisture={:.2} count={}",
                    controller.last_moisture(),
                    controller.daily_count()
                ),
                watering_core::Action::None => {}
            }
        } else {
            // 手动模式：受每次最大浇水时长限制
            let on = mode == PumpMode::ManualOn;
            if on {
                if manual_start_time.is_none() {
                    manual_start_time = Some(Instant::now());
                }
                let dur = controller.config_mut().max_single_water_time;
                if manual_start_time.unwrap().elapsed() >= dur {
                    *pump_mode.lock().unwrap() = PumpMode::Auto;
                    pump_shared.lock().unwrap().set_on(false);
                    manual_start_time = None;
                    println!("[{t:>4}s] PUMP OFF (manual timeout)", t = t);
                } else {
                    pump_shared.lock().unwrap().set_on(true);
                }
            } else {
                manual_start_time = None;
                pump_shared.lock().unwrap().set_on(false);
            }
        }
        // 每 2s 打一行状态 + 更新共享快照 + 刷 OLED
        if t / 2 != last_status / 2 {
            println!(
                "[{t:>4}s] state={:?} moisture={:.2} level={:?} count={}",
                controller.state(),
                controller.last_moisture(),
                controller.last_level(),
                controller.daily_count()
            );
            {
                let mut s = state.lock().unwrap();
                let manual = *pump_mode.lock().unwrap() != PumpMode::Auto;
                s.moisture = controller.last_moisture();
                s.level = format!("{:?}", controller.last_level());
                s.state = if manual {
                    "手动".to_string()
                } else {
                    format!("{:?}", controller.state())
                };
                s.pump_on = pump_shared.lock().unwrap().is_on();
                s.pump_manual = manual;
                s.daily_count = controller.daily_count();
                s.daily_limit = daily_limit;
                s.uptime_s = t;
                if let Some((v, pct)) = battery.read() {
                    s.battery_v = Some(v);
                    s.battery_pct = Some(pct);
                } else {
                    s.battery_v = None;
                    s.battery_pct = None;
                }
            }
            // 发布到 MQTT 中枢
            if let Some(client) = mqtt_client.as_mut() {
                let json = web::render_json(&state.lock().unwrap());
                let _ = client.publish("devices/watering/state", QoS::AtMostOnce, false, json.as_bytes());
            }
            if let Some(d) = oled.as_mut() {
                let rssi = wifi_handle
                    .as_ref()
                    .and_then(|w| w.wifi().get_rssi().ok());
                display::draw(
                    d,
                    controller.last_moisture(),
                    controller.last_level(),
                    controller.state() == watering_core::WateringState::Watering,
                    controller.daily_count(),
                    daily_limit,
                    rssi,
                    DEEP_SLEEP_ENABLED,
                );
            }
            last_status = t;
        }
        // WiFi 断线自动重连：信号弱掉线后，拿回信号好的地方能自动恢复
        if let Some(w) = wifi_handle.as_mut() {
            if !w.is_connected().unwrap_or(false)
                && last_reconnect.elapsed() >= Duration::from_secs(15)
            {
                println!("[wifi] disconnected, reconnecting...");
                match w.connect() {
                    Ok(()) => {
                        w.wait_netif_up().ok();
                        println!("[wifi] reconnected");
                    }
                    Err(e) => println!("[wifi] reconnect failed: {e:?}"),
                }
                last_reconnect = Instant::now();
            }
        }
        // 窗口结束：未在浇水就准备入睡；泵正在浇则推迟到本轮浇完；
        // 手动模式下不睡（网页正在被人为操控，睡过去就失联了）；
        // 常开模式（DEEP_SLEEP_ENABLED=false）永不入睡
        if DEEP_SLEEP_ENABLED
            && Instant::now() >= awake_deadline
            && controller.state() != watering_core::WateringState::Watering
            && *pump_mode.lock().unwrap() == PumpMode::Auto
        {
            break;
        }
        thread::sleep(Duration::from_millis(500));
    }

    // —— 深度睡眠 ------
    // GPIO26 显式拉低兜底保证泵关；深睡后非 RTC 引脚驱动失效，
    // 继电器输入自然回落，泵保持断开。
    unsafe { esp_idf_svc::sys::gpio_set_level(26, 0) };
    println!(
        "[sleep] deep sleep {}min (count={})",
        SLEEP_SECS / 60,
        controller.daily_count()
    );
    // 睡着时设备离线（网页/串口不可达）是预期行为：续航换在线
    // esp_deep_sleep 的绑定类型为 `!`（永不返回）
    unsafe { esp_idf_svc::sys::esp_deep_sleep(SLEEP_SECS * 1_000_000) }
}
