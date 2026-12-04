use std::collections::HashSet;
use std::io::ErrorKind;

use mhs_core::error::{MhsError, MhsResult};
use mhs_core::serde_compat::strip_utf8_bom;
use mhs_core::ssrf::validate_external_uri;

/// Maximum accepted `.ef2` / link-import payload size (16 MiB).
pub const MAX_EF2_BYTES: usize = 16 * 1024 * 1024;

/// Parsed IDM `.ef2` download entry (`< url / referer: / cookie: / User-Agent: >`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ef2Entry {
    pub url: String,
    pub referer: String,
    pub cookie: String,
    pub user_agent: String,
}

fn is_allowed_ef2_url(raw: &str) -> bool {
    let Ok(parsed) = validate_external_uri(raw, true) else {
        return false;
    };
    let scheme = parsed.scheme();
    scheme.eq_ignore_ascii_case("http")
        || scheme.eq_ignore_ascii_case("https")
        || scheme.eq_ignore_ascii_case("ftp")
        || scheme.eq_ignore_ascii_case("ftps")
        || (scheme.eq_ignore_ascii_case("magnet")
            && raw
                .trim()
                .get(..8)
                .is_some_and(|p| p.eq_ignore_ascii_case("magnet:?")))
}

fn has_download_scheme_prefix(line: &str) -> bool {
    let check = |prefix: &str| {
        line.get(..prefix.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(prefix))
    };
    check("http://")
        || check("https://")
        || check("ftp://")
        || check("ftps://")
        || check("magnet:?")
}

fn strip_ci_prefix<'a>(line: &'a str, prefix: &str) -> Option<&'a str> {
    if line
        .get(..prefix.len())
        .is_some_and(|p| p.eq_ignore_ascii_case(prefix))
    {
        Some(&line[prefix.len()..])
    } else {
        None
    }
}

fn sanitize_ef2_metadata(s: &str) -> String {
    s.chars()
        .filter(|&ch| ch >= '\x20' && ch != '\x7F')
        .collect::<String>()
        .trim()
        .to_string()
}

fn decode_basic_html_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
}

fn extract_embedded_urls(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let rest = &line[i..];
        let matched_prefix = ["https://", "http://", "ftps://", "ftp://", "magnet:?"]
            .into_iter()
            .any(|p| {
                rest.get(..p.len())
                    .is_some_and(|s| s.eq_ignore_ascii_case(p))
            });
        if matched_prefix {
            let mut end = i;
            while end < line.len() {
                let Some(ch) = line[end..].chars().next() else {
                    break;
                };
                if ch.is_whitespace() || matches!(ch, '<' | '>' | '"' | '\'' | '`' | ')' | ']') {
                    break;
                }
                end += ch.len_utf8();
            }
            let raw_tok = line[i..end].trim_end_matches(['.', ',', ';']);
            let decoded = decode_basic_html_entities(raw_tok);
            if !decoded.is_empty() {
                out.push(decoded);
            }
            i = end;
        } else if let Some(ch) = rest.chars().next() {
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

/// Parses IDM `.ef2` `< ... >` blocks (and bare embedded URLs outside blocks) with a 16 MiB cap,
/// UTF-8 BOM stripping, case-insensitive URL deduplication, and strict `http`/`https`/`ftp`/`ftps`/`magnet` filtering.
///
/// Rejects `file://`, `javascript:`, `mailto:`, `data:`, and all other non-download schemes.
pub fn parse_ef2(bytes: &[u8]) -> MhsResult<Vec<Ef2Entry>> {
    if bytes.len() > MAX_EF2_BYTES {
        return Err(MhsError::Io(std::io::Error::new(
            ErrorKind::InvalidData,
            format!("EF2 input exceeds {MAX_EF2_BYTES} byte limit"),
        )));
    }

    let clean = strip_utf8_bom(bytes);
    let text = std::str::from_utf8(clean)
        .map_err(|e| MhsError::Io(std::io::Error::new(ErrorKind::InvalidData, e)))?;
    if text.trim().is_empty() {
        return Ok(Vec::new());
    }

    let mut entries = Vec::new();
    let mut seen_urls: HashSet<String> = HashSet::new();
    let mut inside_block = false;
    let mut current: Option<Ef2Entry> = None;

    for raw_line in text.split(['\r', '\n']) {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if line == "<" {
            inside_block = true;
            current = Some(Ef2Entry::default());
            continue;
        }
        if line == ">" {
            if let Some(entry) = current.take()
                && !entry.url.is_empty()
                && is_allowed_ef2_url(&entry.url)
                && seen_urls.insert(entry.url.to_ascii_lowercase())
            {
                entries.push(entry);
            }
            inside_block = false;
            continue;
        }

        if inside_block {
            if let Some(ref mut entry) = current {
                if has_download_scheme_prefix(line) {
                    entry.url = line.to_string();
                } else if let Some(val) = strip_ci_prefix(line, "referer:") {
                    entry.referer = sanitize_ef2_metadata(val);
                } else if let Some(val) = strip_ci_prefix(line, "cookie:") {
                    entry.cookie = sanitize_ef2_metadata(val);
                } else if let Some(val) = strip_ci_prefix(line, "user-agent:") {
                    entry.user_agent = sanitize_ef2_metadata(val);
                }
            }
        } else {
            for candidate in extract_embedded_urls(line) {
                if is_allowed_ef2_url(&candidate)
                    && seen_urls.insert(candidate.to_ascii_lowercase())
                {
                    entries.push(Ef2Entry {
                        url: candidate,
                        ..Default::default()
                    });
                }
            }
        }
    }

    Ok(entries)
}

/// Serializes allowed [`Ef2Entry`] items to IDM `.ef2` `< ... >` format, omitting disallowed schemes
/// or URLs with control characters and sanitizing ASCII control characters from metadata lines.
pub fn export_ef2(entries: &[Ef2Entry]) -> String {
    let mut out = String::new();
    for entry in entries {
        let clean_url = entry.url.trim();
        if clean_url.is_empty() || !is_allowed_ef2_url(clean_url) {
            continue;
        }
        out.push_str("<\r\n");
        out.push_str(clean_url);
        out.push_str("\r\n");

        let referer = sanitize_ef2_metadata(&entry.referer);
        if !referer.is_empty() {
            out.push_str("referer: ");
            out.push_str(&referer);
            out.push_str("\r\n");
        }

        let cookie = sanitize_ef2_metadata(&entry.cookie);
        if !cookie.is_empty() {
            out.push_str("cookie: ");
            out.push_str(&cookie);
            out.push_str("\r\n");
        }

        let ua = sanitize_ef2_metadata(&entry.user_agent);
        if !ua.is_empty() {
            out.push_str("User-Agent: ");
            out.push_str(&ua);
            out.push_str("\r\n");
        }

        out.push_str(">\r\n");
    }
    out
}
