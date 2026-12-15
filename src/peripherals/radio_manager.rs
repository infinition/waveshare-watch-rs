//! Lazy Radio Manager task for WiFi (STA + DHCP + NTP + HTTP) and BLE advertising.
//!
//! Power design:
//! - At boot and whenever both WiFi and BLE are OFF, `esp_radio::Controller` is NOT alive,
//!   so WiFi/BT clocks, PHY, and radio power domain consume 0 mA.
//! - Turning WiFi or BLE ON initializes `esp_radio` on demand.
//! - Turning both OFF drops `WifiController`, `BleConnector`, and `Controller`, then
//!   powers down the ESP32-S3 WiFi/BT digital power domain.

use alloc::string::String;
use embassy_futures::select::{select, Either};
use embassy_net::dns::DnsQueryType;
use embassy_net::udp::{PacketMetadata, UdpSocket};
use embassy_net::{Config as NetConfig, IpAddress, Ipv4Address, Stack, StackResources};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use embassy_time::{with_timeout, Duration, Timer};
use esp_hal::peripherals::{BT, LPWR, WIFI};
use esp_println::println;
use esp_radio::ble::controller::BleConnector;
use esp_radio::wifi::{AuthMethod, ClientConfig, Config as WifiDriverConfig, ModeConfig, PowerSaveMode};

use crate::apps::smarthome::HttpMethod;
use crate::peripherals::ble;
use crate::peripherals::http;
use crate::peripherals::wifi::WifiState;

pub enum RadioCmd {
    ConnectWifi {
        ssid: String,
        pass: String,
        tz_hours: i8,
    },
    DisconnectWifi,
    SyncNtp {
        tz_hours: i8,
    },
    HttpRequest {
        idx: usize,
        url: String,
        method: HttpMethod,
    },
    StartBle {
        battery_pct: u8,
    },
    StopBle,
}

