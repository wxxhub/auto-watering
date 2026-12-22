//! 自动浇花固件 v0.4.5「远程调试 + 动态休眠 + 土壤校准版」（esp-idf-svc / std 版）
//!
//! 接线（底板 v2.7）：
//!   - 土壤湿度传感器 AOUT → GPIO33（ADC1_CH5，11dB 衰减，12 位）
//!   - 水位开关（浮子开关） → GPIO25（内部上拉；高=正常，低=缺水）
//!   - 泵/继电器控制       → GPIO26（高=开泵，上电默认关）
//!   - OLED SSD1306        → SDA=GPIO21 / SCL=GPIO22（可选）
//!   - 电池电压监测         → GPIO39（VN 脚）：BAT+ 经 100k/100k 分压接入，
//!                          eFuse 线性校准读数×2 即电池电压；未接线时显示为空
//!
//! 联网功能（WiFi 凭据经编译环境变量注入，未设置则纯串口模式）：
//!   WIFI_SSID / WIFI_PASS   WiFi 名称与密码（2.4G）
//!   WEATHER_LAT / WEATHER_LON  天气查询坐标（默认自动定位）
//!
//! 设备网页：http://192.168.31.250:8080/
//!   - 状态页 /、JSON API /api/status、实时日志 /api/logs
//!   - 水泵手动控制 /pump?cmd=on|off|auto
//!   - 远程配置 /config?pump_duration=30&raw_dry=...&raw_wet=...&sleep_enabled=0|1&sleep_secs=1800&awake_secs=60&hold_awake=0|1&modem_sleep=0|1
//!   - 远程重启 /reboot、测试深睡 /sleep_now?secs=60、OTA 升级 /update?url=...

mod display;
mod ota_update;
mod web;
mod weather;
mod wifi;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use esp_idf_svc::hal::adc::attenuation::adc_atten_t_ADC_ATTEN_DB_11;
use esp_idf_svc::hal::adc::oneshot::config::{AdcChannelConfig, Calibration};
use esp_idf_svc::hal::adc::oneshot::{AdcChannelDriver, AdcDriver};
use esp_idf_svc::hal::adc::{Resolution, ADC1};
use esp_idf_svc::hal::delay::BLOCK;
use esp_idf_svc::hal::gpio::{Gpio25, Input, PinDriver, Pull};
use esp_idf_svc::hal::i2c::{I2cConfig, I2cDriver};
use esp_idf_svc::hal::ledc::config::TimerConfig as LedcTimerConfig;
use esp_idf_svc::hal::ledc::{LedcDriver, LedcTimerDriver, Resolution as LedcResolution};
use esp_idf_svc::hal::peripherals::Peripherals;
use esp_idf_svc::hal::prelude::*;
use esp_idf_svc::mqtt::client::{EspMqttClient, EventPayload, MqttClientConfiguration, QoS};
use esp_idf_svc::nvs::{EspDefaultNvsPartition, EspNvs};
use esp_idf_svc::wifi::{BlockingWifi, EspWifi};

use watering_core::{
    Clock, Controller, NonVolatileStorage, PersistedState, Pump, SoilMoistureSensor, WaterLevel,
    WaterLevelSensor, WateringConfig,
};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const WIFI_SSID: Option<&str> = option_env!("WIFI_SSID");
const WIFI_PASS: Option<&str> = option_env!("WIFI_PASS");

/// 深度睡眠默认时长（秒）：白天 30 分钟醒一次；夜间（21:00~07:00）自动拉长到 2 小时降频省电。
const DEFAULT_SLEEP_SECS: u64 = 30 * 60;
const NIGHT_SLEEP_SECS: u64 = 2 * 3600;
/// 默认 MQTT 上报地址（可在网页或 /config?mqtt_url=... 动态修改并存 NVS；留空即关闭 MQTT）。
const DEFAULT_MQTT_URL: &str = "mqtt://192.168.31.251:1883";
/// 默认单次脉冲浇水时长（秒）、脉冲间隔散热/渗透时长（秒）、单次脉冲次数、每日最多浇水次数、水泵 PWM 功率上限（%）。
const DEFAULT_PUMP_DURATION_SECS: u64 = 15;
const DEFAULT_PULSE_PAUSE_SECS: u64 = 20;
const DEFAULT_PULSE_COUNT: u64 = 20;
const DEFAULT_DAILY_LIMIT: u64 = 10;
const DEFAULT_PUMP_POWER_PCT: u64 = 65;
const DEFAULT_PUMP_FREQ_HZ: u64 = 20000;
const DEFAULT_PUMP_KICK_PCT: u64 = 70;
/// 默认自动浇水湿度阈值（百分比 10~90，可在网页或 /config?moisture_threshold=35 动态修改并存 NVS）。
const DEFAULT_MOISTURE_THRESHOLD_PCT: u64 = 35;
/// 默认允许自动浇水的白天时段（北京时间，左闭右开；0~0 表示按季节日照自动匹配：冬11~2月 08:00~16:00，其余3~10月 07:00~17:00；0~24 表示全天允许）。
const DEFAULT_WATER_START_HOUR: u64 = 0;
const DEFAULT_WATER_END_HOUR: u64 = 0;

/// 由北京时间 Unix 秒数计算 (月份 1..=12, 小时 0..=23)，基于 Howard Hinnant 历法公式。
fn bj_month_hour(unix_s: u64) -> (u8, u8) {
    let bj = unix_s + 8 * 3600;
    let hour = ((bj % 86400) / 3600) as u8;
    let z = (bj / 86400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (m as u8, hour)
}

/// 根据配置与当前季节日照计算当前生效的白天浇水窗口 (start_h, end_h)。
fn effective_water_window(start_h: u8, end_h: u8, month: u8) -> (u8, u8) {
    if start_h == 0 && end_h == 0 {
        // 冬季日照短（11~2月）：08:00~16:00；春夏秋日照长（3~10月）：07:00~17:00
        if matches!(month, 11 | 12 | 1 | 2) {
            (8, 16)
        } else {
            (7, 17)
        }
    } else {
        (start_h, end_h)
    }
}
/// 每次唤醒的默认醒着窗口（秒）。
const DEFAULT_AWAKE_WINDOW_SECS: u64 = 60;
/// OLED 自动息屏超时（秒）：开机/按键/浇水/网页访问后亮屏 30 秒自动熄灭。
const OLED_TIMEOUT_SECS: u64 = 30;

/// 土壤湿度默认标定值（12 位 ADC 原始值），可通过网页一键校准并写入 NVS。
const DEFAULT_MOISTURE_RAW_DRY: u16 = 3100;
const DEFAULT_MOISTURE_RAW_WET: u16 = 1800;

/// 电池分压比：
/// - 主板 J6 (GPIO39)：接 Solar Energy Manager C 的 J12.V_BAT（4.7k/10k 分压，戴维南等效 0.6803×/3.2kΩ）
///   再经主板 J6 的 100k/100k 二次分压，总系数 = (14.7/10) × (203.2/200) × 2 = 2.987；
///   4.20V 满电时 GPIO39 仅 1.41V，完美落在老款 ESP32 ADC 0.15~2.45V 线性黄金区！
/// - 扩展口 J10 Pin12 (GPIO36 / VP)：兼容直连 J12.V_BAT（4.7k/10k 分压，系数 1.47，>3.6V 时会受 ESP32 ADC 2.45V 上限压缩）。
const BATTERY_DIVIDER_J6: f32 = 2.987;
const BATTERY_DIVIDER_J12: f32 = 1.47;
/// 低于此电压视为未接线（悬空脚噪声兜底）。
const BATTERY_NOT_WIRED_V: f32 = 1.0;
/// 电池健康保护阈值（仅放电态生效）：<3.40V 禁泵，<3.25V 持续 30s 触发软关机。
const BATTERY_PUMP_MIN_V: f32 = 3.40;
const BATTERY_CUTOFF_V: f32 = 3.25;
const BATTERY_FULL_V: f32 = 4.15;
/// 充满后继续展示 FULL 画面时长（秒），超时息屏防 OLED 烧屏。
const FULL_OLED_KEEP_SECS: u64 = 5 * 60;
/// 网页一键预览充电动画默认时长（秒）。
const DEMO_ANIM_SECS: u64 = 20;
/// 土壤电容探头有效 ADC 原始值区间（超出视为探头未接/虚接，拒绝自动抽水）。
const SOIL_RAW_MIN_VALID: u16 = 300;
const SOIL_RAW_MAX_VALID: u16 = 4000;
/// 常驻模式下天气白天刷新间隔（秒）：仅 07:00~19:00 刷新，夜间不拉。
const WEATHER_REFRESH_SECS: u64 = 6 * 3600;
/// MQTT 空闲心跳上报周期（秒）：从 2s 降至 60s 砍掉 97% 射频发包；状态变化（水泵/充电/低电/水位等）仍立刻推送。
const MQTT_HEARTBEAT_SECS: u64 = 60;

/// 离线缓存最大条数（每条 24 字节，48 条 ≈ 1.15 KB，可覆盖 24 小时 30 分钟周期全断网缓存）。
const MAX_PENDING_SAMPLES: usize = 48;
const NVS_PENDING_KEY: &str = "pend_log";

/// 单条断网缓存遥测记录（固定 24 字节小端编码，存入 NVS 跨深睡/掉电不丢）。
#[derive(Clone, Copy, Debug)]
struct PendingSample {
    ts_unix: u64,
    bat_mv: u16,
    bat_pct: u8,
    charge_state: u8, // 0=Discharging, 1=Charging, 2=Full
    moisture_raw: u16,
    moisture_x10: u16, // 0..1000
    flags: u8,         // b0=probe_ok b1=water_ok b2=pump_on b3=low_lock b4=sleep_en b5=chrg b6=done b7=src_j6
    daily_count: u8,
    rssi: i8,
    rst_code: u8,
    wake_code: u8,
    sleep_mins: u16,
    _pad: u8,
}

impl PendingSample {
    const SIZE: usize = 24;

    fn to_bytes(self) -> [u8; Self::SIZE] {
        let mut b = [0u8; Self::SIZE];
        b[0..8].copy_from_slice(&self.ts_unix.to_le_bytes());
        b[8..10].copy_from_slice(&self.bat_mv.to_le_bytes());
        b[10] = self.bat_pct;
        b[11] = self.charge_state;
        b[12..14].copy_from_slice(&self.moisture_raw.to_le_bytes());
        b[14..16].copy_from_slice(&self.moisture_x10.to_le_bytes());
        b[16] = self.flags;
        b[17] = self.daily_count;
        b[18] = self.rssi as u8;
        b[19] = self.rst_code;
        b[20] = self.wake_code;
        b[21..23].copy_from_slice(&self.sleep_mins.to_le_bytes());
        b[23] = self._pad;
        b
    }

    fn from_bytes(b: &[u8]) -> Option<Self> {
        if b.len() != Self::SIZE {
            return None;
        }
        Some(Self {
            ts_unix: u64::from_le_bytes(b[0..8].try_into().ok()?),
            bat_mv: u16::from_le_bytes(b[8..10].try_into().ok()?),
            bat_pct: b[10],
            charge_state: b[11],
            moisture_raw: u16::from_le_bytes(b[12..14].try_into().ok()?),
            moisture_x10: u16::from_le_bytes(b[14..16].try_into().ok()?),
            flags: b[16],
            daily_count: b[17],
            rssi: b[18] as i8,
            rst_code: b[19],
            wake_code: b[20],
            sleep_mins: u16::from_le_bytes(b[21..23].try_into().ok()?),
            _pad: b[23],
        })
    }

    fn to_backfill_json(&self) -> String {
        let chg_str = match self.charge_state {
            1 => "Charging",
            2 => "Full",
            _ => "Discharging",
        };
        let probe_ok = (self.flags & 1) != 0;
        let water_ok = (self.flags & 2) != 0;
        let pump_on = (self.flags & 4) != 0;
        let low_lock = (self.flags & 8) != 0;
        let sleep_en = (self.flags & 16) != 0;
        let chrg_pin = (self.flags & 32) != 0;
        let done_pin = (self.flags & 64) != 0;
        let src = if (self.flags & 128) != 0 { "J6" } else { "J12" };
        let bat_v = if self.bat_mv > 0 {
            format!("{:.3}", self.bat_mv as f32 / 1000.0)
        } else {
            "null".to_string()
        };
        let bat_p = if self.bat_mv > 0 {
            format!("{}", self.bat_pct)
        } else {
            "null".to_string()
        };
        let rssi_s = if self.rssi != 0 {
            format!("{}", self.rssi)
        } else {
            "null".to_string()
        };
        let sleep_s = (self.sleep_mins as u64) * 60;
        format!(
            concat!(
                "{{\"backfill\":true,\"ts_unix\":{},\"version\":\"{}\",",
                "\"battery\":{{\"voltage\":{},\"percent\":{},\"charge_state\":\"{}\",",
                "\"chrg_pin\":{},\"done_pin\":{},\"low_lock\":{},\"src\":\"{}\"}},",
                "\"moisture\":{:.3},\"moisture_raw\":{},\"probe_ok\":{},",
                "\"level\":\"{}\",\"pump_on\":{},\"daily_count\":{},\"daily_limit\":5,",
                "\"rssi\":{},\"uptime_s\":20,",
                "\"sleep\":{{\"enabled\":{},\"sleep_secs\":{},\"modem_sleep\":true}},",
                "\"state\":\"Sleeping({}s)\",\"reset_reason\":\"rst={}, wake={}\"}}"
            ),
            self.ts_unix,
            VERSION,
            bat_v,
            bat_p,
            chg_str,
            chrg_pin,
            done_pin,
            low_lock,
            src,
            self.moisture_x10 as f32 / 1000.0,
            self.moisture_raw,
            probe_ok,
            if water_ok { "Normal" } else { "Low" },
            pump_on,
            self.daily_count,
            rssi_s,
            sleep_en,
            sleep_s,
            sleep_s,
            self.rst_code,
            self.wake_code,
        )
    }
}

fn load_pending_samples(nvs_part: &EspDefaultNvsPartition) -> Vec<PendingSample> {
    let Ok(nvs) = EspNvs::new(nvs_part.clone(), "watering", false) else {
        return Vec::new();
    };
    let Ok(Some(len)) = nvs.blob_len(NVS_PENDING_KEY) else {
        return Vec::new();
    };
    if len == 0 || len > MAX_PENDING_SAMPLES * PendingSample::SIZE || len % PendingSample::SIZE != 0 {
        return Vec::new();
    }
    let mut buf = vec![0u8; len];
    if nvs.get_blob(NVS_PENDING_KEY, &mut buf).ok().flatten().is_none() {
        return Vec::new();
    }
    buf.chunks_exact(PendingSample::SIZE)
        .filter_map(PendingSample::from_bytes)
        .collect()
}

fn save_pending_samples(nvs_part: &EspDefaultNvsPartition, items: &[PendingSample]) {
    let Ok(mut nvs) = EspNvs::new(nvs_part.clone(), "watering", true) else {
        return;
    };
    if items.is_empty() {
        let _ = nvs.remove(NVS_PENDING_KEY);
        return;
    }
    let start = items.len().saturating_sub(MAX_PENDING_SAMPLES);
    let mut buf = Vec::with_capacity((items.len() - start) * PendingSample::SIZE);
    for s in &items[start..] {
        buf.extend_from_slice(&s.to_bytes());
    }
    let _ = nvs.set_blob(NVS_PENDING_KEY, &buf);
}

/// 远程日志环形缓冲区最大行数。
const LOG_RING_CAPACITY: usize = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChargeState {
    Discharging,
    Charging,
    Full,
}

impl ChargeState {
    pub fn as_str(self) -> &'static str {
        match self {
            ChargeState::Discharging => "Discharging",
            ChargeState::Charging => "Charging",
            ChargeState::Full => "Full",
        }
    }
}

