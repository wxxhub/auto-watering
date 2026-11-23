//! ESP32 自动浇花固件入口。
//!
//! 功能：土壤湿度监测 + 分段浇水 + 网页控制/OTA + 天气 + 电池监测 + 深度睡眠开关。
//! 水位低保护、断电不补浇、每日上限等策略逻辑见 core crate。
//! 硬件接线见 README。

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{bail, Context as _, Result};
use esp_idf_svc::hal::adc:: attenuated::AdcChannel as _;
use esp_idf_svc::hal::adc::{AdcConfig, ADC1};
use esp_idf_svc::hal::adc::{attenuated::AdcChannelDriver as _};
use esp_idf_svc::hal::gpio::{Gpio25, Gpio26, Gpio33, PinDriver};
use esp_idf_svc::hal::i2c::{I2cConfig, I2cDriver, I2cPins};
use esp_idf_svc::hal::peripherals::Peripherals;
use esp_idf_svc::hal::units::Hertz;
use esp_idf_svc::nvs::{EspNvs, EspNvsPartition, NvsPartitionId, NvsReadWrite};
use esp_idf_svc::sntp::{Sntp, UtcClock};
use esp_idf_svc::sys::{esp_deep_sleep, esp_restart};
use esp_idf_svc::timer::EspTaskTimer;
use watering_core::{
    Action, Clock, Controller, NonVolatileStorage, PersistedState, Pump, SoilMoistureSensor,
    WaterLevel, WaterLevelSensor, WateringConfig, WateringState,
};

mod display;
mod ota_update;
mod weather;
mod web;
mod wifi;

// ---------------------------------------------------------------------------
// 配置
// ---------------------------------------------------------------------------

/// 深度睡眠开关：挂盆长期运行改 true 省 20 倍电；调试/演示保持 false 常开。
/// 注意：睡眠期间网页不可访问，醒来后 45 秒内可访问。
const DEEP_SLEEP_ENABLED: bool = false;
const SLEEP_SECS: u64 = 30 * 60;      // 浇水检查间隔：30 分钟
const AWAKE_WINDOW_SECS: u64 = 45;     // 每次醒来保持在线的时长

/// ADC 校准占位值：探头全干/全湿的原始读数，需按实际传感器实测调整。
const MOISTURE_RAW_DRY: u16 = 3500;
const MOISTURE_RAW_WET: u16 = 1500;

/// 电池分压：BAT+ ─100kΩ─ GPIO39 ─100kΩ─ GND，读数×2 即电池电压。
const BATTERY_DIVIDER_RATIO: f32 = 2.0;
/// 3.0V（空/保护截止）→ 0%，4.2V（满）→ 100% 的简单线性估算
const BATTERY_V_MIN: f32 = 3.0;
const BATTERY_V_MAX: f32 = 4.2;

const FIRMWARE_VERSION: &str = env!("CARGO_PKG_VERSION");

// ---------------------------------------------------------------------------
// 全局快照：主循环写，web/串口读
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct Snapshot {
    version: String,
    ip: String,
    uptime_s: u64,
    moisture: f32,
    level: String,
    state: String,
    pump_on: bool,
    pump_manual: bool,
    daily_count: u32,
    daily_limit: u32,
    wifi_ok: bool,
    city: String,
    weather_desc: String,
    temp_c: Option<f32>,
    rain_mm: Option<f32>,
    battery_v: Option<f32>,
    battery_pct: Option<i32>,
}

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            version: FIRMWARE_VERSION.into(),
            ip: String::new(),
            uptime_s: 0,
            moisture: 0.0,
            level: "Normal".into(),
            state: "—".into(),
            pump_on: false,
            pump_manual: false,
            daily_count: 0,
            daily_limit: 5,
            wifi_ok: false,
            city: String::new(),
            weather_desc: String::new(),
            temp_c: None,
            rain_mm: None,
            battery_v: None,
            battery_pct: None,
        }
    }
}

/// 水泵运行模式：Auto=状态机控制；ManualOn/ManualOff=网页/串口手动覆盖。
#[derive(Clone, Copy, PartialEq)]
enum PumpMode {
    Auto,
    ManualOn,
    ManualOff,
}

// ---------------------------------------------------------------------------
// HAL 实现（为 core 的 trait 提供 ESP32 版本）
// ---------------------------------------------------------------------------

/// 开机以来的单调时钟。
struct EspClock(Instant);
impl Clock for EspClock {
    fn now(&self) -> Duration {
        Instant::elapsed(&self.0)
    }
}

