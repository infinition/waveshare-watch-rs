// MP3 Player UI & controller for SD card playback via nanomp3 + ES8311 + I2S DMA

use embedded_graphics::geometry::Point as EgPoint;
use embedded_graphics::mono_font::ascii::{FONT_8X13, FONT_10X20};
use embedded_graphics::mono_font::MonoTextStyle;
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{Circle, PrimitiveStyle, Rectangle, RoundedRectangle};
use embedded_graphics::text::{Alignment, Text};

use crate::peripherals::touch::SwipeDirection;

const W: i32 = 410;
const H: i32 = 502;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PlayerState {
    Stopped,
    Playing,
    Paused,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mp3Action {
    None,
    TogglePlayPause,
    NextTrack,
    PrevTrack,
    VolumeChanged(u8),
}

pub struct Mp3Player {
    pub state: PlayerState,
    pub track_index: usize,
    pub track_count: usize,
    track_name: [u8; 32],
    track_name_len: usize,
    pub progress: u8,     // 0..=100
    pub volume_pct: u8,   // 0..=100
    pub sample_rate: u32, // Hz
    pub bitrate_kbps: u32,
    pub sd_status: &'static str,
    dirty: bool,
}

impl Mp3Player {
    pub fn new() -> Self {
        let mut p = Self {
            state: PlayerState::Stopped,
            track_index: 0,
            track_count: 0,
            track_name: [0; 32],
            track_name_len: 0,
            progress: 0,
            volume_pct: 75,
            sample_rate: 0,
            bitrate_kbps: 0,
            sd_status: "No SD card",
            dirty: true,
        };
        p.set_track_name("No MP3 files");
        p
    }

    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    pub fn take_dirty(&mut self) -> bool {
        let d = self.dirty;
        self.dirty = false;
        d
    }

    pub fn set_track_count(&mut self, count: usize) {
        self.track_count = count;
        self.dirty = true;
    }

    pub fn set_track_name(&mut self, name: &str) {
        let bytes = name.as_bytes();
        let len = bytes.len().min(32);
        self.track_name[..len].copy_from_slice(&bytes[..len]);
        self.track_name_len = len;
        self.dirty = true;
    }

    pub fn set_progress(&mut self, pct: u8) {
        let p = pct.min(100);
        if self.progress != p {
            self.progress = p;
            self.dirty = true;
        }
    }

    pub fn set_stream_info(&mut self, sample_rate: u32, bitrate_kbps: u32) {
        if self.sample_rate != sample_rate || self.bitrate_kbps != bitrate_kbps {
            self.sample_rate = sample_rate;
            self.bitrate_kbps = bitrate_kbps;
            self.dirty = true;
        }
    }

    pub fn set_state(&mut self, state: PlayerState) {
        if self.state != state {
            self.state = state;
            self.dirty = true;
        }
    }

    /// Update synced master volume (0..=100%).
    pub fn set_volume_pct(&mut self, pct: u8) {
        let clamped = pct.min(100);
        if self.volume_pct != clamped {
            self.volume_pct = clamped;
            self.dirty = true;
        }
    }

    /// Map 0..=100% UI volume to ES8311 DAC register.
    pub fn codec_volume_reg(&self) -> u8 {
        crate::peripherals::audio::volume_pct_to_codec_reg(self.volume_pct)
    }

    /// Live drag or tap on the discreet MP3 volume slider bar.
    pub fn volume_from_touch(&mut self, x: u16, y: u16) -> Option<u8> {
        let xi = x as i32;
        let yi = y as i32;
        const SX: i32 = 54;
        const SW: i32 = 302;
        const SY: i32 = 396;
        const SH: i32 = 36;
        if yi >= SY - 10 && yi <= SY + SH + 10 && xi >= SX - 12 && xi <= SX + SW + 12 {
            let rel = (xi - SX).clamp(0, SW) as u32;
            let pct = ((rel * 100 + (SW as u32 / 2)) / SW as u32).min(100) as u8;
            if pct != self.volume_pct {
                self.volume_pct = pct;
                self.dirty = true;
            }
            return Some(pct);
        }
        None
    }

    fn track_name_str(&self) -> &str {
        core::str::from_utf8(&self.track_name[..self.track_name_len]).unwrap_or("???")
    }

    pub fn handle_input(
        &mut self,
        swipe: Option<SwipeDirection>,
        tap: bool,
        x: u16,
        y: u16,
    ) -> Mp3Action {
        if let Some(SwipeDirection::Right) = swipe {
            return Mp3Action::PrevTrack;
        }
        if let Some(SwipeDirection::Left) = swipe {
            return Mp3Action::NextTrack;
        }

        if !tap {
            return Mp3Action::None;
        }

        let xi = x as i32;
        let yi = y as i32;

        // Transport controls row (y = 320..388): [PREV] [PLAY/PAUSE] [NEXT]
        if yi >= 316 && yi <= 394 {
            if xi < 140 {
                return Mp3Action::PrevTrack;
            } else if xi > 270 {
                return Mp3Action::NextTrack;
            } else {
                return Mp3Action::TogglePlayPause;
            }
        }

        // Discreet volume slider bar (y = 396..432)
        if let Some(pct) = self.volume_from_touch(x, y) {
            return Mp3Action::VolumeChanged(pct);
        }

        // Tapping album disc also toggles play/pause
        if yi >= 70 && yi <= 220 {
            return Mp3Action::TogglePlayPause;
        }

        Mp3Action::None
    }

    pub fn render<D: DrawTarget<Color = Rgb565>>(&self, d: &mut D) {
        let _ = Rectangle::new(EgPoint::zero(), Size::new(W as u32, H as u32))
            .into_styled(PrimitiveStyle::with_fill(Rgb565::BLACK))
            .draw(d);

        let white = MonoTextStyle::new(&FONT_10X20, Rgb565::WHITE);
        let cyan = MonoTextStyle::new(&FONT_10X20, Rgb565::CYAN);
        let dim = MonoTextStyle::new(&FONT_8X13, Rgb565::CSS_GRAY);

        let _ = Text::with_alignment("MP3 PLAYER", EgPoint::new(W / 2, 36), cyan, Alignment::Center)
            .draw(d);

        // Vinyl / album circle
        let ring_color = match self.state {
            PlayerState::Playing => Rgb565::new(2, 22, 12),
            PlayerState::Paused => Rgb565::new(16, 20, 2),
            PlayerState::Stopped => Rgb565::new(4, 8, 12),
        };
        let _ = Circle::new(EgPoint::new(W / 2 - 52, 62), 104)
            .into_styled(PrimitiveStyle::with_fill(ring_color))
            .draw(d);
        let _ = Circle::new(EgPoint::new(W / 2 - 18, 96), 36)
            .into_styled(PrimitiveStyle::with_fill(Rgb565::BLACK))
            .draw(d);
        let icon = match self.state {
            PlayerState::Playing => "||",
            PlayerState::Paused | PlayerState::Stopped => ">",
        };
        let _ = Text::with_alignment(icon, EgPoint::new(W / 2, 121), white, Alignment::Center)
            .draw(d);

        // Track name
        let name = self.track_name_str();
        let disp_name = if name.len() > 26 { &name[..26] } else { name };
        let _ = Text::with_alignment(disp_name, EgPoint::new(W / 2, 202), white, Alignment::Center)
            .draw(d);

        // Track X/Y + stream info
        let mut buf = [0u8; 32];
        let info = fmt_track_info(
            &mut buf,
            if self.track_count > 0 { self.track_index + 1 } else { 0 },
            self.track_count,
            self.sample_rate,
            self.bitrate_kbps,
        );
        let _ = Text::with_alignment(info, EgPoint::new(W / 2, 228), dim, Alignment::Center)
            .draw(d);

        // Progress bar
        let bar_w = 320i32;
        let bar_x = (W - bar_w) / 2;
        let bar_y = 256;
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(EgPoint::new(bar_x, bar_y), Size::new(bar_w as u32, 10)),
            Size::new(5, 5),
        )
        .into_styled(PrimitiveStyle::with_fill(Rgb565::new(4, 8, 6)))
        .draw(d);
        let fill_w = (self.progress as i32 * bar_w) / 100;
        if fill_w > 0 {
            let _ = RoundedRectangle::with_equal_corners(
                Rectangle::new(EgPoint::new(bar_x, bar_y), Size::new(fill_w as u32, 10)),
                Size::new(5, 5),
            )
            .into_styled(PrimitiveStyle::with_fill(Rgb565::CYAN))
            .draw(d);
        }

        // State label
        let (st_txt, st_col) = match self.state {
            PlayerState::Playing => ("PLAYING", Rgb565::GREEN),
            PlayerState::Paused => ("PAUSED", Rgb565::YELLOW),
            PlayerState::Stopped => ("STOPPED", Rgb565::CSS_GRAY),
        };
        let _ = Text::with_alignment(
            st_txt,
            EgPoint::new(W / 2, 298),
            MonoTextStyle::new(&FONT_10X20, st_col),
            Alignment::Center,
        )
        .draw(d);

        // Transport buttons: [<<] [PLAY/PAUSE] [>>]
        let btn_y = 324;
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(EgPoint::new(26, btn_y), Size::new(96, 58)),
            Size::new(12, 12),
        )
        .into_styled(PrimitiveStyle::with_fill(Rgb565::new(4, 8, 12)))
        .draw(d);
        let _ = Text::with_alignment("<<", EgPoint::new(74, btn_y + 36), white, Alignment::Center)
            .draw(d);

        let play_bg = if self.state == PlayerState::Playing {
            Rgb565::new(18, 20, 0)
        } else {
            Rgb565::new(0, 20, 8)
        };
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(EgPoint::new(138, btn_y), Size::new(134, 58)),
            Size::new(12, 12),
        )
        .into_styled(PrimitiveStyle::with_fill(play_bg))
        .draw(d);
        let play_label = if self.state == PlayerState::Playing {
            "PAUSE"
        } else {
            "PLAY"
        };
        let _ = Text::with_alignment(play_label, EgPoint::new(205, btn_y + 36), white, Alignment::Center)
            .draw(d);

        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(EgPoint::new(288, btn_y), Size::new(96, 58)),
            Size::new(12, 12),
        )
        .into_styled(PrimitiveStyle::with_fill(Rgb565::new(4, 8, 12)))
        .draw(d);
        let _ = Text::with_alignment(">>", EgPoint::new(336, btn_y + 36), white, Alignment::Center)
            .draw(d);

        // Discreet pill volume slider (inset from rounded bottom corners)
        let sx = 54i32;
        let sw = 302i32;
        let sy = 396i32;
        let sh = 36i32;
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(EgPoint::new(sx, sy), Size::new(sw as u32, sh as u32)),
            Size::new(14, 14),
        )
        .into_styled(PrimitiveStyle::with_fill(Rgb565::new(4, 9, 8)))
        .draw(d);
        let fill_w = ((self.volume_pct as i32 * sw) / 100).clamp(0, sw);
        if fill_w >= 16 {
            let _ = RoundedRectangle::with_equal_corners(
                Rectangle::new(EgPoint::new(sx, sy), Size::new(fill_w as u32, sh as u32)),
                Size::new(14, 14),
            )
            .into_styled(PrimitiveStyle::with_fill(Rgb565::new(8, 36, 22)))
            .draw(d);
        }
        let mut vbuf = [0u8; 8];
        let vstr = if self.volume_pct == 0 {
            "MUTE"
        } else {
            fmt_vol(&mut vbuf, self.volume_pct)
        };
        let _ = Text::new("VOL", EgPoint::new(sx + 14, sy + 24), dim).draw(d);
        let _ = Text::with_alignment(vstr, EgPoint::new(sx + sw - 14, sy + 24), white, Alignment::Right)
            .draw(d);

        // Footer SD status (centered above bottom bezel curve)
        let _ = Text::with_alignment(self.sd_status, EgPoint::new(W / 2, H - 28), dim, Alignment::Center)
            .draw(d);
    }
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