pub enum RadioEvt {
    WifiState(WifiState),
    NtpTime {
        year: u8,
        month: u8,
        day: u8,
        hours: u8,
        minutes: u8,
        seconds: u8,
    },
    NtpStatus(&'static str),
    HttpResult {
        idx: usize,
        text: String,
        ok: bool,
    },
    BleState(bool),
    RadioIdle(bool), // true when esp_radio is completely powered down
}

pub static RADIO_CMD: Channel<CriticalSectionRawMutex, RadioCmd, 8> = Channel::new();
pub static RADIO_EVT: Channel<CriticalSectionRawMutex, RadioEvt, 8> = Channel::new();

/// Explicitly power down the ESP32-S3 WiFi/BT power domain when no radio is active.
fn power_down_radio_domain() {
    let rtc_cntl = LPWR::regs();
    rtc_cntl
        .dig_pwc()
        .modify(|_, w| w.wifi_force_pd().set_bit());
}

#[embassy_executor::task]
pub async fn radio_task(wifi_periph: WIFI<'static>, bt_periph: BT<'static>) -> ! {
    // Keep sole ownership of WIFI and BT inside this task; steal() is only used
    // below when no WifiController / BleConnector instance exists.
    let _wifi_owner = wifi_periph;
    let _bt_owner = bt_periph;

    // Ensure RF power domain starts powered down at boot
    power_down_radio_domain();
    let _ = RADIO_EVT.try_send(RadioEvt::RadioIdle(true));

    loop {
        // Sleep with zero radio hardware active until a command arrives
        let first_cmd = RADIO_CMD.receive().await;

        let mut want_wifi: Option<(String, String, i8)> = None;
        let mut want_ble: Option<u8> = None;

        match first_cmd {
            RadioCmd::ConnectWifi { ssid, pass, tz_hours } => {
                if ssid.is_empty() {
                    let _ = RADIO_EVT.try_send(RadioEvt::WifiState(WifiState::Error));
                    continue;
                }
                want_wifi = Some((ssid, pass, tz_hours));
            }
            RadioCmd::StartBle { battery_pct } => {
                want_ble = Some(battery_pct);
            }
            RadioCmd::SyncNtp { .. } => {
                let _ = RADIO_EVT.try_send(RadioEvt::NtpStatus("Enable WiFi first"));
                continue;
            }
            RadioCmd::HttpRequest { idx, .. } => {
                let _ = RADIO_EVT.try_send(RadioEvt::HttpResult {
                    idx,
                    text: String::from("NO WIFI"),
                    ok: false,
                });
                continue;
            }
            RadioCmd::DisconnectWifi => {
                let _ = RADIO_EVT.try_send(RadioEvt::WifiState(WifiState::Disconnected));
                continue;
            }
            RadioCmd::StopBle => {
                let _ = RADIO_EVT.try_send(RadioEvt::BleState(false));
                continue;
            }
        }

        // Bring up esp-radio lazily for this active session
        let _ = RADIO_EVT.try_send(RadioEvt::RadioIdle(false));
        let radio = match esp_radio::init() {
            Ok(r) => r,
            Err(e) => {
                println!("[RADIO] init failed: {:?}", e);
                let _ = RADIO_EVT.try_send(RadioEvt::WifiState(WifiState::Error));
                let _ = RADIO_EVT.try_send(RadioEvt::BleState(false));
                power_down_radio_domain();
                let _ = RADIO_EVT.try_send(RadioEvt::RadioIdle(true));
                continue;
            }
        };

        // Active radio session loop: runs while either WiFi or BLE is active.
        let mut ble_conn: Option<BleConnector<'_>> = None;

        if let Some(batt_pct) = want_ble.take() {
            let bt = unsafe { BT::steal() };
            match BleConnector::new(&radio, bt, esp_radio::ble::Config::default()) {
                Ok(mut conn) => match ble::start_advertising(&mut conn, batt_pct) {
                    Ok(()) => {
                        println!("[BLE] Advertising ON");
                        ble_conn = Some(conn);
                        let _ = RADIO_EVT.try_send(RadioEvt::BleState(true));
                    }
                    Err(_) => {
                        println!("[BLE] Advertising start failed");
                        let _ = RADIO_EVT.try_send(RadioEvt::BleState(false));
                    }
                },
                Err(e) => {
                    println!("[BLE] Init failed: {:?}", e);
                    let _ = RADIO_EVT.try_send(RadioEvt::BleState(false));
                }
            }
        }

        loop {
            if let Some((ssid, pass, tz_hours)) = want_wifi.take() {
                run_wifi_session(&radio, &mut ble_conn, ssid, pass, tz_hours).await;
            }

            // If BLE is still ON after WiFi stopped, keep waiting for commands
            if ble_conn.is_some() {
                match RADIO_CMD.receive().await {
                    RadioCmd::ConnectWifi { ssid, pass, tz_hours } => {
                        if !ssid.is_empty() {
                            want_wifi = Some((ssid, pass, tz_hours));
                        } else {
                            let _ = RADIO_EVT.try_send(RadioEvt::WifiState(WifiState::Error));
                        }
                    }
                    RadioCmd::StopBle => {
                        if let Some(mut conn) = ble_conn.take() {
                            let _ = ble::stop_advertising(&mut conn);
                        }
                        println!("[BLE] Advertising OFF");
                        let _ = RADIO_EVT.try_send(RadioEvt::BleState(false));
                        break; // Both WiFi and BLE are now OFF
                    }
                    RadioCmd::StartBle { .. } => {
                        let _ = RADIO_EVT.try_send(RadioEvt::BleState(true));
                    }
                    RadioCmd::DisconnectWifi => {
                        let _ = RADIO_EVT.try_send(RadioEvt::WifiState(WifiState::Disconnected));
                    }
                    RadioCmd::SyncNtp { .. } => {
                        let _ = RADIO_EVT.try_send(RadioEvt::NtpStatus("Enable WiFi first"));
                    }
                    RadioCmd::HttpRequest { idx, .. } => {
                        let _ = RADIO_EVT.try_send(RadioEvt::HttpResult {
                            idx,
                            text: String::from("NO WIFI"),
                            ok: false,
                        });
                    }
                }
            } else {
                break;
            }
        }

        // Drop BleConnector (if any) and Controller to fully deinit PHY/coex
        drop(ble_conn);
        drop(radio);
        power_down_radio_domain();
        println!("[RADIO] Powered down (0 mA)");
        let _ = RADIO_EVT.try_send(RadioEvt::RadioIdle(true));
    }
}

async fn run_wifi_session<'r>(
    radio: &'r esp_radio::Controller<'r>,
    ble_conn: &mut Option<BleConnector<'r>>,
    ssid: String,
    pass: String,
    mut tz_hours: i8,
) {
    let _ = RADIO_EVT.try_send(RadioEvt::WifiState(WifiState::Connecting));
    let _ = RADIO_EVT.try_send(RadioEvt::NtpStatus("Connecting WiFi..."));

    let wifi_periph = unsafe { WIFI::steal() };
    let wifi_cfg = WifiDriverConfig::default().with_power_save_mode(PowerSaveMode::Maximum);
    let Ok((mut wifi_ctrl, interfaces)) = esp_radio::wifi::new(radio, wifi_periph, wifi_cfg) else {
        println!("[WIFI] Driver init failed");
        let _ = RADIO_EVT.try_send(RadioEvt::WifiState(WifiState::Error));
        return;
    };

    let auth = if pass.is_empty() {
        AuthMethod::None
    } else {
        AuthMethod::WpaWpa2Personal
    };
    let client_cfg = ClientConfig::default()
        .with_ssid(ssid)
        .with_password(pass)
        .with_auth_method(auth);
    if wifi_ctrl.set_config(&ModeConfig::Client(client_cfg)).is_err() {
        let _ = RADIO_EVT.try_send(RadioEvt::WifiState(WifiState::Error));
        return;
    }

    if wifi_ctrl.start().is_err() {
        println!("[WIFI] start() failed");
        let _ = RADIO_EVT.try_send(RadioEvt::WifiState(WifiState::Error));
        return;
    }

    let mut resources: StackResources<4> = StackResources::new();
    let (stack, mut runner) = embassy_net::new(
        interfaces.sta,
        NetConfig::dhcpv4(Default::default()),
        &mut resources,
        12345u64,
    );

    // Run embassy-net runner alongside our WiFi control loop; dropping select cleanly stops both.
    let control = async {
        // Connect with 12 s timeout, still interruptible by DisconnectWifi
        let conn_res = select(
            with_timeout(Duration::from_secs(12), wifi_ctrl.connect_async()),
            async {
                loop {
                    let cmd = RADIO_CMD.receive().await;
                    if matches!(cmd, RadioCmd::DisconnectWifi) {
                        break;
                    }
                    handle_ble_only_cmd(radio, ble_conn, cmd);
                }
            },
        )
        .await;

        match conn_res {
            Either::First(Ok(Ok(()))) => {
                println!("[WIFI] Associated (PS=MaxModem)");
                let _ = RADIO_EVT.try_send(RadioEvt::WifiState(WifiState::Connected));
                let _ = RADIO_EVT.try_send(RadioEvt::NtpStatus("Waiting DHCP..."));
            }
            _ => {
                println!("[WIFI] Connect failed/cancelled");
                let _ = wifi_ctrl.stop();
                let _ = RADIO_EVT.try_send(RadioEvt::WifiState(WifiState::Error));
                let _ = RADIO_EVT.try_send(RadioEvt::NtpStatus("WiFi failed"));
                return;
            }
        }

        // Wait up to 15 s for DHCPv4 lease (interruptible by DisconnectWifi)
        let mut dhcp_ok = false;
        for _ in 0..75 {
            if stack.config_v4().is_some() {
                dhcp_ok = true;
                break;
            }
            match select(Timer::after(Duration::from_millis(200)), RADIO_CMD.receive()).await {
                Either::First(()) => {}
                Either::Second(RadioCmd::DisconnectWifi) => {
                    let _ = wifi_ctrl.disconnect_async().await;
                    let _ = wifi_ctrl.stop();
                    let _ = RADIO_EVT.try_send(RadioEvt::WifiState(WifiState::Disconnected));
                    return;
                }
                Either::Second(other) => {
                    handle_ble_only_cmd(radio, ble_conn, other);
                }
            }
        }

        let mut ntp_synced = false;
        if dhcp_ok {
            if let Some(cfg) = stack.config_v4() {
                println!("[WIFI] IP: {}", cfg.address);
            }
            // Brief settle pause before first UDP packet so gateway ARP resolves cleanly
            Timer::after(Duration::from_millis(300)).await;
            ntp_synced = try_ntp_sync(stack, tz_hours).await;
        } else {
            println!("[WIFI] DHCP timeout (15s)");
            let _ = RADIO_EVT.try_send(RadioEvt::NtpStatus("DHCP timeout"));
        }

        // Stay connected and service NTP retries, manual NTP syncs, SmartHome HTTP, and BLE toggles
        let mut ntp_retry_count: u8 = 0;
        loop {
            let retry_wait = if !ntp_synced && ntp_retry_count < 4 {
                Duration::from_secs(10)
            } else {
                Duration::from_secs(3600)
            };

            match select(Timer::after(retry_wait), RADIO_CMD.receive()).await {
                Either::First(()) => {
                    if !ntp_synced && stack.config_v4().is_some() {
                        ntp_retry_count += 1;
                        ntp_synced = try_ntp_sync(stack, tz_hours).await;
                    }
                }
                Either::Second(cmd) => match cmd {
                    RadioCmd::DisconnectWifi => {
                        break;
                    }
                    RadioCmd::ConnectWifi {
                        ssid: new_ssid,
                        pass: new_pass,
                        tz_hours: new_tz,
                    } => {
                        tz_hours = new_tz;
                        // Reconnect with updated credentials
                        let _ = wifi_ctrl.disconnect_async().await;
                        let auth = if new_pass.is_empty() {
                            AuthMethod::None
                        } else {
                            AuthMethod::WpaWpa2Personal
                        };
                        let cfg = ClientConfig::default()
                            .with_ssid(new_ssid)
                            .with_password(new_pass)
                            .with_auth_method(auth);
                        let _ = wifi_ctrl.set_config(&ModeConfig::Client(cfg));
                        let _ = RADIO_EVT.try_send(RadioEvt::WifiState(WifiState::Connecting));
                        match with_timeout(Duration::from_secs(12), wifi_ctrl.connect_async()).await
                        {
                            Ok(Ok(())) => {
                                let _ =
                                    RADIO_EVT.try_send(RadioEvt::WifiState(WifiState::Connected));
                                ntp_synced = false;
                                ntp_retry_count = 0;
                            }
                            _ => {
                                let _ = RADIO_EVT.try_send(RadioEvt::WifiState(WifiState::Error));
                                break;
                            }
                        }
                    }
                    RadioCmd::SyncNtp { tz_hours: new_tz } => {
                        tz_hours = new_tz;
                        if stack.config_v4().is_some() {
                            ntp_synced = try_ntp_sync(stack, tz_hours).await;
                        } else {
                            let _ = RADIO_EVT.try_send(RadioEvt::NtpStatus("No DHCP lease"));
                        }
                    }
                    RadioCmd::HttpRequest { idx, url, method } => {
                        if stack.config_v4().is_none() {
                            let _ = RADIO_EVT.try_send(RadioEvt::HttpResult {
                                idx,
                                text: String::from("NO IP"),
                                ok: false,
                            });
                            continue;
                        }
                        let res = match method {
                            HttpMethod::Get => http::http_get(stack, &url).await,
                            HttpMethod::Post => http::http_post(stack, &url, "{}").await,
                        };
                        match res {
                            Ok(resp) => {
                                let ok = resp.status >= 200 && resp.status < 300;
                                let text = alloc::format!("HTTP {}", resp.status);
                                let _ = RADIO_EVT.try_send(RadioEvt::HttpResult { idx, text, ok });
                            }
                            Err(()) => {
                                let _ = RADIO_EVT.try_send(RadioEvt::HttpResult {
                                    idx,
                                    text: String::from("ERR"),
                                    ok: false,
                                });
                            }
                        }
                    }
                    other => {
                        handle_ble_only_cmd(radio, ble_conn, other);
                    }
                },
            }
        }

        let _ = wifi_ctrl.disconnect_async().await;
        let _ = wifi_ctrl.stop();
        println!("[WIFI] Stopped");
        let _ = RADIO_EVT.try_send(RadioEvt::WifiState(WifiState::Disconnected));
    };

    let _ = select(runner.run(), control).await;
}

