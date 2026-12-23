//! 自动浇花系统的纯控制逻辑（与硬件解耦）。
//!
//! 该 crate 不依赖任何具体硬件，只通过 trait 抽象出时钟、传感器、泵与持久化存储。
//! 因此可以在 host 上 `cargo test` 与 `cargo run --bin watering-sim` 做纯软件仿真。
//!
//! 功能清单：
//! - 土壤湿度阈值判断（低于阈值才浇）
//! - 最小浇水间隔（两次浇水之间的最短时间）
//! - 单次最长浇水时间（防止泵干烧/忘记关）
//! - 分段浇水（薄荷怕涝：单轮超时后进入渗透等待，仍干则少量多次续浇）
//! - 每日浇水次数上限
//! - 水位低保护（水位低时禁止浇水）
//! - 断电恢复后不补浇（不持久化"正在浇水"状态，开机即进入 Idle）
//! - 浇水状态机（Idle <-> Watering <-> Soak）

#![cfg_attr(not(feature = "std"), no_std)]

use core::time::Duration;

// ---------------------------------------------------------------------------
// HAL 抽象层：固件实现这些 trait，core 只依赖它们
// ---------------------------------------------------------------------------

/// 单调时钟：返回自开机以来的经过时间。
pub trait Clock {
    fn now(&self) -> Duration;
}

/// 水位状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaterLevel {
    Normal,
    Low,
}

/// 土壤湿度传感器：返回 0.0（完全干）~ 1.0（完全湿）的归一化值。
pub trait SoilMoistureSensor {
    fn read_moisture(&mut self) -> f32;
}

/// 水位传感器。
pub trait WaterLevelSensor {
    fn read_level(&mut self) -> WaterLevel;
}

/// 水泵/电磁阀开关。
pub trait Pump {
    fn set_on(&mut self, on: bool);
    fn is_on(&self) -> bool;
}

/// 非易失存储：持久化每日计数与上次浇水时间，用于跨断电保持限制。
/// 注意：不持久化"正在浇水"状态，因此断电恢复后不会补浇。
pub trait NonVolatileStorage {
    fn load(&self) -> PersistedState;
    fn save(&mut self, state: &PersistedState);
}

/// 持久化状态。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PersistedState {
    pub daily_count: u32,
    pub current_day_start: Duration,
    pub last_water_time: Option<Duration>,
}

impl Default for PersistedState {
    fn default() -> Self {
        Self {
            daily_count: 0,
            current_day_start: Duration::ZERO,
            last_water_time: None,
        }
    }
}

// ---------------------------------------------------------------------------
// 配置
// ---------------------------------------------------------------------------

/// 浇水参数。所有时间均为相对开机的时长。
#[derive(Debug, Clone, Copy)]
pub struct WateringConfig {
    /// 湿度阈值：低于此值才允许启动浇水（0.0~1.0）。
    pub moisture_threshold: f32,
    /// 两次浇水之间的最小间隔。
    pub min_watering_interval: Duration,
    /// 单次浇水的最长持续时间，超过强制停泵。
    pub max_single_water_time: Duration,
    /// 每个"天"周期内的浇水次数上限。
    pub daily_watering_limit: u32,
    /// "一天"的长度，通常为 24h。跨过时重置 daily_count。
    pub day_duration: Duration,
    /// 是否启用低水位保护。
    pub low_water_protection: bool,
    /// 单轮脉冲浇水超时停泵后的间歇散热/渗透等待时长：等电机冷却与水分下渗后复测湿度，
    /// 未达标且未满本轮脉冲上限则继续下一脉冲。
    pub soak_duration: Duration,
    /// 单次浇水会话最多执行的脉冲次数（默认 10 次；整个会话结束后 daily_count 才 +1）。
    pub max_pulses_per_session: u32,
    /// 停泵湿度回差（0.0~0.5，默认 0.10 即 +10%）：开泵看 `< moisture_threshold`，
    /// 中途提前停泵需达到 `>= moisture_threshold + stop_hysteresis`，防止 ADC 轻微抖动 1 秒误停。
    pub stop_hysteresis: f32,
}

impl Default for WateringConfig {
    fn default() -> Self {
        Self {
            moisture_threshold: 0.35,
            min_watering_interval: Duration::from_secs(60 * 60), // 1h
            max_single_water_time: Duration::from_secs(5),       // 5s 脉冲
            soak_duration: Duration::from_secs(10),              // 10s 冷却渗透
            max_pulses_per_session: 10,                          // 单次最多 10 脉冲
            stop_hysteresis: 0.10,                               // +10% 停泵回差
            daily_watering_limit: 5,
            day_duration: Duration::from_secs(24 * 60 * 60),     // 24h
            low_water_protection: true,
        }
    }
}

// ---------------------------------------------------------------------------
// 远程可调运行参数（通过网页 /config 修改，主循环消费并落盘 NVS）
// ---------------------------------------------------------------------------

/// 远程下发的增量配置更新；仅 `Some(_)` 字段生效。
#[cfg(feature = "std")]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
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

