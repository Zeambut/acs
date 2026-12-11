use asc_protocol::AudioCodec;
use rusty_opus::OpusDecoder as RustyOpusDecoder;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{
    CODEC_TYPE_AAC, CODEC_TYPE_FLAC, CodecParameters, Decoder as SymphoniaDecoder, DecoderOptions,
};
use symphonia::core::formats::Packet;
use symphonia::default::get_codecs;

use crate::player::AudioError;

pub trait AudioDecoder: Send {
    fn name(&self) -> &'static str;

    fn decode_packet(&mut self, payload: &[u8], is_config: bool) -> Result<Vec<i16>, AudioError>;
}

pub fn create_audio_decoder(codec_id: u32) -> Result<Box<dyn AudioDecoder>, AudioError> {
    let codec = AudioCodec::from_codec_id(codec_id).ok_or(AudioError::UnsupportedFormat)?;
    match codec {
        AudioCodec::Raw => Ok(Box::new(RawAudioDecoder)),
        AudioCodec::Opus => Ok(Box::new(OpusAudioDecoder::new()?)),
        AudioCodec::Aac => Ok(Box::new(AacAudioDecoder::new())),
        AudioCodec::Flac => Ok(Box::new(FlacAudioDecoder::new())),
    }
}

pub struct RawAudioDecoder;

impl AudioDecoder for RawAudioDecoder {
    fn name(&self) -> &'static str {
        "Raw PCM16"
    }

    fn decode_packet(&mut self, payload: &[u8], is_config: bool) -> Result<Vec<i16>, AudioError> {
        if is_config || payload.len() < 2 {
            return Ok(Vec::new());
        }
        let mut out = Vec::with_capacity(payload.len() / 2);
        for chunk in payload.chunks_exact(2) {
            out.push(i16::from_le_bytes([chunk[0], chunk[1]]));
        }
        Ok(out)
    }
}

pub struct OpusAudioDecoder {
    decoder: RustyOpusDecoder,
    scratch: Vec<f32>,
}

impl OpusAudioDecoder {
    const MAX_FRAME_SAMPLES: usize = 5760;

    pub fn new() -> Result<Self, AudioError> {
        let decoder = RustyOpusDecoder::new(48_000, 2)
            .map_err(|e| AudioError::StreamBuild(format!("Opus init: {e}")))?;
        Ok(Self {
            decoder,
            scratch: vec![0.0f32; Self::MAX_FRAME_SAMPLES * 2],
        })
    }
}

impl AudioDecoder for OpusAudioDecoder {
    fn name(&self) -> &'static str {
        "Opus (rusty-opus)"
    }

    fn decode_packet(&mut self, payload: &[u8], is_config: bool) -> Result<Vec<i16>, AudioError> {
        if is_config || payload.is_empty() {
            return Ok(Vec::new());
        }
        let samples_per_ch = self
            .decoder
            .decode(payload, Self::MAX_FRAME_SAMPLES, &mut self.scratch)
            .map_err(|e| AudioError::StreamPlay(format!("Opus decode: {e}")))?;

        let total = samples_per_ch * 2;
        let mut out = Vec::with_capacity(total);
        for &s in &self.scratch[..total] {
            out.push((s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16);
        }
        Ok(out)
    }
}

pub struct AacAudioDecoder {
    decoder: Option<Box<dyn SymphoniaDecoder>>,
    sample_buf: Option<SampleBuffer<i16>>,
}

impl Default for AacAudioDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl AacAudioDecoder {
    pub fn new() -> Self {
        Self {
            decoder: None,
            sample_buf: None,
        }
    }

    fn init_with_config(&mut self, asc: &[u8]) -> Result<(), AudioError> {
        let mut params = CodecParameters::new();
        params
            .for_codec(CODEC_TYPE_AAC)
            .with_sample_rate(48_000)
            .with_extra_data(asc.to_vec().into_boxed_slice());

        let dec = get_codecs()
            .make(&params, &DecoderOptions::default())
            .map_err(|e| AudioError::StreamBuild(format!("Symphonia AAC init: {e}")))?;
        self.decoder = Some(dec);
        Ok(())
    }
}

