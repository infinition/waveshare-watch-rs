// Minimalist AMOLED Watchface (pure black background, generous negative space,
// top Control Center pull-down handle, active-only status indicators, and dirty-rect flushes).

use embedded_graphics::mono_font::ascii::{FONT_8X13, FONT_10X20};
use embedded_graphics::mono_font::MonoTextStyle;
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{PrimitiveStyle, Rectangle, RoundedRectangle};
use embedded_graphics::text::{Alignment, Text};

use crate::board;
use crate::ui::segments;

const SCREEN_CX: i32 = board::LCD_WIDTH as i32 / 2;

const TIME_Y: i32 = 152;
const TIME_DW: i32 = 36;
const TIME_DH: i32 = 64;
const TIME_GAP: i32 = 6;
const TIME_CW: i32 = 14;
const TIME_TOTAL_W: i32 = 6 * TIME_DW + 2 * TIME_CW + 7 * TIME_GAP;
const TIME_PAD: i32 = 6;

const BATTERY_Y: i32 = 294;
const BATTERY_REGION_W: i32 = 190;
const BATTERY_REGION_H: i32 = 52;

// Minimalist bottom Apps pill (clear of page dots and rounded bottom corners)
const APPS_BTN_X: i32 = 133;
const APPS_BTN_Y: i32 = 418;
const APPS_BTN_W: i32 = 144;
const APPS_BTN_H: i32 = 40;

