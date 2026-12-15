// Multi-page watchface helpers: Clock | Sensors | System | Power

use embedded_graphics::mono_font::ascii::FONT_10X20;
use embedded_graphics::mono_font::MonoTextStyle;
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{Circle, PrimitiveStyle};
use embedded_graphics::text::{Alignment, Text};

use crate::board;

const W: u16 = board::LCD_WIDTH;

/// Draw watchOS-style 4-dot page indicator centered at the bottom safe zone.
pub fn draw_page_dots<D: DrawTarget<Color = Rgb565>>(
    d: &mut D,
    active_idx: usize,
) -> Result<(), D::Error> {
    let cx = W as i32 / 2;
    let y = 482;
    let spacing = 16;
    let start_x = cx - (3 * spacing) / 2;
    for i in 0..4 {
        let x = start_x + i as i32 * spacing;
        let (r, color) = if i == active_idx {
            (4, Rgb565::WHITE)
        } else {
            (3, Rgb565::new(6, 12, 6))
        };
        Circle::new(Point::new(x - r, y - r), (r * 2) as u32)
            .into_styled(PrimitiveStyle::with_fill(color))
            .draw(d)?;
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Clock = 0,
    Sensors = 1,
    System = 2,
    Power = 3,
}

impl Page {
    pub fn next(self) -> Self {
        match self {
            Page::Clock => Page::Sensors,
            Page::Sensors => Page::System,
            Page::System => Page::Power,
            Page::Power => Page::Clock,
        }
    }

    pub fn prev(self) -> Self {
        match self {
            Page::Clock => Page::Power,
            Page::Sensors => Page::Clock,
            Page::System => Page::Sensors,
            Page::Power => Page::System,
        }
    }

    pub fn color(self) -> Rgb565 {
        Rgb565::BLACK
    }
}

/// Draw the sensors page content.
pub fn draw_sensors_page<D: DrawTarget<Color = Rgb565>>(
    display: &mut D,
    ax: i16,
    ay: i16,
    az: i16,
    gx: i16,
    gy: i16,
    gz: i16,
    temp: i16,
) -> Result<(), D::Error> {
    let cx = W as i32 / 2;
    let cyan = MonoTextStyle::new(&FONT_10X20, Rgb565::CYAN);
    let white = MonoTextStyle::new(&FONT_10X20, Rgb565::WHITE);
    let green = MonoTextStyle::new(&FONT_10X20, Rgb565::GREEN);
    let yellow = MonoTextStyle::new(&FONT_10X20, Rgb565::YELLOW);
    let dim = MonoTextStyle::new(&FONT_10X20, Rgb565::CSS_GRAY);

    Text::with_alignment("SENSORS", Point::new(cx, 40), cyan, Alignment::Center).draw(display)?;
    Text::with_alignment("Accelerometer", Point::new(cx, 90), dim, Alignment::Center)
        .draw(display)?;

    let mut buf = [0u8; 16];
    fmt_axis(&mut buf, b'X', ax);
    Text::with_alignment(
        core::str::from_utf8(&buf[..8]).unwrap_or(""),
        Point::new(cx, 120),
        green,
        Alignment::Center,
    )
    .draw(display)?;
    fmt_axis(&mut buf, b'Y', ay);
    Text::with_alignment(
        core::str::from_utf8(&buf[..8]).unwrap_or(""),
        Point::new(cx, 150),
        green,
        Alignment::Center,
    )
    .draw(display)?;
    fmt_axis(&mut buf, b'Z', az);
    Text::with_alignment(
        core::str::from_utf8(&buf[..8]).unwrap_or(""),
        Point::new(cx, 180),
        green,
        Alignment::Center,
    )
    .draw(display)?;

    Text::with_alignment("Gyroscope", Point::new(cx, 230), dim, Alignment::Center).draw(display)?;

    fmt_axis(&mut buf, b'X', gx);
    Text::with_alignment(
        core::str::from_utf8(&buf[..8]).unwrap_or(""),
        Point::new(cx, 260),
        yellow,
        Alignment::Center,
    )
    .draw(display)?;
    fmt_axis(&mut buf, b'Y', gy);
    Text::with_alignment(
        core::str::from_utf8(&buf[..8]).unwrap_or(""),
        Point::new(cx, 290),
        yellow,
        Alignment::Center,
    )
    .draw(display)?;
    fmt_axis(&mut buf, b'Z', gz);
    Text::with_alignment(
        core::str::from_utf8(&buf[..8]).unwrap_or(""),
        Point::new(cx, 320),
        yellow,
        Alignment::Center,
    )
    .draw(display)?;

    let mut tbuf = [0u8; 10];
    let ts = fmt_temp(&mut tbuf, temp);
    Text::with_alignment(ts, Point::new(cx, 380), white, Alignment::Center).draw(display)?;
    draw_page_dots(display, 1)?;

    Ok(())
}

/// Draw the system info page with live CPU, battery/USB, and SD card info.
pub fn draw_system_page<D: DrawTarget<Color = Rgb565>>(
    display: &mut D,
    cpu_mhz: u16,
    batt_present: bool,
    batt_mv: u16,
    batt_pct: u8,
    charging: bool,
    sd_mb: u64,
    mp3_count: usize,
) -> Result<(), D::Error> {
    let cx = W as i32 / 2;
    let cyan = MonoTextStyle::new(&FONT_10X20, Rgb565::CYAN);
    let white = MonoTextStyle::new(&FONT_10X20, Rgb565::WHITE);
    let dim = MonoTextStyle::new(&FONT_10X20, Rgb565::CSS_GRAY);
    let green = MonoTextStyle::new(&FONT_10X20, Rgb565::GREEN);

    Text::with_alignment("SYSTEM", Point::new(cx, 40), cyan, Alignment::Center).draw(display)?;

    let mut cbuf = [0u8; 20];
    let cpu_s = fmt_cpu(&mut cbuf, cpu_mhz);
    Text::with_alignment(cpu_s, Point::new(cx, 90), white, Alignment::Center).draw(display)?;
    Text::with_alignment("8MB Octal PSRAM", Point::new(cx, 120), dim, Alignment::Center)
        .draw(display)?;
    Text::with_alignment("32MB Flash", Point::new(cx, 150), dim, Alignment::Center).draw(display)?;
    Text::with_alignment("QSPI 80MHz 16KB DMA", Point::new(cx, 180), dim, Alignment::Center)
        .draw(display)?;

    Text::with_alignment("Firmware", Point::new(cx, 230), cyan, Alignment::Center).draw(display)?;
    Text::with_alignment("waveshare-watch-rs", Point::new(cx, 260), white, Alignment::Center)
        .draw(display)?;
    Text::with_alignment("v0.5 Rust no_std", Point::new(cx, 290), green, Alignment::Center)
        .draw(display)?;

    let mut sdbuf = [0u8; 24];
    let sd_s = fmt_sd(&mut sdbuf, sd_mb, mp3_count);
    Text::with_alignment(sd_s, Point::new(cx, 330), dim, Alignment::Center).draw(display)?;

    if !batt_present {
        Text::with_alignment("Power: USB (No Bat)", Point::new(cx, 375), white, Alignment::Center)
            .draw(display)?;
    } else {
        let chg_str = if charging {
            "Power: Charging"
        } else {
            "Power: Battery"
        };
        Text::with_alignment(chg_str, Point::new(cx, 375), white, Alignment::Center)
            .draw(display)?;
        let mut buf = [0u8; 16];
        let vs = fmt_batt_mv(&mut buf, batt_pct, batt_mv);
        Text::with_alignment(vs, Point::new(cx, 405), dim, Alignment::Center).draw(display)?;
    }
    draw_page_dots(display, 2)?;

    Ok(())
}

fn push_u32(buf: &mut [u8], p: &mut usize, mut v: u32) {
    if v == 0 {
        if *p < buf.len() { buf[*p] = b'0'; *p += 1; }
        return;
    }
    let mut digits = [0u8; 10];
    let mut n = 0;
    while v > 0 && n < 10 {
        digits[n] = b'0' + (v % 10) as u8;
        v /= 10;
        n += 1;
    }
    while n > 0 {
        n -= 1;
        if *p < buf.len() { buf[*p] = digits[n]; *p += 1; }
    }
}

fn fmt_cpu<'a>(buf: &'a mut [u8; 20], mhz: u16) -> &'a str {
    let mut p = 0;
    for &b in b"ESP32-S3 " { buf[p] = b; p += 1; }
    push_u32(buf, &mut p, mhz as u32);
    for &b in b"MHz" { buf[p] = b; p += 1; }
    core::str::from_utf8(&buf[..p]).unwrap_or("ESP32-S3")
}

