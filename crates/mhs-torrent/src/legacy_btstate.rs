use std::io::Write as _;
use std::path::{Path, PathBuf};

use mhs_core::error::{MhsError, MhsResult};
use mhs_core::models::DownloadItem;
use mhs_core::path_safety::{
    is_unc_or_device_path, resolve_path_strictly_under_root, sanitize_file_name,
};
use mhs_core::serde_compat::strip_utf8_bom;
use mhs_win32::acl::create_restricted_file;
use mhs_win32::{Win32Error, has_reparse_point_in_path, move_file_atomic};
use rand::RngCore as _;
use serde::{Deserialize, Serialize};

const MAX_BTSTATE_FILE_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BtStateDiskJson {
    #[serde(default = "default_version")]
    version: u32,
    #[serde(default)]
    info_hash_hex: String,
    #[serde(default)]
    piece_bitfield: String,
    #[serde(default)]
    selected_files: Vec<usize>,
    #[serde(default)]
    uploaded_bytes: u64,
    #[serde(default)]
    downloaded_bytes: u64,
    #[serde(default)]
    seeding_elapsed_secs: u64,
}

fn default_version() -> u32 {
    1
}

/// `.mhs.btstate` v1.2.4-compatible torrent resume & seeding ledger state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TorrentBtState {
    pub version: u32,
    pub info_hash_hex: String,
    pub piece_bitfield: Vec<bool>,
    pub selected_files: Vec<usize>,
    pub uploaded_bytes: u64,
    pub downloaded_bytes: u64,
    pub seeding_elapsed_secs: u64,
}

impl TorrentBtState {
    /// Creates an empty state matching `info_hash_hex` and `piece_count`.
    pub fn new(info_hash_hex: impl Into<String>, piece_count: usize) -> Self {
        Self {
            version: 1,
            info_hash_hex: info_hash_hex.into(),
            piece_bitfield: vec![false; piece_count],
            selected_files: Vec::new(),
            uploaded_bytes: 0,
            downloaded_bytes: 0,
            seeding_elapsed_secs: 0,
        }
    }

    /// Computes the canonical `.<16hex>.mhs.btstate` path strictly under `root_save_dir`.
    pub fn state_file_path(root_save_dir: &Path, info_hash_hex: &str) -> MhsResult<PathBuf> {
        let prefix_raw: String = info_hash_hex.chars().take(16).collect();
        let safe_prefix = if prefix_raw.is_empty() {
            "bt".to_string()
        } else {
            sanitize_file_name(&prefix_raw)
        };
        let file_name = format!(".{safe_prefix}.mhs.btstate");
        resolve_path_strictly_under_root(root_save_dir, &file_name)
    }

    /// Loads either a v1.2.4 ASCII `'0'`/`'1'` bitstring or a structured JSON `.mhs.btstate` file.
    pub fn load(path: &Path, piece_count: usize) -> MhsResult<Self> {
        let path_str = path
            .to_str()
            .ok_or_else(|| MhsError::PathUnsafe("non-UTF-8 .mhs.btstate path".into()))?;
        if is_unc_or_device_path(path_str) || has_reparse_point_in_path(path) {
            return Err(MhsError::PathUnsafe(format!(
                "unsafe or reparse-point .mhs.btstate path: {}",
                path.display()
            )));
        }
        let meta = std::fs::metadata(path)?;
        if meta.len() > MAX_BTSTATE_FILE_BYTES {
            return Err(MhsError::ArchiveUnsafe(
                ".mhs.btstate exceeds 16 MiB bound".into(),
            ));
        }

        let raw_bytes = std::fs::read(path)?;
        let text_raw = String::from_utf8_lossy(strip_utf8_bom(&raw_bytes));
        let text = text_raw.trim();
        if text.is_empty() {
            return Ok(Self::new("", piece_count));
        }

        if text.starts_with('{') {
            let parsed: BtStateDiskJson = serde_json::from_str(text)?;
            let mut bits = vec![false; piece_count];
            for (idx, b) in parsed.piece_bitfield.trim().bytes().enumerate() {
                if idx >= piece_count {
                    break;
                }
                bits[idx] = b == b'1';
            }
            return Ok(Self {
                version: parsed.version,
                info_hash_hex: parsed.info_hash_hex,
                piece_bitfield: bits,
                selected_files: parsed.selected_files,
                uploaded_bytes: parsed.uploaded_bytes,
                downloaded_bytes: parsed.downloaded_bytes,
                seeding_elapsed_secs: parsed.seeding_elapsed_secs,
            });
        }

        // Legacy v1.2.4 plain ASCII '0'/'1' bitfield
        let mut bits = vec![false; piece_count];
        for (idx, ch) in text.bytes().enumerate() {
            if idx >= piece_count {
                break;
            }
            match ch {
                b'1' => bits[idx] = true,
                b'0' => bits[idx] = false,
                _ => {
                    return Err(MhsError::ArchiveUnsafe(format!(
                        "corrupt character 0x{ch:02x} in legacy .mhs.btstate"
                    )));
                }
            }
        }
        Ok(Self {
            version: 1,
            info_hash_hex: String::new(),
            piece_bitfield: bits,
            selected_files: Vec::new(),
            uploaded_bytes: 0,
            downloaded_bytes: 0,
            seeding_elapsed_secs: 0,
        })
    }

