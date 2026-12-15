// App Launcher - watchOS-style live 1:1 finger tracking, kinetic inertia, rubber-band bounce,
// and rounded-corner safe layout with dynamic edge inset + scroll bar.

use embedded_graphics::mono_font::ascii::FONT_10X20;
use embedded_graphics::mono_font::MonoTextStyle;
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{PrimitiveStyle, Rectangle, RoundedRectangle};
use embedded_graphics::text::{Alignment, Text};

use crate::apps::AppState;
use crate::peripherals::touch::TouchPoint;

const ITEM_H: i32 = 62;
const ITEM_GAP: i32 = 8;
const BASE_MARGIN_X: i32 = 28;
const START_Y: i32 = 66;
const SCREEN_W: i32 = 410;
const SCREEN_H: i32 = 502;
const TOP_CURVE_Y: i32 = 96;
const BOT_CURVE_Y: i32 = 406;

struct MenuItem {
    name: &'static str,
    state: AppState,
    bg_color: Rgb565,
    text_color: Rgb565,
}

const MENU_ITEMS: &[MenuItem] = &[
    MenuItem { name: "Snake", state: AppState::Snake, bg_color: Rgb565::new(2, 20, 2), text_color: Rgb565::GREEN },
    MenuItem { name: "2048", state: AppState::Game2048, bg_color: Rgb565::new(15, 10, 0), text_color: Rgb565::YELLOW },
    MenuItem { name: "Tetris", state: AppState::Tetris, bg_color: Rgb565::new(0, 10, 15), text_color: Rgb565::CYAN },
    MenuItem { name: "Flappy Bird", state: AppState::Flappy, bg_color: Rgb565::new(15, 12, 0), text_color: Rgb565::WHITE },
    MenuItem { name: "Maze (Tilt)", state: AppState::Maze, bg_color: Rgb565::new(2, 4, 15), text_color: Rgb565::WHITE },
    MenuItem { name: "MP3 Player", state: AppState::Mp3Player, bg_color: Rgb565::new(0, 8, 15), text_color: Rgb565::CYAN },
    MenuItem { name: "Smart Home", state: AppState::SmartHome, bg_color: Rgb565::new(8, 4, 15), text_color: Rgb565::new(20, 10, 31) },
    MenuItem { name: "Settings", state: AppState::Settings, bg_color: Rgb565::new(6, 12, 6), text_color: Rgb565::WHITE },
];

pub struct Launcher {
    scroll_y: f32,
    vel_y: f32,
    dragging: bool,
    drag_start_x: i32,
    drag_start_y: i32,
    last_x: i32,
    last_y: i32,
    moved_far: bool,
    pressed_idx: Option<usize>,
    dirty: bool,
}

impl Launcher {
    pub fn new() -> Self {
        Self {
            scroll_y: 0.0,
            vel_y: 0.0,
            dragging: false,
            drag_start_x: 0,
            drag_start_y: 0,
            last_x: 0,
            last_y: 0,
            moved_far: false,
            pressed_idx: None,
            dirty: true,
        }
    }

    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    pub fn reset_interaction(&mut self) {
        self.dragging = false;
        self.pressed_idx = None;
        self.moved_far = false;
    }

    fn max_scroll(&self) -> f32 {
        let total = START_Y + (MENU_ITEMS.len() as i32) * (ITEM_H + ITEM_GAP) + 46;
        (total - SCREEN_H).max(0) as f32
    }

    pub fn stop_scroll(&mut self) {
        self.vel_y = 0.0;
        self.dragging = false;
        self.pressed_idx = None;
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

    fn hit_test(&self, y: i32) -> Option<usize> {
        let content_y = y + self.scroll_y as i32;
        for i in 0..MENU_ITEMS.len() {
            let item_y = START_Y + i as i32 * (ITEM_H + ITEM_GAP);
            if content_y >= item_y && content_y < item_y + ITEM_H {
                return Some(i);
            }
        }
        None
    }

    /// Update live drag tracking, kinetic inertia, rubber-band spring, and tap launch.
    pub fn update(&mut self, live_touch: Option<TouchPoint>, dt_ms: u32) -> Option<AppState> {
        let max_s = self.max_scroll();
        let dt = (dt_ms as f32 / 16.67).clamp(0.25, 3.0);

        match live_touch {
            Some(tp) => {
                let x = tp.x as i32;
                let y = tp.y as i32;
                if !self.dragging {
                    self.dragging = true;
                    self.drag_start_x = x;
                    self.drag_start_y = y;
                    self.last_x = x;
                    self.last_y = y;
                    self.moved_far = false;
                    self.vel_y = 0.0;
                    let hit = self.hit_test(y);
                    if self.pressed_idx != hit {
                        self.pressed_idx = hit;
                        self.dirty = true;
                    }
                } else {
                    let dy = y - self.last_y;
                    let total_dx = (x - self.drag_start_x).abs();
                    let total_dy = (y - self.drag_start_y).abs();
                    if total_dx > 14 || total_dy > 14 {
                        if !self.moved_far {
                            self.moved_far = true;
                            if self.pressed_idx.is_some() {
                                self.pressed_idx = None;
                                self.dirty = true;
                            }
                        }
                    }

                    if dy != 0 {
                        // Smooth watchOS rubber-band resistance past ends
                        let factor = if self.scroll_y < 0.0 || self.scroll_y > max_s {
                            0.38
                        } else {
                            1.0
                        };
                        let delta = -(dy as f32) * factor;
                        self.scroll_y = (self.scroll_y + delta).clamp(-90.0, max_s + 90.0);
                        // Exponentially smoothed velocity for crisp flick momentum
                        let inst_vel = (-(dy as f32)) / dt;
                        self.vel_y = (self.vel_y * 0.40 + inst_vel * 0.60).clamp(-56.0, 56.0);
                        self.dirty = true;
                    } else {
                        // Holding finger still kills residual velocity so lift doesn't flick unexpectedly
                        self.vel_y *= 0.55;
                    }
                    self.last_x = x;
                    self.last_y = y;
                }
            }
            None => {
                if self.dragging {
                    self.dragging = false;
                    let dx = self.last_x - self.drag_start_x;
                    let dy = (self.last_y - self.drag_start_y).abs();

                    // Clear pressed highlight
                    let was_pressed = self.pressed_idx.take();
                    if was_pressed.is_some() {
                        self.dirty = true;
                    }

                    // Horizontal swipe right returns cleanly to watchface
                    if dx > 65 && dx > dy * 3 / 2 {
                        self.vel_y = 0.0;
                        return Some(AppState::Watchface);
                    }

                    // Crisp tap if finger barely moved
                    if !self.moved_far {
                        self.vel_y = 0.0;
                        if let Some(idx) = self.hit_test(self.last_y) {
                            return Some(MENU_ITEMS[idx].state);
                        }
                    }
                }

                // Kinetic inertia glide + rubber-band spring back (watchOS/iOS tuning)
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
                    // Silky iOS deceleration curve
                    self.vel_y *= 0.945;
                    if self.scroll_y < -48.0 {
                        self.scroll_y = -48.0;
                        self.vel_y = 0.0;
                    } else if self.scroll_y > max_s + 48.0 {
                        self.scroll_y = max_s + 48.0;
                        self.vel_y = 0.0;
                    }
                } else {
                    self.vel_y = 0.0;
                }

                if (self.scroll_y - prev).abs() > 0.2 {
                    self.dirty = true;
                }
            }
        }

        None
    }

