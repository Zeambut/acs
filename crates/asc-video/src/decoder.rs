use asc_protocol::VideoCodec;
use openh264::OpenH264API;
use openh264::decoder::{Decoder as Oh264Decoder, DecoderConfig};
use openh264::formats::YUVSource;
use tracing::{info, warn};

#[cfg(windows)]
use crate::mf_hw::HwMediaFoundationDecoder;

#[derive(Debug, thiserror::Error)]
pub enum VideoError {
    #[error("failed to initialize video decoder ({0}): {1}")]
    Init(&'static str, String),

    #[error("failed to decode video packet ({0}): {1}")]
    Decode(&'static str, String),

    #[error("unsupported video codec id: 0x{0:08x}")]
    UnsupportedCodec(u32),
}

pub trait VideoDecoder: Send {
    fn name(&self) -> &'static str;

    fn decode_packet(
        &mut self,
        payload: &[u8],
        is_config: bool,
        is_keyframe: bool,
    ) -> Result<Option<(u32, u32, Vec<u8>)>, VideoError>;
}

pub fn create_video_decoder(
    codec_id: u32,
    width: u16,
    height: u16,
) -> Result<Box<dyn VideoDecoder>, VideoError> {
    let codec = VideoCodec::from_codec_id(codec_id).ok_or(VideoError::UnsupportedCodec(codec_id))?;
    match codec {
        VideoCodec::H264 => {
            #[cfg(windows)]
            {
                match HwMediaFoundationDecoder::new(VideoCodec::H264, width, height) {
                    Ok(hw) => {
                        info!("Using Windows Media Foundation H.264 decoder");
                        return Ok(Box::new(hw));
                    }
                    Err(err) => {
                        warn!(
                            "Windows Media Foundation H.264 init failed ({err}), trying Cisco OpenH264 DLL fallback"
                        );
                    }
                }
            }
            #[cfg(not(windows))]
            let _ = (width, height);

            let sw = OpenH264Decoder::new()?;
            info!("Using Cisco OpenH264 (dynamic DLL) H.264 decoder");
            Ok(Box::new(sw))
        }
        VideoCodec::H265 => {
            #[cfg(windows)]
            {
                let hw = HwMediaFoundationDecoder::new(VideoCodec::H265, width, height)?;
                info!("Using Windows Media Foundation H.265/HEVC decoder");
                Ok(Box::new(hw))
            }
            #[cfg(not(windows))]
            {
                let _ = (width, height);
                Err(VideoError::Init(
                    "H265",
                    "H.265/HEVC hardware decoding requires Windows Media Foundation".into(),
                ))
            }
        }
        VideoCodec::Av1 => {
            #[cfg(windows)]
            {
                let hw = HwMediaFoundationDecoder::new(VideoCodec::Av1, width, height)?;
                info!("Using Windows Media Foundation AV1 decoder");
                Ok(Box::new(hw))
            }
            #[cfg(not(windows))]
            {
                let _ = (width, height);
                Err(VideoError::Init(
                    "AV1",
                    "AV1 decoding requires Windows Media Foundation (AV1 Video Extension)".into(),
                ))
            }
        }
    }
}

pub struct OpenH264Decoder {
    decoder: Oh264Decoder,
    config_nal: Vec<u8>,
}

impl OpenH264Decoder {
    pub fn new() -> Result<Self, VideoError> {
        let api = load_cisco_openh264_api()?;
        let decoder = Oh264Decoder::with_api_config(api, DecoderConfig::default())
            .map_err(|e| VideoError::Init("OpenH264", e.to_string()))?;
        Ok(Self {
            decoder,
            config_nal: Vec::new(),
        })
    }
}

/// Dynamically loads Cisco's official prebuilt OpenH264 binary (`openh264-*.dll`)
/// so no H.264 codec source is statically linked into the executable.
fn load_cisco_openh264_api() -> Result<OpenH264API, VideoError> {
    let mut candidates: Vec<std::path::PathBuf> = Vec::new();
    if let Ok(p) = std::env::var("OPENH264_PATH") {
        let p = p.trim();
        if !p.is_empty() {
            candidates.push(std::path::PathBuf::from(p));
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            if let Ok(entries) = std::fs::read_dir(dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                        let lower = name.to_ascii_lowercase();
                        if lower.starts_with("openh264") && lower.ends_with(".dll") {
                            candidates.push(path);
                        }
                    }
                }
            }
        }
    }

    for path in candidates {
        if path.is_file() {
            if let Ok(api) = OpenH264API::from_blob_path(&path) {
                return Ok(api);
            }
        }
    }

    Err(VideoError::Init(
        "OpenH264",
        "Cisco prebuilt OpenH264 DLL not found (place official openh264-*.dll next to asc-app.exe or set OPENH264_PATH)".into(),
    ))
}

