// AXP2101 Power Management driver for Waveshare ESP32-S3-Touch-AMOLED-2.06
// Configures rails, battery detection, E-Gauge fuel gauge, TS pin bypass, and ADC.

use embedded_hal::i2c::I2c;

const AXP2101_ADDR: u8 = 0x34;

// Key AXP2101 registers (X-Powers AXP2101 datasheet)
const REG_STATUS1: u8 = 0x00;
const REG_STATUS2: u8 = 0x01;
const REG_IC_TYPE: u8 = 0x03;
const REG_CHG_GAUGE_WDT_CTRL: u8 = 0x18; // bit 3: gauge en, bit 2: btn bat chg, bit 1: cell chg
const REG_ADC_ENABLE: u8 = 0x30;         // bit 0: VBAT, 1: TS, 2: VBUS, 3: VSYS, 4: die temp
const REG_VBAT_H: u8 = 0x34;
const REG_VBAT_L: u8 = 0x35;
const REG_VBUS_H: u8 = 0x38;
const REG_VBUS_L: u8 = 0x39;
const REG_VSYS_H: u8 = 0x3A;
const REG_VSYS_L: u8 = 0x3B;
const REG_IRQ_ENABLE0: u8 = 0x40;
const REG_IRQ_ENABLE1: u8 = 0x41;
const REG_IRQ_ENABLE2: u8 = 0x42;
const REG_IRQ_STATUS0: u8 = 0x48;
const REG_IRQ_STATUS1: u8 = 0x49;
const REG_IRQ_STATUS2: u8 = 0x4A;
const REG_TS_PIN_CTRL: u8 = 0x50;        // bit 4 = 1 disables TS pin NTC check
const REG_ICC_CHG_SET: u8 = 0x62;        // Constant current charge limit
const REG_CV_CHG_VOL_SET: u8 = 0x64;     // Constant voltage charge target (0x03 = 4.2V)
const REG_BAT_DET_CTRL: u8 = 0x68;       // bit 0 = 1 enables battery presence detection
const REG_DC_ONOFF: u8 = 0x80;           // DCDC1-5 on/off control
const REG_DC_VOL0: u8 = 0x82;            // DCDC1 voltage setting
const REG_LDO_ONOFF0: u8 = 0x90;         // ALDO1-4, BLDO1-2, CPUSLDO, DLDO1 on/off
const REG_LDO_ONOFF1: u8 = 0x91;         // DLDO2 on/off
const REG_LDO_VOL0: u8 = 0x92;           // ALDO1 voltage setting
const REG_BAT_PERCENT: u8 = 0xA4;        // E-Gauge state of charge (0-100%)

#[derive(Clone, Copy, Debug, Default)]
pub struct BatteryReading {
    pub present: bool,
    pub percent: u8,
    pub voltage_mv: u16,
    pub vbus_present: bool,
    pub charging: bool,
}

pub struct Axp2101Power<I> {
    i2c: I,
}

impl<I: I2c> Axp2101Power<I> {
    pub fn new(i2c: I) -> Self {
        Self { i2c }
    }

    fn read_reg(&mut self, reg: u8) -> Result<u8, I::Error> {
        let mut buf = [0u8];
        self.i2c.write_read(AXP2101_ADDR, &[reg], &mut buf)?;
        Ok(buf[0])
    }

    fn write_reg(&mut self, reg: u8, val: u8) -> Result<(), I::Error> {
        self.i2c.write(AXP2101_ADDR, &[reg, val])
    }

    fn set_bit(&mut self, reg: u8, bit: u8) -> Result<(), I::Error> {
        let val = self.read_reg(reg)?;
        self.write_reg(reg, val | (1 << bit))
    }

