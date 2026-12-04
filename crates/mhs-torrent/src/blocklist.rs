use std::io::Read as _;
use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;

use flate2::read::GzDecoder;
use mhs_core::error::{MhsError, MhsResult};
use mhs_core::path_safety::is_unc_or_device_path;
use mhs_net::MhsHttpClient;
use mhs_win32::has_reparse_point_in_path;
use reqwest::Method;

/// Maximum raw or decompressed peer blocklist payload size (`64 MiB`).
pub const MAX_BLOCKLIST_BYTES: usize = 64 * 1024 * 1024;

/// Inclusive IPv4 address interval `[start, end]` stored in host byte order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct IpRange {
    pub start: u32,
    pub end: u32,
}

/// Sorted, disjoint, merged IPv4 peer blocklist supporting `O(log N)` membership checks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PeerBlocklist {
    ranges: Vec<IpRange>,
}

impl PeerBlocklist {
    /// Creates an empty peer blocklist.
    pub fn new() -> Self {
        Self { ranges: Vec::new() }
    }

    /// Parses P2P (`Name:a.b.c.d-e.f.g.h`), eMule (`001.002.003.000 - 001.002.003.255 , 000 , desc`),
    /// and CIDR (`10.20.0.0/16`) formats, transparently decompressing `.gz` (bounded to `64 MiB`).
    pub fn parse_bytes(raw: &[u8]) -> MhsResult<Self> {
        if raw.len() > MAX_BLOCKLIST_BYTES {
            return Err(MhsError::ArchiveUnsafe(format!(
                "blocklist exceeds {MAX_BLOCKLIST_BYTES} byte limit"
            )));
        }
        if raw.is_empty() {
            return Ok(Self::new());
        }

        let owned_decompressed: Vec<u8>;
        let text_bytes: &[u8] = if raw.len() >= 2 && raw[0] == 0x1F && raw[1] == 0x8B {
            let mut decoder = GzDecoder::new(raw).take((MAX_BLOCKLIST_BYTES + 1) as u64);
            let mut buf = Vec::new();
            decoder
                .read_to_end(&mut buf)
                .map_err(|e| MhsError::ArchiveUnsafe(format!("invalid gzip blocklist: {e}")))?;
            if buf.len() > MAX_BLOCKLIST_BYTES {
                return Err(MhsError::ArchiveUnsafe(format!(
                    "decompressed blocklist exceeds {MAX_BLOCKLIST_BYTES} byte limit"
                )));
            }
            owned_decompressed = buf;
            &owned_decompressed
        } else {
            raw
        };

        let raw_text = String::from_utf8_lossy(text_bytes);
        let mut parsed = Vec::new();

        for raw_line in raw_text.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with("//") {
                continue;
            }
            if let Some(range) = parse_blocklist_line(line) {
                parsed.push(range);
            }
        }

        parsed.sort();
        let mut merged: Vec<IpRange> = Vec::with_capacity(parsed.len());
        for cur in parsed {
            if let Some(last) = merged.last_mut()
                && u64::from(cur.start) <= u64::from(last.end) + 1
            {
                if cur.end > last.end {
                    last.end = cur.end;
                }
                continue;
            }
            merged.push(cur);
        }

