#![no_std]
#![no_main]

extern crate alloc;

mod apps;
mod board;
mod drivers;
mod peripherals;
mod ui;

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

use embassy_executor::Spawner;
use embassy_futures::select::{select, select4, Either, Either4};
use embassy_time::{with_timeout, Duration, Instant, Timer};
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::RgbColor;
use embedded_hal_bus::i2c::RefCellDevice;
use embedded_hal_bus::spi::ExclusiveDevice;
use esp_alloc as _;
use esp_backtrace as _;
use esp_hal::delay::Delay;
use esp_hal::dma::{DmaRxBuf, DmaTxBuf};
use esp_hal::dma_buffers;
use esp_hal::gpio::{Input, InputConfig, Level, Output, OutputConfig, Pull, WakeEvent};
use esp_hal::i2c::master::{Config as I2cConfig, I2c};
use esp_hal::rtc_cntl::sleep::{GpioWakeupSource, TimerWakeupSource};
use esp_hal::rtc_cntl::Rtc;
use esp_hal::spi::master::{Config as SpiConfig, Spi};
use esp_hal::spi::Mode as SpiMode;
use esp_hal::time::Rate;
use esp_hal::timer::timg::TimerGroup;
use esp_println::println;

esp_bootloader_esp_idf::esp_app_desc!();

use crate::apps::flappy::FlappyGame;
use crate::apps::game2048::Game2048;
use crate::apps::maze::MazeGame;
use crate::apps::mp3player::{Mp3Action, Mp3Player, PlayerState};
use crate::apps::settings::{SettingsAction, SettingsApp};
use crate::apps::smarthome::SmartHomeApp;
use crate::apps::snake::SnakeGame;
use crate::apps::tetris::TetrisGame;
use crate::apps::{App, AppInput, AppResult, AppState};
use crate::drivers::co5300::Co5300Display;
use crate::drivers::framebuffer::Framebuffer;
use crate::drivers::qspi_bus::QspiBus;
use crate::peripherals::audio::Es8311;
use crate::peripherals::cpu_clock;
use crate::peripherals::imu::{ImuPowerMode, Qmi8658Imu};
use crate::peripherals::mp3_engine::{AudioHardware, Mp3DecoderSession, StreamBreak};
use crate::peripherals::power::Axp2101Power;
use crate::peripherals::power_stats::{DisplayState, PowerStats, WifiMode};
use crate::peripherals::radio_manager::{radio_task, RadioCmd, RadioEvt, RADIO_CMD, RADIO_EVT};
use crate::peripherals::rtc::{DateTime, Pcf85063aRtc};
use crate::peripherals::sdcard::SdStorage;
use crate::peripherals::touch::{Ft3168Touch, SwipeDirection, TouchPoint};
use crate::peripherals::wifi::WifiState;
use crate::ui::launcher::Launcher;
use crate::ui::pages::{self, Page};
use crate::ui::power_page;
use crate::ui::watchface::WatchFace;

fn parse_default_tz_hours() -> i8 {
    if let Some(s) = option_env!("TZ_OFFSET_HOURS") {
        let b = s.as_bytes();
        if !b.is_empty() {
            let (neg, start) = match b[0] {
                b'-' => (true, 1),
                b'+' => (false, 1),
                _ => (false, 0),
            };
            let mut val: i8 = 0;
            let mut ok = false;
            for &c in &b[start..] {
                if c.is_ascii_digit() {
                    val = val.saturating_mul(10).saturating_add((c - b'0') as i8);
                    ok = true;
                }
            }
            if ok {
                let signed = if neg { -val } else { val };
                return signed.clamp(-12, 14);
            }
        }
    }
    1 // Default UTC+1 (CET); adjustable live in Settings
}

fn update_power_stats(
    stats: &mut PowerStats,
    cpu_mhz: u16,
    screen_state: u8,
    imu_on: bool,
    wifi_state: WifiState,
    ble_on: bool,
    audio_on: bool,
    sd_on: bool,
    brightness: u8,
    batt_present: bool,
    batt_mv: u16,
    batt_pct: u8,
    charging: bool,
) {
    stats.cpu_mhz = cpu_mhz;
    stats.display = Some(match screen_state {
        0 => DisplayState::Off,
        1 => DisplayState::Aod,
        2 => DisplayState::Dim,
        _ => DisplayState::Bright,
    });
    stats.wifi = Some(match wifi_state {
        WifiState::Disconnected | WifiState::Error => WifiMode::Off,
        WifiState::Connecting => WifiMode::Active,
        WifiState::Connected => WifiMode::PowerSave,
    });
    stats.ble_on = ble_on;
    stats.imu_on = imu_on;
    stats.audio_on = audio_on;
    stats.sd_on = sd_on;
    stats.brightness = brightness;
    stats.battery_present = batt_present;
    stats.battery_mv = batt_mv;
    stats.battery_pct = batt_pct;
    stats.charging = charging;
}

