use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Days, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Timelike, Utc};
use mhs_core::error::MhsResult;
use mhs_core::models::{AppConfig, DownloadItem, DownloadStatus, QueueConfig, QuotaBucketEntry};
use mhs_storage::SecretsVault;
use mhs_win32::{PowerAwakeGuard, WakeTimerHandle, schedule_wake_timer};

use crate::{contains_ascii_ci, map_win32};

/// Canonical primary download queue name (`"Main Download Queue"`).
pub const MAIN_QUEUE_NAME: &str = "Main Download Queue";
/// Canonical periodic synchronization queue name (`"Synchronization Queue"`).
pub const SYNC_QUEUE_NAME: &str = "Synchronization Queue";
/// Minimum allowed periodic sync interval in minutes (`5`).
pub const MIN_PERIODIC_SYNC_MINUTES: i32 = 5;
/// Default periodic sync interval in minutes (`120`).
pub const DEFAULT_PERIODIC_SYNC_MINUTES: i32 = 120;
/// Maximum exponential retry backoff delay in seconds (`300s`).
pub const MAX_RETRY_BACKOFF_SECS: u64 = 300;

/// Resolves queue aliases (`""` / `"Main"` / `"Main Queue"` -> `"Main Download Queue"`,
/// `"Sync"` / `"Sync Queue"` -> `"Synchronization Queue"`).
pub fn resolve_canonical_queue_name(queue_name: &str) -> String {
    let trimmed = queue_name.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("Main Queue")
        || trimmed.eq_ignore_ascii_case("Main")
    {
        return MAIN_QUEUE_NAME.to_string();
    }
    if trimmed.eq_ignore_ascii_case("Sync Queue") || trimmed.eq_ignore_ascii_case("Sync") {
        return SYNC_QUEUE_NAME.to_string();
    }
    trimmed.to_string()
}

/// Computes exponential retry backoff in seconds:
/// `min(300s, interval * 2^(min(4, retries - 1)))`.
pub fn compute_retry_backoff_secs(base_interval_sec: i32, retry_count: i32) -> u64 {
    let base = if base_interval_sec > 0 {
        base_interval_sec as u64
    } else {
        10
    };
    let shift = retry_count.saturating_sub(1).clamp(0, 4) as u32;
    base.saturating_mul(1u64 << shift)
        .min(MAX_RETRY_BACKOFF_SECS)
}

/// Computes the earliest upcoming local wake timestamp across all queues with scheduled start enabled.
pub fn next_scheduled_wake_time(
    queues: &[QueueConfig],
    now_local: DateTime<Local>,
) -> Option<DateTime<Local>> {
    let mut earliest: Option<DateTime<Local>> = None;

    for q in queues {
        if !q.enable_scheduled_start {
            continue;
        }
        let Some((hh, mm)) = parse_hhmm(&q.start_time_hhmm) else {
            continue;
        };
        let Some(time) = NaiveTime::from_hms_opt(hh, mm, 0) else {
            continue;
        };

        if !q.once_at_date_yyyy_mm_dd.trim().is_empty() {
            if let Ok(once_day) =
                NaiveDate::parse_from_str(q.once_at_date_yyyy_mm_dd.trim(), "%Y-%m-%d")
            {
                let naive = NaiveDateTime::new(once_day, time);
                if let Some(candidate) = Local.from_local_datetime(&naive).earliest()
                    && candidate > now_local
                {
                    earliest = Some(match earliest {
                        Some(cur) if cur <= candidate => cur,
                        _ => candidate,
                    });
                }
            }
            continue;
        }

        let today = now_local.date_naive();
        for offset in 0..=7u64 {
            let Some(day_date) = today.checked_add_days(Days::new(offset)) else {
                continue;
            };
            let day_short = day_date.format("%a").to_string();
            let day_allowed = q.active_days_csv.trim().is_empty()
                || contains_ascii_ci(&q.active_days_csv, &day_short);
            if !day_allowed {
                continue;
            }
            let naive = NaiveDateTime::new(day_date, time);
            if let Some(candidate) = Local.from_local_datetime(&naive).earliest()
                && candidate > now_local
            {
                earliest = Some(match earliest {
                    Some(cur) if cur <= candidate => cur,
                    _ => candidate,
                });
                break;
            }
        }
    }

    earliest
}