// ---------------------------------------------------------------------------
// 远程日志环形缓冲区（同时打印到串口 + 保存到内存供 /api/logs 查看）
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct LogRing {
    inner: Arc<Mutex<VecDeque<String>>>,
    boot: Instant,
}

impl LogRing {
    fn new(boot: Instant) -> Self {
        Self {
            inner: Arc::new(Mutex::new(VecDeque::with_capacity(LOG_RING_CAPACITY))),
            boot,
        }
    }

    pub fn push(&self, msg: impl AsRef<str>) {
        let s = msg.as_ref();
        println!("{s}");
        let line = format!("[{:>5}s] {s}", self.boot.elapsed().as_secs());
        if let Ok(mut q) = self.inner.lock() {
            if q.len() >= LOG_RING_CAPACITY {
                q.pop_front();
            }
            q.push_back(line);
        }
    }

    pub fn dump(&self) -> String {
        self.inner
            .lock()
            .map(|q| q.iter().cloned().collect::<Vec<_>>().join("\n"))
            .unwrap_or_default()
    }
}

// ---------------------------------------------------------------------------
// 远程可调运行参数（通过网页 /config 修改，主循环消费并落盘 NVS）
// ---------------------------------------------------------------------------

#[derive(Clone, Default)]
pub struct ConfigUpdate {
    pub pump_duration_s: Option<u64>,
    pub pulse_pause_s: Option<u64>,
    pub pulse_count: Option<u32>,
    pub daily_limit: Option<u32>,
    pub pump_power_pct: Option<u8>,
    pub pump_freq_hz: Option<u16>,
    pub pump_kick_pct: Option<u8>,
    pub raw_dry: Option<u16>,
    pub raw_wet: Option<u16>,
    pub sleep_enabled: Option<bool>,
    pub sleep_secs: Option<u64>,
    pub awake_secs: Option<u64>,
    pub modem_sleep: Option<bool>,
    /// 临时保持唤醒（仅本次上电有效，方便远程调试/OTA）
    pub hold_awake: Option<bool>,
    /// 立即测试深睡 N 秒（不改默认配置，用来验证 UPS 充放电板是否 32s 断电）
    pub sleep_now_secs: Option<u64>,
    /// 远程控制 OLED 亮屏(true) / 息屏(false)
    pub oled_wake: Option<bool>,
    /// 远程触发浇花充电动画预览 N 秒（0~100% 演示成长）
    pub oled_demo_secs: Option<u64>,
    /// 启用 J10 IO34 硬件 VIN 分压充电检测（需 100k+100k 分压接 VIN）
    pub vin_gpio: Option<bool>,
    /// OLED 方向模式：0=正常, 1=水平镜像(默认), 2=倒180°, 3=180°+镜像
    pub oled_mode: Option<u8>,
    /// MQTT 上报地址（如 mqtt://192.168.31.251:1883；空字符串表示关闭上报）
    pub mqtt_url: Option<String>,
    /// 自动浇水土壤湿度阈值（百分比 10~90）
    pub moisture_threshold_pct: Option<u8>,
    /// 允许自动浇水起止小时（北京时间 0~24，左闭右开；起止相等表示全天允许）
    pub water_start_h: Option<u8>,
    pub water_end_h: Option<u8>,
    /// 夜间深睡时长（秒；21:00~07:00 生效，0 表示与白天一致）
    pub night_sleep_secs: Option<u64>,
}

// ---------------------------------------------------------------------------
// 共享状态快照（主循环写，网页/天气线程读）
// ---------------------------------------------------------------------------

#[derive(Clone, Default)]
pub struct Snapshot {
    pub moisture: f32,
    pub moisture_raw: u16,
    pub probe_ok: bool,
    pub raw_dry: u16,
    pub raw_wet: u16,
    pub level: String,
    pub state: String,
    pub pump_on: bool,
    pub daily_count: u32,
    pub daily_limit: u32,
    pub uptime_s: u64,
    pub ip: String,
    pub wifi_ok: bool,
    pub rssi: Option<i32>,
    pub version: &'static str,
    pub ota_slot: String,
    pub reset_reason: String,
    pub city: String,
    pub weather_desc: String,
    pub temp_c: Option<f32>,
    pub rain_mm: Option<f32>,
    /// 电池电压（V），未接线为 None
    pub battery_v: Option<f32>,
    /// 电池电量百分比（按 3.0~4.2V 锂电曲线估算）
    pub battery_pct: Option<u8>,
    /// 充电状态："Discharging" | "Charging" | "Full"
    pub charge_state: String,
    /// 是否因低电（<3.40V）锁定水泵
    pub batt_low_lock: bool,
    /// 是否启用 J10 IO34/IO35 硬件 CHRG/DONE 充电检测
    pub vin_gpio: bool,
    /// 硬件 CHRG(IO34) / DONE(IO35) 原始电平（用于接线自检）
    pub chrg_pin: bool,
    pub done_pin: bool,
    /// 电池电压采样来源："J6" | "J12" | "none"
    pub batt_src: String,
    /// 水泵处于手动模式（非自动浇花控制）
    pub pump_manual: bool,
    /// 每次脉冲开泵时间（秒）、脉冲间歇散热时长（秒）、单次浇水脉冲次数、当前会话已完成脉冲数、PWM 功率上限（%）
    pub pump_duration_s: u64,
    pub pulse_pause_s: u64,
    pub pulse_count: u32,
    pub session_pulses_done: u32,
    pub pump_power_pct: u8,
    pub pump_freq_hz: u16,
    pub pump_kick_pct: u8,
    /// 是否因上一次欠压重启 (rst=9) 触发本轮自动开泵熔断锁
    pub brownout_lock: bool,
    /// 最近一次开泵的电池压降统计（监控电机负载/憋压波动）
    pub pump_v_pre: Option<f32>,
    pub pump_v_min: Option<f32>,
    pub pump_v_steady: Option<f32>,
    pub pump_v_drop_mv: Option<i32>,
    /// 休眠配置与实时倒计时
    pub sleep_enabled: bool,
    pub sleep_secs: u64,
    pub night_sleep_secs: u64,
    pub awake_secs: u64,
    pub modem_sleep: bool,
    pub hold_awake: bool,
    pub sleep_in_s: Option<u64>,
    pub mqtt_url: String,
    pub moisture_threshold_pct: u8,
    pub water_start_h: u8,
    pub water_end_h: u8,
    pub oled_on: bool,
    pub oled_mode: u8,
}

// ---------------------------------------------------------------------------
// 时钟：基于 NTP 校准后的系统绝对时间（Unix epoch）。
// ---------------------------------------------------------------------------

struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Duration {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or(Duration::ZERO)
    }
}

// ---------------------------------------------------------------------------
// 真机 HAL：ADC / GPIO
// ---------------------------------------------------------------------------

struct SoilCal {
    raw_dry: AtomicU16,
    raw_wet: AtomicU16,
    last_raw: AtomicU16,
    probe_ok: AtomicBool,
}

struct IdfSoil {
    channel: AdcChannelDriver<'static, esp_idf_svc::hal::gpio::Gpio33, Arc<AdcDriver<'static, ADC1>>>,
    cal: Arc<SoilCal>,
}

impl SoilMoistureSensor for IdfSoil {
    fn read_moisture(&mut self) -> f32 {
        // 8 次采样平均，抑制 ADC 抖动
        let mut sum: u32 = 0;
        let mut ok_n: u32 = 0;
        for _ in 0..8 {
            if let Ok(r) = self.channel.read_raw() {
                sum += r as u32;
                ok_n += 1;
            }
        }
        let dry = self.cal.raw_dry.load(Ordering::Relaxed);
        let wet = self.cal.raw_wet.load(Ordering::Relaxed);
        let raw = if ok_n > 0 { (sum / ok_n) as u16 } else { 0 };
        self.cal.last_raw.store(raw, Ordering::Relaxed);
        // 探头防呆：悬空/短路（raw < 300 或 > 4000）视为异常，返回 1.0 禁止自动误抽水
        if !(SOIL_RAW_MIN_VALID..=SOIL_RAW_MAX_VALID).contains(&raw) {
            self.cal.probe_ok.store(false, Ordering::Relaxed);
            return 1.0;
        }
        self.cal.probe_ok.store(true, Ordering::Relaxed);
        if dry <= wet {
            return 0.0;
        }
        let clamped = raw.clamp(wet, dry);
        let ratio = (dry - clamped) as f32 / (dry - wet) as f32;
        ratio.clamp(0.0, 1.0)
    }
}

struct SharedSoil {
    inner: Arc<Mutex<IdfSoil>>,
}

impl SoilMoistureSensor for SharedSoil {
    fn read_moisture(&mut self) -> f32 {
        self.inner.lock().unwrap().read_moisture()
    }
}

struct IdfWater {
    pin: PinDriver<'static, Gpio25, Input>,
}

impl WaterLevelSensor for IdfWater {
    fn read_level(&mut self) -> WaterLevel {
        // 高电平 = 水位正常；低电平 = 缺水
        if self.pin.is_high() {
            WaterLevel::Normal
        } else {
            WaterLevel::Low
        }
    }
}

struct IdfPump {
    pwm: LedcDriver<'static>,
    power_pct: Arc<AtomicU8>,
    kick_pct: Arc<AtomicU8>,
    on: bool,
}

fn set_ledc_timer0_freq(freq_hz: u32) -> bool {
    unsafe {
        if esp_idf_svc::sys::ledc_set_freq(
            esp_idf_svc::sys::ledc_mode_t_LEDC_LOW_SPEED_MODE,
            esp_idf_svc::sys::ledc_timer_t_LEDC_TIMER_0,
            freq_hz,
        ) == 0
        {
            return true;
        }
        esp_idf_svc::sys::ledc_set_freq(
            esp_idf_svc::sys::ledc_mode_t_LEDC_HIGH_SPEED_MODE,
            esp_idf_svc::sys::ledc_timer_t_LEDC_TIMER_0,
            freq_hz,
        ) == 0
    }
}

/// 18650 真实非线性放电曲线（3.25V 软关机对齐 0%，4.15V 对齐 100%）+ 充电虚高补偿。
fn voltage_to_pct(v: f32, state: ChargeState) -> u8 {
    if state == ChargeState::Full {
        return 100;
    }
    let eff_v = if state == ChargeState::Charging {
        // 轻度充电补偿（-0.02V）：兼容弱光太阳能与 Type-C，避免黄昏切态时百分比跳变过大
        v - 0.02
    } else {
        v
    };
    const PTS: [(f32, f32); 8] = [
        (3.25, 0.0),
        (3.40, 8.0),
        (3.55, 20.0),
        (3.70, 40.0),
        (3.85, 62.0),
        (4.00, 82.0),
        (4.10, 94.0),
        (4.15, 100.0),
    ];
    let pct = if eff_v <= PTS[0].0 {
        0.0
    } else if eff_v >= PTS[PTS.len() - 1].0 {
        100.0
    } else {
        let mut out = 0.0;
        for w in PTS.windows(2) {
            let (v0, p0) = w[0];
            let (v1, p1) = w[1];
            if eff_v >= v0 && eff_v <= v1 {
                out = p0 + (eff_v - v0) / (v1 - v0) * (p1 - p0);
                break;
            }
        }
        out
    };
    let u = pct.round().clamp(0.0, 100.0) as u8;
    if state == ChargeState::Charging {
        // 真正充满由 DONE 硬件信号确认，充电中封顶 99% 防抢跑
        u.min(99)
    } else {
        u
    }
}

