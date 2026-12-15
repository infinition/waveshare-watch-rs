// ES8311 Audio codec driver for Waveshare ESP32-S3-Touch-AMOLED-2.06
// Supports dynamic sample rates (16 kHz beeps, 22.05/32/44.1/48 kHz MP3) and full power-down.

use embedded_hal::i2c::I2c;

const ES8311_ADDR: u8 = 0x18;

pub struct Es8311<I> {
    i2c: I,
    initialized: bool,
    volume: u8,
    sample_rate: u32,
}

impl<I: I2c> Es8311<I> {
    pub fn new(i2c: I) -> Self {
        Self {
            i2c,
            initialized: false,
            volume: 0xC8, // ~78% default
            sample_rate: 16000,
        }
    }

    fn write_reg(&mut self, reg: u8, val: u8) -> Result<(), I::Error> {
        self.i2c.write(ES8311_ADDR, &[reg, val])
    }

    fn read_reg(&mut self, reg: u8) -> Result<u8, I::Error> {
        let mut buf = [0u8];
        self.i2c.write_read(ES8311_ADDR, &[reg], &mut buf)?;
        Ok(buf[0])
    }

    /// Initialize ES8311 for 16-bit I2S playback with MCLK = 256 * Fs.
    pub fn init(&mut self) -> Result<(), I::Error> {
        // Reset sequence (must write 0x80 after reset to power on CSM)
        self.write_reg(0x00, 0x1F)?;
        self.write_reg(0x00, 0x00)?;
        self.write_reg(0x00, 0x80)?;

        self.configure_clocks(16000)?;

        // SDP (Serial Data Port): standard I2S 16-bit
        self.write_reg(0x09, 0x0C)?; // DAC SDP
        self.write_reg(0x0A, 0x0C)?; // ADC SDP

        // Analog blocks + EQ bypass
        self.write_reg(0x0D, 0x01)?;
        self.write_reg(0x0E, 0x02)?;
        self.write_reg(0x12, 0x00)?; // DAC power up
        self.write_reg(0x13, 0x10)?; // Enable HP drive output
        self.write_reg(0x1C, 0x6A)?; // ADC EQ bypass, cancel DC offset
        self.write_reg(0x37, 0x08)?; // DAC EQ bypass

        self.write_reg(0x32, self.volume)?;
        self.initialized = true;
        Ok(())
    }

