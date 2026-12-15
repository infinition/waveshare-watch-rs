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

/// Fill a buffer with a smooth square wave beep (stereo 16-bit LE).
pub fn fill_beep_buffer(buf: &mut [u8], freq_hz: u32, sample_rate: u32, duration_ms: u32) -> usize {
    let total_samples = (sample_rate * duration_ms / 1000) as usize;
    let period = if freq_hz > 0 { sample_rate / freq_hz } else { 1 };
    let half = period / 2;
    let amplitude: i16 = 8000;
    let mut pos = 0;
    for i in 0..total_samples {
        if pos + 4 > buf.len() {
            break;
        }
        let phase = (i as u32) % period;
        let sample = if phase < half { amplitude } else { -amplitude };
        let bytes = sample.to_le_bytes();
        buf[pos] = bytes[0];
        buf[pos + 1] = bytes[1];
        buf[pos + 2] = bytes[0];
        buf[pos + 3] = bytes[1];
        pos += 4;
    }
    pos
}