/// 土壤湿度：ADC1 GPIO33，11dB 衰减（≈0–3.1V），线性映射到 0~1（干→湿）。
struct EspMoisture<'a> {
    pin: esp_idf_svc::hal::adc::AdcChannelDriver<'a, Gpio33>,
}

impl SoilMoistureSensor for EspMoisture<'_> {
    fn read_moisture(&mut self) -> f32 {
        let raw = self.pin.read().unwrap_or(MOISTURE_RAW_DRY) as f32;
        let dry = MOISTURE_RAW_DRY as f32;
        let wet = MOISTURE_RAW_WET as f32;
        // 干(高) → 0.0，湿(低) → 1.0，超范围裁剪
        let m = (dry - raw) / (dry - wet);
        m.clamp(0.0, 1.0)
    }
}

/// 水位浮子开关：GPIO25，内部上拉；高=有水，低=缺水。
struct EspWaterLevel<'a> {
    pin: PinDriver<'a, Gpio25, esp_idf_svc::hal::gpio::Input>,
}

impl WaterLevelSensor for EspWaterLevel<'_> {
    fn read_level(&mut self) -> WaterLevel {
        if self.pin.is_high() {
            WaterLevel::Normal
        } else {
            WaterLevel::Low
        }
    }
}

/// 继电器驱动泵：GPIO26，高电平吸合。
struct IdfPump<'a> {
    pin: PinDriver<'a, Gpio26, esp_idf_svc::hal::gpio::Output>,
}

impl Pump for IdfPump<'_> {
    fn set_on(&mut self, on: bool) {
        self.pin.set_on(on).ok();
    }
    fn is_on(&self) -> bool {
        self.pin.is_set_high()
    }
}

/// 共享泵包装：让状态机（Controller）与手动模式驱动同一个物理泵。
#[derive(Clone)]
struct SharedPump {
    inner: Arc<Mutex<IdfPump<'static>>>,
}

impl Pump for SharedPump {
    fn set_on(&mut self, on: bool) {
        self.inner.lock().unwrap().set_on(on);
    }
    fn is_on(&self) -> bool {
        self.inner.lock().unwrap().is_on()
    }
}

/// NVS 持久化（断电保持每日计数/上次浇水时间）。
struct NvsStorage {
    nvs: EspNvs<NvsReadWrite>,
}

impl NvsStorage {
    fn new(part: EspNvsPartition) -> Result<Self> {
        Ok(Self {
            nvs: EspNvs::new(part, "watering", true)?,
        })
    }
}

impl NonVolatileStorage for NvsStorage {
    fn load(&self) -> PersistedState {
        let raw = self
            .nvs
            .get_raw("state")
            .ok()
            .flatten()
            .and_then(|b| postcard::from_bytes::<PersistedState>(b).ok())
            .unwrap_or_default();
        raw
    }

    fn save(&mut self, state: &PersistedState) {
        if let Ok(bytes) = postcard::to_vec(state) {
            self.nvs.set_raw("state", &bytes).ok();
        }
    }
}

// ---------------------------------------------------------------------------
// 主程序
// ---------------------------------------------------------------------------

