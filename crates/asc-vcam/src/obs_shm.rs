use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use tracing::info;
use windows::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
    PAGE_READWRITE, UnmapViewOfFile,
};
use windows::core::w;

use crate::VcamError;

const QUEUE_STATE_STARTING: u32 = 1;
const QUEUE_STATE_READY: u32 = 2;
const QUEUE_STATE_STOPPING: u32 = 3;

#[repr(C)]
struct ObsQueueHeader {
    write_idx: AtomicU32,
    read_idx: AtomicU32,
    state: AtomicU32,
    offsets: [u32; 3],
    queue_type: u32,
    cx: u32,
    cy: u32,
    interval: u64,
    reserved: [u32; 8],
}

pub struct ObsVirtualCam {
    handle: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    frame_size: usize,
    offsets: [usize; 3],
    write_idx: u32,
}

unsafe impl Send for ObsVirtualCam {}

impl ObsVirtualCam {
    pub fn create(width: u32, height: u32, fps: u32) -> Result<Self, VcamError> {
        let frame_size = (width as usize) * (height as usize) * 3 / 2;
        let header_size = align32(std::mem::size_of::<ObsQueueHeader>());
        let slot_size = align32(8 + frame_size);
        let offsets = [
            header_size,
            header_size + slot_size,
            header_size + slot_size * 2,
        ];
        let total_size = header_size + slot_size * 3;

        unsafe {
            let handle = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                None,
                PAGE_READWRITE,
                (total_size as u64 >> 32) as u32,
                (total_size & 0xFFFF_FFFF) as u32,
                w!("OBSVirtualCamVideo"),
            )
            .map_err(|e| VcamError::Init(format!("CreateFileMappingW(OBSVirtualCamVideo): {e}")))?;

            let view = MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, total_size);
            if view.Value.is_null() {
                let _ = CloseHandle(handle);
                return Err(VcamError::Init("MapViewOfFile returned null".into()));
            }

            let hdr = &mut *(view.Value as *mut ObsQueueHeader);
            hdr.state.store(QUEUE_STATE_STARTING, Ordering::SeqCst);
            hdr.write_idx.store(0, Ordering::SeqCst);
            hdr.read_idx.store(0, Ordering::SeqCst);
            hdr.offsets = [offsets[0] as u32, offsets[1] as u32, offsets[2] as u32];
            hdr.queue_type = 0; // VIDEO
            hdr.cx = width;
            hdr.cy = height;
            hdr.interval = 10_000_000u64 / (fps.max(1) as u64); // 100ns units
            hdr.reserved = [0; 8];
            hdr.state.store(QUEUE_STATE_READY, Ordering::SeqCst);

            info!(width, height, fps, "OBS Virtual Camera shared memory ready");

            Ok(Self {
                handle,
                view,
                frame_size,
                offsets,
                write_idx: 0,
            })
        }
    }

    pub fn write_nv12(&mut self, nv12: &[u8]) -> Result<(), VcamError> {
        if nv12.len() < self.frame_size {
            return Err(VcamError::Write("NV12 buffer smaller than frame size".into()));
        }

        let next_idx = self.write_idx.wrapping_add(1);
        let slot = (next_idx % 3) as usize;
        let offset = self.offsets[slot];

        let ts_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);

        unsafe {
            let base = self.view.Value as *mut u8;
            let slot_ptr = base.add(offset);
            std::ptr::write_unaligned(slot_ptr as *mut u64, ts_ns);
            std::ptr::copy_nonoverlapping(nv12.as_ptr(), slot_ptr.add(8), self.frame_size);

            let hdr = &*(self.view.Value as *const ObsQueueHeader);
            hdr.write_idx.store(next_idx, Ordering::Release);
            hdr.read_idx.store(next_idx, Ordering::Release);
        }

        self.write_idx = next_idx;
        Ok(())
    }
}

impl Drop for ObsVirtualCam {
    fn drop(&mut self) {
        unsafe {
            if !self.view.Value.is_null() {
                let hdr = &*(self.view.Value as *const ObsQueueHeader);
                hdr.state.store(QUEUE_STATE_STOPPING, Ordering::SeqCst);
                let _ = UnmapViewOfFile(self.view);
            }
            let _ = CloseHandle(self.handle);
        }
    }
}

fn align32(v: usize) -> usize {
    (v + 31) & !31
}
