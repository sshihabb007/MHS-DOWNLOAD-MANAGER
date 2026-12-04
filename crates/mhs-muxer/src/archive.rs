use std::cell::RefCell;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use flate2::bufread::MultiGzDecoder;
use mhs_core::error::{MhsError, MhsResult};
use mhs_core::path_safety::{sanitize_file_name, validate_relative_path_segments};
use tar::{Archive as TarArchive, EntryType};
use uuid::Uuid;
use zeroize::Zeroizing;
use zip::ZipArchive;
use zip::read::HasZipMetadata;
use zip::result::ZipError;

use crate::{ensure_safe_path, map_win32};

/// Maximum decompressed bytes permitted per extraction by default (20 GiB).
pub const DEFAULT_MAX_DECOMPRESSED_BYTES: u64 = 20 * 1024 * 1024 * 1024;
/// Grace threshold below which compression-ratio bomb checks do not trigger (10 MiB).
pub const RATIO_GRACE_BYTES: u64 = 10 * 1024 * 1024;
/// Maximum permitted decompressed-to-compressed ratio strictly above [`RATIO_GRACE_BYTES`].
pub const MAX_COMPRESSION_RATIO: f64 = 200.0;
/// Maximum number of archive entries permitted in a single extraction.
pub const MAX_EXTRACTED_ENTRIES: usize = 100_000;
/// Maximum directory/path segment depth permitted inside an archive.
pub const MAX_DIRECTORY_DEPTH: usize = 64;

const MIN_DISK_BUDGET_FLOOR_BYTES: u64 = 64 * 1024 * 1024;
const MAX_TAR_METADATA_BLOCK_BYTES: u64 = 65_536;
const STREAM_COPY_BUFFER_BYTES: usize = 64 * 1024;

// Unix file type bits in the upper 16 bits of ZIP `external_file_attributes`
const S_IFMT_TOP: u32 = 0xF000;
const S_IFIFO_TOP: u32 = 0x1000;
const S_IFCHR_TOP: u32 = 0x2000;
const S_IFBLK_TOP: u32 = 0x6000;
const S_IFLNK_TOP: u32 = 0xA000;
const S_IFSOCK_TOP: u32 = 0xC000;
// Windows `FILE_ATTRIBUTE_REPARSE_POINT` in lower 16 bits of `external_file_attributes`
const WIN_ATTR_REPARSE_POINT: u32 = 0x0400;

/// Controls whether extracted files are wrapped in a subfolder under `dest_dir`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SubfolderMode {
    /// Unwraps single-root archives directly into `dest_dir`; wraps multi-root archives under `<dest_dir>/<stem>`.
    #[default]
    Smart,
    /// Always extracts into `<dest_dir>/<stem>`.
    Always,
    /// Always extracts directly into `dest_dir`.
    Never,
}

/// Request specification for [`SafeArchiveExtractor::extract`] / [`extract_archive`].
#[derive(Clone)]
pub struct ExtractRequest {
    pub archive_path: PathBuf,
    pub dest_dir: PathBuf,
    pub subfolder_mode: SubfolderMode,
    pub passwords: Vec<Zeroizing<String>>,
    pub write_motw: bool,
    pub host_url: String,
    pub referrer_url: String,
    pub delete_archive_on_success: bool,
    pub max_decompressed_bytes: u64,
}

impl Default for ExtractRequest {
    fn default() -> Self {
        Self {
            archive_path: PathBuf::new(),
            dest_dir: PathBuf::new(),
            subfolder_mode: SubfolderMode::Smart,
            passwords: Vec::new(),
            write_motw: true,
            host_url: String::new(),
            referrer_url: String::new(),
            delete_archive_on_success: false,
            max_decompressed_bytes: DEFAULT_MAX_DECOMPRESSED_BYTES,
        }
    }
}

impl fmt::Debug for ExtractRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExtractRequest")
            .field("archive_path", &self.archive_path)
            .field("dest_dir", &self.dest_dir)
            .field("subfolder_mode", &self.subfolder_mode)
            .field("passwords_count", &self.passwords.len())
            .field("write_motw", &self.write_motw)
            .field("host_url", &self.host_url)
            .field("referrer_url", &self.referrer_url)
            .field("delete_archive_on_success", &self.delete_archive_on_success)
            .field("max_decompressed_bytes", &self.max_decompressed_bytes)
            .finish()
    }
}

/// Result summary returned upon successful archive extraction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractResult {
    pub output_root: PathBuf,
    pub extracted_files: usize,
    pub total_bytes: u64,
    pub matched_password_index: Option<usize>,
}

/// In-process safe archive extractor with fail-closed Zip-Slip, symlink/reparse,
/// zip-bomb, disk-budget, and NTFS Mark-of-the-Web protections.
pub struct SafeArchiveExtractor;

impl SafeArchiveExtractor {
    /// Extracts an archive safely in-process without spawning any external binary.
    pub fn extract(req: ExtractRequest) -> MhsResult<ExtractResult> {
        extract_archive(req)
    }

