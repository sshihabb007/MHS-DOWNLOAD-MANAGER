//! Layer 2 BitTorrent P2P session, DHT/PEX/WebSeed/blocklist, bencode/.torrent creator, and `.mhs.btstate` importer.

pub mod bencode;
pub mod blocklist;
pub mod creator;
pub mod legacy_btstate;
pub mod session;
pub mod telemetry;
pub mod webseed;

pub use bencode::{
    BencodeDecodeOptions, BencodeNode, BencodeValue, MAX_BENCODE_DEPTH, compute_info_hash_v1,
    compute_info_hash_v2, decode_btih_hex_or_base32, encode_bencode, hex_lower, parse_bencode,
    parse_bencode_lenient, parse_bencode_lenient_prefix, parse_bencode_with_options,
    parse_bep53_select_only,
};
pub use blocklist::{IpRange, MAX_BLOCKLIST_BYTES, PeerBlocklist};
pub use creator::{
    CREATED_BY_LABEL, CreateTorrentRequest, CreatedTorrentResult, MAX_PIECE_LENGTH_BYTES,
    MIN_PIECE_LENGTH_BYTES, auto_select_piece_length, create_torrent_file,
};
pub use legacy_btstate::TorrentBtState;
pub use session::{
    AddTorrentRequest, SwarmPrivacyPolicy, TorrentFileEntry, TorrentHandle, TorrentMetadata,
    TorrentService, inspect_torrent_bytes, inspect_torrent_file, parse_magnet_uri,
};
pub use telemetry::{
    MAX_TELEMETRY_PIECE_BUCKETS, PIECE_STATE_IN_FLIGHT, PIECE_STATE_MISSING, PIECE_STATE_VERIFIED,
    TorrentFileTelemetry, TorrentPeerTelemetry, TorrentSessionStatus, TorrentTelemetrySnapshot,
    TorrentTrackerTelemetry, downsample_piece_buckets,
};
pub use webseed::{build_webseed_file_url, fetch_webseed_piece};
