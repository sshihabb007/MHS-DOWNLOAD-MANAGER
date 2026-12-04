use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use mhs_core::error::{MhsError, MhsResult};

use crate::ebml::inspect_ebml_stream_metadata;
use crate::ensure_safe_path;

const EBML_MAGIC: [u8; 4] = [0x1A, 0x45, 0xDF, 0xA3];
const MAX_MP4_METADATA_BYTES: u64 = 128 * 1024 * 1024;
const MAX_STSD_ENTRIES: u32 = 1024;

/// Detected media container family.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ContainerKind {
    Mp4,
    Webm,
    #[default]
    Unknown,
}

/// Summary produced by [`inspect_media_file`] for container routing and DRM gating.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MediaInspection {
    pub container: ContainerKind,
    pub is_encrypted_drm: bool,
    pub has_video: bool,
    pub has_audio: bool,
}

/// Inspects a media file's container type, video/audio track presence, and DRM markers.
///
/// Fails closed on NTFS reparse points/junctions (`MhsError::PathUnsafe`) and oversized/malformed
/// container headers (`MhsError::MuxerError`).
pub fn inspect_media_file(path: &Path) -> MhsResult<MediaInspection> {
    ensure_safe_path(path)?;

    let mut file = File::open(path)?;
    let file_len = file.metadata()?.len();
    if file_len < 12 {
        return Ok(MediaInspection::default());
    }

    let mut magic = [0u8; 12];
    file.read_exact(&mut magic)?;

    if magic[..4] == EBML_MAGIC {
        file.seek(SeekFrom::Start(0))?;
        let ebml_info = inspect_ebml_stream_metadata(&mut file, file_len)?;
        return Ok(MediaInspection {
            container: ContainerKind::Webm,
            is_encrypted_drm: ebml_info.is_encrypted_drm,
            has_video: ebml_info.has_video,
            has_audio: ebml_info.has_audio,
        });
    }

    if matches!(
        &magic[4..8],
        b"ftyp" | b"moov" | b"styp" | b"sidx" | b"free"
    ) {
        file.seek(SeekFrom::Start(0))?;
        return inspect_mp4_stream(&mut file, file_len);
    }

    Ok(MediaInspection::default())
}

fn inspect_mp4_stream(file: &mut File, file_len: u64) -> MhsResult<MediaInspection> {
    let mut inspection = MediaInspection {
        container: ContainerKind::Mp4,
        ..MediaInspection::default()
    };

    let mut pos = 0u64;
    let mut seen_moov = false;
    let mut has_mvex = false;
    let mut seen_moof_after_moov = false;

    while pos + 8 <= file_len {
        file.seek(SeekFrom::Start(pos))?;
        let Some((box_size, box_type, hdr_len)) = read_iso_box_header(file, file_len - pos)? else {
            break;
        };
        let payload_size = box_size - hdr_len as u64;

        match &box_type {
            b"pssh" => {
                inspection.is_encrypted_drm = true;
            }
            b"moov" => {
                if payload_size > MAX_MP4_METADATA_BYTES {
                    return Err(MhsError::MuxerError(format!(
                        "MP4 moov box size ({payload_size} bytes) exceeds 128 MiB limit"
                    )));
                }
                let mut moov_buf = vec![0u8; payload_size as usize];
                file.read_exact(&mut moov_buf)?;
                inspect_moov_buf(&moov_buf, &mut inspection, &mut has_mvex);
                seen_moov = true;
            }
            b"moof" if !seen_moof_after_moov => {
                if payload_size > MAX_MP4_METADATA_BYTES {
                    return Err(MhsError::MuxerError(format!(
                        "MP4 moof box size ({payload_size} bytes) exceeds 128 MiB limit"
                    )));
                }
                let mut moof_buf = vec![0u8; payload_size as usize];
                file.read_exact(&mut moof_buf)?;
                if slice_contains_top_box(&moof_buf, b"pssh") {
                    inspection.is_encrypted_drm = true;
                }
                if seen_moov {
                    seen_moof_after_moov = true;
                }
            }
            b"mdat" if seen_moov && (!has_mvex || seen_moof_after_moov) => {
                break;
            }
            _ => {}
        }

        if inspection.is_encrypted_drm && seen_moov && inspection.has_video && inspection.has_audio
        {
            break;
        }
        pos = match pos.checked_add(box_size) {
            Some(next) if next > pos => next,
            _ => break,
        };
    }

    Ok(inspection)
}