impl AudioDecoder for AacAudioDecoder {
    fn name(&self) -> &'static str {
        "AAC (Symphonia)"
    }

    fn decode_packet(&mut self, payload: &[u8], is_config: bool) -> Result<Vec<i16>, AudioError> {
        if is_config {
            self.init_with_config(payload)?;
            return Ok(Vec::new());
        }
        if self.decoder.is_none() {
            self.init_with_config(&[0x11, 0x90])?;
        }
        decode_symphonia_packet(
            self.decoder.as_mut().unwrap(),
            &mut self.sample_buf,
            payload,
        )
    }
}

pub struct FlacAudioDecoder {
    decoder: Option<Box<dyn SymphoniaDecoder>>,
    sample_buf: Option<SampleBuffer<i16>>,
}

impl Default for FlacAudioDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl FlacAudioDecoder {
    pub fn new() -> Self {
        Self {
            decoder: None,
            sample_buf: None,
        }
    }

    fn init_with_streaminfo(&mut self, raw_config: &[u8]) -> Result<(), AudioError> {
        let streaminfo = if raw_config.starts_with(b"fLaC") && raw_config.len() >= 42 {
            &raw_config[8..42]
        } else if raw_config.len() >= 34 {
            &raw_config[..34]
        } else {
            raw_config
        };

        let mut params = CodecParameters::new();
        params
            .for_codec(CODEC_TYPE_FLAC)
            .with_sample_rate(48_000)
            .with_extra_data(streaminfo.to_vec().into_boxed_slice());

        let dec = get_codecs()
            .make(&params, &DecoderOptions::default())
            .map_err(|e| AudioError::StreamBuild(format!("Symphonia FLAC init: {e}")))?;
        self.decoder = Some(dec);
        Ok(())
    }
}

impl AudioDecoder for FlacAudioDecoder {
    fn name(&self) -> &'static str {
        "FLAC (Symphonia)"
    }

    fn decode_packet(&mut self, payload: &[u8], is_config: bool) -> Result<Vec<i16>, AudioError> {
        if is_config {
            self.init_with_streaminfo(payload)?;
            return Ok(Vec::new());
        }
        let Some(ref mut dec) = self.decoder else {
            return Ok(Vec::new());
        };
        decode_symphonia_packet(dec, &mut self.sample_buf, payload)
    }
}

fn decode_symphonia_packet(
    dec: &mut Box<dyn SymphoniaDecoder>,
    sample_buf: &mut Option<SampleBuffer<i16>>,
    payload: &[u8],
) -> Result<Vec<i16>, AudioError> {
    let packet = Packet::new_from_slice(0, 0, 0, payload);
    let audio_buf = dec
        .decode(&packet)
        .map_err(|e| AudioError::StreamPlay(format!("Symphonia decode: {e}")))?;

    let spec = *audio_buf.spec();
    let capacity = audio_buf.capacity() as u64;
    let buf = sample_buf.get_or_insert_with(|| SampleBuffer::<i16>::new(capacity, spec));
    if buf.capacity() < audio_buf.capacity() {
        *buf = SampleBuffer::<i16>::new(capacity, spec);
    }
    buf.copy_interleaved_ref(audio_buf);
    Ok(buf.samples().to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_decoder_passes_through_pcm16() {
        let mut dec = RawAudioDecoder;
        let out = dec.decode_packet(&[0x01, 0x00, 0xFF, 0x7F], false).unwrap();
        assert_eq!(out, vec![1, 32767]);
    }

    #[test]
    fn opus_decoder_initializes_cleanly() {
        let dec = OpusAudioDecoder::new().expect("opus init");
        assert_eq!(dec.name(), "Opus (rusty-opus)");
    }
}
