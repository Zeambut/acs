use std::time::Duration;

use asc_hid::{
    GAMEPAD_REPORT_DESC, KEYBOARD_REPORT_DESC, MOUSE_REPORT_DESC, UHID_ID_GAMEPAD,
    UHID_ID_KEYBOARD, UHID_ID_MOUSE,
};
use nusb::Interface;
use nusb::transfer::{Control, ControlType, Recipient};
use tracing::{info, warn};

const ACCESSORY_GET_PROTOCOL: u8 = 51;
const ACCESSORY_REGISTER_HID: u8 = 54;
const ACCESSORY_UNREGISTER_HID: u8 = 55;
const ACCESSORY_SET_HID_REPORT_DESC: u8 = 56;
const ACCESSORY_SEND_HID_EVENT: u8 = 57;

const USB_TIMEOUT: Duration = Duration::from_millis(500);

const ANDROID_VIDS: &[u16] = &[
    0x18D1, // Google
    0x04E8, // Samsung
    0x2717, // Xiaomi
    0x2A70, // OnePlus
    0x22D9, // Oppo / Realme
    0x2D95, // Vivo
    0x22B8, // Motorola
    0x0FCE, // Sony
    0x0B05, // ASUS
    0x12D1, // Huawei
    0x1004, // LG
    0x2E04, // Nothing
    0x05C6, // Qualcomm
    0x0E8D, // MediaTek
];

#[derive(Debug, thiserror::Error)]
pub enum OtgError {
    #[error("USB enumeration failed: {0}")]
    Enumerate(String),

    #[error("no Android USB device found for OTG mode")]
    DeviceNotFound,

    #[error("failed to open USB device (ensure WinUSB driver is available on Windows): {0}")]
    Open(String),

    #[error("USB control transfer failed: {0}")]
    Transfer(String),

    #[error("device does not support AOAv2 HID (protocol version {0} < 2)")]
    UnsupportedAoaVersion(u16),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OtgDeviceInfo {
    pub vendor_id: u16,
    pub product_id: u16,
    pub product_name: String,
    pub serial_number: Option<String>,
}

pub fn list_android_usb_devices() -> Result<Vec<OtgDeviceInfo>, OtgError> {
    let iter = nusb::list_devices().map_err(|e| OtgError::Enumerate(e.to_string()))?;
    let mut found = Vec::new();
    for info in iter {
        if ANDROID_VIDS.contains(&info.vendor_id()) {
            let product_name = info
                .product_string()
                .map(|s| s.to_string())
                .unwrap_or_else(|| format!("Android USB ({:04x}:{:04x})", info.vendor_id(), info.product_id()));
            found.push(OtgDeviceInfo {
                vendor_id: info.vendor_id(),
                product_id: info.product_id(),
                product_name,
                serial_number: info.serial_number().map(|s| s.to_string()),
            });
        }
    }
    Ok(found)
}

pub struct OtgSession {
    interface: Interface,
    registered_ids: Vec<u16>,
    pub info: OtgDeviceInfo,
}

impl OtgSession {
    pub fn open(
        vendor_id: u16,
        product_id: u16,
        enable_keyboard: bool,
        enable_mouse: bool,
        enable_gamepad: bool,
    ) -> Result<Self, OtgError> {
        let dev_info = nusb::list_devices()
            .map_err(|e| OtgError::Enumerate(e.to_string()))?
            .find(|d| d.vendor_id() == vendor_id && d.product_id() == product_id)
            .ok_or(OtgError::DeviceNotFound)?;

        let summary = OtgDeviceInfo {
            vendor_id,
            product_id,
            product_name: dev_info
                .product_string()
                .map(|s| s.to_string())
                .unwrap_or_else(|| format!("Android OTG ({vendor_id:04x}:{product_id:04x})")),
            serial_number: dev_info.serial_number().map(|s| s.to_string()),
        };

        let device = dev_info
            .open()
            .map_err(|e| OtgError::Open(e.to_string()))?;

        let interface = device
            .claim_interface(0)
            .map_err(|e| OtgError::Open(e.to_string()))?;

        let version = query_aoa_version(&interface)?;
        if version < 2 {
            return Err(OtgError::UnsupportedAoaVersion(version));
        }

        let mut session = Self {
            interface,
            registered_ids: Vec::new(),
            info: summary,
        };

        if enable_keyboard {
            session.register_hid(UHID_ID_KEYBOARD, KEYBOARD_REPORT_DESC)?;
        }
        if enable_mouse {
            session.register_hid(UHID_ID_MOUSE, MOUSE_REPORT_DESC)?;
        }
        if enable_gamepad {
            session.register_hid(UHID_ID_GAMEPAD, GAMEPAD_REPORT_DESC)?;
        }

        info!(
            device = %session.info.product_name,
            aoa_version = version,
            "OTG AOAv2 HID session active"
        );
        Ok(session)
    }

    fn register_hid(&mut self, id: u16, report_desc: &[u8]) -> Result<(), OtgError> {
        control_out(
            &self.interface,
            ACCESSORY_REGISTER_HID,
            id,
            report_desc.len() as u16,
            &[],
        )?;

        let mut offset = 0usize;
        while offset < report_desc.len() {
            let end = (offset + 63).min(report_desc.len());
            control_out(
                &self.interface,
                ACCESSORY_SET_HID_REPORT_DESC,
                id,
                offset as u16,
                &report_desc[offset..end],
            )?;
            offset = end;
        }

        self.registered_ids.push(id);
        Ok(())
    }

    pub fn send_hid_event(&self, id: u16, report: &[u8]) -> Result<(), OtgError> {
        control_out(&self.interface, ACCESSORY_SEND_HID_EVENT, id, 0, report)
    }

    pub fn close(mut self) {
        self.unregister_all();
    }

    fn unregister_all(&mut self) {
        for id in self.registered_ids.drain(..) {
            if let Err(err) = control_out(&self.interface, ACCESSORY_UNREGISTER_HID, id, 0, &[]) {
                warn!(id, "AOAv2 unregister HID warning: {err}");
            }
        }
    }
}

impl Drop for OtgSession {
    fn drop(&mut self) {
        self.unregister_all();
    }
}

fn query_aoa_version(interface: &Interface) -> Result<u16, OtgError> {
    let mut buf = [0u8; 2];
    let n = interface
        .control_in_blocking(
            Control {
                control_type: ControlType::Vendor,
                recipient: Recipient::Device,
                request: ACCESSORY_GET_PROTOCOL,
                value: 0,
                index: 0,
            },
            &mut buf,
            USB_TIMEOUT,
        )
        .map_err(|e| OtgError::Transfer(e.to_string()))?;

    if n < 2 {
        return Err(OtgError::UnsupportedAoaVersion(0));
    }
    Ok(u16::from_le_bytes(buf))
}

fn control_out(
    interface: &Interface,
    request: u8,
    value: u16,
    index: u16,
    data: &[u8],
) -> Result<(), OtgError> {
    interface
        .control_out_blocking(
            Control {
                control_type: ControlType::Vendor,
                recipient: Recipient::Device,
                request,
                value,
                index,
            },
            data,
            USB_TIMEOUT,
        )
        .map_err(|e| OtgError::Transfer(e.to_string()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_major_android_vendor_ids() {
        assert!(ANDROID_VIDS.contains(&0x18D1)); // Google
        assert!(ANDROID_VIDS.contains(&0x04E8)); // Samsung
        assert!(ANDROID_VIDS.contains(&0x2717)); // Xiaomi
    }
}