/// Records `delta_bytes` into `cfg.quota_history` bucketed by UTC hour epoch and prunes old entries.
pub fn record_quota_bytes(cfg: &mut AppConfig, delta_bytes: u64, now_utc: DateTime<Utc>) {
    if !cfg.quota_enabled || delta_bytes == 0 {
        return;
    }
    let current_hour = now_utc.timestamp().div_euclid(3600);
    let delta_i64 = i64::try_from(delta_bytes).unwrap_or(i64::MAX);

    if let Some(bucket) = cfg
        .quota_history
        .iter_mut()
        .rev()
        .find(|b| b.hour_epoch == current_hour)
    {
        bucket.bytes_downloaded = bucket.bytes_downloaded.saturating_add(delta_i64);
    } else {
        cfg.quota_history.push(QuotaBucketEntry {
            hour_epoch: current_hour,
            bytes_downloaded: delta_i64,
            ..Default::default()
        });
    }

    let keep_hours = i64::from(cfg.quota_window_hours.max(1)).saturating_add(24);
    cfg.quota_history
        .retain(|b| current_hour.saturating_sub(b.hour_epoch) <= keep_hours);
}

/// Returns total bytes downloaded within the active rolling hourly quota window (`ShihabQuotaWindowHours`).
pub fn current_quota_window_bytes(cfg: &AppConfig, now_utc: DateTime<Utc>) -> u64 {
    let current_hour = now_utc.timestamp().div_euclid(3600);
    let window_hours = i64::from(cfg.quota_window_hours.max(1));
    let mut sum = 0u64;
    for b in &cfg.quota_history {
        let age = current_hour.saturating_sub(b.hour_epoch);
        if (0..window_hours).contains(&age) && b.bytes_downloaded > 0 {
            sum = sum.saturating_add(b.bytes_downloaded as u64);
        }
    }
    sum
}

/// Returns `true` when rolling hourly quota is enabled and window usage reached `quota_limit_megabytes`.
pub fn is_quota_exceeded(cfg: &AppConfig, now_utc: DateTime<Utc>) -> bool {
    if !cfg.quota_enabled || cfg.quota_limit_megabytes <= 0 {
        return false;
    }
    let limit_bytes = (cfg.quota_limit_megabytes as u64)
        .saturating_mul(1024)
        .saturating_mul(1024);
    current_quota_window_bytes(cfg, now_utc) >= limit_bytes
}

/// Post-queue completion action descriptor emitted when a queue drains all active/pending work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueCompletionActions {
    pub queue_name: String,
    pub run_command_when_done: Option<String>,
    pub system_power_action_when_done: String,
    pub exit_app_when_done: bool,
    pub hang_up_when_done: bool,
}

/// Actions and decisions emitted by a [`QueueScheduler`] tick or queue start.
#[derive(Debug, Clone, Default)]
pub struct SchedulerTickResult {
    pub items_to_start: Vec<String>,
    pub items_to_pause: Vec<String>,
    pub sync_probes_due: Vec<String>,
    pub completed_queues: Vec<QueueCompletionActions>,
    pub config_mutated: bool,
    pub wake_timer_updated: bool,
}

#[derive(Debug, Default)]
struct QueueRuntimeState {
    is_running_now: bool,
    had_work_in_current_run: bool,
    run_baseline_bytes: u64,
    last_auto_start_minute: Option<String>,
    last_auto_stop_minute: Option<String>,
    pending_once_stop_date: Option<String>,
    last_periodic_sync_utc: Option<DateTime<Utc>>,
}

