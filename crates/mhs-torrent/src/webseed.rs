use std::io;
use std::time::Duration;

use mhs_core::error::{MhsError, MhsResult};
use mhs_core::path_safety::validate_relative_path_segments;
use mhs_core::ssrf::validate_external_uri;
use mhs_net::{HttpRequestSpec, MhsHttpClient};
use reqwest::Method;
use reqwest::header::{CONTENT_RANGE, HeaderMap};
use sha1::{Digest as _, Sha1};
use tokio_util::sync::CancellationToken;

use crate::bencode::hex_lower;
use crate::session::TorrentMetadata;

/// Maximum permitted BitTorrent piece allocation size (`64 MiB`).
pub const MAX_PIECE_BYTES: u64 = 64 * 1024 * 1024;
const WEBSEED_REQUEST_DEADLINE: Duration = Duration::from_secs(30);

fn validate_single_segment_for_url(raw: &str) -> MhsResult<String> {
    if raw.contains('/') || raw.contains('\\') {
        return Err(MhsError::PathUnsafe(format!(
            "unsafe path separator in WebSeed bundle name: {raw:?}"
        )));
    }
    let segs = validate_relative_path_segments(raw)?;
    if segs.len() != 1 {
        return Err(MhsError::PathUnsafe(format!(
            "invalid multi-segment WebSeed name: {raw:?}"
        )));
    }
    Ok(segs.into_iter().next().expect("single segment"))
}

/// Builds a BEP-19 GetRight HTTP WebSeed target URL for either a single-file or multi-file entry.
pub fn build_webseed_file_url(
    base_url: &str,
    torrent_name: &str,
    is_multi_file: bool,
    relative_path: &str,
) -> MhsResult<String> {
    let parsed = validate_external_uri(base_url, false)?;
    if !parsed.scheme().eq_ignore_ascii_case("http")
        && !parsed.scheme().eq_ignore_ascii_case("https")
    {
        return Err(MhsError::InvalidUrl(format!(
            "WebSeed URL must use http:// or https://: {base_url}"
        )));
    }

    if !is_multi_file {
        if base_url.trim_end().ends_with('/') {
            let safe_name = validate_single_segment_for_url(torrent_name)?;
            let mut out = parsed;
            if let Ok(mut segs) = out.path_segments_mut() {
                segs.pop_if_empty();
                segs.push(&safe_name);
            }
            return Ok(out.into());
        }
        return Ok(parsed.into());
    }

    let safe_bundle = if torrent_name.trim().is_empty() {
        None
    } else {
        Some(validate_single_segment_for_url(torrent_name)?)
    };
    let safe_segs = validate_relative_path_segments(relative_path)?;

    let mut out = parsed;
    {
        let mut segs = out
            .path_segments_mut()
            .map_err(|()| MhsError::InvalidUrl("WebSeed base URL cannot be a base".into()))?;
        segs.pop_if_empty();
        if let Some(ref bundle) = safe_bundle {
            segs.push(bundle);
        }
        for seg in safe_segs {
            segs.push(&seg);
        }
    }
    Ok(out.into())
}

