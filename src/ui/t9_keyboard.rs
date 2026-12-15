// Responsive T9 Keyboard for WiFi SSID / password entry
// 4 modes: abc (lower), ABC (upper), 123 (digits), !@# (symbols)
// Features: live candidate bar, horizontal text scroll, instant commit (>), OK button, dirty tracking.

use embedded_graphics::mono_font::ascii::{FONT_8X13, FONT_10X20};
use embedded_graphics::mono_font::MonoTextStyle;
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{PrimitiveStyle, Rectangle, RoundedRectangle};
use embedded_graphics::text::{Alignment, Text};

const KEYS_COLS: usize = 3;
const KEYS_ROWS: usize = 4;
const KEY_W: i32 = 112;
const KEY_H: i32 = 44;
const KEY_GAP: i32 = 6;
const KB_X: i32 = (410 - KEYS_COLS as i32 * KEY_W - (KEYS_COLS as i32 - 1) * KEY_GAP) / 2;
const BAR_Y: i32 = 170;
const CANDIDATE_Y: i32 = 212;
const KB_Y: i32 = 238;
const COMMIT_MS: u32 = 650;
const FLASH_MS: u32 = 110;

struct KeyDef {
    label_lower: &'static str,
    label_upper: &'static str,
    label_num: &'static str,
    label_sym: &'static str,
    lower: &'static [u8],
    upper: &'static [u8],
    num: &'static [u8],
    sym: &'static [u8],
}

