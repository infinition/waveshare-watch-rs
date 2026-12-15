//! On-demand I2S Audio & SD Card MP3 Streaming Engine (Direct GDMA Circular Ring)
//!
//! Power and audio quality design:
//! - I2S0 + MCLK (GPIO16) are ONLY instantiated while a beep or MP3 track is playing.
//! - Dropping I2sTx gates the I2S0 peripheral clock completely (0 mA idle).
//! - GDMA CH1 is driven directly in circular descriptor mode (no owner-bit writeback)
//!   because esp-hal 1.0's `write_dma_circular` deadlocks on descriptor reuse.
//! - ES8311 codec is initialized after MCLK/BCLK/WS are live, with a PA warmup window
//!   so the speaker amp settles before audio starts, and shut down immediately when idle.

use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::UnsafeCell;
use embedded_hal::delay::DelayNs;
use embedded_hal::i2c::I2c;
use embedded_hal::spi::SpiDevice;
use esp_hal::delay::Delay;
use esp_hal::dma::DmaDescriptor;
use esp_hal::gpio::{Input, Output};
use esp_hal::i2s::master::{Channels as I2sChannels, Config as I2sConfig, DataFormat, I2s};
use esp_hal::peripherals::{DMA, DMA_CH1, GPIO16, GPIO40, GPIO41, GPIO45, I2S0};
use esp_hal::time::Rate;
use esp_println::println;
use nanomp3::{Channels, Decoder, MAX_SAMPLES_PER_FRAME};

use crate::peripherals::audio::{fill_beep_buffer, Es8311};
use crate::peripherals::sdcard::SdStorage;

const MP3_READ_BUF_SIZE: usize = 16 * 1024;
const PCM_OUT_BYTES: usize = MAX_SAMPLES_PER_FRAME * 2; // 4608 bytes

// 4 descriptors x 2048 bytes = 8192 bytes circular TX ring (~46 ms @ 44.1 kHz, ~128 ms @ 16 kHz)
const CHUNK_BYTES: usize = 2048;
const RING_CHUNKS: usize = 4;
const RING_BYTES: usize = CHUNK_BYTES * RING_CHUNKS;
const QUEUE_CAP: usize = RING_CHUNKS - 1;
const DMA_PERIPH_I2S0: u8 = 3;
const PA_WARMUP_MS: u32 = 110;

/// Result of a circular-DMA streaming session.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum StreamBreak {
    InputReady,
    TrackEnded,
}

struct SyncDescriptors(UnsafeCell<[DmaDescriptor; RING_CHUNKS]>);
unsafe impl Sync for SyncDescriptors {}
static I2S_TX_DESC: SyncDescriptors =
    SyncDescriptors(UnsafeCell::new([DmaDescriptor::EMPTY; RING_CHUNKS]));

#[repr(C, align(4))]
struct SyncDmaBuf(UnsafeCell<[u8; RING_BYTES]>);
unsafe impl Sync for SyncDmaBuf {}
static I2S_DMA_BUF: SyncDmaBuf = SyncDmaBuf(UnsafeCell::new([0u8; RING_BYTES]));

#[derive(Clone, Copy)]
struct RingGeom {
    desc_base: u32,
    buf_base: u32,
}

impl RingGeom {
    fn buf_ptr(&self, idx: usize) -> *mut u8 {
        (self.buf_base as usize + idx * CHUNK_BYTES) as *mut u8
    }

    fn index_of(&self, desc_addr: u32) -> Option<usize> {
        let off = desc_addr.wrapping_sub(self.desc_base) as usize;
        let stride = core::mem::size_of::<DmaDescriptor>();
        if off % stride != 0 {
            return None;
        }
        let idx = off / stride;
        (idx < RING_CHUNKS).then_some(idx)
    }
}

#[derive(Clone, Copy)]
struct DescQueue {
    items: [u8; QUEUE_CAP],
    len: usize,
}

impl DescQueue {
    const fn new() -> Self {
        Self {
            items: [0; QUEUE_CAP],
            len: 0,
        }
    }

