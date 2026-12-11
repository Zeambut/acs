use asc_protocol::VideoCodec;
use openh264::decoder::Decoder as Oh264Decoder;
use openh264::formats::YUVSource;
use rav1d_safe::src::managed::{
    Decoder as Rav1dDecoder, Error as Rav1dManagedError, Planes, Settings as Rav1dSettings,
    Strictness as Rav1dStrictness,
};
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
            match OpenH264Decoder::new() {
                Ok(sw) => {
                    info!("Using OpenH264 H.264 decoder");
                    return Ok(Box::new(sw));
                }
                Err(err) => {
                    warn!("OpenH264 init failed ({err}), falling back to Media Foundation");
                }
            }
            #[cfg(windows)]
            {
                let hw = HwMediaFoundationDecoder::new(VideoCodec::H264, width, height)?;
                info!("Using Windows Media Foundation H.264 decoder");
                return Ok(Box::new(hw));
            }
            #[cfg(not(windows))]
            {
                let _ = (width, height);
                Err(VideoError::Init("H264", "No H.264 decoder available".into()))
            }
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
            let av1 = Dav1dDecoder::new()?;
            info!("Using rav1d-safe (dav1d) AV1 decoder");
            Ok(Box::new(av1))
        }
    }
}

pub struct OpenH264Decoder {
    decoder: Oh264Decoder,
    config_nal: Vec<u8>,
}

impl OpenH264Decoder {
    pub fn new() -> Result<Self, VideoError> {
        let decoder = Oh264Decoder::new().map_err(|e| VideoError::Init("OpenH264", e.to_string()))?;
        Ok(Self {
            decoder,
            config_nal: Vec::new(),
        })
    }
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

pub struct Dav1dDecoder {
    decoder: Rav1dDecoder,
    config_obu: Vec<u8>,
}

impl Dav1dDecoder {
    pub fn new() -> Result<Self, VideoError> {
        let mut settings = Rav1dSettings::default();
        settings.threads = 1; // synchronous low-latency decode without multi-frame buffering
        settings.max_frame_delay = 1;
        settings.strictness = Rav1dStrictness::Lenient;
        let decoder = Rav1dDecoder::with_settings(settings)
            .map_err(|e| VideoError::Init("Dav1d/rav1d-safe", e.to_string()))?;
        Ok(Self {
            decoder,
            config_obu: Vec::new(),
        })
    }

    fn feed_obu(&mut self, data: &[u8]) -> Result<Option<rav1d_safe::src::managed::Frame>, VideoError> {
        match self.decoder.decode(data) {
            Ok(Some(frame)) => Ok(Some(frame)),
            Ok(None) => self
                .decoder
                .get_frame()
                .map_err(|e| VideoError::Decode("Dav1d", e.to_string())),
            Err(err) if *err.error() == Rav1dManagedError::NeedMoreData => {
                let drained = self
                    .decoder
                    .get_frame()
                    .map_err(|e| VideoError::Decode("Dav1d", e.to_string()))?;
                let _ = self.decoder.decode(data);
                if drained.is_some() {
                    Ok(drained)
                } else {
                    self.decoder
                        .get_frame()
                        .map_err(|e| VideoError::Decode("Dav1d", e.to_string()))
                }
            }
            Err(err) => Err(VideoError::Decode("Dav1d", err.to_string())),
        }
    }
}

impl VideoDecoder for Dav1dDecoder {
    fn name(&self) -> &'static str {
        "dav1d / rav1d-safe (AV1)"
    }