    pub fn render<D: DrawTarget<Color = Rgb565>>(&self, d: &mut D) {
        let _ = Rectangle::new(Point::zero(), Size::new(SCREEN_W as u32, SCREEN_H as u32))
            .into_styled(PrimitiveStyle::with_fill(Rgb565::BLACK))
            .draw(d);

        // Menu items with dynamic watchOS-style horizontal inset near rounded top/bottom edges
        let scroll = self.scroll_y as i32;
        for (i, item) in MENU_ITEMS.iter().enumerate() {
            let y = START_Y + i as i32 * (ITEM_H + ITEM_GAP) - scroll;
            if y + ITEM_H < 44 || y > SCREEN_H - 12 {
                continue;
            }

            let cy = y + ITEM_H / 2;
            let edge_inset = if cy < TOP_CURVE_Y {
                ((TOP_CURVE_Y - cy) * 28 / TOP_CURVE_Y).clamp(0, 28)
            } else if cy > BOT_CURVE_Y {
                ((cy - BOT_CURVE_Y) * 28 / (SCREEN_H - BOT_CURVE_Y)).clamp(0, 28)
            } else {
                0
            };

            let mx = BASE_MARGIN_X + edge_inset;
            let card_w = (SCREEN_W - 2 * mx).max(160);
            let bg = if self.pressed_idx == Some(i) {
                Rgb565::new(10, 22, 16) // crisp touch-down feedback
            } else {
                item.bg_color
            };

            let _ = RoundedRectangle::with_equal_corners(
                Rectangle::new(Point::new(mx, y), Size::new(card_w as u32, ITEM_H as u32)),
                Size::new(14, 14),
            )
            .into_styled(PrimitiveStyle::with_fill(bg))
            .draw(d);

            let _ = Rectangle::new(
                Point::new(mx + 6, y + 10),
                Size::new(4, (ITEM_H - 20) as u32),
            )
            .into_styled(PrimitiveStyle::with_fill(item.text_color))
            .draw(d);

            let text_style = MonoTextStyle::new(&FONT_10X20, item.text_color);
            let _ = Text::with_alignment(
                item.name,
                Point::new(SCREEN_W / 2, y + ITEM_H / 2 + 6),
                text_style,
                Alignment::Center,
            )
            .draw(d);
        }

        // Fixed header bar on top so scrolling items slide cleanly underneath
        let _ = Rectangle::new(Point::zero(), Size::new(SCREEN_W as u32, 54))
            .into_styled(PrimitiveStyle::with_fill(Rgb565::BLACK))
            .draw(d);
        let title = MonoTextStyle::new(&FONT_10X20, Rgb565::WHITE);
        let _ = Text::with_alignment("APPS", Point::new(SCREEN_W / 2, 38), title, Alignment::Center)
            .draw(d);

        // Right-edge watchOS scroll indicator pill (safely inset from top/bottom rounded corners)
        let max_s = self.max_scroll();
        if max_s > 1.0 {
            let track_y = 92;
            let track_h = 318;
            let thumb_h = 64;
            let frac = (self.scroll_y / max_s).clamp(0.0, 1.0);
            let thumb_y = track_y + (frac * (track_h - thumb_h) as f32) as i32;
            let _ = RoundedRectangle::with_equal_corners(
                Rectangle::new(Point::new(SCREEN_W - 10, track_y), Size::new(4, track_h as u32)),
                Size::new(2, 2),
            )
            .into_styled(PrimitiveStyle::with_fill(Rgb565::new(3, 6, 4)))
            .draw(d);
            let _ = RoundedRectangle::with_equal_corners(
                Rectangle::new(Point::new(SCREEN_W - 10, thumb_y), Size::new(4, thumb_h as u32)),
                Size::new(2, 2),
            )
            .into_styled(PrimitiveStyle::with_fill(Rgb565::CYAN))
            .draw(d);
        }
    }
}
