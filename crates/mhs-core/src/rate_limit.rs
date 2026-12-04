use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

const NANOS_PER_SEC: u128 = 1_000_000_000;
const MIN_BURST_BYTES: u64 = 65_536;
const MAX_SLICE_DELAY_NS: u64 = 250_000_000;
const IN_FLIGHT_MASK: u64 = 0xFFFF_FFFF;
const GEN_STEP_EXIT: u64 = (1u64 << 32).wrapping_sub(1);

/// Lock-free Generic Cell Rate Algorithm (GCRA) bandwidth limiter.
///
/// Uses a single CAS loop on `tat_ns` (theoretical arrival time in nanoseconds since
/// creation) with zero mutexes on the hot path, paired with a lock-free `rate_ctrl`
/// sequence counter so concurrent `set_rate` updates never inherit stale slow-rate debt.
#[derive(Debug)]
pub struct GcraLimiter {
    origin: Instant,
    min_floor_bps: u64,
    rate_bps: AtomicU64,
    /// Upper 32 bits = completed generation, lower 32 bits = active `set_rate` writers.
    rate_ctrl: AtomicU64,
    tat_ns: AtomicU64,
}

impl GcraLimiter {
    /// Creates a new GCRA limiter (`bytes_per_sec == 0` disables throttling).
    pub fn new(bytes_per_sec: u64, min_floor_bps: u64) -> Self {
        let effective = Self::clamp_rate(bytes_per_sec, min_floor_bps);
        Self {
            origin: Instant::now(),
            min_floor_bps,
            rate_bps: AtomicU64::new(effective),
            rate_ctrl: AtomicU64::new(0),
            tat_ns: AtomicU64::new(0),
        }
    }

    fn clamp_rate(bytes_per_sec: u64, min_floor_bps: u64) -> u64 {
        if bytes_per_sec == 0 {
            0
        } else {
            bytes_per_sec.max(min_floor_bps).max(1)
        }
    }

    fn elapsed_ns(&self) -> u64 {
        u64::try_from(self.origin.elapsed().as_nanos()).unwrap_or(u64::MAX)
    }

    fn burst_ns_for_rate(rate: u64) -> u64 {
        let burst_bytes = (rate / 4).max(MIN_BURST_BYTES);
        let burst_ns_u128 = (burst_bytes as u128).saturating_mul(NANOS_PER_SEC) / (rate as u128);
        u64::try_from(burst_ns_u128).unwrap_or(u64::MAX)
    }

    fn wait_from_tat(tat_ns: u64, now_ns: u64, burst_ns: u64) -> Duration {
        let limit = now_ns.saturating_add(burst_ns);
        if tat_ns <= limit {
            return Duration::ZERO;
        }
        let wait_ns = (tat_ns - limit).min(MAX_SLICE_DELAY_NS);
        Duration::from_nanos(wait_ns)
    }

    fn load_consistent_rate(&self) -> (u64, u64) {
        loop {
            let ctrl = self.rate_ctrl.load(Ordering::Acquire);
            if (ctrl & IN_FLIGHT_MASK) != 0 {
                std::hint::spin_loop();
                continue;
            }
            let rate = self.rate_bps.load(Ordering::Acquire);
            if self.rate_ctrl.load(Ordering::Acquire) == ctrl {
                return (ctrl, rate);
            }
        }
    }

    /// Returns the currently configured effective rate in bytes/sec (`0` = unlimited).
    pub fn rate_bps(&self) -> u64 {
        self.rate_bps.load(Ordering::Acquire)
    }

    /// Updates the rate limit lock-free (`0` = unlimited) and clears stale TAT debt on change.
    pub fn set_rate(&self, bytes_per_sec: u64) {
        let new_rate = Self::clamp_rate(bytes_per_sec, self.min_floor_bps);
        self.rate_ctrl.fetch_add(1, Ordering::AcqRel);
        let prev = self.rate_bps.swap(new_rate, Ordering::AcqRel);
        if prev != new_rate {
            self.tat_ns.store(self.elapsed_ns(), Ordering::Release);
        }
        self.rate_ctrl.fetch_add(GEN_STEP_EXIT, Ordering::Release);
    }

    /// Returns the remaining wait time (clamped to `<= 250ms`) required for the limiter's
    /// current TAT debt to drain back within the burst allowance, without advancing `tat_ns`.
    ///
    /// Callers throttling below `256 KiB/s` can loop on `pending_delay()` after an initial
    /// clamped `acquire_delay(bytes)` slice until it returns `Duration::ZERO`.
    pub fn pending_delay(&self) -> Duration {
        loop {
            let (ctrl, rate) = self.load_consistent_rate();
            if rate == 0 {
                return Duration::ZERO;
            }
            let tat = self.tat_ns.load(Ordering::Acquire);
            if self.rate_ctrl.load(Ordering::Acquire) != ctrl {
                continue;
            }
            let now_ns = self.elapsed_ns();
            let burst_ns = Self::burst_ns_for_rate(rate);
            return Self::wait_from_tat(tat, now_ns, burst_ns);
        }
    }

    /// Reserves `bytes` against the GCRA schedule and returns the required delay.
    ///
    /// Returns `Duration::ZERO` when unlimited or within the burst allowance
    /// (`max(65_536, bps / 4)`), or an exact wait duration clamped to `<= 250ms` per slice.
    pub fn acquire_delay(&self, bytes: u64) -> Duration {
        if bytes == 0 {
            return Duration::ZERO;
        }

        'retry_rate: loop {
            let (ctrl, rate) = self.load_consistent_rate();
            if rate == 0 {
                return Duration::ZERO;
            }

            let increment_ns_u128 = (bytes as u128)
                .saturating_mul(NANOS_PER_SEC)
                .div_ceil(rate as u128);
            let increment_ns = u64::try_from(increment_ns_u128).unwrap_or(u64::MAX);
            let burst_ns = Self::burst_ns_for_rate(rate);

            let now_ns = self.elapsed_ns();
            let mut old_tat = self.tat_ns.load(Ordering::Acquire);
            loop {
                if self.rate_ctrl.load(Ordering::Acquire) != ctrl {
                    continue 'retry_rate;
                }
                let base = old_tat.max(now_ns);
                let new_tat = base.saturating_add(increment_ns);
                match self.tat_ns.compare_exchange_weak(
                    old_tat,
                    new_tat,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                ) {
                    Ok(_) => {
                        if self.rate_ctrl.load(Ordering::Acquire) != ctrl {
                            // A concurrent `set_rate` changed rates mid-reservation: roll back
                            // any stale debt above `now_ns` and re-acquire under the new rate.
                            self.tat_ns.fetch_min(self.elapsed_ns(), Ordering::AcqRel);
                            continue 'retry_rate;
                        }
                        return Self::wait_from_tat(new_tat, now_ns, burst_ns);
                    }
                    Err(observed) => old_tat = observed,
                }
            }
        }
    }
}
