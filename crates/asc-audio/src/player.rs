use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, Stream, StreamConfig};
use parking_lot::Mutex;
use tracing::{info, warn};

#[derive(Debug, thiserror::Error)]
pub enum AudioError {
    #[error("no default audio output device found")]
    NoOutputDevice,

    #[error("failed to query default audio output config: {0}")]
    ConfigError(String),

    #[error("unsupported audio sample format")]
    UnsupportedFormat,

    #[error("failed to build audio stream: {0}")]
    StreamBuild(String),

    #[error("failed to start audio playback: {0}")]
    StreamPlay(String),
}

struct AudioShared {
    queue: Mutex<VecDeque<f32>>,
    max_samples: usize,
    muted: AtomicBool,
    volume_bits: AtomicU32,
}

impl AudioShared {
    fn volume(&self) -> f32 {
        f32::from_bits(self.volume_bits.load(Ordering::Relaxed))
    }
}

pub struct AudioPlayer {
    _stream: Stream,
    shared: Arc<AudioShared>,
    input_sample_rate: u32,
    input_channels: u16,
    output_sample_rate: u32,
    output_channels: u16,
}

#[derive(Clone)]
pub struct AudioHandle {
    shared: Arc<AudioShared>,
    input_sample_rate: u32,
    input_channels: u16,
    output_sample_rate: u32,
    output_channels: u16,
}

impl AudioHandle {
    pub fn push_pcm_i16_le(&self, bytes: &[u8]) {
        let samples = pcm_i16_le_to_f32(bytes);
        self.push_f32_samples(samples);
    }

    pub fn push_pcm_i16(&self, pcm: &[i16]) {
        if pcm.is_empty() {
            return;
        }
        let samples: Vec<f32> = pcm.iter().map(|&v| v as f32 / 32768.0).collect();
        self.push_f32_samples(samples);
    }

    fn push_f32_samples(&self, mut samples: Vec<f32>) {
        if samples.is_empty() {
            return;
        }

        if self.input_channels != self.output_channels {
            samples = adapt_channels(&samples, self.input_channels as usize, self.output_channels as usize);
        }

        if self.input_sample_rate != self.output_sample_rate {
            samples = resample_linear(
                &samples,
                self.output_channels as usize,
                self.input_sample_rate,
                self.output_sample_rate,
            );
        }

        let mut q = self.shared.queue.lock();
        if q.len() + samples.len() > self.shared.max_samples {
            let overflow = (q.len() + samples.len()).saturating_sub(self.shared.max_samples);
            let drain = overflow.min(q.len());
            q.drain(..drain);
        }
        q.extend(samples);
    }

    pub fn set_muted(&self, muted: bool) {
        self.shared.muted.store(muted, Ordering::Relaxed);
    }

    pub fn is_muted(&self) -> bool {
        self.shared.muted.load(Ordering::Relaxed)
    }

    pub fn set_volume(&self, volume: f32) {
        let clamped = volume.clamp(0.0, 1.0);
        self.shared
            .volume_bits
            .store(clamped.to_bits(), Ordering::Relaxed);
    }

    pub fn volume(&self) -> f32 {
        self.shared.volume()
    }
}

impl AudioPlayer {
    pub fn start(input_sample_rate: u32, input_channels: u16) -> Result<Self, AudioError> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or(AudioError::NoOutputDevice)?;

        let supported = device
            .default_output_config()
            .map_err(|e| AudioError::ConfigError(e.to_string()))?;

        let sample_format = supported.sample_format();
        let output_sample_rate = supported.sample_rate().0;
        let output_channels = supported.channels();
        let config: StreamConfig = supported.into();

        let max_samples = ((output_sample_rate as usize) * (output_channels as usize) * 180) / 1000;
        let shared = Arc::new(AudioShared {
            queue: Mutex::new(VecDeque::with_capacity(max_samples)),
            max_samples,
            muted: AtomicBool::new(false),
            volume_bits: AtomicU32::new(1.0f32.to_bits()),
        });

        let err_fn = |err| warn!("Audio output stream error: {err}");
        let shared_cb = Arc::clone(&shared);

        let stream = match sample_format {
            SampleFormat::F32 => device
                .build_output_stream(
                    &config,
                    move |data: &mut [f32], _| fill_f32(&shared_cb, data),
                    err_fn,
                    None,
                )
                .map_err(|e| AudioError::StreamBuild(e.to_string()))?,
            SampleFormat::I16 => device
                .build_output_stream(
                    &config,
                    move |data: &mut [i16], _| fill_i16(&shared_cb, data),
                    err_fn,
                    None,
                )
                .map_err(|e| AudioError::StreamBuild(e.to_string()))?,
            SampleFormat::U16 => device
                .build_output_stream(
                    &config,
                    move |data: &mut [u16], _| fill_u16(&shared_cb, data),
                    err_fn,
                    None,
                )
                .map_err(|e| AudioError::StreamBuild(e.to_string()))?,
            _ => return Err(AudioError::UnsupportedFormat),
        };