#[cfg(feature = "std")]
impl ConfigUpdate {
    /// 判断本次配置更新是否为空（所有字段均为 `None`）。
    ///
    /// 使用无 `..` 通配符的穷尽解构：未来若给 `ConfigUpdate` 新增字段但漏掉此处，
    /// 编译器将直接报错，避免出现单字段更新被静默丢弃的问题。
    pub fn is_empty(&self) -> bool {
        let Self {
            pump_duration_s,
            pulse_pause_s,
            pulse_count,
            daily_limit,
            pump_power_pct,
            pump_freq_hz,
            pump_kick_pct,
            raw_dry,
            raw_wet,
            sleep_enabled,
            sleep_secs,
            awake_secs,
            modem_sleep,
            hold_awake,
            sleep_now_secs,
            oled_wake,
            oled_demo_secs,
            vin_gpio,
            oled_mode,
            mqtt_url,
            moisture_threshold_pct,
            water_start_h,
            water_end_h,
            night_sleep_secs,
        } = self;

        pump_duration_s.is_none()
            && pulse_pause_s.is_none()
            && pulse_count.is_none()
            && daily_limit.is_none()
            && pump_power_pct.is_none()
            && pump_freq_hz.is_none()
            && pump_kick_pct.is_none()
            && raw_dry.is_none()
            && raw_wet.is_none()
            && sleep_enabled.is_none()
            && sleep_secs.is_none()
            && awake_secs.is_none()
            && modem_sleep.is_none()
            && hold_awake.is_none()
            && sleep_now_secs.is_none()
            && oled_wake.is_none()
            && oled_demo_secs.is_none()
            && vin_gpio.is_none()
            && oled_mode.is_none()
            && mqtt_url.is_none()
            && moisture_threshold_pct.is_none()
            && water_start_h.is_none()
            && water_end_h.is_none()
            && night_sleep_secs.is_none()
    }
}

// ---------------------------------------------------------------------------
// 状态机
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WateringState {
    Idle,
    Watering,
    /// 渗透等待：单轮浇水超时停泵后，等水分下渗再复测决定是否续浇。
    Soak,
}

/// 一次 `update` 的结果，用于仿真/测试观测控制器做了什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    None,
    PumpOn,
    PumpOff,
}

/// 控制器：持有 HAL 设备与状态，通过 `update()` 驱动状态机。
pub struct Controller<C, S, W, P, N> {
    clock: C,
    moisture: S,
    water_level: W,
    pump: P,
    storage: N,
    config: WateringConfig,

    state: WateringState,
    manual_session: bool,
    watering_started_at: Option<Duration>,
    soak_started_at: Option<Duration>,
    session_pulses_done: u32,
    daily_count: u32,
    current_day_start: Duration,
    last_water_time: Option<Duration>,
    last_moisture: f32,
    last_level: WaterLevel,
}

