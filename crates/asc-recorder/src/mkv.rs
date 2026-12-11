use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use asc_protocol::{AudioCodec, VideoCodec};
use tracing::info;

use crate::ebml::{
    UNKNOWN_SIZE_8, encode_vint_size, write_element, write_f64, write_str, write_uint,
};
use crate::h264::{
    annex_b_to_avcc_packet, build_avcc_from_annex_b, build_flac_codec_private,
    build_hvcc_from_annex_b, build_opus_head,
};

#[derive(Debug, thiserror::Error)]
pub enum RecorderError {
    #[error("failed to create recording file: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone)]
pub struct RecordingConfig {
    pub output_path: PathBuf,
    pub video_codec: VideoCodec,
    pub video_width: u16,
    pub video_height: u16,
    pub video_config: Option<Vec<u8>>,
    pub audio_codec: Option<AudioCodec>,
    pub audio_sample_rate: Option<u32>,
    pub audio_channels: Option<u16>,
    pub audio_config: Option<Vec<u8>>,
}

#[derive(Debug, Clone, Default)]
pub struct RecordingStats {
    pub is_recording: bool,
    pub duration_secs: u64,
    pub bytes_written: u64,
    pub video_frames: u64,
    pub audio_packets: u64,
    pub output_path: Option<PathBuf>,
}

pub struct MkvRecorder {
    writer: BufWriter<File>,
    output_path: PathBuf,
    video_codec: VideoCodec,
    started_at: Instant,
    base_pts_us: Option<u64>,
    cluster_timecode_ms: i64,
    has_cluster: bool,
    has_audio_track: bool,
    bytes_written: u64,
    video_frames: u64,
    audio_packets: u64,
}

impl MkvRecorder {
    pub fn start(cfg: RecordingConfig) -> Result<Self, RecorderError> {
        if let Some(parent) = cfg.output_path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let file = File::create(&cfg.output_path)?;
        let mut writer = BufWriter::with_capacity(256 * 1024, file);

        let mut header_bytes = Vec::with_capacity(512);
        write_ebml_header(&mut header_bytes);

        header_bytes.extend_from_slice(&[0x18, 0x53, 0x80, 0x67]);
        header_bytes.extend_from_slice(&UNKNOWN_SIZE_8);

        write_segment_info(&mut header_bytes);
        let has_audio_track = cfg.audio_codec.is_some()
            && cfg.audio_sample_rate.is_some()
            && cfg.audio_channels.is_some();
        write_tracks(&mut header_bytes, &cfg);

        writer.write_all(&header_bytes)?;
        let bytes_written = header_bytes.len() as u64;

        info!(
            path = %cfg.output_path.display(),
            video = ?cfg.video_codec,
            audio = ?cfg.audio_codec,
            "Started multi-codec MKV recording"
        );

        Ok(Self {
            writer,
            output_path: cfg.output_path,
            video_codec: cfg.video_codec,
            started_at: Instant::now(),
            base_pts_us: None,
            cluster_timecode_ms: 0,
            has_cluster: false,
            has_audio_track,
            bytes_written,
            video_frames: 0,
            audio_packets: 0,
        })
    }

    pub fn write_video_frame(
        &mut self,
        pts_us: u64,
        is_keyframe: bool,
        payload: &[u8],
    ) -> Result<(), RecorderError> {
        let converted;
        let frame_bytes: &[u8] = match self.video_codec {
            VideoCodec::H264 | VideoCodec::H265 => {
                converted = annex_b_to_avcc_packet(payload);
                &converted
            }
            VideoCodec::Av1 => payload,
        };
        if frame_bytes.is_empty() {
            return Ok(());
        }
        let ts_ms = self.relative_ms(pts_us);
        self.ensure_cluster(ts_ms, is_keyframe)?;
        self.write_simple_block(1, ts_ms, is_keyframe, frame_bytes)?;
        self.video_frames += 1;
        Ok(())
    }