#[derive(Clone, Copy, Debug)]
pub struct FlushRegion {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

impl FlushRegion {
    const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self {
            x: x as u16,
            y: y as u16,
            w: w as u16,
            h: h as u16,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct RenderOutcome {
    pub full_redraw: bool,
    pub time_region: Option<FlushRegion>,
    pub battery_region: Option<FlushRegion>,
}

pub struct WatchFace {
    pub hours: u8,
    pub minutes: u8,
    pub seconds: u8,
    battery_present: bool,
    battery_percent: u8,
    battery_voltage: u16,
    is_charging: bool,
    day: u8,
    month: u8,
    year: u8,
    full_redraw: bool,
    time_changed: bool,
    battery_changed: bool,
    pub wifi_connected: bool,
    pub ble_on: bool,
    pub muted: bool,
    pub brightness: u8,
    pub cpu_mhz: u16,
}

impl WatchFace {
    pub fn new() -> Self {
        Self {
            hours: 0,
            minutes: 0,
            seconds: 0,
            battery_present: false,
            battery_percent: 0,
            battery_voltage: 0,
            is_charging: false,
            day: 1,
            month: 1,
            year: 26,
            full_redraw: true,
            time_changed: false,
            battery_changed: false,
            wifi_connected: false,
            ble_on: false,
            muted: false,
            brightness: 0xB0,
            cpu_mhz: 80,
        }
    }

    pub fn update_time(&mut self, h: u8, m: u8, s: u8) {
        if self.hours != h || self.minutes != m || self.seconds != s {
            self.hours = h;
            self.minutes = m;
            self.seconds = s;
            self.time_changed = true;
        }
    }

    pub fn update_date(&mut self, day: u8, month: u8, year: u8) {
        if self.day != day || self.month != month || self.year != year {
            self.day = day;
            self.month = month;
            self.year = year;
            self.full_redraw = true;
        }
    }

    pub fn update_battery(&mut self, present: bool, pct: u8, mv: u16, chg: bool) {
        if self.battery_present != present
            || self.battery_percent != pct
            || self.battery_voltage != mv
            || self.is_charging != chg
        {
            self.battery_present = present;
            self.battery_percent = pct;
            self.battery_voltage = mv;
            self.is_charging = chg;
            self.battery_changed = true;
        }
    }

    pub fn force_redraw(&mut self) {
        self.full_redraw = true;
    }

    pub fn needs_render(&self) -> bool {
        self.full_redraw || self.time_changed || self.battery_changed
    }

    pub fn cycle_cpu(&mut self) -> u16 {
        self.cpu_mhz = match self.cpu_mhz {
            80 => 160,
            160 => 240,
            _ => 80,
        };
        self.full_redraw = true;
        self.cpu_mhz
    }

    pub fn is_apps_zone(x: u16, y: u16) -> bool {
        let xi = x as i32;
        let yi = y as i32;
        xi >= APPS_BTN_X - 16
            && xi <= APPS_BTN_X + APPS_BTN_W + 16
            && yi >= APPS_BTN_Y - 14
            && yi <= APPS_BTN_Y + APPS_BTN_H + 14
    }

    fn draw_wifi_icon<D: DrawTarget<Color = Rgb565>>(
        d: &mut D,
        x: i32,
        y: i32,
        color: Rgb565,
    ) -> Result<(), D::Error> {
        let px = |dx: i32, dy: i32, w: u32, h: u32| {
            Rectangle::new(Point::new(x + dx, y + dy), Size::new(w, h))
                .into_styled(PrimitiveStyle::with_fill(color))
        };
        px(7, 12, 2, 2).draw(d)?;
        px(5, 9, 6, 1).draw(d)?;
        px(4, 8, 1, 1).draw(d)?;
        px(11, 8, 1, 1).draw(d)?;
        px(3, 5, 10, 1).draw(d)?;
        px(2, 4, 1, 1).draw(d)?;
        px(13, 4, 1, 1).draw(d)?;
        px(1, 1, 14, 1).draw(d)?;
        px(0, 0, 1, 1).draw(d)?;
        px(15, 0, 1, 1).draw(d)?;
        Ok(())
    }

    fn draw_ble_icon<D: DrawTarget<Color = Rgb565>>(
        d: &mut D,
        x: i32,
        y: i32,
        color: Rgb565,
    ) -> Result<(), D::Error> {
        let px = |dx: i32, dy: i32, w: u32, h: u32| {
            Rectangle::new(Point::new(x + dx, y + dy), Size::new(w, h))
                .into_styled(PrimitiveStyle::with_fill(color))
        };
        px(5, 0, 1, 16).draw(d)?;
        px(6, 1, 1, 1).draw(d)?;
        px(7, 2, 1, 1).draw(d)?;
        px(8, 3, 1, 1).draw(d)?;
        px(7, 4, 1, 1).draw(d)?;
        px(6, 5, 1, 1).draw(d)?;
        px(1, 4, 1, 1).draw(d)?;
        px(2, 5, 1, 1).draw(d)?;
        px(3, 6, 1, 1).draw(d)?;
        px(4, 7, 1, 1).draw(d)?;
        px(4, 8, 1, 1).draw(d)?;
        px(3, 9, 1, 1).draw(d)?;
        px(2, 10, 1, 1).draw(d)?;
        px(1, 11, 1, 1).draw(d)?;
        px(6, 10, 1, 1).draw(d)?;
        px(7, 11, 1, 1).draw(d)?;
        px(8, 12, 1, 1).draw(d)?;
        px(7, 13, 1, 1).draw(d)?;
        px(6, 14, 1, 1).draw(d)?;
        Ok(())
    }

    /// Always-On Display mode: dimmed HH:MM on pure black AMOLED background.
    pub fn render_aod<D: DrawTarget<Color = Rgb565>>(&mut self, d: &mut D) -> Result<(), D::Error> {
        let w = board::LCD_WIDTH as u32;
        let h = board::LCD_HEIGHT as u32;
        Rectangle::new(Point::zero(), Size::new(w, h))
            .into_styled(PrimitiveStyle::with_fill(Rgb565::BLACK))
            .draw(d)?;

        let cx = SCREEN_CX;
        let cy = (board::LCD_HEIGHT as i32) / 2 - 40;
        let dim_white = Rgb565::new(18, 36, 18);

        segments::draw_hhmm(d, cx, cy, self.hours, self.minutes, dim_white, Rgb565::BLACK)?;

        let mut buf = [0u8; 4];
        let s = if self.battery_present {
            fmt_bat_short(&mut buf, self.battery_percent)
        } else {
            "USB"
        };
        let style = MonoTextStyle::new(&FONT_10X20, Rgb565::new(8, 16, 8));
        Text::with_alignment(s, Point::new(cx, cy + 110), style, Alignment::Center).draw(d)?;

        self.full_redraw = true;
        self.time_changed = false;
        self.battery_changed = false;
        Ok(())
    }

    pub fn render<D: DrawTarget<Color = Rgb565>>(
        &mut self,
        d: &mut D,
    ) -> Result<RenderOutcome, D::Error> {
        if !self.full_redraw && !self.time_changed && !self.battery_changed {
            return Ok(RenderOutcome::default());
        }

        let w = board::LCD_WIDTH as i32;
        let h = board::LCD_HEIGHT as i32;
        let cx = SCREEN_CX;

        if self.full_redraw {
            Rectangle::new(Point::zero(), Size::new(w as u32, h as u32))
                .into_styled(PrimitiveStyle::with_fill(Rgb565::BLACK))
                .draw(d)?;

            // Discreet iOS Control Center pull-down pill at top center
            RoundedRectangle::with_equal_corners(
                Rectangle::new(Point::new(cx - 26, 12), Size::new(52, 4)),
                Size::new(2, 2),
            )
            .into_styled(PrimitiveStyle::with_fill(Rgb565::new(8, 16, 10)))
            .draw(d)?;

            // Active-only compact status badges (centered safely below top bezel curve)
            let mut badge_x = cx - 26;
            if self.wifi_connected {
                Self::draw_wifi_icon(d, badge_x, 34, Rgb565::new(4, 34, 31))?;
                badge_x += 26;
            }
            if self.ble_on {
                Self::draw_ble_icon(d, badge_x, 33, Rgb565::new(4, 20, 31))?;
                badge_x += 20;
            }
            if self.muted {
                let mut_style = MonoTextStyle::new(&FONT_8X13, Rgb565::new(22, 12, 12));
                Text::new("MUTE", Point::new(badge_x, 45), mut_style).draw(d)?;
            }

            // Hero Time (centered cleanly with wide pure-black margins)
            segments::draw_time(
                d,
                cx,
                TIME_Y,
                self.hours,
                self.minutes,
                self.seconds,
                Rgb565::WHITE,
                Rgb565::BLACK,
            )?;

            // Minimalist date line
            let mut date_buf = [0u8; 12];
            let ds = fmt_date_fr(&mut date_buf, self.day, self.month, self.year);
            let date_style = MonoTextStyle::new(&FONT_10X20, Rgb565::new(16, 34, 18));
            Text::with_alignment(ds, Point::new(cx, 246), date_style, Alignment::Center).draw(d)?;

            // Subtle hairline accent divider
            Rectangle::new(Point::new(cx - 34, 268), Size::new(68, 2))
                .into_styled(PrimitiveStyle::with_fill(Rgb565::new(4, 14, 12)))
                .draw(d)?;

            // Sleek compact battery indicator
            self.draw_battery(d, cx, BATTERY_Y)?;

            // Clean bottom Apps pill
            RoundedRectangle::with_equal_corners(
                Rectangle::new(
                    Point::new(APPS_BTN_X, APPS_BTN_Y),
                    Size::new(APPS_BTN_W as u32, APPS_BTN_H as u32),
                ),
                Size::new(20, 20),
            )
            .into_styled(PrimitiveStyle::with_fill(Rgb565::new(4, 9, 7)))
            .draw(d)?;
            Text::with_alignment(
                "APPS",
                Point::new(cx, APPS_BTN_Y + 26),
                MonoTextStyle::new(&FONT_10X20, Rgb565::new(22, 46, 24)),
                Alignment::Center,
            )
            .draw(d)?;

            // 4-dot page indicator
            crate::ui::pages::draw_page_dots(d, 0)?;

            self.full_redraw = false;
            self.time_changed = false;
            self.battery_changed = false;
            return Ok(RenderOutcome {
                full_redraw: true,
                ..RenderOutcome::default()
            });
        }

        let mut outcome = RenderOutcome::default();

        if self.time_changed {
            let tr = Self::time_region();
            Rectangle::new(
                Point::new(tr.x as i32, tr.y as i32),
                Size::new(tr.w as u32, tr.h as u32),
            )
            .into_styled(PrimitiveStyle::with_fill(Rgb565::BLACK))
            .draw(d)?;
            segments::draw_time(
                d,
                cx,
                TIME_Y,
                self.hours,
                self.minutes,
                self.seconds,
                Rgb565::WHITE,
                Rgb565::BLACK,
            )?;
            self.time_changed = false;
            outcome.time_region = Some(tr);
        }

        if self.battery_changed {
            let br = Self::battery_region();
            Rectangle::new(
                Point::new(br.x as i32, br.y as i32),
                Size::new(br.w as u32, br.h as u32),
            )
            .into_styled(PrimitiveStyle::with_fill(Rgb565::BLACK))
            .draw(d)?;
            self.draw_battery(d, cx, BATTERY_Y)?;
            self.battery_changed = false;
            outcome.battery_region = Some(br);
        }

        Ok(outcome)
    }

    fn draw_battery<D: DrawTarget<Color = Rgb565>>(
        &self,
        d: &mut D,
        cx: i32,
        y: i32,
    ) -> Result<(), D::Error> {
        let bw = 136i32;
        let bh = 8i32;
        let bx = cx - bw / 2;

        // Sleek thin pill bar
        RoundedRectangle::with_equal_corners(
            Rectangle::new(Point::new(bx, y), Size::new(bw as u32, bh as u32)),
            Size::new(4, 4),
        )
        .into_styled(PrimitiveStyle::with_fill(Rgb565::new(5, 10, 6)))
        .draw(d)?;

        if !self.battery_present {
            RoundedRectangle::with_equal_corners(
                Rectangle::new(Point::new(bx, y), Size::new(bw as u32, bh as u32)),
                Size::new(4, 4),
            )
            .into_styled(PrimitiveStyle::with_fill(Rgb565::new(0, 22, 28)))
            .draw(d)?;
            Text::with_alignment(
                "USB POWER",
                Point::new(cx, y + 32),
                MonoTextStyle::new(&FONT_10X20, Rgb565::CYAN),
                Alignment::Center,
            )
            .draw(d)?;
            return Ok(());
        }

        let fw = ((self.battery_percent as i32).min(100) * bw) / 100;
        let fc = if self.is_charging {
            Rgb565::GREEN
        } else if self.battery_percent > 50 {
            Rgb565::new(6, 46, 14)
        } else if self.battery_percent > 20 {
            Rgb565::YELLOW
        } else {
            Rgb565::RED
        };

        if fw >= 8 {
            RoundedRectangle::with_equal_corners(
                Rectangle::new(Point::new(bx, y), Size::new(fw as u32, bh as u32)),
                Size::new(4, 4),
            )
            .into_styled(PrimitiveStyle::with_fill(fc))
            .draw(d)?;
        }

        let mut buf = [0u8; 16];
        let s = fmt_batt(&mut buf, self.battery_percent, self.is_charging);
        let st = if self.is_charging {
            MonoTextStyle::new(&FONT_10X20, Rgb565::GREEN)
        } else {
            MonoTextStyle::new(&FONT_10X20, Rgb565::new(22, 46, 24))
        };
        Text::with_alignment(s, Point::new(cx, y + 32), st, Alignment::Center).draw(d)?;
        Ok(())
    }

    pub fn time_region() -> FlushRegion {
        FlushRegion::new(
            SCREEN_CX - TIME_TOTAL_W / 2 - TIME_PAD,
            TIME_Y - TIME_PAD,
            TIME_TOTAL_W + TIME_PAD * 2,
            TIME_DH + TIME_PAD * 2,
        )
    }

    pub fn battery_region() -> FlushRegion {
        FlushRegion::new(
            SCREEN_CX - BATTERY_REGION_W / 2,
            BATTERY_Y - 4,
            BATTERY_REGION_W,
            BATTERY_REGION_H,
        )
    }
}

fn fmt_date_fr<'a>(buf: &'a mut [u8; 12], d: u8, m: u8, y: u8) -> &'a str {
    let mut p = 0;
    buf[p] = b'0' + d / 10; p += 1;
    buf[p] = b'0' + d % 10; p += 1;
    buf[p] = b'/'; p += 1;
    buf[p] = b'0' + m / 10; p += 1;
    buf[p] = b'0' + m % 10; p += 1;
    buf[p] = b'/'; p += 1;
    buf[p] = b'2'; p += 1;
    buf[p] = b'0'; p += 1;
    buf[p] = b'0' + y / 10; p += 1;
    buf[p] = b'0' + y % 10; p += 1;
    core::str::from_utf8(&buf[..p]).unwrap_or("??/??/????")
}

fn fmt_batt<'a>(buf: &'a mut [u8; 16], pct: u8, chg: bool) -> &'a str {
    let mut p = 0;
    if pct >= 100 { buf[p] = b'1'; p += 1; buf[p] = b'0'; p += 1; buf[p] = b'0'; p += 1; }
    else if pct >= 10 { buf[p] = b'0' + pct / 10; p += 1; buf[p] = b'0' + pct % 10; p += 1; }
    else { buf[p] = b'0' + pct; p += 1; }
    buf[p] = b'%'; p += 1;
    if chg { for &c in b" CHG" { buf[p] = c; p += 1; } }
    core::str::from_utf8(&buf[..p]).unwrap_or("?%")
}

fn fmt_bat_short<'a>(buf: &'a mut [u8; 4], pct: u8) -> &'a str {
    let mut p = 0;
    if pct >= 100 { buf[p] = b'1'; p += 1; buf[p] = b'0'; p += 1; buf[p] = b'0'; p += 1; }
    else if pct >= 10 { buf[p] = b'0' + pct / 10; p += 1; buf[p] = b'0' + pct % 10; p += 1; }
    else { buf[p] = b'0' + pct; p += 1; }
    buf[p] = b'%'; p += 1;
    core::str::from_utf8(&buf[..p]).unwrap_or("?%")
}
