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
    /// 单轮浇水超时停泵后的渗透等待时长：等水分下渗后复测湿度，
    /// 仍低于阈值则再浇一轮（少量多次，薄荷怕涝防积水）。
    pub soak_duration: Duration,
}

impl Default for WateringConfig {
    fn default() -> Self {
        Self {
            // 薄荷喜湿怕涝：阈值从 0.30 提到 0.50，宁少次多轮也不淹根
            moisture_threshold: 0.50,
            min_watering_interval: Duration::from_secs(60 * 60), // 1h
            max_single_water_time: Duration::from_secs(30),       // 30s
            soak_duration: Duration::from_secs(3 * 60),           // 3min
            daily_watering_limit: 5,
            day_duration: Duration::from_secs(24 * 60 * 60),      // 24h
            low_water_protection: true,
        }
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
    watering_started_at: Option<Duration>,
    soak_started_at: Option<Duration>,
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
            watering_started_at: None,
            soak_started_at: None,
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

        // 满足全部条件：开泵
        self.pump.set_on(true);
        self.state = WateringState::Watering;
        self.watering_started_at = Some(now);
        Action::PumpOn
    }

    fn try_stop_watering(
        &mut self,
        now: Duration,
        moisture: f32,
        level: WaterLevel,
    ) -> Action {
        let reached = moisture >= self.config.moisture_threshold; // 湿度达标
        let low = self.config.low_water_protection && level == WaterLevel::Low; // 水位低：立刻停
        let over_time = self // 超过单轮最长浇水时间
            .watering_started_at
            .and_then(|s| now.checked_sub(s))
            .map(|d| d >= self.config.max_single_water_time)
            .unwrap_or(false);

        if reached || low || over_time {
            self.pump.set_on(false);
            self.watering_started_at = None;
            self.daily_count += 1;
            self.last_water_time = Some(now);
            // 达标或低水位：本次浇水会话结束；单纯超时：进入渗透等待，复测后再决定
            if reached || low {
                self.state = WateringState::Idle;
                self.soak_started_at = None;
            } else {
                self.state = WateringState::Soak;
                self.soak_started_at = Some(now);
            }
            self.persist();
            Action::PumpOff
        } else {
            Action::None
        }
    }