    pub fn write_audio_packet(&mut self, pts_us: u64, payload: &[u8]) -> Result<(), RecorderError> {
        if !self.has_audio_track || payload.is_empty() {
            return Ok(());
        }
        let ts_ms = self.relative_ms(pts_us);
        self.ensure_cluster(ts_ms, false)?;
        self.write_simple_block(2, ts_ms, true, payload)?;
        self.audio_packets += 1;
        Ok(())
    }

    pub fn stats(&self) -> RecordingStats {
        RecordingStats {
            is_recording: true,
            duration_secs: self.started_at.elapsed().as_secs(),
            bytes_written: self.bytes_written,
            video_frames: self.video_frames,
            audio_packets: self.audio_packets,
            output_path: Some(self.output_path.clone()),
        }
    }

    pub fn finish(mut self) -> Result<RecordingStats, RecorderError> {
        self.writer.flush()?;
        let mut stats = self.stats();
        stats.is_recording = false;
        info!(
            path = %self.output_path.display(),
            bytes = stats.bytes_written,
            frames = stats.video_frames,
            "Finished MKV recording"
        );
        Ok(stats)
    }

    pub fn output_path(&self) -> &Path {
        &self.output_path
    }

    fn relative_ms(&mut self, pts_us: u64) -> i64 {
        let base = *self.base_pts_us.get_or_insert(pts_us);
        (pts_us.saturating_sub(base) / 1000) as i64
    }

    fn ensure_cluster(&mut self, ts_ms: i64, force_new: bool) -> Result<(), RecorderError> {
        let rel = ts_ms - self.cluster_timecode_ms;
        if !self.has_cluster || force_new || rel >= 2000 || rel < i16::MIN as i64 {
            let mut cluster_hdr = Vec::with_capacity(24);
            cluster_hdr.extend_from_slice(&[0x1F, 0x43, 0xB6, 0x75]);
            cluster_hdr.extend_from_slice(&UNKNOWN_SIZE_8);
            write_uint(&mut cluster_hdr, &[0xE7], ts_ms.max(0) as u64);

            self.writer.write_all(&cluster_hdr)?;
            self.bytes_written += cluster_hdr.len() as u64;
            self.cluster_timecode_ms = ts_ms.max(0);
            self.has_cluster = true;
        }
        Ok(())
    }

