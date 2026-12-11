use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use parking_lot::RwLock;

#[derive(Debug, Clone)]
pub struct VideoFrame {
    pub width: u32,
    pub height: u32,
    pub pts_us: u64,
    pub sequence: u64,
    pub bgra: Vec<u8>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct StreamStats {
    pub width: u32,
    pub height: u32,
    pub fps: f32,
    pub bitrate_kbps: u32,
    pub frames_decoded: u64,
}

pub struct FrameBuffer {
    latest: RwLock<Option<Arc<VideoFrame>>>,
    stats: RwLock<StreamStats>,
    sequence: AtomicU64,
    window_start: RwLock<Instant>,
    window_frames: AtomicU64,
    window_bytes: AtomicU64,
}

impl FrameBuffer {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            latest: RwLock::new(None),
            stats: RwLock::new(StreamStats::default()),
            sequence: AtomicU64::new(0),
            window_start: RwLock::new(Instant::now()),
            window_frames: AtomicU64::new(0),
            window_bytes: AtomicU64::new(0),
        })
    }

    pub fn record_encoded_bytes(&self, bytes: usize) {
        self.window_bytes.fetch_add(bytes as u64, Ordering::Relaxed);
    }

    pub fn push_frame(&self, width: u32, height: u32, pts_us: u64, bgra: Vec<u8>) -> u64 {
        let seq = self.sequence.fetch_add(1, Ordering::Relaxed) + 1;
        let frame = Arc::new(VideoFrame {
            width,
            height,
            pts_us,
            sequence: seq,
            bgra,
        });
        *self.latest.write() = Some(frame);

        let w_frames = self.window_frames.fetch_add(1, Ordering::Relaxed) + 1;
        let now = Instant::now();
        let elapsed = now.duration_since(*self.window_start.read()).as_secs_f32();

        let mut stats = self.stats.write();
        stats.width = width;
        stats.height = height;
        stats.frames_decoded = seq;

        if elapsed >= 0.5 {
            let bytes = self.window_bytes.swap(0, Ordering::Relaxed);
            self.window_frames.store(0, Ordering::Relaxed);
            *self.window_start.write() = now;
            stats.fps = w_frames as f32 / elapsed;
            stats.bitrate_kbps = ((bytes as f32 * 8.0) / (elapsed * 1000.0)) as u32;
        }

        seq
    }

    pub fn latest_frame(&self) -> Option<Arc<VideoFrame>> {
        self.latest.read().clone()
    }

    pub fn stats(&self) -> StreamStats {
        *self.stats.read()
    }

    pub fn clear(&self) {
        *self.latest.write() = None;
        *self.stats.write() = StreamStats::default();
        self.window_frames.store(0, Ordering::Relaxed);
        self.window_bytes.store(0, Ordering::Relaxed);
        *self.window_start.write() = Instant::now();
    }
}