    /// 渗透等待（Soak）中的处理：泵已停，等水分下渗后复测湿度。
    /// - 渗透后达标 / 水位变低 / 达到每日上限 → 会话结束回 Idle；
    /// - 等待期满且仍低于阈值 → 再浇一轮（同会话续浇，不受 min_watering_interval 约束）。
    fn try_soak_step(
        &mut self,
        now: Duration,
        moisture: f32,
        level: WaterLevel,
    ) -> Action {
        let reached = moisture >= self.config.moisture_threshold;
        let low = self.config.low_water_protection && level == WaterLevel::Low;
        let limit = self.daily_count >= self.config.daily_watering_limit;
        if reached || low || limit {
            self.state = WateringState::Idle;
            self.soak_started_at = None;
            return Action::None;
        }

        let soaked = self
            .soak_started_at
            .and_then(|s| now.checked_sub(s))
            .map(|d| d >= self.config.soak_duration)
            .unwrap_or(false);
        if soaked {
            // 仍干：少量多次，再浇一轮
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
    fn starts_watering_when_dry_and_stops_when_wet() {
        let clk = FakeClock::new();
        let moist = SeqMoisture::new(vec![0.1, 0.5]); // dry -> wet
        let lvl = ManualWaterLevel::new(WaterLevel::Normal);
        let (pump, _toggles) = RecordingPump::new();
        let stor = MemStorage::new(PersistedState::default());
        let mut c = Controller::new(clk, moist, lvl, pump, stor, cfg());

        // 第一次：干，开泵
        assert_eq!(c.update(), Action::PumpOn);
        assert!(c.pump_is_on());
        assert_eq!(c.state(), WateringState::Watering);

        // 第二次：湿，关泵
        assert_eq!(c.update(), Action::PumpOff);
        assert!(!c.pump_is_on());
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

    /// 分段浇水全流程：第一轮超时停泵 → 渗透等待 → 仍干则再浇一轮
    /// → 第二轮湿度达标停泵结束会话。续浇不受 min_watering_interval 约束。
    #[test]
    fn segmented_watering_resumes_after_soak() {
        let cfg = WateringConfig {
            min_watering_interval: Duration::from_secs(3600), // 1h，远大于 soak
            soak_duration: Duration::from_secs(60),
            ..cfg()
        };
        let clk = FakeClock::new();
        // 一直干（0.1），最后一轮浇完才达标（0.55）
        let moist = SeqMoisture::new(vec![0.1, 0.1, 0.1, 0.1, 0.55]);
        let lvl = ManualWaterLevel::new(WaterLevel::Normal);
        let (pump, _) = RecordingPump::new();
        let stor = MemStorage::new(PersistedState::default());
        let mut c = Controller::new(clk, moist, lvl, pump, stor, cfg);

        // 第一轮：干 → 开泵
        assert_eq!(c.update(), Action::PumpOn);
        assert_eq!(c.state(), WateringState::Watering);

        // 超过单轮最长 10s → 停泵，进入渗透等待（仍干，未达标）
        c.clock().advance(Duration::from_secs(11));
        assert_eq!(c.update(), Action::PumpOff);
        assert_eq!(c.state(), WateringState::Soak);
        assert!(!c.pump_is_on());
        assert_eq!(c.daily_count(), 1);

        // 渗透中（才过 59s < 60s）：不动
        c.clock().advance(Duration::from_secs(59));
        assert_eq!(c.update(), Action::None);
        assert_eq!(c.state(), WateringState::Soak);

        // 渗透期满（再过 2s，共 61s）且仍干 → 再浇一轮
        // （距上次停泵仅 61s，远小于 min_watering_interval=3600s，续浇不被间隔挡住）
        c.clock().advance(Duration::from_secs(2));
        assert_eq!(c.update(), Action::PumpOn);
        assert_eq!(c.state(), WateringState::Watering);

        // 第二轮湿度达标 → 停泵，会话结束回 Idle，计数为 2
        assert_eq!(c.update(), Action::PumpOff);
        assert_eq!(c.state(), WateringState::Idle);
        assert_eq!(c.daily_count(), 2);
    }

    /// 渗透等待期间湿度回升达标 → 会话结束，不再续浇。
    #[test]
    fn soak_reaches_threshold_ends_session() {
        let clk = FakeClock::new();
        let moist = SeqMoisture::new(vec![0.1, 0.1, 0.6]);
        let lvl = ManualWaterLevel::new(WaterLevel::Normal);
        let (pump, _) = RecordingPump::new();
        let stor = MemStorage::new(PersistedState::default());
        let mut c = Controller::new(clk, moist, lvl, pump, stor, cfg());

        assert_eq!(c.update(), Action::PumpOn);
        c.clock().advance(Duration::from_secs(11));
        assert_eq!(c.update(), Action::PumpOff); // 超时 → Soak
        assert_eq!(c.state(), WateringState::Soak);

        // 渗透后湿度 0.6 达标 → 直接结束会话
        assert_eq!(c.update(), Action::None);
        assert_eq!(c.state(), WateringState::Idle);
        assert_eq!(c.daily_count(), 1); // 只浇了一轮
    }

    /// 分段浇水的轮次受每日上限约束：达到上限后渗透期满也不再开泵。
    #[test]
    fn segmented_watering_stops_at_daily_limit() {
        let cfg = WateringConfig {
            daily_watering_limit: 2,
            ..cfg()
        };
        let clk = FakeClock::new();
        // 始终干，永远不会因湿度达标而停
        let moist = SeqMoisture::new(vec![0.1; 8]);
        let lvl = ManualWaterLevel::new(WaterLevel::Normal);
        let (pump, _) = RecordingPump::new();
        let stor = MemStorage::new(PersistedState::default());
        let mut c = Controller::new(clk, moist, lvl, pump, stor, cfg);

        // 第一轮
        assert_eq!(c.update(), Action::PumpOn);
        c.clock().advance(Duration::from_secs(11));
        assert_eq!(c.update(), Action::PumpOff); // → Soak, count=1
        // 渗透期满 → 第二轮
        c.clock().advance(Duration::from_secs(61));
        assert_eq!(c.update(), Action::PumpOn);
        c.clock().advance(Duration::from_secs(11));
        assert_eq!(c.update(), Action::PumpOff); // → Soak, count=2
        assert_eq!(c.daily_count(), 2);

        // 再次渗透期满，但已达每日上限 → 不再开泵，会话结束
        c.clock().advance(Duration::from_secs(61));
        assert_eq!(c.update(), Action::None);
        assert_eq!(c.state(), WateringState::Idle);
        assert_eq!(c.daily_count(), 2);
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
        assert_eq!(c.update(), Action::PumpOff); // wet, count=1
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
        assert_eq!(c.update(), Action::PumpOff);
        assert_eq!(c.daily_count(), 1);

        // 跨天（day_duration=3600s）
        c.clock().advance(Duration::from_secs(3600));
        // 这一次 update 内部先重置计数，再开泵
        assert_eq!(c.update(), Action::PumpOn);
        assert_eq!(c.daily_count(), 0); // 重置后尚未停泵，计数为 0
        // 停泵后计数变为 1（新的一天的第一次）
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
}

// 为测试暴露内部字段的辅助方法已由公开的 clock()/water_level()/storage() 取代。
