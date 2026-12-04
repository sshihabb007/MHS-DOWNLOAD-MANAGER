//! Layer 3 AppKernel composition root, command bus, 60Hz ArcSwap UI snapshots, and unified legacy/modern CLI parser.

pub mod cli_args;
pub mod kernel;
pub mod snapshot;

#[allow(unused_imports)]
use mhs_media as _;
#[cfg(feature = "torrent")]
#[allow(unused_imports)]
use mhs_torrent as _;

pub use cli_args::{CliCommand, CliSubcommand, LaunchMode, ParsedCliArgs};
pub use kernel::{
    ActionOutcome, AddDownloadRequest, AppKernel, BatchCaptureRequest, BatchLinkEntry,
    StatusFilter, StatusItemView, normalize_safe_capture_save_directory,
    try_validate_local_torrent_file_path,
};
pub use snapshot::{
    CommandOutcome, DownloadRowView, EngineCommand, MIN_SNAPSHOT_INTERVAL, QueueSummaryView,
    SnapshotBus, SnapshotWakeupHook, UiEvent, UiSnapshot, UpdateStatusView,
};