impl<C, S, W, P, N> Controller<C, S, W, P, N>
where
    C: Clock,
    S: SoilMoistureSensor,
    W: WaterLevelSensor,
    P: Pump,
    N: NonVolatileStorage,
{
    /// 新建控制器。从持久化存储恢复计数与时间；状态始终从 Idle 开始
    /// （断电恢复后不补浇）。
    pub fn new(
        clock: C,
        moisture: S,
        water_level: W,
        pump: P,
        storage: N,
        config: WateringConfig,
    ) -> Self {
        let boot_time = clock.now();
        let persisted = storage.load();

        // 若持久化的 day_start 早于启动时刻，视为跨天：重置计数。
        let (daily_count, current_day_start) = if persisted.current_day_start <= boot_time {
            if boot_time - persisted.current_day_start >= config.day_duration {
                (0, boot_time)
            } else {
                (persisted.daily_count, persisted.current_day_start)
            }
        } else {
            // 时钟异常回退，保守重置
            (0, boot_time)
        };

        // 开机即关泵，避免上电瞬间误触发
        let mut pump = pump;
        pump.set_on(false);

        Self {
            clock,
            moisture,
            water_level,
            pump,
            storage,
            config,
            state: WateringState::Idle,
            manual_session: false,
            watering_started_at: None,
            soak_started_at: None,
            session_pulses_done: 0,
            daily_count,
            current_day_start,
            last_water_time: persisted.last_water_time,
            last_moisture: 1.0,
            last_level: WaterLevel::Normal,
        }
    }

    /// 推进一个控制周期：读传感器、判状态、驱动泵。
    /// 返回本次是否对泵做了操作。
    pub fn update(&mut self) -> Action {
        let now = self.clock.now();

        // 1) 跨天重置（checked_sub：时钟回跳时按未跨天处理，避免 Duration 减法 panic）
        if now
            .checked_sub(self.current_day_start)
            .map(|d| d >= self.config.day_duration)
            .unwrap_or(false)
        {
            self.daily_count = 0;
            self.current_day_start = now;
            self.persist();
        }

        let moisture = self.moisture.read_moisture();
        let level = self.water_level.read_level();
        self.last_moisture = moisture;
        self.last_level = level;

        match self.state {
            WateringState::Idle => self.try_start_watering(now, moisture, level),
            WateringState::Watering => self.try_stop_watering(now, moisture, level),
            WateringState::Soak => self.try_soak_step(now, moisture, level),
        }
    }

    fn try_start_watering(
        &mut self,
        now: Duration,
        moisture: f32,
        level: WaterLevel,
    ) -> Action {
        // 低水位保护
        if self.config.low_water_protection && level == WaterLevel::Low {
            return Action::None;
        }
        // 湿度已达标，不浇
        if moisture >= self.config.moisture_threshold {
            return Action::None;
        }
        // 最小间隔（时钟回跳时保守视为未到间隔）
        if let Some(last) = self.last_water_time {
            if now
                .checked_sub(last)
                .map(|d| d < self.config.min_watering_interval)
                .unwrap_or(true)
            {
                return Action::None;
            }
        }
        // 每日上限
        if self.daily_count >= self.config.daily_watering_limit {
            return Action::None;
        }

        // 满足全部条件：开启新一次浇水会话（首个脉冲）
        self.pump.set_on(true);
        self.state = WateringState::Watering;
        self.manual_session = false;
        self.watering_started_at = Some(now);
        self.session_pulses_done = 0;
        Action::PumpOn
    }

    /// 手动触发一次完整的脉冲调度浇水会话：
    /// - 复用与自动浇水完全一致的「抽水 → 冷却静置(Soak) → 下一脉冲」调度状态机与低水位保护；
    /// - 跳过仅针对自动模式的门槛（湿度阈值、最小间隔、每日上限），便于现场测试；
    /// - 不消耗每日自动浇水配额，也不因土壤已偏湿而在 Soak 中提前截断（仅低水位或手动中止时提前停）。
    pub fn start_manual_session(&mut self) -> Action {
        if self.state != WateringState::Idle {
            return Action::None;
        }
        let now = self.clock.now();
        let level = self.water_level.read_level();
        self.last_level = level;
        if self.config.low_water_protection && level == WaterLevel::Low {
            return Action::None;
        }
        self.pump.set_on(true);
        self.state = WateringState::Watering;
        self.manual_session = true;
        self.watering_started_at = Some(now);
        self.soak_started_at = None;
        self.session_pulses_done = 0;
        Action::PumpOn
    }

    /// 立即中止当前任何浇水/渗透会话并关泵回 Idle。
    pub fn cancel_session(&mut self) -> Action {
        let was_on = self.pump.is_on();
        self.pump.set_on(false);
        self.state = WateringState::Idle;
        self.manual_session = false;
        self.watering_started_at = None;
        self.soak_started_at = None;
        if was_on {
            Action::PumpOff
        } else {
            Action::None
        }
    }

    fn stop_target(&self) -> f32 {
        (self.config.moisture_threshold + self.config.stop_hysteresis.max(0.0)).min(1.0)
    }

    fn try_stop_watering(
        &mut self,
        now: Duration,
        _moisture: f32,
        level: WaterLevel,
    ) -> Action {
        // 抽水期间水泵电机拉流（实测压降 ~200mV）与共地纹波会导致电容土壤探头读数虚假飙升 +25%，
        // 因此抽水脉冲中严禁依据湿度提前停泵：只看「水位低」或「跑满本轮脉冲时长」停泵，
        // 真实湿度达标判断统一推迟到停泵断电后的 Soak 静置期执行！
        let low = self.config.low_water_protection && level == WaterLevel::Low; // 水位低：立刻停
        let over_time = self // 达到单次脉冲时长
            .watering_started_at
            .and_then(|s| now.checked_sub(s))
            .map(|d| d >= self.config.max_single_water_time)
            .unwrap_or(false);

        if low || over_time {
            self.pump.set_on(false);
            self.watering_started_at = None;
            self.session_pulses_done += 1;
            let max_pulses = self.config.max_pulses_per_session.max(1);
            let pulses_done = self.session_pulses_done >= max_pulses;

            // 低水位或已跑完本次会话全部脉冲 → 整次浇水会话完成（自动模式计入 daily_count）
            if low || pulses_done {
                let was_manual = self.manual_session;
                self.state = WateringState::Idle;
                self.manual_session = false;
                self.soak_started_at = None;
                if !was_manual {
                    self.daily_count += 1;
                    self.last_water_time = Some(now);
                    self.persist();
                }
            } else {
                // 还有剩余脉冲：进入停泵静置/散热渗透期（Soak），断电无干扰状态下复测真实湿度
                self.state = WateringState::Soak;
                self.soak_started_at = Some(now);
            }
            Action::PumpOff
        } else {
            Action::None
        }
    }

    /// 脉冲间歇等待（Soak）中的处理：泵已停，等电源/探头静置（≥2s）且水分下渗后复测真实湿度。
    /// - 静置后已达标 / 水位变低 / 已满脉冲上限 → 本次会话结束回 Idle（daily_count + 1）；
    /// - 间歇期满且仍未达标 → 开启下一个脉冲（同会话续浇，不受 min_watering_interval 约束）。
    fn try_soak_step(
        &mut self,
        now: Duration,
        moisture: f32,
        level: WaterLevel,
    ) -> Action {
        let elapsed = self
            .soak_started_at
            .and_then(|s| now.checked_sub(s))
            .unwrap_or(Duration::ZERO);
        // 停泵后至少静置 2s（若 soak_duration 更短则取之），等电源回弹与探头滤波电容稳定后再判湿度
        let settle_guard = Duration::from_secs(2).min(self.config.soak_duration);
        let settled = elapsed >= settle_guard;
        let reached = !self.manual_session && settled && moisture >= self.stop_target();
        let low = self.config.low_water_protection && level == WaterLevel::Low;
        let max_pulses = self.config.max_pulses_per_session.max(1);
        let pulses_done = self.session_pulses_done >= max_pulses;
        if reached || low || pulses_done {
            let was_manual = self.manual_session;
            self.state = WateringState::Idle;
            self.manual_session = false;
            self.soak_started_at = None;
            if !was_manual {
                self.daily_count += 1;
                self.last_water_time = Some(now);
                self.persist();
            }
            return Action::None;
        }

        if elapsed >= self.config.soak_duration {
            self.pump.set_on(true);
            self.state = WateringState::Watering;
            self.watering_started_at = Some(now);
            self.soak_started_at = None;
            Action::PumpOn
        } else {
            Action::None
        }
    }

    fn persist(&mut self) {
        self.storage.save(&PersistedState {
            daily_count: self.daily_count,
            current_day_start: self.current_day_start,
            last_water_time: self.last_water_time,
        });
    }

    // --- 观测接口（测试/仿真用） ---

    pub fn state(&self) -> WateringState {
        self.state
    }

    pub fn daily_count(&self) -> u32 {
        self.daily_count
    }

    pub fn session_pulses_done(&self) -> u32 {
        self.session_pulses_done
    }

    pub fn last_water_time(&self) -> Option<Duration> {
        self.last_water_time
    }

    pub fn pump_is_on(&self) -> bool {
        self.pump.is_on()
    }

    /// 最近一次读取的土壤湿度。
    pub fn last_moisture(&self) -> f32 {
        self.last_moisture
    }

    /// 最近一次读取的水位。
    pub fn last_level(&self) -> WaterLevel {
        self.last_level
    }

    /// 暴露时钟引用，供仿真/测试手动推进时间。
    pub fn clock(&self) -> &C {
        &self.clock
    }

    /// 暴露持久化配置的修改入口，允许运行时修改（例如来自网页）。
    pub fn config_mut(&mut self) -> &mut WateringConfig {
        &mut self.config
    }

    /// 暴露水位传感器引用，供仿真/测试动态改变水位。
    pub fn water_level(&self) -> &W {
        &self.water_level
    }

    /// 暴露持久化存储引用，供测试观测持久化状态。
    pub fn storage(&self) -> &N {
        &self.storage
    }
}