    /// Initialize AXP2101: power rails, battery detection, fuel gauge, charger, ADC.
    pub fn init(&mut self) -> Result<(), I::Error> {
        // DC1 = 3300 mV (main 3.3V system rail): (3300 - 1500) / 100 = 18
        self.write_reg(REG_DC_VOL0, 18)?;
        let dc_ctrl = self.read_reg(REG_DC_ONOFF)?;
        self.write_reg(REG_DC_ONOFF, dc_ctrl | 0x01)?;

        // ALDO1 = 3300 mV (display / peripheral rail): (3300 - 500) / 100 = 28
        self.write_reg(REG_LDO_VOL0, 28)?;
        let ldo_ctrl = self.read_reg(REG_LDO_ONOFF0)?;
        self.write_reg(REG_LDO_ONOFF0, ldo_ctrl | 0x01)?;

        // Disable TS pin NTC monitoring so 2-wire LiPo batteries charge and detect cleanly.
        let ts_ctrl = (self.read_reg(REG_TS_PIN_CTRL)? & 0xF0) | 0x10;
        self.write_reg(REG_TS_PIN_CTRL, ts_ctrl)?;

        // Enable battery presence detection.
        self.set_bit(REG_BAT_DET_CTRL, 0)?;

        // Enable Fuel Gauge (bit 3), RTC backup battery charge (bit 2), and cell battery charge (bit 1).
        let cg = self.read_reg(REG_CHG_GAUGE_WDT_CTRL)?;
        self.write_reg(REG_CHG_GAUGE_WDT_CTRL, cg | 0x0E)?;

        // Safe LiPo charging profile: 300 mA constant current (code 9), 4.2 V target (code 3).
        let icc = (self.read_reg(REG_ICC_CHG_SET)? & 0xE0) | 0x09;
        self.write_reg(REG_ICC_CHG_SET, icc)?;
        let cv = (self.read_reg(REG_CV_CHG_VOL_SET)? & 0xF8) | 0x03;
        self.write_reg(REG_CV_CHG_VOL_SET, cv)?;

        // Disable and clear all IRQs.
        self.write_reg(REG_IRQ_ENABLE0, 0x00)?;
        self.write_reg(REG_IRQ_ENABLE1, 0x00)?;
        self.write_reg(REG_IRQ_ENABLE2, 0x00)?;
        self.write_reg(REG_IRQ_STATUS0, 0xFF)?;
        self.write_reg(REG_IRQ_STATUS1, 0xFF)?;
        self.write_reg(REG_IRQ_STATUS2, 0xFF)?;

        // Enable VBAT, VBUS, VSYS ADCs only (TS and die temp off to save power).
        self.write_reg(REG_ADC_ENABLE, 0b0000_1101)?;

        Ok(())
    }

    /// Read current DCDC and LDO enable masks for power diagnostics.
    pub fn read_rail_masks(&mut self) -> Result<(u8, u8, u8), I::Error> {
        Ok((
            self.read_reg(REG_DC_ONOFF)?,
            self.read_reg(REG_LDO_ONOFF0)?,
            self.read_reg(REG_LDO_ONOFF1)?,
        ))
    }

    /// Check if a LiPo battery is physically connected (STATUS1 bit 3).
    pub fn is_battery_present(&mut self) -> Result<bool, I::Error> {
        let status1 = self.read_reg(REG_STATUS1)?;
        Ok((status1 & 0x08) != 0)
    }

    /// Check if VBUS (USB 5V) is connected (STATUS1 bit 5).
    pub fn is_vbus_in(&mut self) -> Result<bool, I::Error> {
        let status1 = self.read_reg(REG_STATUS1)?;
        Ok((status1 & 0x20) != 0)
    }

    /// Check if battery is actively charging (STATUS2 bits [6:5] == 0b01).
    pub fn is_charging(&mut self) -> Result<bool, I::Error> {
        let status2 = self.read_reg(REG_STATUS2)?;
        Ok(((status2 >> 5) & 0x03) == 0x01)
    }

    /// Read battery voltage in millivolts (13-bit ADC, 1 mV per LSB).
    pub fn get_battery_voltage(&mut self) -> Result<u16, I::Error> {
        let mut buf = [0u8; 2];
        self.i2c.write_read(AXP2101_ADDR, &[REG_VBAT_H], &mut buf)?;
        Ok((((buf[0] as u16) & 0x1F) << 8) | (buf[1] as u16))
    }