    /// Returns `true` when `path` is a split-archive volume whose primary or sibling
    /// parts are missing or still present in `active_downloads`.
    pub fn is_incomplete_split_volume(path: &Path, active_downloads: &[PathBuf]) -> bool {
        is_incomplete_split_volume(path, active_downloads)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ArchiveFormat {
    Zip,
    Tar,
    TarGz,
    Gz,
}

struct StagingDirGuard {
    path: PathBuf,
    armed: bool,
}

impl StagingDirGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for StagingDirGuard {
    fn drop(&mut self) {
        if self.armed && !self.path.as_os_str().is_empty() {
            let _ = mhs_win32::safe_delete_dir_no_follow(&self.path);
        }
    }
}

struct CountingReader<R> {
    inner: R,
    bytes_read: Arc<AtomicU64>,
}

impl<R> CountingReader<R> {
    fn new(inner: R, bytes_read: Arc<AtomicU64>) -> Self {
        Self { inner, bytes_read }
    }
}

impl<R: Read> Read for CountingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.bytes_read.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

struct TarBombGuardReader<R> {
    inner: R,
    decompressed_read: u64,
    compressed_counter: Option<Arc<AtomicU64>>,
    archive_file_len: u64,
    budget_bytes: u64,
    stream_cap_bytes: u64,
    recorded_error: Rc<RefCell<Option<MhsError>>>,
}

impl<R: Read> Read for TarBombGuardReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if let Some(err) = self.recorded_error.borrow().as_ref() {
            return Err(io::Error::new(ErrorKind::InvalidData, err.to_string()));
        }
        let n = self.inner.read(buf)?;
        if n == 0 {
            return Ok(0);
        }
        self.decompressed_read = self.decompressed_read.saturating_add(n as u64);

        let compressed_bytes = match &self.compressed_counter {
            Some(c) => c.load(Ordering::Relaxed).min(self.archive_file_len),
            None => self.archive_file_len,
        };
        if let Err(err) = check_ratio_only(self.decompressed_read, compressed_bytes) {
            let msg = err.to_string();
            *self.recorded_error.borrow_mut() = Some(err);
            return Err(io::Error::new(ErrorKind::InvalidData, msg));
        }
        if self.decompressed_read > self.stream_cap_bytes {
            let err = MhsError::ArchiveUnsafe(format!(
                "aborted archive extraction: TAR stream ({} bytes) exceeds budget limit ({} bytes)",
                self.decompressed_read, self.budget_bytes
            ));
            let msg = err.to_string();
            *self.recorded_error.borrow_mut() = Some(err);
            return Err(io::Error::new(ErrorKind::InvalidData, msg));
        }
        Ok(n)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SplitVolumeKind {
    /// `<prefix>.part<digits>.rar` (case-insensitive)
    RarPart { prefix: String, part_num: u32 },
    /// `<prefix>.zip.<3digits>` or `<prefix>.7z.<3digits>`
    NumericSplit {
        prefix: String,
        ext: String,
        part_num: u32,
        raw_digits: String,
    },
    /// `<prefix>.r<2digits>` (old-style RAR secondary volume)
    OldRarSecondary { prefix: String },
    /// `<prefix>.rar` (potential primary for `.rNN` or `.partN.rar` siblings)
    PlainRarPrimary { prefix: String },
}

fn strip_in_progress_suffix(name: &str) -> &str {
    let lower = name.to_ascii_lowercase();
    for suffix in [".mhs.part", ".part"] {
        if lower.ends_with(suffix) {
            return &name[..name.len() - suffix.len()];
        }
    }
    if let Some(idx) = lower.rfind(".part") {
        let after = &lower[idx + 5..];
        // Match `.rar.part*` or `.001.part*` style in-progress temp suffixes without stripping `.part2.rar`
        if !after.contains('.') {
            return &name[..idx];
        }
    }
    name
}

fn parse_split_volume(file_name: &str) -> Option<SplitVolumeKind> {
    let clean = strip_in_progress_suffix(file_name.trim());
    let lower = clean.to_ascii_lowercase();

    // 1. `<prefix>.part<digits>.rar`
    if lower.ends_with(".rar") {
        let before_rar = &clean[..clean.len() - 4];
        let before_rar_lower = &lower[..lower.len() - 4];
        if let Some(part_pos) = before_rar_lower.rfind(".part") {
            let digits = &before_rar[part_pos + 5..];
            if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                let prefix = before_rar[..part_pos].to_string();
                let part_num = digits.parse::<u32>().unwrap_or(0);
                if !prefix.is_empty() {
                    return Some(SplitVolumeKind::RarPart { prefix, part_num });
                }
            }
        }
        let prefix = before_rar.to_string();
        if !prefix.is_empty() {
            return Some(SplitVolumeKind::PlainRarPrimary { prefix });
        }
    }

    // 2. `<prefix>.zip.<3digits>` or `<prefix>.7z.<3digits>`
    if let Some(dot_pos) = lower.rfind('.') {
        let tail = &lower[dot_pos + 1..];
        if tail.len() == 3 && tail.bytes().all(|b| b.is_ascii_digit()) {
            let base = &clean[..dot_pos];
            let base_lower = &lower[..dot_pos];
            for ext in [".zip", ".7z"] {
                if base_lower.ends_with(ext) {
                    let prefix = base[..base.len() - ext.len()].to_string();
                    if !prefix.is_empty() {
                        let part_num = tail.parse::<u32>().unwrap_or(0);
                        return Some(SplitVolumeKind::NumericSplit {
                            prefix,
                            ext: ext[1..].to_string(),
                            part_num,
                            raw_digits: tail.to_string(),
                        });
                    }
                }
            }
        }

        // 3. `<prefix>.r<2digits>`
        if tail.len() == 3 && tail.starts_with('r') && tail[1..].bytes().all(|b| b.is_ascii_digit())
        {
            let prefix = clean[..dot_pos].to_string();
            if !prefix.is_empty() {
                return Some(SplitVolumeKind::OldRarSecondary { prefix });
            }
        }
    }

    None
}

fn normalized_parent_for_compare(path: &Path) -> String {
    let stripped = mhs_win32::strip_verbatim_prefix(path);
    match stripped.parent() {
        Some(p) => {
            let s = p.to_string_lossy().replace('/', "\\").to_ascii_lowercase();
            if s == "." { String::new() } else { s }
        }
        None => String::new(),
    }
}

fn same_parent_dir(a: &Path, b: &Path) -> bool {
    let pa = normalized_parent_for_compare(a);
    let pb = normalized_parent_for_compare(b);
    pa == pb
}

fn same_split_group(target_kind: &SplitVolumeKind, candidate_kind: &SplitVolumeKind) -> bool {
    match (target_kind, candidate_kind) {
        (
            SplitVolumeKind::RarPart { prefix: p1, .. },
            SplitVolumeKind::RarPart { prefix: p2, .. },
        )
        | (
            SplitVolumeKind::RarPart { prefix: p1, .. },
            SplitVolumeKind::PlainRarPrimary { prefix: p2 },
        )
        | (
            SplitVolumeKind::PlainRarPrimary { prefix: p1 },
            SplitVolumeKind::RarPart { prefix: p2, .. },
        ) => p1.eq_ignore_ascii_case(p2),
        (
            SplitVolumeKind::NumericSplit {
                prefix: p1,
                ext: e1,
                ..
            },
            SplitVolumeKind::NumericSplit {
                prefix: p2,
                ext: e2,
                ..
            },
        ) => p1.eq_ignore_ascii_case(p2) && e1.eq_ignore_ascii_case(e2),
        (
            SplitVolumeKind::OldRarSecondary { prefix: p1 },
            SplitVolumeKind::OldRarSecondary { prefix: p2 },
        )
        | (
            SplitVolumeKind::OldRarSecondary { prefix: p1 },
            SplitVolumeKind::PlainRarPrimary { prefix: p2 },
        )
        | (
            SplitVolumeKind::PlainRarPrimary { prefix: p1 },
            SplitVolumeKind::OldRarSecondary { prefix: p2 },
        ) => p1.eq_ignore_ascii_case(p2),
        _ => false,
    }
}

fn primary_exists_on_disk(path: &Path, kind: &SplitVolumeKind) -> bool {
    let Some(dir) = path.parent() else {
        return false;
    };
    if !dir.exists() {
        return false;
    }
    match kind {
        SplitVolumeKind::RarPart { prefix, part_num } => {
            if *part_num == 1 {
                return path.exists();
            }
            [".part1.rar", ".part01.rar", ".part001.rar", ".part0001.rar"]
                .iter()
                .any(|s| dir.join(format!("{prefix}{s}")).exists())
        }
        SplitVolumeKind::NumericSplit {
            prefix,
            ext,
            raw_digits,
            ..
        } => {
            if raw_digits == "001" {
                path.exists()
            } else {
                dir.join(format!("{prefix}.{ext}.001")).exists()
            }
        }
        SplitVolumeKind::OldRarSecondary { prefix } => dir.join(format!("{prefix}.rar")).exists(),
        SplitVolumeKind::PlainRarPrimary { .. } => path.exists(),
    }
}

fn dir_has_in_progress_sibling(path: &Path, kind: &SplitVolumeKind) -> bool {
    let Some(dir) = path.parent() else {
        return false;
    };
    if dir.as_os_str().is_empty() || mhs_win32::has_reparse_point_in_path(dir) {
        return false;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if strip_in_progress_suffix(&name).len() == name.len() {
            continue;
        }
        if let Some(cand_kind) = parse_split_volume(&name)
            && same_split_group(kind, &cand_kind)
        {
            return true;
        }
    }
    false
}

/// Returns `true` if `path` is part of a split archive (`.partN.rar`, `.zip.NNN`, `.7z.NNN`, `.rNN`)
/// whose primary volume is missing or whose sibling volumes remain in `active_downloads`.
pub fn is_incomplete_split_volume(path: &Path, active_downloads: &[PathBuf]) -> bool {
    let Some(file_name) = path.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    let Some(kind) = parse_split_volume(file_name) else {
        return false;
    };

    for active in active_downloads {
        if !same_parent_dir(path, active) {
            continue;
        }
        let Some(active_name) = active.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if let Some(active_kind) = parse_split_volume(active_name)
            && same_split_group(&kind, &active_kind)
        {
            return true;
        }
    }

    if dir_has_in_progress_sibling(path, &kind) {
        return true;
    }

    match &kind {
        SplitVolumeKind::RarPart { part_num, .. } => {
            *part_num != 1 && !primary_exists_on_disk(path, &kind)
        }
        SplitVolumeKind::NumericSplit { raw_digits, .. } => {
            raw_digits != "001" && !primary_exists_on_disk(path, &kind)
        }
        SplitVolumeKind::OldRarSecondary { .. } => !primary_exists_on_disk(path, &kind),
        SplitVolumeKind::PlainRarPrimary { .. } => false,
    }
}

/// Extracts an archive safely into `req.dest_dir` via a scoped staging folder.
pub fn extract_archive(req: ExtractRequest) -> MhsResult<ExtractResult> {
    if req.archive_path.as_os_str().is_empty() {
        return Err(MhsError::PathUnsafe("empty archive path".to_string()));
    }
    if req.dest_dir.as_os_str().is_empty() {
        return Err(MhsError::PathUnsafe(
            "empty destination directory".to_string(),
        ));
    }

    ensure_safe_path(&req.archive_path)?;
    let archive_meta = fs::symlink_metadata(&req.archive_path).map_err(|err| {
        if err.kind() == ErrorKind::NotFound {
            MhsError::NotFound(format!(
                "archive file not found: {}",
                req.archive_path.display()
            ))
        } else {
            MhsError::Io(err)
        }
    })?;
    if archive_meta.file_type().is_symlink() || !archive_meta.is_file() {
        return Err(MhsError::PathUnsafe(format!(
            "archive path is not a safe regular file: {}",
            req.archive_path.display()
        )));
    }
    let archive_file_len = archive_meta.len();
    if archive_file_len == 0 {
        return Err(MhsError::ArchiveUnsafe(format!(
            "archive file is empty: {}",
            req.archive_path.display()
        )));
    }

    if is_incomplete_split_volume(&req.archive_path, &[]) {
        return Err(MhsError::ArchiveUnsafe(format!(
            "incomplete or secondary split archive volume cannot be extracted: {}",
            req.archive_path.display()
        )));
    }

    ensure_safe_path(&req.dest_dir)?;
    fs::create_dir_all(&req.dest_dir)?;
    ensure_safe_path(&req.dest_dir)?;

    let avail_disk = mhs_win32::get_available_disk_bytes(&req.dest_dir).map_err(map_win32)?;
    let min_required =
        MIN_DISK_BUDGET_FLOOR_BYTES.saturating_add(mhs_win32::DISK_SAFETY_MARGIN_BYTES);
    if avail_disk < min_required {
        return Err(MhsError::MuxerError(format!(
            "insufficient free disk space for extraction: {avail_disk} bytes available, {min_required} bytes required"
        )));
    }
    let disk_cap = avail_disk
        .saturating_sub(mhs_win32::DISK_SAFETY_MARGIN_BYTES)
        .max(MIN_DISK_BUDGET_FLOOR_BYTES);
    let requested_cap = if req.max_decompressed_bytes == 0 {
        DEFAULT_MAX_DECOMPRESSED_BYTES
    } else {
        req.max_decompressed_bytes
            .min(DEFAULT_MAX_DECOMPRESSED_BYTES)
    };
    let effective_budget = requested_cap.min(disk_cap);

    let format = detect_archive_format(&req.archive_path)?;
    let stem = get_archive_stem(&req.archive_path);

    let staging_name = format!(".mdm-extract-{}", &Uuid::new_v4().simple().to_string()[..8]);
    let staging_dir = req.dest_dir.join(staging_name);
    ensure_safe_path(&staging_dir)?;
    fs::create_dir(&staging_dir)?;
    let mut staging_guard = StagingDirGuard::new(staging_dir.clone());
    ensure_safe_path(&staging_dir)?;

    let outcome = match format {
        ArchiveFormat::Zip => extract_zip_to_staging(
            &req,
            &staging_dir,
            &stem,
            archive_file_len,
            effective_budget,
        )?,
        ArchiveFormat::Tar => extract_tar_to_staging(
            &req,
            &staging_dir,
            &stem,
            archive_file_len,
            effective_budget,
            false,
        )?,
        ArchiveFormat::TarGz => extract_tar_to_staging(
            &req,
            &staging_dir,
            &stem,
            archive_file_len,
            effective_budget,
            true,
        )?,
        ArchiveFormat::Gz => extract_gz_to_staging(
            &req,
            &staging_dir,
            &stem,
            archive_file_len,
            effective_budget,
        )?,
    };

    if req.write_motw {
        for file_path in &outcome.staged_files {
            ensure_safe_path(file_path)?;
            mhs_win32::write_zone_identifier(file_path, &req.host_url, &req.referrer_url)
                .map_err(map_win32)?;
        }
    }

    let output_root = promote_staging_contents(
        &staging_dir,
        &req.dest_dir,
        &stem,
        req.subfolder_mode,
        &mut staging_guard,
    )?;

    if req.delete_archive_on_success {
        delete_archive_file_safely(&req.archive_path);
    }

    Ok(ExtractResult {
        output_root,
        extracted_files: outcome.staged_files.len(),
        total_bytes: outcome.total_bytes,
        matched_password_index: outcome.matched_password_index,
    })
}

struct StagedOutcome {
    staged_files: Vec<PathBuf>,
    total_bytes: u64,
    matched_password_index: Option<usize>,
}

fn detect_archive_format(path: &Path) -> MhsResult<ArchiveFormat> {
    let mut file = File::open(path)?;
    let mut magic = [0u8; 264];
    let mut read_total = 0usize;
    while read_total < magic.len() {
        let n = file.read(&mut magic[read_total..])?;
        if n == 0 {
            break;
        }
        read_total += n;
    }
    let slice = &magic[..read_total];
    let lower_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    if slice.len() >= 4
        && slice[0] == 0x50
        && slice[1] == 0x4B
        && matches!(slice[2], 0x03 | 0x05 | 0x07)
    {
        return Ok(ArchiveFormat::Zip);
    }
    if slice.len() >= 6 && slice[..6] == [0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C] {
        return Err(MhsError::ArchiveUnsafe(
            "unsupported .7z archive format for in-process extractor".to_string(),
        ));
    }
    if slice.len() >= 6 && slice[..6] == [0x52, 0x61, 0x72, 0x21, 0x1A, 0x07] {
        return Err(MhsError::ArchiveUnsafe(
            "unsupported .rar archive format for in-process extractor".to_string(),
        ));
    }
    if slice.len() >= 6 && slice[..6] == [0xFD, 0x37, 0x7A, 0x58, 0x5A, 0x00] {
        return Err(MhsError::ArchiveUnsafe(
            "unsupported .xz/.txz archive format for in-process extractor".to_string(),
        ));
    }
    if slice.len() >= 262 && &slice[257..262] == b"ustar" {
        return Ok(ArchiveFormat::Tar);
    }
    if slice.len() >= 2 && slice[0] == 0x1F && slice[1] == 0x8B {
        if lower_name.ends_with(".tar.gz") || lower_name.ends_with(".tgz") {
            return Ok(ArchiveFormat::TarGz);
        }
        return Ok(ArchiveFormat::Gz);
    }

    if lower_name.ends_with(".zip") {
        return Ok(ArchiveFormat::Zip);
    }
    if lower_name.ends_with(".tar.gz") || lower_name.ends_with(".tgz") {
        return Ok(ArchiveFormat::TarGz);
    }
    if lower_name.ends_with(".tar") {
        return Ok(ArchiveFormat::Tar);
    }
    if lower_name.ends_with(".gz") {
        return Ok(ArchiveFormat::Gz);
    }

    Err(MhsError::ArchiveUnsafe(format!(
        "unrecognized or unsupported archive format: {}",
        path.display()
    )))
}

fn get_archive_stem(archive_path: &Path) -> String {
    let file_name = archive_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("archive");
    let lower = file_name.to_ascii_lowercase();

    let raw_stem = if lower.ends_with(".tar.gz") && file_name.len() > 7 {
        &file_name[..file_name.len() - 7]
    } else if let Some(split) = parse_split_volume(file_name) {
        match split {
            SplitVolumeKind::RarPart { prefix, .. }
            | SplitVolumeKind::NumericSplit { prefix, .. }
            | SplitVolumeKind::OldRarSecondary { prefix }
            | SplitVolumeKind::PlainRarPrimary { prefix } => {
                return sanitize_file_name(&prefix);
            }
        }
    } else {
        Path::new(file_name)
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("archive")
    };

    if raw_stem.is_empty() {
        "archive".to_string()
    } else {
        sanitize_file_name(raw_stem)
    }
}

fn validate_entry_path(
    raw_name: &str,
    staging_dir: &Path,
    dest_dir: &Path,
    subfolder_mode: SubfolderMode,
    stem: &str,
) -> MhsResult<(PathBuf, PathBuf)> {
    if raw_name.contains('\0') {
        return Err(MhsError::PathUnsafe(format!(
            "archive entry contains NUL byte: {raw_name:?}"
        )));
    }
    let segments = validate_relative_path_segments(raw_name)?;
    if segments.len() > MAX_DIRECTORY_DEPTH {
        return Err(MhsError::ArchiveUnsafe(format!(
            "archive entry exceeds maximum directory depth ({MAX_DIRECTORY_DEPTH}): {raw_name}"
        )));
    }

    let mut rel = PathBuf::new();
    for seg in &segments {
        rel.push(seg);
    }

    let staged_path = staging_dir.join(&rel);
    ensure_safe_path(&staged_path)?;

    match subfolder_mode {
        SubfolderMode::Always => {
            ensure_safe_path(&dest_dir.join(stem).join(&rel))?;
        }
        SubfolderMode::Smart | SubfolderMode::Never => {
            ensure_safe_path(&dest_dir.join(&rel))?;
        }
    }

    Ok((rel, staged_path))
}

fn check_ratio_only(decompressed_bytes: u64, compressed_bytes: u64) -> MhsResult<()> {
    if decompressed_bytes > RATIO_GRACE_BYTES {
        if compressed_bytes == 0 {
            return Err(MhsError::ArchiveUnsafe(
                "aborted archive extraction: zero compressed bytes for >10 MiB payload".to_string(),
            ));
        }
        let ratio = decompressed_bytes as f64 / compressed_bytes as f64;
        if ratio > MAX_COMPRESSION_RATIO {
            return Err(MhsError::ArchiveUnsafe(format!(
                "aborted archive extraction: decompression bomb detected ({ratio:.1}:1 ratio exceeds {MAX_COMPRESSION_RATIO:.0}:1 limit)"
            )));
        }
    }
    Ok(())
}

fn check_bomb_limits(
    decompressed_bytes: u64,
    compressed_bytes: u64,
    budget_bytes: u64,
) -> MhsResult<()> {
    if decompressed_bytes > budget_bytes {
        return Err(MhsError::ArchiveUnsafe(format!(
            "aborted archive extraction: decompressed size ({decompressed_bytes} bytes) exceeds budget limit ({budget_bytes} bytes)"
        )));
    }
    check_ratio_only(decompressed_bytes, compressed_bytes)
}

fn copy_bounded<R: Read>(
    reader: &mut R,
    writer: &mut File,
    buf: &mut [u8],
    total_extracted: &mut u64,
    compressed_basis: &dyn Fn() -> u64,
    entry_compressed_basis: Option<u64>,
    budget_bytes: u64,
) -> MhsResult<u64> {
    let mut entry_bytes = 0u64;
    loop {
        let n = reader.read(buf).map_err(map_reader_error)?;
        if n == 0 {
            break;
        }
        let n64 = n as u64;
        *total_extracted = total_extracted
            .checked_add(n64)
            .ok_or_else(|| MhsError::ArchiveUnsafe("decompressed size overflow".to_string()))?;
        entry_bytes = entry_bytes
            .checked_add(n64)
            .ok_or_else(|| MhsError::ArchiveUnsafe("entry size overflow".to_string()))?;

        check_bomb_limits(*total_extracted, compressed_basis(), budget_bytes)?;
        if let Some(entry_comp) = entry_compressed_basis {
            check_bomb_limits(entry_bytes, entry_comp, budget_bytes)?;
        }

        writer.write_all(&buf[..n])?;
    }
    writer.flush()?;
    Ok(entry_bytes)
}

fn map_reader_error(err: io::Error) -> MhsError {
    if (err.raw_os_error().is_none()
        && matches!(
            err.kind(),
            ErrorKind::InvalidData
                | ErrorKind::UnexpectedEof
                | ErrorKind::InvalidInput
                | ErrorKind::Other
        ))
        || matches!(
            err.kind(),
            ErrorKind::InvalidData | ErrorKind::UnexpectedEof
        )
    {
        MhsError::ArchiveUnsafe(err.to_string())
    } else {
        MhsError::Io(err)
    }
}

fn map_zip_error(err: ZipError) -> MhsError {
    match err {
        ZipError::Io(e) => map_reader_error(e),
        ZipError::InvalidPassword => {
            MhsError::ArchiveUnsafe("incorrect archive password".to_string())
        }
        ZipError::UnsupportedArchive(msg) if msg == ZipError::PASSWORD_REQUIRED => {
            MhsError::ArchiveUnsafe("archive requires a password".to_string())
        }
        other => MhsError::ArchiveUnsafe(other.to_string()),
    }
}

fn is_zip_password_retryable_error(err: &ZipError) -> bool {
    match err {
        ZipError::InvalidPassword => true,
        ZipError::UnsupportedArchive(msg) => *msg == ZipError::PASSWORD_REQUIRED,
        ZipError::Io(io_err) => matches!(
            io_err.kind(),
            ErrorKind::InvalidData | ErrorKind::UnexpectedEof | ErrorKind::InvalidInput
        ),
        _ => false,
    }
}

fn reset_staging_dir(staging_dir: &Path) -> MhsResult<()> {
    ensure_safe_path(staging_dir)?;
    mhs_win32::safe_delete_dir_no_follow(staging_dir).map_err(map_win32)?;
    ensure_safe_path(staging_dir)?;
    fs::create_dir(staging_dir)?;
    ensure_safe_path(staging_dir)?;
    Ok(())
}

fn check_zip_external_attributes(
    name: &str,
    external_attrs: u32,
    is_symlink: bool,
) -> MhsResult<()> {
    if is_symlink {
        return Err(MhsError::ArchiveUnsafe(format!(
            "blocked symbolic link entry in ZIP archive: {name}"
        )));
    }
    let unix_type = (external_attrs >> 16) & S_IFMT_TOP;
    if unix_type == S_IFLNK_TOP {
        return Err(MhsError::ArchiveUnsafe(format!(
            "blocked Unix symbolic link entry in ZIP archive: {name}"
        )));
    }
    if matches!(
        unix_type,
        S_IFIFO_TOP | S_IFCHR_TOP | S_IFBLK_TOP | S_IFSOCK_TOP
    ) {
        return Err(MhsError::ArchiveUnsafe(format!(
            "blocked special Unix device/FIFO/socket entry in ZIP archive: {name}"
        )));
    }
    if (external_attrs & WIN_ATTR_REPARSE_POINT) != 0 {
        return Err(MhsError::ArchiveUnsafe(format!(
            "blocked Windows reparse-point entry in ZIP archive: {name}"
        )));
    }
    Ok(())
}

struct ZipEntryPlan {
    index: usize,
    staged_path: PathBuf,
    is_dir: bool,
    encrypted: bool,
    compressed_size: u64,
}

fn build_zip_password_candidates<'a>(
    passwords: &'a [Zeroizing<String>],
    any_encrypted: bool,
) -> Vec<(Option<usize>, &'a str)> {
    if !any_encrypted {
        return vec![(None, "")];
    }
    let mut candidates: Vec<(Option<usize>, &'a str)> = Vec::with_capacity(passwords.len() + 1);
    let mut push_unique = |idx: Option<usize>, pwd: &'a str| {
        if !candidates.iter().any(|(_, existing)| *existing == pwd) {
            candidates.push((idx, pwd));
        }
    };

    if let Some(first) = passwords.first() {
        push_unique(Some(0), first.as_str());
    }
    // Try empty password before scanning saved MRU passwords (matching C# `[explicit, "", ...mru]`)
    if let Some(empty_idx) = passwords.iter().position(|p| p.is_empty()) {
        push_unique(Some(empty_idx), "");
    } else {
        push_unique(None, "");
    }
    for (idx, pwd) in passwords.iter().enumerate().skip(1) {
        push_unique(Some(idx), pwd.as_str());
    }
    candidates
}