// ---------------------------------------------------------------------------
// 测试用的 mock 实现
// ---------------------------------------------------------------------------

#[cfg(feature = "sim")]
pub mod mocks {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    /// 可手动推进的假时钟。
    pub struct FakeClock {
        t: Rc<RefCell<Duration>>,
    }

    impl Default for FakeClock {
        fn default() -> Self {
            Self::new()
        }
    }

    impl FakeClock {
        pub fn new() -> Self {
            Self {
                t: Rc::new(RefCell::new(Duration::ZERO)),
            }
        }
        pub fn advance(&self, d: Duration) {
            *self.t.borrow_mut() += d;
        }
        pub fn set(&self, d: Duration) {
            *self.t.borrow_mut() = d;
        }
    }

    impl Clock for FakeClock {
        fn now(&self) -> Duration {
            *self.t.borrow()
        }
    }

    /// 可预置读数序列的湿度传感器。
    pub struct SeqMoisture {
        values: Rc<RefCell<Vec<f32>>>,
    }

    impl SeqMoisture {
        pub fn new(values: Vec<f32>) -> Self {
            Self {
                values: Rc::new(RefCell::new(values)),
            }
        }
        pub fn push(&self, v: f32) {
            self.values.borrow_mut().push(v);
        }
    }

    impl SoilMoistureSensor for SeqMoisture {
        fn read_moisture(&mut self) -> f32 {
            let mut v = self.values.borrow_mut();
            if v.is_empty() {
                1.0
            } else {
                v.remove(0)
            }
        }
    }

    /// 可随时设置的水位传感器。
    pub struct ManualWaterLevel {
        level: Rc<RefCell<WaterLevel>>,
    }

    impl ManualWaterLevel {
        pub fn new(level: WaterLevel) -> Self {
            Self {
                level: Rc::new(RefCell::new(level)),
            }
        }
        pub fn set(&self, level: WaterLevel) {
            *self.level.borrow_mut() = level;
        }
    }

    impl WaterLevelSensor for ManualWaterLevel {
        fn read_level(&mut self) -> WaterLevel {
            *self.level.borrow()
        }
    }

    /// 记录开关次数与当前状态的泵。
    pub struct RecordingPump {
        on: bool,
        toggle_count: Rc<RefCell<u32>>,
    }

    impl RecordingPump {
        pub fn new() -> (Self, Rc<RefCell<u32>>) {
            let c = Rc::new(RefCell::new(0));
            (
                Self {
                    on: false,
                    toggle_count: c.clone(),
                },
                c,
            )
        }
    }

    impl Pump for RecordingPump {
        fn set_on(&mut self, on: bool) {
            if self.on != on {
                *self.toggle_count.borrow_mut() += 1;
            }
            self.on = on;
        }
        fn is_on(&self) -> bool {
            self.on
        }
    }

    /// 内存版非易失存储。
    pub struct MemStorage {
        state: PersistedState,
    }

    impl MemStorage {
        pub fn new(state: PersistedState) -> Self {
            Self { state }
        }
        pub fn state(&self) -> PersistedState {
            self.state
        }
    }

    impl NonVolatileStorage for MemStorage {
        fn load(&self) -> PersistedState {
            self.state
        }
        fn save(&mut self, state: &PersistedState) {
            self.state = *state;
        }
    }
}

// ---------------------------------------------------------------------------
// 单元测试
// ---------------------------------------------------------------------------

#[cfg(all(test, feature = "sim"))]
mod tests {
    use super::mocks::*;
    use super::*;

    fn cfg() -> WateringConfig {
        WateringConfig {
            moisture_threshold: 0.30,
            min_watering_interval: Duration::from_secs(60),
            max_single_water_time: Duration::from_secs(10),
            soak_duration: Duration::from_secs(60),
            max_pulses_per_session: 1,
            stop_hysteresis: 0.0,
            daily_watering_limit: 3,
            day_duration: Duration::from_secs(3600),
            low_water_protection: true,
        }
    }

    #[test]
    fn moisture_above_threshold_does_not_water() {
        let clk = FakeClock::new();
        let moist = SeqMoisture::new(vec![0.8, 0.8, 0.8]);
        let lvl = ManualWaterLevel::new(WaterLevel::Normal);
        let (pump, toggles) = RecordingPump::new();
        let stor = MemStorage::new(PersistedState::default());
        let mut c = Controller::new(clk, moist, lvl, pump, stor, cfg());

        for _ in 0..3 {
            let a = c.update();
            assert_eq!(a, Action::None);
        }
        assert_eq!(c.state(), WateringState::Idle);
        assert_eq!(*toggles.borrow(), 0);
    }

