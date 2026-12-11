use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConnectionKind {
    Usb,
    TcpIp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeviceState {
    Online,
    Unauthorized,
    Offline,
    Unknown,
}

impl DeviceState {
    pub fn parse(raw: &str) -> Self {
        match raw {
            "device" => Self::Online,
            "unauthorized" => Self::Unauthorized,
            "offline" => Self::Offline,
            _ => Self::Unknown,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Online => "Siap",
            Self::Unauthorized => "Izinkan USB Debugging",
            Self::Offline => "Offline",
            Self::Unknown => "Tidak dikenal",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AndroidDevice {
    pub serial: String,
    pub state: DeviceState,
    pub connection: ConnectionKind,
    pub model: Option<String>,
    pub product: Option<String>,
    pub device: Option<String>,
}

impl AndroidDevice {
    pub fn display_name(&self) -> String {
        if let Some(ref model) = self.model {
            model.replace('_', " ")
        } else {
            self.serial.clone()
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DeviceBatteryInfo {
    pub level: u8,
    pub temperature_c: f32,
    pub charging: bool,
}

impl DeviceBatteryInfo {
    pub fn parse_dumpsys(output: &str) -> Option<Self> {
        let mut level: Option<u8> = None;
        let mut temp_tenths: Option<i32> = None;
        let mut charging = false;
        for line in output.lines() {
            let t = line.trim();
            if let Some(v) = t.strip_prefix("level:") {
                level = v.trim().parse::<u8>().ok();
            } else if let Some(v) = t.strip_prefix("temperature:") {
                temp_tenths = v.trim().parse::<i32>().ok();
            } else if let Some(v) = t.strip_prefix("AC powered:") {
                if v.trim() == "true" {
                    charging = true;
                }
            } else if let Some(v) = t.strip_prefix("USB powered:") {
                if v.trim() == "true" {
                    charging = true;
                }
            } else if let Some(v) = t.strip_prefix("Wireless powered:") {
                if v.trim() == "true" {
                    charging = true;
                }
            }
        }
        Some(Self {
            level: level?,
            temperature_c: temp_tenths.unwrap_or(0) as f32 / 10.0,
            charging,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteFileEntry {
    pub remote_path: String,
    pub name: String,
    pub folder: String,
}

pub fn parse_devices_output(output: &str) -> Vec<AndroidDevice> {
    let mut devices = Vec::new();
    for line in output.lines().skip(1) {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('*') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(serial) = parts.next() else {
            continue;
        };
        let Some(state_str) = parts.next() else {
            continue;
        };

        let mut model = None;
        let mut product = None;
        let mut device = None;

        for token in parts {
            if let Some((k, v)) = token.split_once(':') {
                match k {
                    "model" => model = Some(v.to_string()),
                    "product" => product = Some(v.to_string()),
                    "device" => device = Some(v.to_string()),
                    _ => {}
                }
            }
        }

        let connection = if serial.contains(':') {
            ConnectionKind::TcpIp
        } else {
            ConnectionKind::Usb
        };

        devices.push(AndroidDevice {
            serial: serial.to_string(),
            state: DeviceState::parse(state_str),
            connection,
            model,
            product,
            device,
        });
    }
    devices
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MdnsService {
    pub instance_name: String,
    pub service_type: String,
    pub address: String,
}

impl MdnsService {
    pub fn is_connectable(&self) -> bool {
        self.service_type == "_adb-tls-connect._tcp" || self.service_type == "_adb._tcp"
    }
}

pub fn parse_mdns_services(output: &str) -> Vec<MdnsService> {
    let mut services = Vec::new();
    for line in output.lines().skip(1) {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('*') {
            continue;
        }
        let parts: Vec<&str> = trimmed.split_whitespace().collect();
        if parts.len() >= 3 {
            services.push(MdnsService {
                instance_name: parts[0].to_string(),
                service_type: parts[1].to_string(),
                address: parts[2].to_string(),
            });
        }
    }
    services
}

pub fn parse_ip_route_src(output: &str) -> Option<String> {
    for line in output.lines() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        for pair in tokens.windows(2) {
            if pair[0] == "src" && pair[1].contains('.') && !pair[1].starts_with("127.") {
                return Some(pair[1].to_string());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_usb_and_tcpip_devices() {
        let sample = "\
List of devices attached
R58N123456A            device product:a52sxq model:SM_A528B device:a52sxq transport_id:1
192.168.1.42:5555      device product:panther model:Pixel_7 device:panther transport_id:2
emulator-5554          unauthorized transport_id:3
";
        let list = parse_devices_output(sample);
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].connection, ConnectionKind::Usb);
        assert_eq!(list[0].display_name(), "SM A528B");
        assert_eq!(list[1].connection, ConnectionKind::TcpIp);
        assert_eq!(list[1].state, DeviceState::Online);
        assert_eq!(list[2].state, DeviceState::Unauthorized);
    }

    #[test]
    fn parses_mdns_wireless_services() {
        let sample = "\
List of discovered mdns services
adb-10DF87054Q0021R-TJMDmI\t_adb._tcp\t192.168.100.205:5555
adb-10DF87054Q0021R-TJMDmI\t_adb-tls-connect._tcp\t192.168.100.205:38395
";
        let svcs = parse_mdns_services(sample);
        assert_eq!(svcs.len(), 2);
        assert!(svcs[0].is_connectable());
        assert_eq!(svcs[1].address, "192.168.100.205:38395");
    }
}
