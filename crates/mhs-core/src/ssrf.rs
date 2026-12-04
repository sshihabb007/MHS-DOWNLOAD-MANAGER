use std::net::{IpAddr, Ipv4Addr};

use url::Url;

use crate::error::{MhsError, MhsResult};

fn is_disallowed_ipv4(v4: Ipv4Addr) -> bool {
    let [a, b, c, _d] = v4.octets();
    a == 0 // 0.0.0.0/8
        || a == 10 // 10.0.0.0/8
        || a == 127 // 127.0.0.0/8
        || (a == 169 && b == 254) // 169.254.0.0/16 link-local & cloud metadata
        || (a == 172 && (16..=31).contains(&b)) // 172.16.0.0/12
        || (a == 192 && b == 168) // 192.168.0.0/16
        || (a == 100 && (64..=127).contains(&b)) // 100.64.0.0/10 CGNAT
        || (a == 192 && b == 0 && (c == 0 || c == 2)) // 192.0.0.0/24 & TEST-NET-1
        || (a == 198 && (b == 18 || b == 19)) // 198.18.0.0/15 benchmarking
        || (a == 198 && b == 51 && c == 100) // 198.51.100.0/24 TEST-NET-2
        || (a == 203 && b == 0 && c == 113) // 203.0.113.0/24 TEST-NET-3
        || a >= 224 // 224.0.0.0/3 multicast / reserved / broadcast
}

/// Returns `true` if `ip` belongs to loopback, private, link-local, CGNAT, ULA,
/// Teredo, multicast, documentation, or cloud-metadata ranges.
pub fn is_disallowed_internal_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_disallowed_ipv4(v4),
        IpAddr::V6(v6) => {
            if v6.is_unspecified() || v6.is_loopback() || v6.is_multicast() {
                return true;
            }
            if let Some(mapped_v4) = v6.to_ipv4_mapped() {
                return is_disallowed_ipv4(mapped_v4);
            }

            let segs = v6.segments();
            let bytes = v6.octets();

            // IPv4-compatible ::w.x.y.z
            if bytes[..12] == [0u8; 12] {
                let compat = Ipv4Addr::new(bytes[12], bytes[13], bytes[14], bytes[15]);
                return is_disallowed_ipv4(compat);
            }

            // Link-local fe80::/10 & Site-local fec0::/10
            if (segs[0] & 0xFFC0) == 0xFE80 || (segs[0] & 0xFFC0) == 0xFEC0 {
                return true;
            }
            // Unique Local Addresses fc00::/7 (includes AWS metadata fd00:ec2::/32)
            if (bytes[0] & 0xFE) == 0xFC {
                return true;
            }
            // Teredo 2001:0000::/32
            if segs[0] == 0x2001 && segs[1] == 0x0000 {
                return true;
            }

            false
        }
    }
}

/// Returns `true` if `host` is empty, a reserved internal hostname (`localhost`,
/// `*.localhost`, `*.local`, `*.internal`, `metadata.google.internal`), or a
/// literal disallowed IP address.
pub fn is_disallowed_hostname(host: &str) -> bool {
    if host.trim().is_empty() {
        return true;
    }
    let clean = host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.');
    if clean.is_empty() {
        return true;
    }

    let lower = clean.to_ascii_lowercase();
    if lower == "localhost"
        || lower.ends_with(".localhost")
        || lower.ends_with(".local")
        || lower.ends_with(".internal")
        || lower == "metadata.google.internal"
    {
        return true;
    }

    // Scoped IPv6 link-local addresses (e.g. fe80::1%eth0) are always internal.
    if clean.contains('%') {
        return true;
    }

    if let Ok(ip) = clean.parse::<IpAddr>() {
        return is_disallowed_internal_ip(ip);
    }
    false
}

fn has_prefix_ci(haystack: &str, prefix: &str) -> bool {
    haystack
        .get(..prefix.len())
        .is_some_and(|p| p.eq_ignore_ascii_case(prefix))
}

