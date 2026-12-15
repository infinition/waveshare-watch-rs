// QSPI bus driver for CO5300 AMOLED display (DMA 80 MHz)
// Accepts pre-swapped big-endian RGB565 slices to eliminate CPU byte-swapping during flush.

use alloc::vec;
use alloc::vec::Vec;
use esp_hal::gpio::Output;
use esp_hal::spi::master::{Address, Command, DataMode, SpiDmaBus};
use esp_hal::Blocking;

// Max bytes per DMA transfer (matches tx_buf size in main.rs)
pub const DMA_CHUNK: usize = 16384;

pub struct QspiBus<'d> {
    spi: SpiDmaBus<'d, Blocking>,
    cs: Output<'d>,
    scratch: Vec<u8>,
}

impl<'d> QspiBus<'d> {
    pub fn new(spi: SpiDmaBus<'d, Blocking>, cs: Output<'d>) -> Self {
        Self {
            spi,
            cs,
            scratch: vec![0u8; DMA_CHUNK],
        }
    }

    #[inline(always)]
    fn cs_low(&mut self) {
        self.cs.set_low();
    }

    #[inline(always)]
    fn cs_high(&mut self) {
        self.cs.set_high();
    }

    pub fn write_command(&mut self, reg: u8) {
        self.cs_low();
        let _ = self.spi.half_duplex_write(
            DataMode::Single,
            Command::_8Bit(0x02, DataMode::Single),
            Address::_24Bit((reg as u32) << 8, DataMode::Single),
            0,
            &[],
        );
        self.cs_high();
    }

    pub fn write_c8d8(&mut self, reg: u8, data: u8) {
        self.cs_low();
        let _ = self.spi.half_duplex_write(
            DataMode::Single,
            Command::_8Bit(0x02, DataMode::Single),
            Address::_24Bit((reg as u32) << 8, DataMode::Single),
            0,
            &[data],
        );
        self.cs_high();
    }

    pub fn write_c8d16d16(&mut self, reg: u8, d1: u16, d2: u16) {
        let data = [(d1 >> 8) as u8, d1 as u8, (d2 >> 8) as u8, d2 as u8];
        self.cs_low();
        let _ = self.spi.half_duplex_write(
            DataMode::Single,
            Command::_8Bit(0x02, DataMode::Single),
            Address::_24Bit((reg as u32) << 8, DataMode::Single),
            0,
            &data,
        );
        self.cs_high();
    }

    /// Stream an entire slice of big-endian RGB565 pixels (zero CPU byte-swap).
    pub fn write_pixels_be(&mut self, pixels_be: &[u16]) {
        if pixels_be.is_empty() {
            return;
        }
        let bytes = unsafe {
            core::slice::from_raw_parts(pixels_be.as_ptr() as *const u8, pixels_be.len() * 2)
        };
        self.cs_low();
        let mut first = true;
        for chunk in bytes.chunks(DMA_CHUNK) {
            if first {
                let _ = self.spi.half_duplex_write(
                    DataMode::Quad,
                    Command::_8Bit(0x32, DataMode::Single),
                    Address::_24Bit(0x003C00, DataMode::Single),
                    0,
                    chunk,
                );
                first = false;
            } else {
                let _ = self.spi.half_duplex_write(
                    DataMode::Quad,
                    Command::None,
                    Address::None,
                    0,
                    chunk,
                );
            }
        }
        self.cs_high();
    }