    /// Configure internal clock dividers for MCLK = 256 * sample_rate.
    pub fn configure_clocks(&mut self, sample_rate: u32) -> Result<(), I::Error> {
        self.sample_rate = sample_rate;
        // Enable all clocks, MCLK from pin
        self.write_reg(0x01, 0x3F)?;

        // For MCLK = 256 * Fs (16k, 22.05k, 24k, 32k, 44.1k, 48k), ES8311 datasheet
        // specifies pre_div = 1 and pre_multi = 0 (1x) with LRCK_div = 256.
        let reg02 = self.read_reg(0x02).unwrap_or(0) & 0x07;
        self.write_reg(0x02, reg02)?;

        // Single speed mode, OSR = 0x10
        self.write_reg(0x03, 0x10)?;
        self.write_reg(0x04, 0x10)?;
        self.write_reg(0x05, 0x00)?; // adc_div=1, dac_div=1

        // BCLK divider = 4
        let mut reg06 = self.read_reg(0x06).unwrap_or(0) & 0xE0;
        reg06 |= 3;
        self.write_reg(0x06, reg06)?;

        // LRCK divider = 256 (0x00FF)
        self.write_reg(0x07, 0x00)?;
        self.write_reg(0x08, 0xFF)?;

        Ok(())
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn volume(&self) -> u8 {
        self.volume
    }

    pub fn set_volume(&mut self, vol: u8) -> Result<(), I::Error> {
        self.volume = vol;
        self.write_reg(0x32, vol)
    }

    /// Mute and power down DAC + HP driver.
    pub fn mute(&mut self) -> Result<(), I::Error> {
        self.write_reg(0x32, 0x00)?; // Volume 0
        self.write_reg(0x13, 0x00)?; // Disable HP drive
        self.write_reg(0x12, 0x20)   // DAC power down (bit 5 = PDN_DAC)
    }

    /// Full clean init + wake for a specific sample rate.
    /// IMPORTANT: Call AFTER I2S MCLK is active on GPIO16 so ES8311 CSM locks cleanly.
    pub fn wake_for_playback(&mut self, sample_rate: u32) -> Result<(), I::Error> {
        self.write_reg(0x00, 0x1F)?; // Reset
        self.write_reg(0x00, 0x00)?; // Clear reset
        self.write_reg(0x00, 0x80)?; // Power-on CSM (requires active MCLK)
        self.configure_clocks(sample_rate)?;
        self.write_reg(0x09, 0x0C)?; // DAC SDP 16-bit I2S
        self.write_reg(0x0A, 0x0C)?; // ADC SDP 16-bit I2S
        self.write_reg(0x0D, 0x01)?; // Power up analog bias (VMID)
        self.write_reg(0x0E, 0x02)?; // Enable analog blocks
        self.write_reg(0x12, 0x00)?; // Power up DAC
        self.write_reg(0x13, 0x10)?; // Enable HP drive output
        self.write_reg(0x1C, 0x6A)?; // ADC EQ bypass
        self.write_reg(0x37, 0x08)?; // DAC EQ bypass
        self.write_reg(0x32, self.volume)
    }

    /// Wake codec clocks, analog bias, DAC, and HP driver using last sample rate.
    pub fn unmute(&mut self) -> Result<(), I::Error> {
        self.wake_for_playback(self.sample_rate)
    }

    /// Full shutdown: power down DAC, analog blocks, clocks, and CSM (~0 uA idle).
    pub fn shutdown(&mut self) -> Result<(), I::Error> {
        self.write_reg(0x32, 0x00)?; // Volume 0
        self.write_reg(0x13, 0x00)?; // Disable HP drive
        self.write_reg(0x12, 0x20)?; // DAC power down
        self.write_reg(0x0E, 0xFF)?; // Power down PGA + modulator
        self.write_reg(0x0D, 0xFC)?; // Power down analog bias
        self.write_reg(0x01, 0x00)?; // Gate internal clocks
        self.write_reg(0x00, 0x00)?; // CSM off (retains register state)
        Ok(())
    }

    pub fn is_initialized(&self) -> bool {
        self.initialized
    }
}

/// Map 0..=100% UI master volume to ES8311 DAC register (0x00..=0xEC).
pub fn volume_pct_to_codec_reg(pct: u8) -> u8 {
    if pct == 0 {
        0
    } else {
        (100u16 + (pct.min(100) as u16 * 136 / 100)).min(236) as u8
    }
}

/// Subtle, non-harsh UI and game sound effects (soft sine + smooth envelopes).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SoundEffect {
    UiTick,
    KeyClick,
    PageSwipe,
    ToggleOn,
    ToggleOff,
    FlappyFlap,
    ScorePoint,
    GameOver,
}

// Quarter-wave sine table (65 entries, 0..=90 deg, scaled to 0..=32767)
const SIN_QTR: [i16; 65] = [
    0, 804, 1608, 2410, 3212, 4011, 4808, 5602,
    6393, 7179, 7962, 8739, 9512, 10278, 11039, 11793,
    12539, 13279, 14010, 14732, 15446, 16151, 16846, 17530,
    18204, 18868, 19519, 20159, 20787, 21403, 22005, 22594,
    23170, 23731, 24279, 24811, 25329, 25832, 26319, 26790,
    27245, 27683, 28105, 28510, 28898, 29268, 29621, 29956,
    30273, 30571, 30852, 31113, 31356, 31580, 31785, 31971,
    32137, 32285, 32412, 32521, 32609, 32678, 32728, 32757,
    32767,
];