    #[test]
    fn starts_watering_when_dry_and_ignores_motor_emi_until_soak() {
        let cfg = WateringConfig {
            moisture_threshold: 0.35,
            stop_hysteresis: 0.10, // 停泵线 0.45
            max_single_water_time: Duration::from_secs(5),
            soak_duration: Duration::from_secs(10),
            max_pulses_per_session: 5,
            ..cfg()
        };
        let clk = FakeClock::new();
        // 0.34 开泵 → 开泵中 1s 出现电机干扰假飙 0.60（必须忽略！）→ 5s 脉冲结束进 Soak
        // → Soak 第 1s 未静置(0.60 忽略) → Soak 第 3s 静置后真实读数 0.48 >= 0.45 → 结束会话
        let moist = SeqMoisture::new(vec![0.34, 0.60, 0.60, 0.60, 0.48]);
        let lvl = ManualWaterLevel::new(WaterLevel::Normal);
        let (pump, _toggles) = RecordingPump::new();
        let stor = MemStorage::new(PersistedState::default());
        let mut c = Controller::new(clk, moist, lvl, pump, stor, cfg);

        // 干 → 开泵
        assert_eq!(c.update(), Action::PumpOn);
        assert!(c.pump_is_on());
        assert_eq!(c.state(), WateringState::Watering);

        // 1s 时电机干扰假读数 0.60 → 严禁提前停泵！
        c.clock().advance(Duration::from_secs(1));
        assert_eq!(c.update(), Action::None);
        assert!(c.pump_is_on());

        // 跑满 5s → 停泵进 Soak
        c.clock().advance(Duration::from_secs(4));
        assert_eq!(c.update(), Action::PumpOff);
        assert!(!c.pump_is_on());
        assert_eq!(c.state(), WateringState::Soak);
        assert_eq!(c.daily_count(), 0);

        // Soak 1s（未满 2s 静置期）即使读到 0.60 也不提前结案
        c.clock().advance(Duration::from_secs(1));
        assert_eq!(c.update(), Action::None);
        assert_eq!(c.state(), WateringState::Soak);

        // Soak 3s（已静置 ≥ 2s）真实湿度 0.48 >= 0.45 → 达标结束会话，daily_count = 1
        c.clock().advance(Duration::from_secs(2));
        assert_eq!(c.update(), Action::None);
        assert_eq!(c.state(), WateringState::Idle);
        assert_eq!(c.daily_count(), 1);
    }

    #[test]
    fn max_single_water_time_cuts_off() {
        let clk = FakeClock::new();
        // 始终偏干，不会因湿度达标而停
        let moist = SeqMoisture::new(vec![0.1; 10]);
        let lvl = ManualWaterLevel::new(WaterLevel::Normal);
        let (pump, _) = RecordingPump::new();
        let stor = MemStorage::new(PersistedState::default());
        let mut c = Controller::new(clk, moist, lvl, pump, stor, cfg());

        assert_eq!(c.update(), Action::PumpOn);
        // 推进超过 max_single_water_time
        c.clock().advance(Duration::from_secs(11));
        assert_eq!(c.update(), Action::PumpOff);
        assert_eq!(c.daily_count(), 1);
    }

    // ---- 分段浇水（渗透等待 Soak）----

    /// 分段脉冲浇水全流程：单次会话包含多轮脉冲（开泵 → 间歇散热 Soak → 续下一脉冲）
    /// → 中途湿度达标停泵结束会话，整次会话只计 daily_count += 1。
    #[test]
    fn segmented_watering_resumes_after_soak() {
        let cfg = WateringConfig {
            min_watering_interval: Duration::from_secs(3600), // 1h，远大于 soak
            soak_duration: Duration::from_secs(60),
            max_pulses_per_session: 5,
            ..cfg()
        };
        let clk = FakeClock::new();
        // 一直干（0.1），最后一轮浇完才达标（0.55）
        let moist = SeqMoisture::new(vec![0.1, 0.1, 0.1, 0.1, 0.55]);
        let lvl = ManualWaterLevel::new(WaterLevel::Normal);
        let (pump, _) = RecordingPump::new();
        let stor = MemStorage::new(PersistedState::default());
        let mut c = Controller::new(clk, moist, lvl, pump, stor, cfg);

        // 第 1 脉冲：干 → 开泵
        assert_eq!(c.update(), Action::PumpOn);
        assert_eq!(c.state(), WateringState::Watering);

        // 达到单脉冲时长 10s → 停泵，进入间歇散热等待（会话未结束，daily_count 仍为 0）
        c.clock().advance(Duration::from_secs(11));
        assert_eq!(c.update(), Action::PumpOff);
        assert_eq!(c.state(), WateringState::Soak);
        assert!(!c.pump_is_on());
        assert_eq!(c.session_pulses_done(), 1);
        assert_eq!(c.daily_count(), 0);

        // 间歇中（才过 59s < 60s）：不动
        c.clock().advance(Duration::from_secs(59));
        assert_eq!(c.update(), Action::None);
        assert_eq!(c.state(), WateringState::Soak);

        // 间歇期满（再过 2s，共 61s）且仍干 → 第 2 脉冲（同会话内不受 min_watering_interval 约束）
        c.clock().advance(Duration::from_secs(2));
        assert_eq!(c.update(), Action::PumpOn);
        assert_eq!(c.state(), WateringState::Watering);

        // 第 2 脉冲跑满 10s → 停泵进 Soak
        c.clock().advance(Duration::from_secs(11));
        assert_eq!(c.update(), Action::PumpOff);
        assert_eq!(c.state(), WateringState::Soak);
        assert_eq!(c.session_pulses_done(), 2);

        // Soak 静置 3s 后真实湿度 0.55 达标 → 会话结束回 Idle，计为每日第 1 次浇水
        c.clock().advance(Duration::from_secs(3));
        assert_eq!(c.update(), Action::None);
        assert_eq!(c.state(), WateringState::Idle);
        assert_eq!(c.session_pulses_done(), 2);
        assert_eq!(c.daily_count(), 1);
    }

