use serde::{Deserialize, Serialize};

/// Maximum piece buckets emitted in [`TorrentTelemetrySnapshot`] (`512`, matching v1.2.4).
pub const MAX_TELEMETRY_PIECE_BUCKETS: usize = 512;

/// Piece bucket state: missing or unselected.
pub const PIECE_STATE_MISSING: u8 = 0;
/// Piece bucket state: currently downloading / in-flight.
pub const PIECE_STATE_IN_FLIGHT: u8 = 1;
/// Piece bucket state: SHA-1 verified on disk.
pub const PIECE_STATE_VERIFIED: u8 = 2;

/// Lifecycle state of an active or paused torrent session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TorrentSessionStatus {
    Queued,
    ResolvingMetadata,
    Checking,
    Downloading,
    Seeding,
    Paused,
    Completed,
    Error,
    Stopped,
}

/// Telemetry for an individual connected or recently seen BitTorrent peer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TorrentPeerTelemetry {
    pub endpoint: String,
    pub ip: String,
    pub country_code: String,
    pub country_badge: String,
    pub client_name: String,
    pub direction: String,
    pub flags: String,
    pub downloaded_bytes: u64,
    pub uploaded_bytes: u64,
    pub progress_percent: f64,
}

/// Telemetry for a single HTTP or UDP tracker announce.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TorrentTrackerTelemetry {
    pub url: String,
    pub status: String,
    pub peers_returned: usize,
    pub seeders: i64,
    pub leechers: i64,
    pub last_announce_utc: String,
}

/// Per-file byte progress inside a torrent session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TorrentFileTelemetry {
    pub index: usize,
    pub relative_path: String,
    pub size_bytes: u64,
    pub completed_bytes: u64,
    pub selected: bool,
}

/// Complete live telemetry snapshot for UI, CLI, and MCP inspectors.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TorrentTelemetrySnapshot {
    pub item_id: String,
    pub info_hash_hex: String,
    pub name: String,
    pub status: TorrentSessionStatus,
    pub is_private: bool,
    pub is_seeding: bool,
    pub dht_enabled: bool,
    pub pex_enabled: bool,
    pub lsd_enabled: bool,
    pub zero_udp_leak_enforced: bool,
    pub listen_port: u16,
    pub piece_count: usize,
    pub completed_pieces: usize,
    pub needed_pieces: usize,
    pub total_bytes: u64,
    pub downloaded_bytes: u64,
    pub uploaded_bytes: u64,
    pub download_speed_bps: f64,
    pub upload_speed_bps: f64,
    pub share_ratio: f64,
    pub seeders: i64,
    pub leechers: i64,
    pub active_peers: usize,
    pub total_known_peers: usize,
    pub dht_peers_found: usize,
    pub pex_peers_found: usize,
    pub lsd_peers_found: usize,
    pub piece_states: Vec<u8>,
    pub piece_availability: Vec<u32>,
    pub peers: Vec<TorrentPeerTelemetry>,
    pub trackers: Vec<TorrentTrackerTelemetry>,
    pub files: Vec<TorrentFileTelemetry>,
    pub error_message: Option<String>,
}

/// Downsamples per-piece `done`, `in_flight`, and `availability` slices into at most
/// `512` buckets matching `ShihabTorrentManager` telemetry semantics.
pub fn downsample_piece_buckets(
    done: &[bool],
    in_flight: &[bool],
    availability: &[u32],
) -> (Vec<u8>, Vec<u32>) {
    let piece_count = done.len();
    if piece_count == 0 {
        return (Vec::new(), Vec::new());
    }
    let bucket_count = piece_count.min(MAX_TELEMETRY_PIECE_BUCKETS);
    let mut states = vec![PIECE_STATE_MISSING; bucket_count];
    let mut avail = vec![0u32; bucket_count];

    if bucket_count == piece_count {
        for p in 0..piece_count {
            states[p] = if done[p] {
                PIECE_STATE_VERIFIED
            } else if in_flight.get(p).copied().unwrap_or(false) {
                PIECE_STATE_IN_FLIGHT
            } else {
                PIECE_STATE_MISSING
            };
            avail[p] = availability.get(p).copied().unwrap_or(0);
        }
        return (states, avail);
    }

    for b in 0..bucket_count {
        let p_start = (b * piece_count) / bucket_count;
        let mut p_end = ((b + 1) * piece_count) / bucket_count;
        if p_end <= p_start {
            p_end = piece_count.min(p_start + 1);
        }
        let span = p_end - p_start;
        let mut done_in_b = 0usize;
        let mut any_in_flight = false;
        let mut max_avail = 0u32;

        for (p, &is_done) in done.iter().enumerate().take(p_end).skip(p_start) {
            if is_done {
                done_in_b += 1;
            } else if in_flight.get(p).copied().unwrap_or(false) {
                any_in_flight = true;
            }
            if let Some(&a) = availability.get(p) {
                max_avail = max_avail.max(a);
            }
        }

        states[b] = if done_in_b == span {
            PIECE_STATE_VERIFIED
        } else if any_in_flight {
            PIECE_STATE_IN_FLIGHT
        } else if done_in_b * 2 >= span {
            PIECE_STATE_VERIFIED
        } else if done_in_b > 0 {
            PIECE_STATE_IN_FLIGHT
        } else {
            PIECE_STATE_MISSING
        };
        avail[b] = max_avail;
    }

    (states, avail)
}