    /// Stream a rectangular sub-region from a big-endian RGB565 framebuffer,
    /// batching multiple rows into each 32 KB DMA burst instead of one transfer per row.
    pub fn write_region_be(
        &mut self,
        fb_be: &[u16],
        stride: usize,
        x0: usize,
        y0: usize,
        w: usize,
        h: usize,
    ) {
        if w == 0 || h == 0 {
            return;
        }
        let row_bytes = w * 2;
        self.cs_low();
        let mut first = true;
        let mut filled = 0usize;

        for row in y0..(y0 + h) {
            if filled + row_bytes > DMA_CHUNK && filled > 0 {
                if first {
                    let _ = self.spi.half_duplex_write(
                        DataMode::Quad,
                        Command::_8Bit(0x32, DataMode::Single),
                        Address::_24Bit(0x003C00, DataMode::Single),
                        0,
                        &self.scratch[..filled],
                    );
                    first = false;
                } else {
                    let _ = self.spi.half_duplex_write(
                        DataMode::Quad,
                        Command::None,
                        Address::None,
                        0,
                        &self.scratch[..filled],
                    );
                }
                filled = 0;
            }

            let src_slice = &fb_be[row * stride + x0..row * stride + x0 + w];
            let src_bytes = unsafe {
                core::slice::from_raw_parts(src_slice.as_ptr() as *const u8, row_bytes)
            };
            self.scratch[filled..filled + row_bytes].copy_from_slice(src_bytes);
            filled += row_bytes;
        }

        if filled > 0 {
            if first {
                let _ = self.spi.half_duplex_write(
                    DataMode::Quad,
                    Command::_8Bit(0x32, DataMode::Single),
                    Address::_24Bit(0x003C00, DataMode::Single),
                    0,
                    &self.scratch[..filled],
                );
            } else {
                let _ = self.spi.half_duplex_write(
                    DataMode::Quad,
                    Command::None,
                    Address::None,
                    0,
                    &self.scratch[..filled],
                );
            }
        }

        self.cs_high();
    }

    pub fn begin_pixels(&mut self) {
        self.cs_low();
        let _ = self.spi.half_duplex_write(
            DataMode::Quad,
            Command::_8Bit(0x32, DataMode::Single),
            Address::_24Bit(0x003C00, DataMode::Single),
            0,
            &[],
        );
    }

    pub fn stream_pixels(&mut self, pixels: &[u16]) {
        if pixels.is_empty() {
            return;
        }
        let max_px = DMA_CHUNK / 2;
        let mut remaining = pixels;
        while !remaining.is_empty() {
            let n = remaining.len().min(max_px);
            for (i, &px) in remaining[..n].iter().enumerate() {
                self.scratch[i * 2] = (px >> 8) as u8;
                self.scratch[i * 2 + 1] = px as u8;
            }
            let _ = self.spi.half_duplex_write(
                DataMode::Quad,
                Command::None,
                Address::None,
                0,
                &self.scratch[..n * 2],
            );
            remaining = &remaining[n..];
        }
    }

    pub fn end_pixels(&mut self) {
        self.cs_high();
    }

    pub fn write_pixels(&mut self, pixels: &[u16]) {
        if pixels.is_empty() {
            return;
        }
        self.cs_low();
        let max_px = DMA_CHUNK / 2;
        let mut remaining = pixels;
        let mut first = true;
        while !remaining.is_empty() {
            let n = remaining.len().min(max_px);
            for (i, &px) in remaining[..n].iter().enumerate() {
                self.scratch[i * 2] = (px >> 8) as u8;
                self.scratch[i * 2 + 1] = px as u8;
            }
            if first {
                let _ = self.spi.half_duplex_write(
                    DataMode::Quad,
                    Command::_8Bit(0x32, DataMode::Single),
                    Address::_24Bit(0x003C00, DataMode::Single),
                    0,
                    &self.scratch[..n * 2],
                );
                first = false;
            } else {
                let _ = self.spi.half_duplex_write(
                    DataMode::Quad,
                    Command::None,
                    Address::None,
                    0,
                    &self.scratch[..n * 2],
                );
            }
            remaining = &remaining[n..];
        }
        self.cs_high();
    }

    pub fn write_repeat(&mut self, color: u16, count: u32) {
        if count == 0 {
            return;
        }
        let hi = (color >> 8) as u8;
        let lo = color as u8;
        let max_px = DMA_CHUNK / 2;
        for i in 0..max_px {
            self.scratch[i * 2] = hi;
            self.scratch[i * 2 + 1] = lo;
        }
        self.cs_low();
        let mut remaining = count;
        let mut first = true;
        while remaining > 0 {
            let n = remaining.min(max_px as u32);
            let bytes = (n as usize) * 2;
            if first {
                let _ = self.spi.half_duplex_write(
                    DataMode::Quad,
                    Command::_8Bit(0x32, DataMode::Single),
                    Address::_24Bit(0x003C00, DataMode::Single),
                    0,
                    &self.scratch[..bytes],
                );
                first = false;
            } else {
                let _ = self.spi.half_duplex_write(
                    DataMode::Quad,
                    Command::None,
                    Address::None,
                    0,
                    &self.scratch[..bytes],
                );
            }
            remaining -= n;
        }
        self.cs_high();
    }
}