    /// 间歇等待期间静置后湿度回升达标 → 提前结束本次会话并计为 1 次。
    #[test]
    fn soak_reaches_threshold_ends_session() {
        let cfg = WateringConfig {
            max_pulses_per_session: 5,
            ..cfg()
        };
        let clk = FakeClock::new();
        let moist = SeqMoisture::new(vec![0.1, 0.1, 0.6]);
        let lvl = ManualWaterLevel::new(WaterLevel::Normal);
        let (pump, _) = RecordingPump::new();
        let stor = MemStorage::new(PersistedState::default());
        let mut c = Controller::new(clk, moist, lvl, pump, stor, cfg);

        assert_eq!(c.update(), Action::PumpOn);
        c.clock().advance(Duration::from_secs(11));
        assert_eq!(c.update(), Action::PumpOff); // 第 1 脉冲结束 → Soak
        assert_eq!(c.state(), WateringState::Soak);
        assert_eq!(c.daily_count(), 0);

        // 停泵静置 ≥2s 后湿度 0.6 达标 → 直接结束会话，计为 1 次
        c.clock().advance(Duration::from_secs(3));
        assert_eq!(c.update(), Action::None);
        assert_eq!(c.state(), WateringState::Idle);
        assert_eq!(c.daily_count(), 1);
    }

    /// 单次会话脉冲次数上限 + 回差防 ADC 抖动误停测试（5s × 10 次脉冲 + 10% 回差）。
    #[test]
    fn segmented_watering_stops_at_daily_limit() {
        let cfg = WateringConfig {
            moisture_threshold: 0.35,
            stop_hysteresis: 0.10, // 需 >= 0.45 才提前停
            max_single_water_time: Duration::from_secs(5),
            soak_duration: Duration::from_secs(10),
            max_pulses_per_session: 3,
            daily_watering_limit: 2,
            min_watering_interval: Duration::from_secs(60),
            ..cfg()
        };
        let clk = FakeClock::new();
        // 0.34 开泵后，抖动到 0.36 (< 0.45) 不应提前停泵！必须跑满 3 个脉冲才结束第 1 次会话
        let moist = SeqMoisture::new(vec![0.34, 0.36, 0.36, 0.36, 0.36, 0.36, 0.36, 0.36, 0.36]);
        let lvl = ManualWaterLevel::new(WaterLevel::Normal);
        let (pump, _) = RecordingPump::new();
        let stor = MemStorage::new(PersistedState::default());
        let mut c = Controller::new(clk, moist, lvl, pump, stor, cfg);

        // 脉冲 1：开泵，1s 后湿度微抖到 0.36 仍继续抽水（不被抖动切停）
        assert_eq!(c.update(), Action::PumpOn);
        c.clock().advance(Duration::from_secs(1));
        assert_eq!(c.update(), Action::None);
        assert!(c.pump_is_on());
        c.clock().advance(Duration::from_secs(5));
        assert_eq!(c.update(), Action::PumpOff); // 脉冲 1 完 → Soak
        assert_eq!(c.state(), WateringState::Soak);
        assert_eq!(c.daily_count(), 0);

        // 脉冲 2
        c.clock().advance(Duration::from_secs(10));
        assert_eq!(c.update(), Action::PumpOn);
        c.clock().advance(Duration::from_secs(5));
        assert_eq!(c.update(), Action::PumpOff); // 脉冲 2 完 → Soak
        assert_eq!(c.state(), WateringState::Soak);

        // 脉冲 3（达到 max_pulses_per_session=3）→ 整次会话结束，daily_count = 1
        c.clock().advance(Duration::from_secs(10));
        assert_eq!(c.update(), Action::PumpOn);
        c.clock().advance(Duration::from_secs(5));
        assert_eq!(c.update(), Action::PumpOff);
        assert_eq!(c.state(), WateringState::Idle);
        assert_eq!(c.session_pulses_done(), 3);
        assert_eq!(c.daily_count(), 1);
    }

    /// 渗透等待期间水位变低 → 会话结束，不续浇。
    #[test]
    fn low_water_during_soak_ends_session() {
        let clk = FakeClock::new();
        let moist = SeqMoisture::new(vec![0.1, 0.1, 0.1]);
        let lvl = ManualWaterLevel::new(WaterLevel::Normal);
        let (pump, _) = RecordingPump::new();
        let stor = MemStorage::new(PersistedState::default());
        let mut c = Controller::new(clk, moist, lvl, pump, stor, cfg());

        assert_eq!(c.update(), Action::PumpOn);
        c.clock().advance(Duration::from_secs(11));
        assert_eq!(c.update(), Action::PumpOff); // 超时 → Soak

        c.water_level().set(WaterLevel::Low);
        // 渗透中水位变低：直接结束（None，无泵动作），回 Idle
        assert_eq!(c.update(), Action::None);
        assert_eq!(c.state(), WateringState::Idle);
        assert_eq!(c.daily_count(), 1);
    }

    #[test]
    fn min_interval_prevents_repeat() {
        let clk = FakeClock::new();
        let moist = SeqMoisture::new(vec![0.1, 0.5, 0.1, 0.1, 0.1]);
        let lvl = ManualWaterLevel::new(WaterLevel::Normal);
        let (pump, _) = RecordingPump::new();
        let stor = MemStorage::new(PersistedState::default());
        let mut c = Controller::new(clk, moist, lvl, pump, stor, cfg());

        assert_eq!(c.update(), Action::PumpOn); // dry
        c.clock().advance(Duration::from_secs(10));
        assert_eq!(c.update(), Action::PumpOff); // pulse done, count=1
        // 立刻又干，但间隔不足 → 不浇
        assert_eq!(c.update(), Action::None);
        assert_eq!(c.state(), WateringState::Idle);

        // 推进过最小间隔 → 允许再浇
        c.clock().advance(Duration::from_secs(61));
        assert_eq!(c.update(), Action::PumpOn);
    }