fn extract_zip_to_staging(
    req: &ExtractRequest,
    staging_dir: &Path,
    stem: &str,
    archive_file_len: u64,
    budget_bytes: u64,
) -> MhsResult<StagedOutcome> {
    let file = File::open(&req.archive_path)?;
    let mut archive = ZipArchive::new(BufReader::new(file)).map_err(map_zip_error)?;

    if archive.len() > MAX_EXTRACTED_ENTRIES {
        return Err(MhsError::ArchiveUnsafe(format!(
            "archive exceeds maximum entry count limit ({MAX_EXTRACTED_ENTRIES})"
        )));
    }

    let mut plans = Vec::with_capacity(archive.len());
    let mut total_declared_uncompressed = 0u64;
    let mut total_declared_compressed = 0u64;
    let mut any_encrypted = false;

    for idx in 0..archive.len() {
        let entry = archive.by_index_raw(idx).map_err(map_zip_error)?;
        if entry.name_raw().contains(&0) {
            return Err(MhsError::PathUnsafe(format!(
                "ZIP entry contains raw NUL byte: {:?}",
                entry.name()
            )));
        }

        let ext_attrs = entry.get_metadata().external_attributes;
        check_zip_external_attributes(entry.name(), ext_attrs, entry.is_symlink())?;

        let (_rel, staged_path) = validate_entry_path(
            entry.name(),
            staging_dir,
            &req.dest_dir,
            req.subfolder_mode,
            stem,
        )?;

        let is_dir = entry.is_dir();
        if !is_dir {
            let uncomp = entry.size();
            let comp = entry.compressed_size();
            total_declared_uncompressed = total_declared_uncompressed
                .checked_add(uncomp)
                .ok_or_else(|| {
                    MhsError::ArchiveUnsafe("declared archive size overflow".to_string())
                })?;
            total_declared_compressed = total_declared_compressed.saturating_add(comp);

            check_bomb_limits(uncomp, comp, budget_bytes)?;
            check_bomb_limits(
                total_declared_uncompressed,
                total_declared_compressed.min(archive_file_len),
                budget_bytes,
            )?;
            if entry.encrypted() {
                any_encrypted = true;
            }
        }

        plans.push(ZipEntryPlan {
            index: idx,
            staged_path,
            is_dir,
            encrypted: entry.encrypted(),
            compressed_size: entry.compressed_size(),
        });
    }

    let archive_compressed_basis = if total_declared_compressed > 0 {
        total_declared_compressed.min(archive_file_len)
    } else {
        archive_file_len
    };

    let candidates = build_zip_password_candidates(&req.passwords, any_encrypted);
    let mut copy_buf = vec![0u8; STREAM_COPY_BUFFER_BYTES];
    let mut last_password_err: Option<MhsError> = None;

    for (attempt_idx, (orig_pwd_idx, pwd)) in candidates.iter().enumerate() {
        if attempt_idx > 0 {
            reset_staging_dir(staging_dir)?;
        }

        let mut total_bytes = 0u64;
        let mut staged_files = Vec::new();
        let mut retry_next_password = false;

        for plan in &plans {
            ensure_safe_path(&plan.staged_path)?;
            if plan.is_dir {
                fs::create_dir_all(&plan.staged_path)?;
                ensure_safe_path(&plan.staged_path)?;
                continue;
            }

            if let Some(parent) = plan.staged_path.parent() {
                ensure_safe_path(parent)?;
                fs::create_dir_all(parent)?;
                ensure_safe_path(parent)?;
            }
            ensure_safe_path(&plan.staged_path)?;

            let opened = if plan.encrypted {
                archive.by_index_decrypt(plan.index, pwd.as_bytes())
            } else {
                archive.by_index(plan.index)
            };

            let mut entry_reader = match opened {
                Ok(r) => r,
                Err(zip_err) => {
                    if any_encrypted && is_zip_password_retryable_error(&zip_err) {
                        last_password_err = Some(map_zip_error(zip_err));
                        retry_next_password = true;
                        break;
                    }
                    return Err(map_zip_error(zip_err));
                }
            };

            let mut out_file = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&plan.staged_path)?;

            let mut read_err: Option<io::Error> = None;
            let mut copy_res: MhsResult<u64> = Ok(0);
            let mut entry_bytes = 0u64;
            loop {
                match entry_reader.read(&mut copy_buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        let n64 = n as u64;
                        total_bytes = match total_bytes.checked_add(n64) {
                            Some(v) => v,
                            None => {
                                copy_res = Err(MhsError::ArchiveUnsafe(
                                    "decompressed size overflow".to_string(),
                                ));
                                break;
                            }
                        };
                        entry_bytes = match entry_bytes.checked_add(n64) {
                            Some(v) => v,
                            None => {
                                copy_res =
                                    Err(MhsError::ArchiveUnsafe("entry size overflow".to_string()));
                                break;
                            }
                        };
                        if let Err(e) =
                            check_bomb_limits(total_bytes, archive_compressed_basis, budget_bytes)
                        {
                            copy_res = Err(e);
                            break;
                        }
                        if plan.compressed_size > 0
                            && let Err(e) =
                                check_bomb_limits(entry_bytes, plan.compressed_size, budget_bytes)
                        {
                            copy_res = Err(e);
                            break;
                        }
                        if let Err(e) = out_file.write_all(&copy_buf[..n]) {
                            copy_res = Err(MhsError::Io(e));
                            break;
                        }
                    }
                    Err(e) => {
                        read_err = Some(e);
                        break;
                    }
                }
            }

            copy_res?;
            if let Some(io_err) = read_err {
                // ZipCrypto can pass the 1-byte header check on a wrong password and fail on CRC/deflate.
                if any_encrypted
                    && matches!(
                        io_err.kind(),
                        ErrorKind::InvalidData | ErrorKind::UnexpectedEof | ErrorKind::InvalidInput
                    )
                {
                    last_password_err = Some(map_reader_error(io_err));
                    retry_next_password = true;
                    break;
                }
                return Err(map_reader_error(io_err));
            }

            out_file.flush()?;
            staged_files.push(plan.staged_path.clone());
        }

        if !retry_next_password {
            return Ok(StagedOutcome {
                staged_files,
                total_bytes,
                matched_password_index: if any_encrypted { *orig_pwd_idx } else { None },
            });
        }
    }

    Err(last_password_err.unwrap_or_else(|| {
        MhsError::ArchiveUnsafe(
            "failed to decrypt archive with provided password candidates".to_string(),
        )
    }))
}

