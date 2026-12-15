//! On-demand I2S Audio & SD Card MP3 Streaming Engine (Circular DMA)
//!
//! Power and audio quality design:
//! - I2S0 + MCLK (GPIO16) are ONLY instantiated while a beep or MP3 track is playing.
//! - Dropping I2sTx gates the I2S0 peripheral clock completely (0 mA idle).
//! - During MP3 playback, a 16 KB circular DMA ring (~92 ms @ 44.1 kHz) keeps audio
//!   100% continuous and glitch-free without resetting MCLK between frames.
//! - ES8311 codec is placed in full shutdown() whenever idle; PA_EN (GPIO46) is lowered
//!   first to avoid speaker pops.

use alloc::vec;
use alloc::vec::Vec;
use embedded_hal::delay::DelayNs;
use embedded_hal::i2c::I2c;
use embedded_hal::spi::SpiDevice;
use core::cell::UnsafeCell;
use esp_hal::delay::Delay;
use esp_hal::dma::DmaDescriptor;
use esp_hal::gpio::{Input, Output};
use esp_hal::i2s::master::{Config as I2sConfig, DataFormat, I2s};
use esp_hal::peripherals::{DMA_CH1, GPIO16, GPIO40, GPIO41, GPIO45, I2S0};
use esp_hal::time::Rate;
use nanomp3::{Channels, Decoder, MAX_SAMPLES_PER_FRAME};

use crate::peripherals::audio::{fill_beep_buffer, Es8311};
use crate::peripherals::sdcard::SdStorage;

const MP3_READ_BUF_SIZE: usize = 16 * 1024;
const PCM_OUT_BYTES: usize = MAX_SAMPLES_PER_FRAME * 2; // 4608 bytes
const CIRCULAR_DMA_BYTES: usize = 8192; // 2 descriptors x 4096 bytes (~46 ms @ 44.1 kHz)

/// Result of a circular-DMA streaming session.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum StreamBreak {
    InputReady,
    TrackEnded,
}

struct SyncDescriptors(UnsafeCell<[DmaDescriptor; 8]>);
unsafe impl Sync for SyncDescriptors {}
static I2S_TX_DESC: SyncDescriptors = SyncDescriptors(UnsafeCell::new([DmaDescriptor::EMPTY; 8]));

struct SyncDmaBuf(UnsafeCell<[u8; CIRCULAR_DMA_BYTES]>);
unsafe impl Sync for SyncDmaBuf {}
static I2S_DMA_BUF: SyncDmaBuf = SyncDmaBuf(UnsafeCell::new([0u8; CIRCULAR_DMA_BYTES]));

/// Owns the raw I2S hardware pins so I2S0 can be created on demand at any sample rate
/// and dropped immediately when audio stops (gating MCLK).
pub struct AudioHardware {
    pub i2s0: I2S0<'static>,
    pub dma_ch1: DMA_CH1<'static>,
    pub mclk: GPIO16<'static>,
    pub bclk: GPIO41<'static>,
    pub ws: GPIO45<'static>,
    pub dout: GPIO40<'static>,
    pub pa_en: Output<'static>,
}

impl AudioHardware {
    pub fn new(
        i2s0: I2S0<'static>,
        dma_ch1: DMA_CH1<'static>,
        mclk: GPIO16<'static>,
        bclk: GPIO41<'static>,
        ws: GPIO45<'static>,
        dout: GPIO40<'static>,
        pa_en: Output<'static>,
    ) -> Self {
        Self {
            i2s0,
            dma_ch1,
            mclk,
            bclk,
            ws,
            dout,
            pa_en,
        }
    }