    #[test]
    fn low_water_blocks_watering() {
        let clk = FakeClock::new();
        let moist = SeqMoisture::new(vec![0.1, 0.1]);
        let lvl = ManualWaterLevel::new(WaterLevel::Low);
        let (pump, _) = RecordingPump::new();
        let stor = MemStorage::new(PersistedState::default());
        let mut c = Controller::new(clk, moist, lvl, pump, stor, cfg());

        assert_eq!(c.update(), Action::None); // 低水位，即使干也不浇
        assert_eq!(c.state(), WateringState::Idle);
    }

    #[test]
    fn low_water_during_watering_stops_immediately() {
        let clk = FakeClock::new();
        let moist = SeqMoisture::new(vec![0.1, 0.1]);
        let lvl = ManualWaterLevel::new(WaterLevel::Normal);
        let (pump, _) = RecordingPump::new();
        let stor = MemStorage::new(PersistedState::default());
        let mut c = Controller::new(clk, moist, lvl, pump, stor, cfg());

        assert_eq!(c.update(), Action::PumpOn);
        c.water_level().set(WaterLevel::Low);
        assert_eq!(c.update(), Action::PumpOff);
        assert_eq!(c.daily_count(), 1);
    }

    #[test]
    fn daily_limit_enforced() {
        let clk = FakeClock::new();
        // 干+湿交替 3 次（每次完成浇水）+ 再来一次干
        let moist = SeqMoisture::new(vec![0.1, 0.5, 0.1, 0.5, 0.1, 0.5, 0.1]);
        let lvl = ManualWaterLevel::new(WaterLevel::Normal);
        let (pump, _) = RecordingPump::new();
        let stor = MemStorage::new(PersistedState::default());
        let mut c = Controller::new(clk, moist, lvl, pump, stor, cfg());

        for i in 0..3 {
            // 每次周期需要间隔已过；这里用连续读数但 min_interval 是 60s
            // 为简化，推进时钟
            c.clock().advance(Duration::from_secs(61));
            assert_eq!(c.update(), Action::PumpOn, "cycle {} on", i);
            c.clock().advance(Duration::from_secs(10));
            assert_eq!(c.update(), Action::PumpOff, "cycle {} off", i);
        }
        assert_eq!(c.daily_count(), 3);

        // 第 4 次：干但已达上限 → 不浇
        c.clock().advance(Duration::from_secs(61));
        assert_eq!(c.update(), Action::None);
    }

    #[test]
    fn day_rollover_resets_count() {
        let clk = FakeClock::new();
        let moist = SeqMoisture::new(vec![0.1, 0.5, 0.1, 0.5, 0.1]);
        let lvl = ManualWaterLevel::new(WaterLevel::Normal);
        let (pump, _) = RecordingPump::new();
        let stor = MemStorage::new(PersistedState::default());
        let mut c = Controller::new(clk, moist, lvl, pump, stor, cfg());

        // 浇一次
        c.clock().advance(Duration::from_secs(61));
        assert_eq!(c.update(), Action::PumpOn);
        c.clock().advance(Duration::from_secs(10));
        assert_eq!(c.update(), Action::PumpOff);
        assert_eq!(c.daily_count(), 1);

        // 跨天（day_duration=3600s）
        c.clock().advance(Duration::from_secs(3600));
        // 这一次 update 内部先重置计数，再开泵
        assert_eq!(c.update(), Action::PumpOn);
        assert_eq!(c.daily_count(), 0); // 重置后尚未停泵，计数为 0
        // 停泵后计数变为 1（新的一天的第一次）
        c.clock().advance(Duration::from_secs(10));
        assert_eq!(c.update(), Action::PumpOff);
        assert_eq!(c.daily_count(), 1);
    }

    #[test]
    fn power_loss_does_not_resume_watering() {
        // 模拟：正在浇水时断电。重启后状态应为 Idle，泵关闭，不补浇。
        let clk = FakeClock::new();
        let moist = SeqMoisture::new(vec![0.1]);
        let lvl = ManualWaterLevel::new(WaterLevel::Normal);
        let (pump, _) = RecordingPump::new();
        let stor = MemStorage::new(PersistedState::default());
        let mut c = Controller::new(clk, moist, lvl, pump, stor, cfg());

        assert_eq!(c.update(), Action::PumpOn);
        assert!(c.pump_is_on());

        // "断电"：保存当前持久化状态（注意只存 daily_count 等，不存 in-progress）
        let persisted = c.storage().state();
        drop(c);

        // "上电"：重新创建控制器，boot_time 推进一些
        let clk2 = FakeClock::new();
        clk2.advance(Duration::from_secs(5));
        let moist2 = SeqMoisture::new(vec![0.1, 0.1]);
        let lvl2 = ManualWaterLevel::new(WaterLevel::Normal);
        let (pump2, _) = RecordingPump::new();
        let stor2 = MemStorage::new(persisted);
        let c2 = Controller::new(clk2, moist2, lvl2, pump2, stor2, cfg());

        // 开机应为 Idle、泵关（不补浇）
        assert_eq!(c2.state(), WateringState::Idle);
        assert!(!c2.pump_is_on());
    }