fn validate_tar_pax_and_links<R: Read>(
    entry: &mut tar::Entry<'_, R>,
    raw_path_str: &str,
    staging_dir: &Path,
    dest_dir: &Path,
    subfolder_mode: SubfolderMode,
    stem: &str,
) -> MhsResult<()> {
    if let Some(link_bytes) = entry.link_name_bytes()
        && !link_bytes.is_empty()
    {
        return Err(MhsError::ArchiveUnsafe(format!(
            "blocked TAR entry carrying link target: {raw_path_str}"
        )));
    }

    if let Some(exts) = entry.pax_extensions().map_err(map_reader_error)? {
        let mut seen_pax_paths = 0usize;
        for ext_res in exts {
            let ext = ext_res.map_err(map_reader_error)?;
            let key = ext.key_bytes();
            if key == b"linkpath" || key == b"GNU.sparse.name" {
                return Err(MhsError::ArchiveUnsafe(format!(
                    "blocked unsafe PAX attribute in TAR entry: {raw_path_str}"
                )));
            }
            if key == b"path" {
                seen_pax_paths += 1;
                if seen_pax_paths > 1 {
                    return Err(MhsError::ArchiveUnsafe(format!(
                        "blocked duplicate PAX path attribute in TAR entry: {raw_path_str}"
                    )));
                }
                let pax_path = std::str::from_utf8(ext.value_bytes()).map_err(|_| {
                    MhsError::PathUnsafe("non-UTF-8 PAX path in TAR archive".to_string())
                })?;
                let _ = validate_entry_path(pax_path, staging_dir, dest_dir, subfolder_mode, stem)?;
                if pax_path != raw_path_str {
                    return Err(MhsError::ArchiveUnsafe(format!(
                        "blocked conflicting PAX path ({pax_path:?}) vs TAR path ({raw_path_str:?})"
                    )));
                }
            }
        }
    }

    Ok(())
}

