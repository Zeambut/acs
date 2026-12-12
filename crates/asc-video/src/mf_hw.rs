use asc_protocol::VideoCodec;
use windows::Win32::Media::MediaFoundation::{
    IMFActivate, IMFMediaType, IMFSample, IMFTransform, MF_E_TRANSFORM_NEED_MORE_INPUT,
    MF_E_TRANSFORM_STREAM_CHANGE, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE,
    MF_MT_MINIMUM_DISPLAY_APERTURE, MF_MT_SUBTYPE, MF_VERSION, MFCreateMediaType,
    MFCreateMemoryBuffer, MFCreateSample, MFMediaType_Video, MFSTARTUP_NOSOCKET, MFStartup,
    MFT_CATEGORY_VIDEO_DECODER, MFT_ENUM_FLAG_ALL, MFT_ENUM_FLAG_SORTANDFILTER,
    MFT_MESSAGE_COMMAND_FLUSH, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,
    MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_OUTPUT_DATA_BUFFER, MFT_REGISTER_TYPE_INFO, MFTEnumEx,
    MFVideoArea, MFVideoFormat_H264, MFVideoFormat_HEVC, MFVideoFormat_NV12,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree};
use windows::core::GUID;

use crate::decoder::{VideoDecoder, VideoError, nv12_to_bgra};

const CODECAPI_AV_LOW_LATENCY_MODE: GUID = GUID::from_u128(0x9c27891a_ed7a_40e1_88e8_b22727a024ee);
// Standard Windows Media Foundation subtype GUID for AV1 (FOURCC 'AV01')
const MF_VIDEO_FORMAT_AV1: GUID = GUID::from_u128(0x31305641_0000_0010_8000_00aa00389b71);

struct OutputLayout {
    coded_height: u32,
    display_width: u32,
    display_height: u32,
    stride: u32,
    buf_size: u32,
}

pub struct HwMediaFoundationDecoder {
    codec: VideoCodec,
    mft: IMFTransform,
    layout: OutputLayout,
    config_nal: Vec<u8>,
}

unsafe impl Send for HwMediaFoundationDecoder {}

impl HwMediaFoundationDecoder {
    pub fn new(codec: VideoCodec, width: u16, height: u16) -> Result<Self, VideoError> {
        let input_subtype = match codec {
            VideoCodec::H264 => MFVideoFormat_H264,
            VideoCodec::H265 => MFVideoFormat_HEVC,
            VideoCodec::Av1 => MF_VIDEO_FORMAT_AV1,
        };

        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET)
                .map_err(|e| VideoError::Init("MediaFoundation", format!("MFStartup: {e}")))?;

            let mft = activate_video_decoder_mft(input_subtype)?;

            if let Ok(attrs) = mft.GetAttributes() {
                let _ = attrs.SetUINT32(&CODECAPI_AV_LOW_LATENCY_MODE, 1);
            }

            let w = (width as u32).max(16);
            let h = (height as u32).max(16);

            let in_type = create_video_media_type(input_subtype, w, h)?;
            mft.SetInputType(0, &in_type, 0)
                .map_err(|e| VideoError::Init("MediaFoundation", format!("SetInputType: {e}")))?;

