// WiFi credentials and connection state types.
// Radio initialization is fully lazy so WiFi/BLE draw 0 mA when disabled.

#[derive(Clone)]
pub struct WifiConfig {
    pub ssid: [u8; 32],
    pub ssid_len: usize,
    pub password: [u8; 64],
    pub pass_len: usize,
}

impl WifiConfig {
    pub fn new() -> Self {
        let mut cfg = Self {
            ssid: [0; 32],
            ssid_len: 0,
            password: [0; 64],
            pass_len: 0,
        };
        if let Some(s) = option_env!("WIFI_SSID") {
            cfg.set_ssid(s);
        }
        if let Some(p) = option_env!("WIFI_PASS") {
            cfg.set_password(p);
        }
        cfg
    }

    pub fn set_ssid(&mut self, s: &str) {
        let bytes = s.as_bytes();
        let len = bytes.len().min(32);
        self.ssid[..len].copy_from_slice(&bytes[..len]);
        self.ssid_len = len;
    }

    pub fn set_password(&mut self, p: &str) {
        let bytes = p.as_bytes();
        let len = bytes.len().min(64);
        self.password[..len].copy_from_slice(&bytes[..len]);
        self.pass_len = len;
    }

    pub fn ssid_str(&self) -> &str {
        core::str::from_utf8(&self.ssid[..self.ssid_len]).unwrap_or("")
    }

    pub fn password_str(&self) -> &str {
        core::str::from_utf8(&self.password[..self.pass_len]).unwrap_or("")
    }

    pub fn has_ssid(&self) -> bool {
        self.ssid_len > 0
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WifiState {
    Disconnected,
    Connecting,
    Connected,
    Error,
}
