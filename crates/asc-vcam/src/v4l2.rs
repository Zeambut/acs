use std::fs::{File, OpenOptions};
use std::io::Write;

use crate::VcamError;

pub struct V4l2VirtualCam {
    device: File,
}

impl V4l2VirtualCam {
    pub fn open(path: &str, _width: u32, _height: u32) -> Result<Self, VcamError> {
        let device = OpenOptions::new()
            .write(true)
            .open(path)
            .map_err(|e| VcamError::Init(format!("Failed to open V4L2 device {path}: {e}")))?;
        Ok(Self { device })
    }

    pub fn write_nv12(&mut self, nv12: &[u8]) -> Result<(), VcamError> {
        self.device
            .write_all(nv12)
            .map_err(|e| VcamError::Write(e.to_string()))
    }
}