            let layout = select_nv12_output_type(&mft, Some((w, h)))?;

            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)
                .map_err(|e| VideoError::Init("MediaFoundation", format!("BeginStreaming: {e}")))?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)
                .map_err(|e| VideoError::Init("MediaFoundation", format!("StartOfStream: {e}")))?;

            Ok(Self {
                codec,
                mft,
                layout,
                config_nal: Vec::new(),
            })
        }
    }

    unsafe fn drain_latest_output(&mut self) -> Result<Option<(u32, u32, Vec<u8>)>, VideoError> {
        let mut latest_frame: Option<(u32, u32, Vec<u8>)> = None;

        loop {
            let cap = self
                .layout
                .buf_size
                .max(self.layout.stride * self.layout.coded_height * 2);
            let out_sample = unsafe { create_sample_with_capacity(cap)? };
            let mut out_buffers = [MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: 0,
                pSample: std::mem::ManuallyDrop::new(Some(out_sample.clone())),
                dwStatus: 0,
                pEvents: std::mem::ManuallyDrop::new(None),
            }];
            let mut status = 0u32;

            let res = unsafe { self.mft.ProcessOutput(0, &mut out_buffers, &mut status) };
            let produced_sample =
                unsafe { std::mem::ManuallyDrop::take(&mut out_buffers[0].pSample) };
            let _ = unsafe { std::mem::ManuallyDrop::take(&mut out_buffers[0].pEvents) };

            match res {
                Ok(()) => {
                    if let Some(sample) = produced_sample {
                        let buf = unsafe { sample.ConvertToContiguousBuffer() }
                            .map_err(|e| VideoError::Decode("MediaFoundation", e.to_string()))?;
                        let mut ptr = std::ptr::null_mut();
                        let mut max_len = 0u32;
                        let mut cur_len = 0u32;
                        unsafe { buf.Lock(&mut ptr, Some(&mut max_len), Some(&mut cur_len)) }
                            .map_err(|e| VideoError::Decode("MediaFoundation", e.to_string()))?;

                        let slice = unsafe { std::slice::from_raw_parts(ptr, cur_len as usize) };
                        let stride = self.layout.stride as usize;
                        let coded_h = self.layout.coded_height as usize;
                        let disp_w = self.layout.display_width as usize;
                        let disp_h = self.layout.display_height as usize;

                        let bgra = nv12_to_bgra(slice, stride, coded_h, disp_w, disp_h);
                        let _ = unsafe { buf.Unlock() };
                        latest_frame = Some((self.layout.display_width, self.layout.display_height, bgra));
                    }
                    continue;
                }
                Err(err) if err.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    self.layout = unsafe { select_nv12_output_type(&self.mft, None)? };
                    continue;
                }
                Err(err) if err.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => {
                    return Ok(latest_frame);
                }
                Err(err) => {
                    if latest_frame.is_some() {
                        return Ok(latest_frame);
                    }
                    return Err(VideoError::Decode("MediaFoundation", err.to_string()));
                }
            }
        }
    }
}

impl VideoDecoder for HwMediaFoundationDecoder {
    fn name(&self) -> &'static str {
        match self.codec {
            VideoCodec::H264 => "Media Foundation (H.264 HW Low-Latency)",
            VideoCodec::H265 => "Media Foundation (H.265/HEVC HW Low-Latency)",
            VideoCodec::Av1 => "Media Foundation (AV1)",
        }
    }

    fn decode_packet(
        &mut self,
        payload: &[u8],
        is_config: bool,
        is_keyframe: bool,
    ) -> Result<Option<(u32, u32, Vec<u8>)>, VideoError> {
        if is_config {
            let effective_cfg = if self.codec == VideoCodec::Av1
                && payload.len() > 4
                && payload[0] == 0x81
            {
                &payload[4..]
            } else {
                payload
            };
            let is_reconfig = !self.config_nal.is_empty() && self.config_nal != effective_cfg;
            if is_reconfig {
                if let Ok(mut fresh) = Self::new(
                    self.codec,
                    self.layout.display_height as u16,
                    self.layout.display_width as u16,
                ) {
                    fresh.config_nal = effective_cfg.to_vec();
                    *self = fresh;
                    return Ok(None);
                }
            }
            self.config_nal.clear();
            self.config_nal.extend_from_slice(effective_cfg);
            return Ok(None);
        }

        let data: Vec<u8> = if is_keyframe && !self.config_nal.is_empty() {
            let mut combined = Vec::with_capacity(self.config_nal.len() + payload.len());
            combined.extend_from_slice(&self.config_nal);
            combined.extend_from_slice(payload);
            combined
        } else {
            payload.to_vec()
        };

        unsafe {
            let sample = create_sample_from_bytes(&data)?;
            if let Err(err) = self.mft.ProcessInput(0, &sample, 0) {
                let frame = self.drain_latest_output()?;
                let _ = self.mft.ProcessInput(0, &sample, 0);
                let frame2 = self.drain_latest_output()?;
                if frame2.is_some() {
                    return Ok(frame2);
                }
                if frame.is_some() {
                    return Ok(frame);
                }
                return Err(VideoError::Decode(
                    "MediaFoundation",
                    format!("ProcessInput: {err}"),
                ));
            }
            self.drain_latest_output()
        }
    }
}