fn validate_206_content_range(
    headers: &HeaderMap,
    expected_start: u64,
    expected_end: u64,
) -> MhsResult<()> {
    let raw_hdr = headers
        .get(CONTENT_RANGE)
        .ok_or_else(|| {
            MhsError::Io(io::Error::new(
                io::ErrorKind::InvalidData,
                "WebSeed HTTP 206 response missing Content-Range header",
            ))
        })?
        .to_str()
        .map_err(|_| {
            MhsError::Io(io::Error::new(
                io::ErrorKind::InvalidData,
                "WebSeed Content-Range header is not valid UTF-8",
            ))
        })?;
    let trimmed = raw_hdr.trim();
    let rest = trimmed
        .get(..6)
        .filter(|p| p.eq_ignore_ascii_case("bytes "))
        .map(|_| trimmed[6..].trim())
        .ok_or_else(|| {
            MhsError::Io(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unsupported WebSeed Content-Range unit: {raw_hdr:?}"),
            ))
        })?;
    let (span_part, complete_part) = rest.split_once('/').ok_or_else(|| {
        MhsError::Io(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("malformed WebSeed Content-Range header: {raw_hdr:?}"),
        ))
    })?;
    let complete_clean = complete_part.trim();
    if complete_clean != "*" {
        let total: u64 = complete_clean.parse().map_err(|_| {
            MhsError::Io(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid WebSeed Content-Range total: {raw_hdr:?}"),
            ))
        })?;
        if total <= expected_end {
            return Err(MhsError::Io(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "WebSeed Content-Range total {total} smaller than requested end {expected_end}"
                ),
            )));
        }
    }

    let (start_str, end_str) = span_part.trim().split_once('-').ok_or_else(|| {
        MhsError::Io(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("malformed WebSeed Content-Range span: {raw_hdr:?}"),
        ))
    })?;
    let got_start: u64 = start_str.trim().parse().map_err(|_| {
        MhsError::Io(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid WebSeed Content-Range start: {raw_hdr:?}"),
        ))
    })?;
    let got_end: u64 = end_str.trim().parse().map_err(|_| {
        MhsError::Io(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid WebSeed Content-Range end: {raw_hdr:?}"),
        ))
    })?;

    if got_start != expected_start || got_end != expected_end {
        return Err(MhsError::Io(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "WebSeed Content-Range mismatch: got bytes {got_start}-{got_end}, expected {expected_start}-{expected_end}"
            ),
        )));
    }
    Ok(())
}

async fn fetch_http_range_exact(
    client: &MhsHttpClient,
    target_url: &str,
    byte_start: u64,
    byte_end: u64,
    dest: &mut [u8],
    cancel: &CancellationToken,
) -> MhsResult<()> {
    let expected_len = dest.len();
    if expected_len == 0 {
        return Ok(());
    }
    if byte_end < byte_start
        || (byte_end - byte_start + 1) != u64::try_from(expected_len).unwrap_or(u64::MAX)
    {
        return Err(MhsError::Internal("invalid WebSeed byte range span".into()));
    }

    let mut spec = HttpRequestSpec::new(Method::GET, target_url);
    spec.range = Some((
        i64::try_from(byte_start).map_err(|_| MhsError::Internal("range start overflow".into()))?,
        Some(i64::try_from(byte_end).map_err(|_| MhsError::Internal("range end overflow".into()))?),
    ));

    let deadline = tokio::time::Instant::now() + WEBSEED_REQUEST_DEADLINE;
    let resp = tokio::select! {
        biased;
        () = cancel.cancelled() => return Err(MhsError::Cancelled),
        res = tokio::time::timeout_at(deadline, client.send(spec)) => match res {
            Ok(inner) => inner?,
            Err(_) => {
                return Err(MhsError::Io(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "WebSeed request exceeded deadline",
                )));
            }
        },
    };

    let status = resp.status().as_u16();
    let ok_status = status == 206 || (byte_start == 0 && status == 200);
    if !ok_status {
        return Err(MhsError::HttpStatus {
            status,
            message: format!("WebSeed rejected byte range {byte_start}-{byte_end}"),
        });
    }

    if status == 206 {
        validate_206_content_range(resp.headers(), byte_start, byte_end)?;
    }

    if let Some(cl) = resp.content_length()
        && status == 206
        && cl != expected_len as u64
    {
        return Err(MhsError::Io(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("WebSeed 206 Content-Length {cl} != expected {expected_len}"),
        )));
    }

    let mut resp = resp;
    let mut offset = 0usize;
    while offset < expected_len {
        let chunk_opt = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(MhsError::Cancelled),
            res = tokio::time::timeout_at(deadline, resp.chunk()) => match res {
                Ok(inner) => inner.map_err(|e| MhsError::Io(io::Error::other(e.to_string())))?,
                Err(_) => {
                    return Err(MhsError::Io(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "WebSeed chunk read exceeded cumulative deadline",
                    )));
                }
            },
        };
        let Some(chunk) = chunk_opt else {
            break;
        };
        let take = chunk.len().min(expected_len - offset);
        dest[offset..offset + take].copy_from_slice(&chunk[..take]);
        offset += take;
    }

    if offset != expected_len {
        return Err(MhsError::Io(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            format!("WebSeed returned {offset} bytes, expected {expected_len}"),
        )));
    }
    Ok(())
}