    // SAFETY: AudioHardware is the sole owner of I2S0/DMA_CH1 and requires &mut self,
    // so only one I2sTx transfer can ever access I2S_TX_DESC / I2S_DMA_BUF at a time.
    unsafe fn descriptors_mut(&mut self) -> &'static mut [DmaDescriptor] {
        let ptr = I2S_TX_DESC.0.get();
        (*ptr).fill(DmaDescriptor::EMPTY);
        &mut *ptr
    }

    unsafe fn dma_buf_mut(&mut self) -> &'static mut [u8; CIRCULAR_DMA_BYTES] {
        &mut *I2S_DMA_BUF.0.get()
    }

    /// Play a short 50 ms 800 Hz beep, then immediately shut down codec and gate I2S MCLK.
    pub fn play_beep<I: I2c>(&mut self, codec: &mut Es8311<I>) {
        let delay = Delay::new();
        let _ = codec.configure_clocks(16000);
        let _ = codec.unmute();

        let desc = unsafe { self.descriptors_mut() };
        let dma_buf = unsafe { self.dma_buf_mut() };
        let beep_len = fill_beep_buffer(&mut dma_buf[..3200], 800, 16000, 50);

        let cfg = I2sConfig::default()
            .with_sample_rate(Rate::from_hz(16000))
            .with_data_format(DataFormat::Data16Channel16);
        let i2s = I2s::new(self.i2s0.reborrow(), self.dma_ch1.reborrow(), cfg)
            .expect("I2S beep init failed")
            .with_mclk(self.mclk.reborrow());
        let mut tx = i2s
            .i2s_tx
            .with_bclk(self.bclk.reborrow())
            .with_ws(self.ws.reborrow())
            .with_dout(self.dout.reborrow())
            .build(desc);

        delay.delay_millis(2);
        self.pa_en.set_high();
        let beep_slice: &[u8] = &dma_buf[..beep_len];
        if let Ok(xfer) = tx.write_dma(&beep_slice) {
            let _ = xfer.wait();
        }
        self.pa_en.set_low();
        drop(tx); // Gates I2S0 + MCLK off
        let _ = codec.shutdown();
    }

    /// Continuously stream MP3 frames via circular I2S DMA until user touches screen,
    /// presses a button, or the track finishes. Invokes `on_progress` periodically
    /// without stopping DMA so playback stays completely gapless.
    pub fn stream_mp3_until_event<SPI: SpiDevice, DELAY: DelayNs, I: I2c, F>(
        &mut self,
        sd: &mut SdStorage<SPI, DELAY>,
        session: &mut Mp3DecoderSession,
        codec: &mut Es8311<I>,
        touch_int: &Input<'_>,
        boot_button: &Input<'_>,
        pwr_button: &Input<'_>,
        mut on_progress: F,
    ) -> StreamBreak
    where
        F: FnMut(u8, u32, u32),
    {
        let first_len = match session.decode_next_frame(sd) {
            Some(n) => n,
            None => return StreamBreak::TrackEnded,
        };

        let sr = session.sample_rate.clamp(8000, 48000);
        let _ = codec.configure_clocks(sr);
        let _ = codec.unmute();
        on_progress(sd.progress_percent(), session.sample_rate, session.bitrate_kbps);

        let desc = unsafe { self.descriptors_mut() };
        let dma_buf = unsafe { self.dma_buf_mut() };
        dma_buf.fill(0);
        let init_copy = first_len.min(CIRCULAR_DMA_BYTES);
        dma_buf[..init_copy].copy_from_slice(&session.pcm_bytes[..init_copy]);

        let cfg = I2sConfig::default()
            .with_sample_rate(Rate::from_hz(sr))
            .with_data_format(DataFormat::Data16Channel16);
        let i2s = I2s::new(self.i2s0.reborrow(), self.dma_ch1.reborrow(), cfg)
            .expect("I2S MP3 init failed")
            .with_mclk(self.mclk.reborrow());
        let mut tx = i2s
            .i2s_tx
            .with_bclk(self.bclk.reborrow())
            .with_ws(self.ws.reborrow())
            .with_dout(self.dout.reborrow())
            .build(desc);

        let Ok(mut transfer) = tx.write_dma_circular(dma_buf) else {
            let _ = codec.shutdown();
            return StreamBreak::TrackEnded;
        };

        self.pa_en.set_high();

        let mut frames_since_ui: u32 = 0;
        let result = loop {
            if touch_int.is_low() || boot_button.is_low() || pwr_button.is_low() {
                break StreamBreak::InputReady;
            }

            let Some(frame_len) = session.decode_next_frame(sd) else {
                break StreamBreak::TrackEnded;
            };

            let mut written = 0usize;
            while written < frame_len {
                if touch_int.is_low() || boot_button.is_low() || pwr_button.is_low() {
                    break;
                }
                match transfer.available() {
                    Ok(avail) if avail > 0 => {
                        if let Ok(n) = transfer.push(&session.pcm_bytes[written..frame_len]) {
                            written += n;
                        }
                    }
                    _ => {}
                }
            }
            if touch_int.is_low() || boot_button.is_low() || pwr_button.is_low() {
                break StreamBreak::InputReady;
            }
            frames_since_ui += 1;
            if frames_since_ui >= 40 {
                frames_since_ui = 0;
                on_progress(sd.progress_percent(), session.sample_rate, session.bitrate_kbps);
            }
        };

        self.pa_en.set_low();
        let _ = transfer.stop();
        drop(tx);
        let _ = codec.shutdown();
        result
    }
}

/// Active MP3 decoder state (buffers allocated in PSRAM/heap, zero static DRAM footprint).
pub struct Mp3DecoderSession {
    decoder: Decoder,
    mp3_buf: Vec<u8>,
    filled: usize,
    pos: usize,
    eof: bool,
    id3_checked: bool,
    pub sample_rate: u32,
    pub bitrate_kbps: u32,
    pcm_f32: Vec<f32>,
    pub pcm_bytes: Vec<u8>,
}