impl Drop for HwMediaFoundationDecoder {
    fn drop(&mut self) {
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
        }
    }
}

unsafe fn activate_video_decoder_mft(input_subtype: GUID) -> Result<IMFTransform, VideoError> {
    let input_info = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: input_subtype,
    };

    let mut activates_ptr: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut count = 0u32;

    unsafe {
        MFTEnumEx(
            MFT_CATEGORY_VIDEO_DECODER,
            MFT_ENUM_FLAG_ALL | MFT_ENUM_FLAG_SORTANDFILTER,
            Some(&input_info),
            None,
            &mut activates_ptr,
            &mut count,
        )
    }
    .map_err(|e| VideoError::Init("MediaFoundation", format!("MFTEnumEx: {e}")))?;

    if count == 0 || activates_ptr.is_null() {
        return Err(VideoError::Init(
            "MediaFoundation",
            "No Windows Media Foundation decoder installed for this codec (install HEVC Video Extensions for H.265)".into(),
        ));
    }

    let slice = unsafe { std::slice::from_raw_parts(activates_ptr, count as usize) };
    let mut activated = None;
    for item in slice {
        if let Some(act) = item {
            if let Ok(mft) = unsafe { act.ActivateObject::<IMFTransform>() } {
                activated = Some(mft);
                break;
            }
        }
    }
    unsafe { CoTaskMemFree(Some(activates_ptr as *const _)) };

    activated.ok_or_else(|| {
        VideoError::Init(
            "MediaFoundation",
            "Failed to activate video decoder MFT".into(),
        )
    })
}

unsafe fn create_video_media_type(
    subtype: GUID,
    width: u32,
    height: u32,
) -> Result<IMFMediaType, VideoError> {
    let mt = unsafe { MFCreateMediaType() }
        .map_err(|e| VideoError::Init("MediaFoundation", e.to_string()))?;
    unsafe {
        mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
            .map_err(|e| VideoError::Init("MediaFoundation", e.to_string()))?;
        mt.SetGUID(&MF_MT_SUBTYPE, &subtype)
            .map_err(|e| VideoError::Init("MediaFoundation", e.to_string()))?;
        let packed = ((width as u64) << 32) | (height as u64);
        mt.SetUINT64(&MF_MT_FRAME_SIZE, packed)
            .map_err(|e| VideoError::Init("MediaFoundation", e.to_string()))?;
    }
    Ok(mt)
}