fn fmt_sd<'a>(buf: &'a mut [u8; 24], sd_mb: u64, mp3_count: usize) -> &'a str {
    if sd_mb == 0 {
        return "SD: Not inserted";
    }
    let mut p = 0;
    for &b in b"SD: " { buf[p] = b; p += 1; }
    push_u32(buf, &mut p, sd_mb as u32);
    for &b in b"MB (" { buf[p] = b; p += 1; }
    push_u32(buf, &mut p, mp3_count as u32);
    for &b in b" MP3)" { if p < buf.len() { buf[p] = b; p += 1; } }
    core::str::from_utf8(&buf[..p]).unwrap_or("SD OK")
}

fn fmt_batt_mv<'a>(buf: &'a mut [u8; 16], pct: u8, mv: u16) -> &'a str {
    let mut p = 0;
    push_u32(buf, &mut p, pct as u32);
    for &b in b"% / " { buf[p] = b; p += 1; }
    push_u32(buf, &mut p, mv as u32);
    for &b in b"mV" { if p < buf.len() { buf[p] = b; p += 1; } }
    core::str::from_utf8(&buf[..p]).unwrap_or("?mV")
}

fn fmt_axis(buf: &mut [u8; 16], label: u8, val: i16) {
    buf[0] = label;
    buf[1] = b':';
    buf[2] = b' ';
    buf[3] = if val < 0 { b'-' } else { b'+' };
    let v = val.unsigned_abs();
    buf[4] = b'0' + (v / 100) as u8;
    buf[5] = b'.';
    buf[6] = b'0' + ((v / 10) % 10) as u8;
    buf[7] = b'0' + (v % 10) as u8;
}

fn fmt_temp<'a>(buf: &'a mut [u8; 10], temp_c10: i16) -> &'a str {
    let mut p = 0;
    if temp_c10 < 0 { buf[p] = b'-'; p += 1; }
    let v = temp_c10.unsigned_abs();
    buf[p] = b'0' + (v / 100) as u8; p += 1;
    buf[p] = b'0' + ((v / 10) % 10) as u8; p += 1;
    buf[p] = b'.'; p += 1;
    buf[p] = b'0' + (v % 10) as u8; p += 1;
    buf[p] = b'C'; p += 1;
    core::str::from_utf8(&buf[..p]).unwrap_or("??C")
}