fn extract_tar_to_staging(
    req: &ExtractRequest,
    staging_dir: &Path,
    stem: &str,
    archive_file_len: u64,
    budget_bytes: u64,
    gzip_compressed: bool,
) -> MhsResult<StagedOutcome> {
    let file = File::open(&req.archive_path)?;
    let recorded_error: Rc<RefCell<Option<MhsError>>> = Rc::new(RefCell::new(None));
    let stream_cap_bytes =
        budget_bytes.saturating_add((MAX_EXTRACTED_ENTRIES as u64).saturating_mul(512) + 4096);

    let compressed_counter = Arc::new(AtomicU64::new(0));
    let reader: Box<dyn Read> = if gzip_compressed {
        let counting = CountingReader::new(file, Arc::clone(&compressed_counter));
        let gz = MultiGzDecoder::new(BufReader::with_capacity(8192, counting));
        Box::new(TarBombGuardReader {
            inner: gz,
            decompressed_read: 0,
            compressed_counter: Some(Arc::clone(&compressed_counter)),
            archive_file_len,
            budget_bytes,
            stream_cap_bytes,
            recorded_error: Rc::clone(&recorded_error),
        })
    } else {
        Box::new(TarBombGuardReader {
            inner: BufReader::with_capacity(64 * 1024, file),
            decompressed_read: 0,
            compressed_counter: None,
            archive_file_len,
            budget_bytes,
            stream_cap_bytes,
            recorded_error: Rc::clone(&recorded_error),
        })
    };

    let mut archive = TarArchive::new(reader);
    let entries = archive.entries().map_err(|e| {
        recorded_error
            .borrow_mut()
            .take()
            .unwrap_or_else(|| map_reader_error(e))
    })?;

    let mut entries_seen = 0usize;
    let mut total_bytes = 0u64;
    let mut staged_files = Vec::new();
    let mut copy_buf = vec![0u8; STREAM_COPY_BUFFER_BYTES];

    for entry_res in entries {
        let mut entry = match entry_res {
            Ok(e) => e,
            Err(io_err) => {
                if let Some(bomb_err) = recorded_error.borrow_mut().take() {
                    return Err(bomb_err);
                }
                return Err(map_reader_error(io_err));
            }
        };

        entries_seen += 1;
        if entries_seen > MAX_EXTRACTED_ENTRIES {
            return Err(MhsError::ArchiveUnsafe(format!(
                "TAR archive exceeds maximum entry count limit ({MAX_EXTRACTED_ENTRIES})"
            )));
        }

        let entry_type = entry.header().entry_type();
        let entry_size = entry.size();

        match entry_type {
            EntryType::XGlobalHeader => {
                if entry_size > MAX_TAR_METADATA_BLOCK_BYTES {
                    return Err(MhsError::ArchiveUnsafe(
                        "TAR global extended header exceeds 64 KiB limit".to_string(),
                    ));
                }
                continue;
            }
            EntryType::Symlink => {
                return Err(MhsError::ArchiveUnsafe(
                    "blocked symbolic link in TAR archive".to_string(),
                ));
            }
            EntryType::Link => {
                return Err(MhsError::ArchiveUnsafe(
                    "blocked hard link in TAR archive".to_string(),
                ));
            }
            EntryType::Char | EntryType::Block | EntryType::Fifo => {
                return Err(MhsError::ArchiveUnsafe(
                    "blocked special device or FIFO in TAR archive".to_string(),
                ));
            }
            EntryType::GNUSparse => {
                return Err(MhsError::ArchiveUnsafe(
                    "blocked unsupported GNU sparse entry in TAR archive".to_string(),
                ));
            }
            EntryType::Regular | EntryType::Continuous | EntryType::Directory => {}
            _ => {
                return Err(MhsError::ArchiveUnsafe(format!(
                    "blocked unsupported TAR entry type ({:?})",
                    entry_type.as_byte()
                )));
            }
        }

        if entry_size > budget_bytes {
            return Err(MhsError::ArchiveUnsafe(format!(
                "TAR entry declared size ({entry_size} bytes) exceeds budget limit ({budget_bytes} bytes)"
            )));
        }

        let raw_bytes = entry.path_bytes().into_owned();
        let raw_str = std::str::from_utf8(&raw_bytes)
            .map_err(|_| MhsError::PathUnsafe("non-UTF-8 entry path in TAR archive".to_string()))?
            .to_string();

        let (_rel, staged_path) = validate_entry_path(
            &raw_str,
            staging_dir,
            &req.dest_dir,
            req.subfolder_mode,
            stem,
        )?;
        validate_tar_pax_and_links(
            &mut entry,
            &raw_str,
            staging_dir,
            &req.dest_dir,
            req.subfolder_mode,
            stem,
        )?;

        let is_dir =
            entry_type == EntryType::Directory || raw_str.ends_with('/') || raw_str.ends_with('\\');
        if is_dir {
            ensure_safe_path(&staged_path)?;
            fs::create_dir_all(&staged_path)?;
            ensure_safe_path(&staged_path)?;
            continue;
        }

        if let Some(parent) = staged_path.parent() {
            ensure_safe_path(parent)?;
            fs::create_dir_all(parent)?;
            ensure_safe_path(parent)?;
        }
        ensure_safe_path(&staged_path)?;

        let mut out_file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&staged_path)?;

        let compressed_fn = || {
            if gzip_compressed {
                compressed_counter
                    .load(Ordering::Relaxed)
                    .min(archive_file_len)
            } else {
                archive_file_len
            }
        };

        let written = match copy_bounded(
            &mut entry,
            &mut out_file,
            &mut copy_buf,
            &mut total_bytes,
            &compressed_fn,
            None,
            budget_bytes,
        ) {
            Ok(w) => w,
            Err(err) => {
                if let Some(bomb_err) = recorded_error.borrow_mut().take() {
                    return Err(bomb_err);
                }
                return Err(err);
            }
        };
        if written != entry_size {
            return Err(MhsError::ArchiveUnsafe(format!(
                "truncated TAR entry {raw_str:?}: expected {entry_size} bytes, got {written}"
            )));
        }

        staged_files.push(staged_path);
    }

    Ok(StagedOutcome {
        staged_files,
        total_bytes,
        matched_password_index: None,
    })
}