    fn push(&mut self, v: u8) {
        if self.len == QUEUE_CAP {
            for i in 1..self.len {
                self.items[i - 1] = self.items[i];
            }
            self.len -= 1;
        }
        self.items[self.len] = v;
        self.len += 1;
    }

    fn pop(&mut self) -> Option<u8> {
        if self.len == 0 {
            return None;
        }
        let v = self.items[0];
        for i in 1..self.len {
            self.items[i - 1] = self.items[i];
        }
        self.len -= 1;
        Some(v)
    }
}

fn advance_eof(queue: &mut DescQueue, last_eof: &mut Option<u8>, idx: u8) {
    let n = RING_CHUNKS as u8;
    let (mut cur, delta) = match *last_eof {
        None => (idx, 1u8),
        Some(last) => {
            let d = (idx + n - last) % n;
            ((last + 1) % n, if d == 0 { n } else { d })
        }
    };
    for _ in 0..delta {
        queue.push(cur);
        cur = (cur + 1) % n;
    }
    *last_eof = Some(idx);
}

struct DirectTxRing {
    geom: RingGeom,
    queue: DescQueue,
    cur: Option<u8>,
    pos: usize,
    last_eof: Option<u8>,
}

impl DirectTxRing {
    fn prepare(descs: &mut [DmaDescriptor], buf: &mut [u8]) -> Self {
        let desc_ptr = descs.as_mut_ptr();
        let buf_ptr = buf.as_mut_ptr();
        let desc_base = desc_ptr as u32;
        let buf_base = buf_ptr as u32;

        buf.fill(0);
        for i in 0..RING_CHUNKS {
            unsafe {
                let d = &mut *desc_ptr.add(i);
                *d = DmaDescriptor::EMPTY;
                d.reset_for_tx(true);
                d.set_suc_eof(true);
                d.set_size(CHUNK_BYTES);
                d.set_length(CHUNK_BYTES);
                d.buffer = buf_ptr.add(i * CHUNK_BYTES);
                d.next = desc_ptr.add((i + 1) % RING_CHUNKS);
            }
        }

        Self {
            geom: RingGeom {
                desc_base,
                buf_base,
            },
            queue: DescQueue::new(),
            cur: None,
            pos: 0,
            last_eof: None,
        }
    }

    fn start_hardware(&self) {
        let i2s = I2S0::regs();
        let dma = DMA::regs();
        let ch = dma.ch(1);

        // Keep BCLK/WS running even if TX FIFO momentarily drains
        i2s.tx_conf().modify(|_, w| w.tx_stop_en().clear_bit());

        // Reset I2S TX unit and FIFO
        i2s.tx_conf().modify(|_, w| w.tx_start().clear_bit());
        i2s.tx_conf().modify(|_, w| {
            w.tx_reset().set_bit();
            w.tx_fifo_reset().set_bit()
        });
        i2s.tx_conf().modify(|_, w| {
            w.tx_reset().clear_bit();
            w.tx_fifo_reset().clear_bit()
        });

        // Configure GDMA CH1 TX in continuous circular loop (no owner check, no writeback)
        ch.out_conf0().modify(|_, w| w.out_rst().set_bit());
        ch.out_conf0().modify(|_, w| w.out_rst().clear_bit());
        ch.out_conf0().modify(|_, w| {
            w.out_auto_wrback()
                .clear_bit()
                .out_eof_mode()
                .clear_bit()
                .out_data_burst_en()
                .clear_bit()
                .outdscr_burst_en()
                .set_bit()
        });
        ch.out_conf1().modify(|_, w| w.out_check_owner().clear_bit());
        ch.out_pri().write(|w| unsafe { w.tx_pri().bits(0) });
        ch.out_int().clr().write(|w| unsafe { w.bits(0xff) });
        ch.out_peri_sel()
            .modify(|_, w| unsafe { w.peri_out_sel().bits(DMA_PERIPH_I2S0) });
        ch.out_link().modify(|_, w| unsafe {
            w.outlink_addr().bits(self.geom.desc_base & 0x000f_ffff)
        });
        ch.out_link().modify(|_, w| w.outlink_start().set_bit());

        // Latch TX config into I2S clock domain and start TX
        i2s.tx_conf().modify(|_, w| w.tx_update().clear_bit());
        i2s.tx_conf().modify(|_, w| w.tx_update().set_bit());
        for _ in 0..100_000 {
            if !i2s.tx_conf().read().tx_update().bit_is_set() {
                break;
            }
        }
        i2s.tx_conf().modify(|_, w| w.tx_start().set_bit());
    }

