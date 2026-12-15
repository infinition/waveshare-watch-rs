// iOS / watchOS-style Pull-Down Control Center Drawer
// Quick toggles (WiFi, BLE, CPU, SFX/Mute), smooth 1:1 Volume & Brightness sliders,
// and quick actions (NTP Sync, Settings, Sleep), all inset safely from rounded corners.

use embedded_graphics::mono_font::ascii::{FONT_8X13, FONT_10X20};
use embedded_graphics::mono_font::MonoTextStyle;
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{PrimitiveStyle, Rectangle, RoundedRectangle};
use embedded_graphics::text::{Alignment, Text};

use crate::board;

const W: i32 = board::LCD_WIDTH as i32;
const H: i32 = board::LCD_HEIGHT as i32;

// 2x2 Quick Toggle Tile Geometry
const TILE_W: i32 = 170;
const TILE_H: i32 = 68;
const TILE_X1: i32 = 28;
const TILE_X2: i32 = 212;
const TILE_Y1: i32 = 58;
const TILE_Y2: i32 = 138;

// Smooth Pill Sliders (Volume & Brightness)
const SLIDER_X: i32 = 28;
const SLIDER_W: i32 = 354;
const SLIDER_H: i32 = 54;
const VOL_SLIDER_Y: i32 = 224;
const BRI_SLIDER_Y: i32 = 292;

// Quick Action Row (inset away from bottom rounded corners)
const ACT_Y: i32 = 368;
const ACT_H: i32 = 54;
const ACT_W: i32 = 100;
const ACT_X1: i32 = 42;
const ACT_X2: i32 = 155;
const ACT_X3: i32 = 268;