/// Cron/quota queue scheduler holding `PowerAwakeGuard` strictly while active transfers run
/// (Trap 3: handle-scoped kernel power request with zero OS-thread affinity).
pub struct QueueScheduler {
    queues: HashMap<String, QueueRuntimeState>,
    active_ids: HashSet<String>,
    explicitly_paused_ids: HashSet<String>,
    next_retry_after_utc: HashMap<String, DateTime<Utc>>,
    power_guard: Option<PowerAwakeGuard>,
    wake_timer: Option<WakeTimerHandle>,
}

impl Default for QueueScheduler {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for QueueScheduler {
    fn drop(&mut self) {
        self.power_guard = None;
        if let Some(wt) = self.wake_timer.take() {
            wt.cancel();
        }
    }
}

impl QueueScheduler {
    /// Creates an idle [`QueueScheduler`] holding neither sleep guard nor wake timer.
    pub fn new() -> Self {
        Self {
            queues: HashMap::new(),
            active_ids: HashSet::new(),
            explicitly_paused_ids: HashSet::new(),
            next_retry_after_utc: HashMap::new(),
            power_guard: None,
            wake_timer: None,
        }
    }

    /// Returns `true` when the kernel `PowerAwakeGuard` is currently active.
    pub fn has_active_power_guard(&self) -> bool {
        self.power_guard.is_some()
    }

    /// Returns the number of active transfers tracked by the scheduler.
    pub fn active_transfer_count(&self) -> usize {
        self.active_ids.len()
    }

    /// Returns `true` if `queue_name` (or its canonical alias) is currently running.
    pub fn is_queue_running(&self, queue_name: &str) -> bool {
        let key = resolve_canonical_queue_name(queue_name).to_ascii_lowercase();
        self.queues.get(&key).is_some_and(|st| st.is_running_now)
    }

    /// Returns the next scheduled retry timestamp for `item_id`, if any.
    pub fn next_retry_after(&self, item_id: &str) -> Option<DateTime<Utc>> {
        self.next_retry_after_utc.get(item_id).copied()
    }

    /// Seeds initial `last_periodic_sync_utc` on startup for queues that have periodic sync
    /// enabled but no eligible completed items yet (matching C# `InitializePeriodicSyncTimestampsOnStartup`).
    pub fn initialize_periodic_sync_on_startup(
        &mut self,
        cfg: &AppConfig,
        items: &[DownloadItem],
        now_utc: DateTime<Utc>,
    ) {
        for q in &cfg.queues {
            if !q.enable_periodic_sync {
                continue;
            }
            let canonical = resolve_canonical_queue_name(&q.queue_name);
            let key = canonical.to_ascii_lowercase();
            let entry = self.queues.entry(key).or_default();
            if entry.last_periodic_sync_utc.is_none()
                && !has_eligible_periodic_sync_items(&canonical, items)
            {
                entry.last_periodic_sync_utc = Some(now_utc);
            }
        }
    }

    /// Marks `item_id` as actively transferring and acquires [`PowerAwakeGuard`] when
    /// `cfg.prevent_system_sleep` is enabled.
    pub fn mark_item_active(&mut self, item_id: &str, cfg: &AppConfig) {
        self.active_ids.insert(item_id.to_string());
        self.explicitly_paused_ids.remove(item_id);
        self.next_retry_after_utc.remove(item_id);
        self.sync_power_guard(cfg);
    }

    /// Marks `item_id` finished/stopped and drops [`PowerAwakeGuard`] immediately when idle.
    pub fn mark_item_finished(&mut self, item_id: &str, cfg: &AppConfig) {
        self.active_ids.remove(item_id);
        self.sync_power_guard(cfg);
    }

    /// Records a download failure for `item`, increments `retry_count`, schedules exponential
    /// retry backoff `min(300s, interval * 2^(min(4, retries-1)))`, and releases sleep guard if idle.
    pub fn mark_item_failed(
        &mut self,
        item: &mut DownloadItem,
        cfg: &AppConfig,
        now_utc: DateTime<Utc>,
    ) -> u64 {
        self.active_ids.remove(&item.id);
        item.retry_count = item.retry_count.saturating_add(1);
        let backoff_secs =
            compute_retry_backoff_secs(cfg.auto_retry_interval_sec, item.retry_count);
        self.next_retry_after_utc.insert(
            item.id.clone(),
            now_utc + chrono::Duration::seconds(backoff_secs as i64),
        );
        self.sync_power_guard(cfg);
        backoff_secs
    }

