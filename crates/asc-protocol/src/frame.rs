use bytes::{Buf, BufMut, BytesMut};

use crate::ProtocolError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum MediaStreamKind {
    Video = 1,
    Audio = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MediaPacketHeader {
    pub pts_us: u64,
    pub is_config: bool,
    pub is_keyframe: bool,
    pub size: u32,
}

impl MediaPacketHeader {
    pub const WIRE_SIZE: usize = 12;
    pub const FLAG_CONFIG: u64 = 1 << 63;
    pub const FLAG_KEYFRAME: u64 = 1 << 62;
    pub const PTS_MASK: u64 = 0x3FFF_FFFF_FFFF_FFFF;

    pub fn encode(&self) -> [u8; Self::WIRE_SIZE] {
        let mut buf = BytesMut::with_capacity(Self::WIRE_SIZE);
        let mut pts_and_flags = self.pts_us & Self::PTS_MASK;
        if self.is_config {
            pts_and_flags |= Self::FLAG_CONFIG;
        }
        if self.is_keyframe {
            pts_and_flags |= Self::FLAG_KEYFRAME;
        }
        buf.put_u64(pts_and_flags);
        buf.put_u32(self.size);
        let mut out = [0u8; Self::WIRE_SIZE];
        out.copy_from_slice(&buf);
        out
    }

    pub fn decode(mut data: &[u8]) -> Result<Self, ProtocolError> {
        if data.len() < Self::WIRE_SIZE {
            return Err(ProtocolError::Incomplete {
                needed: Self::WIRE_SIZE,
                available: data.len(),
            });
        }
        let pts_and_flags = data.get_u64();
        let size = data.get_u32();
        Ok(Self {
            pts_us: pts_and_flags & Self::PTS_MASK,
            is_config: (pts_and_flags & Self::FLAG_CONFIG) != 0,
            is_keyframe: (pts_and_flags & Self::FLAG_KEYFRAME) != 0,
            size,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_media_header() {
        let hdr = MediaPacketHeader {
            pts_us: 123_456_789,
            is_config: true,
            is_keyframe: false,
            size: 4096,
        };
        let bytes = hdr.encode();
        let decoded = MediaPacketHeader::decode(&bytes).unwrap();
        assert_eq!(hdr, decoded);
    }
}
