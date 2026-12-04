use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use mhs_core::error::{MhsError, MhsResult};
use mhs_win32::{SparsePartFile, has_reparse_point_in_path};
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::disk_pool::OverlappedDiskPool;

/// Maximum cumulative relay file offset (`2 GiB`).
pub const MAX_RELAY_TOTAL_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// Maximum reported total file size accepted from browser relay metadata (`4 GiB`).
pub const MAX_RELAY_REPORTED_BYTES: u64 = 4 * 1024 * 1024 * 1024;

/// Maximum single `/shihab/relay-chunk` payload (`32 MiB`).
pub const MAX_RELAY_CHUNK_BYTES: usize = 32 * 1024 * 1024;

/// Maximum forward seek gap past `bytes_received` allowed for a relay chunk (`32 MiB`).
pub const MAX_RELAY_SEEK_GAP_BYTES: u64 = 32 * 1024 * 1024;

/// Abandoned session pruning timeout (`10 minutes`).
pub const RELAY_ABANDONED_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// Timeout (`10 seconds`) waiting for a browser extension to claim a relay job.
pub const RELAY_UNCLAIMED_TIMEOUT: Duration = Duration::from_secs(10);

/// Timeout (`25 seconds`) for a claimed relay session that has sent 0 bytes.
pub const RELAY_IDLE_NO_BYTES_TIMEOUT: Duration = Duration::from_secs(25);

/// Timeout (`45 seconds`) for an active relay session between chunk writes.
pub const RELAY_IDLE_ACTIVE_TIMEOUT: Duration = Duration::from_secs(45);

/// Maximum long-poll wait duration (`25 seconds`) for `GET /shihab/relay-jobs?wait=...`.
pub const MAX_RELAY_WAIT: Duration = Duration::from_secs(25);

/// Relay job DTO matching C# `MehediRelayJobDto` wire JSON contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelayJobDto {
    #[serde(rename = "jobId")]
    pub job_id: String,
    #[serde(rename = "tabId")]
    pub tab_id: i32,
    #[serde(rename = "url")]
    pub url: String,
    #[serde(rename = "referrer")]
    pub referrer: String,
    #[serde(rename = "origin")]
    pub origin: String,
    #[serde(rename = "omitCookies")]
    pub omit_cookies: bool,
    #[serde(rename = "totalBytes")]
    pub total_bytes: i64,
}

/// Request parameters to enqueue a browser-extension relay transfer.
#[derive(Debug, Clone)]
pub struct RelayJobRequest {
    pub url: String,
    pub source_tab_id: i32,
    pub referer: String,
    pub origin: String,
    pub omit_cookies: bool,
    pub expected_total_bytes: i64,
}

/// Result status returned by [`BrowserRelayHub::push_chunk`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelayChunkStatus {
    /// Chunk accepted and written durably to disk (`200 OK`).
    Ok,
    /// Job was cancelled, finished, or no longer exists (`410 Gone`).
    Cancelled,
    /// Chunk violated bounds (`> 32 MiB`, `> 2 GiB`, negative offset, `> 32 MiB` seek gap) (`400 Bad Request`).
    BadRequest,
}

/// Progress callback receiving `(bytes_received, reported_total_bytes)`.
pub type RelayProgressCallback = Arc<dyn Fn(u64, i64) + Send + Sync>;

#[derive(Debug, Clone, Copy)]
pub struct RelayTimeouts {
    pub abandoned: Duration,
    pub unclaimed: Duration,
    pub idle_no_bytes: Duration,
    pub idle_active: Duration,
}

impl Default for RelayTimeouts {
    fn default() -> Self {
        Self {
            abandoned: RELAY_ABANDONED_TIMEOUT,
            unclaimed: RELAY_UNCLAIMED_TIMEOUT,
            idle_no_bytes: RELAY_IDLE_NO_BYTES_TIMEOUT,
            idle_active: RELAY_IDLE_ACTIVE_TIMEOUT,
        }
    }
}