impl VideoDecoder for OpenH264Decoder {
    fn name(&self) -> &'static str {
        "OpenH264 (SW)"
    }

    fn decode_packet(
        &mut self,
        payload: &[u8],
        is_config: bool,
        is_keyframe: bool,
    ) -> Result<Option<(u32, u32, Vec<u8>)>, VideoError> {
        if is_config {
            self.config_nal.clear();
            self.config_nal.extend_from_slice(payload);
            let _ = self.decoder.decode(payload);
            return Ok(None);
        }

        let maybe_yuv = if is_keyframe && !self.config_nal.is_empty() {
            let mut combined = Vec::with_capacity(self.config_nal.len() + payload.len());
            combined.extend_from_slice(&self.config_nal);
            combined.extend_from_slice(payload);
            self.decoder
                .decode(&combined)
                .map_err(|e| VideoError::Decode("OpenH264", e.to_string()))?
        } else {
            self.decoder
                .decode(payload)
                .map_err(|e| VideoError::Decode("OpenH264", e.to_string()))?
        };

        let Some(yuv) = maybe_yuv else {
            return Ok(None);
        };

        let (w, h) = yuv.dimensions();
        let (y_stride, u_stride, v_stride) = yuv.strides();
        let bgra = yuv420_to_bgra(
            yuv.y(),
            yuv.u(),
            yuv.v(),
            y_stride,
            u_stride,
            v_stride,
            w,
            h,
        );
        Ok(Some((w as u32, h as u32, bgra)))
    }
}

#[inline(always)]
fn yuv_pixel_to_rgb(y: i32, u: i32, v: i32) -> (u8, u8, u8) {
    let c = (y - 16).max(0) * 298;
    let d = u - 128;
    let e = v - 128;
    let r = ((c + 409 * e + 128) >> 8).clamp(0, 255) as u8;
    let g = ((c - 100 * d - 208 * e + 128) >> 8).clamp(0, 255) as u8;
    let b = ((c + 516 * d + 128) >> 8).clamp(0, 255) as u8;
    (r, g, b)
}

#[allow(clippy::too_many_arguments)]
pub fn yuv420_to_bgra(
    y_plane: &[u8],
    u_plane: &[u8],
    v_plane: &[u8],
    y_stride: usize,
    u_stride: usize,
    v_stride: usize,
    width: usize,
    height: usize,
) -> Vec<u8> {
    let mut out = vec![0u8; width * height * 4];

    for row in 0..height {
        let y_row = row * y_stride;
        let uv_row = row >> 1;
        let u_row = uv_row * u_stride;
        let v_row = uv_row * v_stride;
        let out_row = row * width * 4;

        for col in 0..width {
            let uv_col = col >> 1;
            let (r, g, b) = yuv_pixel_to_rgb(
                y_plane[y_row + col] as i32,
                u_plane[u_row + uv_col] as i32,
                v_plane[v_row + uv_col] as i32,
            );
            let idx = out_row + col * 4;
            out[idx] = b;
            out[idx + 1] = g;
            out[idx + 2] = r;
            out[idx + 3] = 255;
        }
    }

    out
}

pub fn nv12_to_bgra(
    nv12: &[u8],
    stride: usize,
    coded_height: usize,
    display_width: usize,
    display_height: usize,
) -> Vec<u8> {
    let mut out = vec![0u8; display_width * display_height * 4];
    let uv_offset = stride * coded_height;
    if nv12.len() < uv_offset + stride * (display_height / 2) {
        return out;
    }

    for row in 0..display_height {
        let y_row = row * stride;
        let uv_row = uv_offset + (row >> 1) * stride;
        let out_row = row * display_width * 4;

        for col in 0..display_width {
            let uv_pair = uv_row + (col & !1);
            let (r, g, b) = yuv_pixel_to_rgb(
                nv12[y_row + col] as i32,
                nv12[uv_pair] as i32,
                nv12[uv_pair + 1] as i32,
            );
            let idx = out_row + col * 4;
            out[idx] = b;
            out[idx + 1] = g;
            out[idx + 2] = r;
            out[idx + 3] = 255;
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_black_and_white_yuv_to_bgra() {
        let y = [16u8; 4];
        let u = [128u8; 1];
        let v = [128u8; 1];
        let bgra = yuv420_to_bgra(&y, &u, &v, 2, 1, 1, 2, 2);
        assert_eq!(bgra.len(), 16);
        assert_eq!(&bgra[0..4], &[0, 0, 0, 255]);
    }

    #[test]
    fn converts_nv12_to_bgra_with_crop() {
        let nv12 = [
            16u8, 16, 0, 0, // Y row 0 (cols 2..4 are padded 0)
            16, 16, 0, 0,   // Y row 1
            128, 128, 0, 0, // UV row 0
        ];
        let bgra = nv12_to_bgra(&nv12, 4, 2, 2, 2);
        assert_eq!(bgra.len(), 16);
        assert_eq!(&bgra[0..4], &[0, 0, 0, 255]);
        assert_eq!(&bgra[4..8], &[0, 0, 0, 255]);
    }
}
