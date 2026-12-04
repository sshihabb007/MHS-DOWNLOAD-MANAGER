/// Speed unit constant for bytes/sec display (`"MBps"`).
pub const SPEED_UNIT_BYTES_PER_SEC: &str = "MBps";
/// Speed unit constant for bits/sec display (`"Mbps"`).
pub const SPEED_UNIT_BITS_PER_SEC: &str = "Mbps";

/// Case-insensitive `*`/`?` glob matching in strict non-backtracking O(N*M) time (zero ReDoS).
pub fn wildcard_matches(text: &str, pattern: &str) -> bool {
    if pattern.is_empty() {
        return false;
    }
    let pat = pattern.trim();
    if pat.is_empty() {
        return true;
    }

    let t: Vec<char> = text.chars().flat_map(char::to_lowercase).collect();
    let p: Vec<char> = pat.chars().flat_map(char::to_lowercase).collect();

    let mut ti = 0usize;
    let mut pi = 0usize;
    let mut star_pi: Option<usize> = None;
    let mut star_ti = 0usize;

    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            ti += 1;
            pi += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            star_ti = ti;
            pi += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }

    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Normalizes a configured speed unit string into `"MBps"` or `"Mbps"`, matching `v1.2.4`.
pub fn normalize_speed_unit(raw_unit: &str) -> &'static str {
    let trimmed = raw_unit.trim();
    if trimmed == "Mbps"
        || trimmed == "mbps"
        || trimmed.eq_ignore_ascii_case("bits")
        || trimmed.eq_ignore_ascii_case("bps")
        || trimmed.eq_ignore_ascii_case("bit/s")
        || trimmed.eq_ignore_ascii_case("bits/sec")
        || trimmed.starts_with("Mbps")
    {
        SPEED_UNIT_BITS_PER_SEC
    } else {
        SPEED_UNIT_BYTES_PER_SEC
    }
}

/// Formats a byte count matching `ShihabFormatHelpers.FormatMehediBytes`.
pub fn format_bytes(bytes: i64) -> String {
    if bytes < 0 {
        return "Unknown".to_string();
    }
    if bytes < 1024 {
        return format!("{bytes} Bytes");
    }
    let kb = bytes as f64 / 1024.0;
    if kb < 1024.0 {
        return format!("{kb:.1} KB");
    }
    let mb = kb / 1024.0;
    if mb < 1024.0 {
        return format!("{mb:.2} MB");
    }
    let gb = mb / 1024.0;
    format!("{gb:.2} GB")
}

/// Formats a byte-per-second rate in either bytes/sec (`"MBps"`) or bits/sec (`"Mbps"`).
pub fn format_speed(bps: f64, unit: &str) -> String {
    format_speed_with_suffix(bps, unit, false)
}

/// Formats a byte-per-second rate with selectable `/sec` or compact `/s` suffix.
pub fn format_speed_with_suffix(bps: f64, unit: &str, compact_suffix: bool) -> String {
    if !bps.is_finite() || bps <= 1.0 {
        return String::new();
    }
    if normalize_speed_unit(unit) == SPEED_UNIT_BITS_PER_SEC {
        let bits = bps * 8.0;
        if bits < 1000.0 {
            return format!("{bits:.0} bps");
        }
        let kbps = bits / 1000.0;
        if kbps < 1000.0 {
            return format!("{kbps:.1} Kbps");
        }
        let mbps = kbps / 1000.0;
        if mbps < 1000.0 {
            return format!("{mbps:.2} Mbps");
        }
        let gbps = mbps / 1000.0;
        return format!("{gbps:.2} Gbps");
    }

    let suffix = if compact_suffix { "/s" } else { "/sec" };
    if bps < 1024.0 {
        return format!("{bps:.0} B{suffix}");
    }
    let kb = bps / 1024.0;
    if kb < 1024.0 {
        return format!("{kb:.1} KB{suffix}");
    }
    let mb = kb / 1024.0;
    if mb < 1024.0 {
        return format!("{mb:.2} MB{suffix}");
    }
    let gb = mb / 1024.0;
    format!("{gb:.2} GB{suffix}")
}

/// Formats an estimated remaining duration in seconds matching `FormatMehediTimeLeft`.
pub fn format_eta(seconds: i64) -> String {
    if seconds < 0 {
        return String::new();
    }
    if seconds < 60 {
        return format!("{seconds} sec");
    }
    let minutes = seconds / 60;
    let rem_sec = seconds % 60;
    if minutes < 60 {
        return format!("{minutes} min {rem_sec} sec");
    }
    let hours = minutes / 60;
    let rem_min = minutes % 60;
    format!("{hours} hr {rem_min} min")
}
