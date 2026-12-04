//! Layer 2 lock-free dynamic segment engine, overlapped sparse disk pool, BrowserRelayHub, parallel HLS, FTP, scheduler and post-processor.

pub mod disk_pool;
pub mod http_transfer;
pub mod relay_hub;
pub mod segment_table;

pub use disk_pool::{DEFAULT_DISK_QUEUE_CAPACITY, DISK_WRITE_CHUNK_BYTES, OverlappedDiskPool};
pub use http_transfer::{
    DynamicSegmentEngine, ProgressCallback, TransferOutcome, TransferProgress,
    googlevideo_burst_slice_bytes, is_direct_mobile_googlevideo_url, is_googlevideo_url,
    is_real_googlevideo_domain, parse_retry_after_secs, sanitize_googlevideo_url,
};
pub use relay_hub::{
    BrowserRelayHub, MAX_RELAY_CHUNK_BYTES, MAX_RELAY_REPORTED_BYTES, MAX_RELAY_SEEK_GAP_BYTES,
    MAX_RELAY_TOTAL_BYTES, MAX_RELAY_WAIT, RELAY_ABANDONED_TIMEOUT, RELAY_IDLE_ACTIVE_TIMEOUT,
    RELAY_IDLE_NO_BYTES_TIMEOUT, RELAY_UNCLAIMED_TIMEOUT, RelayChunkStatus, RelayJobDto,
    RelayJobHandle, RelayJobRequest, RelayProgressCallback, RelayTimeouts,
};
pub use segment_table::{
    AtomicSegmentSlot, DEFAULT_MAX_CONNECTIONS, DEFAULT_MAX_DYNAMIC_SEGMENTS, DONOR_FLOOR_BYTES,
    MIN_MULTI_SEGMENT_BYTES, MIN_STEAL_REMAINING_BYTES, OPEN_END, PAGE_ALIGNMENT_BYTES,
    SLOT_ACTIVE, SLOT_CANCELLED, SLOT_COMPLETED, SLOT_ERROR, SLOT_FREE, SLOT_PENDING,
    SLOT_RESERVED, SegmentTable, UNLOCKED_MAX_CONNECTIONS, UNLOCKED_MAX_DYNAMIC_SEGMENTS,
};

use mhs_core::error::MhsError;
use mhs_win32::Win32Error;

pub(crate) fn map_win32(err: Win32Error) -> MhsError {
    match err {
        Win32Error::Io { source, .. } => MhsError::Io(source),
        Win32Error::ReparsePointDetected(p) => MhsError::PathUnsafe(format!(
            "unsafe NTFS reparse point or junction detected: {p}"
        )),
        Win32Error::PathUnsafe(msg) => MhsError::PathUnsafe(msg),
        Win32Error::Fat32FileTooLarge {
            filesystem,
            root,
            required_bytes,
        } => MhsError::Io(std::io::Error::other(format!(
            "file size ({required_bytes} bytes) exceeds 4 GiB-1 limit on {filesystem} volume {root}"
        ))),
        Win32Error::InsufficientDiskSpace {
            root,
            available_bytes,
            required_with_margin_bytes,
        } => MhsError::Io(std::io::Error::other(format!(
            "insufficient disk space on {root}: {available_bytes} bytes available, {required_with_margin_bytes} bytes required"
        ))),
        other => MhsError::Io(std::io::Error::other(other.to_string())),
    }
}
