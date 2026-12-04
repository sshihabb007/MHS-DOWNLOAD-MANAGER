use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::error::{MhsError, MhsResult};

const SANITIZE_FALLBACK: &str = "shihab_download.bin";

const WINDOWS_RESERVED_DEVICES: &[&str] = &[
    "CON",
    "PRN",
    "AUX",
    "NUL",
    "CLOCK$",
    "CONIN$",
    "CONOUT$",
    "COM1",
    "COM2",
    "COM3",
    "COM4",
    "COM5",
    "COM6",
    "COM7",
    "COM8",
    "COM9",
    "COM\u{00B9}",
    "COM\u{00B2}",
    "COM\u{00B3}",
    "LPT1",
    "LPT2",
    "LPT3",
    "LPT4",
    "LPT5",
    "LPT6",
    "LPT7",
    "LPT8",
    "LPT9",
    "LPT\u{00B9}",
    "LPT\u{00B2}",
    "LPT\u{00B3}",
];

fn is_reserved_device_token(token: &str) -> bool {
    let upper = token.to_ascii_uppercase();
    WINDOWS_RESERVED_DEVICES.contains(&upper.as_str())
}

fn is_invalid_windows_filename_char(ch: char) -> bool {
    let code = ch as u32;
    code < 0x20
        || code == 0x7F
        || matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
}

/// Checks whether a filename or path segment matches a reserved Windows DOS device name,
/// including superscripts (`COM¹..³`, `LPT¹..³`), trailing spaces/dots, and dotted stems.
pub fn is_windows_reserved_device_name(name: &str) -> bool {
    if name.trim().is_empty() {
        return false;
    }
    let trimmed = name.trim().trim_end_matches(['.', ' ']);
    if trimmed.is_empty() {
        return false;
    }
    if is_reserved_device_token(trimmed) {
        return true;
    }
    if let Some(first_dot) = trimmed.find('.')
        && first_dot > 0
    {
        let first_stem = trimmed[..first_dot].trim_end_matches(' ');
        if is_reserved_device_token(first_stem) {
            return true;
        }
    }
    if let Some(last_dot) = trimmed.rfind('.')
        && last_dot > 0
    {
        let last_stem = trimmed[..last_dot].trim_end_matches(' ');
        if is_reserved_device_token(last_stem) {
            return true;
        }
    }
    false
}

/// Sanitizes an untrusted filename for Windows NTFS/FAT storage, preserving up to 160 chars
/// (keeping extensions `<= 24` chars) and guarding against reserved DOS device names.
pub fn sanitize_file_name(raw: &str) -> String {
    if raw.trim().is_empty() {
        return SANITIZE_FALLBACK.to_string();
    }

    let trimmed = raw.trim().trim_matches(|c| c == '"' || c == '\'');
    let mut sanitized = String::with_capacity(trimmed.len());
    for ch in trimmed.chars() {
        if is_invalid_windows_filename_char(ch) {
            sanitized.push('_');
        } else {
            sanitized.push(ch);
        }
    }

    let mut cleaned = sanitized.trim().trim_end_matches(['.', ' ']).to_string();

    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        return SANITIZE_FALLBACK.to_string();
    }

    if is_windows_reserved_device_name(&cleaned) {
        cleaned.insert(0, '_');
    }

    if cleaned.chars().count() > 160 {
        let mut ext = match cleaned.rfind('.') {
            Some(dot_idx) => &cleaned[dot_idx..],
            None => "",
        };
        if ext.chars().count() > 24 {
            ext = "";
        }
        let stem = if ext.is_empty() {
            cleaned.as_str()
        } else {
            &cleaned[..cleaned.len() - ext.len()]
        };
        let ext_chars = ext.chars().count();
        let max_stem_len = 160usize.saturating_sub(ext_chars).max(16);
        let stem_truncated: String = stem.chars().take(max_stem_len).collect();
        let combined = format!("{}{}", stem_truncated.trim_end_matches(['.', ' ']), ext);
        cleaned = combined.trim_end_matches(['.', ' ']).to_string();

        if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
            return SANITIZE_FALLBACK.to_string();
        }
        if is_windows_reserved_device_name(&cleaned) {
            cleaned.insert(0, '_');
        }
    }

    cleaned
}