/// 电池电压监测：主板 J6 (GPIO39 接 J12.V_BAT 二次分压, ×2.987) 优先，兼容 J10 Pin12 (GPIO36/VP, ×1.47)。
struct IdfBattery {
    ch_j6: AdcChannelDriver<'static, esp_idf_svc::hal::gpio::Gpio39, Arc<AdcDriver<'static, ADC1>>>,
    ch_j12: AdcChannelDriver<'static, esp_idf_svc::hal::gpio::Gpio36, Arc<AdcDriver<'static, ADC1>>>,
}

impl IdfBattery {
    /// 返回 (电池电压 V, 来源 "J6"/"J12")。未接线（两路均 <1.0V）返回 None。
    fn read(&mut self) -> Option<(f32, &'static str)> {
        let mut sum_j6: u32 = 0;
        let mut ok_j6: u32 = 0;
        for _ in 0..8 {
            if let Ok(mv) = self.ch_j6.read() {
                sum_j6 += mv as u32;
                ok_j6 += 1;
            }
        }
        if ok_j6 > 0 {
            let v = sum_j6 as f32 / ok_j6 as f32 / 1000.0 * BATTERY_DIVIDER_J6;
            if v >= BATTERY_NOT_WIRED_V {
                return Some((v, "J6"));
            }
        }
        let mut sum_j12: u32 = 0;
        let mut ok_j12: u32 = 0;
        for _ in 0..8 {
            if let Ok(mv) = self.ch_j12.read() {
                sum_j12 += mv as u32;
                ok_j12 += 1;
            }
        }
        if ok_j12 > 0 {
            let v = sum_j12 as f32 / ok_j12 as f32 / 1000.0 * BATTERY_DIVIDER_J12;
            if v >= BATTERY_NOT_WIRED_V {
                return Some((v, "J12"));
            }
        }
        None
    }
}

/// 电池滑动平均滤波 + 充放电状态自动识别（支持 Seengreat J12 CHRG/DONE 硬件检测 + 纯软件趋势回退）。
struct BatteryTracker {
    smooth: VecDeque<f32>,
    history: VecDeque<(u64, f32)>,
    state: ChargeState,
    blank_until_s: u64,
    peak_v: f32,
    last_rise_s: u64,
}

impl BatteryTracker {
    fn new() -> Self {
        Self {
            smooth: VecDeque::with_capacity(8),
            history: VecDeque::with_capacity(160),
            state: ChargeState::Discharging,
            blank_until_s: 0,
            peak_v: 0.0,
            last_rise_s: 0,
        }
    }

    /// 停泵或息屏后调用：清空电压窗口并屏蔽趋势判定 `secs` 秒，彻底屏蔽负载卸载回弹。
    fn blank(&mut self, now_s: u64, secs: u64) {
        self.history.clear();
        self.blank_until_s = self.blank_until_s.max(now_s + secs);
    }

    /// `hw_state`: Some(ChargeState) 表示已启用 IO34(CHRG)/IO35(DONE) 硬件精确检测。
    fn update(
        &mut self,
        now_s: u64,
        raw: Option<(f32, &'static str)>,
        hw_state: Option<ChargeState>,
    ) -> (Option<(f32, u8)>, ChargeState, &'static str) {
        let (v_avg_opt, src) = match raw {
            Some((raw_v, src)) => {
                if self.smooth.len() >= 8 {
                    self.smooth.pop_front();
                }
                self.smooth.push_back(raw_v);
                let v_avg = self.smooth.iter().sum::<f32>() / self.smooth.len() as f32;
                (Some(v_avg), src)
            }
            None => (None, "none"),
        };

        if let Some(st) = hw_state {
            self.state = st;
            let bat = v_avg_opt.map(|v| (v, voltage_to_pct(v, self.state)));
            return (bat, self.state, src);
        }

        let Some(v_avg) = v_avg_opt else {
            self.state = ChargeState::Discharging;
            return (None, ChargeState::Discharging, "none");
        };

        // 卸载回弹屏蔽期内只更新滤波值，不写入趋势历史
        if now_s < self.blank_until_s {
            let pct = voltage_to_pct(v_avg, self.state);
            return (Some((v_avg, pct)), self.state, src);
        }

        self.history.push_back((now_s, v_avg));
        while let Some(&(ts, _)) = self.history.front() {
            if now_s.saturating_sub(ts) > 300 {
                self.history.pop_front();
            } else {
                break;
            }
        }

        let mut min_v = v_avg;
        let mut max_v = v_avg;
        for &(_, hv) in &self.history {
            if hv < min_v {
                min_v = hv;
            }
            if hv > max_v {
                max_v = hv;
            }
        }

        match self.state {
            ChargeState::Discharging => {
                if v_avg >= 4.16 {
                    self.state = ChargeState::Full;
                    self.peak_v = v_avg;
                    self.last_rise_s = now_s;
                } else if (v_avg - min_v) >= 0.030 && (max_v - v_avg) <= 0.005 {
                    self.state = ChargeState::Charging;
                    self.peak_v = v_avg;
                    self.last_rise_s = now_s;
                }
            }
            ChargeState::Charging => {
                if v_avg >= self.peak_v + 0.004 {
                    self.peak_v = v_avg;
                    self.last_rise_s = now_s;
                }
                if (self.peak_v - v_avg) >= 0.015 {
                    self.state = ChargeState::Discharging;
                    self.history.clear();
                } else if v_avg >= BATTERY_FULL_V
                    && now_s.saturating_sub(self.last_rise_s) >= 120
                {
                    self.state = ChargeState::Full;
                } else if v_avg < 4.14 && now_s.saturating_sub(self.last_rise_s) >= 600 {
                    // 连续 10 分钟电压未再创新高：视为假充电/已拔线，自动退出防锁死亮屏
                    self.state = ChargeState::Discharging;
                    self.history.clear();
                }
            }
            ChargeState::Full => {
                if (self.peak_v - v_avg) >= 0.015 || v_avg < 4.08 {
                    self.state = ChargeState::Discharging;
                    self.history.clear();
                }
            }
        }

        let pct = voltage_to_pct(v_avg, self.state);
        (Some((v_avg, pct)), self.state, src)
    }
}

impl Pump for IdfPump {
    fn set_on(&mut self, on: bool) {
        if on {
            if !self.on {
                // PWM 软启动（可选 kickstart 破静摩擦/滴箭背压后回落巡航功率，既保证转起来又不压垮 5V 升压）
                let target_pct = self.power_pct.load(Ordering::Relaxed).clamp(40, 100) as u32;
                let kick_raw = self.kick_pct.load(Ordering::Relaxed) as u32;
                let max_duty = self.pwm.get_max_duty();
                const START_PCT: u32 = 25;
                if kick_raw > target_pct && kick_raw <= 90 {
                    // 300ms 软爬升到 kick_pct → 维持 400ms 破静阻 → 平滑回落至巡航 target_pct
                    const KSTEPS: u32 = 6;
                    for s in 1..=KSTEPS {
                        let pct = START_PCT + (kick_raw.saturating_sub(START_PCT)) * s / KSTEPS;
                        let _ = self.pwm.set_duty((max_duty * pct) / 100);
                        thread::sleep(Duration::from_millis(50));
                    }
                    thread::sleep(Duration::from_millis(400));
                    let _ = self.pwm.set_duty((max_duty * target_pct) / 100);
                } else {
                    const STEPS: u32 = 10;
                    for s in 1..=STEPS {
                        let pct = START_PCT + (target_pct.saturating_sub(START_PCT)) * s / STEPS;
                        let duty = (max_duty * pct) / 100;
                        let _ = self.pwm.set_duty(duty);
                        if s < STEPS {
                            thread::sleep(Duration::from_millis(60));
                        }
                    }
                }
                self.on = true;
            }
        } else {
            let _ = self.pwm.set_duty(0);
            self.on = false;
        }
    }
    fn is_on(&self) -> bool {
        self.on
    }
}

// ---------------------------------------------------------------------------
// 水泵手动控制
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
pub enum PumpMode {
    Auto,
    /// 手动触发完整脉冲调度（走 Controller Watering/Soak 调度状态机）
    ManualSchedule,
    /// 不走调度的直接开关（持续开泵，仍按 PWM 软启动与安全超时运行）
    DirectOn,
    ManualOff,
}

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
// NVS 持久化存储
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
        let daily_count = self.nvs.get_u64("daily_count").ok().flatten().unwrap_or(0) as u32;
        let day_start_s = self.nvs.get_u64("day_start_s").ok().flatten().unwrap_or(0);
        let last_water_s = self.nvs.get_u64("last_water_s").ok().flatten().unwrap_or(0);
        PersistedState {
            daily_count,
            current_day_start: Duration::from_secs(day_start_s),
            last_water_time: (last_water_s > 0).then(|| Duration::from_secs(last_water_s)),
        }
    }

    fn save(&mut self, state: &PersistedState) {
        let last_s = state.last_water_time.map(|t| t.as_secs()).unwrap_or(0);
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

fn apply_wifi_ps(modem_sleep: bool, logs: &LogRing) {
    let ps = if modem_sleep {
        esp_idf_svc::sys::wifi_ps_type_t_WIFI_PS_MIN_MODEM
    } else {
        esp_idf_svc::sys::wifi_ps_type_t_WIFI_PS_NONE
    };
    unsafe {
        esp_idf_svc::sys::esp_wifi_set_ps(ps);
    }
    logs.push(format!(
        "[wifi] power save = {}",
        if modem_sleep { "MIN_MODEM (省电)" } else { "NONE (全速)" }
    ));
}

// ---------------------------------------------------------------------------
// 串口控制台
// ---------------------------------------------------------------------------

fn console_task(state: Arc<Mutex<Snapshot>>, manual: Arc<Mutex<PumpMode>>, logs: LogRing) {
    use std::io::Read;
    logs.push("[console] commands: ota <url> | status | pump on/off/auto | reboot");
    let mut stdin = std::io::stdin();
    let mut line: Vec<u8> = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        match stdin.read(&mut byte) {
            Ok(1) => {
                if byte[0] == b'\r' {
                    continue;
                }
                if byte[0] == b'\n' {
                    let cmd = String::from_utf8_lossy(&line).trim().to_string();
                    line.clear();
                    if cmd.is_empty() {
                        continue;
                    }
                    logs.push(format!("[console] cmd: {cmd}"));
                    if let Some(url) = cmd.strip_prefix("ota ") {
                        match ota_update::update_from_url(url, |done, total| {
                            if total == 0 || done % (64 * 1024) < 4096 {
                                println!("[console] ota {done}/{total} bytes");
                            }
                        }) {
                            Ok(()) => {
                                logs.push("[console] OTA ok, rebooting");
                                unsafe { esp_idf_svc::sys::esp_restart() };
                            }
                            Err(e) => logs.push(format!("[console] OTA failed: {e:#}")),
                        }
                    } else if cmd == "status" {
                        let s = state.lock().unwrap();
                        let bat = match (s.battery_v, s.battery_pct) {
                            (Some(v), Some(p)) => format!("{v:.2}V/{p}%"),
                            _ => "n/a".to_string(),
                        };
                        println!(
                            "[console] v{VERSION} wifi={} ip={} moisture={:.2}(raw={}) dry/wet={}/{} state={} count={}/{} bat={} sleep={}/{}s uptime={}s",
                            s.wifi_ok, s.ip, s.moisture, s.moisture_raw, s.raw_dry, s.raw_wet,
                            s.state, s.daily_count, s.daily_limit, bat, s.sleep_enabled, s.sleep_secs, s.uptime_s
                        );
                    } else if cmd == "reboot" {
                        unsafe { esp_idf_svc::sys::esp_restart() };
                    } else if let Some(mode) = cmd.strip_prefix("pump ") {
                        let new_mode = match mode.trim() {
                            "on" | "schedule" => PumpMode::ManualSchedule,
                            "direct" => PumpMode::DirectOn,
                            "off" => PumpMode::ManualOff,
                            "auto" => PumpMode::Auto,
                            _ => {
                                println!("[console] usage: pump on|direct|off|auto");
                                continue;
                            }
                        };
                        if matches!(new_mode, PumpMode::ManualSchedule | PumpMode::DirectOn)
                            && state.lock().unwrap().level == "Low"
                        {
                            logs.push("[console] pump ON denied: water level Low");
                        } else {
                            *manual.lock().unwrap() = new_mode;
                            logs.push(format!("[console] pump mode -> {mode}"));
                        }
                    } else {
                        println!("[console] unknown command");
                    }
                } else {
                    line.push(byte[0]);
                    if line.len() > 256 {
                        line.clear();
                    }
                }
            }
            _ => thread::sleep(Duration::from_millis(100)),
        }
    }
}