    fn stop_hardware(&self) {
        let i2s = I2S0::regs();
        let ch = DMA::regs().ch(1);

        i2s.tx_conf().modify(|_, w| w.tx_start().clear_bit());
        ch.out_link().modify(|_, w| w.outlink_stop().set_bit());
        ch.out_conf0().modify(|_, w| w.out_rst().set_bit());
        ch.out_conf0().modify(|_, w| w.out_rst().clear_bit());
        ch.out_int().clr().write(|w| unsafe { w.bits(0xff) });
    }

    fn poll(&mut self) {
        let ch = DMA::regs().ch(1);
        let raw = ch.out_int().raw().read();
        if raw.out_eof().bit_is_set() {
            let addr = ch.out_eof_des_addr().read().out_eof_des_addr().bits();
            ch.out_int().clr().write(|w| w.out_eof().clear_bit_by_one());
            if let Some(idx) = self.geom.index_of(addr) {
                advance_eof(&mut self.queue, &mut self.last_eof, idx as u8);
            }
        }
    }

    /// Push stereo 16-bit LE PCM bytes into completed descriptors. Returns bytes written.
    fn push_bytes(&mut self, data: &[u8]) -> usize {
        self.poll();
        let mut written = 0usize;
        while written < data.len() {
            if self.cur.is_none() {
                match self.queue.pop() {
                    Some(idx) => {
                        // Zero-fill so any partial chunk or underrun plays clean silence
                        unsafe {
                            let base = self.geom.buf_ptr(idx as usize);
                            core::slice::from_raw_parts_mut(base, CHUNK_BYTES).fill(0);
                        }
                        self.cur = Some(idx);
                        self.pos = 0;
                    }
                    None => break,
                }
            }
            let idx = self.cur.unwrap();
            let avail = CHUNK_BYTES - self.pos;
            let n = avail.min(data.len() - written);
            unsafe {
                let base = self.geom.buf_ptr(idx as usize);
                core::ptr::copy_nonoverlapping(data.as_ptr().add(written), base.add(self.pos), n);
            }
            written += n;
            self.pos += n;
            if self.pos >= CHUNK_BYTES {
                self.cur = None;
            }
        }
        written
    }

