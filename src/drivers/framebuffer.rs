// PSRAM Framebuffer for CO5300 AMOLED display
// 410x502 RGB565 stored directly in big-endian wire order (411,640 bytes)
// Supports batched dirty-rect partial flushes and async TE VSync.

use alloc::vec;
use alloc::vec::Vec;
use embassy_time::{Duration, with_timeout};
use embedded_graphics_core::draw_target::DrawTarget;
use embedded_graphics_core::geometry::{OriginDimensions, Point, Size};
use embedded_graphics_core::pixelcolor::raw::RawU16;
use embedded_graphics_core::pixelcolor::Rgb565;
use embedded_graphics_core::prelude::*;
use embedded_graphics_core::primitives::Rectangle;

use crate::board;
use crate::drivers::co5300::{Co5300Display, DisplayError};

pub const WIDTH: usize = board::LCD_WIDTH as usize;
pub const HEIGHT: usize = board::LCD_HEIGHT as usize;
const PIXEL_COUNT: usize = WIDTH * HEIGHT;

#[inline(always)]
fn color_to_be(color: Rgb565) -> u16 {
    RawU16::from(color).into_inner().to_be()
}

pub struct Framebuffer {
    buf: Vec<u16>, // Big-endian RGB565 pixels ready for CO5300 DMA
}

impl Framebuffer {
    /// Allocate framebuffer in PSRAM (via global allocator).
    pub fn new() -> Self {
        Self {
            buf: vec![0u16; PIXEL_COUNT],
        }
    }

    /// Clear the entire framebuffer with a solid color.
    pub fn clear_color(&mut self, color: Rgb565) {
        self.buf.fill(color_to_be(color));
    }

    /// Set a single pixel (raw little-endian RGB565 color).
    #[inline(always)]
    pub fn set_pixel(&mut self, x: usize, y: usize, color: u16) {
        if x < WIDTH && y < HEIGHT {
            self.buf[y * WIDTH + x] = color.to_be();
        }
    }

    /// Fill a rectangular region with a big-endian RGB565 color.
    pub fn fill_rect_be(&mut self, x: usize, y: usize, w: usize, h: usize, color_be: u16) {
        let x_end = (x + w).min(WIDTH);
        let y_end = (y + h).min(HEIGHT);
        if x >= x_end || y >= y_end {
            return;
        }
        if x == 0 && x_end == WIDTH {
            self.buf[y * WIDTH..y_end * WIDTH].fill(color_be);
            return;
        }
        for row in y..y_end {
            let start = row * WIDTH + x;
            let end = row * WIDTH + x_end;
            self.buf[start..end].fill(color_be);
        }
    }

    /// Compose a horizontal slide transition between two snapshots directly in RAM,
    /// then flush once via DMA instead of issuing 1000+ per-row SPI transactions.
    pub fn compose_horizontal_swipe(
        &mut self,
        snap_current: &[u16],
        snap_target: &[u16],
        swipe_dir: i32,
        offset: usize,
    ) {
        let offset = offset.min(WIDTH);
        if offset == 0 {
            self.buf.copy_from_slice(snap_current);
            return;
        }
        if offset >= WIDTH {
            self.buf.copy_from_slice(snap_target);
            return;
        }
        let split = WIDTH - offset;
        if swipe_dir < 0 {
            // Swiping left: current slides left, target enters from right
            for row in 0..HEIGHT {
                let base = row * WIDTH;
                self.buf[base..base + split]
                    .copy_from_slice(&snap_current[base + offset..base + WIDTH]);
                self.buf[base + split..base + WIDTH]
                    .copy_from_slice(&snap_target[base..base + offset]);
            }
        } else {
            // Swiping right: target enters from left, current slides right
            for row in 0..HEIGHT {
                let base = row * WIDTH;
                self.buf[base..base + offset]
                    .copy_from_slice(&snap_target[base + split..base + WIDTH]);
                self.buf[base + offset..base + WIDTH]
                    .copy_from_slice(&snap_current[base..base + split]);
            }
        }
    }

    /// Wait for the CO5300 TE rising edge (VBlank start) using GPIO interrupt (0% CPU).
    pub async fn wait_vsync(te: &mut esp_hal::gpio::Input<'_>) {
        // One 60 Hz frame is 16.6 ms; cap wait at 18 ms in case TE is inactive.
        let _ = with_timeout(Duration::from_millis(18), te.wait_for_rising_edge()).await;
    }

    /// Async VSync flush: waits for TE rising edge without spinning, then blasts 32 KB DMA chunks.
    pub async fn flush_vsync_async(
        &self,
        display: &mut Co5300Display<'_>,
        te: &mut esp_hal::gpio::Input<'_>,
    ) {
        Self::wait_vsync(te).await;
        self.flush(display);
    }

    /// Flush the entire framebuffer to the display via 80 MHz QSPI DMA (zero byte-swap).
    pub fn flush(&self, display: &mut Co5300Display<'_>) {
        display.set_addr_window(0, 0, WIDTH as u16, HEIGHT as u16);
        display.bus_mut().write_pixels_be(&self.buf);
    }