#[esp_rtos::main]
async fn main(spawner: Spawner) {
    // 128 KB internal SRAM heap (leaves ~48 KB CPU0 stack for nanomp3's 16 KB frame scratch) + 8 MB PSRAM heap.
    esp_alloc::heap_allocator!(size: 128 * 1024);

    // Boot at 80 MHz for low baseline power; DVFS boosts automatically to 240 MHz for games/MP3.
    let peripherals = esp_hal::init(
        esp_hal::Config::default().with_cpu_clock(esp_hal::clock::CpuClock::_80MHz),
    );
    esp_alloc::psram_allocator!(peripherals.PSRAM, esp_hal::psram);

    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0);

    esp_println::logger::init_logger_from_env();
    println!("=== Waveshare Watch RS v0.5 (Embassy, Lazy Radio, Light Sleep) ===");

    let delay = Delay::new();
    let mut esp_rtc = Rtc::new(peripherals.LPWR);

    // === Shared I2C Bus (400 kHz) ===
    let i2c = I2c::new(
        peripherals.I2C0,
        I2cConfig::default().with_frequency(Rate::from_khz(400)),
    )
    .expect("I2C init failed")
    .with_sda(peripherals.GPIO15)
    .with_scl(peripherals.GPIO14);
    let i2c_ref = RefCell::new(i2c);

    // === AXP2101 Power Management ===
    let mut power = Axp2101Power::new(RefCellDevice::new(&i2c_ref));
    let _ = power.init();
    let _ = power.trim_adc_channels();
    if let Ok(id) = power.read_chip_id() {
        let rails = power.read_rail_masks().unwrap_or((0, 0, 0));
        println!(
            "[POWER] AXP2101 ID=0x{:02X} DC=0x{:02X} LDO0=0x{:02X} LDO1=0x{:02X}",
            id, rails.0, rails.1, rails.2
        );
    }

    // === QSPI Display (80 MHz, 16 KB TX DMA, 64 B RX) ===
    let spi_config = SpiConfig::default()
        .with_frequency(Rate::from_mhz(80))
        .with_mode(SpiMode::_0);
    let (rx_buf, rx_desc, tx_buf, tx_desc) = dma_buffers!(64, 16384);
    let dma_rx = DmaRxBuf::new(rx_desc, rx_buf).unwrap();
    let dma_tx = DmaTxBuf::new(tx_desc, tx_buf).unwrap();
    let spi = Spi::new(peripherals.SPI2, spi_config)
        .expect("SPI2 init failed")
        .with_sck(peripherals.GPIO11)
        .with_sio0(peripherals.GPIO4)
        .with_sio1(peripherals.GPIO5)
        .with_sio2(peripherals.GPIO6)
        .with_sio3(peripherals.GPIO7)
        .with_dma(peripherals.DMA_CH0)
        .with_buffers(dma_rx, dma_tx);
    let cs = Output::new(peripherals.GPIO12, Level::High, OutputConfig::default());
    let reset = Output::new(peripherals.GPIO8, Level::High, OutputConfig::default());
    let mut display = Co5300Display::new(QspiBus::new(spi, cs), reset);
    display.init();
    // Enable CO5300 Tearing Effect VBlank output on GPIO13
    display.bus_mut().write_c8d8(0x35, 0x00);
    let mut te_pin = Input::new(peripherals.GPIO13, InputConfig::default());
    println!("[DISPLAY] CO5300 410x502 QSPI 80MHz 16KB DMA + Async TE OK");

    // === PSRAM Framebuffer (Big-Endian RGB565, zero byte-swap on flush) ===
    let mut fb = Framebuffer::new();
    fb.clear_color(Rgb565::BLACK);
    fb.flush(&mut display);

    // === Capacitive Touch (FT3168, 5-byte I2C burst + GPIO38 INT) ===
    let mut touch_rst = Output::new(peripherals.GPIO9, Level::High, OutputConfig::default());
    let mut touch_int = Input::new(
        peripherals.GPIO38,
        InputConfig::default().with_pull(Pull::Up),
    );
    touch_rst.set_low();
    delay.delay_millis(10);
    touch_rst.set_high();
    delay.delay_millis(50);
    let mut touch = Ft3168Touch::new(RefCellDevice::new(&i2c_ref));
    let _ = touch.init();
    println!("[TOUCH] FT3168 OK");

    // === Hardware RTC (PCF85063A) ===
    let mut rtc = Pcf85063aRtc::new(RefCellDevice::new(&i2c_ref));
    let _ = rtc.init();
    println!("[RTC] PCF85063A OK");

    // === IMU (QMI8658, starts powered down) ===
    let mut imu = Qmi8658Imu::new(RefCellDevice::new(&i2c_ref));
    let _ = imu.init();
    println!("[IMU] QMI8658 OK (powered down)");

    // === SD Card (SPI3: init at 400 kHz per SD spec, then switch to 12 MHz) ===
    let sd_spi_init_cfg = SpiConfig::default()
        .with_frequency(Rate::from_khz(400))
        .with_mode(SpiMode::_0);
    let sd_spi = Spi::new(peripherals.SPI3, sd_spi_init_cfg)
        .expect("SPI3 init failed")
        .with_sck(peripherals.GPIO2)
        .with_mosi(peripherals.GPIO1)
        .with_miso(peripherals.GPIO3);
    let sd_cs = Output::new(peripherals.GPIO17, Level::High, OutputConfig::default());
    let sd_spi_dev = ExclusiveDevice::new_no_delay(sd_spi, sd_cs).unwrap();
    let sd_card = embedded_sdmmc::SdCard::new(sd_spi_dev, delay);
    // Probe card at 400 kHz first (required by SDHC/SDXC SPI spec)
    let mut sd_storage = match sd_card.num_bytes() {
        Ok(bytes) => {
            println!("[SD] Card detected at 400kHz: {} MB", bytes / 1024 / 1024);
            // Bump SPI3 to 4 MHz (reliable on long PCB traces, >12x faster than 320 kbps MP3)
            sd_card.spi(|dev| {
                let fast_cfg = SpiConfig::default()
                    .with_frequency(Rate::from_mhz(4))
                    .with_mode(SpiMode::_0);
                let _ = dev.bus_mut().apply_config(&fast_cfg);
            });
            match SdStorage::mount(sd_card) {
                Ok(sd) => Some(sd),
                Err(reason) => {
                    println!("[SD] Mount error: {:?}", reason);
                    None
                }
            }
        }
        Err(e) => {
            println!("[SD] Card init failed at 400kHz: {:?}", e);
            None
        }
    };
    let (sd_mb, mp3_count) = match &sd_storage {
        Some(sd) => {
            println!("[SD] Mounted {} MB, {} MP3 file(s)", sd.card_mb(), sd.track_count());
            for t in sd.tracks() {
                println!("[SD]   {} ({} KB)", t.display_name, t.size_bytes / 1024);
            }
            (sd.card_mb(), sd.track_count())
        }
        None => (0, 0),
    };

    // === Audio Codec (ES8311) + On-Demand I2S Hardware (0 mA MCLK when idle) ===
    let pa_en = Output::new(peripherals.GPIO46, Level::Low, OutputConfig::default());
    let mut audio_codec = Es8311::new(RefCellDevice::new(&i2c_ref));
    let _ = audio_codec.init();
    let _ = audio_codec.shutdown();
    let mut audio_hw = AudioHardware::new(
        peripherals.I2S0,
        peripherals.DMA_CH1,
        peripherals.GPIO16,
        peripherals.GPIO41,
        peripherals.GPIO45,
        peripherals.GPIO40,
        pa_en,
    );
    let mut mp3_session = Mp3DecoderSession::new();
    println!("[AUDIO] ES8311 shutdown, I2S MCLK gated off");

    // === Spawn Lazy Radio Manager (WiFi + BLE stay completely powered down until requested) ===
    spawner
        .spawn(radio_task(peripherals.WIFI, peripherals.BT))
        .expect("Failed to spawn radio_task");

    // === Hardware Buttons ===
    let mut boot_button = Input::new(
        peripherals.GPIO0,
        InputConfig::default().with_pull(Pull::Up),
    );
    let mut pwr_button = Input::new(
        peripherals.GPIO10,
        InputConfig::default().with_pull(Pull::Down),
    );

    // === UI and App State ===
    let default_tz = parse_default_tz_hours();
    let mut watchface = WatchFace::new();
    let mut current_page = Page::Clock;
    let mut power_stats = PowerStats::new();
    let mut app_state = AppState::Watchface;

    let mut snake_game = SnakeGame::new();
    let mut game_2048 = Game2048::new();
    let mut tetris_game = TetrisGame::new();
    let mut flappy_game = FlappyGame::new();
    let mut maze_game = MazeGame::new();
    let mut launcher = Launcher::new();
    let mut settings_app = SettingsApp::new(default_tz);
    let mut mp3_player = Mp3Player::new();
    let mut smarthome_app = SmartHomeApp::new();

    if let Some(sd) = &sd_storage {
        mp3_player.sd_status = if sd.track_count() > 0 {
            "SD ready (/mp3 or /)"
        } else {
            "SD mounted (no .mp3)"
        };
        mp3_player.set_track_count(sd.track_count());
        if let Some(name) = sd.track_name(0) {
            mp3_player.set_track_name(name);
        }
    }

    let mut user_cpu_mhz: u16 = 80;
    let mut active_cpu_mhz: u16 = 80;
    watchface.cpu_mhz = user_cpu_mhz;

    let mut last_touch_x: u16 = 0;
    let mut last_touch_y: u16 = 0;
    let mut accel = (0.0f32, 0.0f32, 0.0f32);
    let mut gyro_data = (0i16, 0i16, 0i16);
    let mut imu_temp: i16 = 250;

    let mut batt_present = false;
    let mut batt_pct: u8 = 0;
    let mut batt_mv: u16 = 0;
    let mut charging = false;

    let mut wifi_state = WifiState::Disconnected;
    let mut ble_on = false;
    let mut radio_idle = true;

    let mut page_dirty = true;
    let mut swiping = false;
    let mut swipe_dir: i32 = 0;
    let mut swipe_start_x: i32 = 0;
    let mut swipe_last_offset: usize = 0;
    let mut flappy_tap_latched = false;
    let mut last_interaction = Instant::now();
    // 3=bright, 2=dim, 1=AOD, 0=off (hardware light sleep)
    let mut screen_state: u8 = 3;
    let mut aod_last_minute: u8 = 99;
    let mut was_touching = false;
    let mut was_pwr_pressed = false;
    let mut last_wifi_toggle = Instant::now();

    let pixel_count = board::LCD_WIDTH as usize * board::LCD_HEIGHT as usize;
    let mut snap_current: Vec<u16> = vec![0u16; pixel_count];
    let mut snap_target: Vec<u16> = vec![0u16; pixel_count];

    // Initial battery and RTC reading
    if let Ok(b) = power.read_battery() {
        batt_present = b.present;
        batt_pct = b.percent;
        batt_mv = b.voltage_mv;
        charging = b.charging;
        println!(
            "[BATT] present={} pct={}% vbat={}mV vbus={} chg={}",
            b.present, b.percent, b.voltage_mv, b.vbus_present, b.charging
        );
        watchface.update_battery(batt_present, batt_pct, batt_mv, charging);
    }
    if let Ok(dt) = rtc.get_time() {
        println!(
            "[RTC] {:02}:{:02}:{:02} {:02}/{:02}/20{:02}",
            dt.hours, dt.minutes, dt.seconds, dt.day, dt.month, dt.year
        );
        watchface.update_time(dt.hours, dt.minutes, dt.seconds);
        watchface.update_date(dt.day, dt.month, dt.year);
    }
    watchface.force_redraw();
    let _ = watchface.render(&mut fb);
    fb.flush(&mut display);

    let mut next_rtc = Instant::now();
    let mut next_battery = Instant::now() + Duration::from_secs(60);
    let mut next_power_page = Instant::now();
    let mut last_frame = Instant::now();

    println!("=== Ready (80MHz idle, Radio OFF, Light Sleep armed) ===");

    loop {
        // === 1. Drain events from lazy Radio Manager ===
        while let Ok(evt) = RADIO_EVT.try_receive() {
            match evt {
                RadioEvt::WifiState(st) => {
                    wifi_state = st;
                    let connected = st == WifiState::Connected;
                    watchface.wifi_connected = connected;
                    settings_app.set_wifi_state(st);
                    watchface.force_redraw();
                    page_dirty = true;
                }
                RadioEvt::NtpTime {
                    year,
                    month,
                    day,
                    hours,
                    minutes,
                    seconds,
                } => {
                    let dt = DateTime::new(year, month, day, hours, minutes, seconds);
                    if rtc.set_time(&dt).is_err() {
                        println!("[RTC] Failed to write NTP time");
                    }
                    watchface.update_time(hours, minutes, seconds);
                    watchface.update_date(day, month, year);
                    watchface.force_redraw();
                    page_dirty = true;
                    next_rtc = Instant::now() + Duration::from_secs(1);
                }
                RadioEvt::NtpStatus(msg) => {
                    settings_app.set_ntp_status(msg);
                }
                RadioEvt::HttpResult { idx, text, ok } => {
                    smarthome_app.set_response(idx, &text, ok);
                }
                RadioEvt::BleState(on) => {
                    ble_on = on;
                    watchface.ble_on = on;
                    power_stats.ble_on = on;
                    watchface.force_redraw();
                    page_dirty = true;
                }
                RadioEvt::RadioIdle(idle) => {
                    radio_idle = idle;
                }
            }
        }

        // === 2. Automatic DVFS (240 MHz for games/MP3/swipes, user freq on watchface) ===
        let mp3_playing =
            app_state == AppState::Mp3Player && mp3_player.state == PlayerState::Playing;
        let need_boost = swiping
            || mp3_playing
            || matches!(
                app_state,
                AppState::Flappy | AppState::Maze | AppState::Tetris | AppState::Snake
            )
            || (app_state == AppState::Launcher && launcher.is_animating())
            || (app_state == AppState::SmartHome && smarthome_app.is_animating());
        let target_mhz = if need_boost { 240 } else { user_cpu_mhz };
        if active_cpu_mhz != target_mhz {
            active_cpu_mhz = cpu_clock::set_cpu_mhz(target_mhz);
            power_stats.cpu_mhz = active_cpu_mhz;
        }

        // === 3. Active MP3 Streaming Loop (Gapless Circular DMA) ===
        if mp3_playing && !touch_int.is_low() && !was_touching && !boot_button.is_low() && !pwr_button.is_high() {
            if let Some(sd) = sd_storage.as_mut() {
                if !sd.is_open() {
                    mp3_session.reset();
                    if !sd.open_track(mp3_player.track_index) {
                        mp3_player.set_state(PlayerState::Stopped);
                        mp3_player.sd_status = "Failed to open MP3";
                    }
                }
                if sd.is_open() && mp3_player.state == PlayerState::Playing {
                    let _ = audio_codec.set_volume(mp3_player.codec_volume_reg());
                    let brk = audio_hw.stream_mp3_until_event(
                        sd,
                        &mut mp3_session,
                        &mut audio_codec,
                        &touch_int,
                        &boot_button,
                        &pwr_button,
                        |pct, sr, kbps| {
                            mp3_player.set_stream_info(sr, kbps);
                            mp3_player.set_progress(pct);
                            if mp3_player.take_dirty() && screen_state >= 2 {
                                mp3_player.render(&mut fb);
                                // Fast partial dirty-rect flush of track info + progress bar (<1 ms)
                                fb.flush_region(&mut display, 36, 210, 338, 64);
                            }
                        },
                    );
                    if brk == StreamBreak::TrackEnded {
                        sd.close_track();
                        if let Some(err_msg) = mp3_session.format_error {
                            mp3_player.sd_status = err_msg;
                            mp3_player.set_state(PlayerState::Stopped);
                            if screen_state >= 2 {
                                mp3_player.render(&mut fb);
                                fb.flush(&mut display);
                            }
                        } else if sd.track_count() > 0 {
                            mp3_player.track_index =
                                (mp3_player.track_index + 1) % sd.track_count();
                            if let Some(name) = sd.track_name(mp3_player.track_index) {
                                mp3_player.set_track_name(name);
                            }
                            mp3_player.set_progress(0);
                            mp3_session.reset();
                            let _ = sd.open_track(mp3_player.track_index);
                            if screen_state >= 2 {
                                mp3_player.render(&mut fb);
                                fb.flush(&mut display);
                            }
                        } else {
                            mp3_player.set_state(PlayerState::Stopped);
                        }
                    }
                }
            } else {
                mp3_player.set_state(PlayerState::Stopped);
            }
        }

        // === 4. Sleep / Wait Strategy (Hardware Light Sleep when Screen OFF & Radio Idle) ===
        let touch_held = touch_int.is_low();
        let boot_held = boot_button.is_low();
        let pwr_held = pwr_button.is_high();
        let mut wake_touch_edge = false;

        let fast_vsync_mode = screen_state >= 2
            && (swiping
                || matches!(app_state, AppState::Flappy | AppState::Maze)
                || (app_state == AppState::Launcher && launcher.is_animating())
                || (app_state == AppState::SmartHome && smarthome_app.is_animating()));

        if screen_state == 0
            && radio_idle
            && !mp3_playing
            && !touch_held
            && !boot_held
            && !pwr_held
        {
            // True ESP32-S3 hardware light sleep (<2 mA SoC draw).
            // Wakes instantly on Touch INT (GPIO38), BOOT (GPIO0), PWR (GPIO10), or 30s timer.
            let _ = touch_int.wakeup_enable(true, WakeEvent::LowLevel);
            let _ = boot_button.wakeup_enable(true, WakeEvent::LowLevel);
            let _ = pwr_button.wakeup_enable(true, WakeEvent::HighLevel);

            let gpio_wake = GpioWakeupSource::new();
            let timer_wake = TimerWakeupSource::new(core::time::Duration::from_secs(30));
            esp_rtc.sleep_light(&[&gpio_wake, &timer_wake]);

            let _ = touch_int.wakeup_enable(false, WakeEvent::LowLevel);
            let _ = boot_button.wakeup_enable(false, WakeEvent::LowLevel);
            let _ = pwr_button.wakeup_enable(false, WakeEvent::HighLevel);
            active_cpu_mhz = cpu_clock::set_cpu_mhz(user_cpu_mhz);
        } else if fast_vsync_mode {
            // Locked 60 Hz modes (Flappy, Maze, active page swipe, kinetic scroll) are paced
            // directly by CO5300 TE VSync instead of adding a redundant 16 ms timer delay.
        } else {
            let tick = if touch_held || boot_held || pwr_held {
                Duration::from_millis(14)
            } else if screen_state == 0 {
                Duration::from_secs(10)
            } else if screen_state == 1 {
                Duration::from_secs(10)
            } else {
                match app_state {
                    AppState::Watchface => match current_page {
                        Page::Clock => {
                            if watchface.gyro_enabled {
                                Duration::from_millis(25)
                            } else {
                                Duration::from_secs(1)
                            }
                        }
                        Page::Sensors => Duration::from_millis(100),
                        Page::System => Duration::from_secs(2),
                        Page::Power => Duration::from_secs(1),
                    },
                    AppState::Launcher => {
                        if launcher.is_animating() {
                            Duration::from_millis(16)
                        } else {
                            Duration::from_secs(1)
                        }
                    }
                    AppState::Settings => {
                        if settings_app.keyboard.has_pending_timers() {
                            Duration::from_millis(40)
                        } else {
                            Duration::from_millis(500)
                        }
                    }
                    AppState::SmartHome => {
                        if smarthome_app.is_animating() {
                            Duration::from_millis(16)
                        } else {
                            Duration::from_millis(250)
                        }
                    }
                    AppState::Mp3Player => Duration::from_millis(250),
                    AppState::Flappy | AppState::Maze => Duration::from_millis(16),
                    AppState::Snake | AppState::Tetris => Duration::from_millis(33),
                    AppState::Game2048 => Duration::from_millis(250),
                }
            };

            let wake = select4(
                Timer::after(tick),
                touch_int.wait_for_falling_edge(),
                boot_button.wait_for_falling_edge(),
                pwr_button.wait_for_rising_edge(),
            )
            .await;
            wake_touch_edge = matches!(wake, Either4::Second(()));
        }

        let now = Instant::now();
        let dt_ms = (now - last_frame).as_millis() as u32;
        last_frame = now;

        // === 5. Power Button (GPIO10, active-high): instant screen sleep / wake toggle ===
        let pwr_now = pwr_button.is_high();
        if pwr_now && !was_pwr_pressed {
            was_pwr_pressed = true;
            if screen_state >= 2 {
                // Immediately put display to sleep
                display.set_brightness(0x00);
                display.display_off();
                screen_state = 0;
                touch.reset_tracking();
                was_touching = false;
                Timer::after(Duration::from_millis(200)).await;
                continue;
            } else {
                // Wake display immediately
                if screen_state == 0 {
                    display.display_on();
                    Timer::after(Duration::from_millis(20)).await;
                }
                display.set_brightness(watchface.brightness);
                screen_state = 3;
                last_interaction = now;
                watchface.force_redraw();
                page_dirty = true;
                launcher.mark_dirty();
                settings_app.mark_dirty();
                mp3_player.mark_dirty();
                Timer::after(Duration::from_millis(200)).await;
            }
        } else if !pwr_now {
            was_pwr_pressed = false;
        }

        // === 6. IMU Power Gating (AccelOnly saves ~1.5 mA vs Full Gyro) ===
        let desired_imu_mode = if screen_state < 2 {
            ImuPowerMode::Off
        } else if app_state == AppState::Watchface && current_page == Page::Sensors {
            ImuPowerMode::Full
        } else if watchface.gyro_enabled
            || app_state == AppState::Maze
            || app_state == AppState::Tetris
        {
            ImuPowerMode::AccelOnly
        } else {
            ImuPowerMode::Off
        };
        let _ = imu.set_mode(desired_imu_mode);
        let imu_powered = desired_imu_mode != ImuPowerMode::Off;

        match desired_imu_mode {
            ImuPowerMode::Full => {
                if let Ok(sample) = imu.read_all() {
                    accel = (sample.accel.x, sample.accel.y, sample.accel.z);
                    gyro_data = (
                        (sample.gyro.x * 10.0) as i16,
                        (sample.gyro.y * 10.0) as i16,
                        (sample.gyro.z * 10.0) as i16,
                    );
                    imu_temp = (sample.temp_c * 10.0) as i16;
                }
            }
            ImuPowerMode::AccelOnly => {
                if let Ok(a) = imu.read_accel() {
                    accel = (a.x, a.y, a.z);
                    watchface.update_accel(a.x, a.y, a.z);
                }
            }
            ImuPowerMode::Off => {}
        }

        // === 7. RTC (1 Hz when interactive) & Battery (periodic) ===
        if screen_state >= 2 && now >= next_rtc {
            if let Ok(dt) = rtc.get_time() {
                watchface.update_time(dt.hours, dt.minutes, dt.seconds);
                watchface.update_date(dt.day, dt.month, dt.year);
            }
            next_rtc = now + Duration::from_secs(1);
        }

        if now >= next_battery {
            if let Ok(b) = power.read_battery() {
                batt_present = b.present;
                batt_pct = b.percent;
                batt_mv = b.voltage_mv;
                charging = b.charging;
                watchface.update_battery(batt_present, batt_pct, batt_mv, charging);
            }
            next_battery = if screen_state == 0 {
                now + Duration::from_secs(300)
            } else {
                now + Duration::from_secs(60)
            };
        }

        // === 8. Touch Handling (single clean poll per iteration) ===
        let mut live_touch: Option<TouchPoint> = None;
        let mut swipe_event = None;
        let mut tap_event = false;
        let int_low = touch_int.is_low();
        // Skip I2C touch reads inside Flappy so rapid taps use zero-latency GPIO38 INT directly
        let touch_active =
            screen_state >= 2 && app_state != AppState::Flappy && (int_low || was_touching);
        was_touching = int_low;

        if touch_active {
            if let Ok((point, event)) = touch.poll() {
                live_touch = point;
                if app_state == AppState::Watchface {
                    if let Some(tp) = point {
                        last_touch_x = tp.x;
                        last_touch_y = tp.y;
                        let on_slider = current_page == Page::Clock
                            && WatchFace::brightness_from_tap(tp.x, tp.y).is_some();
                        if !swiping && !on_slider {
                            if swipe_start_x == 0 {
                                swipe_start_x = tp.x as i32;
                            } else {
                                let dx = tp.x as i32 - swipe_start_x;
                                if dx.unsigned_abs() > 24 {
                                    swiping = true;
                                    swipe_dir = if dx < 0 { -1 } else { 1 };
                                    swipe_last_offset = 0;
                                    if active_cpu_mhz != 240 {
                                        active_cpu_mhz = cpu_clock::set_cpu_mhz(240);
                                    }
                                    snap_current.copy_from_slice(fb.buffer());
                                    let target = if swipe_dir < 0 {
                                        current_page.next()
                                    } else {
                                        current_page.prev()
                                    };
                                    fb.clear_color(target.color());
                                    match target {
                                        Page::Clock => {
                                            watchface.force_redraw();
                                            let _ = watchface.render(&mut fb);
                                        }
                                        Page::Sensors => {
                                            let _ = pages::draw_sensors_page(
                                                &mut fb,
                                                (accel.0 * 100.0) as i16,
                                                (accel.1 * 100.0) as i16,
                                                (accel.2 * 100.0) as i16,
                                                gyro_data.0,
                                                gyro_data.1,
                                                gyro_data.2,
                                                imu_temp,
                                            );
                                        }
                                        Page::System => {
                                            let _ = pages::draw_system_page(
                                                &mut fb,
                                                user_cpu_mhz,
                                                batt_present,
                                                batt_mv,
                                                batt_pct,
                                                charging,
                                                sd_mb,
                                                mp3_count,
                                            );
                                        }
                                        Page::Power => {
                                            update_power_stats(
                                                &mut power_stats,
                                                user_cpu_mhz,
                                                screen_state,
                                                imu_powered,
                                                wifi_state,
                                                ble_on,
                                                false,
                                                false,
                                                watchface.brightness,
                                                batt_present,
                                                batt_mv,
                                                batt_pct,
                                                charging,
                                            );
                                            let _ = power_page::draw_power_page(&mut fb, &power_stats);
                                        }
                                    }
                                    snap_target.copy_from_slice(fb.buffer());
                                }
                            }
                        }
                        if swiping {
                            let delta = (tp.x as i32 - swipe_start_x)
                                .clamp(-(board::LCD_WIDTH as i32), board::LCD_WIDTH as i32);
                            let offset = ((delta * swipe_dir).clamp(0, board::LCD_WIDTH as i32)
                                as usize)
                                & !1;
                            swipe_last_offset = offset;
                            fb.compose_horizontal_swipe(
                                &snap_current,
                                &snap_target,
                                swipe_dir,
                                offset,
                            );
                            fb.flush_vsync_async(&mut display, &mut te_pin).await;
                        }
                    }
                    if let Some(swipe) = event {
                        swipe_start_x = 0;
                        if swiping {
                            swiping = false;
                            let w = board::LCD_WIDTH as usize;
                            // Commit if dragged past 25% of width OR flicked in the swipe direction
                            let flick_ok = matches!(
                                (&swipe.direction, swipe_dir),
                                (SwipeDirection::Left, -1) | (SwipeDirection::Right, 1)
                            );
                            let commit = swipe_last_offset >= w / 4 || flick_ok;
                            // Smooth Apple-Watch ease-out slide completion animation at 60 FPS VSync
                            let mut anim_off = swipe_last_offset;
                            let goal = if commit { w } else { 0 };
                            while anim_off != goal {
                                let rem = anim_off.abs_diff(goal);
                                let step = (rem / 3).max(18).min(rem);
                                anim_off = if commit {
                                    anim_off + step
                                } else {
                                    anim_off - step
                                };
                                fb.compose_horizontal_swipe(
                                    &snap_current,
                                    &snap_target,
                                    swipe_dir,
                                    anim_off,
                                );
                                fb.flush_vsync_async(&mut display, &mut te_pin).await;
                            }
                            if commit {
                                current_page = if swipe_dir < 0 {
                                    current_page.next()
                                } else {
                                    current_page.prev()
                                };
                                page_dirty = false;
                            }
                        } else {
                            swipe_event = Some(swipe.direction);
                            tap_event = swipe.direction == SwipeDirection::Tap;
                        }
                    }
                } else {
                    if let Some(tp) = point {
                        last_touch_x = tp.x;
                        last_touch_y = tp.y;
                    }
                    if let Some(swipe) = event {
                        swipe_event = Some(swipe.direction);
                        tap_event = swipe.direction == SwipeDirection::Tap;
                    }
                }
            }
        }

        // === 9. Screen Sleep / Wake State Machine ===
        if int_low || swipe_event.is_some() || tap_event || boot_button.is_low() {
            last_interaction = now;
            if screen_state < 3 {
                if screen_state == 0 {
                    display.display_on();
                    Timer::after(Duration::from_millis(20)).await;
                }
                display.set_brightness(watchface.brightness);
                screen_state = 3;
                touch.reset_tracking();
                if app_state == AppState::Watchface {
                    watchface.force_redraw();
                    page_dirty = true;
                } else {
                    launcher.mark_dirty();
                    settings_app.mark_dirty();
                    mp3_player.mark_dirty();
                }
            }
        }

        let idle_secs = (now - last_interaction).as_secs();
        if !mp3_playing {
            if idle_secs >= 180 && screen_state > 0 {
                display.set_brightness(0x00);
                display.display_off();
                screen_state = 0;
            } else if idle_secs >= 15 && screen_state > 1 {
                if app_state == AppState::Watchface && current_page == Page::Clock {
                    display.set_brightness(0x18);
                    screen_state = 1;
                    aod_last_minute = 99;
                } else {
                    display.set_brightness(0x00);
                    display.display_off();
                    screen_state = 0;
                }
            } else if idle_secs >= 8 && screen_state > 2 {
                display.set_brightness(0x40);
                screen_state = 2;
            }
        }

        // Safety auto-off for WiFi after 5 minutes of user inactivity
        if wifi_state == WifiState::Connected && idle_secs >= 300 {
            let _ = RADIO_CMD.try_send(RadioCmd::DisconnectWifi);
        }

        // === 10. AOD & Screen Off Fast Paths ===
        if screen_state == 1 {
            if let Ok(dt) = rtc.get_time() {
                if dt.minutes != aod_last_minute {
                    aod_last_minute = dt.minutes;
                    watchface.update_time(dt.hours, dt.minutes, dt.seconds);
                    if let Ok(b) = power.read_battery() {
                        batt_present = b.present;
                        batt_pct = b.percent;
                        batt_mv = b.voltage_mv;
                        charging = b.charging;
                        watchface.update_battery(batt_present, batt_pct, batt_mv, charging);
                    }
                    let _ = watchface.render_aod(&mut fb);
                    fb.flush(&mut display);
                }
            }
            continue;
        }
        if screen_state == 0 {
            continue;
        }

        // === 11. Active App State Machine ===
        match app_state {
            AppState::Watchface => {
                if !swiping {
                    if page_dirty {
                        fb.clear_color(current_page.color());
                        match current_page {
                            Page::Clock => {
                                watchface.force_redraw();
                                let _ = watchface.render(&mut fb);
                            }
                            Page::Sensors => {
                                let _ = pages::draw_sensors_page(
                                    &mut fb,
                                    (accel.0 * 100.0) as i16,
                                    (accel.1 * 100.0) as i16,
                                    (accel.2 * 100.0) as i16,
                                    gyro_data.0,
                                    gyro_data.1,
                                    gyro_data.2,
                                    imu_temp,
                                );
                            }
                            Page::System => {
                                let _ = pages::draw_system_page(
                                    &mut fb,
                                    user_cpu_mhz,
                                    batt_present,
                                    batt_mv,
                                    batt_pct,
                                    charging,
                                    sd_mb,
                                    mp3_count,
                                );
                            }
                            Page::Power => {
                                update_power_stats(
                                    &mut power_stats,
                                    user_cpu_mhz,
                                    screen_state,
                                    imu_powered,
                                    wifi_state,
                                    ble_on,
                                    false,
                                    false,
                                    watchface.brightness,
                                    batt_present,
                                    batt_mv,
                                    batt_pct,
                                    charging,
                                );
                                let _ = power_page::draw_power_page(&mut fb, &power_stats);
                                next_power_page = now + Duration::from_secs(1);
                            }
                        }
                        page_dirty = false;
                        fb.flush_vsync_async(&mut display, &mut te_pin).await;
                    } else {
                        match current_page {
                            Page::Clock => {
                                if watchface.needs_render() {
                                    if let Ok(outcome) = watchface.render(&mut fb) {
                                        if outcome.full_redraw {
                                            fb.flush_vsync_async(&mut display, &mut te_pin).await;
                                        } else {
                                            // Partial dirty-rect flushes (10x-30x less QSPI traffic)
                                            if let Some(r) = outcome.time_region {
                                                fb.flush_region(&mut display, r.x, r.y, r.w, r.h);
                                            }
                                            if let Some(r) = outcome.battery_region {
                                                fb.flush_region(&mut display, r.x, r.y, r.w, r.h);
                                            }
                                            if let Some(r) = outcome.gyro_region {
                                                fb.flush_region(&mut display, r.x, r.y, r.w, r.h);
                                            }
                                        }
                                    }
                                }
                            }
                            Page::Sensors => {
                                fb.clear_color(current_page.color());
                                let _ = pages::draw_sensors_page(
                                    &mut fb,
                                    (accel.0 * 100.0) as i16,
                                    (accel.1 * 100.0) as i16,
                                    (accel.2 * 100.0) as i16,
                                    gyro_data.0,
                                    gyro_data.1,
                                    gyro_data.2,
                                    imu_temp,
                                );
                                fb.flush(&mut display);
                            }
                            Page::Power => {
                                if now >= next_power_page {
                                    update_power_stats(
                                        &mut power_stats,
                                        user_cpu_mhz,
                                        screen_state,
                                        imu_powered,
                                        wifi_state,
                                        ble_on,
                                        false,
                                        false,
                                        watchface.brightness,
                                        batt_present,
                                        batt_mv,
                                        batt_pct,
                                        charging,
                                    );
                                    let _ = power_page::draw_power_page(&mut fb, &power_stats);
                                    fb.flush(&mut display);
                                    next_power_page = now + Duration::from_secs(1);
                                }
                            }
                            Page::System => {}
                        }
                    }
                }

                // Touch dispatch on Clock page
                if current_page == Page::Clock {
                    if let Some(bri) = WatchFace::brightness_from_tap(last_touch_x, last_touch_y) {
                        if (int_low || tap_event) && bri != watchface.brightness {
                            watchface.brightness = bri;
                            display.set_brightness(bri);
                            watchface.force_redraw();
                            page_dirty = true;
                        }
                    } else if tap_event {
                        if WatchFace::is_ble_zone(last_touch_x, last_touch_y) {
                            if ble_on {
                                let _ = RADIO_CMD.try_send(RadioCmd::StopBle);
                            } else {
                                let _ = RADIO_CMD.try_send(RadioCmd::StartBle {
                                    battery_pct: if batt_present { batt_pct } else { 100 },
                                });
                            }
                        } else if WatchFace::is_wifi_zone(last_touch_x, last_touch_y) {
                            if (now - last_wifi_toggle).as_millis() >= 800 {
                                last_wifi_toggle = now;
                                if matches!(wifi_state, WifiState::Connected | WifiState::Connecting)
                                {
                                    let _ = RADIO_CMD.try_send(RadioCmd::DisconnectWifi);
                                } else if settings_app.wifi_config.has_ssid() {
                                    let _ = RADIO_CMD.try_send(RadioCmd::ConnectWifi {
                                        ssid: String::from(settings_app.wifi_config.ssid_str()),
                                        pass: String::from(settings_app.wifi_config.password_str()),
                                        tz_hours: settings_app.tz_offset_hours,
                                    });
                                } else {
                                    // Open Settings so user can type WiFi credentials on T9
                                    app_state = AppState::Settings;
                                    settings_app.mark_dirty();
                                }
                            }
                        } else if WatchFace::is_cpu_zone(last_touch_x, last_touch_y) {
                            watchface.cycle_cpu();
                            user_cpu_mhz = cpu_clock::set_cpu_mhz(watchface.cpu_mhz);
                            active_cpu_mhz = user_cpu_mhz;
                            watchface.cpu_mhz = user_cpu_mhz;
                            power_stats.cpu_mhz = user_cpu_mhz;
                            println!("[CPU] {} MHz", user_cpu_mhz);
                            page_dirty = true;
                        } else if WatchFace::is_apps_zone(last_touch_x, last_touch_y) {
                            app_state = AppState::Launcher;
                            launcher.mark_dirty();
                        } else if WatchFace::is_gyro_zone(last_touch_y) {
                            let enabled = watchface.toggle_gyro();
                            println!("[IMU] Gyro ball {}", if enabled { "ON" } else { "OFF" });
                            page_dirty = true;
                        }
                    }
                }

                if current_page == Page::Power
                    && tap_event
                    && power_page::is_reboot_zone(last_touch_x, last_touch_y)
                {
                    println!("[SYS] Reboot requested");
                    esp_hal::system::software_reset();
                }

                if matches!(swipe_event, Some(SwipeDirection::Up)) && current_page == Page::Clock {
                    app_state = AppState::Launcher;
                    launcher.mark_dirty();
                }
                if boot_button.is_low() {
                    app_state = AppState::Launcher;
                    launcher.mark_dirty();
                    Timer::after(Duration::from_millis(200)).await;
                }
            }

            AppState::Launcher => {
                if let Some(new_state) = launcher.update(live_touch, dt_ms.max(1)) {
                    launcher.reset_interaction();
                    app_state = new_state;
                    match app_state {
                        AppState::Snake => {
                            snake_game.setup();
                            snake_game.render(&mut fb);
                            fb.flush(&mut display);
                        }
                        AppState::Game2048 => {
                            game_2048.setup();
                            game_2048.render(&mut fb);
                            fb.flush(&mut display);
                        }
                        AppState::Tetris => {
                            tetris_game.setup();
                            tetris_game.render(&mut fb);
                            fb.flush(&mut display);
                        }
                        AppState::Flappy => {
                            flappy_tap_latched = false;
                            flappy_game.setup();
                            flappy_game.render(&mut fb);
                            fb.flush(&mut display);
                        }
                        AppState::Maze => {
                            maze_game.setup();
                            maze_game.render(&mut fb);
                            fb.flush(&mut display);
                        }
                        AppState::Mp3Player => {
                            mp3_player.mark_dirty();
                        }
                        AppState::SmartHome => {
                            smarthome_app.setup();
                        }
                        AppState::Settings => {
                            settings_app.mark_dirty();
                        }
                        AppState::Watchface => {
                            watchface.force_redraw();
                            page_dirty = true;
                        }
                        _ => {}
                    }
                } else if launcher.take_dirty() {
                    launcher.render(&mut fb);
                    fb.flush_vsync_async(&mut display, &mut te_pin).await;
                } else if launcher.is_animating() {
                    // Finger held still during drag: yield briefly so we don't busy-spin
                    Timer::after(Duration::from_millis(8)).await;
                }
                if boot_button.is_low() {
                    launcher.reset_interaction();
                    app_state = AppState::Watchface;
                    watchface.force_redraw();
                    page_dirty = true;
                    Timer::after(Duration::from_millis(200)).await;
                }
            }

            AppState::Snake => {
                let prev_score = snake_game.score();
                let input = AppInput {
                    touch: None,
                    swipe: swipe_event,
                    tap: tap_event,
                    accel,
                    dt_ms: dt_ms.max(1),
                };
                match snake_game.update(&input) {
                    AppResult::Continue => {
                        if snake_game.stepped() {
                            snake_game.render(&mut fb);
                            fb.flush_vsync_async(&mut display, &mut te_pin).await;
                            if snake_game.score() > prev_score {
                                audio_hw.play_beep(&mut audio_codec);
                            }
                        }
                    }
                    AppResult::Exit => {
                        app_state = AppState::Launcher;
                        launcher.mark_dirty();
                    }
                }
                if boot_button.is_low() {
                    app_state = AppState::Launcher;
                    launcher.mark_dirty();
                    Timer::after(Duration::from_millis(200)).await;
                }
            }

            AppState::Game2048 => {
                let input = AppInput {
                    touch: None,
                    swipe: swipe_event,
                    tap: tap_event,
                    accel,
                    dt_ms: dt_ms.max(1),
                };
                game_2048.update(&input);
                if swipe_event.is_some() || tap_event {
                    game_2048.render(&mut fb);
                    fb.flush_vsync_async(&mut display, &mut te_pin).await;
                }
                if boot_button.is_low() {
                    app_state = AppState::Launcher;
                    launcher.mark_dirty();
                    Timer::after(Duration::from_millis(200)).await;
                }
            }

            AppState::Tetris => {
                let input = AppInput {
                    touch: None,
                    swipe: swipe_event,
                    tap: tap_event,
                    accel,
                    dt_ms: dt_ms.max(1),
                };
                tetris_game.update(&input);
                if tetris_game.stepped() || swipe_event.is_some() || tap_event {
                    tetris_game.render(&mut fb);
                    fb.flush_vsync_async(&mut display, &mut te_pin).await;
                }
                if boot_button.is_low() {
                    app_state = AppState::Launcher;
                    launcher.mark_dirty();
                    Timer::after(Duration::from_millis(200)).await;
                }
            }

            AppState::Flappy => {
                let touch_now = touch_int.is_low();
                let latched = flappy_tap_latched || wake_touch_edge;
                flappy_tap_latched = false;
                let fake_touch = if touch_now {
                    Some(TouchPoint {
                        x: 200,
                        y: 250,
                        fingers: 1,
                    })
                } else {
                    None
                };
                let input = AppInput {
                    touch: fake_touch,
                    swipe: None,
                    tap: latched,
                    accel,
                    dt_ms: dt_ms.max(1),
                };
                flappy_game.update(&input);
                flappy_game.render(&mut fb);

                // Wait for TE VSync at 60 Hz while latching any rapid tap falling edge
                let vsync_deadline = Instant::now() + Duration::from_millis(18);
                loop {
                    let rem = vsync_deadline.saturating_duration_since(Instant::now());
                    if rem.as_micros() == 0 {
                        break;
                    }
                    if !flappy_tap_latched && touch_int.is_high() {
                        match select(
                            with_timeout(rem, te_pin.wait_for_rising_edge()),
                            touch_int.wait_for_falling_edge(),
                        )
                        .await
                        {
                            Either::First(_) => break,
                            Either::Second(()) => {
                                flappy_tap_latched = true;
                            }
                        }
                    } else {
                        let _ = with_timeout(rem, te_pin.wait_for_rising_edge()).await;
                        break;
                    }
                }
                fb.flush(&mut display);

                if boot_button.is_low() {
                    flappy_tap_latched = false;
                    app_state = AppState::Launcher;
                    launcher.mark_dirty();
                    Timer::after(Duration::from_millis(200)).await;
                }
            }

            AppState::Maze => {
                let input = AppInput {
                    touch: None,
                    swipe: swipe_event,
                    tap: tap_event,
                    accel,
                    dt_ms: dt_ms.max(1),
                };
                maze_game.update(&input);
                maze_game.render(&mut fb);
                fb.flush_vsync_async(&mut display, &mut te_pin).await;
                if boot_button.is_low() {
                    app_state = AppState::Launcher;
                    launcher.mark_dirty();
                    Timer::after(Duration::from_millis(200)).await;
                }
            }

            AppState::Mp3Player => {
                let action = mp3_player.handle_input(swipe_event, tap_event, last_touch_x, last_touch_y);
                match action {
                    Mp3Action::TogglePlayPause => {
                        if mp3_player.track_count > 0 {
                            let next = match mp3_player.state {
                                PlayerState::Playing => PlayerState::Paused,
                                PlayerState::Stopped | PlayerState::Paused => PlayerState::Playing,
                            };
                            mp3_player.set_state(next);
                            if next == PlayerState::Paused {
                                let _ = audio_codec.shutdown();
                            }
                        }
                    }
                    Mp3Action::NextTrack => {
                        if let Some(sd) = sd_storage.as_mut() {
                            if sd.track_count() > 0 {
                                sd.close_track();
                                mp3_player.track_index =
                                    (mp3_player.track_index + 1) % sd.track_count();
                                if let Some(name) = sd.track_name(mp3_player.track_index) {
                                    mp3_player.set_track_name(name);
                                }
                                mp3_player.set_progress(0);
                                mp3_session.reset();
                            }
                        }
                    }
                    Mp3Action::PrevTrack => {
                        if let Some(sd) = sd_storage.as_mut() {
                            if sd.track_count() > 0 {
                                sd.close_track();
                                mp3_player.track_index = if mp3_player.track_index == 0 {
                                    sd.track_count() - 1
                                } else {
                                    mp3_player.track_index - 1
                                };
                                if let Some(name) = sd.track_name(mp3_player.track_index) {
                                    mp3_player.set_track_name(name);
                                }
                                mp3_player.set_progress(0);
                                mp3_session.reset();
                            }
                        }
                    }
                    Mp3Action::VolumeChanged(_) => {
                        let _ = audio_codec.set_volume(mp3_player.codec_volume_reg());
                    }
                    Mp3Action::None => {}
                }

                if mp3_player.take_dirty() {
                    mp3_player.render(&mut fb);
                    fb.flush_vsync_async(&mut display, &mut te_pin).await;
                }

                if boot_button.is_low() {
                    mp3_player.set_state(PlayerState::Stopped);
                    if let Some(sd) = sd_storage.as_mut() {
                        sd.close_track();
                    }
                    let _ = audio_codec.shutdown();
                    app_state = AppState::Launcher;
                    launcher.mark_dirty();
                    Timer::after(Duration::from_millis(200)).await;
                }
            }

            AppState::SmartHome => {
                smarthome_app.update_touch(live_touch, dt_ms.max(1));
                if let Some((idx, url, method)) = smarthome_app.take_pending_request() {
                    let _ = RADIO_CMD.try_send(RadioCmd::HttpRequest { idx, url, method });
                }
                if smarthome_app.take_dirty() {
                    smarthome_app.render(&mut fb);
                    fb.flush_vsync_async(&mut display, &mut te_pin).await;
                } else if smarthome_app.is_animating() {
                    Timer::after(Duration::from_millis(8)).await;
                }
                if boot_button.is_low() {
                    app_state = AppState::Launcher;
                    launcher.mark_dirty();
                    Timer::after(Duration::from_millis(200)).await;
                }
            }

            AppState::Settings => {
                settings_app.update(dt_ms.max(1));
                if tap_event {
                    match settings_app.handle_tap(last_touch_x, last_touch_y) {
                        SettingsAction::ConnectWifi => {
                            if settings_app.wifi_config.has_ssid() {
                                settings_app.set_wifi_state(WifiState::Connecting);
                                let _ = RADIO_CMD.try_send(RadioCmd::ConnectWifi {
                                    ssid: String::from(settings_app.wifi_config.ssid_str()),
                                    pass: String::from(settings_app.wifi_config.password_str()),
                                    tz_hours: settings_app.tz_offset_hours,
                                });
                            } else {
                                settings_app.set_ntp_status("Enter SSID first");
                            }
                        }
                        SettingsAction::DisconnectWifi => {
                            let _ = RADIO_CMD.try_send(RadioCmd::DisconnectWifi);
                        }
                        SettingsAction::SyncNtp => {
                            let _ = RADIO_CMD.try_send(RadioCmd::SyncNtp {
                                tz_hours: settings_app.tz_offset_hours,
                            });
                        }
                        SettingsAction::TimezoneChanged(tz) => {
                            if wifi_state == WifiState::Connected {
                                let _ = RADIO_CMD.try_send(RadioCmd::SyncNtp { tz_hours: tz });
                            }
                        }
                        SettingsAction::None => {}
                    }
                }
                if settings_app.take_dirty() {
                    settings_app.render(&mut fb);
                    fb.flush_vsync_async(&mut display, &mut te_pin).await;
                }
                if boot_button.is_low() {
                    settings_app.keyboard.hide();
                    app_state = AppState::Launcher;
                    launcher.mark_dirty();
                    Timer::after(Duration::from_millis(200)).await;
                }
            }
        }
    }
}