    /// Push `total_bytes` of silence (blocking until consumed by DMA).
    fn push_silence(&mut self, mut remaining: usize) {
        let zeros = [0u8; 256];
        while remaining > 0 {
            let chunk = remaining.min(zeros.len());
            let n = self.push_bytes(&zeros[..chunk]);
            remaining -= n;
        }
    }
}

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

    unsafe fn dma_buf_mut(&mut self) -> &'static mut [u8; RING_BYTES] {
        &mut *I2S_DMA_BUF.0.get()
    }

    /// Play a short 80 ms 880 Hz beep, then immediately shut down codec and gate I2S MCLK.
    pub fn play_beep<I: I2c>(&mut self, codec: &mut Es8311<I>) {
        let delay = Delay::new();
        let desc = unsafe { self.descriptors_mut() };
        let dma_buf = unsafe { self.dma_buf_mut() };
        let mut ring = DirectTxRing::prepare(desc, dma_buf);

        // 1) Configure I2S0 in standard Philips stereo 16-bit mode and start live clocks
        let cfg = I2sConfig::new_tdm_philips()
            .with_sample_rate(Rate::from_hz(16000))
            .with_data_format(DataFormat::Data16Channel16)
            .with_channels(I2sChannels::STEREO);
        let i2s = I2s::new(self.i2s0.reborrow(), self.dma_ch1.reborrow(), cfg)
            .expect("I2S beep init failed")
            .with_mclk(self.mclk.reborrow());
        let tx = i2s
            .i2s_tx
            .with_bclk(self.bclk.reborrow())
            .with_ws(self.ws.reborrow())
            .with_dout(self.dout.reborrow())
            .build(desc);
        ring.start_hardware();

        // 2) Wake ES8311 while MCLK/BCLK/WS are live, then warm up PA while streaming silence
        delay.delay_millis(15);
        if codec.wake_for_playback(16000).is_err() {
            println!("[AUDIO] ES8311 wake I2C error");
        }
        self.pa_en.set_high();
        delay.delay_millis(PA_WARMUP_MS);

        // 3) Stream 80 ms beep + 40 ms trailing silence so the whole tone plays out
        let mut beep_pcm = [0u8; 5120]; // 80 ms @ 16 kHz stereo 16-bit
        let beep_len = fill_beep_buffer(&mut beep_pcm, 880, 16000, 80);
        let mut written = 0usize;
        while written < beep_len {
            written += ring.push_bytes(&beep_pcm[written..beep_len]);
        }
        ring.push_silence(CHUNK_BYTES * 2);

        self.pa_en.set_low();
        ring.stop_hardware();
        drop(tx); // Gates I2S0 + MCLK off
        let _ = codec.shutdown();
    }

    /// Continuously stream MP3 frames via direct circular I2S GDMA until user touches screen,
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
            None => {
                println!("[MP3] No decodable frames (EOF)");
                return StreamBreak::TrackEnded;
            }
        };

        let sr = session.sample_rate.clamp(8000, 48000);
        println!(
            "[MP3] Stream start: {} Hz, {} kbps, first frame {} B",
            sr, session.bitrate_kbps, first_len
        );
        on_progress(sd.progress_percent(), session.sample_rate, session.bitrate_kbps);

        let desc = unsafe { self.descriptors_mut() };
        let dma_buf = unsafe { self.dma_buf_mut() };
        let mut ring = DirectTxRing::prepare(desc, dma_buf);

        // 1) Configure I2S0 in standard Philips stereo 16-bit mode and start live clocks
        let cfg = I2sConfig::new_tdm_philips()
            .with_sample_rate(Rate::from_hz(sr))
            .with_data_format(DataFormat::Data16Channel16)
            .with_channels(I2sChannels::STEREO);
        let i2s = I2s::new(self.i2s0.reborrow(), self.dma_ch1.reborrow(), cfg)
            .expect("I2S MP3 init failed")
            .with_mclk(self.mclk.reborrow());
        let tx = i2s
            .i2s_tx
            .with_bclk(self.bclk.reborrow())
            .with_ws(self.ws.reborrow())
            .with_dout(self.dout.reborrow())
            .build(desc);
        ring.start_hardware();

        // 2) Wake ES8311 while MCLK/BCLK/WS are ticking, raise PA_EN, wait for warmup
        let delay = Delay::new();
        delay.delay_millis(15);
        if codec.wake_for_playback(sr).is_err() {
            println!("[MP3] ES8311 wake I2C error");
        }
        self.pa_en.set_high();
        for _ in 0..(PA_WARMUP_MS / 10) {
            if touch_int.is_low() || boot_button.is_low() || pwr_button.is_high() {
                self.pa_en.set_low();
                ring.stop_hardware();
                drop(tx);
                let _ = codec.shutdown();
                return StreamBreak::InputReady;
            }
            delay.delay_millis(10);
            ring.poll();
        }

        // 3) Push the first decoded frame, then decode & stream continuously
        let mut first_written = 0usize;
        while first_written < first_len {
            if touch_int.is_low() || boot_button.is_low() || pwr_button.is_high() {
                self.pa_en.set_low();
                ring.stop_hardware();
                drop(tx);
                let _ = codec.shutdown();
                return StreamBreak::InputReady;
            }
            first_written += ring.push_bytes(&session.pcm_bytes[first_written..first_len]);
        }

        let mut frames_since_ui: u32 = 0;
        let result = loop {
            if touch_int.is_low() || boot_button.is_low() || pwr_button.is_high() {
                break StreamBreak::InputReady;
            }

            let Some(frame_len) = session.decode_next_frame(sd) else {
                break StreamBreak::TrackEnded;
            };

            let mut written = 0usize;
            while written < frame_len {
                if touch_int.is_low() || boot_button.is_low() || pwr_button.is_high() {
                    break;
                }
                written += ring.push_bytes(&session.pcm_bytes[written..frame_len]);
            }
            if touch_int.is_low() || boot_button.is_low() || pwr_button.is_high() {
                break StreamBreak::InputReady;
            }
            frames_since_ui += 1;
            if frames_since_ui >= 40 {
                frames_since_ui = 0;
                on_progress(sd.progress_percent(), session.sample_rate, session.bitrate_kbps);
            }
        };

        self.pa_en.set_low();
        ring.stop_hardware();
        drop(tx);
        let _ = codec.shutdown();
        result
    }
}

