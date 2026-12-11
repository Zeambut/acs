use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum AdbError {
    #[error("adb executable not found. Install Android Platform-Tools or set ADB_PATH.")]
    AdbNotFound,

    #[error("server binary not found at {0}. Build server (server\\build.ps1) first.")]
    ServerBinaryNotFound(PathBuf),

    #[error("adb command failed ({cmd}): {stderr}")]
    CommandFailed { cmd: String, stderr: String },

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}