    /// Read VBUS voltage in millivolts (14-bit ADC, 1 mV per LSB).
    pub fn get_vbus_voltage(&mut self) -> Result<u16, I::Error> {
        let mut buf = [0u8; 2];
        self.i2c.write_read(AXP2101_ADDR, &[REG_VBUS_H], &mut buf)?;
        Ok((((buf[0] as u16) & 0x3F) << 8) | (buf[1] as u16))
    }

    /// Read system voltage in millivolts (14-bit ADC, 1 mV per LSB).
    pub fn get_system_voltage(&mut self) -> Result<u16, I::Error> {
        let mut buf = [0u8; 2];
        self.i2c.write_read(AXP2101_ADDR, &[REG_VSYS_H], &mut buf)?;
        Ok((((buf[0] as u16) & 0x3F) << 8) | (buf[1] as u16))
    }

    /// Read raw E-Gauge battery percentage register (0-100).
    pub fn get_raw_battery_percent(&mut self) -> Result<u8, I::Error> {
        self.read_reg(REG_BAT_PERCENT)
    }

    /// Read full battery state with voltage fallback if E-Gauge is uncalibrated.
    pub fn read_battery(&mut self) -> Result<BatteryReading, I::Error> {
        let status1 = self.read_reg(REG_STATUS1)?;
        let status2 = self.read_reg(REG_STATUS2)?;
        let vbus_present = (status1 & 0x20) != 0;
        let present = (status1 & 0x08) != 0;
        let charging = present && (((status2 >> 5) & 0x03) == 0x01);

        if !present {
            return Ok(BatteryReading {
                present: false,
                percent: 0,
                voltage_mv: 0,
                vbus_present,
                charging: false,
            });
        }

        let voltage_mv = self.get_battery_voltage()?;
        let gauge_pct = self.get_raw_battery_percent()?;

        // Use E-Gauge when valid (1..=100). If it reports 0 or >100 while VBAT
        // shows a real cell voltage (>= 3200 mV), fall back to a LiPo OCV curve.
        let percent = if gauge_pct >= 1 && gauge_pct <= 100 {
            gauge_pct
        } else if voltage_mv >= 3200 {
            lipo_mv_to_percent(voltage_mv)
        } else {
            0
        };

        Ok(BatteryReading {
            present: true,
            percent,
            voltage_mv,
            vbus_present,
            charging,
        })
    }

    /// Read battery percentage (0-100), returning 0 if no battery is attached.
    pub fn get_battery_percent(&mut self) -> Result<u8, I::Error> {
        Ok(self.read_battery()?.percent)
    }

    /// Read chip ID to verify communication (expected 0x47).
    pub fn read_chip_id(&mut self) -> Result<u8, I::Error> {
        self.read_reg(REG_IC_TYPE)
    }

    /// Disable unused ADC channels (TS pin + die temp) while keeping VBAT/VBUS/VSYS.
    pub fn trim_adc_channels(&mut self) -> Result<(), I::Error> {
        self.write_reg(REG_ADC_ENABLE, 0b0000_1101)
    }
}

/// Piecewise-linear LiPo single-cell voltage to State-of-Charge fallback curve.
fn lipo_mv_to_percent(mv: u16) -> u8 {
    const TABLE: [(u16, u8); 11] = [
        (3300, 0),
        (3500, 5),
        (3620, 15),
        (3700, 25),
        (3760, 40),
        (3820, 55),
        (3880, 70),
        (3960, 80),
        (4050, 90),
        (4130, 96),
        (4180, 100),
    ];
    if mv <= TABLE[0].0 {
        return 0;
    }
    if mv >= TABLE[TABLE.len() - 1].0 {
        return 100;
    }
    for i in 0..(TABLE.len() - 1) {
        let (v0, p0) = TABLE[i];
        let (v1, p1) = TABLE[i + 1];
        if mv >= v0 && mv <= v1 {
            let num = (mv - v0) as u32 * (p1 - p0) as u32;
            let den = (v1 - v0) as u32;
            return p0 + (num / den) as u8;
        }
    }
    100
}
