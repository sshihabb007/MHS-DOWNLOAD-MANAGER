use std::fs::{self, File};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use mhs_core::error::MhsError;
use mhs_muxer::detect::{ContainerKind, MediaInspection, inspect_media_file};
use mhs_muxer::ebml::{MAX_MUXER_SAMPLES_PER_TRACK, parse_ebml_index};
use mhs_muxer::isobmff::{
    IsoParsedMedia, IsoSampleRecord, MAX_METADATA_BUFFER_BYTES, MAX_PENDING_MOOF_TOTAL_BYTES,
    MuxOutcome, MuxStrategy, mux_isobmff_to_faststart_mp4, mux_media_auto,
    mux_mp4_video_with_webm_opus_to_mp4, parse_isobmff_tracks,
};

// ---------------------------------------------------------------------------
// Synthetic ISO-BMFF & EBML Builders for Tests
// ---------------------------------------------------------------------------

fn iso_box(fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let total = (8 + payload.len()) as u32;
    let mut out = Vec::with_capacity(total as usize);
    out.extend_from_slice(&total.to_be_bytes());
    out.extend_from_slice(fourcc);
    out.extend_from_slice(payload);
    out
}

fn iso_full_box(fourcc: &[u8; 4], version: u8, flags: u32, payload: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(4 + payload.len());
    body.push(version);
    body.push(((flags >> 16) & 0xFF) as u8);
    body.push(((flags >> 8) & 0xFF) as u8);
    body.push((flags & 0xFF) as u8);
    body.extend_from_slice(payload);
    iso_box(fourcc, &body)
}

fn ftyp_box() -> Vec<u8> {
    iso_box(b"ftyp", b"isom\x00\x00\x02\x00isomiso2avc1mp41")
}

fn build_tkhd(track_id: u32, width: u16, height: u16) -> Vec<u8> {
    let mut p = vec![0u8; 80];
    p[8..12].copy_from_slice(&track_id.to_be_bytes());
    p[72..76].copy_from_slice(&((width as u32) << 16).to_be_bytes());
    p[76..80].copy_from_slice(&((height as u32) << 16).to_be_bytes());
    iso_full_box(b"tkhd", 0, 3, &p)
}

fn build_mdhd(timescale: u32, duration: u32) -> Vec<u8> {
    let mut p = vec![0u8; 20];
    p[8..12].copy_from_slice(&timescale.to_be_bytes());
    p[12..16].copy_from_slice(&duration.to_be_bytes());
    p[16..18].copy_from_slice(&0x55C4u16.to_be_bytes());
    iso_full_box(b"mdhd", 0, 0, &p)
}

fn build_hdlr(handler: &[u8; 4]) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&0u32.to_be_bytes());
    p.extend_from_slice(handler);
    p.extend_from_slice(&[0u8; 12]);
    p.extend_from_slice(b"Handler\0");
    iso_full_box(b"hdlr", 0, 0, &p)
}

fn build_video_stsd(
    fourcc: &[u8; 4],
    width: u16,
    height: u16,
    extra_box: Option<&[u8]>,
) -> Vec<u8> {
    let mut entry = Vec::new();
    entry.extend_from_slice(&[0u8; 6]); // reserved
    entry.extend_from_slice(&1u16.to_be_bytes()); // data_ref_idx
    entry.extend_from_slice(&[0u8; 16]); // pre_defined + reserved
    entry.extend_from_slice(&width.to_be_bytes());
    entry.extend_from_slice(&height.to_be_bytes());
    entry.extend_from_slice(&0x0048_0000u32.to_be_bytes()); // horizres
    entry.extend_from_slice(&0x0048_0000u32.to_be_bytes()); // vertres
    entry.extend_from_slice(&0u32.to_be_bytes());
    entry.extend_from_slice(&1u16.to_be_bytes());
    entry.extend_from_slice(&[0u8; 32]); // compressorname
    entry.extend_from_slice(&0x0018u16.to_be_bytes()); // depth
    entry.extend_from_slice(&(-1i16).to_be_bytes());
    if let Some(extra) = extra_box {
        entry.extend_from_slice(extra);
    }
    let sample_entry = iso_box(fourcc, &entry);
    let mut stsd = Vec::new();
    stsd.extend_from_slice(&1u32.to_be_bytes());
    stsd.extend_from_slice(&sample_entry);
    iso_full_box(b"stsd", 0, 0, &stsd)
}

fn build_esds_box(asc: &[u8]) -> Vec<u8> {
    let mut esds = Vec::new();
    esds.push(0x03);
    esds.push((20 + asc.len()) as u8);
    esds.extend_from_slice(&1u16.to_be_bytes()); // ES_ID
    esds.push(0x00); // flags

    esds.push(0x04);
    esds.push((13 + 2 + asc.len()) as u8);
    esds.push(0x40); // MPEG-4 Audio
    esds.push(0x15); // AudioStream
    esds.extend_from_slice(&[0x00, 0x06, 0x00]); // bufferSizeDB
    esds.extend_from_slice(&128_000u32.to_be_bytes());
    esds.extend_from_slice(&128_000u32.to_be_bytes());

    esds.push(0x05);
    esds.push(asc.len() as u8);
    esds.extend_from_slice(asc);

    iso_full_box(b"esds", 0, 0, &esds)
}

fn build_audio_stsd(
    fourcc: &[u8; 4],
    channels: u16,
    sample_rate: u32,
    asc: Option<&[u8]>,
) -> Vec<u8> {
    let mut entry = Vec::new();
    entry.extend_from_slice(&[0u8; 6]); // reserved
    entry.extend_from_slice(&1u16.to_be_bytes()); // data_ref_idx
    entry.extend_from_slice(&[0u8; 8]); // reserved
    entry.extend_from_slice(&channels.to_be_bytes());
    entry.extend_from_slice(&16u16.to_be_bytes()); // samplesize
    entry.extend_from_slice(&0u32.to_be_bytes());
    entry.extend_from_slice(&(sample_rate << 16).to_be_bytes());
    if let Some(asc_bytes) = asc {
        entry.extend_from_slice(&build_esds_box(asc_bytes));
    }
    let sample_entry = iso_box(fourcc, &entry);
    let mut stsd = Vec::new();
    stsd.extend_from_slice(&1u32.to_be_bytes());
    stsd.extend_from_slice(&sample_entry);
    iso_full_box(b"stsd", 0, 0, &stsd)
}

struct ProgTrackSpec<'a> {
    track_id: u32,
    is_video: bool,
    timescale: u32,
    width: u16,
    height: u16,
    stsd_box: Vec<u8>,
    samples: &'a [(Vec<u8>, u32, i32, bool)], // (payload, duration, cts_offset, is_sync)
    samples_per_chunk: usize,
}

