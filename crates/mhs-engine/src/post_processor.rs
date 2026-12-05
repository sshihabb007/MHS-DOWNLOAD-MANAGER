use std::fs::{File, FileTimes, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::os::windows::fs::FileTimesExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use chrono::{DateTime, NaiveDateTime, Utc};
use mhs_core::checksum::{
    ChecksumAlgo, compute_reader_checksum, parse_expected_checksum, verify_hex_constant_time,
};
use mhs_core::error::{MhsError, MhsResult};
use mhs_core::models::{AppConfig, DownloadItem, DownloadStatus};
use mhs_core::path_safety::{
    is_unc_or_device_path, resolve_path_strictly_under_root, sanitize_file_name,
};
use mhs_core::rate_limit::GcraLimiter;
use mhs_core::secret::SecretString;
use mhs_muxer::{
    ExtractRequest, ExtractResult, MuxOutcome, SafeArchiveExtractor, SubfolderMode,
    inspect_media_file, is_incomplete_split_volume, mux_media_auto,
};
use mhs_net::{MhsHttpClient, NetworkPolicyManager};
use mhs_storage::{SecretsVault, StateStore};
use mhs_win32::{
    ScopedJobObject, check_disk_preflight, get_long_path_no_verbatim, has_reparse_point_in_path,
    write_zone_identifier,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::hls::HlsDownloader;
use crate::http_transfer::{
    ProgressCallback, apply_gcra_limit, build_item_request_spec, finalize_move, is_googlevideo_url,
    sanitize_googlevideo_url,
};
use crate::{
    ScopedTempDir, compute_file_sha256_and_len, ensure_safe_save_dir, ensure_unique_file_path,
    global_limiter_from_config, item_limiter_from_item, map_win32, sync_global_limiter_from_config,
};

const MAX_SAVED_ARCHIVE_PASSWORDS: usize = 25;
const AV_SCAN_TIMEOUT_MS: u32 = 60_000;

/// Summary returned by [`DownloadPostProcessor::process`].
#[derive(Debug, Clone)]
pub struct PostProcessOutcome {
    pub final_path: PathBuf,
    pub total_bytes: u64,
    pub sha256_hex: String,
    pub mux_outcome: Option<MuxOutcome>,
    pub extract_result: Option<ExtractResult>,
    pub deferred_split_archive: bool,
    pub virus_scan_ran: bool,
    pub virus_scan_exit_code: Option<u32>,
}

/// Complete 9-stage post-download pipeline matching `MehediDownloadPostProcessor.cs`:
/// 1. Disk preflight (`128 MiB` safety margin + FAT32 `4 GiB` guard)
/// 2. DRM inspection (`inspect_media_file` -> deletes file & returns `MhsError::DrmProtected`)
/// 3. Deferred rename (`ShihabDeferredRenameTarget`, root-contained + reparse check)
/// 4. Companion audio download + lossless `mux_media_auto`
/// 5. Atomic move + SHA-256 + `ShihabExpectedChecksum` verification
/// 6. NTFS `:Zone.Identifier` Mark-of-the-Web
/// 7. Server `Last-Modified` / creation timestamp application
/// 8. Optional antivirus CLI scan (`ScopedJobObject`, strictly rooted non-UNC `.exe`, reparse check, bounded pipe drain)
/// 9. Safe archive auto-extract (split-volume deferral + MRU saved passwords)
pub struct DownloadPostProcessor {
    hls_downloader: HlsDownloader,
    http_client: MhsHttpClient,
    global_limiter: Arc<GcraLimiter>,
    vault: Option<SecretsVault>,
    store: Option<Arc<StateStore>>,
}

impl DownloadPostProcessor {
    /// Creates a [`DownloadPostProcessor`] bound to `policy`.
    pub fn new(policy: Arc<NetworkPolicyManager>) -> Self {
        let cfg = policy.config_snapshot();
        let global_limiter = global_limiter_from_config(&cfg);
        let hls_downloader =
            HlsDownloader::with_global_limiter(policy.clone(), global_limiter.clone());
        let http_client = MhsHttpClient::new(policy);
        Self {
            hls_downloader,
            http_client,
            global_limiter,
            vault: None,
            store: None,
        }
    }

    /// Attaches a [`SecretsVault`] for unsealing/sealing saved archive passwords.
    pub fn with_vault(mut self, vault: SecretsVault) -> Self {
        self.vault = Some(vault);
        self
    }

    /// Attaches a [`StateStore`] for persisting promoted MRU archive passwords.
    pub fn with_store(mut self, store: Arc<StateStore>) -> Self {
        if self.vault.is_none() {
            self.vault = Some(store.vault().clone());
        }
        self.store = Some(store);
        self
    }

    /// Executes all 9 post-processing stages on `primary_assembled_path` and updates `item`/`cfg`.
    /// Sets `DownloadStatus::Completed` ONLY after all enabled stages succeed, and marks `DownloadStatus::Error`
    /// (or `Paused` on cancellation) if any stage fails.
    pub async fn process(
        &self,
        item: &mut DownloadItem,
        cfg: &mut AppConfig,
        primary_assembled_path: &Path,
        active_download_paths: &[PathBuf],
        cancel: CancellationToken,
        progress_cb: Option<ProgressCallback>,
    ) -> MhsResult<PostProcessOutcome> {
        match self
            .process_inner(
                item,
                cfg,
                primary_assembled_path,
                active_download_paths,
                cancel,
                progress_cb,
            )
            .await
        {
            Ok(outcome) => {
                item.set_status(DownloadStatus::Completed, "Complete");
                Ok(outcome)
            }
            Err(err) => {
                if matches!(err, MhsError::Cancelled) {
                    item.set_status(DownloadStatus::Paused, "Cancelled");
                } else {
                    item.set_status(DownloadStatus::Error, &err.to_string());
                }
                Err(err)
            }
        }
    }

    async fn process_inner(
        &self,
        item: &mut DownloadItem,
        cfg: &mut AppConfig,
        primary_assembled_path: &Path,
        active_download_paths: &[PathBuf],
        cancel: CancellationToken,
        progress_cb: Option<ProgressCallback>,
    ) -> MhsResult<PostProcessOutcome> {
        if cancel.is_cancelled() {
            return Err(MhsError::Cancelled);
        }

        sync_global_limiter_from_config(&self.global_limiter, cfg);

        // Stage 1: Disk preflight + path reparse safety
        let save_dir = ensure_safe_save_dir(&item.save_directory)?;
        if has_reparse_point_in_path(primary_assembled_path) {
            return Err(MhsError::PathUnsafe(format!(
                "unsafe NTFS reparse point in assembled source file: {}",
                primary_assembled_path.display()
            )));
        }
        let primary_len = std::fs::metadata(primary_assembled_path)?.len();
        let required_preflight = u64::try_from(item.total_bytes)
            .unwrap_or(0)
            .max(primary_len);
        check_disk_preflight(&save_dir, required_preflight).map_err(map_win32)?;

        // Stage 2: DRM inspection -> delete file safely & return Err(MhsError::DrmProtected)
        let primary_media = inspect_media_file(primary_assembled_path)?;
        if primary_media.is_encrypted_drm {
            if !has_reparse_point_in_path(primary_assembled_path) {
                let _ = std::fs::remove_file(primary_assembled_path);
            }
            return Err(MhsError::DrmProtected(
                "Protected/encrypted DRM stream cannot be downloaded (DRM protections are respected)."
                    .into(),
            ));
        }

        // Stage 3: Deferred rename (`ShihabDeferredRenameTarget`) strictly under save_dir
        let safe_name = sanitize_file_name(&item.file_name);
        let mut final_target_path = resolve_path_strictly_under_root(&save_dir, &safe_name)?;
        if has_reparse_point_in_path(&final_target_path) {
            return Err(MhsError::PathUnsafe(format!(
                "unsafe NTFS reparse point in target path: {}",
                final_target_path.display()
            )));
        }

        if !item.deferred_rename_target.trim().is_empty() {
            let raw_deferred = item.deferred_rename_target.trim();
            let validated = resolve_path_strictly_under_root(&save_dir, raw_deferred)?;
            if has_reparse_point_in_path(&validated) {
                return Err(MhsError::PathUnsafe(format!(
                    "unsafe NTFS reparse point in deferred rename target: {}",
                    validated.display()
                )));
            }
            let renamed_path =
                if validated.exists() && !same_windows_path(primary_assembled_path, &validated) {
                    let parent = validated.parent().unwrap_or(&save_dir);
                    let leaf = validated
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("renamed.bin");
                    ensure_unique_file_path(parent, leaf)?
                } else {
                    validated
                };
            if let Some(parent) = renamed_path.parent()
                && !parent.as_os_str().is_empty()
            {
                std::fs::create_dir_all(parent)?;
                if has_reparse_point_in_path(&renamed_path) {
                    return Err(MhsError::PathUnsafe(format!(
                        "unsafe NTFS reparse point after creating deferred rename directory: {}",
                        renamed_path.display()
                    )));
                }
            }
            final_target_path = renamed_path;
            if let Some(leaf) = final_target_path.file_name().and_then(|s| s.to_str()) {
                item.file_name = leaf.to_string();
            }
            item.deferred_rename_target.clear();
        }

        // Stage 4: Optional companion audio download + lossless `mux_media_auto`
        let needs_audio_mux = !item.audio_companion_url.trim().is_empty()
            && !(primary_media.has_video && primary_media.has_audio);

        let mut mux_outcome: Option<MuxOutcome> = None;
        if needs_audio_mux {
            let work_dir = save_dir.join(format!(
                ".mhs-mux-{}",
                &Uuid::new_v4().simple().to_string()[..8]
            ));
            let work_guard = ScopedTempDir::create(work_dir)?;
            let audio_temp_path = work_guard.path().join("companion_audio_raw.part");

            self.download_companion_audio(item, &audio_temp_path, &cancel, progress_cb.clone())
                .await?;
            if cancel.is_cancelled() {
                return Err(MhsError::Cancelled);
            }

            let audio_media = inspect_media_file(&audio_temp_path)?;
            if audio_media.is_encrypted_drm {
                let _ = std::fs::remove_file(&audio_temp_path);
                return Err(MhsError::DrmProtected(
                    "Protected/encrypted companion audio stream cannot be muxed (DRM protections are respected).".into(),
                ));
            }

            let audio_len = std::fs::metadata(&audio_temp_path)?.len();
            check_disk_preflight(&save_dir, primary_len.saturating_add(audio_len))
                .map_err(map_win32)?;

            item.set_status(DownloadStatus::Rebuilding, "Merging video + audio...");
            let primary_p = primary_assembled_path.to_path_buf();
            let audio_p = audio_temp_path.clone();
            let target_p = final_target_path.clone();
            let outcome = tokio::task::spawn_blocking(move || {
                mux_media_auto(&primary_p, &audio_p, &target_p)
            })
            .await
            .map_err(|e| MhsError::Internal(format!("mux task panicked: {e}")))??;

            final_target_path = outcome.output_path.clone();
            if let Some(leaf) = final_target_path.file_name().and_then(|s| s.to_str()) {
                item.file_name = leaf.to_string();
            }
            mux_outcome = Some(outcome);
            drop(work_guard);
            if !same_windows_path(primary_assembled_path, &final_target_path)
                && !has_reparse_point_in_path(primary_assembled_path)
            {
                let _ = std::fs::remove_file(primary_assembled_path);
            }
        } else if !same_windows_path(primary_assembled_path, &final_target_path) {
            // Stage 5a: Atomic move
            finalize_move(primary_assembled_path, &final_target_path)?;
        }

        // Stage 5b: SHA-256 + `ShihabExpectedChecksum` verification (do NOT mark Completed yet)
        let (sha256_hex, final_bytes) = compute_file_sha256_and_len(&final_target_path)?;
        let len_i64 = i64::try_from(final_bytes).unwrap_or(i64::MAX);
        item.total_bytes = len_i64;
        item.downloaded_bytes = len_i64;
        item.sha256_hex = sha256_hex.clone();
        item.part_file_path.clear();

        if !item.expected_checksum.trim().is_empty() {
            item.set_status(DownloadStatus::Rebuilding, "Verifying checksum...");
            let spec = parse_expected_checksum(&item.expected_checksum)?;
            let actual_hex = if spec.algo == ChecksumAlgo::Sha256 {
                sha256_hex.clone()
            } else {
                let mut f = File::open(&final_target_path)?;
                compute_reader_checksum(&mut f, spec.algo)?
            };
            item.computed_checksum = format!("{}:{}", spec.algo.prefix_name(), actual_hex);
            if !verify_hex_constant_time(&spec.hex, &actual_hex) {
                item.checksum_status = format!(
                    "Checksum mismatch ({}): expected {}, got {}",
                    spec.algo.display_name(),
                    spec.hex,
                    actual_hex
                );
                item.set_status(
                    DownloadStatus::Error,
                    &format!("Checksum mismatch ({})", spec.algo.display_name()),
                );
                return Err(MhsError::ChecksumMismatch {
                    algo: spec.algo.display_name().to_string(),
                    expected: spec.hex,
                    actual: actual_hex,
                });
            }
            item.checksum_status = format!("Verified ({})", spec.algo.display_name());
        } else {
            item.computed_checksum = format!("sha256:{sha256_hex}");
            item.checksum_status = "SHA-256 Computed".to_string();
        }

        // Stage 6: NTFS Mark-of-the-Web (`:Zone.Identifier`)
        if cfg.write_zone_identifier {
            write_zone_identifier(&final_target_path, &item.url, &item.referer)
                .map_err(map_win32)?;
        }

        // Stage 7: Server `Last-Modified` / creation timestamp application
        if (cfg.set_server_file_timestamp || cfg.set_server_creation_date)
            && !item.server_last_modified.trim().is_empty()
            && let Some(server_dt) = parse_server_timestamp(&item.server_last_modified)
        {
            let sys_time: SystemTime = server_dt.into();
            if let Ok(f) = OpenOptions::new().write(true).open(&final_target_path) {
                let mut times = FileTimes::new();
                if cfg.set_server_file_timestamp {
                    times = times.set_modified(sys_time);
                }
                if cfg.set_server_creation_date {
                    times = times.set_created(sys_time);
                }
                let _ = f.set_times(times);
            }
        }

        // Stage 8: Optional antivirus CLI scan inside `ScopedJobObject` (strictly BEFORE archive extraction)
        let mut virus_scan_ran = false;
        let mut virus_scan_exit_code: Option<u32> = None;
        if cfg.enable_virus_check && !cfg.virus_scanner_exe.trim().is_empty() {
            item.set_status(DownloadStatus::Rebuilding, "Scanning with antivirus...");
            let code = self.run_antivirus_scan(cfg, &final_target_path).await?;
            virus_scan_ran = true;
            virus_scan_exit_code = Some(code);
        }

        // Stage 9: Safe archive auto-extract
        let mut extract_result: Option<ExtractResult> = None;
        let mut deferred_split_archive = false;
        if (item.auto_extract || cfg.auto_extract_archives)
            && is_supported_archive_file(&final_target_path)
        {
            if is_incomplete_split_volume(&final_target_path, active_download_paths) {
                deferred_split_archive = true;
            } else {
                let archive_to_extract =
                    resolve_primary_split_volume_for_extract(&final_target_path)
                        .unwrap_or_else(|| final_target_path.clone());
                if is_incomplete_split_volume(&archive_to_extract, active_download_paths) {
                    deferred_split_archive = true;
                } else {
                    item.set_status(DownloadStatus::Rebuilding, "Extracting archive...");
                    let passwords = self.collect_archive_passwords(item, cfg);
                    let subfolder_mode = parse_subfolder_mode(&cfg.extract_subfolder_mode);
                    let req = ExtractRequest {
                        archive_path: archive_to_extract,
                        dest_dir: save_dir.clone(),
                        subfolder_mode,
                        passwords: passwords.clone(),
                        write_motw: cfg.write_zone_identifier,
                        host_url: if cfg.write_zone_identifier {
                            item.url.clone()
                        } else {
                            String::new()
                        },
                        referrer_url: if cfg.write_zone_identifier {
                            item.referer.clone()
                        } else {
                            String::new()
                        },
                        delete_archive_on_success: cfg.delete_archive_after_extract,
                        ..Default::default()
                    };
                    let res =
                        tokio::task::spawn_blocking(move || SafeArchiveExtractor::extract(req))
                            .await
                            .map_err(|e| {
                                MhsError::Internal(format!("archive extract panicked: {e}"))
                            })??;

                    if let Some(pwd_idx) = res.matched_password_index
                        && let Some(matched) = passwords.get(pwd_idx)
                        && !matched.is_empty()
                    {
                        self.promote_saved_archive_password_mru(cfg, matched.as_str());
                    }
                    extract_result = Some(res);
                }
            }
        }

        Ok(PostProcessOutcome {
            final_path: final_target_path,
            total_bytes: final_bytes,
            sha256_hex,
            mux_outcome,
            extract_result,
            deferred_split_archive,
            virus_scan_ran,
            virus_scan_exit_code,
        })
    }

    async fn download_companion_audio(
        &self,
        item: &mut DownloadItem,
        audio_temp_path: &Path,
        cancel: &CancellationToken,
        progress_cb: Option<ProgressCallback>,
    ) -> MhsResult<()> {
        let mut aux_url = item.audio_companion_url.trim().to_string();
        if aux_url.to_ascii_lowercase().contains(".m3u8") {
            let _ = self
                .hls_downloader
                .download_media_playlist_to_file(
                    &aux_url,
                    audio_temp_path,
                    "HLS Audio",
                    item,
                    false,
                    cancel.clone(),
                    progress_cb,
                )
                .await?;
            return Ok(());
        }

        if is_googlevideo_url(&aux_url) {
            let (clean, _) = sanitize_googlevideo_url(&aux_url);
            aux_url = clean;
        }

        let item_limiter = item_limiter_from_item(item);

        item.set_status(DownloadStatus::Downloading, "Downloading audio track...");
        let mut spec = build_item_request_spec(item, &aux_url);
        spec.retry_own_ua_on_403_412 = true;

        let mut resp = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(MhsError::Cancelled),
            res = self.http_client.send(spec) => res?,
        };
        if !resp.status().is_success() {
            let code = resp.status().as_u16();
            return Err(MhsError::HttpStatus {
                status: code,
                message: format!("HTTP {code} downloading companion audio"),
            });
        }

        let out_file = File::create(audio_temp_path)?;
        let mut writer = BufWriter::with_capacity(64 * 1024, out_file);
        loop {
            let chunk_opt = tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err(MhsError::Cancelled),
                c = resp.chunk() => c.map_err(|e| MhsError::Io(io::Error::other(e.to_string())))?,
            };
            let Some(chunk) = chunk_opt else {
                break;
            };
            if chunk.is_empty() {
                continue;
            }
            apply_gcra_limit(item_limiter.as_deref(), chunk.len(), cancel).await?;
            apply_gcra_limit(Some(&self.global_limiter), chunk.len(), cancel).await?;
            writer.write_all(&chunk)?;
        }
        writer.flush()?;
        let inner = writer
            .into_inner()
            .map_err(|e| MhsError::Io(e.into_error()))?;
        inner.sync_all()?;
        Ok(())
    }

    fn collect_archive_passwords(
        &self,
        item: &DownloadItem,
        cfg: &AppConfig,
    ) -> Vec<Zeroizing<String>> {
        let mut out: Vec<Zeroizing<String>> = Vec::new();
        let mut push_unique = |val: &str| {
            if !out.iter().any(|p| p.as_str() == val) {
                out.push(Zeroizing::new(val.to_string()));
            }
        };

        let item_pwd = item.archive_password.expose();
        if !item_pwd.is_empty() {
            push_unique(item_pwd);
        } else if let Some(raw) = item.archive_password.raw_persisted()
            && let Some(ref vault) = self.vault
            && let Ok(plain) = vault.unprotect(raw)
            && !plain.expose().is_empty()
        {
            push_unique(plain.expose());
        }

        push_unique("");

        for saved in &cfg.saved_archive_passwords {
            let exposed = saved.expose();
            if !exposed.is_empty() {
                push_unique(exposed);
            } else if let Some(raw) = saved.raw_persisted()
                && let Some(ref vault) = self.vault
                && let Ok(plain) = vault.unprotect(raw)
                && !plain.expose().is_empty()
            {
                push_unique(plain.expose());
            }
        }
        out
    }

    fn promote_saved_archive_password_mru(&self, cfg: &mut AppConfig, plain_password: &str) {
        if plain_password.is_empty() {
            return;
        }
        let existing_idx = cfg.saved_archive_passwords.iter().position(|s| {
            if !s.expose().is_empty() {
                s.expose() == plain_password
            } else if let (Some(raw), Some(vault)) = (s.raw_persisted(), self.vault.as_ref()) {
                vault
                    .unprotect(raw)
                    .is_ok_and(|p| p.expose() == plain_password)
            } else {
                false
            }
        });

        let mut changed = false;
        match existing_idx {
            Some(0) => {}
            Some(idx) => {
                let entry = cfg.saved_archive_passwords.remove(idx);
                cfg.saved_archive_passwords.insert(0, entry);
                changed = true;
            }
            None => {
                cfg.saved_archive_passwords
                    .insert(0, SecretString::new_plain(plain_password.to_string()));
                while cfg.saved_archive_passwords.len() > MAX_SAVED_ARCHIVE_PASSWORDS {
                    cfg.saved_archive_passwords.pop();
                }
                changed = true;
            }
        }

        if changed && let Some(ref store) = self.store {
            let _ = store.save_config(cfg);
        }
    }

    async fn run_antivirus_scan(&self, cfg: &AppConfig, target_path: &Path) -> MhsResult<u32> {
        let raw_exe = cfg.virus_scanner_exe.trim().trim_matches('"');
        if raw_exe.is_empty() || is_unc_or_device_path(raw_exe) {
            return Err(MhsError::PathUnsafe(format!(
                "rejected unsafe or UNC antivirus scanner path: {raw_exe:?}"
            )));
        }

        let scanner_path = Path::new(raw_exe);
        if !is_rooted_non_unc_windows_path(scanner_path) {
            return Err(MhsError::PathUnsafe(format!(
                "antivirus scanner path must be strictly rooted non-UNC local path: {raw_exe:?}"
            )));
        }
        let full_scanner = std::path::absolute(scanner_path)?;
        if has_reparse_point_in_path(&full_scanner) {
            return Err(MhsError::PathUnsafe(format!(
                "unsafe NTFS reparse point in antivirus scanner path: {}",
                full_scanner.display()
            )));
        }
        let ext_ok = full_scanner
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("exe"));
        if !ext_ok {
            return Err(MhsError::PathUnsafe(format!(
                "antivirus scanner must be a .exe executable: {}",
                full_scanner.display()
            )));
        }
        let meta = std::fs::symlink_metadata(&full_scanner).map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                MhsError::NotFound(format!(
                    "antivirus scanner executable not found: {}",
                    full_scanner.display()
                ))
            } else {
                MhsError::Io(e)
            }
        })?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(MhsError::PathUnsafe(format!(
                "antivirus scanner path is not a regular file: {}",
                full_scanner.display()
            )));
        }
        if has_reparse_point_in_path(target_path) || !target_path.is_file() {
            return Err(MhsError::PathUnsafe(format!(
                "unsafe or missing target file for antivirus scan: {}",
                target_path.display()
            )));
        }

        let args = build_av_scanner_args(&cfg.virus_scanner_args, target_path);
        tokio::task::spawn_blocking(move || -> MhsResult<u32> {
            let job = ScopedJobObject::new().map_err(map_win32)?;
            let mut child = job
                .spawn_command_in_job(&full_scanner, &args, &[], None)
                .map_err(map_win32)?;
            drop(child.take_stdin());
            let stdout_drain = spawn_bounded_pipe_drain(child.take_stdout());
            let stderr_drain = spawn_bounded_pipe_drain(child.take_stderr());
            let wait_res = child.wait_timeout(AV_SCAN_TIMEOUT_MS).map_err(map_win32)?;
            if wait_res.is_none() {
                let _ = job.terminate(1);
            }
            finish_pipe_drain(stdout_drain);
            finish_pipe_drain(stderr_drain);
            match wait_res {
                Some(code) => Ok(code),
                None => Err(MhsError::Io(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "antivirus scan timed out",
                ))),
            }
        })
        .await
        .map_err(|e| MhsError::Internal(format!("antivirus scan task panicked: {e}")))?
    }
}