    /// Flush only a rectangular dirty region, even-aligned for CO5300 and batched into 32 KB DMA bursts.
    pub fn flush_region(&self, display: &mut Co5300Display<'_>, x: u16, y: u16, w: u16, h: u16) {
        if w == 0 || h == 0 {
            return;
        }

        let mut x0 = (x as usize).min(WIDTH.saturating_sub(1));
        let mut y0 = (y as usize).min(HEIGHT.saturating_sub(1));
        let mut x1 = ((x as usize).saturating_add(w as usize)).min(WIDTH);
        let mut y1 = ((y as usize).saturating_add(h as usize)).min(HEIGHT);

        // CO5300 requires even-aligned partial windows (2x2 pixel grid)
        x0 &= !1;
        y0 &= !1;
        if x1 & 1 != 0 && x1 < WIDTH {
            x1 += 1;
        }
        if y1 & 1 != 0 && y1 < HEIGHT {
            y1 += 1;
        }

        if x1 <= x0 {
            x1 = (x0 + 2).min(WIDTH);
        }
        if y1 <= y0 {
            y1 = (y0 + 2).min(HEIGHT);
        }

        let flush_w = (x1 - x0).max(2).min(WIDTH - x0);
        let flush_h = (y1 - y0).max(2).min(HEIGHT - y0);

        display.set_addr_window(x0 as u16, y0 as u16, flush_w as u16, flush_h as u16);
        display
            .bus_mut()
            .write_region_be(&self.buf, WIDTH, x0, y0, flush_w, flush_h);
    }

    /// Async VSync partial region flush.
    pub async fn flush_region_vsync_async(
        &self,
        display: &mut Co5300Display<'_>,
        te: &mut esp_hal::gpio::Input<'_>,
        x: u16,
        y: u16,
        w: u16,
        h: u16,
    ) {
        Self::wait_vsync(te).await;
        self.flush_region(display, x, y, w, h);
    }

    /// Compose a smooth vertical pull-down drawer directly in PSRAM.
    /// `reveal_y` in 0..=HEIGHT is how many top pixels of `drawer` are visible.
    pub fn compose_vertical_drawer(&mut self, bg: &[u16], drawer: &[u16], reveal_y: usize) {
        let reveal = reveal_y.min(HEIGHT);
        if reveal > 0 {
            let src_start = (HEIGHT - reveal) * WIDTH;
            let dst_len = reveal * WIDTH;
            self.buf[..dst_len].copy_from_slice(&drawer[src_start..src_start + dst_len]);
        }
        if reveal < HEIGHT {
            let start = reveal * WIDTH;
            self.buf[start..].copy_from_slice(&bg[start..]);
            // Crisp 2px separator edge while sliding
            if reveal > 2 {
                let sep = color_to_be(Rgb565::new(8, 18, 12));
                let row0 = (reveal - 1) * WIDTH;
                let row1 = (reveal - 2) * WIDTH;
                for x in 36..(WIDTH - 36) {
                    self.buf[row0 + x] = sep;
                    self.buf[row1 + x] = sep;
                }
            }
        }
    }

    pub fn buffer(&self) -> &[u16] {
        &self.buf
    }

    pub fn buffer_mut(&mut self) -> &mut [u16] {
        &mut self.buf
    }
}

impl OriginDimensions for Framebuffer {
    fn size(&self) -> Size {
        Size::new(WIDTH as u32, HEIGHT as u32)
    }
}

impl DrawTarget for Framebuffer {
    type Color = Rgb565;
    type Error = DisplayError;

    fn draw_iter<I>(&mut self, pixels: I) -> Result<(), Self::Error>
    where
        I: IntoIterator<Item = Pixel<Self::Color>>,
    {
        for Pixel(coord, color) in pixels.into_iter() {
            if coord.x >= 0
                && coord.x < WIDTH as i32
                && coord.y >= 0
                && coord.y < HEIGHT as i32
            {
                self.buf[coord.y as usize * WIDTH + coord.x as usize] = color_to_be(color);
            }
        }
        Ok(())
    }

    fn fill_contiguous<I>(&mut self, area: &Rectangle, colors: I) -> Result<(), Self::Error>
    where
        I: IntoIterator<Item = Self::Color>,
    {
        let area = area.intersection(&Rectangle::new(
            Point::zero(),
            Size::new(WIDTH as u32, HEIGHT as u32),
        ));
        if area.size.width == 0 || area.size.height == 0 {
            return Ok(());
        }

        let x = area.top_left.x as usize;
        let y = area.top_left.y as usize;
        let w = area.size.width as usize;
        let mut row = y;
        let mut col = 0;

        for color in colors.into_iter() {
            if col < w && row < HEIGHT {
                self.buf[row * WIDTH + x + col] = color_to_be(color);
            }
            col += 1;
            if col >= w {
                col = 0;
                row += 1;
            }
        }
        Ok(())
    }

    fn fill_solid(&mut self, area: &Rectangle, color: Self::Color) -> Result<(), Self::Error> {
        let area = area.intersection(&Rectangle::new(
            Point::zero(),
            Size::new(WIDTH as u32, HEIGHT as u32),
        ));
        if area.size.width == 0 || area.size.height == 0 {
            return Ok(());
        }
        self.fill_rect_be(
            area.top_left.x as usize,
            area.top_left.y as usize,
            area.size.width as usize,
            area.size.height as usize,
            color_to_be(color),
        );
        Ok(())
    }
}