fn main() -> Result<()> {
    let boot_instant = Instant::now();
    esp_idf_svc::sys::link_patches();
    let logs = LogRing::new(boot_instant);

    let reason = unsafe { esp_idf_svc::sys::esp_reset_reason() };
    let wakeup = unsafe { esp_idf_svc::sys::esp_sleep_get_wakeup_cause() };
    let is_timer_wake = wakeup == esp_idf_svc::sys::esp_sleep_source_t_ESP_SLEEP_WAKEUP_TIMER;
    let brownout_pump_lock = reason == esp_idf_svc::sys::esp_reset_reason_t_ESP_RST_BROWNOUT;
    let reason_str = format!("rst={reason:?}, wake={wakeup:?}");
    logs.push(format!(
        "[boot] watering firmware v{VERSION} ({reason_str})"
    ));
    if brownout_pump_lock {
        logs.push("[safety] BROWNOUT (rst=9) detected -> auto-watering LOCKED this wake to prevent reboot loop!");
    }

    // OTA 回滚保护：若当前运行在 OTA 槽，标记有效
    let mut ota = esp_idf_svc::ota::EspOta::new()?;
    let slot = ota.get_running_slot()?;
    let slot_label = slot.label.to_string();
    logs.push(format!("[ota] running from slot '{slot_label}'"));
    if slot_label.starts_with("ota_") {
        match ota.mark_running_slot_valid() {
            Ok(()) => logs.push("[ota] slot marked valid (rollback disabled)"),
            Err(e) => logs.push(format!("[ota] mark valid skipped ({e})")),
        }
    }
    drop(ota);

    let nvs_partition = EspDefaultNvsPartition::take().context("take default nvs partition")?;

    // 从 NVS 读取用户可配置参数
    let (
        mut pump_dur,
        mut pulse_pause_s,
        mut pulse_count,
        mut daily_limit,
        mut pump_power_pct,
        mut pump_freq_hz,
        mut pump_kick_pct,
        init_raw_dry,
        init_raw_wet,
        mut sleep_enabled,
        mut sleep_secs,
        mut night_sleep_secs,
        mut awake_secs,
        mut modem_sleep,
        mut vin_gpio,
        mut oled_mode,
        mut mqtt_url,
        mut moisture_threshold_pct,
        mut water_start_h,
        mut water_end_h,
    ) = {
        let nvs = EspNvs::new(nvs_partition.clone(), "watering", true)?;
        let mut url_buf = [0u8; 128];
        let saved_url = nvs
            .get_str("mqtt_url", &mut url_buf)
            .ok()
            .flatten()
            .map(|s| s.to_string())
            .unwrap_or_else(|| DEFAULT_MQTT_URL.to_string());
        (
            nvs.get_u64("pump_dur")
                .ok()
                .flatten()
                .unwrap_or(DEFAULT_PUMP_DURATION_SECS)
                .clamp(2, 120),
            nvs.get_u64("pulse_pau")
                .ok()
                .flatten()
                .unwrap_or(DEFAULT_PULSE_PAUSE_SECS)
                .clamp(3, 300),
            nvs.get_u64("pulse_cnt")
                .ok()
                .flatten()
                .unwrap_or(DEFAULT_PULSE_COUNT)
                .clamp(1, 30) as u32,
            nvs.get_u64("day_lim")
                .ok()
                .flatten()
                .unwrap_or(DEFAULT_DAILY_LIMIT)
                .clamp(1, 10) as u32,
            nvs.get_u64("pump_pwr")
                .ok()
                .flatten()
                .unwrap_or(DEFAULT_PUMP_POWER_PCT)
                .clamp(40, 100) as u8,
            nvs.get_u64("pump_hz")
                .ok()
                .flatten()
                .unwrap_or(DEFAULT_PUMP_FREQ_HZ)
                .clamp(5000, 20000) as u16,
            nvs.get_u64("pump_kick")
                .ok()
                .flatten()
                .unwrap_or(DEFAULT_PUMP_KICK_PCT)
                .min(90) as u8,
            nvs.get_u64("raw_dry")
                .ok()
                .flatten()
                .unwrap_or(DEFAULT_MOISTURE_RAW_DRY as u64) as u16,
            nvs.get_u64("raw_wet")
                .ok()
                .flatten()
                .unwrap_or(DEFAULT_MOISTURE_RAW_WET as u64) as u16,
            nvs.get_u64("sleep_en").ok().flatten().unwrap_or(0) != 0,
            nvs.get_u64("sleep_s")
                .ok()
                .flatten()
                .unwrap_or(DEFAULT_SLEEP_SECS)
                .clamp(30, 86400),
            nvs.get_u64("night_s")
                .ok()
                .flatten()
                .unwrap_or(NIGHT_SLEEP_SECS)
                .min(86400),
            nvs.get_u64("awake_s")
                .ok()
                .flatten()
                .unwrap_or(DEFAULT_AWAKE_WINDOW_SECS)
                .clamp(10, 3600),
            nvs.get_u64("modem_ps").ok().flatten().unwrap_or(1) != 0,
            nvs.get_u64("vin_gpio").ok().flatten().unwrap_or(1) != 0,
            nvs.get_u64("oled_mode").ok().flatten().unwrap_or(0) as u8 & 3,
            saved_url,
            nvs.get_u64("moist_thr")
                .ok()
                .flatten()
                .unwrap_or(DEFAULT_MOISTURE_THRESHOLD_PCT)
                .clamp(10, 90) as u8,
            nvs.get_u64("w_start_h")
                .ok()
                .flatten()
                .unwrap_or(DEFAULT_WATER_START_HOUR)
                .min(23) as u8,
            nvs.get_u64("w_end_h")
                .ok()
                .flatten()
                .unwrap_or(DEFAULT_WATER_END_HOUR)
                .min(24) as u8,
        )
    };
    logs.push(format!(
        "[cfg] pulse={pump_dur}s/{pulse_pause_s}s x{pulse_count} pwr={pump_power_pct}%/{pump_freq_hz}Hz/kick={pump_kick_pct}% day_lim={daily_limit} thr={moisture_threshold_pct}% win={water_start_h:02}:00-{water_end_h:02}:00 dry={init_raw_dry} wet={init_raw_wet} sleep={sleep_enabled}({sleep_secs}s/night {night_sleep_secs}s/wake {awake_secs}s) mqtt={mqtt_url}"
    ));

    let peripherals = Peripherals::take()?;

    // —— 传感器 / 泵 ——
    let adc = Arc::new(AdcDriver::new(peripherals.adc1)?);
    let chan_cfg = AdcChannelConfig {
        attenuation: adc_atten_t_ADC_ATTEN_DB_11, // 量程约 0~3.1V
        resolution: Resolution::Resolution12Bit,
        calibration: Calibration::Line, // 启用芯片出厂 eFuse 线性校准
    };
    let soil_cal = Arc::new(SoilCal {
        raw_dry: AtomicU16::new(init_raw_dry),
        raw_wet: AtomicU16::new(init_raw_wet),
        last_raw: AtomicU16::new(0),
        probe_ok: AtomicBool::new(true),
    });
    let soil_shared = Arc::new(Mutex::new(IdfSoil {
        channel: AdcChannelDriver::new(adc.clone(), peripherals.pins.gpio33, &chan_cfg)?,
        cal: soil_cal.clone(),
    }));
    let water = IdfWater {
        pin: {
            let mut p = PinDriver::input(peripherals.pins.gpio25)?;
            p.set_pull(Pull::Up)?;
            p
        },
    };
    let pump_power_atomic = Arc::new(AtomicU8::new(pump_power_pct));
    let pump_kick_atomic = Arc::new(AtomicU8::new(pump_kick_pct));
    let pwm_timer = LedcTimerDriver::new(
        peripherals.ledc.timer0,
        &LedcTimerConfig::new()
            .frequency((pump_freq_hz as u32).Hz().into())
            .resolution(LedcResolution::Bits10),
    )?;
    let mut pump = IdfPump {
        pwm: LedcDriver::new(
            peripherals.ledc.channel0,
            pwm_timer,
            peripherals.pins.gpio26,
        )?,
        power_pct: pump_power_atomic.clone(),
        kick_pct: pump_kick_atomic.clone(),
        on: false,
    };
    pump.set_on(false);
    let pump_shared = Arc::new(Mutex::new(pump));
    let pump_mode = Arc::new(Mutex::new(PumpMode::Auto));
    let mut battery = IdfBattery {
        ch_j6: AdcChannelDriver::new(adc.clone(), peripherals.pins.gpio39, &chan_cfg)?,
        ch_j12: AdcChannelDriver::new(adc, peripherals.pins.gpio36, &chan_cfg)?,
    };
    // 亮屏触发按键：板载 BOOT(GPIO0) 与 扩展口 J10 的 IO4（均内部上拉，低电平触发）
    let mut btn_boot = PinDriver::input(peripherals.pins.gpio0)?;
    btn_boot.set_pull(Pull::Up)?;
    let mut btn_ext = PinDriver::input(peripherals.pins.gpio4)?;
    btn_ext.set_pull(Pull::Up)?;
    // Seengreat Solar Energy Manager C 硬件充/满电检测脚：
    //   J10 Pin 13 (GPIO34) ← J12 CHRG；J10 Pin 14 (GPIO35) ← J12 DONE
    //   官方原理图真值表：CHRG=LOW & DONE=HIGH => 充电中；CHRG=HIGH & DONE=LOW => 真实充满；同低/同高 => 放电中
    let pin_chrg = PinDriver::input(peripherals.pins.gpio34)?;
    let pin_done = PinDriver::input(peripherals.pins.gpio35)?;
    let mut batt_tracker = BatteryTracker::new();
    let boot_bat_raw = battery.read();
    let boot_bat = boot_bat_raw.map(|(v, _)| (v, voltage_to_pct(v, ChargeState::Discharging)));
    logs.push(format!(
        "[boot] battery: {} | CHRG(IO34)={} DONE(IO35)={}",
        match boot_bat_raw {
            Some((v, src)) => format!("{v:.2}V ({}%, src={src})", voltage_to_pct(v, ChargeState::Discharging)),
            None => "not wired (J6/IO39 & J10/IO36)".to_string(),
        },
        if pin_chrg.is_high() { "H" } else { "L" },
        if pin_done.is_high() { "H" } else { "L" },
    ));

    // —— OLED（可选；杜邦线场景用 100kHz + 内部上拉，杜绝 400kHz 误码导致黑屏/画面上下错位）——
    let mut i2c = I2cDriver::new(
        peripherals.i2c0,
        peripherals.pins.gpio21,
        peripherals.pins.gpio22,
        &I2cConfig::new()
            .baudrate(100.kHz().into())
            .sda_enable_pullup(true)
            .scl_enable_pullup(true),
    )?;
    for addr in 1u8..=0x7E {
        if i2c.write(addr, &[], BLOCK).is_ok() {
            logs.push(format!("[i2c] device found at 0x{addr:02X}"));
        }
    }
    let mut oled = display::init(i2c, oled_mode);
    logs.push(format!(
        "[boot] OLED {} (mode={oled_mode})",
        if oled.is_some() { "ready" } else { "not found" }
    ));

    // —— 共享快照 & 远程配置队列 ——
    let state = Arc::new(Mutex::new(Snapshot {
        version: VERSION,
        ota_slot: slot_label,
        reset_reason: reason_str,
        pump_duration_s: pump_dur,
        pulse_pause_s,
        pulse_count,
        daily_limit,
        pump_power_pct,
        brownout_lock: brownout_pump_lock,
        raw_dry: init_raw_dry,
        raw_wet: init_raw_wet,
        probe_ok: true,
        charge_state: ChargeState::Discharging.as_str().to_string(),
        vin_gpio,
        oled_mode,
        sleep_enabled,
        sleep_secs,
        night_sleep_secs,
        awake_secs,
        modem_sleep,
        mqtt_url: mqtt_url.clone(),
        moisture_threshold_pct,
        water_start_h,
        water_end_h,
        ..Default::default()
    }));
    let cfg_update = Arc::new(Mutex::new(ConfigUpdate::default()));

    // —— WiFi ——
    let mut wifi_ok = false;
    let mut wifi_handle: Option<BlockingWifi<EspWifi<'static>>> = None;
    let mut last_reconnect = Instant::now();
    let mut _sntp = None;
    let mut weather_coords: Option<(f64, f64, String)> = None;
    let mut last_weather_fetch: Option<Instant> = None;
    if let (Some(ssid), Some(pass)) = (WIFI_SSID, WIFI_PASS) {
        match wifi::connect(peripherals.modem, ssid, pass, nvs_partition.clone()) {
            Ok(w) => {
                let info = w.wifi().sta_netif().get_ip_info()?;
                let ip = format!("{}", info.ip);
                logs.push(format!("[wifi] connected to '{ssid}', ip {ip}"));
                {
                    let mut s = state.lock().unwrap();
                    s.ip = ip;
                    s.wifi_ok = true;
                }
                wifi_ok = true;
                wifi_handle = Some(w);
                apply_wifi_ps(modem_sleep, &logs);

                // NTP 对时：
                // - 冷启动或 RTC 无效时阻塞等待最多 10s 确保时间就绪；
                // - 深睡定时唤醒且 RTC 已有效时，直接后台非阻塞启动 SNTP（0ms 阻塞、利用既有 20s 唤醒窗口静默纠偏，防止多日深睡时钟漂移十几分钟）
                let cur_unix = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or(Duration::ZERO)
                    .as_secs();
                match esp_idf_svc::sntp::EspSntp::new(&esp_idf_svc::sntp::SntpConf {
                    servers: ["ntp.aliyun.com", "ntp.tencent.com", "cn.pool.ntp.org"],
                    ..Default::default()
                }) {
                    Ok(sntp) => {
                        if cur_unix < 1_700_000_000 || !is_timer_wake {
                            let deadline = Instant::now() + Duration::from_secs(10);
                            loop {
                                if sntp.get_sync_status()
                                    == esp_idf_svc::sntp::SyncStatus::Completed
                                {
                                    logs.push("[time] NTP synced");
                                    break;
                                }
                                if Instant::now() > deadline {
                                    logs.push("[time] NTP sync timeout (10s)");
                                    break;
                                }
                                thread::sleep(Duration::from_millis(400));
                            }
                        } else {
                            logs.push("[time] RTC valid; background SNTP drift correction started");
                        }
                        _sntp = Some(sntp);
                    }
                    Err(e) => logs.push(format!("[time] sntp init failed: {e}")),
                }

                // 拉取天气：仅冷启动/常驻模式拉取，深睡定时唤醒跳过以省电（省 5~10s 联网功耗）
                if !is_timer_wake {
                    match weather::locate() {
                        Ok(l) => {
                            state.lock().unwrap().city = l.city.clone();
                            weather_coords = Some((l.lat, l.lon, l.city.clone()));
                            match weather::fetch(l.lat, l.lon) {
                                Ok(w) => {
                                    logs.push(format!(
                                        "[weather] {} {} {:.0}C rain={:.1}mm",
                                        l.city, w.desc, w.temp_c, w.rain_mm
                                    ));
                                    let mut s = state.lock().unwrap();
                                    s.weather_desc = w.desc;
                                    s.temp_c = Some(w.temp_c);
                                    s.rain_mm = Some(w.rain_mm);
                                    last_weather_fetch = Some(Instant::now());
                                }
                                Err(e) => logs.push(format!("[weather] fetch failed: {e:#}")),
                            }
                        }
                        Err(e) => logs.push(format!("[geo] locate failed: {e:#}")),
                    }
                }
            }
            Err(e) => logs.push(format!("[wifi] connect failed: {e:#}")),
        }
    } else {
        logs.push("[wifi] no credentials, serial-only mode");
    }

    // —— 设备网页 ——
    let mut _web_server = None;
    let ota_progress = Arc::new(Mutex::new(web::OtaProgress::default()));
    if wifi_ok {
        _web_server = Some(
            web::start(
                state.clone(),
                ota_progress.clone(),
                pump_mode.clone(),
                cfg_update.clone(),
                logs.clone(),
            )
            .context("start web server")?,
        );
        logs.push(format!(
            "[web] ready on http://{}:8080/",
            state.lock().unwrap().ip
        ));
    }

    // —— MQTT（非阻塞 + QoS1 PUBACK 确认 + 断网缓存补报）——
    let mut mqtt_client = None;
    let mqtt_connected = Arc::new(AtomicBool::new(false));
    let mqtt_acked_ids: Arc<Mutex<Vec<u32>>> = Arc::new(Mutex::new(Vec::new()));
    let mut pending_samples = load_pending_samples(&nvs_partition);
    if !pending_samples.is_empty() {
        logs.push(format!(
            "[cache] loaded {} pending offline samples from NVS",
            pending_samples.len()
        ));
    }
    let mut backfill_inflight: Vec<(u32, usize)> = Vec::new();
    let mut backfill_started = false;
    let mut live_pub_ids: Vec<u32> = Vec::new();
    let mut live_pub_confirmed = false;

    if wifi_ok && !mqtt_url.is_empty() {
        let mqtt_cfg = MqttClientConfiguration {
            client_id: Some("watering_device"),
            ..Default::default()
        };
        match EspMqttClient::new(&mqtt_url, &mqtt_cfg) {
            Ok((mut client, mut conn)) => {
                let conn_flag = mqtt_connected.clone();
                let acks = mqtt_acked_ids.clone();
                std::thread::spawn(move || {
                    while let Ok(event) = conn.next() {
                        match event.payload() {
                            EventPayload::Connected(_) => {
                                conn_flag.store(true, Ordering::Relaxed);
                            }
                            EventPayload::Disconnected => {
                                conn_flag.store(false, Ordering::Relaxed);
                            }
                            EventPayload::Published(msg_id) => {
                                let mut a = acks.lock().unwrap();
                                a.push(msg_id);
                                if a.len() > 128 {
                                    let drain = a.len() - 128;
                                    a.drain(0..drain);
                                }
                            }
                            _ => {}
                        }
                    }
                });
                let cap_json = r#"{"type": "smart_watering", "capabilities": ["moisture_sensor", "water_pump", "battery_monitor"], "commands": {"pump": ["on", "off", "auto"], "set_pump_duration": "number"}}"#;
                let _ = client.enqueue(
                    "devices/watering/announce",
                    QoS::AtMostOnce,
                    true,
                    cap_json.as_bytes(),
                );
                mqtt_client = Some(client);
            }
            Err(e) => logs.push(format!("[mqtt] init failed: {e}")),
        }
    }

    // —— 串口控制台 ——
    {
        let st = state.clone();
        let pm = pump_mode.clone();
        let lg = logs.clone();
        let _ = thread::Builder::new()
            .stack_size(16 * 1024)
            .spawn(move || console_task(st, pm, lg));
    }

    // —— 控制器 ——
    let clock = SystemClock;
    let storage = NvsStorage::new(nvs_partition.clone())?;
    let config = WateringConfig {
        moisture_threshold: moisture_threshold_pct as f32 / 100.0,
        // 最小浇水间隔改为 5 分钟（仅防同一次唤醒窗口内重复重入，绝不卡 30 分钟深睡唤醒周期）
        min_watering_interval: Duration::from_secs(5 * 60),
        max_single_water_time: Duration::from_secs(pump_dur),
        soak_duration: Duration::from_secs(pulse_pause_s),
        max_pulses_per_session: pulse_count,
        stop_hysteresis: 0.10,
        daily_watering_limit: daily_limit,
        day_duration: Duration::from_secs(24 * 60 * 60),
        low_water_protection: true,
    };

    let mut controller = Controller::new(
        clock,
        SharedSoil {
            inner: soil_shared.clone(),
        },
        water,
        SharedPump {
            inner: pump_shared.clone(),
        },
        storage,
        config,
    );
    logs.push(format!(
        "[boot] controller ready (daily_count={}/{})",
        controller.daily_count(),
        daily_limit
    ));

    // —— 主控制循环 ——
    // 定时唤醒且断网时（WiFi 2 次短超时均失败），仅醒 5 秒完成传感器采集/离线自动浇水判断/存 NVS 后立刻入睡省电
    let init_awake_secs = if !wifi_ok && is_timer_wake && sleep_enabled {
        awake_secs.min(5)
    } else {
        awake_secs
    };
    let mut awake_deadline = Instant::now() + Duration::from_secs(init_awake_secs);
    let mut oled_deadline = Instant::now();
    // 屏幕默认长关：仅充电中 / 按键(BOOT/IO4) / 网页主动点亮时开启
    let mut oled_is_on = false;
    let mut oled_needs_resync = false;
    let mut last_oled_reassert = Instant::now();
    let mut hold_awake = false;
    let mut last_status = u64::MAX;
    let mut last_mqtt_pub: Option<Instant> = None;
    let mut last_mqtt_sig: Option<(bool, u32, ChargeState, bool, bool, bool, bool, bool)> = None;
    let mut manual_start_time: Option<Instant> = None;
    let mut manual_sched_started = false;
    const DIRECT_PUMP_MAX_SECS: u64 = 120;
    let mut anim_frame: u32 = 0;
    let mut demo_start: Option<Instant> = None;
    let mut demo_secs: u64 = DEMO_ANIM_SECS;
    let mut last_charge_state = ChargeState::Discharging;
    let mut full_since: Option<Instant> = None;
    let mut last_bat: Option<(f32, u8)> = boot_bat;
    let mut pump_on_since: Option<Instant> = None;
    let mut pump_v_pre: Option<f32> = None;
    let mut pump_v_min: Option<f32> = None;
    let mut pump_v_steady_sum: f32 = 0.0;
    let mut pump_v_steady_cnt: u32 = 0;
    let mut pump_v_steady: Option<f32> = None;
    let mut pump_v_drop_mv: Option<i32> = None;
    let mut pump_v_trace: Vec<String> = Vec::with_capacity(24);
    let mut batt_low_lock = false;
    let mut batt_low_logged = false;
    let mut water_win_logged = false;
    let mut critical_batt_ticks: u32 = 0;
    let mut low_batt_shutdown = false;
    let sleep_target_secs: u64 = loop {
        // 消费来自网页的远程配置变更
        let pending = {
            let mut u = cfg_update.lock().unwrap();
            std::mem::take(&mut *u)
        };
        if let Some(wake) = pending.oled_wake {
            if let Some(d) = oled.as_mut() {
                if wake {
                    oled_deadline = Instant::now() + Duration::from_secs(OLED_TIMEOUT_SECS);
                    if !oled_is_on {
                        oled_needs_resync = !display::resync(d, oled_mode);
                        last_oled_reassert = Instant::now();
                        oled_is_on = true;
                        logs.push("[oled] woke by web (30s)");
                    }
                } else {
                    demo_start = None;
                    let _ = display::set_on(d, false);
                    oled_is_on = false;
                    oled_needs_resync = false;
                    batt_tracker.blank(boot_instant.elapsed().as_secs(), 30);
                    logs.push("[oled] turned off by web");
                }
            }
        }
        if let Some(ds) = pending.oled_demo_secs {
            demo_secs = ds.clamp(5, 120);
            demo_start = Some(Instant::now());
            if let Some(d) = oled.as_mut() {
                if !oled_is_on {
                    oled_needs_resync = !display::resync(d, oled_mode);
                    last_oled_reassert = Instant::now();
                    oled_is_on = true;
                }
                logs.push(format!("[oled] charging animation demo ({demo_secs}s)"));
            }
        }
        // 实体按键亮屏：按 ESP32 板载 BOOT 键或 J10 的 IO4 按钮立即亮屏 30 秒，并顺延深睡 60 秒便于操作
        if btn_boot.is_low() || btn_ext.is_low() {
            oled_deadline = Instant::now() + Duration::from_secs(OLED_TIMEOUT_SECS);
            let min_awake = Instant::now() + Duration::from_secs(60);
            if awake_deadline < min_awake {
                awake_deadline = min_awake;
            }
            if !oled_is_on {
                if let Some(d) = oled.as_mut() {
                    oled_needs_resync = !display::resync(d, oled_mode);
                    last_oled_reassert = Instant::now();
                    oled_is_on = true;
                    logs.push("[oled] woke by button (30s)");
                }
            }
        }
        if pending.pump_duration_s.is_some()
            || pending.pulse_pause_s.is_some()
            || pending.pulse_count.is_some()
            || pending.daily_limit.is_some()
            || pending.pump_power_pct.is_some()
            || pending.raw_dry.is_some()
            || pending.raw_wet.is_some()
            || pending.sleep_enabled.is_some()
            || pending.sleep_secs.is_some()
            || pending.awake_secs.is_some()
            || pending.modem_sleep.is_some()
            || pending.hold_awake.is_some()
            || pending.vin_gpio.is_some()
            || pending.oled_mode.is_some()
            || pending.mqtt_url.is_some()
            || pending.moisture_threshold_pct.is_some()
            || pending.water_start_h.is_some()
            || pending.water_end_h.is_some()
            || pending.night_sleep_secs.is_some()
        {
            let mut nvs = EspNvs::new(nvs_partition.clone(), "watering", true).ok();
            if let Some(d) = pending.pump_duration_s {
                pump_dur = d.clamp(2, 120);
                controller.config_mut().max_single_water_time = Duration::from_secs(pump_dur);
                if let Some(ref n) = nvs {
                    let _ = n.set_u64("pump_dur", pump_dur);
                }
                logs.push(format!("[cfg] pump_duration = {pump_dur}s"));
            }
            if let Some(p) = pending.pulse_pause_s {
                pulse_pause_s = p.clamp(3, 300);
                controller.config_mut().soak_duration = Duration::from_secs(pulse_pause_s);
                if let Some(ref n) = nvs {
                    let _ = n.set_u64("pulse_pau", pulse_pause_s);
                }
                logs.push(format!("[cfg] pulse_pause = {pulse_pause_s}s"));
            }
            if let Some(c) = pending.pulse_count {
                pulse_count = c.clamp(1, 30);
                controller.config_mut().max_pulses_per_session = pulse_count;
                if let Some(ref n) = nvs {
                    let _ = n.set_u64("pulse_cnt", pulse_count as u64);
                }
                logs.push(format!("[cfg] pulse_count = {pulse_count}"));
            }
            if let Some(dl) = pending.daily_limit {
                daily_limit = dl.clamp(1, 10);
                controller.config_mut().daily_watering_limit = daily_limit;
                if let Some(ref n) = nvs {
                    let _ = n.set_u64("day_lim", daily_limit as u64);
                }
                logs.push(format!("[cfg] daily_limit = {daily_limit}"));
            }
            if let Some(pwr) = pending.pump_power_pct {
                pump_power_pct = pwr.clamp(40, 100);
                pump_power_atomic.store(pump_power_pct, Ordering::Relaxed);
                if let Some(ref n) = nvs {
                    let _ = n.set_u64("pump_pwr", pump_power_pct as u64);
                }
                logs.push(format!("[cfg] pump_power = {pump_power_pct}%"));
            }
            if let Some(hz) = pending.pump_freq_hz {
                pump_freq_hz = hz.clamp(5000, 20000);
                let ok = set_ledc_timer0_freq(pump_freq_hz as u32);
                if let Some(ref n) = nvs {
                    let _ = n.set_u64("pump_hz", pump_freq_hz as u64);
                }
                logs.push(format!("[cfg] pump_freq = {pump_freq_hz}Hz (live={ok})"));
            }
            if let Some(kick) = pending.pump_kick_pct {
                pump_kick_pct = if kick == 0 { 0 } else { kick.clamp(50, 90) };
                pump_kick_atomic.store(pump_kick_pct, Ordering::Relaxed);
                if let Some(ref n) = nvs {
                    let _ = n.set_u64("pump_kick", pump_kick_pct as u64);
                }
                logs.push(format!("[cfg] pump_kick = {pump_kick_pct}%"));
            }
            if let Some(dry) = pending.raw_dry {
                let wet = soil_cal.raw_wet.load(Ordering::Relaxed);
                if dry > wet + 50 {
                    soil_cal.raw_dry.store(dry, Ordering::Relaxed);
                    if let Some(ref n) = nvs {
                        let _ = n.set_u64("raw_dry", dry as u64);
                    }
                    logs.push(format!("[cfg] raw_dry = {dry}"));
                }
            }
            if let Some(wet) = pending.raw_wet {
                let dry = soil_cal.raw_dry.load(Ordering::Relaxed);
                if dry > wet + 50 {
                    soil_cal.raw_wet.store(wet, Ordering::Relaxed);
                    if let Some(ref n) = nvs {
                        let _ = n.set_u64("raw_wet", wet as u64);
                    }
                    logs.push(format!("[cfg] raw_wet = {wet}"));
                }
            }
            if let Some(en) = pending.sleep_enabled {
                sleep_enabled = en;
                if en {
                    // 刚开启深睡时重新开始计时，留足操作时间
                    awake_deadline = Instant::now() + Duration::from_secs(awake_secs);
                }
                if let Some(ref n) = nvs {
                    let _ = n.set_u64("sleep_en", en as u64);
                }
                logs.push(format!("[cfg] sleep_enabled = {en}"));
            }
            if let Some(ss) = pending.sleep_secs {
                sleep_secs = ss.clamp(30, 86400);
                if let Some(ref n) = nvs {
                    let _ = n.set_u64("sleep_s", sleep_secs);
                }
                logs.push(format!("[cfg] sleep_secs = {sleep_secs}s"));
            }
            if let Some(aw) = pending.awake_secs {
                awake_secs = aw.clamp(10, 3600);
                awake_deadline = Instant::now() + Duration::from_secs(awake_secs);
                if let Some(ref n) = nvs {
                    let _ = n.set_u64("awake_s", awake_secs);
                }
                logs.push(format!("[cfg] awake_secs = {awake_secs}s"));
            }
            if let Some(ms) = pending.modem_sleep {
                modem_sleep = ms;
                if wifi_ok {
                    apply_wifi_ps(modem_sleep, &logs);
                }
                if let Some(ref n) = nvs {
                    let _ = n.set_u64("modem_ps", ms as u64);
                }
            }
            if let Some(ha) = pending.hold_awake {
                hold_awake = ha;
                if !ha {
                    awake_deadline = Instant::now() + Duration::from_secs(awake_secs);
                }
                logs.push(format!("[cfg] hold_awake = {ha}"));
            }
            if let Some(vg) = pending.vin_gpio {
                vin_gpio = vg;
                if let Some(ref n) = nvs {
                    let _ = n.set_u64("vin_gpio", vg as u64);
                }
                logs.push(format!("[cfg] vin_gpio(IO34) = {vg}"));
            }
            if let Some(om) = pending.oled_mode {
                oled_mode = om & 3;
                if let Some(ref n) = nvs {
                    let _ = n.set_u64("oled_mode", oled_mode as u64);
                }
                if let Some(d) = oled.as_mut() {
                    oled_deadline = Instant::now() + Duration::from_secs(OLED_TIMEOUT_SECS);
                    if !oled_is_on {
                        oled_needs_resync = !display::resync(d, oled_mode);
                        oled_is_on = true;
                    } else if !display::apply_mode(d, oled_mode) {
                        oled_needs_resync = true;
                    }
                    last_oled_reassert = Instant::now();
                }
                logs.push(format!("[cfg] oled_mode = {oled_mode}"));
            }
            if let Some(url) = pending.mqtt_url {
                let trimmed = url.trim().to_string();
                if trimmed.is_empty()
                    || ((trimmed.starts_with("mqtt://") || trimmed.starts_with("mqtts://"))
                        && trimmed.len() <= 120)
                {
                    mqtt_url = trimmed;
                    if let Some(ref mut n) = nvs {
                        let _ = n.set_str("mqtt_url", &mqtt_url);
                    }
                    logs.push(format!("[cfg] mqtt_url = '{mqtt_url}' (next boot/wake)"));
                }
            }
            if let Some(thr) = pending.moisture_threshold_pct {
                moisture_threshold_pct = thr.clamp(10, 90);
                controller.config_mut().moisture_threshold = moisture_threshold_pct as f32 / 100.0;
                if let Some(ref n) = nvs {
                    let _ = n.set_u64("moist_thr", moisture_threshold_pct as u64);
                }
                logs.push(format!("[cfg] moisture_threshold = {moisture_threshold_pct}%"));
            }
            if let Some(sh) = pending.water_start_h {
                water_start_h = sh.min(23);
                if let Some(ref n) = nvs {
                    let _ = n.set_u64("w_start_h", water_start_h as u64);
                }
                logs.push(format!(
                    "[cfg] water_window = {water_start_h:02}:00-{water_end_h:02}:00"
                ));
            }
            if let Some(eh) = pending.water_end_h {
                water_end_h = eh.min(24);
                if let Some(ref n) = nvs {
                    let _ = n.set_u64("w_end_h", water_end_h as u64);
                }
                logs.push(format!(
                    "[cfg] water_window = {water_start_h:02}:00-{water_end_h:02}:00"
                ));
            }
            if let Some(ns) = pending.night_sleep_secs {
                night_sleep_secs = if ns == 0 { 0 } else { ns.clamp(60, 86400) };
                if let Some(ref n) = nvs {
                    let _ = n.set_u64("night_s", night_sleep_secs);
                }
                logs.push(format!("[cfg] night_sleep_secs = {night_sleep_secs}s"));
            }
        }
        if let Some(test_secs) = pending.sleep_now_secs {
            let s = test_secs.clamp(15, 3600);
            logs.push(format!("[sleep] manual test deep sleep for {s}s..."));
            thread::sleep(Duration::from_millis(500));
            break s;
        }

        let t = boot_instant.elapsed().as_secs();
        let pump_was_on = pump_shared.lock().unwrap().is_on();
        let mode = *pump_mode.lock().unwrap();
        // 白天自动浇水时段判断（北京时间：0~0 自动按季节日照 冬08~16/夏07~17；0~24 全天；时间未同步放行兜底）
        let (eff_w_start, eff_w_end, auto_water_allowed) = {
            let unix_s = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or(Duration::ZERO)
                .as_secs();
            if unix_s < 1_700_000_000 {
                (water_start_h, water_end_h, true)
            } else {
                let (bj_m, bj_h) = bj_month_hour(unix_s);
                let (sh, eh) = effective_water_window(water_start_h, water_end_h, bj_m);
                let ok = if sh == eh || (sh == 0 && eh >= 24) {
                    true
                } else if sh < eh {
                    bj_h >= sh && bj_h < eh
                } else {
                    bj_h >= sh || bj_h < eh
                };
                (sh, eh, ok)
            }
        };
        let auto_water_deferred =
            !auto_water_allowed && controller.state() == watering_core::WateringState::Idle;
        if mode == PumpMode::Auto {
            manual_start_time = None;
            manual_sched_started = false;
            if batt_low_lock || brownout_pump_lock {
                // 电池 <3.40V 禁泵保护，或本轮由 rst=9 欠压重启触发熔断锁，禁止自动开泵防死循环
                let _ = controller.cancel_session();
                pump_shared.lock().unwrap().set_on(false);
            } else if auto_water_deferred {
                // 非白天浇水时段：不触发新浇水（等天亮回温+有太阳再浇，保护冬夜薄荷根系与电池）
                pump_shared.lock().unwrap().set_on(false);
                if !water_win_logged {
                    logs.push(format!(
                        "[water] outside {eff_w_start:02}:00-{eff_w_end:02}:00 daylight window, auto-watering paused"
                    ));
                    water_win_logged = true;
                }
            } else {
                water_win_logged = false;
                match controller.update() {
                    watering_core::Action::PumpOn => logs.push(format!(
                        "PUMP ON  moisture={:.2} (raw={})",
                        controller.last_moisture(),
                        soil_cal.last_raw.load(Ordering::Relaxed)
                    )),
                    watering_core::Action::PumpOff => logs.push(format!(
                        "PUMP OFF moisture={:.2} (raw={}) count={}",
                        controller.last_moisture(),
                        soil_cal.last_raw.load(Ordering::Relaxed),
                        controller.daily_count()
                    )),
                    watering_core::Action::None => {}
                }
            }
        } else if mode == PumpMode::ManualSchedule {
            manual_start_time = None;
            if batt_low_lock {
                let _ = controller.cancel_session();
                manual_sched_started = false;
                *pump_mode.lock().unwrap() = PumpMode::Auto;
                logs.push("MANUAL SCHEDULE ABORT (battery low <3.40V)");
            } else if !manual_sched_started {
                manual_sched_started = true;
                match controller.start_manual_session() {
                    watering_core::Action::PumpOn => logs.push(format!(
                        "MANUAL SCHEDULE ON ({pump_dur}s/{pulse_pause_s}s x{pulse_count}, pwr={pump_power_pct}%)"
                    )),
                    _ => {
                        manual_sched_started = false;
                        *pump_mode.lock().unwrap() = PumpMode::Auto;
                        logs.push("MANUAL SCHEDULE DENIED (low water or busy)");
                    }
                }
            } else {
                match controller.update() {
                    watering_core::Action::PumpOn => logs.push(format!(
                        "MANUAL PULSE ON  ({}/{}) moisture={:.2} (raw={})",
                        controller.session_pulses_done() + 1,
                        pulse_count,
                        controller.last_moisture(),
                        soil_cal.last_raw.load(Ordering::Relaxed)
                    )),
                    watering_core::Action::PumpOff => logs.push(format!(
                        "MANUAL PULSE OFF ({}/{}) moisture={:.2} (raw={})",
                        controller.session_pulses_done(),
                        pulse_count,
                        controller.last_moisture(),
                        soil_cal.last_raw.load(Ordering::Relaxed)
                    )),
                    watering_core::Action::None => {}
                }
                if controller.state() == watering_core::WateringState::Idle {
                    manual_sched_started = false;
                    *pump_mode.lock().unwrap() = PumpMode::Auto;
                    logs.push("MANUAL SCHEDULE DONE -> Auto");
                }
            }
        } else if mode == PumpMode::DirectOn {
            manual_sched_started = false;
            if controller.state() != watering_core::WateringState::Idle {
                let _ = controller.cancel_session();
            }
            if batt_low_lock {
                manual_start_time = None;
                pump_shared.lock().unwrap().set_on(false);
                *pump_mode.lock().unwrap() = PumpMode::Auto;
                logs.push("DIRECT PUMP OFF (battery low <3.40V)");
            } else {
                if manual_start_time.is_none() {
                    manual_start_time = Some(Instant::now());
                    logs.push(format!(
                        "DIRECT PUMP ON (no schedule, pwr={pump_power_pct}%, max {DIRECT_PUMP_MAX_SECS}s)"
                    ));
                }
                if manual_start_time.unwrap().elapsed() >= Duration::from_secs(DIRECT_PUMP_MAX_SECS) {
                    *pump_mode.lock().unwrap() = PumpMode::Auto;
                    pump_shared.lock().unwrap().set_on(false);
                    manual_start_time = None;
                    logs.push("DIRECT PUMP OFF (120s safety timeout)");
                } else {
                    pump_shared.lock().unwrap().set_on(true);
                }
            }
        } else {
            // PumpMode::ManualOff：立刻停泵并中止任何调度/直开
            if controller.state() != watering_core::WateringState::Idle {
                let _ = controller.cancel_session();
                logs.push("MANUAL SCHEDULE STOPPED");
            }
            if manual_start_time.is_some() {
                logs.push("DIRECT PUMP OFF");
            }
            manual_start_time = None;
            manual_sched_started = false;
            pump_shared.lock().unwrap().set_on(false);
        }
        let pump_now_fast = pump_shared.lock().unwrap().is_on();
        let pump_edge = pump_was_on != pump_now_fast;
        if !pump_was_on && pump_now_fast {
            // 开泵边沿：记录开泵前静置基准电压，重置本轮谷底与稳态统计
            pump_on_since = Some(Instant::now());
            pump_v_pre = last_bat.map(|(v, _)| v);
            pump_v_min = None;
            pump_v_steady_sum = 0.0;
            pump_v_steady_cnt = 0;
            pump_v_steady = None;
            pump_v_drop_mv = None;
            pump_v_trace.clear();
        }
        // 停泵瞬间：记录本轮抽水压降与稳态电压，并屏蔽 45 秒充电趋势判定，防止抽水后电压回弹误锁 Charging
        if pump_was_on && !pump_now_fast {
            pump_on_since = None;
            if pump_v_steady_cnt > 0 {
                pump_v_steady = Some(pump_v_steady_sum / pump_v_steady_cnt as f32);
            }
            if let (Some(vp), Some(vm)) = (pump_v_pre, pump_v_min) {
                let drop = ((vp - vm) * 1000.0).round() as i32;
                pump_v_drop_mv = Some(drop);
                logs.push(format!(
                    "[pump] sag: pre={vp:.3}V min={vm:.3}V steady={} drop={drop}mV (pwr={pump_power_pct}%/{pump_freq_hz}Hz/kick={pump_kick_pct}%)",
                    pump_v_steady.map(|v| format!("{v:.3}V")).unwrap_or_else(|| "n/a".into())
                ));
                if !pump_v_trace.is_empty() {
                    logs.push(format!("[pump] trace: {vp:.2}->{}", pump_v_trace.join(",")));
                }
            }
            batt_tracker.blank(t, 45);
        }

        // 平时每 2s 采样一次；浇水脉冲或冷却渗透期间（以及开停泵瞬间）自动提频至 1s 高频采集，完整记录压降与渗透曲线
        let watering_active =
            pump_now_fast || controller.state() != watering_core::WateringState::Idle;
        let sample_due = if watering_active || pump_edge {
            t != last_status || pump_edge
        } else {
            t / 2 != last_status / 2
        };
        if sample_due {
            // 即使处于低电禁泵、欠压熔断锁、非白天浇水窗口或手动模式，也保持实时采样土壤湿度，杜绝读数冻住
            let live_moisture = if batt_low_lock
                || brownout_pump_lock
                || auto_water_deferred
                || matches!(mode, PumpMode::DirectOn | PumpMode::ManualOff)
            {
                soil_shared.lock().unwrap().read_moisture()
            } else {
                controller.last_moisture()
            };
            let raw = soil_cal.last_raw.load(Ordering::Relaxed);
            let probe_ok = soil_cal.probe_ok.load(Ordering::Relaxed);
            let dry = soil_cal.raw_dry.load(Ordering::Relaxed);
            let wet = soil_cal.raw_wet.load(Ordering::Relaxed);
            let rssi = wifi_handle.as_ref().and_then(|w| w.wifi().get_rssi().ok());
            let chrg_hi = pin_chrg.is_high();
            let done_hi = pin_done.is_high();
            let hw_state = if vin_gpio {
                Some(match (chrg_hi, done_hi) {
                    (false, true) => ChargeState::Charging,
                    (true, false) => ChargeState::Full,
                    _ => ChargeState::Discharging,
                })
            } else {
                None
            };
            let raw_bat_read = battery.read();
            if pump_now_fast {
                if let Some((rv, _)) = raw_bat_read {
                    if pump_v_trace.len() < 24 {
                        pump_v_trace.push(format!("{rv:.2}"));
                    }
                    let cur_min = pump_v_min.map(|m| m.min(rv)).unwrap_or(rv);
                    pump_v_min = Some(cur_min);
                    if let Some(vp) = pump_v_pre {
                        pump_v_drop_mv = Some(((vp - cur_min) * 1000.0).round() as i32);
                    }
                    // 开泵 2s 后进入稳态采样，用来区分「启动浪涌」与「正常工作/憋压/干转稳态压降」
                    if pump_on_since
                        .map(|s| s.elapsed() >= Duration::from_secs(2))
                        .unwrap_or(false)
                    {
                        pump_v_steady_sum += rv;
                        pump_v_steady_cnt += 1;
                        pump_v_steady = Some(pump_v_steady_sum / pump_v_steady_cnt as f32);
                    }
                }
            }
            let (bat, charge_state, batt_src) = batt_tracker.update(t, raw_bat_read, hw_state);
            last_bat = bat;

            if charge_state != last_charge_state {
                logs.push(format!(
                    "[batt] state -> {} ({})",
                    charge_state.as_str(),
                    bat.map(|(v, p)| format!("{v:.2}V/{p}%"))
                        .unwrap_or_else(|| "n/a".into())
                ));
                if charge_state == ChargeState::Charging {
                    full_since = None;
                    if let Some(d) = oled.as_mut() {
                        if !oled_is_on {
                            oled_needs_resync = !display::resync(d, oled_mode);
                            last_oled_reassert = Instant::now();
                            oled_is_on = true;
                        }
                    }
                } else if charge_state == ChargeState::Full {
                    full_since = Some(Instant::now());
                } else {
                    // 拔掉充电线：立即息屏回长关省电模式
                    full_since = None;
                    if oled_is_on {
                        if let Some(d) = oled.as_mut() {
                            let _ = display::set_on(d, false);
                        }
                        oled_is_on = false;
                        oled_needs_resync = false;
                        batt_tracker.blank(t, 30);
                        logs.push("[oled] off (charger disconnected)");
                    }
                }
                last_charge_state = charge_state;
            }

            // 低电健康保护（带 3.40V 锁止 / 3.45V 解锁滞回，防止边界反复刷日志）
            if charge_state != ChargeState::Discharging {
                batt_low_lock = false;
            } else if let Some((v, _)) = bat {
                if v < BATTERY_PUMP_MIN_V {
                    batt_low_lock = true;
                } else if v >= BATTERY_PUMP_MIN_V + 0.05 {
                    batt_low_lock = false;
                }
            } else {
                batt_low_lock = false;
            }
            if batt_low_lock && !batt_low_logged {
                logs.push(format!(
                    "[batt] LOW <{BATTERY_PUMP_MIN_V:.2}V -> pump locked for battery health"
                ));
                batt_low_logged = true;
            } else if !batt_low_lock {
                batt_low_logged = false;
            }

            if charge_state == ChargeState::Discharging
                && bat.map(|(v, _)| v < BATTERY_CUTOFF_V).unwrap_or(false)
            {
                critical_batt_ticks += 1;
                if critical_batt_ticks >= 3 {
                    // 连续 6s <3.25V：进入 6 小时超长护电池深睡，太阳充回电后自动复活
                    logs.push(format!(
                        "[batt] CRITICAL <{BATTERY_CUTOFF_V:.2}V -> 6h low-batt protection sleep!"
                    ));
                    low_batt_shutdown = true;
                    break 21600;
                }
            } else {
                critical_batt_ticks = 0;
            }

            let ota_busy = matches!(ota_progress.lock().unwrap().phase.as_str(), "downloading" | "rebooting");
            let sleep_in_s = if sleep_enabled && !hold_awake && !ota_busy {
                Some(awake_deadline.saturating_duration_since(Instant::now()).as_secs())
            } else {
                None
            };

            println!(
                "[{t:>4}s] state={:?} moisture={:.2}(raw={raw},ok={probe_ok}) level={:?} count={} bat={:?} chg={} sleep_in={:?}",
                controller.state(),
                live_moisture,
                controller.last_level(),
                controller.daily_count(),
                bat,
                charge_state.as_str(),
                sleep_in_s
            );
            let pump_on_now = pump_shared.lock().unwrap().is_on();
            let manual_now = *pump_mode.lock().unwrap() != PumpMode::Auto;
            {
                let mut s = state.lock().unwrap();
                s.moisture = live_moisture;
                s.moisture_raw = raw;
                s.probe_ok = probe_ok;
                s.raw_dry = dry;
                s.raw_wet = wet;
                s.level = format!("{:?}", controller.last_level());
                s.state = match mode {
                    PumpMode::DirectOn => "直开".to_string(),
                    PumpMode::ManualOff => "手动关".to_string(),
                    PumpMode::ManualSchedule => format!("{:?}", controller.state()),
                    PumpMode::Auto => format!("{:?}", controller.state()),
                };
                s.pump_on = pump_on_now;
                s.pump_manual = manual_now;
                s.pump_duration_s = pump_dur;
                s.pulse_pause_s = pulse_pause_s;
                s.pulse_count = pulse_count;
                s.session_pulses_done = controller.session_pulses_done();
                s.pump_power_pct = pump_power_pct;
                s.pump_freq_hz = pump_freq_hz;
                s.pump_kick_pct = pump_kick_pct;
                s.brownout_lock = brownout_pump_lock;
                s.pump_v_pre = pump_v_pre;
                s.pump_v_min = pump_v_min;
                s.pump_v_steady = pump_v_steady;
                s.pump_v_drop_mv = pump_v_drop_mv;
                s.daily_count = controller.daily_count();
                s.daily_limit = daily_limit;
                s.uptime_s = t;
                s.rssi = rssi;
                s.sleep_enabled = sleep_enabled;
                s.sleep_secs = sleep_secs;
                s.night_sleep_secs = night_sleep_secs;
                s.awake_secs = awake_secs;
                s.modem_sleep = modem_sleep;
                s.hold_awake = hold_awake;
                s.sleep_in_s = sleep_in_s;
                s.mqtt_url = mqtt_url.clone();
                s.moisture_threshold_pct = moisture_threshold_pct;
                s.water_start_h = water_start_h;
                s.water_end_h = water_end_h;
                s.oled_on = oled_is_on;
                s.oled_mode = oled_mode;
                s.charge_state = charge_state.as_str().to_string();
                s.batt_low_lock = batt_low_lock;
                s.vin_gpio = vin_gpio;
                s.chrg_pin = chrg_hi;
                s.done_pin = done_hi;
                s.batt_src = batt_src.to_string();
                if let Some((v, pct)) = bat {
                    s.battery_v = Some(v);
                    s.battery_pct = Some(pct);
                } else {
                    s.battery_v = None;
                    s.battery_pct = None;
                }
            }
            // 检查 MQTT QoS1 确认：追踪实时上报是否成功，以及补报队列是否全部被 broker 确认
            {
                let acks = mqtt_acked_ids.lock().unwrap();
                if !live_pub_confirmed && live_pub_ids.iter().any(|id| acks.contains(id)) {
                    live_pub_confirmed = true;
                }
                if !backfill_inflight.is_empty() {
                    let mut acked_indices = Vec::new();
                    for &(mid, idx) in &backfill_inflight {
                        if acks.contains(&mid) {
                            acked_indices.push(idx);
                        }
                    }
                    if acked_indices.len() == backfill_inflight.len() {
                        let flushed = pending_samples.len();
                        pending_samples.clear();
                        backfill_inflight.clear();
                        save_pending_samples(&nvs_partition, &pending_samples);
                        logs.push(format!("[cache] backfilled {flushed} offline samples -> NVS cleared"));
                    }
                }
            }

            // 连上 MQTT 后立即按原时间戳补发 NVS 中缓存的历史失败样本（QoS1 确认后才清空）
            if !backfill_started
                && !pending_samples.is_empty()
                && mqtt_connected.load(Ordering::Relaxed)
            {
                if let Some(client) = mqtt_client.as_mut() {
                    backfill_started = true;
                    for (idx, sample) in pending_samples.iter().enumerate() {
                        let js = sample.to_backfill_json();
                        if let Ok(mid) = client.enqueue(
                            "devices/watering/backfill",
                            QoS::AtLeastOnce,
                            false,
                            js.as_bytes(),
                        ) {
                            backfill_inflight.push((mid, idx));
                        }
                    }
                    logs.push(format!(
                        "[cache] enqueued {} offline samples for backfill",
                        backfill_inflight.len()
                    ));
                }
            }

            // MQTT 错峰上报策略：
            // - 抽水脉冲进行中（pump_on_now）：仅在内存逐秒采集 v_min/v_steady，暂停 Wi-Fi MQTT 发包，
            //   避免隔膜泵满载电流与 Wi-Fi 射频 300mA 尖峰叠加顶穿 5V 升压过流保护（rst=9）！
            // - 停泵瞬间（pump_edge）与脉冲冷却渗透中（Soak）：立即把本轮压降统计推给 MQTT，且每 2s 高频记录渗透与回弹
            // - 空闲待机保持 60s 心跳 + 状态变化即时推送（省电）
            let mqtt_sig = (
                pump_on_now,
                controller.daily_count(),
                charge_state,
                batt_low_lock,
                oled_is_on,
                sleep_enabled,
                probe_ok,
                manual_now,
            );
            let mqtt_interval_s = if watering_active { 2 } else { MQTT_HEARTBEAT_SECS };
            let mqtt_due = !pump_on_now
                && (last_mqtt_pub
                    .map(|ts| ts.elapsed() >= Duration::from_secs(mqtt_interval_s))
                    .unwrap_or(true)
                    || last_mqtt_sig != Some(mqtt_sig)
                    || pump_edge);
            if mqtt_due {
                if let Some(client) = mqtt_client.as_mut() {
                    let json = web::render_json(&state.lock().unwrap());
                    if let Ok(mid) = client.enqueue(
                        "devices/watering/state",
                        QoS::AtLeastOnce,
                        true,
                        json.as_bytes(),
                    ) {
                        live_pub_ids.push(mid);
                    }
                    last_mqtt_pub = Some(Instant::now());
                    last_mqtt_sig = Some(mqtt_sig);
                }
            }

            // 常驻模式白天定时刷新天气（07:00~19:00 每 6h 刷一次，夜间不拉）
            if wifi_ok {
                if let Some((lat, lon, ref city)) = weather_coords {
                    let due = last_weather_fetch
                        .map(|ts| ts.elapsed() >= Duration::from_secs(WEATHER_REFRESH_SECS))
                        .unwrap_or(true);
                    if due {
                        let unix_s = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .unwrap_or(Duration::ZERO)
                            .as_secs();
                        let bj_hour = ((unix_s + 8 * 3600) % 86400) / 3600;
                        if (7..=19).contains(&bj_hour) {
                            last_weather_fetch = Some(Instant::now());
                            let st_w = state.clone();
                            let lg_w = logs.clone();
                            let city_w = city.clone();
                            let _ = thread::Builder::new().stack_size(16 * 1024).spawn(move || {
                                match weather::fetch(lat, lon) {
                                    Ok(w) => {
                                        lg_w.push(format!(
                                            "[weather] {} {} {:.0}C rain={:.1}mm",
                                            city_w, w.desc, w.temp_c, w.rain_mm
                                        ));
                                        let mut s = st_w.lock().unwrap();
                                        s.weather_desc = w.desc;
                                        s.temp_c = Some(w.temp_c);
                                        s.rain_mm = Some(w.rain_mm);
                                    }
                                    Err(e) => lg_w.push(format!("[weather] refresh failed: {e:#}")),
                                }
                            });
                        }
                    }
                }
            }

            // 常规模式 OLED 绘制（默认长关；仅按键/网页点亮后的 30s 窗口内刷新，超时熄灭）
            let in_demo = demo_start
                .map(|s| s.elapsed() < Duration::from_secs(demo_secs))
                .unwrap_or(false);
            let is_chg_anim =
                in_demo || last_charge_state == ChargeState::Charging || last_charge_state == ChargeState::Full;
            if !is_chg_anim {
                if let Some(d) = oled.as_mut() {
                    let is_watering = pump_shared.lock().unwrap().is_on()
                        || controller.state() == watering_core::WateringState::Watering;
                    if oled_is_on {
                        if Instant::now() >= oled_deadline {
                            let _ = display::set_on(d, false);
                            oled_is_on = false;
                            oled_needs_resync = false;
                            batt_tracker.blank(t, 30);
                            logs.push("[oled] auto sleep (timeout)");
                        } else {
                            if oled_needs_resync {
                                if display::resync(d, oled_mode) {
                                    oled_needs_resync = false;
                                    last_oled_reassert = Instant::now();
                                    logs.push("[oled] resync ok");
                                }
                            } else if last_oled_reassert.elapsed() >= Duration::from_secs(3) {
                                if !display::reassert_mode(d, oled_mode) {
                                    oled_needs_resync = true;
                                }
                                last_oled_reassert = Instant::now();
                            }
                            if !display::draw(
                                d,
                                live_moisture,
                                probe_ok,
                                controller.last_level(),
                                is_watering,
                                controller.daily_count(),
                                daily_limit,
                                rssi,
                                sleep_enabled,
                                bat,
                            ) {
                                logs.push("[oled] i2c flush error -> resync");
                                oled_needs_resync = !display::resync(d, oled_mode);
                                last_oled_reassert = Instant::now();
                            }
                        }
                    }
                }
            }
            last_status = t;
        }

        // 充电常亮 / 演示模式：每 330ms（~3 FPS）刷新一次「花即进度条」像素动画
        if let Some(d) = oled.as_mut() {
            let demo_elapsed = demo_start.map(|s| s.elapsed());
            let in_demo = demo_elapsed
                .map(|e| e < Duration::from_secs(demo_secs))
                .unwrap_or(false);
            if demo_start.is_some() && !in_demo {
                demo_start = None;
                oled_deadline = Instant::now() + Duration::from_secs(OLED_TIMEOUT_SECS);
            }

            if in_demo {
                let elapsed_ms = demo_elapsed.unwrap().as_millis() as u64;
                let total_ms = (demo_secs * 1000).max(1);
                let demo_pct = ((elapsed_ms * 100) / total_ms).min(100) as u8;
                if !oled_is_on {
                    oled_needs_resync = !display::resync(d, oled_mode);
                    last_oled_reassert = Instant::now();
                    oled_is_on = true;
                } else if oled_needs_resync {
                    if display::resync(d, oled_mode) {
                        oled_needs_resync = false;
                        last_oled_reassert = Instant::now();
                        logs.push("[oled] resync ok");
                    }
                } else if last_oled_reassert.elapsed() >= Duration::from_secs(3) {
                    if !display::reassert_mode(d, oled_mode) {
                        oled_needs_resync = true;
                    }
                    last_oled_reassert = Instant::now();
                }
                if !display::draw_charging(
                    d,
                    demo_pct,
                    last_bat.map(|(v, _)| v),
                    demo_pct >= 98,
                    true,
                    anim_frame,
                ) {
                    logs.push("[oled] i2c flush error (demo) -> resync");
                    oled_needs_resync = !display::resync(d, oled_mode);
                    last_oled_reassert = Instant::now();
                }
                anim_frame = anim_frame.wrapping_add(1);
            } else if last_charge_state == ChargeState::Charging
                || last_charge_state == ChargeState::Full
            {
                let full_timed_out = last_charge_state == ChargeState::Full
                    && full_since
                        .map(|fs| fs.elapsed() >= Duration::from_secs(FULL_OLED_KEEP_SECS))
                        .unwrap_or(false)
                    && Instant::now() >= oled_deadline;
                if full_timed_out {
                    if oled_is_on {
                        let _ = display::set_on(d, false);
                        oled_is_on = false;
                        oled_needs_resync = false;
                        batt_tracker.blank(t, 30);
                        logs.push("[oled] full charge auto sleep (anti-burn-in)");
                    }
                } else {
                    if !oled_is_on && last_charge_state == ChargeState::Charging && !is_timer_wake {
                        oled_needs_resync = !display::resync(d, oled_mode);
                        last_oled_reassert = Instant::now();
                        oled_is_on = true;
                    }
                    if oled_is_on {
                        if oled_needs_resync {
                            if display::resync(d, oled_mode) {
                                oled_needs_resync = false;
                                last_oled_reassert = Instant::now();
                                logs.push("[oled] resync ok");
                            }
                        } else if last_oled_reassert.elapsed() >= Duration::from_secs(3) {
                            if !display::reassert_mode(d, oled_mode) {
                                oled_needs_resync = true;
                            }
                            last_oled_reassert = Instant::now();
                        }
                        let (v, pct) = match last_bat {
                            Some((v, p)) => (Some(v), p),
                            None => (None, 0),
                        };
                        if !display::draw_charging(
                            d,
                            pct,
                            v,
                            last_charge_state == ChargeState::Full,
                            false,
                            anim_frame,
                        ) {
                            logs.push("[oled] i2c flush error (chg) -> resync");
                            oled_needs_resync = !display::resync(d, oled_mode);
                            last_oled_reassert = Instant::now();
                        }
                        anim_frame = anim_frame.wrapping_add(1);
                    }
                }
            }
        }

        // WiFi 断线自动重连（深睡定时唤醒窗口极短，跳过重连避免临睡前多耗射频电）
        if !(sleep_enabled && is_timer_wake) {
            if let Some(w) = wifi_handle.as_mut() {
                if !w.is_connected().unwrap_or(false)
                    && last_reconnect.elapsed() >= Duration::from_secs(15)
                {
                    logs.push("[wifi] disconnected, reconnecting (8s cap)...");
                    match wifi::reconnect_bounded(w, 8) {
                        Ok(()) => logs.push("[wifi] reconnected"),
                        Err(e) => logs.push(format!("[wifi] reconnect failed: {e:?}")),
                    }
                    last_reconnect = Instant::now();
                }
            }
        }

        // 检查是否进入深度睡眠（浇水脉冲/脉冲冷却 Soak/手动/OTA/暂停休眠时绝不睡；
        // 太阳能充电期间照常按周期深睡，把 99% 太阳能电流留给电池充电）
        let ota_busy = matches!(ota_progress.lock().unwrap().phase.as_str(), "downloading" | "rebooting");
        if sleep_enabled
            && !hold_awake
            && !ota_busy
            && Instant::now() >= awake_deadline
            && controller.state() == watering_core::WateringState::Idle
            && *pump_mode.lock().unwrap() == PumpMode::Auto
        {
            // 夜间（北京时间 21:00 ~ 07:00）自动拉长深睡到 night_sleep_secs（默认 2 小时），减少 75% 夜间射频唤醒；
            // 清晨 07:00 边界自动截断：若距 07:00 不足 2 小时，按剩余时长截断（且不短于白天周期 sleep_secs），
            // 确保一过 07:00 立刻恢复正常 30 分钟白天上报，绝不睡过头到 8~9 点。
            let unix_s = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or(Duration::ZERO)
                .as_secs();
            let target = if night_sleep_secs > 0 && unix_s > 1_700_000_000 {
                let sec_in_day = (unix_s + 8 * 3600) % 86400;
                let bj_hour = sec_in_day / 3600;
                if bj_hour >= 21 || bj_hour < 7 {
                    let night_target = sleep_secs.max(night_sleep_secs);
                    if bj_hour < 7 {
                        let to_7am = 7 * 3600 - sec_in_day;
                        night_target.min(to_7am.max(sleep_secs))
                    } else {
                        night_target
                    }
                } else {
                    sleep_secs
                }
            } else {
                sleep_secs
            };
            break target;
        }

        let animating = demo_start.is_some()
            || (oled_is_on
                && (last_charge_state == ChargeState::Charging
                    || last_charge_state == ChargeState::Full));
        thread::sleep(Duration::from_millis(if animating { 330 } else { 500 }));
    };

    // —— 深度睡眠 / 低电软关机 ——
    pump_shared.lock().unwrap().set_on(false);
    unsafe { esp_idf_svc::sys::gpio_set_level(26, 0) };
    // 入睡前彻底关闭 OLED 升压与像素（功耗降到 <0.01mA，防烧屏）
    if let Some(d) = oled.as_mut() {
        display::set_on(d, false);
    }
    // 入睡前推送一条带 retain 的最终状态到 MQTT（QoS1），等待 broker PUBACK；
    // 若整轮唤醒均未收到 broker 确认（断网 / 路由器抖动 / Mac 休眠），则把本条采样持久化到 NVS，等下次连网一起补报！
    let mut final_mid: Option<u32> = None;
    if let Some(client) = mqtt_client.as_mut() {
        {
            let mut s = state.lock().unwrap();
            s.oled_on = false;
            s.sleep_in_s = Some(0);
            s.state = if low_batt_shutdown {
                "LowBattShutdown".to_string()
            } else {
                format!("Sleeping({sleep_target_secs}s)")
            };
        }
        let json = web::render_json(&state.lock().unwrap());
        if let Ok(mid) = client.enqueue(
            "devices/watering/state",
            QoS::AtLeastOnce,
            true,
            json.as_bytes(),
        ) {
            final_mid = Some(mid);
            live_pub_ids.push(mid);
        }
        // 最多等 1200ms 等待 broker PUBACK（正常局域网 ~40ms 即确认返回）
        let wait_start = Instant::now();
        while wait_start.elapsed() < Duration::from_millis(1200) {
            let acks = mqtt_acked_ids.lock().unwrap();
            let final_ok = final_mid.map(|m| acks.contains(&m)).unwrap_or(false);
            let backfill_ok = backfill_inflight.is_empty()
                || backfill_inflight.iter().all(|(m, _)| acks.contains(m));
            if final_ok {
                live_pub_confirmed = true;
            }
            if !backfill_inflight.is_empty() && backfill_ok {
                let flushed = pending_samples.len();
                pending_samples.clear();
                backfill_inflight.clear();
                save_pending_samples(&nvs_partition, &pending_samples);
                logs.push(format!("[cache] backfilled {flushed} offline samples before sleep"));
            }
            if final_ok && backfill_ok {
                break;
            }
            drop(acks);
            thread::sleep(Duration::from_millis(50));
        }
    }

    if !live_pub_confirmed {
        let unix_s = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or(Duration::ZERO)
            .as_secs();
        let st = state.lock().unwrap();
        let mut flags: u8 = 0;
        if st.probe_ok { flags |= 1; }
        if st.level == "Normal" { flags |= 2; }
        if st.pump_on { flags |= 4; }
        if st.batt_low_lock { flags |= 8; }
        if st.sleep_enabled { flags |= 16; }
        if st.chrg_pin { flags |= 32; }
        if st.done_pin { flags |= 64; }
        if st.batt_src == "J6" { flags |= 128; }
        let sample = PendingSample {
            ts_unix: unix_s,
            bat_mv: st.battery_v.map(|v| (v * 1000.0).round().clamp(0.0, 65000.0) as u16).unwrap_or(0),
            bat_pct: st.battery_pct.unwrap_or(0),
            charge_state: match st.charge_state.as_str() {
                "Charging" => 1,
                "Full" => 2,
                _ => 0,
            },
            moisture_raw: st.moisture_raw,
            moisture_x10: (st.moisture * 1000.0).round().clamp(0.0, 1000.0) as u16,
            flags,
            daily_count: st.daily_count.min(255) as u8,
            rssi: st.rssi.unwrap_or(0).clamp(-127, 0) as i8,
            rst_code: reason as u8,
            wake_code: wakeup as u8,
            sleep_mins: (sleep_target_secs / 60).min(65535) as u16,
            _pad: 0,
        };
        drop(st);
        pending_samples.push(sample);
        if pending_samples.len() > MAX_PENDING_SAMPLES {
            let drop_n = pending_samples.len() - MAX_PENDING_SAMPLES;
            pending_samples.drain(0..drop_n);
        }
        save_pending_samples(&nvs_partition, &pending_samples);
        logs.push(format!(
            "[cache] MQTT upload failed -> stored sample in NVS (pending={}/{})",
            pending_samples.len(),
            MAX_PENDING_SAMPLES
        ));
    }

    logs.push(format!(
        "[sleep] entering {} for {}s (OLED off, count={})",
        if low_batt_shutdown {
            "LOW-BATT SOFT SHUTDOWN"
        } else {
            "deep sleep"
        },
        sleep_target_secs,
        controller.daily_count()
    ));
    thread::sleep(Duration::from_millis(120));
    unsafe { esp_idf_svc::sys::esp_deep_sleep(sleep_target_secs * 1_000_000) }
}