    /// Records or clears explicit user pause state on `item_id`.
    pub fn mark_item_explicitly_paused(&mut self, item_id: &str, paused: bool, cfg: &AppConfig) {
        if paused {
            self.active_ids.remove(item_id);
            self.explicitly_paused_ids.insert(item_id.to_string());
        } else {
            self.explicitly_paused_ids.remove(item_id);
        }
        self.sync_power_guard(cfg);
    }

    /// Synchronizes [`PowerAwakeGuard`] strictly to `(active_transfer_count > 0 && cfg.prevent_system_sleep)`.
    pub fn sync_power_guard(&mut self, cfg: &AppConfig) {
        let should_hold = cfg.prevent_system_sleep && !self.active_ids.is_empty();
        if should_hold {
            if self.power_guard.is_none()
                && let Ok(guard) = PowerAwakeGuard::acquire("MHS Download Manager active transfer")
            {
                self.power_guard = Some(guard);
            }
        } else {
            self.power_guard = None;
        }
    }

    /// Schedules or cancels the Win32 wake timer for the earliest upcoming queue start time.
    pub fn sync_wake_timer(
        &mut self,
        queues: &[QueueConfig],
        now_local: DateTime<Local>,
    ) -> MhsResult<Option<DateTime<Local>>> {
        if let Some(prev) = self.wake_timer.take() {
            prev.cancel();
        }
        let next = next_scheduled_wake_time(queues, now_local);
        if let Some(dt) = next {
            let handle = schedule_wake_timer(dt.timestamp()).map_err(map_win32)?;
            self.wake_timer = Some(handle);
        }
        Ok(next)
    }

    /// Starts `queue_name` immediately (adopting unassigned `Queued` items into `"Main Download Queue"`),
    /// returning item IDs to start and any periodic sync trigger.
    pub fn start_queue(
        &mut self,
        queue_name: &str,
        cfg: &AppConfig,
        items: &mut [DownloadItem],
        now_utc: DateTime<Utc>,
    ) -> SchedulerTickResult {
        let canonical = resolve_canonical_queue_name(queue_name);
        if canonical.eq_ignore_ascii_case(MAIN_QUEUE_NAME) {
            for it in items.iter_mut() {
                if it.queue_name.trim().is_empty() && it.status() == DownloadStatus::Queued {
                    it.queue_name = MAIN_QUEUE_NAME.to_string();
                }
            }
        }

        let mut res = SchedulerTickResult::default();
        if let Some(q_cfg) = cfg
            .queues
            .iter()
            .find(|q| resolve_canonical_queue_name(&q.queue_name).eq_ignore_ascii_case(&canonical))
        {
            let key = canonical.to_ascii_lowercase();
            let baseline = sum_queue_downloaded_bytes(&canonical, items);
            {
                let st = self.queues.entry(key).or_default();
                st.is_running_now = true;
                st.had_work_in_current_run = false;
                st.run_baseline_bytes = baseline;
                if q_cfg.enable_periodic_sync || canonical.eq_ignore_ascii_case(SYNC_QUEUE_NAME) {
                    st.last_periodic_sync_utc = Some(now_utc);
                    if has_eligible_periodic_sync_items(&canonical, items) {
                        res.sync_probes_due.push(canonical.clone());
                    }
                }
            }
            self.pump_running_queue(q_cfg, cfg, items, now_utc, &mut res, None);
        }
        res
    }

    /// Stops `queue_name` and returns active item IDs in that queue that should be paused.
    pub fn stop_queue(&mut self, queue_name: &str, items: &[DownloadItem]) -> Vec<String> {
        let canonical = resolve_canonical_queue_name(queue_name);
        let key = canonical.to_ascii_lowercase();
        let st = self.queues.entry(key).or_default();
        st.is_running_now = false;
        st.had_work_in_current_run = false;

        let mut to_pause = Vec::new();
        for item in items {
            if !item.queue_name.trim().is_empty()
                && resolve_canonical_queue_name(&item.queue_name).eq_ignore_ascii_case(&canonical)
                && self.active_ids.contains(&item.id)
            {
                to_pause.push(item.id.clone());
            }
        }
        to_pause
    }