    fn write_simple_block(
        &mut self,
        track_num: u8,
        ts_ms: i64,
        keyframe: bool,
        payload: &[u8],
    ) -> Result<(), RecorderError> {
        let rel_ts =
            (ts_ms - self.cluster_timecode_ms).clamp(i16::MIN as i64, i16::MAX as i64) as i16;
        let block_len = 4 + payload.len();

        let mut hdr = Vec::with_capacity(16);
        hdr.push(0xA3); // SimpleBlock ID
        hdr.extend_from_slice(&encode_vint_size(block_len as u64));
        hdr.push(0x80 | track_num);
        hdr.extend_from_slice(&rel_ts.to_be_bytes());
        hdr.push(if keyframe { 0x80 } else { 0x00 });

        self.writer.write_all(&hdr)?;
        self.writer.write_all(payload)?;
        self.bytes_written += (hdr.len() + payload.len()) as u64;
        Ok(())
    }
}

fn write_ebml_header(out: &mut Vec<u8>) {
    let mut body = Vec::new();
    write_uint(&mut body, &[0x42, 0x86], 1); // EBMLVersion
    write_uint(&mut body, &[0x42, 0xF7], 1); // EBMLReadVersion
    write_uint(&mut body, &[0x42, 0xF2], 4); // EBMLMaxIDLength
    write_uint(&mut body, &[0x42, 0xF3], 8); // EBMLMaxSizeLength
    write_str(&mut body, &[0x42, 0x82], "matroska"); // DocType
    write_uint(&mut body, &[0x42, 0x87], 4); // DocTypeVersion
    write_uint(&mut body, &[0x42, 0x85], 2); // DocTypeReadVersion
    write_element(out, &[0x1A, 0x45, 0xDF, 0xA3], &body);
}

fn write_segment_info(out: &mut Vec<u8>) {
    let mut info = Vec::new();
    write_uint(&mut info, &[0x2A, 0xD7, 0xB1], 1_000_000); // TimecodeScale = 1ms
    write_str(&mut info, &[0x4D, 0x80], "asc-recorder"); // MuxingApp
    write_str(&mut info, &[0x57, 0x41], "ASC Screen Copy"); // WritingApp
    write_element(out, &[0x15, 0x49, 0xA9, 0x66], &info);
}

fn write_tracks(out: &mut Vec<u8>, cfg: &RecordingConfig) {
    let mut tracks = Vec::new();

    let mut video_entry = Vec::new();
    write_uint(&mut video_entry, &[0xD7], 1); // TrackNumber
    write_uint(&mut video_entry, &[0x73, 0xC5], 1); // TrackUID
    write_uint(&mut video_entry, &[0x83], 1); // TrackType = Video (1)

    match cfg.video_codec {
        VideoCodec::H264 => {
            write_str(&mut video_entry, &[0x86], "V_MPEG4/ISO/AVC");
            if let Some(ref c) = cfg.video_config {
                if let Some(avcc) = build_avcc_from_annex_b(c) {
                    write_element(&mut video_entry, &[0x63, 0xA2], &avcc);
                }
            }
        }
        VideoCodec::H265 => {
            write_str(&mut video_entry, &[0x86], "V_MPEGH/ISO/HEVC");
            if let Some(ref c) = cfg.video_config {
                if let Some(hvcc) = build_hvcc_from_annex_b(c) {
                    write_element(&mut video_entry, &[0x63, 0xA2], &hvcc);
                }
            }
        }
        VideoCodec::Av1 => {
            write_str(&mut video_entry, &[0x86], "V_AV1");
            if let Some(ref c) = cfg.video_config {
                if !c.is_empty() {
                    write_element(&mut video_entry, &[0x63, 0xA2], c);
                }
            }
        }
    }

    let mut video_meta = Vec::new();
    write_uint(&mut video_meta, &[0xB0], cfg.video_width as u64);
    write_uint(&mut video_meta, &[0xBA], cfg.video_height as u64);
    write_element(&mut video_entry, &[0xE0], &video_meta);
    write_element(&mut tracks, &[0xAE], &video_entry);

    if let (Some(codec), Some(rate), Some(ch)) =
        (cfg.audio_codec, cfg.audio_sample_rate, cfg.audio_channels)
    {
        let mut audio_entry = Vec::new();
        write_uint(&mut audio_entry, &[0xD7], 2); // TrackNumber
        write_uint(&mut audio_entry, &[0x73, 0xC5], 2); // TrackUID
        write_uint(&mut audio_entry, &[0x83], 2); // TrackType = Audio (2)

        match codec {
            AudioCodec::Opus => {
                write_str(&mut audio_entry, &[0x86], "A_OPUS");
                let head = build_opus_head(ch, rate);
                write_element(&mut audio_entry, &[0x63, 0xA2], &head);
            }
            AudioCodec::Aac => {
                write_str(&mut audio_entry, &[0x86], "A_AAC");
                let asc = cfg
                    .audio_config
                    .as_deref()
                    .filter(|b| !b.is_empty())
                    .unwrap_or(&[0x11, 0x90]); // default 48kHz stereo LC-AAC
                write_element(&mut audio_entry, &[0x63, 0xA2], asc);
            }
            AudioCodec::Flac => {
                write_str(&mut audio_entry, &[0x86], "A_FLAC");
                if let Some(priv_bytes) = build_flac_codec_private(cfg.audio_config.as_deref()) {
                    write_element(&mut audio_entry, &[0x63, 0xA2], &priv_bytes);
                }
            }
            AudioCodec::Raw => {
                write_str(&mut audio_entry, &[0x86], "A_PCM/INT/LIT");
            }
        }

        let mut audio_meta = Vec::new();
        write_f64(&mut audio_meta, &[0xB5], rate as f64); // SamplingFrequency
        write_uint(&mut audio_meta, &[0x9F], ch as u64); // Channels
        if codec == AudioCodec::Raw {
            write_uint(&mut audio_meta, &[0x62, 0x64], 16); // BitDepth
        }
        write_element(&mut audio_entry, &[0xE1], &audio_meta);
        write_element(&mut tracks, &[0xAE], &audio_entry);
    }

    write_element(out, &[0x16, 0x54, 0xAE, 0x6B], &tracks);
}

pub fn default_recording_path(device_name: &str) -> PathBuf {
    let safe_name: String = device_name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let base_dir = std::env::var("USERPROFILE")
        .map(|u| PathBuf::from(u).join("Videos").join("ASC"))
        .unwrap_or_else(|_| PathBuf::from("recordings"));

    base_dir.join(format!("asc_{safe_name}_{ts}.mkv"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_valid_mkv_for_h265_and_opus() {
        let tmp = std::env::temp_dir().join("asc_test_h265_opus.mkv");
        let cfg = RecordingConfig {
            output_path: tmp.clone(),
            video_codec: VideoCodec::H265,
            video_width: 1920,
            video_height: 1080,
            video_config: Some(vec![
                0, 0, 0, 1, 0x40, 0x01, 0x0C, // VPS (type 32)
                0, 0, 0, 1, 0x42, 0x01, 0x01, // SPS (type 33)
                0, 0, 0, 1, 0x44, 0x01, 0xC1, // PPS (type 34)
            ]),
            audio_codec: Some(AudioCodec::Opus),
            audio_sample_rate: Some(48000),
            audio_channels: Some(2),
            audio_config: None,
        };

        let mut rec = MkvRecorder::start(cfg).unwrap();
        rec.write_video_frame(1_000_000, true, &[0, 0, 0, 1, 0x26, 0x01, 0xAA])
            .unwrap();
        rec.write_audio_packet(1_010_000, &[0xFC, 0x01, 0x02, 0x03])
            .unwrap();
        let stats = rec.finish().unwrap();

        assert_eq!(stats.video_frames, 1);
        assert_eq!(stats.audio_packets, 1);

        let bytes = fs::read(&tmp).unwrap();
        assert_eq!(&bytes[0..4], &[0x1A, 0x45, 0xDF, 0xA3]);
        assert!(bytes.windows(b"V_MPEGH/ISO/HEVC".len()).any(|w| w == b"V_MPEGH/ISO/HEVC"));
        assert!(bytes.windows(b"A_OPUS".len()).any(|w| w == b"A_OPUS"));
        assert!(bytes.windows(b"OpusHead".len()).any(|w| w == b"OpusHead"));
        let _ = fs::remove_file(&tmp);
    }

    #[test]
    fn writes_valid_mkv_for_av1_and_flac() {
        let tmp = std::env::temp_dir().join("asc_test_av1_flac.mkv");
        let cfg = RecordingConfig {
            output_path: tmp.clone(),
            video_codec: VideoCodec::Av1,
            video_width: 1280,
            video_height: 720,
            video_config: None,
            audio_codec: Some(AudioCodec::Flac),
            audio_sample_rate: Some(48000),
            audio_channels: Some(2),
            audio_config: Some(vec![0u8; 34]),
        };

        let mut rec = MkvRecorder::start(cfg).unwrap();
        rec.write_video_frame(2_000_000, true, &[0x0A, 0x01, 0x02]).unwrap();
        rec.write_audio_packet(2_005_000, &[0xFF, 0xF8, 0x10]).unwrap();
        let _ = rec.finish().unwrap();

        let bytes = fs::read(&tmp).unwrap();
        assert!(bytes.windows(b"V_AV1".len()).any(|w| w == b"V_AV1"));
        assert!(bytes.windows(b"A_FLAC".len()).any(|w| w == b"A_FLAC"));
        assert!(bytes.windows(b"fLaC".len()).any(|w| w == b"fLaC"));
        let _ = fs::remove_file(&tmp);
    }
}