fn handle_ble_only_cmd<'r>(
    radio: &'r esp_radio::Controller<'r>,
    ble_conn: &mut Option<BleConnector<'r>>,
    cmd: RadioCmd,
) {
    match cmd {
        RadioCmd::StartBle { battery_pct } => {
            if ble_conn.is_none() {
                let bt_ref = unsafe { BT::steal() };
                match BleConnector::new(radio, bt_ref, esp_radio::ble::Config::default()) {
                    Ok(mut conn) => {
                        if ble::start_advertising(&mut conn, battery_pct).is_ok() {
                            *ble_conn = Some(conn);
                            let _ = RADIO_EVT.try_send(RadioEvt::BleState(true));
                            println!("[BLE] Advertising ON (coex)");
                        } else {
                            let _ = RADIO_EVT.try_send(RadioEvt::BleState(false));
                        }
                    }
                    Err(_) => {
                        let _ = RADIO_EVT.try_send(RadioEvt::BleState(false));
                    }
                }
            }
        }
        RadioCmd::StopBle => {
            if let Some(mut conn) = ble_conn.take() {
                let _ = ble::stop_advertising(&mut conn);
                println!("[BLE] Advertising OFF");
            }
            let _ = RADIO_EVT.try_send(RadioEvt::BleState(false));
        }
        _ => {}
    }
}