/// Strips the Windows verbatim path prefix `\\?\` ONLY when not `\\?\UNC\`.
pub fn strip_verbatim_prefix(path: &str) -> &str {
    if let Some(rest) = path.strip_prefix(r"\\?\") {
        let is_unc = rest
            .get(..4)
            .is_some_and(|p| p.eq_ignore_ascii_case(r"unc\"));
        if !is_unc {
            return rest;
        }
    }
    path
}

/// Returns `true` if `raw` is empty, a UNC path (`\\` / `//`), device path (`\\?\`, `\\.\`),
/// or a remote `file://server/share` UNC URI.
pub fn is_unc_or_device_path(raw: &str) -> bool {
    if raw.trim().is_empty() {
        return true;
    }
    let t = raw.trim().trim_matches('"');
    if t.starts_with(r"\\") || t.starts_with("//") {
        return true;
    }
    if let Ok(parsed) = url::Url::parse(t)
        && parsed.scheme().eq_ignore_ascii_case("file")
        && let Some(host) = parsed.host_str()
        && !host.is_empty()
        && !host.eq_ignore_ascii_case("localhost")
    {
        return true;
    }
    false
}

/// Validates every relative path segment against traversal, ADS (`:`), control chars,
/// trailing `.`/` `, invalid Windows filename characters, and reserved DOS device names.
pub fn validate_relative_path_segments(rel: &str) -> MhsResult<Vec<String>> {
    if rel.trim().is_empty() {
        return Err(MhsError::PathUnsafe("empty relative path".into()));
    }
    for ch in rel.chars() {
        let code = ch as u32;
        if code < 0x20 || code == 0x7F || ch == ':' {
            return Err(MhsError::PathUnsafe(format!(
                "disallowed character in relative path: {rel:?}"
            )));
        }
    }
    if rel.starts_with('/') || rel.starts_with('\\') {
        return Err(MhsError::PathUnsafe(format!(
            "leading path separator rejected: {rel:?}"
        )));
    }

    let mut safe_parts = Vec::new();
    for seg in rel.split(['/', '\\']) {
        if seg.is_empty() {
            continue;
        }
        if seg.trim().is_empty() || seg == "." || seg == ".." {
            return Err(MhsError::PathUnsafe(format!(
                "invalid relative segment {seg:?} in {rel:?}"
            )));
        }
        if seg.ends_with('.') || seg.ends_with(' ') {
            return Err(MhsError::PathUnsafe(format!(
                "segment ends with dot or space: {seg:?}"
            )));
        }
        if seg.chars().any(is_invalid_windows_filename_char) {
            return Err(MhsError::PathUnsafe(format!(
                "invalid Windows filename character in segment: {seg:?}"
            )));
        }
        if is_windows_reserved_device_name(seg) {
            return Err(MhsError::ReservedDeviceName(seg.to_string()));
        }
        safe_parts.push(seg.to_string());
    }

    if safe_parts.is_empty() {
        return Err(MhsError::PathUnsafe("no path segments found".into()));
    }
    Ok(safe_parts)
}

/// Resolves `rel` strictly beneath `root`, failing closed on traversal or unsafe segments.
pub fn resolve_path_strictly_under_root(root: &Path, rel: &str) -> MhsResult<PathBuf> {
    let root_raw = root
        .to_str()
        .ok_or_else(|| MhsError::PathUnsafe("non-UTF-8 root path".into()))?;
    if root_raw.trim().is_empty() || root_raw.contains('\0') {
        return Err(MhsError::PathUnsafe("invalid extraction root path".into()));
    }

    let root_no_verbatim = Path::new(strip_verbatim_prefix(root_raw.trim()));
    let abs_root = std::path::absolute(root_no_verbatim)
        .map_err(|e| MhsError::PathUnsafe(format!("failed to normalize root path: {e}")))?;
    let norm_root_str = abs_root
        .to_str()
        .map(strip_verbatim_prefix)
        .ok_or_else(|| MhsError::PathUnsafe("non-UTF-8 normalized root path".into()))?;
    let norm_root = PathBuf::from(norm_root_str);

    let segments = validate_relative_path_segments(rel)?;
    let mut resolved = norm_root.clone();
    for seg in &segments {
        resolved.push(seg);
    }

    if !resolved.starts_with(&norm_root) || resolved == norm_root {
        return Err(MhsError::PathUnsafe(format!(
            "resolved path escapes root: {}",
            resolved.display()
        )));
    }

    Ok(resolved)
}

/// Computes the 32-character Chromium unpacked extension ID (`'a'..='p'`) matching
/// `ShihabProcessAndPathSafety.ComputeChromiumUnpackedExtensionId`.
pub fn compute_chromium_unpacked_ext_id(dir_path: &str) -> String {
    let stripped = strip_verbatim_prefix(dir_path.trim());
    let replaced = stripped.replace('/', "\\");

    // Collapse `.` and `..` lexically without querying disk or altering case.
    let mut prefix_root: Option<String> = None;
    let mut stack: Vec<&str> = Vec::new();
    let mut iter = replaced.split('\\').peekable();

    if let Some(first) = iter.peek().copied() {
        let bytes = first.as_bytes();
        if bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            let mut drive = first.to_string();
            if bytes[0].is_ascii_lowercase() {
                drive = format!("{}:", (bytes[0] as char).to_ascii_uppercase());
            }
            prefix_root = Some(drive);
            iter.next();
        }
    }

    for seg in iter {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            let _ = stack.pop();
        } else {
            stack.push(seg);
        }
    }

    let mut norm = match prefix_root {
        Some(drive) => {
            if stack.is_empty() {
                drive
            } else {
                format!("{drive}\\{}", stack.join("\\"))
            }
        }
        None => {
            if replaced.starts_with(r"\\") {
                format!("\\\\{}", stack.join("\\"))
            } else {
                stack.join("\\")
            }
        }
    };
    norm = norm.trim_end_matches(['\\', '/']).to_string();

    let mut utf16_le = Vec::with_capacity(norm.len() * 2);
    for unit in norm.encode_utf16() {
        utf16_le.extend_from_slice(&unit.to_le_bytes());
    }

    let digest = Sha256::digest(&utf16_le);
    let mut out = String::with_capacity(32);
    for &b in &digest[..16] {
        out.push((b'a' + (b >> 4)) as char);
        out.push((b'a' + (b & 0x0F)) as char);
    }
    out
}