/// Active MP3 decoder state (Decoder + buffers allocated in PSRAM/heap, zero static DRAM).
pub struct Mp3DecoderSession {
    decoder: Box<Decoder>,
    mp3_buf: Vec<u8>,
    filled: usize,
    pos: usize,
    eof: bool,
    id3_checked: bool,
    pub sample_rate: u32,
    pub bitrate_kbps: u32,
    pub format_error: Option<&'static str>,
    pcm_f32: Vec<f32>,
    pub pcm_bytes: Vec<u8>,
}

impl Mp3DecoderSession {
    pub fn new() -> Self {
        Self {
            decoder: Box::new(Decoder::new()),
            mp3_buf: vec![0u8; MP3_READ_BUF_SIZE],
            filled: 0,
            pos: 0,
            eof: false,
            id3_checked: false,
            sample_rate: 0,
            bitrate_kbps: 0,
            format_error: None,
            pcm_f32: vec![0.0f32; MAX_SAMPLES_PER_FRAME],
            pcm_bytes: vec![0u8; PCM_OUT_BYTES],
        }
    }

    pub fn reset(&mut self) {
        *self.decoder = Decoder::new();
        self.filled = 0;
        self.pos = 0;
        self.eof = false;
        self.id3_checked = false;
        self.sample_rate = 0;
        self.bitrate_kbps = 0;
        self.format_error = None;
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

        // Inspect container magic bytes / skip ID3v2 header once per track
        if !self.id3_checked && self.filled >= 12 {
            self.id3_checked = true;
            if &self.mp3_buf[4..8] == b"ftyp" {
                println!("[MP3] Unsupported container: MP4/M4A (ftyp)");
                self.format_error = Some("Not MP3 (M4A/MP4)");
                self.eof = true;
                self.pos = self.filled;
                return;
            }
            if &self.mp3_buf[0..4] == b"OggS" {
                println!("[MP3] Unsupported container: OGG");
                self.format_error = Some("Not MP3 (OGG)");
                self.eof = true;
                self.pos = self.filled;
                return;
            }
            if &self.mp3_buf[0..4] == b"fLaC" {
                println!("[MP3] Unsupported container: FLAC");
                self.format_error = Some("Not MP3 (FLAC)");
                self.eof = true;
                self.pos = self.filled;
                return;
            }
            if &self.mp3_buf[0..4] == b"RIFF" {
                println!("[MP3] Unsupported container: WAV");
                self.format_error = Some("Not MP3 (WAV)");
                self.eof = true;
                self.pos = self.filled;
                return;
            }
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
        let mut skipped_without_sync: usize = 0;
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
                skipped_without_sync += 1;
                if self.sample_rate == 0 && skipped_without_sync > 256 * 1024 {
                    self.format_error = Some("Invalid MP3 stream");
                    return None;
                }
                continue;
            }
            self.pos += consumed;
            if info_opt.is_none() {
                skipped_without_sync += consumed;
                if self.sample_rate == 0 && skipped_without_sync > 256 * 1024 {
                    self.format_error = Some("Invalid MP3 stream");
                    return None;
                }
            }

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
