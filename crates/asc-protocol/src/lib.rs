pub mod config;
pub mod control;
pub mod device;
pub mod frame;

pub use config::{AudioCodec, SessionConfig, VideoCodec};
pub use control::{
    AndroidKeyAction, AndroidMotionAction, ControlMessage, CopyKey, ScreenPowerMode,
};
pub use device::{AudioHandshake, DeviceHandshake, DeviceMessage};
pub use frame::{MediaPacketHeader, MediaStreamKind};

pub const SCRCPY_SERVER_VERSION: &str = "3.3.1";

pub const DEFAULT_SOCKET_NAME: &str = "scrcpy";

#[derive(Debug, thiserror::Error)]
pub enum ProtocolError {
    #[error("unexpected end of buffer: needed {needed} bytes, had {available}")]
    Incomplete { needed: usize, available: usize },

    #[error("unknown message type: 0x{0:02x}")]
    UnknownMessageType(u8),

    #[error("invalid UTF-8 string: {0}")]
    InvalidUtf8(#[from] std::string::FromUtf8Error),

    #[error("payload too large: {0} bytes")]
    PayloadTooLarge(usize),
}
