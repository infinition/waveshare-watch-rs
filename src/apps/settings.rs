// Settings app: WiFi SSID/password with responsive T9 keyboard, timezone offset, and NTP sync.

use embedded_graphics::geometry::Point as EgPoint;
use embedded_graphics::mono_font::ascii::{FONT_8X13, FONT_10X20};
use embedded_graphics::mono_font::MonoTextStyle;
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{PrimitiveStyle, Rectangle, RoundedRectangle};
use embedded_graphics::text::{Alignment, Text};

use crate::peripherals::wifi::{WifiConfig, WifiState};
use crate::ui::t9_keyboard::{T9Action, T9Keyboard};

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsField {
    Ssid,
    Password,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SettingsAction {
    None,
    ConnectWifi,
    DisconnectWifi,
    SyncNtp,
    TimezoneChanged(i8),
}

pub struct SettingsApp {
    pub wifi_config: WifiConfig,
    pub wifi_state: WifiState,
    pub keyboard: T9Keyboard,
    pub tz_offset_hours: i8,
    pub ntp_status: &'static str,
    active_field: SettingsField,
    editing: bool,
    show_password: bool,
    dirty: bool,
}

impl SettingsApp {
    pub fn new(default_tz_hours: i8) -> Self {
        Self {
            wifi_config: WifiConfig::new(),
            wifi_state: WifiState::Disconnected,
            keyboard: T9Keyboard::new(),
            tz_offset_hours: default_tz_hours,
            ntp_status: "Not synced",
            active_field: SettingsField::Ssid,
            editing: false,
            show_password: false,
            dirty: true,
        }
    }

    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    pub fn take_dirty(&mut self) -> bool {
        let d = self.dirty;
        self.dirty = false;
        d
    }

    pub fn set_wifi_state(&mut self, state: WifiState) {
        if self.wifi_state != state {
            self.wifi_state = state;
            self.dirty = true;
        }
    }

    pub fn set_ntp_status(&mut self, status: &'static str) {
        if self.ntp_status != status {
            self.ntp_status = status;
            self.dirty = true;
        }
    }

    pub fn update(&mut self, dt_ms: u32) {
        if self.keyboard.update(dt_ms) {
            self.sync_keyboard_to_field();
            self.dirty = true;
        }
    }

    fn sync_keyboard_to_field(&mut self) {
        match self.active_field {
            SettingsField::Ssid => self.wifi_config.set_ssid(self.keyboard.get_text()),
            SettingsField::Password => self.wifi_config.set_password(self.keyboard.get_text()),
        }
    }

    /// Handle tap at screen position. Returns an action if WiFi/NTP/TZ changed.
    pub fn handle_tap(&mut self, x: u16, y: u16) -> SettingsAction {
        let xi = x as i32;
        let yi = y as i32;

        if self.keyboard.is_active() {
            match self.keyboard.handle_tap(x, y) {
                T9Action::Changed => {
                    self.sync_keyboard_to_field();
                    self.dirty = true;
                    return SettingsAction::None;
                }
                T9Action::Done => {
                    self.sync_keyboard_to_field();
                    self.editing = false;
                    self.dirty = true;
                    return SettingsAction::None;
                }
                T9Action::None => {
                    // Tap above keyboard closes it cleanly and preserves text
                    if yi < 168 {
                        self.sync_keyboard_to_field();
                        self.keyboard.hide();
                        self.editing = false;
                        self.dirty = true;
                        // Fall through so tapping the other field switches right away
                    } else {
                        return SettingsAction::None;
                    }
                }
            }
        }

        // SSID field (y = 52..104)
        if yi >= 52 && yi < 106 {
            self.active_field = SettingsField::Ssid;
            let current = self.wifi_config.ssid_str();
            let mut copy = [0u8; 32];
            let len = current.len().min(32);
            copy[..len].copy_from_slice(&current.as_bytes()[..len]);
            self.keyboard
                .set_text(core::str::from_utf8(&copy[..len]).unwrap_or(""));
            self.keyboard.show();
            self.editing = true;
            self.dirty = true;
            return SettingsAction::None;
        }

        // Password field (y = 112..164)
        if yi >= 112 && yi < 166 {
            // Eye / show-password toggle on the right edge (x >= 325)
            if xi >= 312 {
                self.show_password = !self.show_password;
                self.dirty = true;
                return SettingsAction::None;
            }
            self.active_field = SettingsField::Password;
            let current = self.wifi_config.password_str();
            let mut copy = [0u8; 64];
            let len = current.len().min(64);
            copy[..len].copy_from_slice(&current.as_bytes()[..len]);
            self.keyboard
                .set_text(core::str::from_utf8(&copy[..len]).unwrap_or(""));
            self.keyboard.show();
            self.editing = true;
            self.dirty = true;
            return SettingsAction::None;
        }

        // Connect / Disconnect button (y = 180..226)
        if yi >= 180 && yi < 228 {
            self.dirty = true;
            return match self.wifi_state {
                WifiState::Connected | WifiState::Connecting => SettingsAction::DisconnectWifi,
                WifiState::Disconnected | WifiState::Error => SettingsAction::ConnectWifi,
            };
        }

        // Timezone row (y = 246..298): [-] at x=20..100, [+] at x=310..390
        if yi >= 246 && yi < 302 {
            if xi >= 15 && xi <= 110 && self.tz_offset_hours > -12 {
                self.tz_offset_hours -= 1;
                self.dirty = true;
                return SettingsAction::TimezoneChanged(self.tz_offset_hours);
            }
            if xi >= 300 && xi <= 395 && self.tz_offset_hours < 14 {
                self.tz_offset_hours += 1;
                self.dirty = true;
                return SettingsAction::TimezoneChanged(self.tz_offset_hours);
            }
        }

        // NTP Sync button (y = 318..366)
        if yi >= 316 && yi < 368 {
            self.dirty = true;
            return SettingsAction::SyncNtp;
        }

        SettingsAction::None
    }

    pub fn render<D: DrawTarget<Color = Rgb565>>(&self, d: &mut D) {
        let _ = Rectangle::new(EgPoint::zero(), Size::new(410, 502))
            .into_styled(PrimitiveStyle::with_fill(Rgb565::BLACK))
            .draw(d);

        let title = MonoTextStyle::new(&FONT_10X20, Rgb565::CYAN);
        let label = MonoTextStyle::new(&FONT_8X13, Rgb565::CSS_GRAY);
        let value = MonoTextStyle::new(&FONT_10X20, Rgb565::WHITE);

        let _ = Text::with_alignment("SETTINGS", EgPoint::new(205, 32), title, Alignment::Center)
            .draw(d);

        // SSID field (inset from rounded top corners)
        let ssid_bg = if self.active_field == SettingsField::Ssid && self.editing {
            Rgb565::new(2, 12, 14)
        } else {
            Rgb565::new(3, 6, 4)
        };
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(EgPoint::new(26, 54), Size::new(358, 50)),
            Size::new(10, 10),
        )
        .into_styled(PrimitiveStyle::with_fill(ssid_bg))
        .draw(d);
        let _ = Text::new("WiFi SSID", EgPoint::new(36, 70), label).draw(d);
        let ssid = self.wifi_config.ssid_str();
        let ssid_disp = if ssid.is_empty() {
            "(tap to enter)"
        } else if ssid.len() > 30 {
            &ssid[..30]
        } else {
            ssid
        };
        let _ = Text::new(ssid_disp, EgPoint::new(36, 95), value).draw(d);

        // Password field
        let pass_bg = if self.active_field == SettingsField::Password && self.editing {
            Rgb565::new(2, 12, 14)
        } else {
            Rgb565::new(3, 6, 4)
        };
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(EgPoint::new(26, 112), Size::new(358, 50)),
            Size::new(10, 10),
        )
        .into_styled(PrimitiveStyle::with_fill(pass_bg))
        .draw(d);
        let _ = Text::new("Password", EgPoint::new(36, 128), label).draw(d);
        let pass = self.wifi_config.password_str();
        if pass.is_empty() {
            let _ = Text::new("(tap to enter)", EgPoint::new(36, 153), value).draw(d);
        } else if self.show_password {
            let disp = if pass.len() > 24 { &pass[..24] } else { pass };
            let _ = Text::new(disp, EgPoint::new(36, 153), value).draw(d);
        } else {
            let stars = [b'*'; 18];
            let n = pass.len().min(18);
            let s = core::str::from_utf8(&stars[..n]).unwrap_or("****");
            let _ = Text::new(s, EgPoint::new(36, 153), value).draw(d);
        }
        // Show/Hide button inside password row
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(EgPoint::new(318, 121), Size::new(56, 32)),
            Size::new(6, 6),
        )
        .into_styled(PrimitiveStyle::with_fill(Rgb565::new(5, 10, 8)))
        .draw(d);
        let _ = Text::with_alignment(
            if self.show_password { "HIDE" } else { "SHOW" },
            EgPoint::new(346, 142),
            MonoTextStyle::new(&FONT_8X13, Rgb565::CYAN),
            Alignment::Center,
        )
        .draw(d);

        if self.keyboard.is_active() {
            self.keyboard.render(d);
            return;
        }

        // Connect / Disconnect button
        let (btn_color, btn_text) = match self.wifi_state {
            WifiState::Disconnected => (Rgb565::new(0, 16, 26), "CONNECT WIFI"),
            WifiState::Connecting => (Rgb565::new(20, 28, 0), "CONNECTING..."),
            WifiState::Connected => (Rgb565::new(2, 22, 4), "CONNECTED (TAP OFF)"),
            WifiState::Error => (Rgb565::new(22, 4, 4), "FAILED (RETRY)"),
        };
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(EgPoint::new(40, 182), Size::new(330, 44)),
            Size::new(10, 10),
        )
        .into_styled(PrimitiveStyle::with_fill(btn_color))
        .draw(d);
        let _ = Text::with_alignment(btn_text, EgPoint::new(205, 211), value, Alignment::Center)
            .draw(d);

        // Timezone row
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(EgPoint::new(20, 248), Size::new(76, 48)),
            Size::new(8, 8),
        )
        .into_styled(PrimitiveStyle::with_fill(Rgb565::new(4, 8, 12)))
        .draw(d);
        let _ = Text::with_alignment("-", EgPoint::new(58, 279), value, Alignment::Center).draw(d);

        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(EgPoint::new(314, 248), Size::new(76, 48)),
            Size::new(8, 8),
        )
        .into_styled(PrimitiveStyle::with_fill(Rgb565::new(4, 8, 12)))
        .draw(d);
        let _ = Text::with_alignment("+", EgPoint::new(352, 279), value, Alignment::Center).draw(d);

        let mut tz_buf = [0u8; 12];
        let tz_str = fmt_tz(&mut tz_buf, self.tz_offset_hours);
        let _ = Text::with_alignment("TIMEZONE", EgPoint::new(205, 264), label, Alignment::Center)
            .draw(d);
        let _ = Text::with_alignment(tz_str, EgPoint::new(205, 290), value, Alignment::Center)
            .draw(d);

        // NTP Sync button
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(EgPoint::new(40, 318), Size::new(330, 44)),
            Size::new(10, 10),
        )
        .into_styled(PrimitiveStyle::with_fill(Rgb565::new(4, 12, 18)))
        .draw(d);
        let _ = Text::with_alignment("SYNC TIME (NTP)", EgPoint::new(205, 347), value, Alignment::Center)
            .draw(d);

        let _ = Text::with_alignment(
            self.ntp_status,
            EgPoint::new(205, 392),
            MonoTextStyle::new(&FONT_8X13, Rgb565::CSS_GRAY),
            Alignment::Center,
        )
        .draw(d);

        let _ = Text::with_alignment(
            "BOOT button: back to launcher",
            EgPoint::new(205, 476),
            label,
            Alignment::Center,
        )
        .draw(d);
    }
}

fn fmt_tz<'a>(buf: &'a mut [u8; 12], hours: i8) -> &'a str {
    let mut p = 0;
    for &b in b"UTC" {
        buf[p] = b;
        p += 1;
    }
    if hours >= 0 {
        buf[p] = b'+';
        p += 1;
    } else {
        buf[p] = b'-';
        p += 1;
    }
    let v = hours.unsigned_abs();
    if v >= 10 {
        buf[p] = b'0' + v / 10;
        p += 1;
    }
    buf[p] = b'0' + v % 10;
    p += 1;
    core::str::from_utf8(&buf[..p]).unwrap_or("UTC+0")
}
