use thiserror::Error;

#[derive(Error, Debug)]
pub enum CoreError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Socket scan error: {0}")]
    SocketScan(String),

    #[error("Process error: {0}")]
    Process(String),

    #[error("Invalid PID {pid}: {reason}")]
    InvalidPid { pid: u32, reason: String },

    #[error("Process not found with PID: {0}")]
    ProcessNotFound(u32),

    #[error("Permission denied when accessing PID {0}. Elevated privileges required.")]
    PermissionDenied(u32),

    #[error("Failed to terminate process {pid}: {reason}")]
    TerminationFailed { pid: u32, reason: String },

    #[error("Process {pid} is still running after {signal} (waited {waited_ms}ms)")]
    StillRunning {
        pid: u32,
        signal: &'static str,
        waited_ms: u64,
    },

    #[error("Quick action failed: {0}")]
    ActionFailed(String),

    #[error("Failed to read config file at {path}: {reason}")]
    ConfigRead { path: String, reason: String },

    #[error("Invalid config file at {path}: {reason}")]
    ConfigParse { path: String, reason: String },
}
