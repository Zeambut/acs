use bytes::{Buf, BufMut, BytesMut};

use crate::ProtocolError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum AndroidKeyAction {
    Down = 0,
    Up = 1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum AndroidMotionAction {
    Down = 0,
    Up = 1,
    Move = 2,
    Cancel = 3,
    HoverMove = 7,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ScreenPowerMode {
    Off = 0,
    Normal = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum CopyKey {
    None = 0,
    Copy = 1,
    Cut = 2,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ControlMessage {
    InjectKeycode {
        action: AndroidKeyAction,
        keycode: u32,
        repeat: u32,
        metastate: u32,
    },
    InjectText { text: String },
    InjectTouch {
        action: AndroidMotionAction,
        pointer_id: u64,
        x: i32,
        y: i32,
        screen_width: u16,
        screen_height: u16,
        pressure: f32,
        action_button: u32,
        buttons: u32,
    },
    InjectScroll {
        x: i32,
        y: i32,
        screen_width: u16,
        screen_height: u16,
        hscroll: i32,
        vscroll: i32,
        buttons: u32,
    },
    BackOrScreenOn { action: AndroidKeyAction },
    SetScreenPowerMode { mode: ScreenPowerMode },
    GetClipboard { copy_key: CopyKey },
    SetClipboard {
        sequence: u64,
        paste: bool,
        text: String,
    },
    UpdateVideoQuality { bit_rate: u32, max_fps: u32 },
    UhidCreate {
        id: u16,
        vendor_id: u16,
        product_id: u16,
        name: String,
        report_desc: Vec<u8>,
    },
    UhidInput { id: u16, data: Vec<u8> },
    UhidDestroy { id: u16 },
}

pub mod msg_type {
    pub const INJECT_KEYCODE: u8 = 0;
    pub const INJECT_TEXT: u8 = 1;
    pub const INJECT_TOUCH: u8 = 2;
    pub const INJECT_SCROLL: u8 = 3;
    pub const BACK_OR_SCREEN_ON: u8 = 4;
    pub const GET_CLIPBOARD: u8 = 7;
    pub const SET_CLIPBOARD: u8 = 8;
    pub const SET_DISPLAY_POWER: u8 = 9;
    pub const UHID_CREATE: u8 = 12;
    pub const UHID_INPUT: u8 = 13;
    pub const UHID_DESTROY: u8 = 14;
}

impl ControlMessage {
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let mut buf = BytesMut::with_capacity(64);
        match self {
            Self::InjectKeycode {
                action,
                keycode,
                repeat,
                metastate,
            } => {
                buf.put_u8(msg_type::INJECT_KEYCODE);
                buf.put_u8(*action as u8);
                buf.put_u32(*keycode);
                buf.put_u32(*repeat);
                buf.put_u32(*metastate);
            }
            Self::InjectText { text } => {
                let bytes = text.as_bytes();
                if bytes.len() > u32::MAX as usize {
                    return Err(ProtocolError::PayloadTooLarge(bytes.len()));
                }
                buf.put_u8(msg_type::INJECT_TEXT);
                buf.put_u32(bytes.len() as u32);
                buf.put_slice(bytes);
            }
            Self::InjectTouch {
                action,
                pointer_id,
                x,
                y,
                screen_width,
                screen_height,
                pressure,
                action_button,
                buttons,
            } => {
                let p = (pressure.clamp(0.0, 1.0) * u16::MAX as f32).round() as u16;
                buf.put_u8(msg_type::INJECT_TOUCH);
                buf.put_u8(*action as u8);
                buf.put_u64(*pointer_id);
                buf.put_i32(*x);
                buf.put_i32(*y);
                buf.put_u16(*screen_width);
                buf.put_u16(*screen_height);
                buf.put_u16(p);
                buf.put_u32(*action_button);
                buf.put_u32(*buttons);
            }
            Self::InjectScroll {
                x,
                y,
                screen_width,
                screen_height,
                hscroll,
                vscroll,
                buttons,
            } => {
                let hs = (*hscroll * 2048).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
                let vs = (*vscroll * 2048).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
                buf.put_u8(msg_type::INJECT_SCROLL);
                buf.put_i32(*x);
                buf.put_i32(*y);
                buf.put_u16(*screen_width);
                buf.put_u16(*screen_height);
                buf.put_i16(hs);
                buf.put_i16(vs);
                buf.put_u32(*buttons);
            }
            Self::BackOrScreenOn { action } => {
                buf.put_u8(msg_type::BACK_OR_SCREEN_ON);
                buf.put_u8(*action as u8);
            }
            Self::SetScreenPowerMode { mode } => {
                buf.put_u8(msg_type::SET_DISPLAY_POWER);
                buf.put_u8(u8::from(*mode != ScreenPowerMode::Off));
            }
            Self::GetClipboard { copy_key } => {
                buf.put_u8(msg_type::GET_CLIPBOARD);
                buf.put_u8(*copy_key as u8);
            }
            Self::SetClipboard {
                sequence,
                paste,
                text,
            } => {
                let bytes = text.as_bytes();
                if bytes.len() > 256 * 1024 {
                    return Err(ProtocolError::PayloadTooLarge(bytes.len()));
                }
                buf.put_u8(msg_type::SET_CLIPBOARD);
                buf.put_u64(*sequence);
                buf.put_u8(u8::from(*paste));
                buf.put_u32(bytes.len() as u32);
                buf.put_slice(bytes);
            }
            Self::UpdateVideoQuality { .. } => {
                return Ok(Vec::new());
            }
            Self::UhidCreate {
                id,
                vendor_id,
                product_id,
                name,
                report_desc,
            } => {
                let name_bytes = name.as_bytes();
                if name_bytes.len() > u8::MAX as usize || report_desc.len() > u16::MAX as usize {
                    return Err(ProtocolError::PayloadTooLarge(report_desc.len()));
                }
                buf.put_u8(msg_type::UHID_CREATE);
                buf.put_u16(*id);
                buf.put_u16(*vendor_id);
                buf.put_u16(*product_id);
                buf.put_u8(name_bytes.len() as u8);
                buf.put_slice(name_bytes);
                buf.put_u16(report_desc.len() as u16);
                buf.put_slice(report_desc);
            }
            Self::UhidInput { id, data } => {
                if data.len() > u16::MAX as usize {
                    return Err(ProtocolError::PayloadTooLarge(data.len()));
                }
                buf.put_u8(msg_type::UHID_INPUT);
                buf.put_u16(*id);
                buf.put_u16(data.len() as u16);
                buf.put_slice(data);
            }
            Self::UhidDestroy { id } => {
                buf.put_u8(msg_type::UHID_DESTROY);
                buf.put_u16(*id);
            }
        }
        Ok(buf.to_vec())
    }

    pub fn decode(mut data: &[u8]) -> Result<Self, ProtocolError> {
        if data.is_empty() {
            return Err(ProtocolError::Incomplete {
                needed: 1,
                available: 0,
            });
        }
        let kind = data.get_u8();
        match kind {
            msg_type::INJECT_KEYCODE => {
                ensure_len(data, 13)?;
                let action = match data.get_u8() {
                    0 => AndroidKeyAction::Down,
                    _ => AndroidKeyAction::Up,
                };
                Ok(Self::InjectKeycode {
                    action,
                    keycode: data.get_u32(),
                    repeat: data.get_u32(),
                    metastate: data.get_u32(),
                })
            }
            msg_type::INJECT_TEXT => {
                ensure_len(data, 4)?;
                let len = data.get_u32() as usize;
                ensure_len(data, len)?;
                let text = String::from_utf8(data[..len].to_vec())?;
                Ok(Self::InjectText { text })
            }
            msg_type::INJECT_TOUCH => {
                ensure_len(data, 31)?;
                let action = match data.get_u8() {
                    0 => AndroidMotionAction::Down,
                    1 => AndroidMotionAction::Up,
                    2 => AndroidMotionAction::Move,
                    7 => AndroidMotionAction::HoverMove,
                    _ => AndroidMotionAction::Cancel,
                };
                let pointer_id = data.get_u64();
                let x = data.get_i32();
                let y = data.get_i32();
                let screen_width = data.get_u16();
                let screen_height = data.get_u16();
                let pressure = data.get_u16() as f32 / u16::MAX as f32;
                let action_button = data.get_u32();
                let buttons = data.get_u32();
                Ok(Self::InjectTouch {
                    action,
                    pointer_id,
                    x,
                    y,
                    screen_width,
                    screen_height,
                    pressure,
                    action_button,
                    buttons,
                })
            }
            msg_type::SET_DISPLAY_POWER => {
                ensure_len(data, 1)?;
                let mode = if data.get_u8() == 0 {
                    ScreenPowerMode::Off
                } else {
                    ScreenPowerMode::Normal
                };
                Ok(Self::SetScreenPowerMode { mode })
            }
            msg_type::SET_CLIPBOARD => {
                ensure_len(data, 13)?;
                let sequence = data.get_u64();
                let paste = data.get_u8() != 0;
                let len = data.get_u32() as usize;
                ensure_len(data, len)?;
                let text = String::from_utf8(data[..len].to_vec())?;
                Ok(Self::SetClipboard {
                    sequence,
                    paste,
                    text,
                })
            }
            other => Err(ProtocolError::UnknownMessageType(other)),
        }
    }
}

fn ensure_len(data: &[u8], needed: usize) -> Result<(), ProtocolError> {
    if data.len() < needed {
        Err(ProtocolError::Incomplete {
            needed,
            available: data.len(),
        })
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_keycode_and_clipboard() {
        let msg = ControlMessage::InjectKeycode {
            action: AndroidKeyAction::Down,
            keycode: 66,
            repeat: 0,
            metastate: 1,
        };
        let encoded = msg.encode().unwrap();
        let decoded = ControlMessage::decode(&encoded).unwrap();
        assert_eq!(msg, decoded);

        let clip = ControlMessage::SetClipboard {
            sequence: 42,
            paste: true,
            text: "Halo Android!".into(),
        };
        let encoded = clip.encode().unwrap();
        let decoded = ControlMessage::decode(&encoded).unwrap();
        assert_eq!(clip, decoded);
    }
}