/// Fetches a single BitTorrent piece (`piece_index`) from a BEP-19 GetRight WebSeed via
/// `MhsHttpClient` (enforcing SSRF, proxy/SOCKS5, and VPN NIC `IP_UNICAST_IF`), and verifies SHA-1.
pub async fn fetch_webseed_piece(
    client: &MhsHttpClient,
    base_url: &str,
    meta: &TorrentMetadata,
    piece_index: usize,
    cancel: &CancellationToken,
) -> MhsResult<Vec<u8>> {
    if piece_index >= meta.piece_count {
        return Err(MhsError::Internal("piece index out of bounds".into()));
    }
    if meta.piece_length == 0 || meta.piece_length > MAX_PIECE_BYTES {
        return Err(MhsError::ArchiveUnsafe(format!(
            "unsupported piece length {} (must be 1..={MAX_PIECE_BYTES})",
            meta.piece_length
        )));
    }
    let piece_global_start = (piece_index as u64).saturating_mul(meta.piece_length);
    let remaining = meta.total_size_bytes.saturating_sub(piece_global_start);
    let piece_len_u64 = meta.piece_length.min(remaining);
    if piece_len_u64 == 0 || piece_len_u64 > MAX_PIECE_BYTES {
        return Err(MhsError::ArchiveUnsafe(format!(
            "piece byte length {piece_len_u64} exceeds {MAX_PIECE_BYTES} bound"
        )));
    }
    let piece_len = usize::try_from(piece_len_u64)
        .map_err(|_| MhsError::Internal("piece length exceeds usize".into()))?;
    let piece_global_end = piece_global_start + piece_len_u64;
    let mut buf = vec![0u8; piece_len];

    if !meta.is_multi_file {
        let url = build_webseed_file_url(base_url, &meta.name, false, "")?;
        fetch_http_range_exact(
            client,
            &url,
            piece_global_start,
            piece_global_end - 1,
            &mut buf,
            cancel,
        )
        .await?;
    } else {
        for fe in &meta.files {
            if fe.byte_offset_in_torrent >= piece_global_end {
                break;
            }
            if fe.size_bytes == 0 {
                continue;
            }
            let f_start = fe.byte_offset_in_torrent;
            let f_end = f_start.saturating_add(fe.size_bytes);
            let ov_start = piece_global_start.max(f_start);
            let ov_end = piece_global_end.min(f_end);
            if ov_end <= ov_start {
                continue;
            }
            let dst_off = (ov_start - piece_global_start) as usize;
            let span_len = (ov_end - ov_start) as usize;
            if fe.is_padding_file {
                buf[dst_off..dst_off + span_len].fill(0);
                continue;
            }
            let file_url = build_webseed_file_url(base_url, &meta.name, true, &fe.relative_path)?;
            fetch_http_range_exact(
                client,
                &file_url,
                ov_start - f_start,
                ov_end - f_start - 1,
                &mut buf[dst_off..dst_off + span_len],
                cancel,
            )
            .await?;
        }
    }

    let expected_off = piece_index * 20;
    let expected = meta
        .pieces_sha1
        .get(expected_off..expected_off + 20)
        .ok_or_else(|| MhsError::Internal("missing expected piece SHA-1".into()))?;
    let actual: [u8; 20] = Sha1::digest(&buf).into();
    if actual.as_slice() != expected {
        return Err(MhsError::ChecksumMismatch {
            algo: "SHA-1".into(),
            expected: hex_lower(expected),
            actual: hex_lower(&actual),
        });
    }

    Ok(buf)
}
