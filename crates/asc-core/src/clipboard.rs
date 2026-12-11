use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use arboard::Clipboard;
use parking_lot::Mutex;
use tracing::warn;

pub struct ClipboardSync {
    last_text: Mutex<String>,
    sequence: AtomicU64,
}

impl ClipboardSync {
    pub fn new() -> Arc<Self> {
        let initial = read_host_clipboard().unwrap_or_default();
        Arc::new(Self {
            last_text: Mutex::new(initial),
            sequence: AtomicU64::new(1),
        })
    }

    pub fn apply_from_device(&self, text: String) {
        let mut last = self.last_text.lock();
        if *last == text {
            return;
        }
        *last = text.clone();
        drop(last);

        if let Err(err) = write_host_clipboard(&text) {
            warn!("Failed to write host clipboard: {err}");
        }
    }

    pub fn poll_host_change(&self) -> Option<(u64, String)> {
        let current = read_host_clipboard()?;
        if current.is_empty() {
            return None;
        }
        let mut last = self.last_text.lock();
        if *last == current {
            return None;
        }
        *last = current.clone();
        let seq = self.sequence.fetch_add(1, Ordering::Relaxed);
        Some((seq, current))
    }

    pub fn next_sequence(&self) -> u64 {
        self.sequence.fetch_add(1, Ordering::Relaxed)
    }
}

pub fn read_host_clipboard() -> Option<String> {
    let mut cb = Clipboard::new().ok()?;
    cb.get_text().ok()
}

pub fn write_host_clipboard(text: &str) -> Result<(), arboard::Error> {
    let mut cb = Clipboard::new()?;
    cb.set_text(text.to_owned())
}