struct RelaySessionState {
    out_file: Option<Arc<SparsePartFile>>,
    bytes_received: u64,
    total_bytes: i64,
    claimed: bool,
    created_at: Instant,
    last_activity_at: Instant,
    finished: bool,
    succeeded: bool,
    error_message: String,
    in_flight_writes: usize,
}

struct RelaySession {
    dto: RelayJobDto,
    state: Mutex<RelaySessionState>,
    done_notify: Notify,
    writes_idle_notify: Notify,
    activity_notify: Notify,
    cancel_token: CancellationToken,
    progress_cb: Option<RelayProgressCallback>,
}

/// Handle returned by [`BrowserRelayHub::enqueue_job`] for observing or cancelling a job.
pub struct RelayJobHandle {
    job_id: String,
    session: Arc<RelaySession>,
}

impl RelayJobHandle {
    /// Returns the assigned relay job ID.
    pub fn job_id(&self) -> &str {
        &self.job_id
    }

    /// Cancels this relay job so subsequent `push_chunk` requests receive `410 Gone`.
    pub fn cancel(&self) {
        self.session.finish(false, "Cancelled");
    }
}

impl RelaySession {
    fn finish(&self, success: bool, error_msg: &str) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !st.finished {
            st.finished = true;
            st.succeeded = success;
            st.error_message = error_msg.to_string();
            st.out_file = None;
            if !success {
                self.cancel_token.cancel();
            }
            self.done_notify.notify_waiters();
            self.activity_notify.notify_waiters();
        }
    }
}

/// `tokio::sync::Notify`-driven coordinator matching `ShihabBrowserRelayHub` without polling loops.
///
/// Waiting browser polls wake in `< 1.5 ms` via `notify_waiters()` and chunk payloads are written
/// asynchronously via [`OverlappedDiskPool`].
pub struct BrowserRelayHub {
    disk_pool: Arc<OverlappedDiskPool>,
    sessions: Mutex<HashMap<String, Arc<RelaySession>>>,
    new_job_notify: Notify,
    timeouts: RelayTimeouts,
}

impl BrowserRelayHub {
    /// Creates a new [`BrowserRelayHub`] backed by `disk_pool` with production timeouts.
    pub fn new(disk_pool: Arc<OverlappedDiskPool>) -> Self {
        Self::with_timeouts(disk_pool, RelayTimeouts::default())
    }

    /// Creates a [`BrowserRelayHub`] with custom session/idle timeouts (primarily for tests).
    pub fn with_timeouts(disk_pool: Arc<OverlappedDiskPool>, timeouts: RelayTimeouts) -> Self {
        Self {
            disk_pool,
            sessions: Mutex::new(HashMap::new()),
            new_job_notify: Notify::new(),
            timeouts,
        }
    }

    fn prune_abandoned_locked(&self, map: &mut HashMap<String, Arc<RelaySession>>, now: Instant) {
        if map.is_empty() {
            return;
        }
        let abandon = self.timeouts.abandoned;
        map.retain(|_id, sess| {
            let expired = {
                let st = sess.state.lock().unwrap_or_else(|e| e.into_inner());
                now.saturating_duration_since(st.last_activity_at) > abandon
            };
            if expired {
                sess.finish(false, "Relay session expired after inactivity");
                false
            } else {
                true
            }
        });
    }