fn extract_gz_to_staging(
    req: &ExtractRequest,
    staging_dir: &Path,
    stem: &str,
    archive_file_len: u64,
    budget_bytes: u64,
) -> MhsResult<StagedOutcome> {
    let file_name = req
        .archive_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("archive.gz");
    let lower = file_name.to_ascii_lowercase();
    let out_leaf = if lower.ends_with(".gz") && file_name.len() > 3 {
        file_name[..file_name.len() - 3].to_string()
    } else {
        format!("{stem}.extracted")
    };

    let (_rel, staged_path) = validate_entry_path(
        &out_leaf,
        staging_dir,
        &req.dest_dir,
        req.subfolder_mode,
        stem,
    )?;
    if let Some(parent) = staged_path.parent() {
        ensure_safe_path(parent)?;
        fs::create_dir_all(parent)?;
        ensure_safe_path(parent)?;
    }

    let file = File::open(&req.archive_path)?;
    let compressed_counter = Arc::new(AtomicU64::new(0));
    let counting = CountingReader::new(file, Arc::clone(&compressed_counter));
    let mut gz = MultiGzDecoder::new(BufReader::with_capacity(8192, counting));

    let mut out_file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&staged_path)?;

    let mut copy_buf = vec![0u8; STREAM_COPY_BUFFER_BYTES];
    let mut total_bytes = 0u64;
    let compressed_fn = || {
        compressed_counter
            .load(Ordering::Relaxed)
            .min(archive_file_len)
    };
    copy_bounded(
        &mut gz,
        &mut out_file,
        &mut copy_buf,
        &mut total_bytes,
        &compressed_fn,
        None,
        budget_bytes,
    )?;

    Ok(StagedOutcome {
        staged_files: vec![staged_path],
        total_bytes,
        matched_password_index: None,
    })
}