unsafe fn select_nv12_output_type(
    mft: &IMFTransform,
    initial_dims: Option<(u32, u32)>,
) -> Result<OutputLayout, VideoError> {
    let (fallback_w, fallback_h) = initial_dims.unwrap_or((640, 480));
    for idx in 0..32u32 {
        let Ok(mt) = (unsafe { mft.GetOutputAvailableType(0, idx) }) else {
            break;
        };
        if let Ok(sub) = unsafe { mt.GetGUID(&MF_MT_SUBTYPE) } {
            if sub == MFVideoFormat_NV12 {
                unsafe { mft.SetOutputType(0, &mt, 0) }
                    .map_err(|e| VideoError::Init("MediaFoundation", format!("SetOutputType: {e}")))?;

                let (mut coded_w, mut coded_h) = (fallback_w, fallback_h);
                if let Ok(packed) = unsafe { mt.GetUINT64(&MF_MT_FRAME_SIZE) } {
                    let w = (packed >> 32) as u32;
                    let h = (packed & 0xFFFF_FFFF) as u32;
                    if w >= 16 && h >= 16 {
                        coded_w = w;
                        coded_h = h;
                    }
                }

                let (mut disp_w, mut disp_h) = match initial_dims {
                    Some((iw, ih)) => (iw.min(coded_w), ih.min(coded_h)),
                    None => (coded_w, coded_h),
                };
                let mut area_bytes = [0u8; std::mem::size_of::<MFVideoArea>()];
                if unsafe { mt.GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, &mut area_bytes, None) }.is_ok() {
                    let area: MFVideoArea = unsafe { std::ptr::read_unaligned(area_bytes.as_ptr() as *const MFVideoArea) };
                    if area.Area.cx > 0 && area.Area.cy > 0 {
                        disp_w = (area.Area.cx as u32).min(coded_w);
                        disp_h = (area.Area.cy as u32).min(coded_h);
                    }
                }

                let stride = unsafe { mt.GetUINT32(&MF_MT_DEFAULT_STRIDE) }
                    .map(|s| (s as i32).unsigned_abs())
                    .unwrap_or(coded_w)
                    .max(coded_w);

                let info = unsafe { mft.GetOutputStreamInfo(0) }
                    .map_err(|e| VideoError::Init("MediaFoundation", e.to_string()))?;

                return Ok(OutputLayout {
                    coded_height: coded_h,
                    display_width: disp_w.max(16),
                    display_height: disp_h.max(16),
                    stride,
                    buf_size: info.cbSize.max(stride * coded_h * 3 / 2),
                });
            }
        }
    }

    let mt = unsafe { create_video_media_type(MFVideoFormat_NV12, fallback_w, fallback_h)? };
    unsafe { mft.SetOutputType(0, &mt, 0) }
        .map_err(|e| VideoError::Init("MediaFoundation", format!("SetOutputType NV12: {e}")))?;

    Ok(OutputLayout {
        coded_height: fallback_h,
        display_width: fallback_w,
        display_height: fallback_h,
        stride: fallback_w,
        buf_size: fallback_w * fallback_h * 3 / 2,
    })
}

unsafe fn create_sample_from_bytes(data: &[u8]) -> Result<IMFSample, VideoError> {
    let sample = unsafe { MFCreateSample() }
        .map_err(|e| VideoError::Decode("MediaFoundation", e.to_string()))?;
    let buf = unsafe { MFCreateMemoryBuffer(data.len() as u32) }
        .map_err(|e| VideoError::Decode("MediaFoundation", e.to_string()))?;
    let mut ptr = std::ptr::null_mut();
    unsafe { buf.Lock(&mut ptr, None, None) }
        .map_err(|e| VideoError::Decode("MediaFoundation", e.to_string()))?;
    unsafe {
        std::ptr::copy_nonoverlapping(data.as_ptr(), ptr, data.len());
        buf.Unlock()
            .map_err(|e| VideoError::Decode("MediaFoundation", e.to_string()))?;
        buf.SetCurrentLength(data.len() as u32)
            .map_err(|e| VideoError::Decode("MediaFoundation", e.to_string()))?;
        sample
            .AddBuffer(&buf)
            .map_err(|e| VideoError::Decode("MediaFoundation", e.to_string()))?;
    }
    Ok(sample)
}

unsafe fn create_sample_with_capacity(capacity: u32) -> Result<IMFSample, VideoError> {
    let sample = unsafe { MFCreateSample() }
        .map_err(|e| VideoError::Decode("MediaFoundation", e.to_string()))?;
    let buf = unsafe { MFCreateMemoryBuffer(capacity) }
        .map_err(|e| VideoError::Decode("MediaFoundation", e.to_string()))?;
    unsafe {
        sample
            .AddBuffer(&buf)
            .map_err(|e| VideoError::Decode("MediaFoundation", e.to_string()))?;
    }
    Ok(sample)
}