static KEYS: [KeyDef; 12] = [
    KeyDef {
        label_lower: "1 .-_@",
        label_upper: "1 .-_@",
        label_num: "1",
        label_sym: ". - _ @",
        lower: b".-_@1",
        upper: b".-_@1",
        num: b"1",
        sym: b".-_@",
    },
    KeyDef {
        label_lower: "2 abc",
        label_upper: "2 ABC",
        label_num: "2",
        label_sym: "! ? # $",
        lower: b"abc2",
        upper: b"ABC2",
        num: b"2",
        sym: b"!?#$",
    },
    KeyDef {
        label_lower: "3 def",
        label_upper: "3 DEF",
        label_num: "3",
        label_sym: "% & * +",
        lower: b"def3",
        upper: b"DEF3",
        num: b"3",
        sym: b"%&*+",
    },
    KeyDef {
        label_lower: "4 ghi",
        label_upper: "4 GHI",
        label_num: "4",
        label_sym: "= / : ;",
        lower: b"ghi4",
        upper: b"GHI4",
        num: b"4",
        sym: b"=/:;",
    },
    KeyDef {
        label_lower: "5 jkl",
        label_upper: "5 JKL",
        label_num: "5",
        label_sym: "( ) [ ]",
        lower: b"jkl5",
        upper: b"JKL5",
        num: b"5",
        sym: b"()[]",
    },
    KeyDef {
        label_lower: "6 mno",
        label_upper: "6 MNO",
        label_num: "6",
        label_sym: ", ' \" ~",
        lower: b"mno6",
        upper: b"MNO6",
        num: b"6",
        sym: b",'\"~",
    },
    KeyDef {
        label_lower: "7 pqrs",
        label_upper: "7 PQRS",
        label_num: "7",
        label_sym: "^ < > |",
        lower: b"pqrs7",
        upper: b"PQRS7",
        num: b"7",
        sym: b"^<>|",
    },
    KeyDef {
        label_lower: "8 tuv",
        label_upper: "8 TUV",
        label_num: "8",
        label_sym: "\\ { } `",
        lower: b"tuv8",
        upper: b"TUV8",
        num: b"8",
        sym: b"\\{}`",
    },
    KeyDef {
        label_lower: "9 wxyz",
        label_upper: "9 WXYZ",
        label_num: "9",
        label_sym: "SPC / -",
        lower: b"wxyz9",
        upper: b"WXYZ9",
        num: b"9",
        sym: b" /-",
    },
    KeyDef {
        label_lower: "MODE",
        label_upper: "MODE",
        label_num: "MODE",
        label_sym: "MODE",
        lower: b"",
        upper: b"",
        num: b"",
        sym: b"",
    },
    KeyDef {
        label_lower: "0 SPC",
        label_upper: "0 SPC",
        label_num: "0",
        label_sym: "0 SPC",
        lower: b" 0",
        upper: b" 0",
        num: b"0",
        sym: b"0 ",
    },
    KeyDef {
        label_lower: "DEL",
        label_upper: "DEL",
        label_num: "DEL",
        label_sym: "DEL",
        lower: b"",
        upper: b"",
        num: b"",
        sym: b"",
    },
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Lower,
    Upper,
    Numeric,
    Symbols,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum T9Action {
    None,
    Changed,
    Done,
}

pub struct T9Keyboard {
    text: [u8; 64],
    text_len: usize,
    mode: Mode,
    last_key: i8,
    char_index: usize,
    commit_timer: u32,
    flash_key: i8,
    flash_timer: u32,
    active: bool,
    pending_char: bool,
}

impl T9Keyboard {
    pub fn new() -> Self {
        Self {
            text: [0; 64],
            text_len: 0,
            mode: Mode::Lower,
            last_key: -1,
            char_index: 0,
            commit_timer: 0,
            flash_key: -1,
            flash_timer: 0,
            active: false,
            pending_char: false,
        }
    }

    pub fn show(&mut self) {
        self.active = true;
        self.commit();
    }

    pub fn hide(&mut self) {
        self.active = false;
        self.commit();
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn get_text(&self) -> &str {
        core::str::from_utf8(&self.text[..self.text_len]).unwrap_or("")
    }

    pub fn set_text(&mut self, s: &str) {
        self.commit();
        let bytes = s.as_bytes();
        let len = bytes.len().min(self.text.len());
        self.text[..len].copy_from_slice(&bytes[..len]);
        self.text_len = len;
    }

    pub fn clear_text(&mut self) {
        self.commit();
        self.text_len = 0;
    }

    pub fn has_pending_timers(&self) -> bool {
        self.active && (self.pending_char || self.flash_key >= 0)
    }

    fn commit(&mut self) {
        self.last_key = -1;
        self.char_index = 0;
        self.commit_timer = 0;
        self.pending_char = false;
    }

    fn push_byte(&mut self, b: u8) {
        if self.text_len < self.text.len() {
            self.text[self.text_len] = b;
            self.text_len += 1;
        }
    }

    fn pop_byte(&mut self) {
        if self.text_len > 0 {
            self.text_len -= 1;
        }
    }

    fn active_chars(&self, idx: usize) -> &'static [u8] {
        let key = &KEYS[idx];
        match self.mode {
            Mode::Lower => key.lower,
            Mode::Upper => key.upper,
            Mode::Numeric => key.num,
            Mode::Symbols => key.sym,
        }
    }

    /// Update commit and key-flash timers. Returns true if a redraw is needed.
    pub fn update(&mut self, dt_ms: u32) -> bool {
        if !self.active {
            return false;
        }
        let mut dirty = false;
        if self.pending_char {
            self.commit_timer = self.commit_timer.saturating_add(dt_ms);
            if self.commit_timer >= COMMIT_MS {
                self.commit();
                dirty = true;
            }
        }
        if self.flash_key >= 0 {
            self.flash_timer = self.flash_timer.saturating_add(dt_ms);
            if self.flash_timer >= FLASH_MS {
                self.flash_key = -1;
                self.flash_timer = 0;
                dirty = true;
            }
        }
        dirty
    }

    /// Handle tap at screen coordinates.
    pub fn handle_tap(&mut self, x: u16, y: u16) -> T9Action {
        if !self.active {
            return T9Action::None;
        }
        let xi = x as i32;
        let yi = y as i32;

        // Top action strip buttons on the preview bar:
        // [NEXT >] at x = 254..316, [OK] at x = 322..396 (y = BAR_Y..BAR_Y+38)
        if yi >= BAR_Y - 4 && yi <= BAR_Y + 42 {
            if xi >= 322 && xi <= 400 {
                self.commit();
                self.active = false;
                return T9Action::Done;
            }
            if xi >= 252 && xi < 322 {
                // Instant commit so user can type another letter on the same key immediately
                self.commit();
                return T9Action::Changed;
            }
        }

        // Candidate strip direct tap: tapping a character on the preview strip picks it directly
        if yi >= CANDIDATE_Y - 2 && yi <= CANDIDATE_Y + 26 && self.pending_char && self.last_key >= 0
        {
            let chars = self.active_chars(self.last_key as usize);
            if !chars.is_empty() {
                let slot_w = 50;
                let start_x = 18;
                let idx = (xi - start_x) / slot_w;
                if idx >= 0 && (idx as usize) < chars.len() {
                    self.char_index = idx as usize;
                    self.pop_byte();
                    self.push_byte(chars[self.char_index]);
                    self.commit();
                    return T9Action::Changed;
                }
            }
        }

        // 4x3 keypad grid
        if xi < KB_X || yi < KB_Y {
            return T9Action::None;
        }
        let kx = (xi - KB_X) / (KEY_W + KEY_GAP);
        let ky = (yi - KB_Y) / (KEY_H + KEY_GAP);
        if kx < 0 || kx >= KEYS_COLS as i32 || ky < 0 || ky >= KEYS_ROWS as i32 {
            return T9Action::None;
        }
        let idx = (ky * KEYS_COLS as i32 + kx) as usize;
        if idx >= 12 {
            return T9Action::None;
        }

        self.flash_key = idx as i8;
        self.flash_timer = 0;

        // Mode cycle key
        if idx == 9 {
            self.commit();
            self.mode = match self.mode {
                Mode::Lower => Mode::Upper,
                Mode::Upper => Mode::Numeric,
                Mode::Numeric => Mode::Symbols,
                Mode::Symbols => Mode::Lower,
            };
            return T9Action::Changed;
        }

        // Backspace key
        if idx == 11 {
            self.commit();
            self.pop_byte();
            return T9Action::Changed;
        }

        let chars = self.active_chars(idx);
        if chars.is_empty() {
            return T9Action::Changed;
        }

        if chars.len() == 1 {
            // Direct single-character input (Numeric mode)
            self.commit();
            self.push_byte(chars[0]);
            return T9Action::Changed;
        }

        if idx as i8 == self.last_key && self.pending_char {
            self.char_index = (self.char_index + 1) % chars.len();
            self.pop_byte();
            self.push_byte(chars[self.char_index]);
            self.commit_timer = 0;
        } else {
            self.commit();
            self.last_key = idx as i8;
            self.char_index = 0;
            self.push_byte(chars[0]);
            self.pending_char = true;
            self.commit_timer = 0;
        }
        T9Action::Changed
    }

    pub fn render<D: DrawTarget<Color = Rgb565>>(&self, d: &mut D) {
        if !self.active {
            return;
        }

        // Clear keyboard region cleanly
        let _ = Rectangle::new(Point::new(0, BAR_Y - 4), Size::new(410, (502 - (BAR_Y - 4)) as u32))
            .into_styled(PrimitiveStyle::with_fill(Rgb565::BLACK))
            .draw(d);

        // Input preview box (left side)
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(Point::new(12, BAR_Y), Size::new(236, 38)),
            Size::new(6, 6),
        )
        .into_styled(PrimitiveStyle::with_fill(Rgb565::new(3, 6, 4)))
        .draw(d);

        // Scroll visible window of text if longer than 21 characters
        let txt = self.get_text();
        let max_vis = 21usize;
        let vis = if txt.len() > max_vis {
            &txt[txt.len() - max_vis..]
        } else {
            txt
        };
        let white = MonoTextStyle::new(&FONT_10X20, Rgb565::WHITE);
        let _ = Text::new(vis, Point::new(20, BAR_Y + 25), white).draw(d);

        // Highlight pending character or cursor
        let cursor_x = 20 + vis.len() as i32 * 10;
        if self.pending_char && !vis.is_empty() {
            let _ = Rectangle::new(Point::new(cursor_x - 10, BAR_Y + 31), Size::new(10, 3))
                .into_styled(PrimitiveStyle::with_fill(Rgb565::CYAN))
                .draw(d);
        } else {
            let _ = Rectangle::new(Point::new(cursor_x + 1, BAR_Y + 8), Size::new(2, 22))
                .into_styled(PrimitiveStyle::with_fill(Rgb565::CYAN))
                .draw(d);
        }

        // [NEXT >] button for fast same-key entry
        let next_bg = if self.pending_char {
            Rgb565::new(4, 14, 18)
        } else {
            Rgb565::new(3, 6, 6)
        };
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(Point::new(254, BAR_Y), Size::new(64, 38)),
            Size::new(6, 6),
        )
        .into_styled(PrimitiveStyle::with_fill(next_bg))
        .draw(d);
        let _ = Text::with_alignment(">>", Point::new(286, BAR_Y + 25), white, Alignment::Center)
            .draw(d);

        // [OK] button
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(Point::new(324, BAR_Y), Size::new(74, 38)),
            Size::new(6, 6),
        )
        .into_styled(PrimitiveStyle::with_fill(Rgb565::new(2, 22, 4)))
        .draw(d);
        let _ = Text::with_alignment("OK", Point::new(361, BAR_Y + 25), white, Alignment::Center)
            .draw(d);

        // Candidate strip + mode badge
        let mode_str = match self.mode {
            Mode::Lower => "abc",
            Mode::Upper => "ABC",
            Mode::Numeric => "123",
            Mode::Symbols => "!@#",
        };
        let mode_style = MonoTextStyle::new(&FONT_8X13, Rgb565::CYAN);
        let _ = Text::with_alignment(
            mode_str,
            Point::new(372, CANDIDATE_Y + 15),
            mode_style,
            Alignment::Center,
        )
        .draw(d);

        if self.pending_char && self.last_key >= 0 {
            let chars = self.active_chars(self.last_key as usize);
            for (ci, &ch) in chars.iter().enumerate() {
                let cx = 18 + ci as i32 * 50;
                let sel = ci == self.char_index;
                let bg = if sel {
                    Rgb565::new(0, 20, 26)
                } else {
                    Rgb565::new(3, 6, 4)
                };
                let _ = RoundedRectangle::with_equal_corners(
                    Rectangle::new(Point::new(cx, CANDIDATE_Y), Size::new(42, 22)),
                    Size::new(4, 4),
                )
                .into_styled(PrimitiveStyle::with_fill(bg))
                .draw(d);
                let s_buf = [ch];
                let s = if ch == b' ' {
                    "SP"
                } else {
                    core::str::from_utf8(&s_buf).unwrap_or("?")
                };
                let st = MonoTextStyle::new(
                    &FONT_8X13,
                    if sel { Rgb565::WHITE } else { Rgb565::CSS_GRAY },
                );
                let _ = Text::with_alignment(s, Point::new(cx + 21, CANDIDATE_Y + 15), st, Alignment::Center)
                    .draw(d);
            }
        } else {
            let hint = MonoTextStyle::new(&FONT_8X13, Rgb565::CSS_GRAY);
            let _ = Text::new("Tap keys, >> commits, OK saves", Point::new(16, CANDIDATE_Y + 15), hint)
                .draw(d);
        }

        // 4x3 keypad buttons (bottom corner keys slightly inset to clear rounded AMOLED bezel)
        let normal = MonoTextStyle::new(&FONT_10X20, Rgb565::WHITE);
        for row in 0..KEYS_ROWS {
            for col in 0..KEYS_COLS {
                let idx = row * KEYS_COLS + col;
                let mut x = KB_X + col as i32 * (KEY_W + KEY_GAP);
                let y = KB_Y + row as i32 * (KEY_H + KEY_GAP);
                let mut w = KEY_W;
                if row == 3 && col == 0 {
                    x += 12;
                    w -= 12;
                } else if row == 3 && col == 2 {
                    w -= 12;
                }

                let bg = if idx as i8 == self.flash_key {
                    Rgb565::new(6, 24, 28) // crisp tap flash
                } else if self.pending_char && idx as i8 == self.last_key {
                    Rgb565::new(4, 14, 6) // active cycling key
                } else if idx == 9 {
                    Rgb565::new(4, 8, 16) // MODE blue
                } else if idx == 11 {
                    Rgb565::new(16, 4, 4) // DEL red
                } else {
                    Rgb565::new(4, 8, 5)
                };

                let _ = RoundedRectangle::with_equal_corners(
                    Rectangle::new(Point::new(x, y), Size::new(w as u32, KEY_H as u32)),
                    Size::new(8, 8),
                )
                .into_styled(PrimitiveStyle::with_fill(bg))
                .draw(d);

                let label = match self.mode {
                    Mode::Lower => KEYS[idx].label_lower,
                    Mode::Upper => KEYS[idx].label_upper,
                    Mode::Numeric => KEYS[idx].label_num,
                    Mode::Symbols => KEYS[idx].label_sym,
                };
                let _ = Text::with_alignment(
                    label,
                    Point::new(x + w / 2, y + KEY_H / 2 + 6),
                    normal,
                    Alignment::Center,
                )
                .draw(d);
            }
        }
    }
}