fn get_unique_directory_path(parent_dir: &Path, folder_name: &str) -> MhsResult<PathBuf> {
    let safe = sanitize_file_name(folder_name);
    let candidate = parent_dir.join(&safe);
    ensure_safe_path(&candidate)?;
    if fs::symlink_metadata(&candidate).is_err() {
        return Ok(candidate);
    }
    for idx in 2..1000 {
        let next = parent_dir.join(format!("{safe}_{idx}"));
        ensure_safe_path(&next)?;
        if fs::symlink_metadata(&next).is_err() {
            return Ok(next);
        }
    }
    let fallback = parent_dir.join(format!(
        "{safe}_{}",
        &Uuid::new_v4().simple().to_string()[..6]
    ));
    ensure_safe_path(&fallback)?;
    Ok(fallback)
}

fn get_unique_file_path(parent_dir: &Path, file_name: &str) -> MhsResult<PathBuf> {
    let safe = sanitize_file_name(file_name);
    let candidate = parent_dir.join(&safe);
    ensure_safe_path(&candidate)?;
    if fs::symlink_metadata(&candidate).is_err() {
        return Ok(candidate);
    }

    let (stem, ext) = match safe.rfind('.') {
        Some(dot) if dot > 0 => (&safe[..dot], &safe[dot..]),
        _ => (safe.as_str(), ""),
    };
    for idx in 2..1000 {
        let next = parent_dir.join(format!("{stem} ({idx}){ext}"));
        ensure_safe_path(&next)?;
        if fs::symlink_metadata(&next).is_err() {
            return Ok(next);
        }
    }
    let fallback = parent_dir.join(format!(
        "{stem}_{}{ext}",
        &Uuid::new_v4().simple().to_string()[..6]
    ));
    ensure_safe_path(&fallback)?;
    Ok(fallback)
}