fn main() -> Result<()> {
    esp_idf_svc::sys::link_patches();
    esp_idf_svc::log::EspLogger::initialize_default();

    println!("[boot] auto-watering v{FIRMWARE_VERSION}");

    let mut peripherals = Peripherals::take()?;

    // ADC 初始化（土壤 GPIO33）
    let adc_config = AdcConfig::new().resolution(esp_idf_svc::hal::adc::config::Resolution::Bits12);
    let adc1 = ADC1::new(peripherals.adc1)?;
    let moisture_pin = esp_idf_svc::hal::adc::AdcChannelDriver::new(adc1, peripherals.pins.gpio33, &adc_config)?;

    // 水位/泵/继电器 GPIO
    let level_pin = PinDriver::input(peripherals.pins.gpio25)?;
    let pump_pin = PinDriver::output(peripherals.pins.gpio26)?;

    // 电池采样：GPIO39（VN 脚，经 100k×2 分压接 BAT+）
    // GPIO39 是 ADC1_CH3，输入无内部上拉，需外部分压
    let battery_pin = esp_idf_svc::hal::adc::AdcChannelDriver::new(adc1, peripherals.pins.gpio39, &adc_config)?;

    // OLED（无屏自动降级）
    let i2c = I2cDriver::new(
        peripherals.i2c0,
        I2cPins::new(peripherals.pins.gpio21, peripherals.pins.gpio22),
        &I2cConfig::new().baudrate(Hertz(400_000)),
    )?;
    let mut oled = display::init(i2c);

    // NVS：浇花计数持久化 + WiFi 共用同一默认分区
    let nvs_partition = esp_idf_svc::nvs::EspDefaultNvsPartition::take()?;
    let storage = NvsStorage::new(nvs_partition.clone())?;

    // WiFi（凭据编译期注入；未设置则纯串口模式，无网页/OTA/天气）
    let (wifi_handle, ip) = match (
        option_env!("WIFI_SSID"),
        option_env!("WIFI_PASS"),
    ) {
        (Some(ssid), Some(pass)) => match wifi::connect(
            peripherals.modem,
            ssid,
            pass,
            nvs_partition.clone(),
        ) {
            Ok(w) => {
                let ip = w.wifi().sta_netif().get_ip_info().map(|i| i.ip.to_string())?;
                println!("[wifi] connected, ip {ip}");
                (Some(w), ip)
            }
            Err(e) => {
                println!("[wifi] connect failed: {e:#}");
                (None, String::new())
            }
        },
        _ => {
            println!("[wifi] no credentials, serial-only mode");
            (None, String::new())
        }
    };

    // NTP 时间（失败不致命，日期跨天重置用开机时钟兜底）
    let _sntp = Sntp::new_default()
        .map(|sntp| sntp)
        .map_err(|e| println!("[sntp] failed: {e}"));

    // 位置 + 天气（IP 定位，免费无 key；失败不致命）
    let mut location = None;
    let mut weather = None;
    if let Some(_) = wifi_handle {
        match weather::locate() {
            Ok(loc) => {
                println!("[weather] located: {} ({:.3},{:.3})", loc.city, loc.lat, loc.lon);
                location = Some(loc);
            }
            Err(e) => println!("[weather] locate failed: {e:#}"),
        }
        if let Some(loc) = &location {
            match weather::fetch(loc.lat, loc.lon) {
                Ok(w) => {
                    println!("[weather] {} {} {:.1}°C rain {:.1}mm", w.desc, w.code, w.temp_c, w.rain_mm);
                    weather = Some(w);
                }
                Err(e) => println!("[weather] fetch failed: {e:#}"),
            }
        }
    }

    // 组装控制器（状态机 + 共享泵 + NVS）
    let clock = EspClock(Instant::now());
    let pump_shared = Arc::new(Mutex::new(IdfPump { pin: pump_pin }));
    let pump_mode = Arc::new(Mutex::new(PumpMode::Auto));
    let mut controller = Controller::new(
        clock,
        EspMoisture { pin: moisture_pin },
        EspWaterLevel { pin: level_pin },
        SharedPump { inner: pump_shared.clone() },
        storage,
        WateringConfig::default(),
    );

    // 网页（含 OTA 与泵控制）
    let state = Arc::new(Mutex::new(Snapshot::default()));
    let ota_progress = Arc::new(Mutex::new(web::OtaProgress::default()));
    let mut _web_server = None;
    if wifi_handle.is_some() {
        match web::start(state.clone(), ota_progress.clone(), pump_mode.clone()) {
            Ok(s) => _web_server = Some(s),
            Err(e) => println!("[web] failed: {e:#}"),
        }
    }

    // 串口控制台线程（ota/status/pump/reboot/fetch）
    let console_state = state.clone();
    let console_pump_mode = pump_mode.clone();
    let _console = std::thread::Builder::new()
        .stack_size(12 * 1024)
        .spawn(move || console_task(console_state, console_pump_mode));

    // 主循环
    let mut awake_deadline = Instant::now() + Duration::from_secs(AWAKE_WINDOW_SECS);
    loop {
        // 1) 控制状态机（Auto 模式）或直接驱动泵（手动模式）
        let mode = *pump_mode.lock().unwrap();
        let action = match mode {
            PumpMode::Auto => controller.update(),
            PumpMode::ManualOn | PumpMode::ManualOff => {
                pump_shared.lock().unwrap().set_on(mode == PumpMode::ManualOn);
                Action::None
            }
        };

        // 2) 读电池（分压后 ×2）
        let raw_batt = battery_pin.read().ok();
        let (battery_v, battery_pct) = raw_batt.map(|raw| {
            let v = raw as f32 / 4095.0 * 3.3 * BATTERY_DIVIDER_RATIO;
            let pct = ((v - BATTERY_V_MIN) / (BATTERY_V_MAX - BATTERY_V_MIN) * 100.0) as i32;
            (v, pct.clamp(0, 100))
        }).map(|(v, p)| (Some(v), Some(p))).unwrap_or((None, None));

        // 3) 更新全局快照（网页/串口读这个）
        {
            let mut s = state.lock().unwrap();
            s.uptime_s = EspClock(Instant::now()).now().unwrap_or_else(|| Duration::from_secs(0)).as_secs();
            s.moisture = controller.last_moisture();
            s.level = if controller.last_level() == WaterLevel::Low { "Low" } else { "Normal" }.into();
            s.state = if mode != PumpMode::Auto {
                "手动".to_string()
            } else {
                format!("{:?}", controller.state())
            };
            s.pump_on = pump_shared.lock().unwrap().is_on();
            s.pump_manual = mode != PumpMode::Auto;
            s.daily_count = controller.daily_count();
            s.daily_limit = 5;
            s.wifi_ok = wifi_handle.is_some();
            if let Some(loc) = &location {
                s.city = loc.city.clone();
            }
            if let Some(w) = &weather {
                s.weather_desc = w.desc.clone();
                s.temp_c = Some(w.temp_c);
                s.rain_mm = Some(w.rain_mm);
            }
            s.battery_v = battery_v;
            s.battery_pct = battery_pct;
        }

        // 4) OLED 刷新
        if let Some(d) = oled.as_mut() {
            display::draw(
                d,
                controller.last_moisture(),
                controller.last_level(),
                controller.state() == WateringState::Watering,
                controller.daily_count(),
                5,
            );
        }

        if action != Action::None {
            println!(
                "[main] action={action:?} state={:?} moisture={:.2} count={}",
                controller.state(),
                controller.last_moisture(),
                controller.daily_count()
            );
        }

        // 5) 睡眠条件：常开模式直接跳过；深度睡眠开启时，醒着窗口过后
        //    且非浇水、非手动 → 深度睡眠 SLEEP_SECS。
        if DEEP_SLEEP_ENABLED
            && Instant::now() >= awake_deadline
            && controller.state() != WateringState::Watering
            && *pump_mode.lock().unwrap() == PumpMode::Auto
        {
            println!("[main] deep sleep {SLEEP_SECS}s");
            unsafe { esp_deep_sleep(SLEEP_SECS as u64 * 1_000_000) };
        }

        thread::sleep(Duration::from_millis(1000));
    }
}

