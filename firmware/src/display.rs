//! OLED 状态屏（SSD1306 128x64，I2C 地址 0x3C）。
//! 无屏幕时 init 返回 None，自动降级为纯串口/网页输出。

use embedded_graphics::{
    mono_font::{ascii::FONT_6X12, MonoTextStyle},
    pixelcolor::BinaryColor,
    prelude::*,
    primitives::{PrimitiveStyle, Rectangle},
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
/// M [▓▓▓░░░░░░] 62%
/// WATER:OK   PUMP:OFF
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
) {
    let text = MonoTextStyle::new(&FONT_6X12, BinaryColor::On);

    d.clear(BinaryColor::Off).ok();

    Text::new("AUTO-WATERING", Point::new(0, 9), text).draw(d).ok();

    let m = moisture.clamp(0.0, 1.0);
    let pct = (m * 100.0) as u32;
    Rectangle::new(Point::new(0, 14), Size::new(94, 12))
        .into_styled(PrimitiveStyle::with_stroke(BinaryColor::On, 1))
        .draw(d)
        .ok();
    let fill = (m * 90.0) as u32;
    if fill > 0 {
        Rectangle::new(Point::new(2, 16), Size::new(fill, 8))
            .into_styled(PrimitiveStyle::with_fill(BinaryColor::On))
            .draw(d)
            .ok();
    }
    let mut pbuf = [0u8; 8];
    Text::new(pct_str(pct, &mut pbuf), Point::new(98, 23), text).draw(d).ok();

    let l3: &[u8; 10] = if level == WaterLevel::Low { b"WATER:LOW " } else { b"WATER:OK  " };
    let p3: &[u8; 8] = if watering { b"PUMP:ON " } else { b"PUMP:OFF" };
    let mut line = [0u8; 18];
    line[..10].copy_from_slice(l3);
    line[10..].copy_from_slice(p3);
    if let Ok(s) = core::str::from_utf8(&line) {
        Text::new(s, Point::new(0, 40), text).draw(d).ok();
    }

    let mut cbuf = [0u8; 12];
    cbuf[..4].copy_from_slice(b"CNT:");
    let mut pos = 4usize;
    pos += u32_to_bytes(count, &mut cbuf[pos..]);
    cbuf[pos] = b'/';
    pos += 1;
    pos += u32_to_bytes(daily_limit, &mut cbuf[pos..]);
    if let Ok(s) = core::str::from_utf8(&cbuf[..pos]) {
        Text::new(s, Point::new(0, 54), text).draw(d).ok();
    }

    d.flush().ok();
}

/// u32 → 十进制 ASCII（无 format!），返回写入字节数
fn u32_to_bytes(mut v: u32, out: &mut [u8]) -> usize {
    let mut tmp = [0u8; 10];
    let mut n = 0;
    if v == 0 {
        tmp[0] = b'0';
        n = 1;
    }
    while v > 0 {
        tmp[n] = b'0' + (v % 10) as u8;
        v /= 10;
        n += 1;
    }
    for i in 0..n {
        out[i] = tmp[n - 1 - i];
    }
    n
}

/// "62%" 形式
fn pct_str<'a>(v: u32, buf: &'a mut [u8]) -> &'a str {
    let n = u32_to_bytes(v, buf);
    buf[n] = b'%';
    core::str::from_utf8(&buf[..=n]).unwrap_or("%")
}