    #[test]
    fn manual_session_runs_full_pulse_schedule_even_when_wet() {
        let clk = FakeClock::new();
        // 即使湿度始终 0.80（高于阈值+滞回），手动调度会话也应跑满全部脉冲且不消耗 daily_count
        let moist = SeqMoisture::new(vec![0.80]);
        let lvl = ManualWaterLevel::new(WaterLevel::Normal);
        let (pump, events) = RecordingPump::new();
        let stor = MemStorage::new(PersistedState::default());
        let mut config = cfg();
        config.max_single_water_time = Duration::from_secs(10);
        config.soak_duration = Duration::from_secs(5);
        config.max_pulses_per_session = 3;
        let mut c = Controller::new(clk, moist, lvl, pump, stor, config);

        assert_eq!(c.start_manual_session(), Action::PumpOn);
        assert_eq!(c.state(), WateringState::Watering);

        // Pulse 1: 10s -> Soak
        c.clock().advance(Duration::from_secs(10));
        assert_eq!(c.update(), Action::PumpOff);
        assert_eq!(c.state(), WateringState::Soak);
        assert_eq!(c.session_pulses_done(), 1);

        // Soak 5s -> Pulse 2（湿度 0.80 也不提前终止手动测试）
        c.clock().advance(Duration::from_secs(5));
        assert_eq!(c.update(), Action::PumpOn);
        assert_eq!(c.state(), WateringState::Watering);

        // Pulse 2: 10s -> Soak -> 5s -> Pulse 3 -> 10s -> Idle
        c.clock().advance(Duration::from_secs(10));
        assert_eq!(c.update(), Action::PumpOff);
        c.clock().advance(Duration::from_secs(5));
        assert_eq!(c.update(), Action::PumpOn);
        c.clock().advance(Duration::from_secs(10));
        assert_eq!(c.update(), Action::PumpOff);

        assert_eq!(c.state(), WateringState::Idle);
        assert_eq!(c.session_pulses_done(), 3);
        assert_eq!(c.daily_count(), 0); // 不扣每日自动次数
        assert_eq!(*events.borrow(), 6); // 3 次开 + 3 次关
    }

    #[test]
    fn cancel_session_stops_watering_or_soak_immediately() {
        let clk = FakeClock::new();
        let moist = SeqMoisture::new(vec![0.10]);
        let lvl = ManualWaterLevel::new(WaterLevel::Normal);
        let (pump, _) = RecordingPump::new();
        let stor = MemStorage::new(PersistedState::default());
        let mut config = cfg();
        config.max_pulses_per_session = 5;
        let mut c = Controller::new(clk, moist, lvl, pump, stor, config);

        assert_eq!(c.start_manual_session(), Action::PumpOn);
        assert!(c.pump_is_on());
        assert_eq!(c.cancel_session(), Action::PumpOff);
        assert!(!c.pump_is_on());
        assert_eq!(c.state(), WateringState::Idle);
        assert_eq!(c.daily_count(), 0);
    }

    #[test]
    fn config_update_default_is_empty() {
        assert!(ConfigUpdate::default().is_empty());
    }

    #[test]
    fn config_update_pump_freq_hz_alone_is_not_empty() {
        let u = ConfigUpdate {
            pump_freq_hz: Some(12000),
            ..Default::default()
        };
        assert!(!u.is_empty());
    }

    #[test]
    fn config_update_pump_kick_pct_alone_is_not_empty() {
        let u_nonzero = ConfigUpdate {
            pump_kick_pct: Some(75),
            ..Default::default()
        };
        assert!(!u_nonzero.is_empty());

        let u_zero = ConfigUpdate {
            pump_kick_pct: Some(0),
            ..Default::default()
        };
        assert!(!u_zero.is_empty());
    }

    #[test]
    fn config_update_every_single_field_marks_non_empty() {
        let cases: Vec<(&str, ConfigUpdate)> = vec![
            ("pump_duration_s", ConfigUpdate { pump_duration_s: Some(15), ..Default::default() }),
            ("pulse_pause_s", ConfigUpdate { pulse_pause_s: Some(20), ..Default::default() }),
            ("pulse_count", ConfigUpdate { pulse_count: Some(10), ..Default::default() }),
            ("daily_limit", ConfigUpdate { daily_limit: Some(5), ..Default::default() }),
            ("pump_power_pct", ConfigUpdate { pump_power_pct: Some(65), ..Default::default() }),
            ("pump_freq_hz", ConfigUpdate { pump_freq_hz: Some(10000), ..Default::default() }),
            ("pump_kick_pct", ConfigUpdate { pump_kick_pct: Some(70), ..Default::default() }),
            ("raw_dry", ConfigUpdate { raw_dry: Some(3200), ..Default::default() }),
            ("raw_wet", ConfigUpdate { raw_wet: Some(1400), ..Default::default() }),
            ("sleep_enabled", ConfigUpdate { sleep_enabled: Some(true), ..Default::default() }),
            ("sleep_secs", ConfigUpdate { sleep_secs: Some(1800), ..Default::default() }),
            ("awake_secs", ConfigUpdate { awake_secs: Some(60), ..Default::default() }),
            ("modem_sleep", ConfigUpdate { modem_sleep: Some(true), ..Default::default() }),
            ("hold_awake", ConfigUpdate { hold_awake: Some(true), ..Default::default() }),
            ("sleep_now_secs", ConfigUpdate { sleep_now_secs: Some(60), ..Default::default() }),
            ("oled_wake", ConfigUpdate { oled_wake: Some(true), ..Default::default() }),
            ("oled_demo_secs", ConfigUpdate { oled_demo_secs: Some(20), ..Default::default() }),
            ("vin_gpio", ConfigUpdate { vin_gpio: Some(true), ..Default::default() }),
            ("oled_mode", ConfigUpdate { oled_mode: Some(1), ..Default::default() }),
            ("mqtt_url", ConfigUpdate { mqtt_url: Some("mqtt://127.0.0.1:1883".to_string()), ..Default::default() }),
            ("moisture_threshold_pct", ConfigUpdate { moisture_threshold_pct: Some(35), ..Default::default() }),
            ("water_start_h", ConfigUpdate { water_start_h: Some(8), ..Default::default() }),
            ("water_end_h", ConfigUpdate { water_end_h: Some(18), ..Default::default() }),
            ("night_sleep_secs", ConfigUpdate { night_sleep_secs: Some(3600), ..Default::default() }),
        ];

        for (name, update) in cases {
            assert!(!update.is_empty(), "field `{name}` alone must make ConfigUpdate non-empty");
        }
    }
}

// 为测试暴露内部字段的辅助方法已由公开的 clock()/water_level()/storage() 取代。