fn finish_pipe_drain(handle: Option<std::thread::JoinHandle<Vec<u8>>>) {
    if let Some(h) = handle {
        let _ = h.join();
    }
}

fn spawn_bounded_pipe_drain(pipe: Option<File>) -> Option<std::thread::JoinHandle<Vec<u8>>> {
    let mut reader = pipe?;
    Some(std::thread::spawn(move || {
        use std::io::Read as _;
        const MAX_PIPE_CAPTURE_BYTES: usize = 64 * 1024;
        let mut captured = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if captured.len() < MAX_PIPE_CAPTURE_BYTES {
                        let room = MAX_PIPE_CAPTURE_BYTES - captured.len();
                        captured.extend_from_slice(&buf[..n.min(room)]);
                    }
                }
            }
        }
        captured
    }))
}

fn same_windows_path(a: &Path, b: &Path) -> bool {
    let la = get_long_path_no_verbatim(a).unwrap_or_else(|_| a.to_path_buf());
    let lb = get_long_path_no_verbatim(b).unwrap_or_else(|_| b.to_path_buf());
    la.to_string_lossy()
        .eq_ignore_ascii_case(&lb.to_string_lossy())
}

fn parse_server_timestamp(raw: &str) -> Option<DateTime<Utc>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc2822(trimmed) {
        return Some(dt.with_timezone(&Utc));
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return Some(dt.with_timezone(&Utc));
    }
    if let Ok(naive) = NaiveDateTime::parse_from_str(trimmed, "%a, %d %b %Y %H:%M:%S GMT") {
        return Some(naive.and_utc());
    }
    if let Ok(naive) = NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S") {
        return Some(naive.and_utc());
    }
    None
}

