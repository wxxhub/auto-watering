//! OLED 状态屏（SSD1306 128x64，I2C 地址 0x3C）。
//! 默认 mode=0（标准正向：4 针排针朝上，无镜像）；mode=2 为 180° 倒置（4 针朝下，无镜像）。

use embedded_graphics::{
    mono_font::{
        ascii::{FONT_10X20, FONT_6X12},
        MonoTextStyle,
    },
    pixelcolor::BinaryColor,
    prelude::*,
    primitives::{Line, PrimitiveStyle},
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

pub fn apply_mode(d: &mut Oled, mode: u8) -> bool {
    let (rot, mirror) = match mode & 3 {
        0 => (DisplayRotation::Rotate0, false),
        1 => (DisplayRotation::Rotate0, true),
        2 => (DisplayRotation::Rotate180, false),
        _ => (DisplayRotation::Rotate180, true),
    };
    d.set_rotation(rot).is_ok() && d.set_mirror(mirror).is_ok()
}

pub fn init(i2c: I2cDriver<'static>, mode: u8) -> Option<Oled> {
    let mut oled = Ssd1306::new(
        ssd1306::I2CDisplayInterface::new(i2c),
        DisplaySize128x64,
        DisplayRotation::Rotate0,
    )
    .into_buffered_graphics_mode();
    match oled.init() {
        Ok(()) => {
            let _ = apply_mode(&mut oled, mode);
            let _ = oled.set_brightness(Brightness::DIM);
            // 默认长关省电：仅充电中 / 按键 / 网页手动触发时点亮
            let _ = oled.set_display_on(false);
            Some(oled)
        }
        Err(e) => {
            println!("[display] init failed: {e:?}");
            None
        }
    }
}

/// 遇到 I2C 抖动/屏幕复位/息屏唤醒时完整重新同步寄存器，返回是否全部写入成功。
pub fn resync(d: &mut Oled, mode: u8) -> bool {
    d.init().is_ok()
        && apply_mode(d, mode)
        && d.set_brightness(Brightness::DIM).is_ok()
        && d.set_display_on(true).is_ok()
}

/// 无闪烁轻量重刷方向/亮度/点亮寄存器（仅 ~8 字节 <1ms，防供电毛刺导致方向漂移）。
pub fn reassert_mode(d: &mut Oled, mode: u8) -> bool {
    apply_mode(d, mode)
        && d.set_brightness(Brightness::DIM).is_ok()
        && d.set_display_on(true).is_ok()
}

pub fn set_on(d: &mut Oled, on: bool) -> bool {
    d.set_display_on(on).is_ok()
}

#[inline]
fn px(d: &mut Oled, x: i32, y: i32) {
    if (0..128).contains(&x) && (0..64).contains(&y) {
        Pixel(Point::new(x, y), BinaryColor::On).draw(d).ok();
    }
}

#[inline]
fn px_off(d: &mut Oled, x: i32, y: i32) {
    if (0..128).contains(&x) && (0..64).contains(&y) {
        Pixel(Point::new(x, y), BinaryColor::Off).draw(d).ok();
    }
}

fn draw_sprite(d: &mut Oled, sprite: &[&str], x0: i32, y0: i32) {
    for (r, row) in sprite.iter().enumerate() {
        for (c, ch) in row.bytes().enumerate() {
            if ch == b'#' {
                px(d, x0 + c as i32, y0 + r as i32);
            }
        }
    }
}

// ── 像素画精灵图 ──

const BOLT_SPRITE: &[&str] = &[
    "....##.",
    "...##..",
    "..##...",
    ".#####.",
    "....##.",
    "...##..",
    "..##...",
    ".##....",
];

// 经典翘嘴小花洒（底部斜向上伸出长壶嘴 + 莲蓬喷头）
const CAN_SPRITE_A: &[&str] = &[
    "....#####...........",
    "...#.....#......##..",
    "..#.......#....####.",
    "..#########...##..#.",
    ".##.......#..##.....",
    "#.#.......#.##......",
    "#.#..###..###.......",
    ".##.......##........",
    "..#########.........",
];

const CAN_SPRITE_B: &[&str] = &[
    "....#####...........",
    "...#.....#.......##.",
    "..#.......#.....####",
    "..#########....##.#.",
    ".##.......#...##....",
    "#.#.......#..##.....",
    "#.#..###..####......",
    ".##.......###.......",
    "..#########.........",
];

const POT_SPRITE: &[&str] = &[
    "##################",
    "#................#",
    "##################",
    " .#............#. ",
    " ..#..######..#.. ",
    " ...#........#... ",
    " ....########.... ",
];

// 叶子两帧动画（平展 ↔ 微微扬起，呈现勃勃生机）
const LEAF_L_A: &[&str] = &["..###.", "######", ".####."];
const LEAF_L_B: &[&str] = &["####..", ".#####", "...###"];

const LEAF_R_A: &[&str] = &[".###..", "######", ".####."];
const LEAF_R_B: &[&str] = &["..####", "#####.", "###..."];

// 顶芽两帧（舒展呼吸）
const SPROUT_A: &[&str] = &[
    ".##..##.",
    "########",
    ".##..##.",
    "...##...",
];
const SPROUT_B: &[&str] = &[
    "##....##",
    "###..###",
    ".######.",
    "...##...",
];

// 花骨朵两帧（饱满脉动）
const BUD_A: &[&str] = &[
    ".#..#.",
    "######",
    "##..##",
    "######",
    ".####.",
];
const BUD_B: &[&str] = &[
    "#....#",
    "######",
    "##..##",
    "######",
    ".####.",
];

// 盛开花朵两帧（花瓣舒展呼吸）
const FLOWER_A: &[&str] = &[
    "....###....",
    "...#####...",
    ".##.###.##.",
    "####...####",
    "###..#..###",
    "####...####",
    ".##.###.##.",
    "...#####...",
    "....###....",
];
const FLOWER_B: &[&str] = &[
    "...#####...",
    "..##...##..",
    ".###.#.###.",
    "##..###..##",
    "##.#...#.##",
    "##..###..##",
    ".###.#.###.",
    "..##...##..",
    "...#####...",
];

/// 绘制常规状态面板（128x64）。
#[allow(clippy::too_many_arguments)]
pub fn draw(
    d: &mut Oled,
    moisture: f32,
    probe_ok: bool,
    level: WaterLevel,
    watering: bool,
    count: u32,
    daily_limit: u32,
    rssi: Option<i32>,
    deep_sleep: bool,
    battery: Option<(f32, u8)>,
) -> bool {
    let text = MonoTextStyle::new(&FONT_6X12, BinaryColor::On);
    let stroke = PrimitiveStyle::with_stroke(BinaryColor::On, 1);

    d.clear(BinaryColor::Off).ok();

    Text::new("AUTO-WATERING", Point::new(0, 10), text)
        .draw(d)
        .ok();
    Line::new(Point::new(0, 14), Point::new(127, 14))
        .into_styled(stroke)
        .draw(d)
        .ok();

    let m_str = if probe_ok {
        let pct = (moisture.clamp(0.0, 1.0) * 100.0) as u32;
        format!("M:{pct}%")
    } else {
        "M:ERR".to_string()
    };
    let lvl = if level == WaterLevel::Low {
        "W:LOW"
    } else {
        "W:OK"
    };
    let pump = if watering { "P:ON" } else { "P:OFF" };
    let s2 = format!("{m_str} {lvl} {pump}");
    Text::new(&s2, Point::new(0, 27), text).draw(d).ok();

    let wifi = match rssi {
        Some(v) if v >= -50 => "WIFI:#####",
        Some(v) if v >= -60 => "WIFI:####",
        Some(v) if v >= -67 => "WIFI:###",
        Some(v) if v >= -75 => "WIFI:##",
        Some(v) if v >= -85 => "WIFI:#",
        _ => "WIFI:--",
    };
    let sleep = if deep_sleep { "SLP:ON" } else { "SLP:OFF" };
    let s3 = format!("{wifi} {sleep}");
    Text::new(&s3, Point::new(0, 42), text).draw(d).ok();

    let s4 = match battery {
        Some((v, pct)) => format!("C:{count}/{daily_limit} {pct}% {v:.2}V"),
        None => format!("CNT:{count}/{daily_limit}"),
    };
    Text::new(&s4, Point::new(0, 57), text).draw(d).ok();

    d.flush().is_ok()
}

/// 充电常亮动画：「花即进度条 · 勃勃生机版」
/// - 花茎按电量 0~100% 连续无级长高（34px），逐次抽叶、结苞、盛开；
/// - 全阶段呼吸动态：花洒点头洒水 + 水花四溅 + 叶片交替轻摆 + 顶芽呼吸弹跳 + 生命能量气泡升腾 + 标尺向上脉冲；
/// - 建议 3 FPS（330ms/帧）。返回 flush 是否成功。
pub fn draw_charging(
    d: &mut Oled,
    pct: u8,
    voltage: Option<f32>,
    is_full: bool,
    is_demo: bool,
    frame: u32,
) -> bool {
    let pct = pct.min(100);
    // 防烧屏微偏移：每 ~60s 左右微移 0..1px
    let ox = ((frame / 240) % 2) as i32;

    let stroke = PrimitiveStyle::with_stroke(BinaryColor::On, 1);
    let text_sm = MonoTextStyle::new(&FONT_6X12, BinaryColor::On);
    let text_xl = MonoTextStyle::new(&FONT_10X20, BinaryColor::On);

    d.clear(BinaryColor::Off).ok();

    // ── 顶部状态栏（y = 0..14）──
    if is_full || (frame / 2) % 2 == 0 {
        draw_sprite(d, BOLT_SPRITE, 2 + ox, 3);
    }
    let hdr = if is_demo {
        "DEMO CHG"
    } else if is_full {
        "FULL OK!"
    } else {
        "CHARGING"
    };
    Text::new(hdr, Point::new(13 + ox, 10), text_sm)
        .draw(d)
        .ok();
    let v_str = match voltage {
        Some(v) => format!("{v:.2}V"),
        None => "--.--V".to_string(),
    };
    Text::new(&v_str, Point::new(93 + ox, 10), text_sm)
        .draw(d)
        .ok();
    Line::new(Point::new(0, 14), Point::new(127, 14))
        .into_styled(stroke)
        .draw(d)
        .ok();

    // ── 主画布（y = 16..63）──

    // 1. 花盆（底部 cx=37, y=55..61）
    let cx = 37 + ox;
    let pot_top = 55i32;
    draw_sprite(d, POT_SPRITE, cx - 9, pot_top);

    // 2. 竖向成长标尺（x = 60，y = 20(100%) .. 54(0%)）
    let rx = 60 + ox;
    let top_y = 20i32;
    let bot_y = 54i32;
    let mut y = top_y;
    while y <= bot_y {
        px(d, rx, y);
        y += 2;
    }
    for ty in [top_y, (top_y + bot_y) / 2, bot_y] {
        for dx in -2..=2 {
            px(d, rx + dx, ty);
        }
    }

    // 当前成长高度（0..100% 连续映射 0..34px）+ 充电时向上呼吸微弹跳 1px
    let h = ((bot_y - top_y) * pct as i32) / 100;
    let bounce = if !is_full && (frame % 6) == 3 && pct > 0 && pct < 100 {
        1
    } else {
        0
    };
    let tip_y = (bot_y - h - bounce).max(top_y);

    // 标尺实心进度柱 + 充电能量向上奔跑的光波缺口
    for py in tip_y..=bot_y {
        px(d, rx - 1, py);
        px(d, rx, py);
        px(d, rx + 1, py);
    }
    if !is_full && h >= 6 {
        // 向上流动的能量脉冲（让标尺动起来）
        let wave_pos = bot_y - ((frame as i32 * 2) % (h + 4));
        if wave_pos > tip_y + 1 && wave_pos < bot_y - 1 {
            px_off(d, rx, wave_pos);
            px(d, rx - 2, wave_pos);
            px(d, rx + 2, wave_pos);
        }
    }
    // 指向花顶的左箭头 ◀（随呼吸轻跳）
    let arr_shift = if !is_full && (frame / 2) % 2 == 1 { 1 } else { 0 };
    px(d, rx - 4 - arr_shift, tip_y);
    px(d, rx - 3 - arr_shift, tip_y - 1);
    px(d, rx - 3 - arr_shift, tip_y);
    px(d, rx - 3 - arr_shift, tip_y + 1);

    // 3. 连续长高的花茎 + 随节拍交替轻摆的鲜活叶片
    let sway = if (frame / 3) % 2 == 1 { 1 } else { 0 };
    for sy in (tip_y + 2)..pot_top {
        // 顶部随风轻摆 1px
        let sx = if sy < tip_y + 12 && pct >= 40 { cx + sway } else { cx };
        px(d, sx, sy);
        px(d, sx - 1, sy);
    }
    let beat_a = (frame / 2) % 2 == 0;
    let beat_b = ((frame + 2) / 2) % 2 == 0;
    if pct >= 15 {
        draw_sprite(d, if beat_a { LEAF_L_A } else { LEAF_L_B }, cx - 6, 46);
    }
    if pct >= 28 {
        draw_sprite(d, if beat_b { LEAF_R_A } else { LEAF_R_B }, cx + 1, 42);
    }
    if pct >= 45 {
        draw_sprite(d, if beat_b { LEAF_L_A } else { LEAF_L_B }, cx - 6, 36);
    }
    if pct >= 60 {
        draw_sprite(d, if beat_a { LEAF_R_A } else { LEAF_R_B }, cx + 1, 32);
    }

    // 4. 花顶全阶段呼吸动态：嫩芽 (<65%) → 花骨朵 (65~87%) → 盛开花朵 (≥88%)
    let head_x = cx + if pct >= 40 { sway } else { 0 };
    if pct < 65 {
        draw_sprite(
            d,
            if beat_a { SPROUT_A } else { SPROUT_B },
            head_x - 4,
            tip_y - 3,
        );
    } else if pct < 88 {
        draw_sprite(
            d,
            if beat_a { BUD_A } else { BUD_B },
            head_x - 3,
            tip_y - 3,
        );
    } else {
        draw_sprite(
            d,
            if beat_a { FLOWER_A } else { FLOWER_B },
            head_x - 5,
            tip_y - 4,
        );
    }

    // 5. 左侧经典翘嘴花洒点头洒水 + 抛物线水滴 + 溅起水花 + 向上飘升的生命力光点
    if !is_full && pct < 100 {
        let tilt = (frame / 2) % 2 == 1;
        draw_sprite(
            d,
            if tilt { CAN_SPRITE_B } else { CAN_SPRITE_A },
            1 + ox,
            19 + if tilt { 1 } else { 0 },
        );
        const DROPS: [(i32, i32); 6] = [
            (21, 22),
            (24, 25),
            (26, 30),
            (27, 36),
            (28, 43),
            (29, 50),
        ];
        for i in 0..3usize {
            let (dx, dy) = DROPS[(frame as usize + i * 2) % DROPS.len()];
            px(d, dx + ox, dy);
            px(d, dx + ox, dy + 1);
            px(d, dx + ox + 1, dy + 1);
        }
        // 水滴落盆土溅起的小水花
        if frame % 2 == 0 {
            px(d, cx - 7, pot_top - 2);
            px(d, cx - 9, pot_top - 1);
            px(d, cx - 5, pot_top - 1);
        }
        // 向上飘升的生命力小气泡/星点（勃勃生机感！）
        let rise1 = (frame as i32 * 2) % 24;
        let rise2 = ((frame as i32 * 2) + 12) % 24;
        let b1y = (tip_y - 2).min(48) - rise1;
        let b2y = (tip_y + 4).min(50) - rise2;
        if b1y >= 17 {
            let bx1 = cx + 8 + ((rise1 / 4) % 2);
            px(d, bx1, b1y);
            if rise1 % 4 < 2 {
                px(d, bx1 - 1, b1y);
                px(d, bx1 + 1, b1y);
                px(d, bx1, b1y - 1);
                px(d, bx1, b1y + 1);
            }
        }
        if b2y >= 17 {
            let bx2 = cx - 9 - ((rise2 / 4) % 2);
            px(d, bx2, b2y);
        }
    } else {
        // 充满：两侧闪烁星芒
        let sp = ((frame / 2) % 2) as i32;
        for (sx, sy) in [(18 + ox, 22 + sp), (50 + ox, 22 - sp)] {
            px(d, sx, sy);
            px(d, sx - 1, sy);
            px(d, sx + 1, sy);
            px(d, sx, sy - 1);
            px(d, sx, sy + 1);
        }
    }

    // ── 右侧信息区（x = 68..126）：大号电量 + 成长阶段文字 ──
    let pct_str = format!("{pct}%");
    let text_w = pct_str.len() as i32 * 10;
    let tx = 68 + ox + (58 - text_w) / 2;
    Text::new(&pct_str, Point::new(tx, 39), text_xl)
        .draw(d)
        .ok();

    let stage = if is_full || pct >= 88 {
        "BLOOM!"
    } else if pct >= 65 {
        "BUDDING"
    } else if pct >= 30 {
        "GROWING"
    } else {
        "SPROUT"
    };
    let sw = stage.len() as i32 * 6;
    let sx = 68 + ox + (58 - sw) / 2;
    Text::new(stage, Point::new(sx, 56), text_sm).draw(d).ok();

    d.flush().is_ok()
}
