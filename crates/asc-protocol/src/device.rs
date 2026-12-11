use bytes::Buf;

use crate::ProtocolError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceHandshake {
    pub device_name: String,
    pub codec_id: u32,
    pub width: u16,
    pub height: u16,
}

impl DeviceHandshake {
    pub const WIRE_SIZE: usize = 77;

    pub fn decode(mut data: &[u8]) -> Result<Self, ProtocolError> {
        if data.len() < Self::WIRE_SIZE {
            return Err(ProtocolError::Incomplete {
                needed: Self::WIRE_SIZE,
                available: data.len(),
            });
        }
        let _dummy = data.get_u8();
        let mut name_buf = [0u8; 64];
        data.copy_to_slice(&mut name_buf);
        let end = name_buf.iter().position(|&b| b == 0).unwrap_or(64);
        let device_name = String::from_utf8_lossy(&name_buf[..end]).into_owned();
        let codec_id = data.get_u32();
        let width = data.get_u32() as u16;
        let height = data.get_u32() as u16;

        Ok(Self {
            device_name,
            codec_id,
            width,
            height,
        })
    }

    pub fn codec(&self) -> Option<crate::VideoCodec> {
        crate::VideoCodec::from_codec_id(self.codec_id)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioHandshake {
    pub sample_rate: u32,
    pub channels: u16,
    pub codec_id: u32,
}

impl AudioHandshake {
    pub const WIRE_SIZE: usize = 4;
    pub const CODEC_RAW: u32 = crate::AudioCodec::CODEC_ID_RAW;
    pub const CODEC_OPUS: u32 = crate::AudioCodec::CODEC_ID_OPUS;
    pub const CODEC_AAC: u32 = crate::AudioCodec::CODEC_ID_AAC;
    pub const CODEC_FLAC: u32 = crate::AudioCodec::CODEC_ID_FLAC;

    pub fn decode(mut data: &[u8]) -> Result<Self, ProtocolError> {
        if data.len() < Self::WIRE_SIZE {
            return Err(ProtocolError::Incomplete {
                needed: Self::WIRE_SIZE,
                available: data.len(),
            });
        }
        let codec_id = data.get_u32();
        Ok(Self {
            sample_rate: 48_000,
            channels: 2,
            codec_id,
        })
    }

    pub fn is_enabled(self) -> bool {
        self.codec_id != 0 && self.codec_id != 1
    }

    pub fn codec(self) -> Option<crate::AudioCodec> {
        crate::AudioCodec::from_codec_id(self.codec_id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceMessage {
    ClipboardChanged { text: String },
    AckClipboard { sequence: u64 },
    UhidOutput { id: u16, data: Vec<u8> },
}

pub mod device_msg_type {
    pub const CLIPBOARD_CHANGED: u8 = 0x00;
    pub const ACK_CLIPBOARD: u8 = 0x01;
    pub const UHID_OUTPUT: u8 = 0x02;
}