#[derive(Clone, Copy)]
pub struct ControlCenterState {
    pub hours: u8,
    pub minutes: u8,
    pub batt_present: bool,
    pub batt_pct: u8,
    pub charging: bool,
    pub wifi_on: bool,
    pub wifi_connecting: bool,
    pub ble_on: bool,
    pub cpu_mhz: u16,
    pub sfx_enabled: bool,
    pub volume_pct: u8,
    pub brightness: u8,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ControlAction {
    None,
    ToggleWifi,
    ToggleBle,
    CycleCpu,
    ToggleSfx,
    SetVolume(u8),
    SetBrightness(u8),
    NtpSync,
    OpenSettings,
    SleepNow,
    Close,
}

/// Check if a live touch point lies inside the Volume or Brightness slider bar.
/// Returns `Some(ControlAction::SetVolume(..))` or `Some(ControlAction::SetBrightness(..))`
/// so sliders track the finger smoothly 1:1 without triggering drawer drag.
pub fn slider_drag_action(x: u16, y: u16) -> Option<ControlAction> {
    let xi = x as i32;
    let yi = y as i32;
    if xi < SLIDER_X - 14 || xi > SLIDER_X + SLIDER_W + 14 {
        return None;
    }
    let rel = (xi - SLIDER_X).clamp(0, SLIDER_W) as u32;
    if yi >= VOL_SLIDER_Y - 8 && yi <= VOL_SLIDER_Y + SLIDER_H + 8 {
        let pct = ((rel * 100 + (SLIDER_W as u32 / 2)) / SLIDER_W as u32).min(100) as u8;
        return Some(ControlAction::SetVolume(pct));
    }
    if yi >= BRI_SLIDER_Y - 8 && yi <= BRI_SLIDER_Y + SLIDER_H + 8 {
        let bri = 0x18 + (rel * (0xFF - 0x18) as u32 / SLIDER_W as u32);
        return Some(ControlAction::SetBrightness(bri.min(255) as u8));
    }
    None
}

/// Hit-test a completed tap inside the Control Center.
pub fn tap_action(x: u16, y: u16) -> ControlAction {
    if let Some(a) = slider_drag_action(x, y) {
        return a;
    }
    let xi = x as i32;
    let yi = y as i32;

    // Row 1 tiles: WiFi / BLE
    if yi >= TILE_Y1 && yi <= TILE_Y1 + TILE_H {
        if xi >= TILE_X1 && xi <= TILE_X1 + TILE_W {
            return ControlAction::ToggleWifi;
        }
        if xi >= TILE_X2 && xi <= TILE_X2 + TILE_W {
            return ControlAction::ToggleBle;
        }
    }

    // Row 2 tiles: CPU / SFX
    if yi >= TILE_Y2 && yi <= TILE_Y2 + TILE_H {
        if xi >= TILE_X1 && xi <= TILE_X1 + TILE_W {
            return ControlAction::CycleCpu;
        }
        if xi >= TILE_X2 && xi <= TILE_X2 + TILE_W {
            return ControlAction::ToggleSfx;
        }
    }

    // Row 3 quick actions: NTP / Settings / Sleep
    if yi >= ACT_Y && yi <= ACT_Y + ACT_H {
        if xi >= ACT_X1 && xi <= ACT_X1 + ACT_W {
            return ControlAction::NtpSync;
        }
        if xi >= ACT_X2 && xi <= ACT_X2 + ACT_W {
            return ControlAction::OpenSettings;
        }
        if xi >= ACT_X3 && xi <= ACT_X3 + ACT_W {
            return ControlAction::SleepNow;
        }
    }

    // Bottom handle tap closes drawer
    if yi >= 438 {
        return ControlAction::Close;
    }

    ControlAction::None
}

/// Render the full Control Center surface into any DrawTarget.
pub fn render<D: DrawTarget<Color = Rgb565>>(
    d: &mut D,
    st: &ControlCenterState,
) -> Result<(), D::Error> {
    // Deep frosted midnight backdrop (distinct from pure black watchface)
    let bg = Rgb565::new(2, 4, 4);
    Rectangle::new(Point::zero(), Size::new(W as u32, H as u32))
        .into_styled(PrimitiveStyle::with_fill(bg))
        .draw(d)?;

    let white = MonoTextStyle::new(&FONT_10X20, Rgb565::WHITE);
    let dim_sm = MonoTextStyle::new(&FONT_8X13, Rgb565::new(16, 32, 18));
    let white_sm = MonoTextStyle::new(&FONT_8X13, Rgb565::WHITE);
    let dark_txt = MonoTextStyle::new(&FONT_10X20, Rgb565::new(2, 4, 4));

    // === Top Safe Header (Time + Battery, inset from rounded top corners) ===
    let mut tbuf = [0u8; 5];
    let tstr = fmt_hhmm(&mut tbuf, st.hours, st.minutes);
    Text::with_alignment(tstr, Point::new(112, 36), white, Alignment::Center).draw(d)?;

    let mut bbuf = [0u8; 10];
    let (bstr, bcol) = if !st.batt_present {
        ("USB", Rgb565::CYAN)
    } else {
        let c = if st.charging {
            Rgb565::GREEN
        } else if st.batt_pct <= 20 {
            Rgb565::RED
        } else {
            Rgb565::WHITE
        };
        (fmt_pct(&mut bbuf, st.batt_pct, st.charging), c)
    };
    Text::with_alignment(
        bstr,
        Point::new(298, 36),
        MonoTextStyle::new(&FONT_10X20, bcol),
        Alignment::Center,
    )
    .draw(d)?;

    let off_card = Rgb565::new(5, 10, 7);

    // === Tile 1: WiFi ===
    let wifi_bg = if st.wifi_on {
        Rgb565::new(2, 24, 31)
    } else if st.wifi_connecting {
        Rgb565::new(20, 26, 2)
    } else {
        off_card
    };
    let wifi_sub = if st.wifi_on {
        "CONNECTED"
    } else if st.wifi_connecting {
        "JOINING.."
    } else {
        "OFF"
    };
    draw_tile(d, TILE_X1, TILE_Y1, TILE_W, TILE_H, wifi_bg, "WiFi", wifi_sub, white, white_sm, dim_sm, st.wifi_on || st.wifi_connecting)?;

    // === Tile 2: Bluetooth ===
    let ble_bg = if st.ble_on {
        Rgb565::new(4, 18, 31)
    } else {
        off_card
    };
    draw_tile(
        d,
        TILE_X2,
        TILE_Y1,
        TILE_W,
        TILE_H,
        ble_bg,
        "BLE",
        if st.ble_on { "ADV ON" } else { "OFF" },
        white,
        white_sm,
        dim_sm,
        st.ble_on,
    )?;

    // === Tile 3: CPU Frequency ===
    let cpu_bg = match st.cpu_mhz {
        240 => Rgb565::new(24, 18, 2),
        160 => Rgb565::new(2, 22, 18),
        _ => Rgb565::new(3, 18, 8),
    };
    let mut cbuf = [0u8; 8];
    let cstr = fmt_mhz(&mut cbuf, st.cpu_mhz);
    draw_tile(d, TILE_X1, TILE_Y2, TILE_W, TILE_H, cpu_bg, "CPU", cstr, white, white_sm, dim_sm, true)?;

    // === Tile 4: Silent Mode (mutes all UI/keyboard/game SFX) ===
    let silent = !st.sfx_enabled || st.volume_pct == 0;
    let sfx_bg = if silent {
        Rgb565::new(22, 6, 6)
    } else {
        off_card
    };
    let sfx_sub = if st.volume_pct == 0 {
        "VOL 0%"
    } else if !st.sfx_enabled {
        "ON"
    } else {
        "OFF"
    };
    draw_tile(
        d,
        TILE_X2,
        TILE_Y2,
        TILE_W,
        TILE_H,
        sfx_bg,
        "SILENT",
        sfx_sub,
        white,
        white_sm,
        dim_sm,
        silent,
    )?;

    // === Slider 1: Discreet Master Volume Slider ===
    let mut vbuf = [0u8; 6];
    let vstr = if st.volume_pct == 0 {
        "MUTE"
    } else {
        fmt_pct(&mut vbuf, st.volume_pct, false)
    };
    draw_pill_slider(
        d,
        SLIDER_X,
        VOL_SLIDER_Y,
        SLIDER_W,
        SLIDER_H,
        st.volume_pct,
        Rgb565::new(4, 9, 7),
        Rgb565::new(10, 44, 24),
        "VOL",
        vstr,
        white,
        dark_txt,
    )?;

    // === Slider 2: Discreet AMOLED Brightness Slider ===
    let bri_pct = (((st.brightness as u32).saturating_sub(0x18) * 100) / (0xFF - 0x18) as u32).min(100) as u8;
    let mut lbuf = [0u8; 6];
    let lstr = fmt_pct(&mut lbuf, bri_pct, false);
    draw_pill_slider(
        d,
        SLIDER_X,
        BRI_SLIDER_Y,
        SLIDER_W,
        SLIDER_H,
        bri_pct,
        Rgb565::new(4, 9, 7),
        Rgb565::new(26, 46, 10),
        "LUX",
        lstr,
        white,
        dark_txt,
    )?;

    // === Quick Action Pills (NTP / Settings / Sleep) ===
    draw_action_pill(d, ACT_X1, ACT_Y, ACT_W, ACT_H, Rgb565::new(4, 14, 14), "NTP", white)?;
    draw_action_pill(d, ACT_X2, ACT_Y, ACT_W, ACT_H, Rgb565::new(7, 14, 10), "SETUP", white)?;
    draw_action_pill(d, ACT_X3, ACT_Y, ACT_W, ACT_H, Rgb565::new(14, 8, 8), "SLEEP", white)?;

    // === Bottom Pull-Up Handle Pill ===
    RoundedRectangle::with_equal_corners(
        Rectangle::new(Point::new(W / 2 - 34, 456), Size::new(68, 6)),
        Size::new(3, 3),
    )
    .into_styled(PrimitiveStyle::with_fill(Rgb565::new(14, 28, 16)))
    .draw(d)?;

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn draw_tile<D: DrawTarget<Color = Rgb565>>(
    d: &mut D,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    bg: Rgb565,
    title: &str,
    sub: &str,
    white: MonoTextStyle<'_, Rgb565>,
    white_sm: MonoTextStyle<'_, Rgb565>,
    dim_sm: MonoTextStyle<'_, Rgb565>,
    active: bool,
) -> Result<(), D::Error> {
    RoundedRectangle::with_equal_corners(
        Rectangle::new(Point::new(x, y), Size::new(w as u32, h as u32)),
        Size::new(18, 18),
    )
    .into_styled(PrimitiveStyle::with_fill(bg))
    .draw(d)?;

    let cx = x + w / 2;
    Text::with_alignment(title, Point::new(cx, y + 32), white, Alignment::Center).draw(d)?;
    Text::with_alignment(
        sub,
        Point::new(cx, y + 54),
        if active { white_sm } else { dim_sm },
        Alignment::Center,
    )
    .draw(d)?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn draw_pill_slider<D: DrawTarget<Color = Rgb565>>(
    d: &mut D,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    pct: u8,
    track_col: Rgb565,
    fill_col: Rgb565,
    label: &str,
    val_str: &str,
    light_txt: MonoTextStyle<'_, Rgb565>,
    dark_txt: MonoTextStyle<'_, Rgb565>,
) -> Result<(), D::Error> {
    let r = 18u32;
    RoundedRectangle::with_equal_corners(
        Rectangle::new(Point::new(x, y), Size::new(w as u32, h as u32)),
        Size::new(r, r),
    )
    .into_styled(PrimitiveStyle::with_fill(track_col))
    .draw(d)?;

    let fill_w = ((pct.min(100) as i32 * w) / 100).clamp(0, w);
    if fill_w >= 20 {
        RoundedRectangle::with_equal_corners(
            Rectangle::new(Point::new(x, y), Size::new(fill_w as u32, h as u32)),
            Size::new(r, r),
        )
        .into_styled(PrimitiveStyle::with_fill(fill_col))
        .draw(d)?;
    }

    let text_y = y + h / 2 + 7;
    let left_style = if fill_w > 78 { dark_txt } else { light_txt };
    let right_style = if fill_w > w - 76 { dark_txt } else { light_txt };
    Text::new(label, Point::new(x + 18, text_y), left_style).draw(d)?;
    Text::with_alignment(val_str, Point::new(x + w - 18, text_y), right_style, Alignment::Right)
        .draw(d)?;
    Ok(())
}

fn draw_action_pill<D: DrawTarget<Color = Rgb565>>(
    d: &mut D,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    bg: Rgb565,
    label: &str,
    style: MonoTextStyle<'_, Rgb565>,
) -> Result<(), D::Error> {
    RoundedRectangle::with_equal_corners(
        Rectangle::new(Point::new(x, y), Size::new(w as u32, h as u32)),
        Size::new(16, 16),
    )
    .into_styled(PrimitiveStyle::with_fill(bg))
    .draw(d)?;
    Text::with_alignment(label, Point::new(x + w / 2, y + h / 2 + 7), style, Alignment::Center)
        .draw(d)?;
    Ok(())
}

fn fmt_hhmm<'a>(buf: &'a mut [u8; 5], h: u8, m: u8) -> &'a str {
    buf[0] = b'0' + (h / 10) % 10;
    buf[1] = b'0' + h % 10;
    buf[2] = b':';
    buf[3] = b'0' + (m / 10) % 10;
    buf[4] = b'0' + m % 10;
    core::str::from_utf8(buf).unwrap_or("00:00")
}

fn fmt_pct<'a>(buf: &'a mut [u8], pct: u8, chg: bool) -> &'a str {
    let mut p = 0;
    if pct >= 100 {
        buf[p] = b'1'; p += 1;
        buf[p] = b'0'; p += 1;
        buf[p] = b'0'; p += 1;
    } else if pct >= 10 {
        buf[p] = b'0' + pct / 10; p += 1;
        buf[p] = b'0' + pct % 10; p += 1;
    } else {
        buf[p] = b'0' + pct; p += 1;
    }
    buf[p] = b'%'; p += 1;
    if chg && p + 1 < buf.len() {
        buf[p] = b'+'; p += 1;
    }
    core::str::from_utf8(&buf[..p]).unwrap_or("?%")
}

fn fmt_mhz<'a>(buf: &'a mut [u8; 8], mhz: u16) -> &'a str {
    let mut p = 0;
    if mhz >= 100 {
        buf[p] = b'0' + (mhz / 100) as u8; p += 1;
    }
    buf[p] = b'0' + ((mhz / 10) % 10) as u8; p += 1;
    buf[p] = b'0' + (mhz % 10) as u8; p += 1;
    for &b in b" MHz" {
        if p < buf.len() {
            buf[p] = b;
            p += 1;
        }
    }
    core::str::from_utf8(&buf[..p]).unwrap_or("80 MHz")
}