// ---------------------------------------------------------------------------
// 串口控制台：ota <url> / status / pump on|off|auto / reboot / fetch <url>
// ---------------------------------------------------------------------------

fn console_task(state: Arc<Mutex<Snapshot>>, pump_mode: Arc<Mutex<PumpMode>>) {
    let mut buf = String::new();
    loop {
        buf.clear();
        // 逐行读 stdin（esp-idf-svc std 环境）
        if std::io::stdin().read_line(&mut buf).is_err() {
            thread::sleep(Duration::from_millis(500));
            continue;
        }
        let line = buf.trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        match parts.next().unwrap_or("") {
            "status" => println!("{}", serde_json::to_string(&*state.lock().unwrap()).unwrap_or_default()),
            "reboot" => unsafe { esp_restart() },
            "pump" => match parts.next() {
                Some("on") => {
                    let s = state.lock().unwrap();
                    if s.level == "Low" {
                        println!("[console] pump ON denied: water level LOW");
                    } else {
                        drop(s);
                        *pump_mode.lock().unwrap() = PumpMode::ManualOn;
                        println!("[console] pump -> manual ON");
                    }
                }
                Some("off") => {
                    *pump_mode.lock().unwrap() = PumpMode::ManualOff;
                    println!("[console] pump -> manual OFF");
                }
                Some("auto") => {
                    *pump_mode.lock().unwrap() = PumpMode::Auto;
                    println!("[console] pump -> auto");
                }
                _ => println!("[console] usage: pump on|off|auto"),
            },
            "ota" => {
                let Some(url) = parts.next() else {
                    println!("[console] usage: ota <url>");
                    continue;
                };
                match ota_update::update_from_url(url, |_, _| {}) {
                    Ok(()) => {
                        println!("[console] ota success, rebooting");
                        thread::sleep(Duration::from_secs(1));
                        unsafe { esp_restart() };
                    }
                    Err(e) => println!("[console] ota failed: {e:#}"),
                }
            }
            "fetch" => {
                let Some(url) = parts.next() else {
                    println!("[console] usage: fetch <url>");
                    continue;
                };
                match weather::fetch_url(url) {
                    Ok((status, body)) => println!("[console] HTTP {status}:\n{body}"),
                    Err(e) => println!("[console] fetch failed: {e:#}"),
                }
            }
            "help" | _ => {
                println!(
                    "commands: status | pump on|off|auto | ota <url> | reboot | fetch <url>"
                )
            }
        }
    }
}