    /// Registers a relay job targeting an open `out_file` and wakes all waiting browser tabs immediately.
    pub fn enqueue_job(
        &self,
        req: RelayJobRequest,
        out_file: Arc<SparsePartFile>,
        cancel: CancellationToken,
        progress_cb: Option<RelayProgressCallback>,
    ) -> RelayJobHandle {
        let job_id = Uuid::new_v4().simple().to_string();
        let now = Instant::now();
        let dto = RelayJobDto {
            job_id: job_id.clone(),
            tab_id: req.source_tab_id,
            url: req.url,
            referrer: req.referer,
            origin: req.origin,
            omit_cookies: req.omit_cookies,
            total_bytes: req.expected_total_bytes,
        };
        let session = Arc::new(RelaySession {
            dto,
            state: Mutex::new(RelaySessionState {
                out_file: Some(out_file),
                bytes_received: 0,
                total_bytes: req.expected_total_bytes,
                claimed: false,
                created_at: now,
                last_activity_at: now,
                finished: false,
                succeeded: false,
                error_message: String::new(),
                in_flight_writes: 0,
            }),
            done_notify: Notify::new(),
            writes_idle_notify: Notify::new(),
            activity_notify: Notify::new(),
            cancel_token: cancel,
            progress_cb,
        });

        {
            let mut map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            self.prune_abandoned_locked(&mut map, now);
            map.insert(job_id.clone(), session.clone());
        }
        self.new_job_notify.notify_waiters();

        RelayJobHandle { job_id, session }
    }

    /// Returns the number of currently active, unclaimed relay jobs.
    pub fn pending_unclaimed_count(&self) -> usize {
        let now = Instant::now();
        let mut map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        self.prune_abandoned_locked(&mut map, now);
        map.values()
            .filter(|sess| {
                let st = sess.state.lock().unwrap_or_else(|e| e.into_inner());
                !st.finished && !st.claimed
            })
            .count()
    }

    /// Atomically claims all currently unclaimed pending relay jobs.
    pub fn claim_pending_jobs(&self) -> Vec<RelayJobDto> {
        let now = Instant::now();
        let mut map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        self.prune_abandoned_locked(&mut map, now);

        let mut claimed = Vec::new();
        for sess in map.values() {
            let mut st = sess.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.finished || st.claimed {
                continue;
            }
            st.claimed = true;
            st.last_activity_at = now;
            drop(st);
            sess.activity_notify.notify_waiters();
            claimed.push(sess.dto.clone());
        }
        claimed
    }

    /// Waits up to `min(wait, 25s)` using `tokio::sync::Notify` (`notify_waiters()`) for new relay jobs,
    /// claiming and returning them immediately without polling intervals.
    pub async fn wait_for_jobs(
        &self,
        wait: Duration,
        cancel: &CancellationToken,
    ) -> Vec<RelayJobDto> {
        let immediate = self.claim_pending_jobs();
        if !immediate.is_empty() || wait.is_zero() || cancel.is_cancelled() {
            return immediate;
        }

        let deadline = Instant::now() + wait.min(MAX_RELAY_WAIT);
        loop {
            let notified = self.new_job_notify.notified();
            tokio::pin!(notified);
            // Register interest BEFORE scanning so no `notify_waiters()` wakeup is ever lost.
            notified.as_mut().enable();

            let claimed = self.claim_pending_jobs();
            if !claimed.is_empty() {
                return claimed;
            }

            if Instant::now() >= deadline || cancel.is_cancelled() {
                return Vec::new();
            }

            tokio::select! {
                biased;
                _ = cancel.cancelled() => return Vec::new(),
                _ = &mut notified => {
                    let claimed = self.claim_pending_jobs();
                    if !claimed.is_empty() {
                        return claimed;
                    }
                }
                _ = tokio::time::sleep_until(deadline) => {
                    return self.claim_pending_jobs();
                }
            }
        }
    }