        stream
            .play()
            .map_err(|e| AudioError::StreamPlay(e.to_string()))?;

        info!(
            input_sample_rate,
            input_channels,
            output_sample_rate,
            output_channels,
            "WASAPI audio playback started"
        );

        Ok(Self {
            _stream: stream,
            shared,
            input_sample_rate,
            input_channels,
            output_sample_rate,
            output_channels,
        })
    }

    pub fn handle(&self) -> AudioHandle {
        AudioHandle {
            shared: Arc::clone(&self.shared),
            input_sample_rate: self.input_sample_rate,
            input_channels: self.input_channels,
            output_sample_rate: self.output_sample_rate,
            output_channels: self.output_channels,
        }
    }
}

fn fill_f32(shared: &AudioShared, out: &mut [f32]) {
    let muted = shared.muted.load(Ordering::Relaxed);
    let gain = if muted { 0.0 } else { shared.volume() };
    let mut q = shared.queue.lock();
    for sample in out.iter_mut() {
        *sample = q.pop_front().unwrap_or(0.0) * gain;
    }
}

fn fill_i16(shared: &AudioShared, out: &mut [i16]) {
    let muted = shared.muted.load(Ordering::Relaxed);
    let gain = if muted { 0.0 } else { shared.volume() };
    let mut q = shared.queue.lock();
    for sample in out.iter_mut() {
        let s = (q.pop_front().unwrap_or(0.0) * gain).clamp(-1.0, 1.0);
        *sample = (s * i16::MAX as f32) as i16;
    }
}

fn fill_u16(shared: &AudioShared, out: &mut [u16]) {
    let muted = shared.muted.load(Ordering::Relaxed);
    let gain = if muted { 0.0 } else { shared.volume() };
    let mut q = shared.queue.lock();
    for sample in out.iter_mut() {
        let s = (q.pop_front().unwrap_or(0.0) * gain).clamp(-1.0, 1.0);
        *sample = ((s * 0.5 + 0.5) * u16::MAX as f32) as u16;
    }
}

pub fn pcm_i16_le_to_f32(bytes: &[u8]) -> Vec<f32> {
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for chunk in bytes.chunks_exact(2) {
        let v = i16::from_le_bytes([chunk[0], chunk[1]]);
        out.push(v as f32 / 32768.0);
    }
    out
}

fn adapt_channels(samples: &[f32], in_ch: usize, out_ch: usize) -> Vec<f32> {
    if in_ch == 0 || out_ch == 0 {
        return Vec::new();
    }
    let frames = samples.len() / in_ch;
    let mut out = Vec::with_capacity(frames * out_ch);
    for f in 0..frames {
        let base = f * in_ch;
        for c in 0..out_ch {
            let src = c.min(in_ch - 1);
            out.push(samples[base + src]);
        }
    }
    out
}

fn resample_linear(samples: &[f32], channels: usize, in_rate: u32, out_rate: u32) -> Vec<f32> {
    if channels == 0 || in_rate == 0 || out_rate == 0 || samples.len() < channels {
        return Vec::new();
    }
    let in_frames = samples.len() / channels;
    let out_frames = ((in_frames as u64 * out_rate as u64) / in_rate as u64).max(1) as usize;
    let mut out = Vec::with_capacity(out_frames * channels);

    for i in 0..out_frames {
        let pos = (i as f64) * (in_rate as f64) / (out_rate as f64);
        let idx0 = (pos.floor() as usize).min(in_frames - 1);
        let idx1 = (idx0 + 1).min(in_frames - 1);
        let frac = (pos - idx0 as f64) as f32;

        for c in 0..channels {
            let s0 = samples[idx0 * channels + c];
            let s1 = samples[idx1 * channels + c];
            out.push(s0 + (s1 - s0) * frac);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_pcm16_le_correctly() {
        let bytes = [0x00, 0x00, 0x00, 0x40, 0x00, 0x80]; // 0, +16384 (~0.5), -32768 (-1.0)
        let f = pcm_i16_le_to_f32(&bytes);
        assert_eq!(f.len(), 3);
        assert!((f[0] - 0.0).abs() < 1e-6);
        assert!((f[1] - 0.5).abs() < 1e-4);
        assert!((f[2] + 1.0).abs() < 1e-6);
    }

    #[test]
    fn adapts_mono_to_stereo_and_resamples() {
        let mono = [0.25f32, 0.75];
        let stereo = adapt_channels(&mono, 1, 2);
        assert_eq!(stereo, vec![0.25, 0.25, 0.75, 0.75]);

        let resampled = resample_linear(&stereo, 2, 48000, 44100);
        assert!(!resampled.is_empty());
    }
}