fn read_iso_box_header(file: &mut File, max_rem: u64) -> MhsResult<Option<(u64, [u8; 4], usize)>> {
    if max_rem < 8 {
        return Ok(None);
    }
    let mut hdr = [0u8; 8];
    file.read_exact(&mut hdr)?;
    let size32 = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
    let box_type = [hdr[4], hdr[5], hdr[6], hdr[7]];

    if size32 == 1 {
        if max_rem < 16 {
            return Ok(None);
        }
        let mut ext = [0u8; 8];
        file.read_exact(&mut ext)?;
        let size64 = u64::from_be_bytes(ext);
        if size64 < 16 {
            return Ok(None);
        }
        let payload_size = size64 - 16;
        if (&box_type == b"moov" || &box_type == b"moof") && payload_size > MAX_MP4_METADATA_BYTES {
            return Err(MhsError::MuxerError(format!(
                "MP4 {} box size ({payload_size} bytes) exceeds 128 MiB limit",
                String::from_utf8_lossy(&box_type)
            )));
        }
        if size64 > max_rem {
            return Ok(None);
        }
        Ok(Some((size64, box_type, 16)))
    } else if size32 == 0 {
        if max_rem < 8 {
            return Ok(None);
        }
        Ok(Some((max_rem, box_type, 8)))
    } else {
        let size = size32 as u64;
        if size < 8 {
            return Ok(None);
        }
        let payload_size = size - 8;
        if (&box_type == b"moov" || &box_type == b"moof") && payload_size > MAX_MP4_METADATA_BYTES {
            return Err(MhsError::MuxerError(format!(
                "MP4 {} box size ({payload_size} bytes) exceeds 128 MiB limit",
                String::from_utf8_lossy(&box_type)
            )));
        }
        if size > max_rem {
            return Ok(None);
        }
        Ok(Some((size, box_type, 8)))
    }
}

fn read_iso_box_from_slice(buf: &[u8], off: usize) -> Option<(usize, [u8; 4], usize)> {
    let rem = buf.len().checked_sub(off)?;
    if rem < 8 {
        return None;
    }
    let size32 = u32::from_be_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]]);
    let box_type = [buf[off + 4], buf[off + 5], buf[off + 6], buf[off + 7]];

    if size32 == 1 {
        if rem < 16 {
            return None;
        }
        let size64 = u64::from_be_bytes(buf[off + 8..off + 16].try_into().ok()?);
        if size64 < 16 || size64 > rem as u64 {
            return None;
        }
        Some((size64 as usize, box_type, 16))
    } else if size32 == 0 {
        Some((rem, box_type, 8))
    } else {
        let size = size32 as usize;
        if size < 8 || size > rem {
            return None;
        }
        Some((size, box_type, 8))
    }
}

fn slice_contains_top_box(buf: &[u8], target: &[u8; 4]) -> bool {
    let mut off = 0usize;
    while let Some((box_len, box_type, _)) = read_iso_box_from_slice(buf, off) {
        if &box_type == target {
            return true;
        }
        off += box_len;
    }
    false
}

fn inspect_moov_buf(buf: &[u8], inspection: &mut MediaInspection, has_mvex: &mut bool) {
    let mut off = 0usize;
    while let Some((box_len, box_type, hdr_len)) = read_iso_box_from_slice(buf, off) {
        let payload = &buf[off + hdr_len..off + box_len];
        match &box_type {
            b"pssh" => inspection.is_encrypted_drm = true,
            b"mvex" => {
                *has_mvex = true;
                if slice_contains_top_box(payload, b"pssh") {
                    inspection.is_encrypted_drm = true;
                }
            }
            b"trak" => inspect_trak_buf(payload, inspection),
            _ => {}
        }
        off += box_len;
    }
}

fn inspect_trak_buf(buf: &[u8], inspection: &mut MediaInspection) {
    let mut off = 0usize;
    while let Some((box_len, box_type, hdr_len)) = read_iso_box_from_slice(buf, off) {
        if &box_type == b"mdia" {
            inspect_mdia_buf(&buf[off + hdr_len..off + box_len], inspection);
        }
        off += box_len;
    }
}

fn inspect_mdia_buf(buf: &[u8], inspection: &mut MediaInspection) {
    let mut off = 0usize;
    while let Some((box_len, box_type, hdr_len)) = read_iso_box_from_slice(buf, off) {
        let payload = &buf[off + hdr_len..off + box_len];
        if &box_type == b"hdlr" && payload.len() >= 12 {
            match &payload[8..12] {
                b"vide" => inspection.has_video = true,
                b"soun" => inspection.has_audio = true,
                _ => {}
            }
        } else if &box_type == b"minf" {
            inspect_minf_buf(payload, inspection);
        }
        off += box_len;
    }
}

fn inspect_minf_buf(buf: &[u8], inspection: &mut MediaInspection) {
    let mut off = 0usize;
    while let Some((box_len, box_type, hdr_len)) = read_iso_box_from_slice(buf, off) {
        if &box_type == b"stbl" {
            inspect_stbl_buf(&buf[off + hdr_len..off + box_len], inspection);
        }
        off += box_len;
    }
}

fn inspect_stbl_buf(buf: &[u8], inspection: &mut MediaInspection) {
    let mut off = 0usize;
    while let Some((box_len, box_type, hdr_len)) = read_iso_box_from_slice(buf, off) {
        if &box_type == b"stsd" {
            let payload = &buf[off + hdr_len..off + box_len];
            if payload.len() >= 16 {
                let entry_count =
                    u32::from_be_bytes([payload[4], payload[5], payload[6], payload[7]])
                        .min(MAX_STSD_ENTRIES);
                let mut e_off = 8usize;
                for _ in 0..entry_count {
                    let Some((entry_len, entry_fourcc, _)) =
                        read_iso_box_from_slice(payload, e_off)
                    else {
                        break;
                    };
                    if &entry_fourcc == b"encv" || &entry_fourcc == b"enca" {
                        inspection.is_encrypted_drm = true;
                    }
                    e_off += entry_len;
                }
            }
        }
        off += box_len;
    }
}