fn parse_subfolder_mode(raw: &str) -> SubfolderMode {
    let t = raw.trim();
    if t.eq_ignore_ascii_case("Always") {
        SubfolderMode::Always
    } else if t.eq_ignore_ascii_case("Never") {
        SubfolderMode::Never
    } else {
        SubfolderMode::Smart
    }
}

fn is_supported_archive_file(path: &Path) -> bool {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if name.ends_with(".zip")
        || name.ends_with(".tar")
        || name.ends_with(".tar.gz")
        || name.ends_with(".tgz")
        || name.ends_with(".gz")
        || name.ends_with(".7z")
        || name.ends_with(".rar")
        || name.ends_with(".tar.xz")
        || name.ends_with(".txz")
    {
        return true;
    }
    if let Some((_, tail)) = name.rsplit_once('.')
        && tail.len() == 3
    {
        if tail.bytes().all(|b| b.is_ascii_digit())
            && (name.contains(".zip.") || name.contains(".7z."))
        {
            return true;
        }
        if tail.starts_with('r') && tail[1..].bytes().all(|b| b.is_ascii_digit()) {
            return true;
        }
    }
    false
}

fn resolve_primary_split_volume_for_extract(path: &Path) -> Option<PathBuf> {
    let dir = path.parent()?;
    let name = path.file_name()?.to_str()?;
    let lower = name.to_ascii_lowercase();

    if lower.ends_with(".rar")
        && let Some(before_rar) = name.get(..name.len() - 4)
        && let Some(part_pos) = before_rar.to_ascii_lowercase().rfind(".part")
    {
        let digits = &before_rar[part_pos + 5..];
        if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
            let num: u32 = digits.parse().unwrap_or(1);
            if num > 1 {
                let prefix = &before_rar[..part_pos];
                for suffix in [".part1.rar", ".part01.rar", ".part001.rar", ".part0001.rar"] {
                    let cand = dir.join(format!("{prefix}{suffix}"));
                    if cand.exists() {
                        return Some(cand);
                    }
                }
            }
        }
    }

    if let Some((base, tail)) = name.rsplit_once('.')
        && tail.len() == 3
    {
        if tail.bytes().all(|b| b.is_ascii_digit())
            && tail != "001"
            && (base.to_ascii_lowercase().ends_with(".zip")
                || base.to_ascii_lowercase().ends_with(".7z"))
        {
            let cand = dir.join(format!("{base}.001"));
            if cand.exists() {
                return Some(cand);
            }
        }
        if tail.starts_with('r') && tail[1..].bytes().all(|b| b.is_ascii_digit()) {
            let cand = dir.join(format!("{base}.rar"));
            if cand.exists() {
                return Some(cand);
            }
        }
    }
    None
}

fn is_rooted_non_unc_windows_path(path: &Path) -> bool {
    let Some(s) = path.to_str() else {
        return false;
    };
    let bytes = s.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
}

fn build_av_scanner_args(template: &str, target_path: &Path) -> Vec<String> {
    let target_str = target_path.to_string_lossy().into_owned();
    let trimmed = template.trim();
    if trimmed.is_empty() || trimmed == "%1" || trimmed == "\"%1\"" {
        return vec![target_str];
    }

    let tokens = split_arg_tokens(trimmed);
    let mut out = Vec::with_capacity(tokens.len().max(1));
    let mut replaced = false;
    for tok in tokens {
        if tok.contains("%1") {
            out.push(tok.replace("%1", &target_str));
            replaced = true;
        } else {
            out.push(tok);
        }
    }
    if !replaced {
        out.push(target_str);
    }
    out
}

fn split_arg_tokens(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    for ch in input.chars() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
            }
            c if c.is_whitespace() && !in_quotes => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}