        Ok(Self { ranges: merged })
    }

    /// Loads and parses a local blocklist file after UNC/device and reparse-point checks.
    pub fn load_from_path(path: &Path) -> MhsResult<Self> {
        let raw_str = path
            .to_str()
            .ok_or_else(|| MhsError::PathUnsafe("non-UTF-8 blocklist path".into()))?;
        if is_unc_or_device_path(raw_str) || has_reparse_point_in_path(path) {
            return Err(MhsError::PathUnsafe(format!(
                "unsafe or reparse-point blocklist path: {}",
                path.display()
            )));
        }
        let meta = std::fs::metadata(path)?;
        if meta.len() > MAX_BLOCKLIST_BYTES as u64 {
            return Err(MhsError::ArchiveUnsafe(format!(
                "blocklist file exceeds {MAX_BLOCKLIST_BYTES} byte limit"
            )));
        }
        let bytes = std::fs::read(path)?;
        Self::parse_bytes(&bytes)
    }

    /// Loads a blocklist from an `http(s)://` URL (via `MhsHttpClient`) or local file path.
    pub async fn load_from_source(
        source: &str,
        http_client: Option<&MhsHttpClient>,
    ) -> MhsResult<Self> {
        let trimmed = source.trim().trim_matches('"');
        if trimmed.is_empty() {
            return Ok(Self::new());
        }
        if trimmed
            .get(..7)
            .is_some_and(|p| p.eq_ignore_ascii_case("http://"))
            || trimmed
                .get(..8)
                .is_some_and(|p| p.eq_ignore_ascii_case("https://"))
        {
            let client = http_client.ok_or_else(|| {
                MhsError::Internal("HTTP client required to fetch remote blocklist".into())
            })?;
            let resp = client
                .send(mhs_net::HttpRequestSpec::new(Method::GET, trimmed))
                .await?;
            if !resp.status().is_success() {
                return Err(MhsError::HttpStatus {
                    status: resp.status().as_u16(),
                    message: "failed to fetch peer blocklist".into(),
                });
            }
            if let Some(cl) = resp.content_length()
                && cl > MAX_BLOCKLIST_BYTES as u64
            {
                return Err(MhsError::ArchiveUnsafe(format!(
                    "remote blocklist exceeds {MAX_BLOCKLIST_BYTES} byte limit"
                )));
            }
            let mut out = Vec::new();
            let mut resp = resp;
            while let Some(chunk) = resp
                .chunk()
                .await
                .map_err(|e| MhsError::Io(std::io::Error::other(e.to_string())))?
            {
                if out.len().saturating_add(chunk.len()) > MAX_BLOCKLIST_BYTES {
                    return Err(MhsError::ArchiveUnsafe(format!(
                        "remote blocklist exceeds {MAX_BLOCKLIST_BYTES} byte limit"
                    )));
                }
                out.extend_from_slice(&chunk);
            }
            return Self::parse_bytes(&out);
        }

        Self::load_from_path(Path::new(trimmed))
    }

    /// Checks in `O(log N)` time whether `ip` (including IPv4-mapped IPv6) falls in any blocked range.
    pub fn is_blocked(&self, ip: IpAddr) -> bool {
        let v4 = match ip {
            IpAddr::V4(v4) => v4,
            IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
                Some(mapped) => mapped,
                None => return false,
            },
        };
        let target = u32::from(v4);
        self.ranges
            .binary_search_by(|r| {
                if target < r.start {
                    std::cmp::Ordering::Greater
                } else if target > r.end {
                    std::cmp::Ordering::Less
                } else {
                    std::cmp::Ordering::Equal
                }
            })
            .is_ok()
    }

    /// Returns the number of merged disjoint intervals.
    pub fn len(&self) -> usize {
        self.ranges.len()
    }

    /// Returns `true` if no blocked intervals are loaded.
    pub fn is_empty(&self) -> bool {
        self.ranges.is_empty()
    }

    /// Returns the sorted disjoint interval slice.
    pub fn intervals(&self) -> &[IpRange] {
        &self.ranges
    }
}

fn parse_blocklist_line(line: &str) -> Option<IpRange> {
    let range_spec = if let Some(comma) = line.find(',')
        && let Some(dash) = line.find('-')
        && dash < comma
    {
        // eMule format: "001.002.003.000 - 001.002.003.255 , 000 , Description"
        line[..comma].trim()
    } else if let Some(colon) = line.rfind(':') {
        // P2P format: "Name:1.2.3.0-1.2.3.255" or "Name:10.20.0.0/16"
        line[colon + 1..].trim()
    } else {
        line
    };

    if let Some((a_str, b_str)) = range_spec.split_once('-') {
        let a = parse_ipv4_u32(a_str)?;
        let b = parse_ipv4_u32(b_str)?;
        return Some(IpRange {
            start: a.min(b),
            end: a.max(b),
        });
    }

    if let Some((ip_str, prefix_str)) = range_spec.split_once('/') {
        let ip_val = parse_ipv4_u32(ip_str)?;
        let prefix: u32 = prefix_str.trim().parse().ok()?;
        if prefix > 32 {
            return None;
        }
        let mask = if prefix == 0 {
            0u32
        } else {
            u32::MAX << (32 - prefix)
        };
        let start = ip_val & mask;
        let end = start | !mask;
        return Some(IpRange { start, end });
    }

    None
}

/// Parses dotted-quad IPv4 supporting eMule zero-padded decimal octets (`"001.002.003.004"`).
fn parse_ipv4_u32(text: &str) -> Option<u32> {
    let clean = text.trim();
    if let Ok(ip) = clean.parse::<Ipv4Addr>() {
        return Some(u32::from(ip));
    }
    let mut octs = clean.split('.');
    let mut acc = 0u32;
    for _ in 0..4 {
        let part = octs.next()?.trim();
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let val: u8 = part.parse().ok()?;
        acc = (acc << 8) | u32::from(val);
    }
    if octs.next().is_some() {
        return None;
    }
    Some(acc)
}