fn write_progressive_mp4(path: &Path, tracks: &[ProgTrackSpec<'_>], moov_after_mdat: bool) {
    let ftyp = ftyp_box();
    let mut mdat_payload = Vec::new();
    let mut per_track_chunks: Vec<Vec<(u64, usize)>> = Vec::new();

    for t in tracks {
        let mut chunks = Vec::new();
        let spc = t.samples_per_chunk.max(1);
        for chunk in t.samples.chunks(spc) {
            let rel_off = mdat_payload.len() as u64;
            for (payload, _, _, _) in chunk {
                mdat_payload.extend_from_slice(payload);
            }
            chunks.push((rel_off, chunk.len()));
        }
        per_track_chunks.push(chunks);
    }

    let build_moov = |mdat_data_start: u64| -> Vec<u8> {
        let mut moov_inner = Vec::new();
        for (ti, t) in tracks.iter().enumerate() {
            let total_dur: u32 = t.samples.iter().map(|s| s.1).sum();
            let tkhd = build_tkhd(t.track_id, t.width, t.height);
            let mdhd = build_mdhd(t.timescale, total_dur);
            let hdlr = build_hdlr(if t.is_video { b"vide" } else { b"soun" });

            let mut stts_p = Vec::new();
            stts_p.extend_from_slice(&(t.samples.len() as u32).to_be_bytes());
            for s in t.samples {
                stts_p.extend_from_slice(&1u32.to_be_bytes());
                stts_p.extend_from_slice(&s.1.to_be_bytes());
            }
            let stts = iso_full_box(b"stts", 0, 0, &stts_p);

            let mut stbl_inner = Vec::new();
            stbl_inner.extend_from_slice(&t.stsd_box);
            stbl_inner.extend_from_slice(&stts);

            if t.samples.iter().any(|s| s.2 != 0) {
                let has_neg = t.samples.iter().any(|s| s.2 < 0);
                let mut ctts_p = Vec::new();
                ctts_p.extend_from_slice(&(t.samples.len() as u32).to_be_bytes());
                for s in t.samples {
                    ctts_p.extend_from_slice(&1u32.to_be_bytes());
                    ctts_p.extend_from_slice(&(s.2 as u32).to_be_bytes());
                }
                stbl_inner.extend_from_slice(&iso_full_box(
                    b"ctts",
                    if has_neg { 1 } else { 0 },
                    0,
                    &ctts_p,
                ));
            }

            if t.is_video {
                let syncs: Vec<u32> = t
                    .samples
                    .iter()
                    .enumerate()
                    .filter_map(|(i, s)| if s.3 { Some((i + 1) as u32) } else { None })
                    .collect();
                if syncs.len() < t.samples.len() {
                    let mut stss_p = Vec::new();
                    stss_p.extend_from_slice(&(syncs.len() as u32).to_be_bytes());
                    for idx in syncs {
                        stss_p.extend_from_slice(&idx.to_be_bytes());
                    }
                    stbl_inner.extend_from_slice(&iso_full_box(b"stss", 0, 0, &stss_p));
                }
            }

            let chunks = &per_track_chunks[ti];
            let mut stsc_p = Vec::new();
            stsc_p.extend_from_slice(&(chunks.len() as u32).to_be_bytes());
            for (ci, (_, cnt)) in chunks.iter().enumerate() {
                stsc_p.extend_from_slice(&((ci + 1) as u32).to_be_bytes());
                stsc_p.extend_from_slice(&(*cnt as u32).to_be_bytes());
                stsc_p.extend_from_slice(&1u32.to_be_bytes());
            }
            stbl_inner.extend_from_slice(&iso_full_box(b"stsc", 0, 0, &stsc_p));

            let mut stsz_p = Vec::new();
            stsz_p.extend_from_slice(&0u32.to_be_bytes());
            stsz_p.extend_from_slice(&(t.samples.len() as u32).to_be_bytes());
            for s in t.samples {
                stsz_p.extend_from_slice(&(s.0.len() as u32).to_be_bytes());
            }
            stbl_inner.extend_from_slice(&iso_full_box(b"stsz", 0, 0, &stsz_p));

            let mut stco_p = Vec::new();
            stco_p.extend_from_slice(&(chunks.len() as u32).to_be_bytes());
            for (rel_off, _) in chunks {
                stco_p.extend_from_slice(&((mdat_data_start + *rel_off) as u32).to_be_bytes());
            }
            stbl_inner.extend_from_slice(&iso_full_box(b"stco", 0, 0, &stco_p));

            let stbl = iso_box(b"stbl", &stbl_inner);
            let minf = iso_box(b"minf", &stbl);
            let mdia = iso_box(b"mdia", &[mdhd, hdlr, minf].concat());
            moov_inner.extend_from_slice(&iso_box(b"trak", &[tkhd, mdia].concat()));
        }
        iso_box(b"moov", &moov_inner)
    };

    let mdat = iso_box(b"mdat", &mdat_payload);
    let out = if moov_after_mdat {
        let mdat_data_start = (ftyp.len() + 8) as u64;
        let moov = build_moov(mdat_data_start);
        [ftyp, mdat, moov].concat()
    } else {
        let moov_len = build_moov(0).len();
        let mdat_data_start = (ftyp.len() + moov_len + 8) as u64;
        let moov = build_moov(mdat_data_start);
        [ftyp, moov, mdat].concat()
    };

    fs::write(path, out).expect("write progressive mp4");
}

struct FragSample<'a> {
    payload: &'a [u8],
    dur: Option<u32>,
    flags: Option<u32>,
    cts_offset: Option<i32>,
}

struct FragTrackSpec<'a> {
    track_id: u32,
    is_video: bool,
    timescale: u32,
    width: u16,
    height: u16,
    stsd_box: Vec<u8>,
    trex_def_dur: u32,
    trex_def_size: u32,
    trex_def_flags: u32,
    fragments: &'a [(Option<u32>, Vec<FragSample<'a>>)],
}

fn write_fragmented_mp4(path: &Path, spec: &FragTrackSpec<'_>) {
    let ftyp = ftyp_box();
    let tkhd = build_tkhd(spec.track_id, spec.width, spec.height);
    let mdhd = build_mdhd(spec.timescale, 0);
    let hdlr = build_hdlr(if spec.is_video { b"vide" } else { b"soun" });
    let stbl = iso_box(b"stbl", &spec.stsd_box);
    let minf = iso_box(b"minf", &stbl);
    let mdia = iso_box(b"mdia", &[mdhd, hdlr, minf].concat());
    let trak = iso_box(b"trak", &[tkhd, mdia].concat());

    let mut trex_p = Vec::new();
    trex_p.extend_from_slice(&spec.track_id.to_be_bytes());
    trex_p.extend_from_slice(&1u32.to_be_bytes()); // default_sample_description_index
    trex_p.extend_from_slice(&spec.trex_def_dur.to_be_bytes());
    trex_p.extend_from_slice(&spec.trex_def_size.to_be_bytes());
    trex_p.extend_from_slice(&spec.trex_def_flags.to_be_bytes());
    let trex = iso_full_box(b"trex", 0, 0, &trex_p);
    let mvex = iso_box(b"mvex", &trex);
    let moov = iso_box(b"moov", &[trak, mvex].concat());

    let mut file_bytes = Vec::new();
    file_bytes.extend_from_slice(&ftyp);
    file_bytes.extend_from_slice(&moov);

    for (frag_idx, (first_flags, samples)) in spec.fragments.iter().enumerate() {
        let mfhd = iso_full_box(b"mfhd", 0, 0, &((frag_idx as u32) + 1).to_be_bytes());
        let tfhd = iso_full_box(b"tfhd", 0, 0x02_0000, &spec.track_id.to_be_bytes()); // default-base-is-moof

        let has_dur = samples.iter().any(|s| s.dur.is_some());
        let has_size = true;
        let has_flags = samples.iter().any(|s| s.flags.is_some());
        let has_cts = samples.iter().any(|s| s.cts_offset.is_some());

        let mut trun_flags = 0x000001u32 | 0x000200u32; // data-offset + sample-size
        if first_flags.is_some() {
            trun_flags |= 0x000004;
        }
        if has_dur {
            trun_flags |= 0x000100;
        }
        if has_flags {
            trun_flags |= 0x000400;
        }
        if has_cts {
            trun_flags |= 0x000800;
        }

        let build_trun = |data_offset: i32| -> Vec<u8> {
            let mut p = Vec::new();
            p.extend_from_slice(&(samples.len() as u32).to_be_bytes());
            p.extend_from_slice(&data_offset.to_be_bytes());
            if let Some(ff) = first_flags {
                p.extend_from_slice(&ff.to_be_bytes());
            }
            for s in samples {
                if has_dur {
                    p.extend_from_slice(&s.dur.unwrap_or(spec.trex_def_dur).to_be_bytes());
                }
                if has_size {
                    p.extend_from_slice(&(s.payload.len() as u32).to_be_bytes());
                }
                if has_flags {
                    p.extend_from_slice(&s.flags.unwrap_or(spec.trex_def_flags).to_be_bytes());
                }
                if has_cts {
                    p.extend_from_slice(&(s.cts_offset.unwrap_or(0) as u32).to_be_bytes());
                }
            }
            iso_full_box(b"trun", 1, trun_flags, &p)
        };

        let dummy_moof = iso_box(
            b"moof",
            &[
                mfhd.clone(),
                iso_box(b"traf", &[tfhd.clone(), build_trun(0)].concat()),
            ]
            .concat(),
        );
        let data_offset = (dummy_moof.len() + 8) as i32;
        let real_moof = iso_box(
            b"moof",
            &[
                mfhd,
                iso_box(b"traf", &[tfhd, build_trun(data_offset)].concat()),
            ]
            .concat(),
        );

        let mut mdat_payload = Vec::new();
        for s in samples {
            mdat_payload.extend_from_slice(s.payload);
        }
        let mdat = iso_box(b"mdat", &mdat_payload);

        file_bytes.extend_from_slice(&real_moof);
        file_bytes.extend_from_slice(&mdat);
    }

    fs::write(path, file_bytes).expect("write fragmented mp4");
}

// EBML helpers for WebM Opus & WebM+MP4-AAC tests
fn encode_ebml_id(id: u32) -> Vec<u8> {
    if id <= 0xFF {
        vec![id as u8]
    } else if id <= 0xFFFF {
        vec![(id >> 8) as u8, id as u8]
    } else if id <= 0xFF_FFFF {
        vec![(id >> 16) as u8, (id >> 8) as u8, id as u8]
    } else {
        id.to_be_bytes().to_vec()
    }
}

fn encode_ebml_size(size: u64) -> Vec<u8> {
    if size < 127 {
        vec![(0x80 | size) as u8]
    } else if size < 16_383 {
        vec![(0x40 | (size >> 8)) as u8, (size & 0xFF) as u8]
    } else {
        vec![
            (0x20 | (size >> 16)) as u8,
            ((size >> 8) & 0xFF) as u8,
            (size & 0xFF) as u8,
        ]
    }
}