    /// Validates bounds, checks session cancellation (`410 Gone`), and writes `bytes` at `offset`
    /// asynchronously via [`OverlappedDiskPool`].
    pub async fn push_chunk(
        &self,
        job_id: &str,
        offset: i64,
        total: i64,
        bytes: Bytes,
    ) -> RelayChunkStatus {
        if job_id.trim().is_empty() || offset < 0 || bytes.len() > MAX_RELAY_CHUNK_BYTES {
            return RelayChunkStatus::BadRequest;
        }
        let u_offset = offset as u64;
        let chunk_len = bytes.len() as u64;
        if u_offset
            .checked_add(chunk_len)
            .is_none_or(|end| end > MAX_RELAY_TOTAL_BYTES)
        {
            return RelayChunkStatus::BadRequest;
        }

        let now = Instant::now();
        let sess = {
            let mut map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            self.prune_abandoned_locked(&mut map, now);
            map.get(job_id).cloned()
        };
        let Some(sess) = sess else {
            return RelayChunkStatus::Cancelled;
        };

        if sess.cancel_token.is_cancelled() {
            sess.finish(false, "Cancelled");
            return RelayChunkStatus::Cancelled;
        }

        let file = {
            let mut st = sess.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.finished || st.out_file.is_none() {
                return RelayChunkStatus::Cancelled;
            }
            if u_offset > st.bytes_received.saturating_add(MAX_RELAY_SEEK_GAP_BYTES) {
                return RelayChunkStatus::BadRequest;
            }
            let Some(file) = st.out_file.clone() else {
                return RelayChunkStatus::Cancelled;
            };
            st.in_flight_writes += 1;
            st.last_activity_at = now;
            file
        };
        sess.activity_notify.notify_waiters();

        let write_res = if chunk_len > 0 {
            self.disk_pool.write_at(file, u_offset, bytes).await
        } else {
            Ok(())
        };

        let (progress_snapshot, status, write_err) = {
            let mut st = sess.state.lock().unwrap_or_else(|e| e.into_inner());
            st.in_flight_writes = st.in_flight_writes.saturating_sub(1);
            if st.in_flight_writes == 0 {
                sess.writes_idle_notify.notify_waiters();
            }

            if st.finished || sess.cancel_token.is_cancelled() {
                (None, RelayChunkStatus::Cancelled, None)
            } else if let Err(err) = write_res {
                (None, RelayChunkStatus::Cancelled, Some(err))
            } else {
                let end_pos = u_offset.saturating_add(chunk_len);
                if end_pos > st.bytes_received {
                    st.bytes_received = end_pos;
                }
                if total > 0 && (total as u64) <= MAX_RELAY_REPORTED_BYTES {
                    st.total_bytes = total;
                }
                st.last_activity_at = Instant::now();
                (
                    Some((st.bytes_received, st.total_bytes)),
                    RelayChunkStatus::Ok,
                    None,
                )
            }
        };

        if let Some(err) = write_err {
            sess.finish(false, &format!("relay disk write failed: {err}"));
        }

        sess.activity_notify.notify_waiters();
        if let (Some((got, rep_total)), Some(cb)) = (progress_snapshot, &sess.progress_cb) {
            cb(got, rep_total);
        }
        status
    }

    /// Marks `job_id` finished (success or failure) and wakes waiting download tasks immediately.
    pub fn complete_job(&self, job_id: &str, success: bool, error: Option<&str>) -> bool {
        if job_id.trim().is_empty() {
            return false;
        }
        let now = Instant::now();
        let sess = {
            let mut map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            self.prune_abandoned_locked(&mut map, now);
            map.get(job_id).cloned()
        };
        let Some(sess) = sess else {
            return false;
        };
        sess.finish(success, error.unwrap_or(""));
        true
    }

    /// Cancels `job_id` immediately so future `push_chunk` calls return `RelayChunkStatus::Cancelled` (`410 Gone`).
    pub fn cancel_job(&self, job_id: &str) -> bool {
        self.complete_job(job_id, false, Some("Cancelled"))
    }