/// Robust NTP client: resolves pool.ntp.org / time.cloudflare.com via DNS,
/// then falls back to public anycast IPs, with retries to overcome first-packet ARP drops.
async fn try_ntp_sync(stack: Stack<'_>, tz_hours: i8) -> bool {
    let _ = RADIO_EVT.try_send(RadioEvt::NtpStatus("Syncing NTP..."));

    let mut targets: [Option<Ipv4Address>; 6] = [None; 6];
    let mut count = 0usize;

    // 1) DNS lookup for standard pools (works globally even if a single vendor is blocked)
    for host in ["pool.ntp.org", "time.cloudflare.com"] {
        if let Ok(Ok(addrs)) =
            with_timeout(Duration::from_secs(3), stack.dns_query(host, DnsQueryType::A)).await
        {
            for addr in addrs {
                let IpAddress::Ipv4(v4) = addr;
                if count < targets.len() {
                    targets[count] = Some(v4);
                    count += 1;
                    break;
                }
            }
        }
    }

    // 2) Direct fallback IPs (Cloudflare, Google, NIST)
    let fallbacks = [
        Ipv4Address::new(162, 159, 200, 1),   // time.cloudflare.com
        Ipv4Address::new(216, 239, 35, 0),    // time1.google.com
        Ipv4Address::new(216, 239, 35, 4),    // time2.google.com
        Ipv4Address::new(129, 6, 15, 28),     // time-a-g.nist.gov
    ];
    for ip in fallbacks {
        if count < targets.len() {
            targets[count] = Some(ip);
            count += 1;
        }
    }

    let mut rx_meta = [PacketMetadata::EMPTY; 2];
    let mut rx_buf = [0u8; 256];
    let mut tx_meta = [PacketMetadata::EMPTY; 2];
    let mut tx_buf = [0u8; 256];

    let mut socket = UdpSocket::new(stack, &mut rx_meta, &mut rx_buf, &mut tx_meta, &mut tx_buf);
    if socket.bind(0).is_err() {
        let _ = RADIO_EVT.try_send(RadioEvt::NtpStatus("UDP bind error"));
        return false;
    }

    let mut req = [0u8; 48];
    req[0] = 0x23; // LI=0, VN=4, Mode=3 (client)

    for target in targets.iter().flatten() {
        // Send up to 2 attempts per server (attempt 1 warms ARP if gateway wasn't cached yet)
        for attempt in 0..2 {
            if socket.send_to(&req, (*target, 123)).await.is_err() {
                Timer::after(Duration::from_millis(250)).await;
                continue;
            }
            let timeout_ms = if attempt == 0 { 1800 } else { 3000 };
            let mut resp = [0u8; 48];
            if let Ok(Ok((len, _))) =
                with_timeout(Duration::from_millis(timeout_ms), socket.recv_from(&mut resp)).await
            {
                if len >= 48 {
                    let ntp_secs =
                        u32::from_be_bytes([resp[40], resp[41], resp[42], resp[43]]);
                    if ntp_secs < 2_208_988_800 {
                        continue;
                    }
                    let unix_secs = (ntp_secs - 2_208_988_800) as i64;
                    let local_secs = unix_secs + (tz_hours as i64) * 3600;
                    if local_secs < 0 {
                        continue;
                    }
                    let time_of_day = (local_secs % 86400) as u32;
                    let hours = (time_of_day / 3600) as u8;
                    let minutes = ((time_of_day % 3600) / 60) as u8;
                    let seconds = (time_of_day % 60) as u8;
                    let total_days = (local_secs / 86400) as i32;
                    let (year, month, day) = days_to_date(total_days);

                    println!(
                        "[NTP] Synced from {}: {:02}:{:02}:{:02} {:02}/{:02}/{} (UTC{:+})",
                        target, hours, minutes, seconds, day, month, year, tz_hours
                    );
                    let _ = RADIO_EVT.try_send(RadioEvt::NtpTime {
                        year: year.saturating_sub(2000) as u8,
                        month: month as u8,
                        day: day as u8,
                        hours,
                        minutes,
                        seconds,
                    });
                    let _ = RADIO_EVT.try_send(RadioEvt::NtpStatus("Time synced!"));
                    return true;
                }
            }
        }
    }

    println!("[NTP] All servers timed out");
    let _ = RADIO_EVT.try_send(RadioEvt::NtpStatus("NTP timeout (retrying)"));
    false
}

fn days_to_date(days_since_epoch: i32) -> (u32, u32, u32) {
    let mut y = 1970i32;
    let mut remaining = days_since_epoch;
    loop {
        let days_in_year = if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) {
            366
        } else {
            365
        };
        if remaining < days_in_year {
            break;
        }
        remaining -= days_in_year;
        y += 1;
    }
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let month_days = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let mut m = 0;
    while m < 12 && remaining >= month_days[m] {
        remaining -= month_days[m];
        m += 1;
    }
    (y as u32, (m + 1) as u32, (remaining + 1) as u32)
}
