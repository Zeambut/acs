use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VideoCodec {
    H264,
    H265,
    Av1,
}

impl VideoCodec {
    pub const CODEC_ID_H264: u32 = 0x6832_3634; // "h264"
    pub const CODEC_ID_H265: u32 = 0x6832_3635; // "h265"
    pub const CODEC_ID_AV1: u32 = 0x0061_7631; // "\0av1"

    pub fn as_arg(self) -> &'static str {
        match self {
            Self::H264 => "h264",
            Self::H265 => "h265",
            Self::Av1 => "av1",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::H264 => "H.264",
            Self::H265 => "H.265",
            Self::Av1 => "AV1",
        }
    }

    pub fn codec_id(self) -> u32 {
        match self {
            Self::H264 => Self::CODEC_ID_H264,
            Self::H265 => Self::CODEC_ID_H265,
            Self::Av1 => Self::CODEC_ID_AV1,
        }
    }

    pub fn from_codec_id(id: u32) -> Option<Self> {
        match id {
            Self::CODEC_ID_H264 => Some(Self::H264),
            Self::CODEC_ID_H265 => Some(Self::H265),
            Self::CODEC_ID_AV1 => Some(Self::Av1),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioCodec {
    Opus,
    Aac,
    Flac,
    Raw,
}

impl AudioCodec {
    pub const CODEC_ID_OPUS: u32 = 0x6f70_7573; // "opus"
    pub const CODEC_ID_AAC: u32 = 0x0061_6163; // "\0aac"
    pub const CODEC_ID_FLAC: u32 = 0x666c_6163; // "flac"
    pub const CODEC_ID_RAW: u32 = 0x0072_6177; // "\0raw"

    pub fn as_arg(self) -> &'static str {
        match self {
            Self::Opus => "opus",
            Self::Aac => "aac",
            Self::Flac => "flac",
            Self::Raw => "raw",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Opus => "Opus",
            Self::Aac => "AAC",
            Self::Flac => "FLAC",
            Self::Raw => "Raw",
        }
    }

    pub fn codec_id(self) -> u32 {
        match self {
            Self::Opus => Self::CODEC_ID_OPUS,
            Self::Aac => Self::CODEC_ID_AAC,
            Self::Flac => Self::CODEC_ID_FLAC,
            Self::Raw => Self::CODEC_ID_RAW,
        }
    }

    pub fn from_codec_id(id: u32) -> Option<Self> {
        match id {
            Self::CODEC_ID_OPUS => Some(Self::Opus),
            Self::CODEC_ID_AAC => Some(Self::Aac),
            Self::CODEC_ID_FLAC => Some(Self::Flac),
            Self::CODEC_ID_RAW => Some(Self::Raw),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionConfig {
    pub max_size: u32,
    pub video_bit_rate: u32,
    pub max_fps: u32,
    pub video_codec: VideoCodec,
    pub audio_enabled: bool,
    pub audio_codec: AudioCodec,
    pub turn_screen_off: bool,
    pub stay_awake: bool,
    pub clipboard_sync: bool,
    pub hid_mode: bool,
    pub gamepad_enabled: bool,
    pub virtual_cam_enabled: bool,
    pub display_id: u32,
    pub virtual_display: Option<String>,
    pub control_enabled: bool,
    pub socket_name: String,
    pub local_port: u16,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            max_size: 1280,
            video_bit_rate: 8_000_000,
            max_fps: 60,
            video_codec: VideoCodec::H264,
            audio_enabled: true,
            audio_codec: AudioCodec::Opus,
            turn_screen_off: false,
            stay_awake: true,
            clipboard_sync: true,
            hid_mode: false,
            gamepad_enabled: true,
            virtual_cam_enabled: false,
            display_id: 0,
            virtual_display: None,
            control_enabled: true,
            socket_name: crate::DEFAULT_SOCKET_NAME.to_string(),
            local_port: 27183,
        }
    }
}

impl SessionConfig {
    pub fn to_server_args(&self) -> Vec<String> {
        let mut args = vec![
            crate::SCRCPY_SERVER_VERSION.to_string(),
            "tunnel_forward=true".to_string(),
            "send_device_meta=true".to_string(),
            "send_codec_meta=true".to_string(),
            "send_frame_meta=true".to_string(),
            "send_dummy_byte=true".to_string(),
            "cleanup=true".to_string(),
            format!("socket_name={}", self.socket_name),
            format!("video_codec={}", self.video_codec.as_arg()),
            format!("video_bit_rate={}", self.video_bit_rate),
            format!("audio={}", self.audio_enabled),
            format!("audio_codec={}", self.audio_codec.as_arg()),
            format!("control={}", self.control_enabled),
            format!("stay_awake={}", self.stay_awake),
            format!("clipboard_autosync={}", self.clipboard_sync),
        ];
        if self.video_codec == VideoCodec::H264 {
            args.push("video_codec_options=profile=1,i-frame-interval=1".to_string());
        } else {
            args.push("video_codec_options=i-frame-interval=1".to_string());
        }
        if self.max_size > 0 {
            args.push(format!("max_size={}", self.max_size));
        }
        if self.max_fps > 0 {
            args.push(format!("max_fps={}", self.max_fps));
        }
        if let Some(ref vd) = self.virtual_display {
            args.push(format!("new_display={vd}"));
        } else if self.display_id > 0 {
            args.push(format!("display_id={}", self.display_id));
        }
        args
    }
}