    /// Runs a complete browser-relay download into `target_path` using `OverlappedDiskPool` and
    /// `tokio::select!` deadline monitoring (unclaimed `10s`, idle `25s`/`45s`), with zero polling.
    pub async fn execute_relay_download(
        &self,
        req: RelayJobRequest,
        target_path: &Path,
        enable_sparse: bool,
        cancel: CancellationToken,
        progress_cb: Option<RelayProgressCallback>,
    ) -> MhsResult<u64> {
        if has_reparse_point_in_path(target_path) {
            return Err(MhsError::PathUnsafe(format!(
                "unsafe NTFS reparse point in relay target path: {}",
                target_path.display()
            )));
        }

        let out_file = self
            .disk_pool
            .open_or_create(target_path.to_path_buf(), Some(0), enable_sparse)
            .await?;

        let job_cancel = cancel.child_token();
        let handle = self.enqueue_job(req, out_file.clone(), job_cancel.clone(), progress_cb);
        let job_id = handle.job_id.clone();
        let sess = handle.session.clone();

        // Guard ensures session is cleaned up even if caller drops future.
        struct SessionCleanup<'a> {
            hub: &'a BrowserRelayHub,
            job_id: String,
            sess: Arc<RelaySession>,
        }
        impl Drop for SessionCleanup<'_> {
            fn drop(&mut self) {
                self.sess.finish(false, "Cancelled");
                let mut map = self.hub.sessions.lock().unwrap_or_else(|e| e.into_inner());
                map.remove(&self.job_id);
            }
        }
        let _cleanup = SessionCleanup {
            hub: self,
            job_id: job_id.clone(),
            sess: sess.clone(),
        };

        loop {
            let done_notified = sess.done_notify.notified();
            let act_notified = sess.activity_notify.notified();
            tokio::pin!(done_notified);
            tokio::pin!(act_notified);
            done_notified.as_mut().enable();
            act_notified.as_mut().enable();

            let (finished, deadline) = {
                let st = sess.state.lock().unwrap_or_else(|e| e.into_inner());
                if st.finished {
                    (true, Instant::now())
                } else if !st.claimed {
                    (false, st.created_at + self.timeouts.unclaimed)
                } else if st.bytes_received == 0 {
                    (false, st.last_activity_at + self.timeouts.idle_no_bytes)
                } else {
                    (false, st.last_activity_at + self.timeouts.idle_active)
                }
            };

            if finished {
                break;
            }

            tokio::select! {
                biased;
                _ = cancel.cancelled() => {
                    sess.finish(false, "Cancelled");
                    wait_in_flight_writes(&sess).await;
                    return Err(MhsError::Cancelled);
                }
                _ = &mut done_notified => {
                    continue;
                }
                _ = &mut act_notified => {
                    continue;
                }
                _ = tokio::time::sleep_until(deadline) => {
                    let msg = {
                        let st = sess.state.lock().unwrap_or_else(|e| e.into_inner());
                        if st.finished {
                            None
                        } else if !st.claimed && Instant::now() >= st.created_at + self.timeouts.unclaimed {
                            Some("Browser extension relay did not claim job within 10s")
                        } else if st.claimed {
                            let limit = if st.bytes_received > 0 {
                                self.timeouts.idle_active
                            } else {
                                self.timeouts.idle_no_bytes
                            };
                            if Instant::now() >= st.last_activity_at + limit {
                                Some("Browser extension relay timed out while streaming chunks")
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    };
                    if let Some(reason) = msg {
                        sess.finish(false, reason);
                        break;
                    }
                }
            }
        }

        wait_in_flight_writes(&sess).await;
        self.disk_pool.flush_all(out_file).await?;

        let (succeeded, error_message, bytes_received) = {
            let st = sess.state.lock().unwrap_or_else(|e| e.into_inner());
            (st.succeeded, st.error_message.clone(), st.bytes_received)
        };

        if cancel.is_cancelled() {
            return Err(MhsError::Cancelled);
        }
        if !succeeded {
            return Err(MhsError::Io(std::io::Error::other(
                if error_message.is_empty() {
                    "Browser relay transfer failed.".to_string()
                } else {
                    error_message
                },
            )));
        }
        if bytes_received == 0 {
            return Err(MhsError::Io(std::io::Error::other(
                "Browser relay returned 0 bytes.",
            )));
        }

        Ok(bytes_received)
    }
}

async fn wait_in_flight_writes(sess: &RelaySession) {
    loop {
        let notified = sess.writes_idle_notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        let remaining = {
            let st = sess.state.lock().unwrap_or_else(|e| e.into_inner());
            st.in_flight_writes
        };
        if remaining == 0 {
            return;
        }
        notified.await;
    }
}
