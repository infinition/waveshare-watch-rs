//! Power consumption estimator and runtime budget tracker.
//!
//! Lightweight POD snapshot updated from the main loop without extra I2C polling.
//! Numbers are typical draws at 3.7 V nominal from the ESP32-S3, CO5300, AXP2101,
//! QMI8658, FT3168, and ES8311 datasheets.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisplayState {
    Off,    //  0 mA (AMOLED off + MCU light sleep)
    Aod,    // ~8 mA (minimal HH:MM on black)
    Dim,    // ~25 mA (dimmed interactive)
    Bright, // ~70 mA (full bright)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WifiMode {
    Off,       //  0 mA (radio controller dropped, PHY off)
    PowerSave, // ~20 mA (STA connected, DTIM sleep)
    Active,    // ~90 mA (TX/RX or handshake)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PowerStats {
    pub display: Option<DisplayState>,
    pub wifi: Option<WifiMode>,
    pub ble_on: bool,
    pub imu_on: bool,
    pub audio_on: bool,
    pub sd_on: bool,
    pub cpu_mhz: u16,
    pub brightness: u8,
    pub battery_present: bool,
    pub battery_mv: u16,
    pub battery_pct: u8,
    pub charging: bool,
}

impl PowerStats {
    pub const fn new() -> Self {
        Self {
            display: None,
            wifi: None,
            ble_on: false,
            imu_on: false,
            audio_on: false,
            sd_on: false,
            cpu_mhz: 80,
            brightness: 0xA0,
            battery_present: false,
            battery_mv: 0,
            battery_pct: 0,
            charging: false,
        }
    }

    /// Baseline ESP32-S3 + PSRAM + AXP2101 draw in mA.
    pub fn base_ma(&self) -> u16 {
        if matches!(self.display, Some(DisplayState::Off))
            && matches!(self.wifi, None | Some(WifiMode::Off))
            && !self.ble_on
            && !self.audio_on
        {
            return 2; // Hardware light sleep
        }
        match self.cpu_mhz {
            240 => 55,
            160 => 38,
            80 => 22,
            40 => 14,
            _ => 22,
        }
    }

    pub fn display_ma(&self) -> u16 {
        match self.display {
            None | Some(DisplayState::Off) => 0,
            Some(DisplayState::Aod) => 8,
            Some(DisplayState::Dim) => 25,
            Some(DisplayState::Bright) => 5 + (self.brightness as u16 * 75 / 255),
        }
    }

    pub fn wifi_ma(&self) -> u16 {
        match self.wifi {
            None | Some(WifiMode::Off) => 0,
            Some(WifiMode::PowerSave) => 20,
            Some(WifiMode::Active) => 90,
        }
    }

    pub fn ble_ma(&self) -> u16 {
        if self.ble_on { 15 } else { 0 }
    }

    pub fn imu_ma(&self) -> u16 {
        if self.imu_on { 2 } else { 0 }
    }

    pub fn audio_ma(&self) -> u16 {
        if self.audio_on { 25 } else { 0 }
    }

    pub fn sd_ma(&self) -> u16 {
        if self.sd_on { 20 } else { 0 }
    }

    pub fn total_ma(&self) -> u16 {
        self.base_ma()
            + self.display_ma()
            + self.wifi_ma()
            + self.ble_ma()
            + self.imu_ma()
            + self.audio_ma()
            + self.sd_ma()
    }

    pub fn full_runtime_hours(&self, capacity_mah: u16) -> u16 {
        let load = self.total_ma().max(1);
        ((capacity_mah as u32 / load as u32) as u16).min(999)
    }

    pub fn estimated_hours(&self, capacity_mah: u16) -> u16 {
        if !self.battery_present {
            return 999;
        }
        let load = self.total_ma().max(1);
        let usable = (capacity_mah as u32) * (self.battery_pct as u32) / 100;
        ((usable / load as u32) as u16).min(999)
    }
}
