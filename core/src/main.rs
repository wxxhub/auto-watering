//! Host 侧仿真程序：假时钟 + 预设传感器读数序列，打印泵指令与时间线。
//!
//! 运行：`cargo run -p watering-core --bin watering-sim`
//!
//! 场景：一盆土从湿变干，触发浇水；浇到湿度达标后停泵；之后水位变低，
//! 即使土干也不再浇水（低水位保护）。

use std::time::Duration;

use watering_core::mocks::*;
use watering_core::{Action, Clock, Controller, PersistedState, WaterLevel, WateringConfig};

fn main() {
    let config = WateringConfig {
        moisture_threshold: 0.30,
        min_watering_interval: Duration::from_secs(60),
        max_single_water_time: Duration::from_secs(15),
        soak_duration: Duration::from_secs(60),
        max_pulses_per_session: 5,
        stop_hysteresis: 0.10,
        daily_watering_limit: 5,
        day_duration: Duration::from_secs(24 * 60 * 60),
        low_water_protection: true,
    };

    // 预设湿度读数序列（每个 tick 读一次）：
    // 0-3: 湿；4-9: 逐渐变干到 0.15；10: 触发浇水；11: 浇水后湿度回升到 0.5 → 停泵；
    // 12+: 又逐渐变干；14 tick 后水位变低，演示低水位保护。
    let moist_seq = vec![
        0.80, 0.78, 0.75, 0.70, // 湿
        0.55, 0.45, 0.38, 0.31, // 接近阈值
        0.25, 0.20, 0.15, // 干 → 触发浇水
        0.50, // 浇水后湿度回升 → 停泵
        0.40, 0.35, 0.30, 0.25, // 又逐渐变干
        0.20, 0.15, // 干 → 但此时水位已变低
    ];

    let clock = FakeClock::new();
    let moist = SeqMoisture::new(moist_seq);
    let level = ManualWaterLevel::new(WaterLevel::Normal);
    let (pump, _toggles) = RecordingPump::new();
    let storage = MemStorage::new(PersistedState::default());

    let mut controller = Controller::new(clock, moist, level, pump, storage, config);

    println!("=== 自动浇花仿真 ===");
    println!(
        "阈值={:.2}, 最小间隔={:?}, 单次最长={:?}, 每日上限={}",
        config.moisture_threshold,
        config.min_watering_interval,
        config.max_single_water_time,
        config.daily_watering_limit
    );
    println!("{:-<80}", "");
    println!(
        "{:>8} | {:>8} | {:>6} | {:>9} | 动作",
        "时间(s)", "湿度", "水位", "状态"
    );
    println!("{:-<80}", "");

    let tick = Duration::from_secs(10);
    let mut tick_count = 0u32;

    loop {
        let now = controller.clock().now();
        let action = controller.update();

        let state_str = match controller.state() {
            watering_core::WateringState::Idle => "Idle",
            watering_core::WateringState::Watering => "WATERING",
            watering_core::WateringState::Soak => "SOAK",
        };
        let action_str = match action {
            Action::None => "-",
            Action::PumpOn => ">>> 开泵 PUMP ON",
            Action::PumpOff => "<<< 关泵 PUMP OFF",
        };
        let level_str = match controller.last_level() {
            WaterLevel::Normal => "Normal",
            WaterLevel::Low => "LOW",
        };

        println!(
            "{:>8} | {:>8.2} | {:>6} | {:>9} | {}",
            now.as_secs(),
            controller.last_moisture(),
            level_str,
            state_str,
            action_str
        );

        tick_count += 1;
        controller.clock().advance(tick);

        // 在第 14 个 tick 把水位设为低，演示低水位保护
        if tick_count == 14 {
            controller.water_level().set(WaterLevel::Low);
            println!("  ⚠ 水位变低 → 启用低水位保护（后续即使土干也不浇水）");
        }

        if tick_count >= 18 {
            break;
        }
    }

    println!("{:-<80}", "");
    println!(
        "仿真结束：每日计数={}, 上次浇水={:?}",
        controller.daily_count(),
        controller.last_water_time()
    );
}