    fn decode_packet(
        &mut self,
        payload: &[u8],
        is_config: bool,
        is_keyframe: bool,
    ) -> Result<Option<(u32, u32, Vec<u8>)>, VideoError> {
        if is_config {
            let obu = if payload.len() > 4 && payload[0] == 0x81 {
                &payload[4..]
            } else {
                payload
            };
            self.config_obu.clear();
            self.config_obu.extend_from_slice(obu);
            let _ = self.decoder.decode(obu);
            return Ok(None);
        }

        let maybe_frame = if is_keyframe && !self.config_obu.is_empty() {
            let mut combined = Vec::with_capacity(self.config_obu.len() + payload.len());
            combined.extend_from_slice(&self.config_obu);
            combined.extend_from_slice(payload);
            self.feed_obu(&combined)?
        } else {
            self.feed_obu(payload)?
        };

        let Some(frame) = maybe_frame else {
            return Ok(None);
        };

        let w = frame.width() as usize;
        let h = frame.height() as usize;
        let bgra = match frame.planes() {
            Planes::Depth8(planes) => {
                let y = planes.y();
                let u = planes.u();
                let v = planes.v();
                let mut out = vec![0u8; w * h * 4];
                match (u, v) {
                    (Some(u_view), Some(v_view)) => {
                        let cw = u_view.width().max(1);
                        let ch = u_view.height().max(1);
                        let x_shift = if cw < w { 1 } else { 0 };
                        let y_shift = if ch < h { 1 } else { 0 };
                        for row in 0..h {
                            let y_row = y.row(row);
                            let uv_r = (row >> y_shift).min(ch - 1);
                            let u_row = u_view.row(uv_r);
                            let v_row = v_view.row(uv_r);
                            let out_row = row * w * 4;
                            for col in 0..w {
                                let uv_c = (col >> x_shift).min(cw - 1);
                                let (r, g, b) = yuv_pixel_to_rgb(
                                    y_row[col] as i32,
                                    u_row[uv_c] as i32,
                                    v_row[uv_c] as i32,
                                );
                                let idx = out_row + col * 4;
                                out[idx] = b;
                                out[idx + 1] = g;
                                out[idx + 2] = r;
                                out[idx + 3] = 255;
                            }
                        }
                    }
                    _ => {
                        for row in 0..h {
                            let y_row = y.row(row);
                            let out_row = row * w * 4;
                            for col in 0..w {
                                let lum = y_row[col];
                                let idx = out_row + col * 4;
                                out[idx] = lum;
                                out[idx + 1] = lum;
                                out[idx + 2] = lum;
                                out[idx + 3] = 255;
                            }
                        }
                    }
                }
                out
            }
            Planes::Depth16(planes) => {
                let shift = frame.bit_depth().saturating_sub(8);
                let y = planes.y();
                let u = planes.u();
                let v = planes.v();
                let mut out = vec![0u8; w * h * 4];
                match (u, v) {
                    (Some(u_view), Some(v_view)) => {
                        let cw = u_view.width().max(1);
                        let ch = u_view.height().max(1);
                        let x_shift = if cw < w { 1 } else { 0 };
                        let y_shift = if ch < h { 1 } else { 0 };
                        for row in 0..h {
                            let y_row = y.row(row);
                            let uv_r = (row >> y_shift).min(ch - 1);
                            let u_row = u_view.row(uv_r);
                            let v_row = v_view.row(uv_r);
                            let out_row = row * w * 4;
                            for col in 0..w {
                                let uv_c = (col >> x_shift).min(cw - 1);
                                let (r, g, b) = yuv_pixel_to_rgb(
                                    (y_row[col] >> shift) as i32,
                                    (u_row[uv_c] >> shift) as i32,
                                    (v_row[uv_c] >> shift) as i32,
                                );
                                let idx = out_row + col * 4;
                                out[idx] = b;
                                out[idx + 1] = g;
                                out[idx + 2] = r;
                                out[idx + 3] = 255;
                            }
                        }
                    }
                    _ => {
                        for row in 0..h {
                            let y_row = y.row(row);
                            let out_row = row * w * 4;
                            for col in 0..w {
                                let lum = (y_row[col] >> shift) as u8;
                                let idx = out_row + col * 4;
                                out[idx] = lum;
                                out[idx + 1] = lum;
                                out[idx + 2] = lum;
                                out[idx + 3] = 255;
                            }
                        }
                    }
                }
                out
            }
        };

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
