pub mod convert;
#[cfg(target_os = "linux")]
pub mod v4l2;
#[cfg(windows)]
pub mod obs_shm;

pub use convert::bgra_to_nv12;

#[derive(Debug, thiserror::Error)]
pub enum VcamError {
    #[error("virtual camera init failed: {0}")]
    Init(String),

    #[error("virtual camera write failed: {0}")]
    Write(String),
}

pub struct VirtualCamSink {
    #[cfg(windows)]
    inner: obs_shm::ObsVirtualCam,
    #[cfg(target_os = "linux")]
    inner: v4l2::V4l2VirtualCam,
    width: u32,
    height: u32,
}

impl VirtualCamSink {
    pub fn start(width: u32, height: u32, fps: u32) -> Result<Self, VcamError> {
        let w = (width & !1).max(16);
        let h = (height & !1).max(16);
        #[cfg(windows)]
        let inner = obs_shm::ObsVirtualCam::create(w, h, fps.max(1))?;
        #[cfg(target_os = "linux")]
        let inner = v4l2::V4l2VirtualCam::open("/dev/video2", w, h)?;

        Ok(Self {
            inner,
            width: w,
            height: h,
        })
    }

    pub fn backend_name(&self) -> &'static str {
        #[cfg(windows)]
        {
            "OBS Virtual Camera (Windows Shared Memory)"
        }
        #[cfg(target_os = "linux")]
        {
            "V4L2 Loopback (/dev/video2)"
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            "Virtual Camera"
        }
    }

    pub fn push_bgra(&mut self, width: u32, height: u32, bgra: &[u8]) -> Result<(), VcamError> {
        let w = (width & !1).max(16);
        let h = (height & !1).max(16);

        if w != self.width || h != self.height {
            #[cfg(windows)]
            {
                self.inner = obs_shm::ObsVirtualCam::create(w, h, 60)?;
            }
            #[cfg(target_os = "linux")]
            {
                self.inner = v4l2::V4l2VirtualCam::open("/dev/video2", w, h)?;
            }
            self.width = w;
            self.height = h;
        }

        let nv12 = bgra_to_nv12(bgra, width as usize, height as usize, w as usize, h as usize);
        self.inner.write_nv12(&nv12)
    }
}