fn fmt_track_info<'a>(
    buf: &'a mut [u8; 32],
    current: usize,
    total: usize,
    sr: u32,
    kbps: u32,
) -> &'a str {
    let mut p = 0;
    for &b in b"Track " { buf[p] = b; p += 1; }
    push_u32(buf, &mut p, current as u32);
    buf[p] = b'/'; p += 1;
    push_u32(buf, &mut p, total as u32);
    if sr > 0 {
        for &b in b" | " { if p < buf.len() { buf[p] = b; p += 1; } }
        push_u32(buf, &mut p, sr / 1000);
        for &b in b"kHz" { if p < buf.len() { buf[p] = b; p += 1; } }
    }
    if kbps > 0 {
        if p < buf.len() { buf[p] = b' '; p += 1; }
        push_u32(buf, &mut p, kbps);
        if p < buf.len() { buf[p] = b'k'; p += 1; }
    }
    core::str::from_utf8(&buf[..p]).unwrap_or("Track ?/?")
}

fn fmt_vol<'a>(buf: &'a mut [u8; 8], vol: u8) -> &'a str {
    let mut p = 0;
    push_u32(buf, &mut p, vol as u32);
    buf[p] = b'%'; p += 1;
    core::str::from_utf8(&buf[..p]).unwrap_or("?%")
}