    /// Encodes `piece_bitfield` as an ASCII `'0'`/`'1'` string matching v1.2.4.
    pub fn to_bitstring(&self) -> String {
        let mut out = String::with_capacity(self.piece_bitfield.len());
        for &done in &self.piece_bitfield {
            out.push(if done { '1' } else { '0' });
        }
        out
    }

    /// Computes share ratio `uploaded_bytes / downloaded_bytes` (`0.0` if `downloaded_bytes == 0`).
    pub fn share_ratio(&self) -> f64 {
        if self.downloaded_bytes == 0 {
            0.0
        } else {
            self.uploaded_bytes as f64 / self.downloaded_bytes as f64
        }
    }

    /// Fills `selected_files`, `uploaded_bytes`, and `downloaded_bytes` from a v1.2.4 [`DownloadItem`] when empty.
    pub fn hydrate_from_legacy_item(&mut self, item: &DownloadItem) {
        if self.selected_files.is_empty() && !item.selected_torrent_files.is_empty() {
            self.selected_files = item
                .selected_torrent_files
                .iter()
                .filter_map(|&idx| usize::try_from(idx).ok())
                .collect();
        }
        if self.uploaded_bytes == 0 && item.torrent_uploaded_bytes > 0 {
            self.uploaded_bytes = item.torrent_uploaded_bytes as u64;
        }
        if self.downloaded_bytes == 0 && item.downloaded_bytes > 0 {
            self.downloaded_bytes = item.downloaded_bytes as u64;
        }
    }

    /// Saves structured `.mhs.btstate` atomically with a restricted Windows DACL and reparse checks.
    pub fn save(&self, path: &Path) -> MhsResult<()> {
        let disk = BtStateDiskJson {
            version: self.version,
            info_hash_hex: self.info_hash_hex.clone(),
            piece_bitfield: self.to_bitstring(),
            selected_files: self.selected_files.clone(),
            uploaded_bytes: self.uploaded_bytes,
            downloaded_bytes: self.downloaded_bytes,
            seeding_elapsed_secs: self.seeding_elapsed_secs,
        };
        let payload = serde_json::to_vec(&disk)?;
        write_restricted_atomic(path, &payload)
    }

    /// Saves raw v1.2.4 ASCII `'0'`/`'1'` bitfield atomically with a restricted Windows DACL.
    pub fn save_legacy_bitstring(&self, path: &Path) -> MhsResult<()> {
        write_restricted_atomic(path, self.to_bitstring().as_bytes())
    }
}

fn map_win32_err(err: Win32Error) -> MhsError {
    match err {
        Win32Error::Io { source, .. } => MhsError::Io(source),
        Win32Error::ReparsePointDetected(p) => {
            MhsError::PathUnsafe(format!("unsafe NTFS reparse point detected: {p}"))
        }
        Win32Error::PathUnsafe(msg) => MhsError::PathUnsafe(msg),
        other => MhsError::Io(std::io::Error::other(other.to_string())),
    }
}

fn write_restricted_atomic(path: &Path, payload: &[u8]) -> MhsResult<()> {
    let path_str = path
        .to_str()
        .ok_or_else(|| MhsError::PathUnsafe("non-UTF-8 target path".into()))?;
    if is_unc_or_device_path(path_str) || has_reparse_point_in_path(path) {
        return Err(MhsError::PathUnsafe(format!(
            "unsafe or reparse-point target path: {}",
            path.display()
        )));
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| MhsError::PathUnsafe("missing parent directory".into()))?;
    std::fs::create_dir_all(parent)?;
    if has_reparse_point_in_path(path) {
        return Err(MhsError::PathUnsafe(format!(
            "reparse point detected after dir creation: {}",
            path.display()
        )));
    }

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| MhsError::PathUnsafe("invalid target file name".into()))?;
    let nonce = rand::thread_rng().next_u64();
    let tmp_path = parent.join(format!(".{file_name}.tmp.{nonce:016x}"));

    {
        let mut f = create_restricted_file(&tmp_path).map_err(map_win32_err)?;
        if let Err(e) = f.write_all(payload).and_then(|_| f.sync_all()) {
            drop(f);
            let _ = std::fs::remove_file(&tmp_path);
            return Err(MhsError::Io(e));
        }
    }

    if let Err(e) = move_file_atomic(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(map_win32_err(e));
    }
    Ok(())
}
