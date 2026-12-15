// QMI8658 6-axis IMU driver (Accelerometer + Gyroscope + Temperature)
// Uses single-burst I2C reads and supports accel-only low-power mode.

use embedded_hal::i2c::I2c;

const QMI8658_ADDR: u8 = 0x6B;

// Registers
const REG_WHO_AM_I: u8 = 0x00;
const REG_CTRL1: u8 = 0x02;  // Serial interface and sensor enable
const REG_CTRL2: u8 = 0x03;  // Accelerometer settings
const REG_CTRL3: u8 = 0x04;  // Gyroscope settings
const REG_CTRL5: u8 = 0x06;  // Low-pass filter
const REG_CTRL7: u8 = 0x08;  // Enable sensors
const REG_TEMP_L: u8 = 0x33; // Temperature (2B), Accel (6B), Gyro (6B) contiguous
const REG_AX_L: u8 = 0x35;
const REG_GX_L: u8 = 0x3B;

const QMI8658_WHO_AM_I: u8 = 0x05;

#[derive(Debug, Clone, Copy, Default)]
pub struct AccelData {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct GyroData {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ImuSample {
    pub accel: AccelData,
    pub gyro: GyroData,
    pub temp_c: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImuPowerMode {
    Off,
    AccelOnly,
    Full,
}

pub struct Qmi8658Imu<I> {
    i2c: I,
    accel_scale: f32,
    gyro_scale: f32,
    mode: ImuPowerMode,
}

impl<I: I2c> Qmi8658Imu<I> {
    pub fn new(i2c: I) -> Self {
        Self {
            i2c,
            accel_scale: 8.0 / 32768.0,
            gyro_scale: 512.0 / 32768.0,
            mode: ImuPowerMode::Off,
        }
    }

    fn read_reg(&mut self, reg: u8) -> Result<u8, I::Error> {
        let mut buf = [0u8];
        self.i2c.write_read(QMI8658_ADDR, &[reg], &mut buf)?;
        Ok(buf[0])
    }

    fn write_reg(&mut self, reg: u8, val: u8) -> Result<(), I::Error> {
        self.i2c.write(QMI8658_ADDR, &[reg, val])
    }

    fn read_regs(&mut self, reg: u8, buf: &mut [u8]) -> Result<(), I::Error> {
        self.i2c.write_read(QMI8658_ADDR, &[reg], buf)
    }

    /// Initialize the IMU and leave it powered down until requested.
    pub fn init(&mut self) -> Result<bool, I::Error> {
        let id = self.read_reg(REG_WHO_AM_I)?;
        if id != QMI8658_WHO_AM_I {
            return Ok(false);
        }

        // Soft reset
        self.write_reg(REG_CTRL1, 0x40)?;
        // Address auto-increment enabled
        self.write_reg(REG_CTRL1, 0x60)?;

        // CTRL2: Accel ODR=119Hz, FS=+/-8g
        self.write_reg(REG_CTRL2, 0x25)?;
        self.accel_scale = 8.0 / 32768.0;

        // CTRL3: Gyro ODR=119Hz, FS=+/-512dps
        self.write_reg(REG_CTRL3, 0x35)?;
        self.gyro_scale = 512.0 / 32768.0;

        // CTRL5: Low-pass filter enabled for accel and gyro
        self.write_reg(REG_CTRL5, 0x11)?;

        // Start powered down
        self.write_reg(REG_CTRL7, 0x00)?;
        self.mode = ImuPowerMode::Off;

        Ok(true)
    }

    pub fn mode(&self) -> ImuPowerMode {
        self.mode
    }

    pub fn set_mode(&mut self, mode: ImuPowerMode) -> Result<(), I::Error> {
        if self.mode == mode {
            return Ok(());
        }
        let val = match mode {
            ImuPowerMode::Off => 0x00,
            ImuPowerMode::AccelOnly => 0x01,
            ImuPowerMode::Full => 0x03,
        };
        self.write_reg(REG_CTRL7, val)?;
        self.mode = mode;
        Ok(())
    }

    pub fn power_down(&mut self) -> Result<(), I::Error> {
        self.set_mode(ImuPowerMode::Off)
    }

    pub fn power_up(&mut self) -> Result<(), I::Error> {
        self.set_mode(ImuPowerMode::Full)
    }

    /// Read temperature + accel + gyro in a single 14-byte I2C burst.
    pub fn read_all(&mut self) -> Result<ImuSample, I::Error> {
        let mut buf = [0u8; 14];
        self.read_regs(REG_TEMP_L, &mut buf)?;

        let temp_raw = i16::from_le_bytes([buf[0], buf[1]]);
        let ax = i16::from_le_bytes([buf[2], buf[3]]) as f32 * self.accel_scale;
        let ay = i16::from_le_bytes([buf[4], buf[5]]) as f32 * self.accel_scale;
        let az = i16::from_le_bytes([buf[6], buf[7]]) as f32 * self.accel_scale;
        let gx = i16::from_le_bytes([buf[8], buf[9]]) as f32 * self.gyro_scale;
        let gy = i16::from_le_bytes([buf[10], buf[11]]) as f32 * self.gyro_scale;
        let gz = i16::from_le_bytes([buf[12], buf[13]]) as f32 * self.gyro_scale;

        Ok(ImuSample {
            accel: AccelData { x: ax, y: ay, z: az },
            gyro: GyroData { x: gx, y: gy, z: gz },
            temp_c: temp_raw as f32 / 256.0,
        })
    }

    /// Read accelerometer data only (6-byte burst).
    pub fn read_accel(&mut self) -> Result<AccelData, I::Error> {
        let mut buf = [0u8; 6];
        self.read_regs(REG_AX_L, &mut buf)?;

        Ok(AccelData {
            x: i16::from_le_bytes([buf[0], buf[1]]) as f32 * self.accel_scale,
            y: i16::from_le_bytes([buf[2], buf[3]]) as f32 * self.accel_scale,
            z: i16::from_le_bytes([buf[4], buf[5]]) as f32 * self.accel_scale,
        })
    }

    /// Read gyroscope data only (6-byte burst).
    pub fn read_gyro(&mut self) -> Result<GyroData, I::Error> {
        let mut buf = [0u8; 6];
        self.read_regs(REG_GX_L, &mut buf)?;

        Ok(GyroData {
            x: i16::from_le_bytes([buf[0], buf[1]]) as f32 * self.gyro_scale,
            y: i16::from_le_bytes([buf[2], buf[3]]) as f32 * self.gyro_scale,
            z: i16::from_le_bytes([buf[4], buf[5]]) as f32 * self.gyro_scale,
        })
    }

    /// Read chip temperature in C.
    pub fn read_temperature(&mut self) -> Result<f32, I::Error> {
        let mut buf = [0u8; 2];
        self.read_regs(REG_TEMP_L, &mut buf)?;
        let raw = i16::from_le_bytes([buf[0], buf[1]]);
        Ok(raw as f32 / 256.0)
    }

    pub fn read_chip_id(&mut self) -> Result<u8, I::Error> {
        self.read_reg(REG_WHO_AM_I)
    }
}
