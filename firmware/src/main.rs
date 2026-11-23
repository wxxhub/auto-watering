//! 自动浇花固件 v0.2（esp-idf-svc / std 版）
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

mod display;
mod ota_update;
mod web;
mod weather;
mod wifi;

use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use esp_idf_svc::hal::adc::attenuation::adc_atten_t_ADC_ATTEN_DB_11;
use esp_idf_svc::hal::adc::oneshot::config::{AdcChannelConfig, Calibration};
use esp_idf_svc::hal::adc::oneshot::{AdcChannelDriver, AdcDriver};
use esp_idf_svc::hal::adc::{Resolution, ADC1};
use esp_idf_svc::hal::gpio::{Gpio25, Gpio26, Input, InputOutput, PinDriver, Pull};
use esp_idf_svc::hal::i2c::{I2cConfig, I2cDriver};
use esp_idf_svc::hal::peripherals::Peripherals;
use esp_idf_svc::hal::prelude::*;

use watering_core::{
    Clock, Controller, NonVolatileStorage, PersistedState, Pump, SoilMoistureSensor, WaterLevel,
    WaterLevelSensor, WateringConfig,
};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const WIFI_SSID: Option<&str> = option_env!("WIFI_SSID");
const WIFI_PASS: Option<&str> = option_env!("WIFI_PASS");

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
}

// ---------------------------------------------------------------------------
// 时钟：基于 std Instant
// ---------------------------------------------------------------------------

struct StdClock {
    boot: Instant,
}

impl StdClock {
    fn new() -> Self {
        Self { boot: Instant::now() }
    }
}

impl Clock for StdClock {
    fn now(&self) -> Duration {
        self.boot.elapsed()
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
        let pct = ((v - 3.0) / (4.2 - 3.0) * 100.0).clamp(0.0, 100.0) as u8;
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
// 存储：RAM 版（重启丢失每日计数，后续可换 NVS）
// ---------------------------------------------------------------------------

struct RamStorage {
    state: PersistedState,
}

impl RamStorage {
    fn new() -> Self {
        Self { state: PersistedState::default() }
    }
}

impl NonVolatileStorage for RamStorage {
    fn load(&self) -> PersistedState {
        self.state
    }
    fn save(&mut self, state: &PersistedState) {
        self.state = *state;
    }
}

// ---------------------------------------------------------------------------
// 入口
// ---------------------------------------------------------------------------

/// 串口控制台：`ota <url>` 触发升级 / `status` 查看快照 / `reboot` 重启。
/// 为无法路由到设备 LAN IP 的环境提供本地控制通道。
fn console_task(state: Arc<Mutex<Snapshot>>) {
    use std::io::Read;
    println!("[console] commands: ota <url> | status | reboot");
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
                        match ota_update::update_from_url(url) {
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
                    } else {
                        println!("[console] unknown command (try: ota <url> | fetch <url> | status | reboot)");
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
    esp_idf_svc::sys::link_patches();
    println!("[boot] watering firmware v{VERSION} (esp-idf-svc)");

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
    let i2c = I2cDriver::new(
        peripherals.i2c0,
        peripherals.pins.gpio21,
        peripherals.pins.gpio22,
        &I2cConfig::new().baudrate(400.kHz().into()),
    )?;
    let mut oled = display::init(i2c);
    println!(
        "[boot] OLED {}",
        if oled.is_some() { "ready" } else { "not found (serial only)" }
    );

    // —— WiFi（凭据未配置则跳过全部联网功能）——
    let state = Arc::new(Mutex::new(Snapshot {
        version: VERSION,
        ..Default::default()
    }));
    let mut wifi_ok = false;
    if let (Some(ssid), Some(pass)) = (WIFI_SSID, WIFI_PASS) {
        match wifi::connect(peripherals.modem, ssid, pass) {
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
                keep_alive(w);
                // 关闭 WiFi 省电模式：保证网页/OTA 响应及时
                unsafe {
                    esp_idf_svc::sys::esp_wifi_set_ps(
                        esp_idf_svc::sys::wifi_ps_type_t_WIFI_PS_NONE,
                    );
                }

                // NTP 对时（国内源，轮询同步状态，最多等 15 秒）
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
                        keep_alive(sntp); // 保持存活，后台持续对时
                    }
                    Err(e) => println!("[time] sntp init failed: {e}"),
                }

                // 天气后台线程：IP 自动定位（城市级，搬家自动跟随）→ 每 30 分钟刷新
                let st = state.clone();
                let _ = thread::Builder::new()
                    .stack_size(32 * 1024)
                    .spawn(move || {
                    let mut loc: Option<weather::Location> = None;
                    loop {
                        if loc.is_none() {
                            match weather::locate() {
                                Ok(l) => {
                                    println!("[geo] {} ({:.3},{:.3})", l.city, l.lat, l.lon);
                                    st.lock().unwrap().city = l.city.clone();
                                    loc = Some(l);
                                }
                                Err(e) => println!("[geo] locate failed: {e:#}"),
                            }
                        }
                        if let Some(l) = loc.as_ref() {
                            match weather::fetch(l.lat, l.lon) {
                                Ok(w) => {
                                    println!(
                                        "[weather] {} {:.0}°C 降水 {:.1}mm (code {})",
                                        w.desc, w.temp_c, w.rain_mm, w.code
                                    );
                                    let mut s = st.lock().unwrap();
                                    s.weather_desc = w.desc;
                                    s.temp_c = Some(w.temp_c);
                                    s.rain_mm = Some(w.rain_mm);
                                }
                                Err(e) => println!("[weather] failed: {e:#}"),
                            }
                        }
                        thread::sleep(Duration::from_secs(30 * 60));
                    }
                });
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
        let ota_busy = Arc::new(Mutex::new(false));
        _web_server = Some(web::start(state.clone(), ota_busy).context("start web server")?);
        println!("[web] status page on http://{}:8080/", state.lock().unwrap().ip);
    }

    // —— 串口控制台（本地运维通道，不依赖局域网路由）——
    {
        let st = state.clone();
        let _ = thread::Builder::new()
            .stack_size(16 * 1024)
            .spawn(move || console_task(st));
    }

    // —— 控制器（核心浇花逻辑，与平台无关）——
    let clock = StdClock::new();
    let storage = RamStorage::new();
    let config = WateringConfig {
        moisture_threshold: 0.30,
        min_watering_interval: Duration::from_secs(60 * 60),
        max_single_water_time: Duration::from_secs(30),
        daily_watering_limit: 5,
        day_duration: Duration::from_secs(24 * 60 * 60),
        low_water_protection: true,
    };
    let daily_limit = config.daily_watering_limit;

    let mut controller = Controller::new(clock, soil, water, pump, storage, config);
    println!("[boot] controller ready, entering loop");

    let mut last_status = u64::MAX;
    loop {
        let t = controller.clock().now().as_secs();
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
                s.moisture = controller.last_moisture();
                s.level = format!("{:?}", controller.last_level());
                s.state = format!("{:?}", controller.state());
                s.pump_on = controller.pump_is_on();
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
            if let Some(d) = oled.as_mut() {
                display::draw(
                    d,
                    controller.last_moisture(),
                    controller.last_level(),
                    controller.state() == watering_core::WateringState::Watering,
                    controller.daily_count(),
                    daily_limit,
                );
            }
            last_status = t;
        }
        thread::sleep(Duration::from_millis(500));
    }
}

/// WiFi 句柄保持存活（drop 即断网），泄漏一点点内存换常连接。
fn keep_alive<T>(v: T) {
    std::mem::forget(v);
}
