// Smart Home / HTTP API controller
// Live 1:1 touch drag + kinetic scrolling + rounded-corner safe cards + HTTP GET/POST dispatch.

use embedded_graphics::geometry::Point as EgPoint;
use embedded_graphics::mono_font::ascii::{FONT_8X13, FONT_10X20};
use embedded_graphics::mono_font::MonoTextStyle;
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{PrimitiveStyle, Rectangle, RoundedRectangle};
use embedded_graphics::text::{Alignment, Text};

use crate::peripherals::touch::TouchPoint;

const W: i32 = 410;
const H: i32 = 502;
const BTN_H: i32 = 56;
const BTN_GAP: i32 = 8;
const BTN_MARGIN: i32 = 28;
const LIST_Y: i32 = 64;
const MAX_BUTTONS: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum HttpMethod {
    Get,
    Post,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonState {
    Idle,
    Sending,
    Success,
    Error,
}

pub struct ApiButton {
    pub name: [u8; 16],
    pub name_len: usize,
    pub url: [u8; 96],
    pub url_len: usize,
    pub method: HttpMethod,
    pub state: ButtonState,
    pub last_response: [u8; 32],
    pub response_len: usize,
}

impl ApiButton {
    pub const fn empty() -> Self {
        Self {
            name: [0; 16],
            name_len: 0,
            url: [0; 96],
            url_len: 0,
            method: HttpMethod::Get,
            state: ButtonState::Idle,
            last_response: [0; 32],
            response_len: 0,
        }
    }

    pub fn new(name: &str, url: &str, method: HttpMethod) -> Self {
        let mut btn = Self::empty();
        let nb = name.as_bytes();
        let nl = nb.len().min(16);
        btn.name[..nl].copy_from_slice(&nb[..nl]);
        btn.name_len = nl;
        let ub = url.as_bytes();
        let ul = ub.len().min(96);
        btn.url[..ul].copy_from_slice(&ub[..ul]);
        btn.url_len = ul;
        btn.method = method;
        btn
    }

    fn name_str(&self) -> &str {
        core::str::from_utf8(&self.name[..self.name_len]).unwrap_or("?")
    }

    fn response_str(&self) -> &str {
        if self.response_len > 0 {
            core::str::from_utf8(&self.last_response[..self.response_len]).unwrap_or("")
        } else {
            match self.state {
                ButtonState::Idle => "",
                ButtonState::Sending => "...",
                ButtonState::Success => "OK",
                ButtonState::Error => "ERR",
            }
        }
    }
}

pub struct SmartHomeApp {
    buttons: [ApiButton; MAX_BUTTONS],
    count: usize,
    scroll_y: f32,
    vel_y: f32,
    dragging: bool,
    drag_start_y: i32,
    last_y: i32,
    moved_far: bool,
    selected: Option<usize>,
    dirty: bool,
}

impl SmartHomeApp {
    pub fn new() -> Self {
        let mut app = Self {
            buttons: [
                ApiButton::empty(),
                ApiButton::empty(),
                ApiButton::empty(),
                ApiButton::empty(),
                ApiButton::empty(),
                ApiButton::empty(),
                ApiButton::empty(),
                ApiButton::empty(),
            ],
            count: 0,
            scroll_y: 0.0,
            vel_y: 0.0,
            dragging: false,
            drag_start_y: 0,
            last_y: 0,
            moved_far: false,
            selected: None,
            dirty: true,
        };

        app.add_button("Salon Light", "http://192.168.1.10/api/toggle/1", HttpMethod::Get);
        app.add_button("Chambre", "http://192.168.1.10/api/toggle/2", HttpMethod::Get);
        app.add_button("Porte", "http://192.168.1.10/api/door/lock", HttpMethod::Post);
        app.add_button("Temperature", "http://192.168.1.10/api/temp", HttpMethod::Get);
        app.add_button("TV", "http://192.168.1.10/api/tv/toggle", HttpMethod::Get);
        app.add_button("Custom API", "http://example.com/api", HttpMethod::Get);

        app
    }

    pub fn setup(&mut self) {
        self.scroll_y = 0.0;
        self.vel_y = 0.0;
        self.dragging = false;
        self.selected = None;
        for btn in &mut self.buttons[..self.count] {
            btn.state = ButtonState::Idle;
            btn.response_len = 0;
        }
        self.dirty = true;
    }

    fn max_scroll(&self) -> f32 {
        let total = LIST_Y + (self.count as i32) * (BTN_H + BTN_GAP) + 56;
        (total - H).max(0) as f32
    }

    pub fn stop_scroll(&mut self) {
        self.vel_y = 0.0;
        self.dragging = false;
        self.moved_far = false;
        self.scroll_y = self.scroll_y.clamp(0.0, self.max_scroll());
    }

    pub fn is_animating(&self) -> bool {
        let max_s = self.max_scroll();
        self.dragging
            || self.vel_y.abs() > 0.35
            || self.scroll_y < -0.5
            || self.scroll_y > max_s + 0.5
    }

    pub fn take_dirty(&mut self) -> bool {
        let d = self.dirty;
        self.dirty = false;
        d
    }

    pub fn add_button(&mut self, name: &str, url: &str, method: HttpMethod) {
        if self.count < MAX_BUTTONS {
            self.buttons[self.count] = ApiButton::new(name, url, method);
            self.count += 1;
            self.dirty = true;
        }
    }

    pub fn set_response(&mut self, idx: usize, response: &str, success: bool) {
        if idx < self.count {
            self.buttons[idx].state = if success {
                ButtonState::Success
            } else {
                ButtonState::Error
            };
            let bytes = response.as_bytes();
            let len = bytes.len().min(32);
            self.buttons[idx].last_response[..len].copy_from_slice(&bytes[..len]);
            self.buttons[idx].response_len = len;
            self.dirty = true;
        }
    }

    pub fn update_touch(&mut self, live_touch: Option<TouchPoint>, dt_ms: u32) {
        let max_s = self.max_scroll();
        let dt = (dt_ms as f32 / 16.67).clamp(0.25, 3.0);

        match live_touch {
            Some(tp) => {
                let y = tp.y as i32;
                if !self.dragging {
                    self.dragging = true;
                    self.drag_start_y = y;
                    self.last_y = y;
                    self.moved_far = false;
                    self.vel_y = 0.0;
                } else {
                    let dy = y - self.last_y;
                    if (y - self.drag_start_y).abs() > 14 {
                        self.moved_far = true;
                    }
                    if dy != 0 {
                        let factor = if self.scroll_y < 0.0 || self.scroll_y > max_s {
                            0.38
                        } else {
                            1.0
                        };
                        self.scroll_y = (self.scroll_y - dy as f32 * factor).clamp(-75.0, max_s + 75.0);
                        self.vel_y = (self.vel_y * 0.40 + (-(dy as f32) / dt) * 0.60).clamp(-52.0, 52.0);
                        self.dirty = true;
                    } else {
                        self.vel_y *= 0.55;
                    }
                    self.last_y = y;
                }
            }
            None => {
                if self.dragging {
                    self.dragging = false;
                    if !self.moved_far {
                        self.vel_y = 0.0;
                        let content_y = self.last_y + self.scroll_y as i32;
                        for i in 0..self.count {
                            let item_y = LIST_Y + i as i32 * (BTN_H + BTN_GAP);
                            if content_y >= item_y && content_y < item_y + BTN_H {
                                self.selected = Some(i);
                                self.dirty = true;
                                break;
                            }
                        }
                    }
                }

                let prev = self.scroll_y;
                if self.scroll_y < 0.0 {
                    self.vel_y *= 0.60;
                    self.scroll_y *= 0.78;
                    if self.scroll_y > -0.4 {
                        self.scroll_y = 0.0;
                        self.vel_y = 0.0;
                    }
                } else if self.scroll_y > max_s {
                    self.vel_y *= 0.60;
                    let over = self.scroll_y - max_s;
                    self.scroll_y = max_s + over * 0.78;
                    if over < 0.4 {
                        self.scroll_y = max_s;
                        self.vel_y = 0.0;
                    }
                } else if self.vel_y.abs() > 0.25 {
                    self.scroll_y += self.vel_y * dt;
                    self.vel_y *= 0.945;
                } else {
                    self.vel_y = 0.0;
                }

                if (self.scroll_y - prev).abs() > 0.25 {
                    self.dirty = true;
                }
            }
        }
    }

    pub fn take_pending_request(&mut self) -> Option<(usize, alloc::string::String, HttpMethod)> {
        let idx = self.selected.take()?;
        if idx >= self.count {
            return None;
        }
        self.buttons[idx].state = ButtonState::Sending;
        self.buttons[idx].response_len = 0;
        self.dirty = true;
        let url = core::str::from_utf8(&self.buttons[idx].url[..self.buttons[idx].url_len])
            .unwrap_or("");
        Some((idx, alloc::string::String::from(url), self.buttons[idx].method))
    }

    pub fn render<D: DrawTarget<Color = Rgb565>>(&self, d: &mut D) {
        let _ = Rectangle::new(EgPoint::zero(), Size::new(W as u32, H as u32))
            .into_styled(PrimitiveStyle::with_fill(Rgb565::BLACK))
            .draw(d);

        let title = MonoTextStyle::new(&FONT_10X20, Rgb565::CYAN);
        let white = MonoTextStyle::new(&FONT_10X20, Rgb565::WHITE);
        let dim = MonoTextStyle::new(&FONT_8X13, Rgb565::CSS_GRAY);

        let scroll = self.scroll_y as i32;
        for i in 0..self.count {
            let y = LIST_Y + i as i32 * (BTN_H + BTN_GAP) - scroll;
            if y + BTN_H < 48 || y > H - 28 {
                continue;
            }

            let cy = y + BTN_H / 2;
            let edge_inset = if cy < 96 {
                ((96 - cy) * 24 / 96).clamp(0, 24)
            } else if cy > 406 {
                ((cy - 406) * 24 / 96).clamp(0, 24)
            } else {
                0
            };
            let mx = BTN_MARGIN + edge_inset;
            let card_w = (W - 2 * mx).max(180);

            let btn = &self.buttons[i];
            let bg = match btn.state {
                ButtonState::Idle => Rgb565::new(3, 6, 4),
                ButtonState::Sending => Rgb565::new(10, 18, 0),
                ButtonState::Success => Rgb565::new(2, 16, 4),
                ButtonState::Error => Rgb565::new(16, 3, 3),
            };

            let _ = RoundedRectangle::with_equal_corners(
                Rectangle::new(EgPoint::new(mx, y), Size::new(card_w as u32, BTN_H as u32)),
                Size::new(12, 12),
            )
            .into_styled(PrimitiveStyle::with_fill(bg))
            .draw(d);

            let method_str = match btn.method {
                HttpMethod::Get => "GET",
                HttpMethod::Post => "POST",
            };
            let _ = Text::new(method_str, EgPoint::new(mx + 12, y + 32), dim).draw(d);
            let _ = Text::with_alignment(
                btn.name_str(),
                EgPoint::new(W / 2, y + 35),
                white,
                Alignment::Center,
            )
            .draw(d);

            let resp = btn.response_str();
            if !resp.is_empty() {
                let resp_color = match btn.state {
                    ButtonState::Success => Rgb565::GREEN,
                    ButtonState::Error => Rgb565::RED,
                    _ => Rgb565::YELLOW,
                };
                let _ = Text::with_alignment(
                    resp,
                    EgPoint::new(mx + card_w - 12, y + 33),
                    MonoTextStyle::new(&FONT_8X13, resp_color),
                    Alignment::Right,
                )
                .draw(d);
            }
        }

        // Fixed header + footer masks so scrolling items never collide with rounded bezel text
        let _ = Rectangle::new(EgPoint::zero(), Size::new(W as u32, 54))
            .into_styled(PrimitiveStyle::with_fill(Rgb565::BLACK))
            .draw(d);
        let _ = Text::with_alignment("SMART HOME", EgPoint::new(W / 2, 38), title, Alignment::Center)
            .draw(d);

        let _ = Rectangle::new(EgPoint::new(0, H - 36), Size::new(W as u32, 36))
            .into_styled(PrimitiveStyle::with_fill(Rgb565::BLACK))
            .draw(d);
        let _ = Text::with_alignment(
            "Tap button to send HTTP",
            EgPoint::new(W / 2, H - 18),
            dim,
            Alignment::Center,
        )
        .draw(d);
    }
}