fn promote_staging_contents(
    staging_dir: &Path,
    dest_dir: &Path,
    stem: &str,
    mode: SubfolderMode,
    staging_guard: &mut StagingDirGuard,
) -> MhsResult<PathBuf> {
    ensure_safe_path(dest_dir)?;
    ensure_safe_path(staging_dir)?;

    let mut top_dirs = Vec::new();
    let mut top_files = Vec::new();
    for entry_res in fs::read_dir(staging_dir)? {
        let entry = entry_res?;
        let path = entry.path();
        ensure_safe_path(&path)?;
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() {
            return Err(MhsError::PathUnsafe(format!(
                "blocked symlink in staging directory: {}",
                path.display()
            )));
        }
        if meta.is_dir() {
            top_dirs.push(path);
        } else {
            top_files.push(path);
        }
    }
    let top_count = top_dirs.len() + top_files.len();

    if mode == SubfolderMode::Always || (mode == SubfolderMode::Smart && top_count > 1) {
        let target_subfolder = get_unique_directory_path(dest_dir, stem)?;
        ensure_safe_path(&target_subfolder)?;
        fs::rename(staging_dir, &target_subfolder)?;
        staging_guard.disarm();
        return Ok(target_subfolder);
    }

    if mode == SubfolderMode::Smart && top_count == 1 {
        if let Some(src_dir) = top_dirs.first() {
            let leaf = src_dir.file_name().and_then(|s| s.to_str()).unwrap_or(stem);
            let target_dir = get_unique_directory_path(dest_dir, leaf)?;
            ensure_safe_path(&target_dir)?;
            fs::rename(src_dir, &target_dir)?;
            return Ok(target_dir);
        }
        if let Some(src_file) = top_files.first() {
            let leaf = src_file
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("extracted");
            let target_file = get_unique_file_path(dest_dir, leaf)?;
            ensure_safe_path(&target_file)?;
            mhs_win32::move_file_atomic(src_file, &target_file).map_err(map_win32)?;
            return Ok(target_file);
        }
    }

    let mut dir_moves = Vec::with_capacity(top_dirs.len());
    for src_dir in &top_dirs {
        let leaf = src_dir.file_name().and_then(|s| s.to_str()).unwrap_or(stem);
        let target_dir = get_unique_directory_path(dest_dir, leaf)?;
        ensure_safe_path(&target_dir)?;
        dir_moves.push((src_dir.as_path(), target_dir));
    }
    let mut file_moves = Vec::with_capacity(top_files.len());
    for src_file in &top_files {
        let leaf = src_file
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("extracted");
        let target_file = get_unique_file_path(dest_dir, leaf)?;
        ensure_safe_path(&target_file)?;
        file_moves.push((src_file.as_path(), target_file));
    }

    for (src_dir, target_dir) in dir_moves {
        fs::rename(src_dir, &target_dir)?;
    }
    for (src_file, target_file) in file_moves {
        mhs_win32::move_file_atomic(src_file, &target_file).map_err(map_win32)?;
    }

    Ok(dest_dir.to_path_buf())
}

fn delete_archive_file_safely(archive_path: &Path) {
    if !archive_path.exists() || mhs_win32::has_reparse_point_in_path(archive_path) {
        return;
    }
    if trash::delete(archive_path).is_err() {
        let _ = fs::remove_file(archive_path);
    }
}