impl Mp3DecoderSession {
    pub fn new() -> Self {
        Self {
            decoder: Decoder::new(),
            mp3_buf: vec![0u8; MP3_READ_BUF_SIZE],
            filled: 0,
            pos: 0,
            eof: false,
            id3_checked: false,
            sample_rate: 0,
            bitrate_kbps: 0,
            pcm_f32: vec![0.0f32; MAX_SAMPLES_PER_FRAME],
            pcm_bytes: vec![0u8; PCM_OUT_BYTES],
        }
    }

    pub fn reset(&mut self) {
        self.decoder = Decoder::new();
        self.filled = 0;
        self.pos = 0;
        self.eof = false;
        self.id3_checked = false;
        self.sample_rate = 0;
        self.bitrate_kbps = 0;
    }

    fn refill<SPI: SpiDevice, DELAY: DelayNs>(&mut self, sd: &mut SdStorage<SPI, DELAY>) {
        if self.pos > 0 {
            let rem = self.filled.saturating_sub(self.pos);
            if rem > 0 {
                self.mp3_buf.copy_within(self.pos..self.filled, 0);
            }
            self.filled = rem;
            self.pos = 0;
        }

        if self.eof {
            return;
        }

        while self.filled < MP3_READ_BUF_SIZE {
            let n = sd.read_chunk(&mut self.mp3_buf[self.filled..]);
            if n == 0 {
                self.eof = true;
                break;
            }
            self.filled += n;
        }

        // Skip ID3v2 header once per track
        if !self.id3_checked && self.filled >= 10 {
            self.id3_checked = true;
            if &self.mp3_buf[0..3] == b"ID3" {
                let tag_size = (((self.mp3_buf[6] & 0x7F) as usize) << 21)
                    | (((self.mp3_buf[7] & 0x7F) as usize) << 14)
                    | (((self.mp3_buf[8] & 0x7F) as usize) << 7)
                    | ((self.mp3_buf[9] & 0x7F) as usize);
                let mut to_skip = 10 + tag_size;
                while to_skip > 0 {
                    let avail = self.filled - self.pos;
                    if avail >= to_skip {
                        self.pos += to_skip;
                        to_skip = 0;
                    } else {
                        to_skip -= avail;
                        self.pos = 0;
                        self.filled = sd.read_chunk(&mut self.mp3_buf);
                        if self.filled == 0 {
                            self.eof = true;
                            break;
                        }
                    }
                }
                let rem = self.filled.saturating_sub(self.pos);
                if self.pos > 0 && rem > 0 {
                    self.mp3_buf.copy_within(self.pos..self.filled, 0);
                }
                self.filled = rem;
                self.pos = 0;
                while !self.eof && self.filled < MP3_READ_BUF_SIZE {
                    let n = sd.read_chunk(&mut self.mp3_buf[self.filled..]);
                    if n == 0 {
                        self.eof = true;
                        break;
                    }
                    self.filled += n;
                }
            }
        }
    }

    pub fn decode_next_frame<SPI: SpiDevice, DELAY: DelayNs>(
        &mut self,
        sd: &mut SdStorage<SPI, DELAY>,
    ) -> Option<usize> {
        loop {
            if self.filled.saturating_sub(self.pos) < 4096 && !self.eof {
                self.refill(sd);
            }
            if self.pos >= self.filled {
                return None;
            }

            let (consumed, info_opt) =
                self.decoder
                    .decode(&self.mp3_buf[self.pos..self.filled], &mut self.pcm_f32);

            if consumed == 0 {
                if self.eof {
                    return None;
                }
                self.pos += 1;
                continue;
            }
            self.pos += consumed;

            if let Some(info) = info_opt {
                self.sample_rate = info.sample_rate;
                self.bitrate_kbps = info.bitrate;
                let mut byte_pos = 0usize;

                match info.channels {
                    Channels::Stereo => {
                        let total_floats = info.samples_produced * 2;
                        for &s in &self.pcm_f32[..total_floats.min(self.pcm_f32.len())] {
                            if byte_pos + 2 > self.pcm_bytes.len() {
                                break;
                            }
                            let v = (s.clamp(-1.0, 1.0) * 32000.0) as i16;
                            let b = v.to_le_bytes();
                            self.pcm_bytes[byte_pos] = b[0];
                            self.pcm_bytes[byte_pos + 1] = b[1];
                            byte_pos += 2;
                        }
                    }
                    Channels::Mono => {
                        for &s in &self.pcm_f32[..info.samples_produced.min(self.pcm_f32.len())] {
                            if byte_pos + 4 > self.pcm_bytes.len() {
                                break;
                            }
                            let v = (s.clamp(-1.0, 1.0) * 32000.0) as i16;
                            let b = v.to_le_bytes();
                            self.pcm_bytes[byte_pos] = b[0];
                            self.pcm_bytes[byte_pos + 1] = b[1];
                            self.pcm_bytes[byte_pos + 2] = b[0];
                            self.pcm_bytes[byte_pos + 3] = b[1];
                            byte_pos += 4;
                        }
                    }
                }
                if byte_pos > 0 {
                    return Some(byte_pos);
                }
            }
        }
    }
}