    /// Evaluates cron start/stop schedules, periodic sync, per-queue & rolling hourly quotas,
    /// retry backoffs, concurrency slots, and completion actions at an explicit timestamp.
    pub fn tick_at(
        &mut self,
        cfg: &mut AppConfig,
        items: &mut [DownloadItem],
        now_local: DateTime<Local>,
        now_utc: DateTime<Utc>,
    ) -> SchedulerTickResult {
        self.tick_at_with_vault(cfg, items, now_local, now_utc, None)
    }

    /// Variant of [`QueueScheduler::tick_at`] accepting an optional [`SecretsVault`] to unseal
    /// protected post-queue commands.
    pub fn tick_at_with_vault(
        &mut self,
        cfg: &mut AppConfig,
        items: &mut [DownloadItem],
        now_local: DateTime<Local>,
        now_utc: DateTime<Utc>,
        vault: Option<&SecretsVault>,
    ) -> SchedulerTickResult {
        let mut res = SchedulerTickResult::default();
        let current_hm = (now_local.hour(), now_local.minute());
        let current_ymd = now_local.format("%Y-%m-%d").to_string();
        let current_minute_key = now_local.format("%Y-%m-%d %H:%M").to_string();
        let day_short = now_local.format("%a").to_string();
        let yesterday_short = now_local
            .date_naive()
            .pred_opt()
            .map(|d| d.format("%a").to_string());
        let mut any_start_fired = false;

        let queue_count = cfg.queues.len();
        for q_idx in 0..queue_count {
            let mut q = cfg.queues[q_idx].clone();
            let canonical = resolve_canonical_queue_name(&q.queue_name);
            let key = canonical.to_ascii_lowercase();

            let parsed_start = parse_hhmm(&q.start_time_hhmm);
            let parsed_stop = parse_hhmm(&q.stop_time_hhmm);
            let has_once_date = !q.once_at_date_yyyy_mm_dd.trim().is_empty();
            let once_matches = has_once_date
                && q.once_at_date_yyyy_mm_dd
                    .trim()
                    .eq_ignore_ascii_case(&current_ymd);
            let start_day_matches = if has_once_date {
                once_matches
            } else {
                q.active_days_csv.trim().is_empty()
                    || contains_ascii_ci(&q.active_days_csv, &day_short)
            };
            let start_time_matches = parsed_start.is_some_and(|hm| hm == current_hm);

            let should_auto_start = {
                let st = self.queues.entry(key.clone()).or_default();
                if q.enable_scheduled_start
                    && start_day_matches
                    && start_time_matches
                    && st.last_auto_start_minute.as_deref() != Some(current_minute_key.as_str())
                {
                    st.last_auto_start_minute = Some(current_minute_key.clone());
                    true
                } else {
                    false
                }
            };

            if should_auto_start {
                any_start_fired = true;
                if once_matches {
                    if q.enable_scheduled_stop && parsed_stop.is_some() {
                        let is_overnight =
                            matches!((parsed_start, parsed_stop), (Some(s), Some(e)) if e < s);
                        let stop_date = if is_overnight {
                            now_local
                                .date_naive()
                                .succ_opt()
                                .map(|d| d.format("%Y-%m-%d").to_string())
                        } else {
                            Some(current_ymd.clone())
                        };
                        if let Some(st) = self.queues.get_mut(&key) {
                            st.pending_once_stop_date = stop_date;
                        }
                    }
                    q.enable_scheduled_start = false;
                    q.once_at_date_yyyy_mm_dd.clear();
                    cfg.queues[q_idx] = q.clone();
                    res.config_mutated = true;
                }
                let start_res = self.start_queue(&canonical, cfg, items, now_utc);
                merge_tick_result(&mut res, start_res);
            }

            let is_overnight_stop = q.enable_scheduled_start
                && matches!((parsed_start, parsed_stop), (Some(s), Some(e)) if e < s);
            let stop_time_matches = parsed_stop.is_some_and(|hm| hm == current_hm);
            let mut cleared_pending_once_stop = false;
            let mut fired_direct_once_stop = false;

            let should_auto_stop = {
                let st = self.queues.entry(key.clone()).or_default();
                if !q.enable_scheduled_stop {
                    st.pending_once_stop_date = None;
                    false
                } else if stop_time_matches
                    && st.last_auto_stop_minute.as_deref() != Some(current_minute_key.as_str())
                {
                    let stop_day_matches = if let Some(ref pending_date) = st.pending_once_stop_date
                    {
                        pending_date.eq_ignore_ascii_case(&current_ymd)
                    } else if has_once_date {
                        let matched = if is_overnight_stop {
                            NaiveDate::parse_from_str(q.once_at_date_yyyy_mm_dd.trim(), "%Y-%m-%d")
                                .ok()
                                .and_then(|d| d.succ_opt())
                                .is_some_and(|d| d.format("%Y-%m-%d").to_string() == current_ymd)
                        } else {
                            once_matches
                        };
                        if matched {
                            fired_direct_once_stop = true;
                        }
                        matched
                    } else if is_overnight_stop {
                        q.active_days_csv.trim().is_empty()
                            || yesterday_short
                                .as_deref()
                                .is_some_and(|yd| contains_ascii_ci(&q.active_days_csv, yd))
                    } else {
                        q.active_days_csv.trim().is_empty()
                            || contains_ascii_ci(&q.active_days_csv, &day_short)
                    };

                    if stop_day_matches {
                        st.last_auto_stop_minute = Some(current_minute_key.clone());
                        if st.pending_once_stop_date.is_some() {
                            st.pending_once_stop_date = None;
                            cleared_pending_once_stop = true;
                        }
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            };

            if should_auto_stop {
                if cleared_pending_once_stop
                    || (fired_direct_once_stop && !q.enable_scheduled_start)
                {
                    q.enable_scheduled_stop = false;
                    if fired_direct_once_stop {
                        q.once_at_date_yyyy_mm_dd.clear();
                    }
                    cfg.queues[q_idx] = q.clone();
                    res.config_mutated = true;
                }
                res.items_to_pause
                    .extend(self.stop_queue(&canonical, items));
            }

            if q.enable_periodic_sync && q.periodic_sync_minutes > 0 {
                let interval_min =
                    i64::from(q.periodic_sync_minutes.max(MIN_PERIODIC_SYNC_MINUTES));
                let st = self.queues.entry(key.clone()).or_default();
                let elapsed_due = match st.last_periodic_sync_utc {
                    None => true,
                    Some(last) => now_utc.signed_duration_since(last).num_minutes() >= interval_min,
                };
                if elapsed_due {
                    st.last_periodic_sync_utc = Some(now_utc);
                    if has_eligible_periodic_sync_items(&canonical, items) {
                        res.sync_probes_due.push(canonical.clone());
                    }
                }
            }

            if self.queues.get(&key).is_some_and(|st| st.is_running_now) {
                self.pump_running_queue(&q, cfg, items, now_utc, &mut res, vault);
            }
        }

        if res.config_mutated || any_start_fired {
            res.wake_timer_updated = true;
        }
        self.sync_power_guard(cfg);
        res
    }

    /// Evaluates queues using the current local/UTC wall clock and updates the OS wake timer if needed.
    pub fn tick(&mut self, cfg: &mut AppConfig, items: &mut [DownloadItem]) -> SchedulerTickResult {
        let now_local = Local::now();
        let now_utc = now_local.with_timezone(&Utc);
        let res = self.tick_at(cfg, items, now_local, now_utc);
        if res.wake_timer_updated {
            let _ = self.sync_wake_timer(&cfg.queues, now_local);
        }
        res
    }

    fn pump_running_queue(
        &mut self,
        q: &QueueConfig,
        cfg: &AppConfig,
        items: &[DownloadItem],
        now_utc: DateTime<Utc>,
        out: &mut SchedulerTickResult,
        vault: Option<&SecretsVault>,
    ) {
        let canonical = resolve_canonical_queue_name(&q.queue_name);
        let key = canonical.to_ascii_lowercase();

        // Check global rolling hourly quota
        if is_quota_exceeded(cfg, now_utc) {
            out.items_to_pause
                .extend(self.stop_queue(&canonical, items));
            return;
        }

        // Check per-queue quota (`ShihabQuotaMegabytes`)
        if q.quota_megabytes > 0 {
            let limit_bytes = (q.quota_megabytes as u64)
                .saturating_mul(1024)
                .saturating_mul(1024);
            let baseline = self.queues.get(&key).map_or(0, |st| st.run_baseline_bytes);
            let used_in_run =
                sum_queue_downloaded_bytes(&canonical, items).saturating_sub(baseline);
            if used_in_run >= limit_bytes {
                out.items_to_pause
                    .extend(self.stop_queue(&canonical, items));
                return;
            }
        }

        let effective_max_retries = if cfg.max_retry_attempts > 0 {
            q.retries_per_file.min(cfg.max_retry_attempts)
        } else {
            q.retries_per_file
        };

        let mut active_in_queue = 0usize;
        let mut waiting_ids = Vec::new();
        let mut has_backoff_waiting = false;

        for item in items {
            if item.queue_name.trim().is_empty()
                || !resolve_canonical_queue_name(&item.queue_name).eq_ignore_ascii_case(&canonical)
            {
                continue;
            }

            if self.active_ids.contains(&item.id) {
                active_in_queue += 1;
                continue;
            }
            if self.explicitly_paused_ids.contains(&item.id) {
                continue;
            }

            let status = item.status();
            if status == DownloadStatus::Queued || status == DownloadStatus::Paused {
                waiting_ids.push(item.id.clone());
            } else if status == DownloadStatus::Error && item.retry_count <= effective_max_retries {
                let due = self
                    .next_retry_after_utc
                    .get(&item.id)
                    .is_none_or(|ts| now_utc >= *ts);
                if due {
                    waiting_ids.push(item.id.clone());
                } else {
                    has_backoff_waiting = true;
                }
            }
        }

        {
            let st = self.queues.entry(key.clone()).or_default();
            if active_in_queue > 0 || has_backoff_waiting {
                st.had_work_in_current_run = true;
            }
        }

        let max_conc = q.max_concurrent_files.max(1) as usize;
        let slots = max_conc.saturating_sub(active_in_queue);
        let to_launch = waiting_ids.len().min(slots);
        for id in waiting_ids.into_iter().take(to_launch) {
            if let Some(st) = self.queues.get_mut(&key) {
                st.had_work_in_current_run = true;
            }
            if !out.items_to_start.contains(&id) {
                out.items_to_start.push(id);
            }
            active_in_queue += 1;
        }

        if active_in_queue == 0 && !has_backoff_waiting {
            let completed_real_work = {
                let st = self.queues.entry(key).or_default();
                let had = st.had_work_in_current_run;
                st.is_running_now = false;
                st.had_work_in_current_run = false;
                had
            };
            if !completed_real_work {
                return;
            }

            let cmd = validate_post_queue_command(&q.run_command_when_done, vault);
            let power_action = q.system_power_action_when_done.trim().to_string();
            let has_power_action = q.exit_app_when_done
                || cfg.hang_up_when_done
                || (!power_action.is_empty() && !power_action.eq_ignore_ascii_case("None"));

            if cmd.is_some() || has_power_action {
                out.completed_queues.push(QueueCompletionActions {
                    queue_name: canonical,
                    run_command_when_done: cmd,
                    system_power_action_when_done: if power_action.is_empty() {
                        "None".to_string()
                    } else {
                        power_action
                    },
                    exit_app_when_done: q.exit_app_when_done,
                    hang_up_when_done: cfg.hang_up_when_done,
                });
            }
        }
    }
}

/// Validates (and optionally unseals) a post-queue `cmd.exe` command string, rejecting empty,
/// unreadable sealed values, or commands containing `\0`, `\r`, or `\n`.
pub fn validate_post_queue_command(raw_cmd: &str, vault: Option<&SecretsVault>) -> Option<String> {
    let trimmed = raw_cmd.trim();
    if trimmed.is_empty() {
        return None;
    }
    let was_sealed = trimmed.starts_with("dpapi2:")
        || trimmed.starts_with("aes2:")
        || trimmed.starts_with("aes3:")
        || trimmed.starts_with("dpapi:");

    let effective = if was_sealed {
        let v = vault?;
        let plain = v.unprotect(trimmed).ok()?;
        let s = plain.expose().trim().to_string();
        if s.is_empty() || s == trimmed {
            return None;
        }
        s
    } else {
        trimmed.to_string()
    };

    if effective.is_empty()
        || effective.contains('\0')
        || effective.contains('\r')
        || effective.contains('\n')
    {
        return None;
    }
    Some(effective)
}

/// Returns `true` when remote HTTP/FTP probe metadata indicates an updated version of a
/// completed `Synchronization Queue` item.
pub fn is_remote_sync_update_available(
    probe_etag: &str,
    probe_last_modified: &str,
    probe_content_length: i64,
    item: &DownloadItem,
) -> bool {
    if !probe_etag.trim().is_empty()
        && !item.etag.trim().is_empty()
        && probe_etag.trim() != item.etag.trim()
    {
        return true;
    }
    if !probe_last_modified.trim().is_empty()
        && !item.server_last_modified.trim().is_empty()
        && !probe_last_modified
            .trim()
            .eq_ignore_ascii_case(item.server_last_modified.trim())
    {
        return true;
    }
    if probe_content_length > 0 && item.total_bytes > 0 && probe_content_length != item.total_bytes
    {
        return true;
    }
    false
}

fn has_eligible_periodic_sync_items(canonical_queue: &str, items: &[DownloadItem]) -> bool {
    items.iter().any(|it| {
        !it.queue_name.trim().is_empty()
            && resolve_canonical_queue_name(&it.queue_name).eq_ignore_ascii_case(canonical_queue)
            && it.status() == DownloadStatus::Completed
            && !it.is_torrent
            && !it.is_ytdlp_job
            && !it.is_gallery_job
            && !it.url.trim().is_empty()
    })
}

fn sum_queue_downloaded_bytes(canonical_queue: &str, items: &[DownloadItem]) -> u64 {
    items
        .iter()
        .filter(|it| {
            !it.queue_name.trim().is_empty()
                && resolve_canonical_queue_name(&it.queue_name)
                    .eq_ignore_ascii_case(canonical_queue)
        })
        .map(|it| it.downloaded_bytes.max(0) as u64)
        .sum()
}

fn parse_hhmm(raw: &str) -> Option<(u32, u32)> {
    let (h_str, m_str) = raw.trim().split_once(':')?;
    let hh: u32 = h_str.trim().parse().ok()?;
    let mm: u32 = m_str.trim().parse().ok()?;
    if hh <= 23 && mm <= 59 {
        Some((hh, mm))
    } else {
        None
    }
}

fn merge_tick_result(dst: &mut SchedulerTickResult, src: SchedulerTickResult) {
    for id in src.items_to_start {
        if !dst.items_to_start.contains(&id) {
            dst.items_to_start.push(id);
        }
    }
    for id in src.items_to_pause {
        if !dst.items_to_pause.contains(&id) {
            dst.items_to_pause.push(id);
        }
    }
    for q in src.sync_probes_due {
        if !dst.sync_probes_due.contains(&q) {
            dst.sync_probes_due.push(q);
        }
    }
    dst.completed_queues.extend(src.completed_queues);
    dst.config_mutated |= src.config_mutated;
    dst.wake_timer_updated |= src.wake_timer_updated;
}