fn encode_uint_be(val: u64) -> Vec<u8> {
    let mut len = 1usize;
    let mut probe = val >> 8;
    while probe > 0 {
        len += 1;
        probe >>= 8;
    }
    let mut out = vec![0u8; len];
    let mut v = val;
    for i in (0..len).rev() {
        out[i] = (v & 0xFF) as u8;
        v >>= 8;
    }
    out
}

fn ebml_elem(id: u32, payload: &[u8]) -> Vec<u8> {
    let mut out = encode_ebml_id(id);
    out.extend_from_slice(&encode_ebml_size(payload.len() as u64));
    out.extend_from_slice(payload);
    out
}

fn sample_opus_head() -> Vec<u8> {
    let mut head = Vec::with_capacity(19);
    head.extend_from_slice(b"OpusHead");
    head.push(1);
    head.push(2);
    head.extend_from_slice(&312u16.to_le_bytes());
    head.extend_from_slice(&48000u32.to_le_bytes());
    head.extend_from_slice(&(-128i16).to_le_bytes());
    head.push(0);
    head
}

fn write_webm_file(
    path: &Path,
    is_video: bool,
    codec_id: &[u8],
    codec_private: Option<&[u8]>,
    frames: &[(i16, u8, &[u8])],
) {
    let mut hdr_inner = Vec::new();
    hdr_inner.extend_from_slice(&ebml_elem(0x4286, &[1]));
    hdr_inner.extend_from_slice(&ebml_elem(0x42F7, &[1]));
    hdr_inner.extend_from_slice(&ebml_elem(0x42F2, &[4]));
    hdr_inner.extend_from_slice(&ebml_elem(0x42F3, &[8]));
    hdr_inner.extend_from_slice(&ebml_elem(0x4282, b"webm"));
    hdr_inner.extend_from_slice(&ebml_elem(0x4287, &[4]));
    hdr_inner.extend_from_slice(&ebml_elem(0x4285, &[2]));

    let mut entry = Vec::new();
    entry.extend_from_slice(&ebml_elem(0xD7, &[1]));
    entry.extend_from_slice(&ebml_elem(0x73C5, &[1]));
    entry.extend_from_slice(&ebml_elem(0x83, &[if is_video { 1 } else { 2 }]));
    entry.extend_from_slice(&ebml_elem(0x86, codec_id));
    if let Some(cp) = codec_private {
        entry.extend_from_slice(&ebml_elem(0x63A2, cp));
    }
    if is_video {
        let mut v = Vec::new();
        v.extend_from_slice(&ebml_elem(0xB0, &encode_uint_be(1280)));
        v.extend_from_slice(&ebml_elem(0xBA, &encode_uint_be(720)));
        entry.extend_from_slice(&ebml_elem(0xE0, &v));
    } else {
        let mut a = Vec::new();
        a.extend_from_slice(&ebml_elem(0xB5, &48000.0f64.to_be_bytes()));
        a.extend_from_slice(&ebml_elem(0x9F, &[2]));
        entry.extend_from_slice(&ebml_elem(0xE1, &a));
    }

    let mut seg = Vec::new();
    seg.extend_from_slice(&ebml_elem(
        0x1549_A966,
        &ebml_elem(0x002A_D7B1, &encode_uint_be(1_000_000)),
    ));
    seg.extend_from_slice(&ebml_elem(0x1654_AE6B, &ebml_elem(0xAE, &entry)));

    let mut c_inner = ebml_elem(0xE7, &[0]);
    for (rel_tc, flags, payload) in frames {
        let mut sb = vec![0x81u8];
        sb.extend_from_slice(&rel_tc.to_be_bytes());
        sb.push(*flags);
        sb.extend_from_slice(payload);
        c_inner.extend_from_slice(&ebml_elem(0xA3, &sb));
    }
    seg.extend_from_slice(&ebml_elem(0x1F43_B675, &c_inner));

    let mut out = ebml_elem(0x1A45_DFA3, &hdr_inner);
    out.extend_from_slice(&encode_ebml_id(0x1853_8067));
    out.extend_from_slice(&[0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
    out.extend_from_slice(&seg);
    fs::write(path, out).expect("write synthetic webm");
}

fn read_top_level_boxes(path: &Path) -> Vec<(String, u64, u64)> {
    let mut f = File::open(path).unwrap();
    let len = f.metadata().unwrap().len();
    let mut pos = 0u64;
    let mut boxes = Vec::new();
    while pos + 8 <= len {
        f.seek(SeekFrom::Start(pos)).unwrap();
        let mut hdr = [0u8; 8];
        f.read_exact(&mut hdr).unwrap();
        let sz32 = u32::from_be_bytes(hdr[0..4].try_into().unwrap());
        let fourcc = String::from_utf8_lossy(&hdr[4..8]).into_owned();
        let sz = if sz32 == 1 {
            let mut ext = [0u8; 8];
            f.read_exact(&mut ext).unwrap();
            u64::from_be_bytes(ext)
        } else if sz32 == 0 {
            len - pos
        } else {
            sz32 as u64
        };
        boxes.push((fourcc, pos, sz));
        pos += sz;
    }
    boxes
}

fn read_sample_bytes(path: &Path, rec: &IsoSampleRecord) -> Vec<u8> {
    let mut f = File::open(path).unwrap();
    f.seek(SeekFrom::Start(rec.file_offset)).unwrap();
    let mut buf = vec![0u8; rec.size as usize];
    f.read_exact(&mut buf).unwrap();
    buf
}

fn find_child_box(buf: &[u8], target: &[u8; 4]) -> Option<Vec<u8>> {
    let mut off = 0usize;
    while off + 8 <= buf.len() {
        let sz = u32::from_be_bytes(buf[off..off + 4].try_into().unwrap()) as usize;
        let fourcc = &buf[off + 4..off + 8];
        if sz < 8 || off + sz > buf.len() {
            break;
        }
        if fourcc == target {
            return Some(buf[off + 8..off + sz].to_vec());
        }
        off += sz;
    }
    None
}

fn create_junction(link_path: &Path, target_path: &Path) {
    let output = Command::new("cmd.exe")
        .arg("/C")
        .arg("mklink")
        .arg("/J")
        .arg(link_path)
        .arg(target_path)
        .output()
        .expect("spawn cmd.exe mklink /J");
    assert!(
        output.status.success(),
        "mklink /J failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn list_temp_files(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|x| x.path()))
        .filter(|p| p.to_string_lossy().contains(".mux.tmp"))
        .collect()
}

// ---------------------------------------------------------------------------
// Required Tests
// ---------------------------------------------------------------------------

#[test]
fn iso_sample_record_exact_24_byte_layout_and_constants() {
    assert_eq!(std::mem::size_of::<IsoSampleRecord>(), 24);
    assert_eq!(std::mem::align_of::<IsoSampleRecord>(), 8);
    assert_eq!(MAX_METADATA_BUFFER_BYTES, 128 * 1024 * 1024);
    assert_eq!(MAX_PENDING_MOOF_TOTAL_BYTES, 96 * 1024 * 1024);
    assert_eq!(MAX_MUXER_SAMPLES_PER_TRACK, 5_000_000);
}

#[test]
fn mux_progressive_mp4_and_m4a_to_faststart_mp4_roundtrip() {
    let tmp = tempfile::tempdir().unwrap();
    let vid_path = tmp.path().join("video_non_faststart.mp4");
    let aud_path = tmp.path().join("audio.m4a");
    let out_path = tmp.path().join("faststart_out.mp4");

    let v_samples = vec![
        (vec![0x10u8; 400], 3000u32, 1000i32, true),
        (vec![0x20u8; 120], 3000u32, -1000i32, false),
        (vec![0x30u8; 150], 3000u32, 2000i32, false),
        (vec![0x40u8; 450], 3000u32, 0i32, true),
        (vec![0x50u8; 180], 3000u32, -500i32, false),
    ];
    let avcc = iso_box(b"avcC", &[0x01, 0x64, 0x00, 0x28, 0xFF]);
    write_progressive_mp4(
        &vid_path,
        &[ProgTrackSpec {
            track_id: 1,
            is_video: true,
            timescale: 90_000,
            width: 1920,
            height: 1080,
            stsd_box: build_video_stsd(b"avc1", 1920, 1080, Some(&avcc)),
            samples: &v_samples,
            samples_per_chunk: 2,
        }],
        true, // mdat BEFORE moov in source
    );

    let a_samples: Vec<(Vec<u8>, u32, i32, bool)> = (0..8)
        .map(|i| (vec![0xA0u8 + i as u8; 96 + i * 4], 1024u32, 0i32, true))
        .collect();
    let asc = [0x12u8, 0x10u8];
    write_progressive_mp4(
        &aud_path,
        &[ProgTrackSpec {
            track_id: 2,
            is_video: false,
            timescale: 44_100,
            width: 0,
            height: 0,
            stsd_box: build_audio_stsd(b"mp4a", 2, 44_100, Some(&asc)),
            samples: &a_samples,
            samples_per_chunk: 3,
        }],
        false,
    );

    mux_isobmff_to_faststart_mp4(&vid_path, &aud_path, &out_path).expect("mux mp4+m4a");

    let boxes = read_top_level_boxes(&out_path);
    assert_eq!(boxes.len(), 3);
    assert_eq!(boxes[0].0, "ftyp");
    assert_eq!(boxes[1].0, "moov", "FastStart must place moov before mdat");
    assert_eq!(boxes[2].0, "mdat");
    assert!(boxes[1].1 < boxes[2].1);

    // Ensure moov emits co64 boxes
    let moov_bytes = {
        let mut f = File::open(&out_path).unwrap();
        f.seek(SeekFrom::Start(boxes[1].1 + 8)).unwrap();
        let mut buf = vec![0u8; (boxes[1].2 - 8) as usize];
        f.read_exact(&mut buf).unwrap();
        buf
    };
    assert!(
        moov_bytes.windows(4).any(|w| w == b"co64"),
        "muxed moov must contain co64 chunk offset tables"
    );

    let parsed: IsoParsedMedia = parse_isobmff_tracks(&out_path).expect("re-parse muxed mp4");
    assert!(!parsed.is_fragmented);
    assert_eq!(parsed.tracks.len(), 2);

    let vt = parsed.video_track().expect("video track");
    assert_eq!(vt.sample_entry_fourcc, "avc1");
    assert_eq!(vt.timescale, 90_000);
    assert_eq!(vt.width, 1920);
    assert_eq!(vt.height, 1080);
    assert_eq!(vt.samples.len(), v_samples.len());
    for (i, ((exp_bytes, exp_dur, exp_cto, exp_sync), rec)) in
        v_samples.iter().zip(vt.samples.iter()).enumerate()
    {
        assert_eq!(rec.duration, *exp_dur, "video sample {i} duration");
        assert_eq!(rec.cts_offset, *exp_cto, "video sample {i} cts_offset");
        assert_eq!(rec.is_sync != 0, *exp_sync, "video sample {i} sync");
        assert!(rec.file_offset >= boxes[2].1 + 8);
        assert_eq!(&read_sample_bytes(&out_path, rec), exp_bytes);
    }

    let at = parsed.audio_track().expect("audio track");
    assert_eq!(at.sample_entry_fourcc, "mp4a");
    assert_eq!(at.timescale, 44_100);
    assert_eq!(
        at.aac_audio_specific_config.as_deref(),
        Some(asc.as_slice())
    );
    assert_eq!(at.samples.len(), a_samples.len());
    for (i, ((exp_bytes, exp_dur, _, _), rec)) in
        a_samples.iter().zip(at.samples.iter()).enumerate()
    {
        assert_eq!(rec.duration, *exp_dur, "audio sample {i} duration");
        assert!(rec.file_offset >= boxes[2].1 + 8);
        assert_eq!(&read_sample_bytes(&out_path, rec), exp_bytes);
    }

    assert!(list_temp_files(tmp.path()).is_empty());
}

#[test]
fn mux_fragmented_fmp4_video_and_audio_to_flattened_faststart_mp4() {
    let tmp = tempfile::tempdir().unwrap();
    let fmp4_vid = tmp.path().join("frag_v.mp4");
    let fmp4_aud = tmp.path().join("frag_a.mp4");
    let out_path = tmp.path().join("flattened.mp4");

    let v0 = vec![0x71u8; 320];
    let v1 = vec![0x72u8; 180];
    let v2 = vec![0x73u8; 290];
    let hvcc = iso_box(b"hvcC", &[0x01, 0x01, 0x60]);
    write_fragmented_mp4(
        &fmp4_vid,
        &FragTrackSpec {
            track_id: 1,
            is_video: true,
            timescale: 90_000,
            width: 3840,
            height: 2160,
            stsd_box: build_video_stsd(b"hev1", 3840, 2160, Some(&hvcc)),
            trex_def_dur: 3000,
            trex_def_size: 0,
            trex_def_flags: 0x0101_0000, // non-sync default
            fragments: &[
                (
                    Some(0x0200_0000), // sample 0 sync
                    vec![
                        FragSample {
                            payload: &v0,
                            dur: None,
                            flags: None,
                            cts_offset: Some(1500),
                        },
                        FragSample {
                            payload: &v1,
                            dur: Some(3000),
                            flags: None,
                            cts_offset: Some(-1500),
                        },
                    ],
                ),
                (
                    Some(0x0200_0000),
                    vec![FragSample {
                        payload: &v2,
                        dur: None,
                        flags: None,
                        cts_offset: Some(0),
                    }],
                ),
            ],
        },
    );

    let a0 = vec![0x81u8; 88];
    let a1 = vec![0x82u8; 92];
    let a2 = vec![0x83u8; 84];
    write_fragmented_mp4(
        &fmp4_aud,
        &FragTrackSpec {
            track_id: 2,
            is_video: false,
            timescale: 48_000,
            width: 0,
            height: 0,
            stsd_box: build_audio_stsd(b"mp4a", 2, 48_000, Some(&[0x11, 0x90])),
            trex_def_dur: 1024,
            trex_def_size: 0,
            trex_def_flags: 0x0200_0000,
            fragments: &[(
                None,
                vec![
                    FragSample {
                        payload: &a0,
                        dur: None,
                        flags: None,
                        cts_offset: None,
                    },
                    FragSample {
                        payload: &a1,
                        dur: None,
                        flags: None,
                        cts_offset: None,
                    },
                    FragSample {
                        payload: &a2,
                        dur: None,
                        flags: None,
                        cts_offset: None,
                    },
                ],
            )],
        },
    );

    let src_vid_parsed = parse_isobmff_tracks(&fmp4_vid).expect("parse fragmented vid");
    assert!(src_vid_parsed.is_fragmented);
    assert_eq!(src_vid_parsed.tracks[0].samples.len(), 3);
    assert_eq!(src_vid_parsed.tracks[0].samples[0].is_sync, 1);
    assert_eq!(src_vid_parsed.tracks[0].samples[1].is_sync, 0);
    assert_eq!(src_vid_parsed.tracks[0].samples[2].is_sync, 1);

    mux_isobmff_to_faststart_mp4(&fmp4_vid, &fmp4_aud, &out_path).expect("flatten fmp4");

    let boxes = read_top_level_boxes(&out_path);
    assert_eq!(boxes[0].0, "ftyp");
    assert_eq!(boxes[1].0, "moov");
    assert_eq!(boxes[2].0, "mdat");

    let out_parsed = parse_isobmff_tracks(&out_path).expect("parse flattened output");
    assert!(!out_parsed.is_fragmented);
    let vt = out_parsed.video_track().unwrap();
    assert_eq!(vt.sample_entry_fourcc, "hev1");
    assert_eq!(vt.samples.len(), 3);
    assert_eq!(vt.samples[0].cts_offset, 1500);
    assert_eq!(vt.samples[1].cts_offset, -1500);
    assert_eq!(vt.samples[0].is_sync, 1);
    assert_eq!(vt.samples[1].is_sync, 0);
    assert_eq!(vt.samples[2].is_sync, 1);
    assert_eq!(read_sample_bytes(&out_path, &vt.samples[0]), v0);
    assert_eq!(read_sample_bytes(&out_path, &vt.samples[1]), v1);
    assert_eq!(read_sample_bytes(&out_path, &vt.samples[2]), v2);

    let at = out_parsed.audio_track().unwrap();
    assert_eq!(at.samples.len(), 3);
    assert_eq!(read_sample_bytes(&out_path, &at.samples[0]), a0);
    assert_eq!(read_sample_bytes(&out_path, &at.samples[1]), a1);
    assert_eq!(read_sample_bytes(&out_path, &at.samples[2]), a2);
}

#[test]
fn mux_mp4_video_with_webm_opus_to_faststart_mp4_and_reject_laced_opus() {
    let tmp = tempfile::tempdir().unwrap();
    let mp4_vid = tmp.path().join("av1.mp4");
    let webm_opus = tmp.path().join("opus.webm");
    let out_mp4 = tmp.path().join("av1_opus.mp4");

    let v0 = vec![0x31u8; 250];
    let v1 = vec![0x32u8; 200];
    let av1c = iso_box(b"av1C", &[0x81, 0x04, 0x0C, 0x00]);
    write_progressive_mp4(
        &mp4_vid,
        &[ProgTrackSpec {
            track_id: 1,
            is_video: true,
            timescale: 30_000,
            width: 1280,
            height: 720,
            stsd_box: build_video_stsd(b"av01", 1280, 720, Some(&av1c)),
            samples: &[(v0.clone(), 1000, 0, true), (v1.clone(), 1000, 0, false)],
            samples_per_chunk: 2,
        }],
        false,
    );

    let o0 = vec![0x78u8, 0x01, 0x02, 0x03];
    let o1 = vec![0x78u8, 0x04, 0x05, 0x06];
    let o2 = vec![0x78u8, 0x07, 0x08, 0x09];
    let o3 = vec![0x78u8, 0x0A, 0x0B, 0x0C];
    let opus_head = sample_opus_head();
    // Timestamps: 0, 2 (-> delta 2 -> clamped 5ms = 240), 22 (-> 20ms = 960), 300 (-> 278ms -> clamped 120ms = 5760), last -> 20ms = 960
    write_webm_file(
        &webm_opus,
        false,
        b"A_OPUS",
        Some(&opus_head),
        &[
            (0, 0x80, &o0),
            (2, 0x80, &o1),
            (22, 0x80, &o2),
            (300, 0x80, &o3),
        ],
    );

    mux_mp4_video_with_webm_opus_to_mp4(&mp4_vid, &webm_opus, &out_mp4).expect("mux mp4+opus");

    let boxes = read_top_level_boxes(&out_mp4);
    assert_eq!(boxes[1].0, "moov");
    assert_eq!(boxes[2].0, "mdat");

    let parsed = parse_isobmff_tracks(&out_mp4).expect("parse mp4+opus output");
    let at = parsed.audio_track().expect("opus audio track");
    assert_eq!(at.sample_entry_fourcc, "Opus");
    assert_eq!(at.timescale, 48_000);
    assert_eq!(at.channels, 2);

    // Check synthesized Opus/dOps box inside stsd
    assert!(at.raw_stsd_box.len() > 16);
    let stsd_payload = &at.raw_stsd_box[16..]; // skip stsd header(8) + version/flags(4) + count(4)
    let opus_entry_payload = find_child_box(stsd_payload, b"Opus").expect("Opus box");
    let dops = find_child_box(&opus_entry_payload[28..], b"dOps").expect("dOps box");
    assert_eq!(dops[0], 0); // version 0
    assert_eq!(dops[1], 2); // channels
    assert_eq!(u16::from_be_bytes([dops[2], dops[3]]), 312); // pre-skip BE
    assert_eq!(
        u32::from_be_bytes([dops[4], dops[5], dops[6], dops[7]]),
        48_000
    ); // input sample rate BE
    assert_eq!(i16::from_be_bytes([dops[8], dops[9]]), -128); // gain BE
    assert_eq!(dops[10], 0); // channel mapping family

    assert_eq!(at.samples.len(), 4);
    assert_eq!(at.samples[0].duration, 240);
    assert_eq!(at.samples[1].duration, 960);
    assert_eq!(at.samples[2].duration, 5760);
    assert_eq!(at.samples[3].duration, 960);
    assert_eq!(read_sample_bytes(&out_mp4, &at.samples[0]), o0);
    assert_eq!(read_sample_bytes(&out_mp4, &at.samples[1]), o1);
    assert_eq!(read_sample_bytes(&out_mp4, &at.samples[2]), o2);
    assert_eq!(read_sample_bytes(&out_mp4, &at.samples[3]), o3);

    // Laced Opus frames ((flags & 0x06) != 0) must fail closed with MuxerError
    for (label, laced_flag) in [("xiph", 0x82u8), ("fixed", 0x84u8), ("ebml", 0x86u8)] {
        let laced_webm = tmp.path().join(format!("laced_{label}.webm"));
        write_webm_file(
            &laced_webm,
            false,
            b"A_OPUS",
            Some(&opus_head),
            &[(0, laced_flag, &[0x02, 0x04, 0xAA, 0xBB])],
        );
        let laced_out = tmp.path().join(format!("laced_out_{label}.mp4"));
        let err =
            mux_mp4_video_with_webm_opus_to_mp4(&mp4_vid, &laced_webm, &laced_out).unwrap_err();
        assert!(
            matches!(err, MhsError::MuxerError(_)),
            "laced {label} Opus must fail with MuxerError, got {err:?}"
        );
        assert!(!laced_out.exists());
    }

    assert!(list_temp_files(tmp.path()).is_empty());
}

#[test]
fn reject_drm_pssh_encv_enca_and_oversized_boxes_fail_closed() {
    let tmp = tempfile::tempdir().unwrap();

    let clean_mp4 = tmp.path().join("clean_v.mp4");
    write_progressive_mp4(
        &clean_mp4,
        &[ProgTrackSpec {
            track_id: 1,
            is_video: true,
            timescale: 30_000,
            width: 640,
            height: 360,
            stsd_box: build_video_stsd(b"avc1", 640, 360, None),
            samples: &[(vec![0x11; 32], 1000, 0, true)],
            samples_per_chunk: 1,
        }],
        false,
    );

    let clean_m4a = tmp.path().join("clean_a.m4a");
    write_progressive_mp4(
        &clean_m4a,
        &[ProgTrackSpec {
            track_id: 2,
            is_video: false,
            timescale: 44_100,
            width: 0,
            height: 0,
            stsd_box: build_audio_stsd(b"mp4a", 2, 44_100, Some(&[0x12, 0x10])),
            samples: &[(vec![0x22; 16], 1024, 0, true)],
            samples_per_chunk: 1,
        }],
        false,
    );

    // 1. encv & enca
    let encv_mp4 = tmp.path().join("encv.mp4");
    write_progressive_mp4(
        &encv_mp4,
        &[ProgTrackSpec {
            track_id: 1,
            is_video: true,
            timescale: 30_000,
            width: 640,
            height: 360,
            stsd_box: build_video_stsd(b"encv", 640, 360, None),
            samples: &[(vec![0x11; 32], 1000, 0, true)],
            samples_per_chunk: 1,
        }],
        false,
    );
    assert!(matches!(
        parse_isobmff_tracks(&encv_mp4),
        Err(MhsError::DrmProtected(_))
    ));

    let enca_mp4 = tmp.path().join("enca.mp4");
    write_progressive_mp4(
        &enca_mp4,
        &[ProgTrackSpec {
            track_id: 2,
            is_video: false,
            timescale: 44_100,
            width: 0,
            height: 0,
            stsd_box: build_audio_stsd(b"enca", 2, 44_100, None),
            samples: &[(vec![0x22; 16], 1024, 0, true)],
            samples_per_chunk: 1,
        }],
        false,
    );
    assert!(matches!(
        parse_isobmff_tracks(&enca_mp4),
        Err(MhsError::DrmProtected(_))
    ));

    // 2. Top-level pssh and moov/pssh
    let pssh_top = tmp.path().join("pssh_top.mp4");
    let raw = fs::read(&clean_mp4).unwrap();
    let pssh_box = iso_full_box(b"pssh", 0, 0, &[0xAA; 20]);
    let mut with_top_pssh = ftyp_box();
    with_top_pssh.extend_from_slice(&pssh_box);
    with_top_pssh.extend_from_slice(&raw[ftyp_box().len()..]);
    fs::write(&pssh_top, with_top_pssh).unwrap();
    assert!(matches!(
        parse_isobmff_tracks(&pssh_top),
        Err(MhsError::DrmProtected(_))
    ));

    // Inject pssh inside moov
    let pssh_moov = tmp.path().join("pssh_moov.mp4");
    let boxes = read_top_level_boxes(&clean_mp4);
    let moov_start = boxes[1].1 as usize;
    let moov_len = boxes[1].2 as usize;
    let mut new_moov_payload = pssh_box;
    new_moov_payload.extend_from_slice(&raw[moov_start + 8..moov_start + moov_len]);
    let mut with_moov_pssh = raw[..moov_start].to_vec();
    with_moov_pssh.extend_from_slice(&iso_box(b"moov", &new_moov_payload));
    with_moov_pssh.extend_from_slice(&raw[moov_start + moov_len..]);
    fs::write(&pssh_moov, with_moov_pssh).unwrap();
    assert!(matches!(
        parse_isobmff_tracks(&pssh_moov),
        Err(MhsError::DrmProtected(_))
    ));

    let drm_out = tmp.path().join("drm_out.mp4");
    assert!(matches!(
        mux_isobmff_to_faststart_mp4(&encv_mp4, &clean_m4a, &drm_out),
        Err(MhsError::DrmProtected(_))
    ));
    assert!(matches!(
        mux_media_auto(&clean_mp4, &enca_mp4, &drm_out),
        Err(MhsError::DrmProtected(_))
    ));
    assert!(!drm_out.exists());

    // 3. Oversized moov (> 128 MiB) & pending moof (> 96 MiB) fail closed
    let oversized_moov = tmp.path().join("oversized_moov.mp4");
    let mut bad_moov = ftyp_box();
    let huge_sz: u32 = (MAX_METADATA_BUFFER_BYTES as u32) + 64;
    bad_moov.extend_from_slice(&huge_sz.to_be_bytes());
    bad_moov.extend_from_slice(b"moov");
    fs::write(&oversized_moov, bad_moov).unwrap();
    assert!(matches!(
        parse_isobmff_tracks(&oversized_moov),
        Err(MhsError::MuxerError(_))
    ));

    let oversized_pending_moof = tmp.path().join("oversized_pending_moof.mp4");
    let mut bad_moof = ftyp_box();
    let moof_sz: u32 = (MAX_PENDING_MOOF_TOTAL_BYTES as u32) + 64;
    bad_moof.extend_from_slice(&moof_sz.to_be_bytes());
    bad_moof.extend_from_slice(b"moof");
    {
        let mut f = File::create(&oversized_pending_moof).unwrap();
        let pos = bad_moof.len() as u64 - 8;
        f.write_all(&bad_moof).unwrap();
        f.set_len(pos + moof_sz as u64).unwrap();
    }
    assert!(matches!(
        parse_isobmff_tracks(&oversized_pending_moof),
        Err(MhsError::MuxerError(_))
    ));

    // 4. Junction / reparse-point safety
    let real_dir = tmp.path().join("real");
    let link_dir = tmp.path().join("junction");
    fs::create_dir_all(&real_dir).unwrap();
    create_junction(&link_dir, &real_dir);
    fs::copy(&clean_mp4, real_dir.join("v.mp4")).unwrap();
    fs::copy(&clean_m4a, real_dir.join("a.m4a")).unwrap();
    assert!(matches!(
        parse_isobmff_tracks(&link_dir.join("v.mp4")),
        Err(MhsError::PathUnsafe(_))
    ));
    assert!(matches!(
        mux_isobmff_to_faststart_mp4(
            &real_dir.join("v.mp4"),
            &link_dir.join("a.m4a"),
            &real_dir.join("out.mp4")
        ),
        Err(MhsError::PathUnsafe(_))
    ));
    assert!(matches!(
        mux_media_auto(
            &real_dir.join("v.mp4"),
            &real_dir.join("a.m4a"),
            &link_dir.join("out.mp4")
        ),
        Err(MhsError::PathUnsafe(_))
    ));

    // 5. fMP4 moof/pssh rejected with DrmProtected
    let fmp4_moof_pssh = tmp.path().join("fmp4_moof_pssh.mp4");
    let moof_pssh_box = iso_box(
        b"moof",
        &[
            iso_full_box(b"mfhd", 0, 0, &1u32.to_be_bytes()),
            iso_full_box(b"pssh", 0, 0, &[0xCC; 20]),
        ]
        .concat(),
    );
    let mut fmp4_bytes = ftyp_box();
    let mvex_minimal = iso_box(b"mvex", &iso_full_box(b"trex", 0, 0, &[0u8; 20]));
    let moov_minimal = iso_box(b"moov", &mvex_minimal);
    fmp4_bytes.extend_from_slice(&moov_minimal);
    fmp4_bytes.extend_from_slice(&moof_pssh_box);
    fmp4_bytes.extend_from_slice(&iso_box(b"mdat", &[0x11; 16]));
    fs::write(&fmp4_moof_pssh, fmp4_bytes).unwrap();
    assert!(matches!(
        parse_isobmff_tracks(&fmp4_moof_pssh),
        Err(MhsError::DrmProtected(_))
    ));

    // 6. Second stsd sample entry being encv rejected with DrmProtected
    let multi_entry_encv = tmp.path().join("multi_encv.mp4");
    let entry0 = iso_box(b"avc1", &[0u8; 28]);
    let entry1 = iso_box(b"encv", &[0u8; 28]);
    let mut stsd_2 = Vec::new();
    stsd_2.extend_from_slice(&2u32.to_be_bytes());
    stsd_2.extend_from_slice(&entry0);
    stsd_2.extend_from_slice(&entry1);
    write_progressive_mp4(
        &multi_entry_encv,
        &[ProgTrackSpec {
            track_id: 1,
            is_video: true,
            timescale: 30_000,
            width: 640,
            height: 360,
            stsd_box: iso_full_box(b"stsd", 0, 0, &stsd_2),
            samples: &[(vec![0x11; 16], 1000, 0, true)],
            samples_per_chunk: 1,
        }],
        false,
    );
    assert!(matches!(
        parse_isobmff_tracks(&multi_entry_encv),
        Err(MhsError::DrmProtected(_))
    ));

    // 7. Truncated mdat (out-of-bounds sample range) fails closed with MuxerError
    let truncated_mdat = tmp.path().join("truncated_mdat.mp4");
    let mut trunc_bytes = fs::read(&clean_mp4).unwrap();
    trunc_bytes.truncate(trunc_bytes.len() - 8);
    fs::write(&truncated_mdat, trunc_bytes).unwrap();
    assert!(matches!(
        parse_isobmff_tracks(&truncated_mdat),
        Err(MhsError::MuxerError(_))
    ));
}

#[test]
fn mux_media_auto_routes_all_four_combinations_and_fallbacks() {
    let tmp = tempfile::tempdir().unwrap();

    let mp4_vid = tmp.path().join("v.mp4");
    write_progressive_mp4(
        &mp4_vid,
        &[ProgTrackSpec {
            track_id: 1,
            is_video: true,
            timescale: 30_000,
            width: 1280,
            height: 720,
            stsd_box: build_video_stsd(b"avc1", 1280, 720, None),
            samples: &[
                (vec![0x11; 120], 1000, 0, true),
                (vec![0x12; 80], 1000, 0, false),
            ],
            samples_per_chunk: 2,
        }],
        false,
    );

    let mp4_aud = tmp.path().join("a.m4a");
    let asc = [0x12u8, 0x10u8];
    write_progressive_mp4(
        &mp4_aud,
        &[ProgTrackSpec {
            track_id: 1,
            is_video: false,
            timescale: 44_100,
            width: 0,
            height: 0,
            stsd_box: build_audio_stsd(b"mp4a", 2, 44_100, Some(&asc)),
            samples: &[
                (vec![0x21; 64], 1024, 0, true),
                (vec![0x22; 64], 1024, 0, true),
            ],
            samples_per_chunk: 2,
        }],
        false,
    );

    let webm_vid = tmp.path().join("v.webm");
    write_webm_file(
        &webm_vid,
        true,
        b"V_VP9",
        None,
        &[(0, 0x80, &[0x31; 100]), (33, 0x00, &[0x32; 90])],
    );

    let webm_aud = tmp.path().join("a.webm");
    let opus_head = sample_opus_head();
    write_webm_file(
        &webm_aud,
        false,
        b"A_OPUS",
        Some(&opus_head),
        &[(0, 0x80, &[0x41; 40]), (20, 0x80, &[0x42; 40])],
    );

    // 1. MP4 + MP4 -> FastStart MP4
    let req1 = tmp.path().join("combo1.mkv");
    let out1: MuxOutcome = mux_media_auto(&mp4_vid, &mp4_aud, &req1).expect("auto mp4+mp4");
    assert_eq!(out1.strategy, MuxStrategy::FastStartMp4);
    assert_eq!(out1.output_path, tmp.path().join("combo1.mp4"));
    assert_eq!(
        inspect_media_file(&out1.output_path).unwrap(),
        MediaInspection {
            container: ContainerKind::Mp4,
            is_encrypted_drm: false,
            has_video: true,
            has_audio: true,
        }
    );

    // 2. MP4 + WebM-Opus -> FastStart MP4
    let req2 = tmp.path().join("combo2.webm");
    let out2 = mux_media_auto(&mp4_vid, &webm_aud, &req2).expect("auto mp4+opus");
    assert_eq!(out2.strategy, MuxStrategy::FastStartMp4WithOpus);
    assert_eq!(out2.output_path, tmp.path().join("combo2.mp4"));
    let p2 = parse_isobmff_tracks(&out2.output_path).unwrap();
    assert_eq!(p2.audio_track().unwrap().sample_entry_fourcc, "Opus");

    // 3. WebM + WebM -> WebM
    let req3 = tmp.path().join("combo3.mp4");
    let out3 = mux_media_auto(&webm_vid, &webm_aud, &req3).expect("auto webm+webm");
    assert_eq!(out3.strategy, MuxStrategy::Webm);
    assert_eq!(out3.output_path, tmp.path().join("combo3.webm"));
    let p3 = parse_ebml_index(&out3.output_path).unwrap();
    assert_eq!(p3.doc_type, "webm");
    assert_eq!(p3.frames.len(), 4);

    // 4. WebM + MP4-AAC -> MKV
    let req4 = tmp.path().join("combo4.mp4");
    let out4 = mux_media_auto(&webm_vid, &mp4_aud, &req4).expect("auto webm+aac");
    assert_eq!(out4.strategy, MuxStrategy::MatroskaWithAac);
    assert_eq!(out4.output_path, tmp.path().join("combo4.mkv"));
    let p4 = parse_ebml_index(&out4.output_path).unwrap();
    assert_eq!(p4.doc_type, "matroska");
    let at4 = p4.audio_track.as_ref().unwrap();
    assert_eq!(at4.codec_id, "A_AAC");
    assert_eq!(at4.codec_private.as_deref(), Some(asc.as_slice()));
    assert_eq!(p4.frames.len(), 4);

    // 5. Already-muxed video -> CopiedVideoUnchanged
    let req5 = tmp.path().join("already_muxed.mp4");
    let out5 = mux_media_auto(&out1.output_path, &mp4_aud, &req5).expect("already muxed copy");
    assert_eq!(out5.strategy, MuxStrategy::CopiedVideoUnchanged);
    assert_eq!(out5.output_path, req5);
    assert_eq!(
        fs::read(&out5.output_path).unwrap(),
        fs::read(&out1.output_path).unwrap()
    );

    // 6. Unsupported pair -> CopiedVideoUnchanged
    let unknown_aud = tmp.path().join("unknown.bin");
    fs::write(&unknown_aud, b"NOT_A_MEDIA_CONTAINER").unwrap();
    let req6 = tmp.path().join("fallback_copy.mp4");
    let out6 = mux_media_auto(&mp4_vid, &unknown_aud, &req6).expect("unsupported pair copy");
    assert_eq!(out6.strategy, MuxStrategy::CopiedVideoUnchanged);
    assert_eq!(out6.output_path, req6);
    assert_eq!(
        fs::read(&out6.output_path).unwrap(),
        fs::read(&mp4_vid).unwrap()
    );

    // 7. MP4 + WebM-Vorbis -> CopiedVideoUnchanged in mux_media_auto, MuxerError in mux_mp4_video_with_webm_opus_to_mp4
    let webm_vorbis = tmp.path().join("vorbis.webm");
    write_webm_file(
        &webm_vorbis,
        false,
        b"A_VORBIS",
        Some(b"vorbis-hdr"),
        &[(0, 0x80, &[0x55; 16])],
    );
    let direct_vorbis_out = tmp.path().join("direct_vorbis.mp4");
    assert!(matches!(
        mux_mp4_video_with_webm_opus_to_mp4(&mp4_vid, &webm_vorbis, &direct_vorbis_out),
        Err(MhsError::MuxerError(_))
    ));
    let req7 = tmp.path().join("vorbis_fallback.mp4");
    let out7 = mux_media_auto(&mp4_vid, &webm_vorbis, &req7).expect("auto mp4+vorbis fallback");
    assert_eq!(out7.strategy, MuxStrategy::CopiedVideoUnchanged);
    assert_eq!(out7.output_path, req7);

    // 8. WebM + MP4-Opus (non-mp4a) -> CopiedVideoUnchanged
    let mp4_opus = tmp.path().join("mp4_opus.m4a");
    write_progressive_mp4(
        &mp4_opus,
        &[ProgTrackSpec {
            track_id: 1,
            is_video: false,
            timescale: 48_000,
            width: 0,
            height: 0,
            stsd_box: build_audio_stsd(b"Opus", 2, 48_000, None),
            samples: &[(vec![0x78; 24], 960, 0, true)],
            samples_per_chunk: 1,
        }],
        false,
    );
    let req8 = tmp.path().join("webm_mp4_opus.mkv");
    let out8 = mux_media_auto(&webm_vid, &mp4_opus, &req8).expect("auto webm+mp4_opus fallback");
    assert_eq!(out8.strategy, MuxStrategy::CopiedVideoUnchanged);
    assert_eq!(out8.output_path, req8);
}

#[test]
fn preserves_diverse_codecs_opus_mapping_family_1_and_inplace_faststart() {
    let tmp = tempfile::tempdir().unwrap();
    let vp9_vid = tmp.path().join("vp09.mp4");
    let ac3_aud = tmp.path().join("ac3.m4a");

    let vpcc = iso_box(b"vpcC", &[0x01, 0x00, 0x00, 0x00]);
    let v_sample = vec![0x91u8; 180];
    write_progressive_mp4(
        &vp9_vid,
        &[ProgTrackSpec {
            track_id: 1,
            is_video: true,
            timescale: 30_000,
            width: 1920,
            height: 1080,
            stsd_box: build_video_stsd(b"vp09", 1920, 1080, Some(&vpcc)),
            samples: &[(v_sample.clone(), 1000, 0, true)],
            samples_per_chunk: 1,
        }],
        true,
    );

    let a_sample = vec![0x92u8; 64];
    write_progressive_mp4(
        &ac3_aud,
        &[ProgTrackSpec {
            track_id: 2,
            is_video: false,
            timescale: 48_000,
            width: 0,
            height: 0,
            stsd_box: build_audio_stsd(b"ac-3", 6, 48_000, None),
            samples: &[(a_sample.clone(), 1536, 0, true)],
            samples_per_chunk: 1,
        }],
        false,
    );

    // In-place output overwriting source vp9_vid cleanly after closing handles
    mux_isobmff_to_faststart_mp4(&vp9_vid, &ac3_aud, &vp9_vid).expect("in-place faststart mux");
    let boxes = read_top_level_boxes(&vp9_vid);
    assert_eq!(boxes[1].0, "moov");
    assert_eq!(boxes[2].0, "mdat");
    let parsed = parse_isobmff_tracks(&vp9_vid).unwrap();
    assert_eq!(parsed.video_track().unwrap().sample_entry_fourcc, "vp09");
    assert_eq!(parsed.audio_track().unwrap().sample_entry_fourcc, "ac-3");
    assert_eq!(parsed.audio_track().unwrap().channels, 6);
    assert_eq!(
        read_sample_bytes(&vp9_vid, &parsed.video_track().unwrap().samples[0]),
        v_sample
    );
    assert_eq!(
        read_sample_bytes(&vp9_vid, &parsed.audio_track().unwrap().samples[0]),
        a_sample
    );

    // OpusHead with mapping family 1 (5.1 surround: 6 channels + 8-byte channel mapping table)
    let mut opus_head_mf1 = Vec::new();
    opus_head_mf1.extend_from_slice(b"OpusHead");
    opus_head_mf1.push(1);
    opus_head_mf1.push(6); // channels
    opus_head_mf1.extend_from_slice(&312u16.to_le_bytes());
    opus_head_mf1.extend_from_slice(&48_000u32.to_le_bytes());
    opus_head_mf1.extend_from_slice(&0i16.to_le_bytes());
    opus_head_mf1.push(1); // mapping family 1
    opus_head_mf1.extend_from_slice(&[4, 2, 0, 4, 1, 2, 3, 5]); // stream_count, coupled, mapping

    let webm_mf1 = tmp.path().join("opus_mf1.webm");
    write_webm_file(
        &webm_mf1,
        false,
        b"A_OPUS",
        Some(&opus_head_mf1),
        &[(0, 0x80, &[0x78, 0x11, 0x22])],
    );
    let out_mf1 = tmp.path().join("vp9_opus_mf1.mp4");
    mux_mp4_video_with_webm_opus_to_mp4(&vp9_vid, &webm_mf1, &out_mf1).expect("opus mf1");
    let p_mf1 = parse_isobmff_tracks(&out_mf1).unwrap();
    let at_mf1 = p_mf1.audio_track().unwrap();
    assert_eq!(at_mf1.channels, 6);
    let stsd_p = &at_mf1.raw_stsd_box[16..];
    let opus_p = find_child_box(stsd_p, b"Opus").unwrap();
    let dops = find_child_box(&opus_p[28..], b"dOps").unwrap();
    assert_eq!(dops[1], 6);
    assert_eq!(dops[10], 1);
    assert_eq!(&dops[11..], &[4, 2, 0, 4, 1, 2, 3, 5]);
    assert!(list_temp_files(tmp.path()).is_empty());
}

#[test]
fn streaming_memory_64mb_synthetic_isobmff() {
    let tmp = tempfile::tempdir().unwrap();
    let vid_path = tmp.path().join("stream_v.mp4");
    let aud_path = tmp.path().join("stream_a.m4a");
    let out_path = tmp.path().join("stream_out.mp4");

    let sample_count = 1024usize;
    let payload_len = 32 * 1024usize;
    let mut payload = vec![0x5Au8; payload_len];

    let mut write_large_mp4 = |path: &Path, is_video: bool| {
        let mut stts_p = Vec::new();
        stts_p.extend_from_slice(&1u32.to_be_bytes());
        stts_p.extend_from_slice(&(sample_count as u32).to_be_bytes());
        stts_p.extend_from_slice(&(if is_video { 3000u32 } else { 1024u32 }).to_be_bytes());
        let stts = iso_full_box(b"stts", 0, 0, &stts_p);

        let mut stsc_p = Vec::new();
        stsc_p.extend_from_slice(&1u32.to_be_bytes());
        stsc_p.extend_from_slice(&1u32.to_be_bytes());
        stsc_p.extend_from_slice(&(sample_count as u32).to_be_bytes());
        stsc_p.extend_from_slice(&1u32.to_be_bytes());
        let stsc = iso_full_box(b"stsc", 0, 0, &stsc_p);

        let mut stsz_p = Vec::new();
        stsz_p.extend_from_slice(&(payload_len as u32).to_be_bytes());
        stsz_p.extend_from_slice(&(sample_count as u32).to_be_bytes());
        let stsz = iso_full_box(b"stsz", 0, 0, &stsz_p);

        let ftyp = ftyp_box();
        let stsd = if is_video {
            build_video_stsd(b"avc1", 1920, 1080, None)
        } else {
            build_audio_stsd(b"mp4a", 2, 48_000, Some(&[0x11, 0x90]))
        };
        let tkhd = build_tkhd(
            1,
            if is_video { 1920 } else { 0 },
            if is_video { 1080 } else { 0 },
        );
        let mdhd = build_mdhd(
            if is_video { 90_000 } else { 48_000 },
            sample_count as u32 * 1000,
        );
        let hdlr = build_hdlr(if is_video { b"vide" } else { b"soun" });

        let build_moov_with_offset = |off: u32| -> Vec<u8> {
            let mut stco_p = Vec::new();
            stco_p.extend_from_slice(&1u32.to_be_bytes());
            stco_p.extend_from_slice(&off.to_be_bytes());
            let stco = iso_full_box(b"stco", 0, 0, &stco_p);
            let stbl = iso_box(
                b"stbl",
                &[stsd.clone(), stts.clone(), stsc.clone(), stsz.clone(), stco].concat(),
            );
            let minf = iso_box(b"minf", &stbl);
            let mdia = iso_box(b"mdia", &[mdhd.clone(), hdlr.clone(), minf].concat());
            iso_box(b"moov", &iso_box(b"trak", &[tkhd.clone(), mdia].concat()))
        };

        let dummy_moov = build_moov_with_offset(0);
        let mdat_data_start = (ftyp.len() + dummy_moov.len() + 8) as u32;
        let moov = build_moov_with_offset(mdat_data_start);

        let mut f = BufWriter::with_capacity(256 * 1024, File::create(path).unwrap());
        f.write_all(&ftyp).unwrap();
        f.write_all(&moov).unwrap();
        let mdat_total = (8 + sample_count * payload_len) as u32;
        f.write_all(&mdat_total.to_be_bytes()).unwrap();
        f.write_all(b"mdat").unwrap();
        for i in 0..sample_count {
            payload[0] = (i & 0xFF) as u8;
            payload[payload_len - 1] = (if is_video { 0x10 } else { 0x20 }) ^ ((i >> 8) as u8);
            f.write_all(&payload).unwrap();
        }
        f.flush().unwrap();
    };

    write_large_mp4(&vid_path, true);
    write_large_mp4(&aud_path, false);

    mux_isobmff_to_faststart_mp4(&vid_path, &aud_path, &out_path).expect("mux 64MB mp4");

    let out_len = fs::metadata(&out_path).unwrap().len();
    assert!(out_len > 64 * 1024 * 1024);

    let boxes = read_top_level_boxes(&out_path);
    assert_eq!(boxes[1].0, "moov");
    assert_eq!(boxes[2].0, "mdat");

    let parsed = parse_isobmff_tracks(&out_path).expect("parse 64MB mp4");
    let vt = parsed.video_track().unwrap();
    let at = parsed.audio_track().unwrap();
    assert_eq!(vt.samples.len(), sample_count);
    assert_eq!(at.samples.len(), sample_count);
    let index_mem = (vt.samples.len() + at.samples.len()) * std::mem::size_of::<IsoSampleRecord>();
    assert_eq!(index_mem, 2048 * 24);
    assert!(index_mem < 64 * 1024);

    let first_v = read_sample_bytes(&out_path, &vt.samples[0]);
    assert_eq!(first_v[0], 0);
    assert_eq!(first_v[payload_len - 1], 0x10);
    let last_a = read_sample_bytes(&out_path, at.samples.last().unwrap());
    assert_eq!(last_a[0], ((sample_count - 1) & 0xFF) as u8);
    assert_eq!(
        last_a[payload_len - 1],
        0x20 ^ (((sample_count - 1) >> 8) as u8)
    );
}

#[test]
#[ignore]
fn bench_isobmff_4gb() {
    let tmp = tempfile::tempdir().unwrap();
    let vid_path = tmp.path().join("bench_4gb_v.mp4");
    let aud_path = tmp.path().join("bench_4gb_a.m4a");
    let out_path = tmp.path().join("bench_4gb_out.mp4");

    // 2 GiB video + 2 GiB audio = ~4 GiB total output (exercises 64-bit mdat & co64 > 4 GiB)
    let samples_per_stream = 2048usize;
    let payload_len = 1024 * 1024usize;
    let payload = vec![0x6Bu8; payload_len];

    let write_2gb_mp4 = |path: &Path, is_video: bool| {
        let mut stts_p = Vec::new();
        stts_p.extend_from_slice(&1u32.to_be_bytes());
        stts_p.extend_from_slice(&(samples_per_stream as u32).to_be_bytes());
        stts_p.extend_from_slice(&(if is_video { 3000u32 } else { 1024u32 }).to_be_bytes());
        let stts = iso_full_box(b"stts", 0, 0, &stts_p);

        let mut stsc_p = Vec::new();
        stsc_p.extend_from_slice(&1u32.to_be_bytes());
        stsc_p.extend_from_slice(&1u32.to_be_bytes());
        stsc_p.extend_from_slice(&(samples_per_stream as u32).to_be_bytes());
        stsc_p.extend_from_slice(&1u32.to_be_bytes());
        let stsc = iso_full_box(b"stsc", 0, 0, &stsc_p);

        let mut stsz_p = Vec::new();
        stsz_p.extend_from_slice(&(payload_len as u32).to_be_bytes());
        stsz_p.extend_from_slice(&(samples_per_stream as u32).to_be_bytes());
        let stsz = iso_full_box(b"stsz", 0, 0, &stsz_p);

        let ftyp = ftyp_box();
        let stsd = if is_video {
            build_video_stsd(b"avc1", 3840, 2160, None)
        } else {
            build_audio_stsd(b"mp4a", 2, 48_000, Some(&[0x11, 0x90]))
        };
        let tkhd = build_tkhd(
            1,
            if is_video { 3840 } else { 0 },
            if is_video { 2160 } else { 0 },
        );
        let mdhd = build_mdhd(
            if is_video { 90_000 } else { 48_000 },
            samples_per_stream as u32 * 1000,
        );
        let hdlr = build_hdlr(if is_video { b"vide" } else { b"soun" });

        let build_moov_co64 = |off: u64| -> Vec<u8> {
            let mut co64_p = Vec::new();
            co64_p.extend_from_slice(&1u32.to_be_bytes());
            co64_p.extend_from_slice(&off.to_be_bytes());
            let co64 = iso_full_box(b"co64", 0, 0, &co64_p);
            let stbl = iso_box(
                b"stbl",
                &[stsd.clone(), stts.clone(), stsc.clone(), stsz.clone(), co64].concat(),
            );
            let minf = iso_box(b"minf", &stbl);
            let mdia = iso_box(b"mdia", &[mdhd.clone(), hdlr.clone(), minf].concat());
            iso_box(b"moov", &iso_box(b"trak", &[tkhd.clone(), mdia].concat()))
        };

        let dummy_moov = build_moov_co64(0);
        let mdat_data_start = (ftyp.len() + dummy_moov.len() + 8) as u64;
        let moov = build_moov_co64(mdat_data_start);

        let mut f = BufWriter::with_capacity(256 * 1024, File::create(path).unwrap());
        f.write_all(&ftyp).unwrap();
        f.write_all(&moov).unwrap();
        let mdat_total = (8 + samples_per_stream * payload_len) as u32;
        f.write_all(&mdat_total.to_be_bytes()).unwrap();
        f.write_all(b"mdat").unwrap();
        for _ in 0..samples_per_stream {
            f.write_all(&payload).unwrap();
        }
        f.flush().unwrap();
    };

    write_2gb_mp4(&vid_path, true);
    write_2gb_mp4(&aud_path, false);

    let t0 = Instant::now();
    mux_isobmff_to_faststart_mp4(&vid_path, &aud_path, &out_path).expect("4 GiB ISO-BMFF mux");
    let elapsed = t0.elapsed();
    let out_bytes = fs::metadata(&out_path).unwrap().len();
    let boxes = read_top_level_boxes(&out_path);
    assert_eq!(boxes[1].0, "moov");
    assert_eq!(boxes[2].0, "mdat");
    assert!(out_bytes >= 4u64 * 1024 * 1024 * 1024);

    let mb_per_sec = (out_bytes as f64 / (1024.0 * 1024.0)) / elapsed.as_secs_f64();
    eprintln!(
        "bench_isobmff_4gb: muxed {} bytes in {:.3}s ({:.1} MiB/s), index_bytes={}",
        out_bytes,
        elapsed.as_secs_f64(),
        mb_per_sec,
        samples_per_stream * 2 * std::mem::size_of::<IsoSampleRecord>()
    );
}
