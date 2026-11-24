//! OLED 状态屏（SSD1306 128x64，I2C 地址 0x3C）。
//! 无屏幕时 init 返回 None，自动降级为纯串口/网页输出。

use embedded_graphics::{
    mono_font::{ascii::FONT_6X12, MonoTextStyle},
    pixelcolor::BinaryColor,
    prelude::*,
    text::Text,
};
use esp_idf_svc::hal::i2c::I2cDriver;
use ssd1306::{mode::BufferedGraphicsMode, prelude::*, Ssd1306};

use watering_core::WaterLevel;

pub type Oled = Ssd1306<
    I2CInterface<I2cDriver<'static>>,
    DisplaySize128x64,
    BufferedGraphicsMode<DisplaySize128x64>,
>;

pub fn init(i2c: I2cDriver<'static>) -> Option<Oled> {
    let mut oled = Ssd1306::new(
        ssd1306::I2CDisplayInterface::new(i2c),
        DisplaySize128x64,
        DisplayRotation::Rotate0,
    )
    .into_buffered_graphics_mode();
    match oled.init() {
        // 无设备时 NACK → 打印具体错误后降级为 None（串口日志可区分超时/格式错误等）
        Ok(()) => Some(oled),
        Err(e) => {
            println!("[display] init failed: {e:?}");
            None
        }
    }
}

/// 绘制一帧状态面板：
/// ```text
/// AUTO-WATERING
/// M:62% W:OK P:OFF
/// WIFI:#### SLEEP:OFF
/// CNT:2/5
/// ```
#[allow(clippy::too_many_arguments)]
pub fn draw(
    d: &mut Oled,
    moisture: f32,
    level: WaterLevel,
    watering: bool,
    count: u32,
    daily_limit: u32,
    rssi: Option<i32>,
    deep_sleep: bool,
) {
    let text = MonoTextStyle::new(&FONT_6X12, BinaryColor::On);

    d.clear(BinaryColor::Off).ok();

    // 注意：Text 的 y 是基线（baseline），字符主体在基线上方约 8px。
    // 第 1 行：标题
    Text::new("AUTO-WATERING", Point::new(0, 9), text).draw(d).ok();

    // 第 2 行：湿度 + 水位 + 泵（合并，避免单值独占一行）
    let m = moisture.clamp(0.0, 1.0);
    let pct = (m * 100.0) as u32;
    let lvl = if level == WaterLevel::Low { "W:LOW" } else { "W:OK" };
    let pump = if watering { "P:ON" } else { "P:OFF" };
    let s2 = format!("M:{pct}% {lvl} {pump}");
    Text::new(&s2, Point::new(0, 23), text).draw(d).ok();

    // 第 3 行：WiFi 信号格数（≥-50 满格，<-85 断开）+ 深度睡眠开关
    let wifi = match rssi {
        Some(v) if v >= -50 => "WIFI:#####",
        Some(v) if v >= -60 => "WIFI:####",
        Some(v) if v >= -67 => "WIFI:###",
        Some(v) if v >= -75 => "WIFI:##",
        Some(v) if v >= -85 => "WIFI:#",
        _ => "WIFI:--",
    };
    let sleep = if deep_sleep { "SLEEP:ON" } else { "SLEEP:OFF" };
    let s3 = format!("{wifi} {sleep}");
    Text::new(&s3, Point::new(0, 40), text).draw(d).ok();

    // 第 4 行：每日计数
    let s4 = format!("CNT:{count}/{daily_limit}");
    Text::new(&s4, Point::new(0, 54), text).draw(d).ok();

    d.flush().ok();
}