/// Fast integer sine lookup. `phase` wraps 0..65536 (full 2*pi cycle).
#[inline]
fn fast_sin(phase: u16) -> i32 {
    let idx = (phase >> 8) as usize; // 0..255
    match idx {
        0..=63 => SIN_QTR[idx] as i32,
        64..=127 => SIN_QTR[128 - idx] as i32,
        128..=191 => -(SIN_QTR[idx - 128] as i32),
        _ => -(SIN_QTR[256 - idx] as i32),
    }
}

/// Append a smooth sine tone (with optional linear pitch sweep and soft attack/decay envelope)
/// as stereo 16-bit LE PCM at `sample_rate` Hz.
fn append_tone(
    buf: &mut [u8],
    pos: &mut usize,
    sample_rate: u32,
    f_start: u32,
    f_end: u32,
    dur_ms: u32,
    peak_amp: i32,
) {
    let n = ((sample_rate * dur_ms) / 1000).max(1) as usize;
    let attack = (n / 8).max(12).min(n / 2);
    let mut phase: u32 = 0;

    for i in 0..n {
        if *pos + 4 > buf.len() {
            break;
        }
        let freq = if f_end >= f_start {
            f_start + ((f_end - f_start) * i as u32) / n as u32
        } else {
            f_start - ((f_start - f_end) * i as u32) / n as u32
        };
        let step = ((freq as u64) << 16) / (sample_rate as u64);
        phase = phase.wrapping_add(step as u32);

        // Smooth attack + quadratic decay envelope (zero click/pop at edges)
        let env = if i < attack {
            (i as i32 * 256) / attack as i32
        } else {
            let rem = (n - 1 - i) as i32;
            let span = (n - attack).max(1) as i32;
            let lin = (rem * 256) / span;
            (lin * lin) >> 8
        };

        let s = fast_sin((phase & 0xFFFF) as u16);
        let sample = ((s * peak_amp) >> 15) * env >> 8;
        let clamped = sample.clamp(-24000, 24000) as i16;
        let b = clamped.to_le_bytes();
        buf[*pos] = b[0];
        buf[*pos + 1] = b[1];
        buf[*pos + 2] = b[0];
        buf[*pos + 3] = b[1];
        *pos += 4;
    }
}

/// Synthesize a subtle sound effect into `buf` (stereo 16-bit LE at 16 kHz). Returns byte length.
pub fn synthesize_sfx(buf: &mut [u8], sfx: SoundEffect) -> usize {
    const SR: u32 = 16000;
    let mut pos = 0usize;
    match sfx {
        SoundEffect::UiTick => {
            append_tone(buf, &mut pos, SR, 1050, 760, 12, 3200);
        }
        SoundEffect::KeyClick => {
            append_tone(buf, &mut pos, SR, 1380, 920, 9, 3000);
        }
        SoundEffect::PageSwipe => {
            append_tone(buf, &mut pos, SR, 620, 460, 14, 2400);
        }
        SoundEffect::ToggleOn => {
            append_tone(buf, &mut pos, SR, 660, 680, 26, 3600);
            append_tone(buf, &mut pos, SR, 990, 1020, 32, 3800);
        }
        SoundEffect::ToggleOff => {
            append_tone(buf, &mut pos, SR, 740, 720, 24, 3400);
            append_tone(buf, &mut pos, SR, 520, 500, 28, 3000);
        }
        SoundEffect::FlappyFlap => {
            append_tone(buf, &mut pos, SR, 420, 780, 24, 3400);
        }
        SoundEffect::ScorePoint => {
            append_tone(buf, &mut pos, SR, 880, 900, 30, 4400);
            append_tone(buf, &mut pos, SR, 1320, 1360, 42, 4600);
        }
        SoundEffect::GameOver => {
            append_tone(buf, &mut pos, SR, 440, 420, 48, 4000);
            append_tone(buf, &mut pos, SR, 349, 330, 48, 3800);
            append_tone(buf, &mut pos, SR, 262, 230, 58, 3600);
        }
    }
    pos
}
