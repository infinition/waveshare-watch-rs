<p align="center">
  <img src=".github/waveshare-watch-rs.png" alt="waveshare-watch-rs icon" width="278" height="271" />
</p>

# waveshare-watch-rs

[![oosmetrics](https://api.oosmetrics.com/api/v1/badge/achievement/d90d81a8-b5be-4e00-8418-c1e0b9321f57.svg)](https://oosmetrics.com/repo/infinition/waveshare-watch-rs)

## Featured On
* **Hackaday:** [Rust-y Firmware For Waveshare Smartwatch](https://hackaday.com/2026/04/11/rust-y-firmware-for-waveshare-smartwatch/)

<img width="400" height="270" alt="image" src="https://github.com/user-attachments/assets/331e6778-bf67-4f5f-a753-b65d6e0f1d57" />

100% Rust `no_std` smartwatch firmware for the **Waveshare ESP32-S3-Touch-AMOLED-2.06**.

<div align="center">
<img src="docs/screenshots/watchface.png" alt="Minimalist AMOLED watchface" width="160">
<img src="docs/screenshots/control_center.png" alt="iOS-style pull-down Control Center" width="160">
<img src="docs/screenshots/launcher.png" alt="Kinetic App Launcher" width="160">
<img src="docs/screenshots/mp3_player.png" alt="SD card MP3 Player" width="160">
<img src="docs/screenshots/game_2048.png" alt="2048 mini-game" width="160">
</div>

<p align="center"><i>Real captures from the 410x502 AMOLED framebuffer: minimalist watchface, iOS pull-down Control Center, kinetic launcher, SD card MP3 player, and 2048.</i></p>

Complete conversion of the original C/C++ project (ESP-IDF + Arduino GFX + LVGL) to a single-binary Rust codebase relying on `esp-hal` 1.0, `esp-rtos`, Embassy, and custom drivers for each peripheral on the board.

The firmware drives the 410x502 QSPI AMOLED display at 80 MHz DMA with big-endian RGB565 framebuffering, async Tearing Effect VSync, partial dirty-rect updates, live DVFS (80/160/240 MHz), hardware ESP32-S3 Light Sleep on battery, lazy WiFi and BLE radio management (0 mA PHY draw when disabled), DNS + fallback NTP time sync, AXP2101 fuel gauge and battery detection, on-demand ES8311 I2S audio with direct GDMA circular-ring SD card MP3 playback (`nanomp3`) and soft UI/game sound effects, continuous FT3168 touch tracking, an iOS-style pull-down Control Center with Silent Mode and volume/brightness sliders, QMI8658 IMU, PCF85063A RTC, a kinetic-scrolling launcher with 5 mini-games, a 4-mode T9 keyboard for WiFi settings, a Smart Home HTTP controller, and a 4-level sleep/wake state machine with Always-On Display.

---

## Hardware target

| Component | Reference | Bus |
| --- | --- | --- |
| SoC | ESP32-S3R8 (Xtensa LX7 dual-core, 8 MB PSRAM) | Internal |
| Display | CO5300 AMOLED 410x502, rounded corners | QSPI 80 MHz DMA |
| PMIC | AXP2101 (charging, fuel gauge, power rails) | I2C 400 kHz |
| Touch | FT3168 | I2C burst + GPIO38 INT |
| IMU | QMI8658 (accelerometer + gyroscope + temp) | I2C burst |
| RTC | PCF85063A | I2C |
| Audio codec | ES8311 + speaker amp (GPIO46 PA_EN) | I2C + I2S0 DMA |
| Memory | 32 MB flash, 8 MB octal PSRAM | Internal |
| SD Card | microSDHC/SDXC (MBR, superfloppy, GPT FAT32) | SPI3 |
| WiFi + BLE | Integrated 2.4 GHz (lazy init, coex) | Internal |
| Tearing Effect | GPIO13 | Async GPIO IRQ |
| Buttons | BOOT (GPIO0) + PWR (GPIO10) | Async GPIO IRQ |

Waveshare Wiki reference: https://www.waveshare.com/wiki/ESP32-S3-Touch-AMOLED-2.06

Full pinout in [src/board.rs](src/board.rs).

### Related projects and community ports

* **Multi-firmware `.bin` launcher + macOS/Web companion:** [**infinition/omni**](https://github.com/infinition/omni) lets you run `waveshare-watch-rs` side-by-side with other ESP32-S3 `.bin` firmwares from the microSD card (tiered 32 MB instant-boot cache up to 14 MB, Obsidian `.md` vault reader, zero-USB reboot rollback) and pull new `waveshare-watch-rs` GitHub Releases to the watch in one click from **Omni Studio**.

<div align="center">
<a href="https://github.com/infinition/omni"><img src="https://raw.githubusercontent.com/infinition/omni/main/docs/screenshots/esp_watch_solaris.png" alt="Omni Solaris watchface" width="145"></a>
<a href="https://github.com/infinition/omni"><img src="https://raw.githubusercontent.com/infinition/omni/main/docs/screenshots/esp_app_deck.png" alt="Omni App Deck launching waveshare-watch-rs" width="145"></a>
<a href="https://github.com/infinition/omni"><img src="https://raw.githubusercontent.com/infinition/omni/main/docs/screenshots/esp_obsidian_vault.png" alt="Omni Obsidian Vault reader" width="145"></a>
<a href="https://github.com/infinition/omni"><img src="https://raw.githubusercontent.com/infinition/omni/main/docs/screenshots/omni_studio_apps.png" alt="Omni Studio for macOS" width="320"></a>
</div>

* **Local voice assistant ESP32-S3 companion:** [**infinition/orbis**](https://github.com/infinition/orbis) runs an animated voice assistant desk companion in Rust on the exact same Waveshare 2.06" board (launchable alongside `waveshare-watch-rs` via Omni).
* **ESP32-S3-Touch-AMOLED-1.8:** community port maintained at [yuexiajiayan/waveshare-watch-rs-AMOLED-1.8](https://github.com/yuexiajiayan/waveshare-watch-rs-AMOLED-1.8)

---

## Software stack

| Layer | Crate | Role |
| --- | --- | --- |
| HAL | `esp-hal` 1.0 | Peripherals (GPIO, I2C, SPI, I2S, DMA, RTC Light Sleep, PSRAM) |
| Runtime | `esp-rtos` 0.2 | Boot, preemptive scheduler for radio, Embassy integration |
| Async | `embassy-executor` 0.9 | Cooperative scheduler, tasks, timers |
| | `embassy-time`, `embassy-futures`, `embassy-sync` | `select4`, `Timer::after`, channels |
| | `embassy-net` 0.9 | smoltcp TCP/IP stack (DHCPv4, TCP, UDP, DNS) |
| Radio | `esp-radio` 0.17 | Lazy WiFi STA + BLE HCI controller with coex |
| Graphics | `embedded-graphics` 0.8 | 2D primitives, fonts, text layout |
| Storage | `embedded-sdmmc` 0.8 | FAT16/FAT32 on SD card (+ superfloppy/GPT adapter) |
| Codec | `nanomp3` 0.1 | `no_std` MP3 frame decoder streaming to direct GDMA I2S ring |
| Allocator | `esp-alloc` | 128 KB internal SRAM heap + 8 MB PSRAM heap |
| Panic | `esp-backtrace` | Symbolic backtrace via `esp-println` |

Zero C application code, zero ESP-IDF components compiled into the app target. Only the standard ESP-IDF second-stage bootloader is used via `esp-bootloader-esp-idf`.

---

## Architecture

```
main.rs
├── esp_hal::init(CpuClock::_80MHz)   <- low-power default, auto-DVFS to 240 MHz
├── PSRAM allocator (8 MB) + SRAM heap (128 KB)
├── esp_rtos::start(TIMG0.timer0)
├── spawner.spawn(radio_task)         <- lazy WiFi + BLE (0 mA when disabled)
│
├── [Peripherals init]
│   ├── Shared I2C bus (400 kHz, RefCellDevice)
│   ├── AXP2101 (rails, TS bypass, bat detect, E-Gauge fuel gauge, OCV fallback)
│   ├── QSPI SPI2 80 MHz 16 KB TX DMA -> Co5300Display + async TE GPIO13
│   ├── PSRAM Framebuffer (402 KB big-endian RGB565, zero byte-swap on flush)
│   ├── FT3168 touch (5-byte I2C burst + GPIO38 INT + continuous finger tracking)
│   ├── PCF85063A RTC
│   ├── QMI8658 IMU (powered down by default, AccelOnly or Full burst reads)
│   ├── SD SPI3 (400 kHz init -> 4 MHz data, MBR + superfloppy + GPT FAT32)
│   └── ES8311 codec (full shutdown at boot) + direct GDMA I2S0 ring (MCLK gated off)
│
└── [Event-driven main loop]
    ├── Screen OFF + radio idle + battery -> ESP32-S3 hardware Light Sleep
    │     Wake sources: Touch (GPIO38), BOOT (GPIO0), PWR (GPIO10 active-high), 30 s timer
    ├── Screen ON -> select4(Timer, touch_int, boot_btn, pwr_btn)
    ├── Minimalist Watchface (4 pages: Clock / Sensors / System / Power)
    │     Partial dirty-rect QSPI flushes + RAM-composed 60 FPS ease-out page swipe
    ├── Pull-down iOS Control Center (60 FPS 1:1 drawer)
    │     WiFi, BLE, CPU, Silent Mode, Volume & Brightness sliders, NTP/Setup/Sleep
    ├── Launcher (60 FPS kinetic inertia scroll + rubber-band bounce)
    ├── Games (Snake, 2048, Tetris, Flappy Bird, Maze) at 240 MHz + live touch + SFX
    ├── MP3 Player (nanomp3 + direct GDMA I2S ring + volume slider + prev/next)
    ├── Settings (4-mode T9 keyboard, live WiFi connect, UTC offset, NTP sync)
    └── SmartHome (kinetic list -> real HTTP GET/POST with DNS)
```

---

## Power management

Idle power draw is minimized at every layer:

* **Lazy radio (`radio_manager.rs`)**: `esp_radio::init()`, `WifiController`, and `BleConnector` are NOT instantiated at boot. When both WiFi and BLE are off, the controller is dropped and the ESP32-S3 WiFi/BT power domain (`wifi_force_pd`) is explicitly powered down.
* **Hardware Light Sleep**: when running on battery (`!vbus_present`) with the screen off and radio/audio idle, the firmware enters `Rtc::sleep_light()` with GPIO wakeup on Touch (`GPIO38`), BOOT (`GPIO0`), and PWR (`GPIO10`, active-high) plus a 30 s housekeeping timer. When USB is connected, the panel powers off while keeping USB-Serial JTAG reachable for flashing and logs.
* **On-demand I2S + full codec shutdown**: `I2S0` and `MCLK` (`GPIO16`) only run during active MP3 playback or a brief warm SFX window (auto-shutdown after 1.2 s of silence). Dropping `I2sTx` gates the I2S peripheral clock completely and `ES8311::shutdown()` powers down the DAC, analog bias, PGA, and internal clocks.
* **Automatic DVFS**: runs at 80 MHz on the idle watchface, boosts automatically to 240 MHz during games, page swipes, Control Center drag, kinetic scroll, and MP3 decoding, then drops back to the user-selected frequency.
* **Strict hidden-page gating**: IMU QMI8658 is off by default (including on the main watchface, Control Center, and hidden pages), uses `AccelOnly` only in Maze/Tetris, and `Full` mode only when the Sensors page is actively visible. RTC I2C reads only run when Clock or Control Center is visible.
* **Side PWR button (`GPIO10`, active-high)**: toggles screen sleep and wake immediately.

### Screen states (4 levels + AOD)

| State | Brightness | Idle trigger | Behavior |
| --- | --- | --- | --- |
| 3 | Control Center slider (default 0xB0) | Active | Interactive, dirty-rect updates |
| 2 | 0x40 | 8 s | Dimmed transition, still interactive |
| 1 | 0x18 | 15 s (Clock page) | AOD: minimal HH:MM on pure black, 1 update/min |
| 0 | DISPOFF + SLPIN | 180 s (or 15 s on apps) | Panel off, hardware Light Sleep on battery |

---

## Build setup

### Prerequisites

* **Xtensa ESP Rust toolchain** via [espup](https://github.com/esp-rs/espup):
  ```bash
  cargo install espup
  espup install
  ```
  `rust-toolchain.toml` pins `channel = "esp"`.
* **espflash**:
  ```bash
  cargo install espflash
  # or on macOS:
  brew install espflash
  ```

### Optional compile-time configuration

WiFi credentials and default timezone offset are optional at build time (all three can also be configured live on the watch in **Settings**):

```bash
export WIFI_SSID="MyNetwork"
export WIFI_PASS="MyPassword"
export TZ_OFFSET_HOURS="1"   # e.g. 1 for CET, 2 for CEST, -5 for EST
```

### Build

```bash
cargo build --release
```

### Binary size

Release profile uses `opt-level = "s"`, `lto = "fat"`, `codegen-units = 1`, `strip = true` (including full WiFi + BLE + coex + MP3 decoder + SD FAT32 + 5 games + T9 UI):

* **Flashed ESP32-S3 app image**: ~**787 KB** (805,648 bytes, 4.9% of the 16 MB app partition)
* **Stripped ELF on disk**: ~**987 KB**

*(Earlier v0.1 builds before BLE/coex and MP3 support were ~579 KB; without `strip = true` the raw ELF with debug info is ~1.2 MB.)*

### Flash and serial monitor

```bash
espflash flash --port /dev/cu.usbmodem1101 --monitor target/xtensa-esp32s3-none-elf/release/waveshare-watch-rs
```

On Linux use `/dev/ttyACM0` or `/dev/ttyUSB0`; on Windows use `COMx`.

> **No-compile multi-boot option:** Prebuilt `.bin` images are published on the [Releases](https://github.com/infinition/waveshare-watch-rs/releases) page and can be installed, updated in one click, and launched alongside other ESP32-S3 firmwares directly from the microSD card using [**Omni**](https://github.com/infinition/omni).

---

## SD card MP3 playback

Insert a microSD card formatted as **FAT32** or **FAT16** (standard MBR, superfloppy without MBR, and GPT FAT32 are all supported) with `.mp3` files at the root `/` or inside `/MP3/`. Both locations are scanned automatically, and non-MP3 containers renamed `.mp3` (M4A/MP4, OGG, FLAC, WAV) are detected immediately without hanging. Open **Apps -> MP3 Player** to play/pause, skip tracks, and slide the volume bar.

---

## Features

* 410x502 CO5300 QSPI 80 MHz 16 KB DMA display with big-endian PSRAM framebuffer and rounded-corner safe layouts
* Async TE VSync (`GPIO13`) and batched partial dirty-rect flushes
* Minimalist AMOLED watchface + RAM-composed 60 FPS ease-out horizontal page swipes (Clock, Sensors, System, Power Monitor)
* iOS-style 60 FPS pull-down Control Center: WiFi, BLE, CPU (80/160/240 MHz), Silent Mode, 1:1 draggable Volume & Brightness pill sliders, NTP/Setup/Sleep shortcuts
* Continuous FT3168 touch tracking (5-byte I2C burst, 100 Hz while finger down, 0 I2C at idle) + dead-zone-free swipe engine
* AXP2101 battery presence detection, E-Gauge fuel gauge, LiPo OCV fallback, TS bypass, and live USB/battery state
* QMI8658 IMU (single 14-byte burst, strict `Off` / `AccelOnly` / `Full` power gating)
* PCF85063A hardware RTC + multi-server NTP sync (DNS `pool.ntp.org` / `time.cloudflare.com` + IP fallbacks + ARP retry + configurable UTC offset)
* Lazy WiFi STA (DHCPv4, DNS, NTP, HTTP GET/POST, 5 min idle auto-off) and lazy BLE advertising (Smart Watch appearance + Battery Service scan response)
* Direct GDMA I2S0 circular ring + ES8311 audio: gapless SD card MP3 playback + soft synthesized UI, T9 keyboard, and game SFX with Silent Mode and 1.2 s idle auto-shutdown
* 60 FPS kinetic-scrolling Launcher + 5 games: Snake (live drag + 2-step turn queue), 2048 (live drag), Tetris (live drag + wall-kick rotate), Flappy Bird (60 Hz + GPIO38 tap latch), Maze (tilt)
* Settings app: responsive 4-mode T9 keyboard (`abc` / `ABC` / `123` / `!@#`) with candidate strip, instant commit (`>>`), `OK`, live WiFi connect, UTC offset, and manual NTP sync
* Smart Home app: kinetic-scrolling HTTP GET/POST button list
* 4-level screen sleep/wake + Always-On Display + ESP32-S3 hardware Light Sleep on battery + active-high PWR button (`GPIO10`)

---

## License

Licensed under either of:

* Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or http://www.apache.org/licenses/LICENSE-2.0)
* MIT License ([LICENSE-MIT](LICENSE-MIT) or http://opensource.org/licenses/MIT)

at your option.

---

## Resources

* Waveshare Wiki: https://www.waveshare.com/wiki/ESP32-S3-Touch-AMOLED-2.06
* esp-hal: https://github.com/esp-rs/esp-hal
* esp-rtos: https://github.com/esp-rs/esp-rtos
* Embassy: https://embassy.dev
* embedded-graphics: https://docs.rs/embedded-graphics

## Star History

<a href="https://www.star-history.com/?repos=infinition%2Fwaveshare-watch-rs&type=date&legend=top-left">
 <picture>
   <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/chart?repos=infinition/waveshare-watch-rs&type=date&theme=dark&legend=top-left" />
   <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/chart?repos=infinition/waveshare-watch-rs&type=date&legend=top-left" />
   <img alt="Star History Chart" src="https://api.star-history.com/chart?repos=infinition/waveshare-watch-rs&type=date&legend=top-left" />
 </picture>
</a>