fn parse_trusted_github_https(raw: &str) -> Option<Url> {
    let parsed = Url::parse(raw.trim()).ok()?;
    if !parsed.scheme().eq_ignore_ascii_case("https") {
        return None;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() || parsed.port().is_some() {
        return None;
    }
    Some(parsed)
}

fn is_github_release_cdn_host(host_lower: &str) -> bool {
    matches!(
        host_lower,
        "objects.githubusercontent.com"
            | "release-assets.githubusercontent.com"
            | "github-releases.githubusercontent.com"
    )
}

/// Validates that `url` points strictly to HTTPS official MHS or managed helper GitHub endpoints.
pub fn is_official_github_https_url(url: &str) -> bool {
    let Some(parsed) = parse_trusted_github_https(url) else {
        return false;
    };
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let host_lower = host.to_ascii_lowercase();
    let path = parsed.path();

    if host_lower == "github.com" {
        return has_prefix_ci(path, "/sshihabb007/mhs-download-manager/")
            || path.eq_ignore_ascii_case("/sshihabb007/mhs-download-manager")
            || has_prefix_ci(path, "/yt-dlp/")
            || has_prefix_ci(path, "/btbn/")
            || has_prefix_ci(path, "/gyand/")
            || has_prefix_ci(path, "/denoland/")
            || has_prefix_ci(path, "/mikf/");
    }
    if host_lower == "api.github.com" {
        return has_prefix_ci(path, "/repos/sshihabb007/mhs-download-manager/")
            || has_prefix_ci(path, "/repos/yt-dlp/")
            || has_prefix_ci(path, "/repos/btbn/")
            || has_prefix_ci(path, "/repos/denoland/")
            || has_prefix_ci(path, "/repos/mikf/");
    }
    is_github_release_cdn_host(&host_lower)
}

/// Validates that `url` points strictly to HTTPS official MHS release endpoints.
pub fn is_official_mhs_release_https_url(url: &str) -> bool {
    let Some(parsed) = parse_trusted_github_https(url) else {
        return false;
    };
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let host_lower = host.to_ascii_lowercase();
    let path = parsed.path();

    if host_lower == "github.com" {
        return has_prefix_ci(path, "/sshihabb007/mhs-download-manager/")
            || path.eq_ignore_ascii_case("/sshihabb007/mhs-download-manager");
    }
    if host_lower == "api.github.com" {
        return has_prefix_ci(path, "/repos/sshihabb007/mhs-download-manager/");
    }
    is_github_release_cdn_host(&host_lower)
}

/// Validates an external URL against control characters and the v1.2.4 scheme allowlist
/// (`http`, `https`, `mailto`, plus `ftp`, `ftps`, `magnet` when `allow_ftp_magnet` is `true`).
pub fn validate_external_uri(raw: &str, allow_ftp_magnet: bool) -> MhsResult<Url> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(MhsError::InvalidUrl("empty URL".into()));
    }
    if trimmed
        .chars()
        .any(|ch| (ch as u32) < 0x20 || ch as u32 == 0x7F)
    {
        return Err(MhsError::InvalidUrl(
            "URL contains control characters".into(),
        ));
    }

    let parsed = Url::parse(trimmed)?;
    let scheme = parsed.scheme();

    let allowed = if scheme.eq_ignore_ascii_case("http")
        || scheme.eq_ignore_ascii_case("https")
        || scheme.eq_ignore_ascii_case("mailto")
    {
        true
    } else {
        allow_ftp_magnet
            && (scheme.eq_ignore_ascii_case("ftp")
                || scheme.eq_ignore_ascii_case("ftps")
                || scheme.eq_ignore_ascii_case("magnet"))
    };

    if !allowed {
        return Err(MhsError::InvalidUrl(format!(
            "disallowed URL scheme: {scheme}"
        )));
    }

    if (scheme.eq_ignore_ascii_case("http")
        || scheme.eq_ignore_ascii_case("https")
        || scheme.eq_ignore_ascii_case("ftp")
        || scheme.eq_ignore_ascii_case("ftps"))
        && parsed.host_str().is_none_or(str::is_empty)
    {
        return Err(MhsError::InvalidUrl("URL missing host".into()));
    }

    Ok(parsed)
}
