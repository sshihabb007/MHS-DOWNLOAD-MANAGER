use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use mhs_core::error::MhsError;
use mhs_muxer::detect::{ContainerKind, MediaInspection, inspect_media_file};
use mhs_muxer::ebml::{
    EbmlFrameRef, MAX_EBML_BLOCK_BYTES, MAX_EBML_RECURSION_DEPTH, MAX_MUXER_SAMPLES_PER_TRACK,
    MAX_WEBM_INFO_BYTES, MAX_WEBM_TRACKS_BYTES, WebmOpusIndex, extract_webm_opus_frames,
    mux_webm_video_and_audio, mux_webm_video_with_mp4_aac_to_mkv, parse_ebml_index,
};

// ---------------------------------------------------------------------------
// Synthetic EBML & ISO-BMFF Test Builders
// ---------------------------------------------------------------------------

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
    } else if size < 2_097_151 {
        vec![
            (0x20 | (size >> 16)) as u8,
            ((size >> 8) & 0xFF) as u8,
            (size & 0xFF) as u8,
        ]
    } else if size < 268_435_455 {
        vec![
            (0x10 | (size >> 24)) as u8,
            ((size >> 16) & 0xFF) as u8,
            ((size >> 8) & 0xFF) as u8,
            (size & 0xFF) as u8,
        ]
    } else {
        let mut out = vec![0x01];
        for shift in [48, 40, 32, 24, 16, 8, 0] {
            out.push(((size >> shift) & 0xFF) as u8);
        }
        out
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

fn ebml_header(doc_type: &str) -> Vec<u8> {
    let mut inner = Vec::new();
    inner.extend_from_slice(&ebml_elem(0x4286, &[1]));
    inner.extend_from_slice(&ebml_elem(0x42F7, &[1]));
    inner.extend_from_slice(&ebml_elem(0x42F2, &[4]));
    inner.extend_from_slice(&ebml_elem(0x42F3, &[8]));
    inner.extend_from_slice(&ebml_elem(0x4282, doc_type.as_bytes()));
    inner.extend_from_slice(&ebml_elem(0x4287, &[4]));
    inner.extend_from_slice(&ebml_elem(0x4285, &[2]));
    ebml_elem(0x1A45_DFA3, &inner)
}

fn ebml_info(timecode_scale_ns: u64) -> Vec<u8> {
    let mut inner = Vec::new();
    inner.extend_from_slice(&ebml_elem(0x002A_D7B1, &encode_uint_be(timecode_scale_ns)));
    ebml_elem(0x1549_A966, &inner)
}

fn video_track_entry(track_num: u64, track_uid: u64, width: u64, height: u64) -> Vec<u8> {
    let mut video = Vec::new();
    video.extend_from_slice(&ebml_elem(0xB0, &encode_uint_be(width)));
    video.extend_from_slice(&ebml_elem(0xBA, &encode_uint_be(height)));

    let mut entry = Vec::new();
    entry.extend_from_slice(&ebml_elem(0xD7, &encode_uint_be(track_num)));
    entry.extend_from_slice(&ebml_elem(0x73C5, &encode_uint_be(track_uid)));
    entry.extend_from_slice(&ebml_elem(0x83, &[1]));
    entry.extend_from_slice(&ebml_elem(0x86, b"V_VP9"));
    entry.extend_from_slice(&ebml_elem(0xE0, &video));
    ebml_elem(0xAE, &entry)
}

fn sample_opus_head() -> Vec<u8> {
    let mut head = Vec::with_capacity(19);
    head.extend_from_slice(b"OpusHead");
    head.push(1); // version
    head.push(2); // channels
    head.extend_from_slice(&312u16.to_le_bytes()); // pre-skip
    head.extend_from_slice(&48000u32.to_le_bytes()); // input sample rate
    head.extend_from_slice(&0i16.to_le_bytes()); // output gain
    head.push(0); // channel mapping family
    head
}

fn audio_opus_track_entry(track_num: u64, track_uid: u64, opus_head: &[u8]) -> Vec<u8> {
    let mut audio = Vec::new();
    audio.extend_from_slice(&ebml_elem(0xB5, &48000.0f64.to_be_bytes()));
    audio.extend_from_slice(&ebml_elem(0x9F, &[2]));

    let mut entry = Vec::new();
    entry.extend_from_slice(&ebml_elem(0xD7, &encode_uint_be(track_num)));
    entry.extend_from_slice(&ebml_elem(0x73C5, &encode_uint_be(track_uid)));
    entry.extend_from_slice(&ebml_elem(0x83, &[2]));
    entry.extend_from_slice(&ebml_elem(0x86, b"A_OPUS"));
    entry.extend_from_slice(&ebml_elem(0x63A2, opus_head));
    entry.extend_from_slice(&ebml_elem(0xE1, &audio));
    ebml_elem(0xAE, &entry)
}

fn simple_block(track_num: u64, rel_tc: i16, flags: u8, payload: &[u8]) -> Vec<u8> {
    let mut inner = Vec::with_capacity(4 + payload.len());
    assert!(track_num < 127);
    inner.push((0x80 | track_num) as u8);
    inner.extend_from_slice(&rel_tc.to_be_bytes());
    inner.push(flags);
    inner.extend_from_slice(payload);
    ebml_elem(0xA3, &inner)
}

fn block_group_block(
    track_num: u64,
    rel_tc: i16,
    payload: &[u8],
    reference_tc: Option<i64>,
) -> Vec<u8> {
    let mut blk = Vec::with_capacity(4 + payload.len());
    assert!(track_num < 127);
    blk.push((0x80 | track_num) as u8);
    blk.extend_from_slice(&rel_tc.to_be_bytes());
    blk.push(0x00);
    blk.extend_from_slice(payload);

    let mut group = ebml_elem(0xA1, &blk);
    if let Some(ref_val) = reference_tc {
        let ref_bytes = (ref_val as i16).to_be_bytes();
        group.extend_from_slice(&ebml_elem(0xFB, &ref_bytes));
    }
    ebml_elem(0xA0, &group)
}

fn build_webm_file(path: &Path, track_entry: &[u8], clusters: &[(u64, Vec<Vec<u8>>)]) {
    let mut seg = Vec::new();
    seg.extend_from_slice(&ebml_info(1_000_000));
    seg.extend_from_slice(&ebml_elem(0x1654_AE6B, track_entry));
    for (cluster_tc, blocks) in clusters {
        let mut c_inner = ebml_elem(0xE7, &encode_uint_be(*cluster_tc));
        for b in blocks {
            c_inner.extend_from_slice(b);
        }
        seg.extend_from_slice(&ebml_elem(0x1F43_B675, &c_inner));
    }

    let mut out = ebml_header("webm");
    out.extend_from_slice(&encode_ebml_id(0x1853_8067));
    out.extend_from_slice(&[0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
    out.extend_from_slice(&seg);
    fs::write(path, out).expect("write synthetic webm");
}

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

struct Mp4Spec<'a> {
    has_video: bool,
    has_audio: bool,
    video_entry_fourcc: &'a [u8; 4],
    audio_entry_fourcc: &'a [u8; 4],
    pssh_top_level: bool,
    pssh_in_moov: bool,
    mdat_payload: &'a [u8],
}

fn build_minimal_mp4(path: &Path, spec: &Mp4Spec<'_>) {
    let ftyp = iso_box(b"ftyp", b"isom\x00\x00\x02\x00isommp41");

    let mut moov_inner = Vec::new();
    if spec.pssh_in_moov {
        moov_inner.extend_from_slice(&iso_full_box(b"pssh", 0, 0, &[0xAA; 20]));
    }

    let make_trak = |track_id: u32, handler: &[u8; 4], sample_fourcc: &[u8; 4]| -> Vec<u8> {
        let mut tkhd = vec![0u8; 80];
        tkhd[8..12].copy_from_slice(&track_id.to_be_bytes());
        let tkhd_box = iso_full_box(b"tkhd", 0, 1, &tkhd);

        let mut hdlr = vec![0u8; 4];
        hdlr.extend_from_slice(handler);
        hdlr.extend_from_slice(b"\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00Track\x00");
        let hdlr_box = iso_full_box(b"hdlr", 0, 0, &hdlr);

        let sample_entry_body = vec![0u8; 28];
        let sample_entry = iso_box(sample_fourcc, &sample_entry_body);
        let mut stsd_payload = Vec::new();
        stsd_payload.extend_from_slice(&1u32.to_be_bytes());
        stsd_payload.extend_from_slice(&sample_entry);
        let stsd_box = iso_full_box(b"stsd", 0, 0, &stsd_payload);
        let stbl_box = iso_box(b"stbl", &stsd_box);
        let minf_box = iso_box(b"minf", &stbl_box);

        let mut mdia_inner = Vec::new();
        mdia_inner.extend_from_slice(&hdlr_box);
        mdia_inner.extend_from_slice(&minf_box);
        let mdia_box = iso_box(b"mdia", &mdia_inner);

        let mut trak_inner = Vec::new();
        trak_inner.extend_from_slice(&tkhd_box);
        trak_inner.extend_from_slice(&mdia_box);
        iso_box(b"trak", &trak_inner)
    };

    if spec.has_video {
        moov_inner.extend_from_slice(&make_trak(1, b"vide", spec.video_entry_fourcc));
    }
    if spec.has_audio {
        moov_inner.extend_from_slice(&make_trak(2, b"soun", spec.audio_entry_fourcc));
    }

    let moov = iso_box(b"moov", &moov_inner);
    let mdat = iso_box(b"mdat", spec.mdat_payload);

    let mut file_bytes = Vec::new();
    file_bytes.extend_from_slice(&ftyp);
    if spec.pssh_top_level {
        file_bytes.extend_from_slice(&iso_full_box(b"pssh", 0, 0, &[0xBB; 20]));
    }
    file_bytes.extend_from_slice(&moov);
    file_bytes.extend_from_slice(&mdat);
    fs::write(path, file_bytes).expect("write synthetic mp4");
}

fn read_frame_bytes(path: &Path, frame: &EbmlFrameRef) -> Vec<u8> {
    let mut f = File::open(path).expect("open media file");
    f.seek(SeekFrom::Start(frame.file_offset))
        .expect("seek frame offset");
    let mut buf = vec![0u8; frame.size as usize];
    f.read_exact(&mut buf).expect("read frame payload");
    buf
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

// ---------------------------------------------------------------------------
// Required Tests
// ---------------------------------------------------------------------------

#[test]
fn ebml_frame_ref_exact_24_byte_layout() {
    assert_eq!(
        std::mem::size_of::<EbmlFrameRef>(),
        24,
        "EbmlFrameRef must be packed to exactly 24 bytes with zero padding bloat"
    );
    assert_eq!(std::mem::align_of::<EbmlFrameRef>(), 8);
    assert_eq!(MAX_WEBM_INFO_BYTES, 1024 * 1024);
    assert_eq!(MAX_WEBM_TRACKS_BYTES, 8 * 1024 * 1024);
    assert_eq!(MAX_EBML_BLOCK_BYTES, 32 * 1024 * 1024);
    assert_eq!(MAX_MUXER_SAMPLES_PER_TRACK, 5_000_000);
    assert_eq!(MAX_EBML_RECURSION_DEPTH, 32);
}

#[test]
fn mux_webm_video_and_audio_roundtrip_sorted_and_byte_exact() {
    let tmp = tempfile::tempdir().unwrap();
    let vid_path = tmp.path().join("video_only.webm");
    let aud_path = tmp.path().join("audio_only.webm");
    let out_path = tmp.path().join("muxed.webm");

    let v_p0 = vec![0x11u8; 128];
    let v_p1 = vec![0x22u8; 96];
    let v_p2 = vec![0x33u8; 256];
    let v_p3 = vec![0x44u8; 180];

    let a_p0 = vec![0xA0u8; 64];
    let a_p1 = vec![0xA1u8; 64];
    let a_p2 = vec![0xA2u8; 80];
    let a_p3 = vec![0xA3u8; 72];

    // Video uses non-1 original TrackNumber=5 across two clusters, mixing SimpleBlock and BlockGroup/Block
    build_webm_file(
        &vid_path,
        &video_track_entry(5, 500, 1920, 1080),
        &[
            (
                0,
                vec![
                    simple_block(5, 0, 0x80, &v_p0),
                    block_group_block(5, 33, &v_p1, Some(-33)),
                ],
            ),
            (
                2600,
                vec![
                    simple_block(5, 0, 0x80, &v_p2),
                    simple_block(5, 33, 0x00, &v_p3),
                ],
            ),
        ],
    );

    let opus_head = sample_opus_head();
    // Audio uses original TrackNumber=1 (must be rewritten to 2 in output)
    build_webm_file(
        &aud_path,
        &audio_opus_track_entry(1, 700, &opus_head),
        &[
            (
                0,
                vec![
                    simple_block(1, 0, 0x80, &a_p0),
                    block_group_block(1, 20, &a_p1, None),
                ],
            ),
            (
                2550,
                vec![
                    simple_block(1, 0, 0x80, &a_p2),
                    simple_block(1, 60, 0x80, &a_p3),
                ],
            ),
        ],
    );

    mux_webm_video_and_audio(&vid_path, &aud_path, &out_path).expect("mux webm+webm");

    let insp = inspect_media_file(&out_path).expect("inspect muxed webm");
    assert_eq!(
        insp,
        MediaInspection {
            container: ContainerKind::Webm,
            is_encrypted_drm: false,
            has_video: true,
            has_audio: true,
        }
    );

    let parsed = parse_ebml_index(&out_path).expect("parse muxed webm back");
    assert_eq!(parsed.doc_type, "webm");
    assert_eq!(parsed.timecode_scale_ns, 1_000_000);

    let vt = parsed.video_track.as_ref().expect("video track");
    assert_eq!(vt.track_number, 1);
    assert_eq!(vt.track_uid, Some(1));
    assert_eq!(vt.codec_id, "V_VP9");
    assert_eq!(vt.width, Some(1920));
    assert_eq!(vt.height, Some(1080));

    let at = parsed.audio_track.as_ref().expect("audio track");
    assert_eq!(at.track_number, 2);
    assert_eq!(at.track_uid, Some(2));
    assert_eq!(at.codec_id, "A_OPUS");
    assert_eq!(at.codec_private.as_deref(), Some(opus_head.as_slice()));

    assert_eq!(parsed.frames.len(), 8);
    // Verify monotonic sorting across clusters and track ordering on ties (0ms: video track 1 before audio track 2)
    let expected: Vec<(i64, u8, bool, &[u8])> = vec![
        (0, 1, true, &v_p0),
        (0, 2, true, &a_p0),
        (20, 2, true, &a_p1),
        (33, 1, false, &v_p1),
        (2550, 2, true, &a_p2),
        (2600, 1, true, &v_p2),
        (2610, 2, true, &a_p3),
        (2633, 1, false, &v_p3),
    ];

    for (idx, ((exp_ts, exp_trk, exp_kf, exp_bytes), frame)) in
        expected.iter().zip(parsed.frames.iter()).enumerate()
    {
        assert_eq!(frame.ts_ms, *exp_ts, "frame {idx} timestamp mismatch");
        assert_eq!(frame.track_num, *exp_trk, "frame {idx} track mismatch");
        assert_eq!(
            (frame.flags & 0x80) != 0,
            *exp_kf,
            "frame {idx} keyframe mismatch"
        );
        let actual = read_frame_bytes(&out_path, frame);
        assert_eq!(
            actual.as_slice(),
            *exp_bytes,
            "frame {idx} payload mismatch"
        );
    }

    // Ensure no leftover .mux.tmp files remain
    let leftovers: Vec<PathBuf> = fs::read_dir(tmp.path())
        .unwrap()
        .filter_map(|e| e.ok().map(|x| x.path()))
        .filter(|p| p.to_string_lossy().contains(".mux.tmp"))
        .collect();
    assert!(leftovers.is_empty(), "leftover temp files: {leftovers:?}");
}

#[test]
fn mux_webm_video_with_mp4_aac_to_mkv_produces_matroska_aac_track() {
    let tmp = tempfile::tempdir().unwrap();
    let webm_vid = tmp.path().join("vid.webm");
    let mp4_aud = tmp.path().join("aud.m4a");
    let out_mkv = tmp.path().join("out.mkv");

    let v0 = vec![0x55u8; 300];
    let v1 = vec![0x66u8; 200];
    build_webm_file(
        &webm_vid,
        &video_track_entry(1, 1, 1280, 720),
        &[(
            0,
            vec![
                simple_block(1, 0, 0x80, &v0),
                simple_block(1, 40, 0x00, &v1),
            ],
        )],
    );

    let aac0 = vec![0xDEu8; 100];
    let aac1 = vec![0xADu8; 110];
    let mut mdat_payload = Vec::new();
    mdat_payload.extend_from_slice(&aac0);
    mdat_payload.extend_from_slice(&aac1);

    build_minimal_mp4(
        &mp4_aud,
        &Mp4Spec {
            has_video: false,
            has_audio: true,
            video_entry_fourcc: b"avc1",
            audio_entry_fourcc: b"mp4a",
            pssh_top_level: false,
            pssh_in_moov: false,
            mdat_payload: &mdat_payload,
        },
    );

    // Find mdat payload start offset at end of mp4_aud
    let total_mp4_len = fs::metadata(&mp4_aud).unwrap().len();
    let mdat_data_start = total_mp4_len - mdat_payload.len() as u64;

    let audio_frames = vec![
        EbmlFrameRef {
            file_offset: mdat_data_start,
            ts_ms: 0,
            size: aac0.len() as u32,
            source_idx: 1,
            track_num: 2,
            flags: 0x80,
            _pad: 0,
        },
        EbmlFrameRef {
            file_offset: mdat_data_start + aac0.len() as u64,
            ts_ms: 23,
            size: aac1.len() as u32,
            source_idx: 1,
            track_num: 2,
            flags: 0x80,
            _pad: 0,
        },
    ];

    let asc = [0x12u8, 0x10u8]; // AAC-LC 44.1 kHz stereo
    mux_webm_video_with_mp4_aac_to_mkv(
        &webm_vid,
        &mp4_aud,
        &out_mkv,
        &asc,
        44_100.0,
        2,
        &audio_frames,
    )
    .expect("mux webm+aac to mkv");

    let parsed = parse_ebml_index(&out_mkv).expect("parse muxed mkv");
    assert_eq!(parsed.doc_type, "matroska");

    let vt = parsed.video_track.as_ref().expect("video track");
    assert_eq!(vt.track_number, 1);
    assert_eq!(vt.codec_id, "V_VP9");

    let at = parsed.audio_track.as_ref().expect("audio track");
    assert_eq!(at.track_number, 2);
    assert_eq!(at.codec_id, "A_AAC");
    assert_eq!(at.codec_private.as_deref(), Some(asc.as_slice()));
    assert_eq!(at.channels, Some(2));
    assert_eq!(at.sample_rate_hz, Some(44_100.0));

    assert_eq!(parsed.frames.len(), 4);
    assert_eq!(parsed.frames[0].ts_ms, 0);
    assert_eq!(parsed.frames[0].track_num, 1);
    assert_eq!(read_frame_bytes(&out_mkv, &parsed.frames[0]), v0);

    assert_eq!(parsed.frames[1].ts_ms, 0);
    assert_eq!(parsed.frames[1].track_num, 2);
    assert_eq!(read_frame_bytes(&out_mkv, &parsed.frames[1]), aac0);

    assert_eq!(parsed.frames[2].ts_ms, 23);
    assert_eq!(parsed.frames[2].track_num, 2);
    assert_eq!(read_frame_bytes(&out_mkv, &parsed.frames[2]), aac1);

    assert_eq!(parsed.frames[3].ts_ms, 40);
    assert_eq!(parsed.frames[3].track_num, 1);
    assert_eq!(read_frame_bytes(&out_mkv, &parsed.frames[3]), v1);
}

#[test]
fn extract_webm_opus_frames_returns_opus_head_and_zero_copy_offsets() {
    let tmp = tempfile::tempdir().unwrap();
    let opus_path = tmp.path().join("opus_audio.webm");

    let opus_head = sample_opus_head();
    let f0 = vec![0x78u8, 0x01, 0x02, 0x03];
    let f1 = vec![0x78u8, 0x04, 0x05, 0x06, 0x07];
    let f2 = vec![0x78u8, 0x08, 0x09];

    build_webm_file(
        &opus_path,
        &audio_opus_track_entry(3, 300, &opus_head),
        &[(
            100,
            vec![
                simple_block(3, 0, 0x80, &f0),
                block_group_block(3, 20, &f1, None),
                simple_block(3, 40, 0x80, &f2),
            ],
        )],
    );

    let index: WebmOpusIndex = extract_webm_opus_frames(&opus_path).expect("extract opus index");
    assert_eq!(index.codec_private, opus_head);
    assert_eq!(index.sample_rate_hz, 48_000.0);
    assert_eq!(index.channels, 2);
    assert_eq!(index.frames.len(), 3);

    assert_eq!(index.frames[0].ts_ms, 100);
    assert_eq!(read_frame_bytes(&opus_path, &index.frames[0]), f0);
    assert_eq!(index.frames[1].ts_ms, 120);
    assert_eq!(read_frame_bytes(&opus_path, &index.frames[1]), f1);
    assert_eq!(index.frames[2].ts_ms, 140);
    assert_eq!(read_frame_bytes(&opus_path, &index.frames[2]), f2);
}

#[test]
fn inspect_and_reject_drm_protected_webm_and_mp4() {
    let tmp = tempfile::tempdir().unwrap();

    // Clean WebM + clean MP4 inspection baseline
    let clean_webm = tmp.path().join("clean.webm");
    build_webm_file(
        &clean_webm,
        &video_track_entry(1, 1, 640, 360),
        &[(0, vec![simple_block(1, 0, 0x80, &[1, 2, 3, 4])])],
    );
    assert_eq!(
        inspect_media_file(&clean_webm).unwrap(),
        MediaInspection {
            container: ContainerKind::Webm,
            is_encrypted_drm: false,
            has_video: true,
            has_audio: false,
        }
    );

    let clean_mp4 = tmp.path().join("clean.mp4");
    build_minimal_mp4(
        &clean_mp4,
        &Mp4Spec {
            has_video: true,
            has_audio: true,
            video_entry_fourcc: b"avc1",
            audio_entry_fourcc: b"mp4a",
            pssh_top_level: false,
            pssh_in_moov: false,
            mdat_payload: &[0; 16],
        },
    );
    assert_eq!(
        inspect_media_file(&clean_mp4).unwrap(),
        MediaInspection {
            container: ContainerKind::Mp4,
            is_encrypted_drm: false,
            has_video: true,
            has_audio: true,
        }
    );

    // Unknown/short file
    let unknown_file = tmp.path().join("short.bin");
    fs::write(&unknown_file, b"short").unwrap();
    assert_eq!(
        inspect_media_file(&unknown_file).unwrap(),
        MediaInspection {
            container: ContainerKind::Unknown,
            is_encrypted_drm: false,
            has_video: false,
            has_audio: false,
        }
    );

    // WebM DRM: nested 0x6D80 -> 0x6240 -> 0x5035
    let drm_webm_nested = tmp.path().join("drm_nested.webm");
    let mut inner_payload = Vec::new();
    let enc = ebml_elem(0x5035, &[0x47, 0xE1, 0x81, 0x05]);
    let enc_entry = ebml_elem(0x6240, &enc);
    let encs = ebml_elem(0x6D80, &enc_entry);
    let mut drm_entry = Vec::new();
    drm_entry.extend_from_slice(&ebml_elem(0xD7, &[1]));
    drm_entry.extend_from_slice(&ebml_elem(0x83, &[1]));
    drm_entry.extend_from_slice(&ebml_elem(0x86, b"V_VP9"));
    drm_entry.extend_from_slice(&encs);
    inner_payload.extend_from_slice(&ebml_elem(0xAE, &drm_entry));
    build_webm_file(
        &drm_webm_nested,
        &inner_payload,
        &[(0, vec![simple_block(1, 0, 0x80, &[0xAA; 16])])],
    );

    let insp_nested = inspect_media_file(&drm_webm_nested).unwrap();
    assert_eq!(insp_nested.container, ContainerKind::Webm);
    assert!(insp_nested.is_encrypted_drm);

    // WebM DRM: direct 0x6240 and direct 0x5035 inside TrackEntry
    for (name, elem_id) in [("drm_6240.webm", 0x6240u32), ("drm_5035.webm", 0x5035u32)] {
        let drm_p = tmp.path().join(name);
        let mut entry = Vec::new();
        entry.extend_from_slice(&ebml_elem(0xD7, &[1]));
        entry.extend_from_slice(&ebml_elem(0x83, &[2]));
        entry.extend_from_slice(&ebml_elem(0x86, b"A_OPUS"));
        entry.extend_from_slice(&ebml_elem(elem_id, &[1, 2, 3, 4]));
        build_webm_file(
            &drm_p,
            &ebml_elem(0xAE, &entry),
            &[(0, vec![simple_block(1, 0, 0x80, &[0xBB; 8])])],
        );

        let insp = inspect_media_file(&drm_p).unwrap();
        assert_eq!(insp.container, ContainerKind::Webm);
        assert!(insp.is_encrypted_drm, "{name} should flag DRM");

        let out_p = tmp.path().join(format!("out_{name}"));
        let err = mux_webm_video_and_audio(&clean_webm, &drm_p, &out_p).unwrap_err();
        assert!(
            matches!(err, MhsError::DrmProtected(_)),
            "expected DrmProtected for {name}, got {err:?}"
        );
        let err2 = extract_webm_opus_frames(&drm_p).unwrap_err();
        assert!(
            matches!(err2, MhsError::DrmProtected(_)),
            "expected DrmProtected from extract_webm_opus_frames for {name}, got {err2:?}"
        );
    }

    let out_nested = tmp.path().join("out_nested.webm");
    let opus_clean = tmp.path().join("clean_opus.webm");
    build_webm_file(
        &opus_clean,
        &audio_opus_track_entry(1, 1, &sample_opus_head()),
        &[(0, vec![simple_block(1, 0, 0x80, &[1, 2, 3, 4])])],
    );
    assert!(matches!(
        mux_webm_video_and_audio(&drm_webm_nested, &opus_clean, &out_nested),
        Err(MhsError::DrmProtected(_))
    ));

    // MP4 DRM: pssh inside moov, top-level pssh, encv, enca
    let mp4_pssh_moov = tmp.path().join("pssh_moov.mp4");
    build_minimal_mp4(
        &mp4_pssh_moov,
        &Mp4Spec {
            has_video: true,
            has_audio: false,
            video_entry_fourcc: b"avc1",
            audio_entry_fourcc: b"mp4a",
            pssh_top_level: false,
            pssh_in_moov: true,
            mdat_payload: &[0; 16],
        },
    );
    assert!(inspect_media_file(&mp4_pssh_moov).unwrap().is_encrypted_drm);

    let mp4_pssh_top = tmp.path().join("pssh_top.mp4");
    build_minimal_mp4(
        &mp4_pssh_top,
        &Mp4Spec {
            has_video: false,
            has_audio: true,
            video_entry_fourcc: b"avc1",
            audio_entry_fourcc: b"mp4a",
            pssh_top_level: true,
            pssh_in_moov: false,
            mdat_payload: &[0; 16],
        },
    );
    assert!(inspect_media_file(&mp4_pssh_top).unwrap().is_encrypted_drm);

    let mp4_encv = tmp.path().join("encv.mp4");
    build_minimal_mp4(
        &mp4_encv,
        &Mp4Spec {
            has_video: true,
            has_audio: false,
            video_entry_fourcc: b"encv",
            audio_entry_fourcc: b"mp4a",
            pssh_top_level: false,
            pssh_in_moov: false,
            mdat_payload: &[0; 16],
        },
    );
    assert!(inspect_media_file(&mp4_encv).unwrap().is_encrypted_drm);

    let mp4_enca = tmp.path().join("enca.mp4");
    build_minimal_mp4(
        &mp4_enca,
        &Mp4Spec {
            has_video: false,
            has_audio: true,
            video_entry_fourcc: b"avc1",
            audio_entry_fourcc: b"enca",
            pssh_top_level: false,
            pssh_in_moov: false,
            mdat_payload: &[0; 16],
        },
    );
    assert!(inspect_media_file(&mp4_enca).unwrap().is_encrypted_drm);

    // Reject DRM MP4 audio and DRM WebM video in MKV muxer
    let dummy_frame = vec![EbmlFrameRef {
        file_offset: 0,
        ts_ms: 0,
        size: 4,
        source_idx: 1,
        track_num: 2,
        flags: 0x80,
        _pad: 0,
    }];
    let mkv_out = tmp.path().join("drm.mkv");
    assert!(matches!(
        mux_webm_video_with_mp4_aac_to_mkv(
            &clean_webm,
            &mp4_enca,
            &mkv_out,
            &[0x12, 0x10],
            44_100.0,
            2,
            &dummy_frame,
        ),
        Err(MhsError::DrmProtected(_))
    ));
    assert!(matches!(
        mux_webm_video_with_mp4_aac_to_mkv(
            &drm_webm_nested,
            &clean_mp4,
            &mkv_out,
            &[0x12, 0x10],
            44_100.0,
            2,
            &dummy_frame,
        ),
        Err(MhsError::DrmProtected(_))
    ));
}

#[test]
fn adversarial_ebml_limits_and_malformed_vints_fail_closed() {
    let tmp = tempfile::tempdir().unwrap();

    // 1. Recursion depth: 32 nested BlockGroups inside Cluster -> passes; 33 -> fails closed with MuxerError
    let make_nested_bg = |depth: usize| -> Vec<u8> {
        let mut node = block_group_block(1, 0, &[0x42; 8], None);
        for _ in 1..depth {
            node = ebml_elem(0xA0, &node);
        }
        node
    };

    let depth_32 = tmp.path().join("depth32.webm");
    build_webm_file(
        &depth_32,
        &video_track_entry(1, 1, 640, 360),
        &[(0, vec![make_nested_bg(MAX_EBML_RECURSION_DEPTH)])],
    );
    let parsed_32 = parse_ebml_index(&depth_32).expect("depth 32 should succeed");
    assert_eq!(parsed_32.frames.len(), 1);

    let depth_33 = tmp.path().join("depth33.webm");
    build_webm_file(
        &depth_33,
        &video_track_entry(1, 1, 640, 360),
        &[(0, vec![make_nested_bg(MAX_EBML_RECURSION_DEPTH + 1)])],
    );
    assert!(matches!(
        parse_ebml_index(&depth_33),
        Err(MhsError::MuxerError(_))
    ));

    // 2. Oversized SimpleBlock (> 32 MiB) fails closed without reading 32 MiB
    let huge_blk_path = tmp.path().join("huge_block.webm");
    let huge_sz = (MAX_EBML_BLOCK_BYTES as u64) + 1;
    let mut blk_hdr = encode_ebml_id(0xA3);
    blk_hdr.extend_from_slice(&encode_ebml_size(huge_sz));
    blk_hdr.extend_from_slice(&[0x81, 0x00, 0x00, 0x80, 0xAA]);
    build_webm_file(
        &huge_blk_path,
        &video_track_entry(1, 1, 640, 360),
        &[(0, vec![blk_hdr])],
    );
    assert!(matches!(
        parse_ebml_index(&huge_blk_path),
        Err(MhsError::MuxerError(_))
    ));

    // 3. Oversized Info (> 1 MiB) and Tracks (> 8 MiB) fail closed
    let huge_info_path = tmp.path().join("huge_info.webm");
    let mut raw_info = ebml_header("webm");
    raw_info.extend_from_slice(&encode_ebml_id(0x1853_8067));
    raw_info.extend_from_slice(&[0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
    raw_info.extend_from_slice(&encode_ebml_id(0x1549_A966));
    raw_info.extend_from_slice(&encode_ebml_size((MAX_WEBM_INFO_BYTES as u64) + 1));
    fs::write(&huge_info_path, raw_info).unwrap();
    assert!(matches!(
        parse_ebml_index(&huge_info_path),
        Err(MhsError::MuxerError(_))
    ));

    let huge_tracks_path = tmp.path().join("huge_tracks.webm");
    let mut raw_tracks = ebml_header("webm");
    raw_tracks.extend_from_slice(&encode_ebml_id(0x1853_8067));
    raw_tracks.extend_from_slice(&[0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
    raw_tracks.extend_from_slice(&encode_ebml_id(0x1654_AE6B));
    raw_tracks.extend_from_slice(&encode_ebml_size((MAX_WEBM_TRACKS_BYTES as u64) + 1));
    fs::write(&huge_tracks_path, raw_tracks).unwrap();
    assert!(matches!(
        parse_ebml_index(&huge_tracks_path),
        Err(MhsError::MuxerError(_))
    ));

    // 4. Malformed / overflowed VINTs fail closed
    let bad_vint_id = tmp.path().join("bad_vint_id.webm");
    let mut bytes_id = ebml_header("webm");
    bytes_id.extend_from_slice(&[0x00, 0x81, 0x00, 0x00]); // 0x00 invalid ID leading byte
    fs::write(&bad_vint_id, bytes_id).unwrap();
    assert!(matches!(
        parse_ebml_index(&bad_vint_id),
        Err(MhsError::MuxerError(_))
    ));

    let bad_vint_size = tmp.path().join("bad_vint_size.webm");
    let mut bytes_sz = ebml_header("webm");
    bytes_sz.extend_from_slice(&encode_ebml_id(0x1853_8067));
    bytes_sz.push(0x00); // 0x00 invalid size leading byte
    bytes_sz.extend_from_slice(&[0x00; 12]);
    fs::write(&bad_vint_size, bytes_sz).unwrap();
    assert!(matches!(
        parse_ebml_index(&bad_vint_size),
        Err(MhsError::MuxerError(_))
    ));

    // Size VINT overflowing file bounds inside Cluster
    let overflow_sz = tmp.path().join("overflow_sz.webm");
    let mut bad_blk = encode_ebml_id(0xA3);
    bad_blk.extend_from_slice(&[0x01, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00]); // 4 GiB inside tiny file
    bad_blk.extend_from_slice(&[0x81, 0x00, 0x00, 0x80]);
    build_webm_file(
        &overflow_sz,
        &video_track_entry(1, 1, 640, 360),
        &[(0, vec![bad_blk])],
    );
    assert!(matches!(
        parse_ebml_index(&overflow_sz),
        Err(MhsError::MuxerError(_))
    ));
}

#[test]
fn reparse_point_rejected_and_temp_file_cleaned_on_error() {
    let tmp = tempfile::tempdir().unwrap();
    let real_dir = tmp.path().join("real");
    let link_dir = tmp.path().join("junction");
    fs::create_dir_all(&real_dir).unwrap();
    create_junction(&link_dir, &real_dir);

    let vid_real = real_dir.join("v.webm");
    let aud_real = real_dir.join("a.webm");
    build_webm_file(
        &vid_real,
        &video_track_entry(1, 1, 640, 360),
        &[(0, vec![simple_block(1, 0, 0x80, &[1, 2, 3, 4])])],
    );
    build_webm_file(
        &aud_real,
        &audio_opus_track_entry(1, 1, &sample_opus_head()),
        &[(0, vec![simple_block(1, 0, 0x80, &[5, 6, 7, 8])])],
    );

    let vid_via_junction = link_dir.join("v.webm");
    let out_via_junction = link_dir.join("out.webm");
    let out_real = real_dir.join("out.webm");

    assert!(matches!(
        inspect_media_file(&vid_via_junction),
        Err(MhsError::PathUnsafe(_))
    ));
    assert!(matches!(
        extract_webm_opus_frames(&link_dir.join("a.webm")),
        Err(MhsError::PathUnsafe(_))
    ));
    assert!(matches!(
        mux_webm_video_and_audio(&vid_via_junction, &aud_real, &out_real),
        Err(MhsError::PathUnsafe(_))
    ));
    assert!(matches!(
        mux_webm_video_and_audio(&vid_real, &aud_real, &out_via_junction),
        Err(MhsError::PathUnsafe(_))
    ));

    // Error mid-Pass-2 (out-of-bounds MP4 frame offset) must fail closed AND clean up *.mux.tmp
    let mp4_aud = real_dir.join("a.m4a");
    build_minimal_mp4(
        &mp4_aud,
        &Mp4Spec {
            has_video: false,
            has_audio: true,
            video_entry_fourcc: b"avc1",
            audio_entry_fourcc: b"mp4a",
            pssh_top_level: false,
            pssh_in_moov: false,
            mdat_payload: &[0x11; 8],
        },
    );
    let oob_frames = vec![EbmlFrameRef {
        file_offset: 999_999,
        ts_ms: 0,
        size: 16,
        source_idx: 1,
        track_num: 2,
        flags: 0x80,
        _pad: 0,
    }];
    let mkv_fail = real_dir.join("fail.mkv");
    let res = mux_webm_video_with_mp4_aac_to_mkv(
        &vid_real,
        &mp4_aud,
        &mkv_fail,
        &[0x12, 0x10],
        44_100.0,
        2,
        &oob_frames,
    );
    assert!(matches!(res, Err(MhsError::MuxerError(_))));
    assert!(!mkv_fail.exists());

    let leftovers: Vec<PathBuf> = fs::read_dir(&real_dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|x| x.path()))
        .filter(|p| p.to_string_lossy().contains(".mux.tmp"))
        .collect();
    assert!(
        leftovers.is_empty(),
        "temp files leaked after failure: {leftovers:?}"
    );
}

#[test]
fn streaming_memory_64mb_synthetic_webm() {
    let tmp = tempfile::tempdir().unwrap();
    let vid_path = tmp.path().join("stream_v.webm");
    let aud_path = tmp.path().join("stream_a.webm");
    let out_path = tmp.path().join("stream_out.webm");

    // 1024 video frames * 32 KiB + 1024 audio frames * 32 KiB = 64 MiB payload across 2048 frames
    let frame_count = 1024usize;
    let payload_len = 32 * 1024usize;
    let mut payload = vec![0x5Au8; payload_len];

    let mut write_large_webm = |path: &Path, track_entry: &[u8], frames: usize, step_ms: i64| {
        let mut f = std::io::BufWriter::with_capacity(256 * 1024, File::create(path).unwrap());
        f.write_all(&ebml_header("webm")).unwrap();
        f.write_all(&encode_ebml_id(0x1853_8067)).unwrap();
        f.write_all(&[0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF])
            .unwrap();
        f.write_all(&ebml_info(1_000_000)).unwrap();
        f.write_all(&ebml_elem(0x1654_AE6B, track_entry)).unwrap();

        let cluster_tc = ebml_elem(0xE7, &[0]);
        let blk_elem_len = 1 + encode_ebml_size((4 + payload_len) as u64).len() + 4 + payload_len;
        let cluster_len = cluster_tc.len() + frames * blk_elem_len;
        f.write_all(&encode_ebml_id(0x1F43_B675)).unwrap();
        f.write_all(&encode_ebml_size(cluster_len as u64)).unwrap();
        f.write_all(&cluster_tc).unwrap();

        for i in 0..frames {
            let rel_tc = (i as i64 * step_ms) as i16;
            payload[0] = (i & 0xFF) as u8;
            payload[payload_len - 1] = ((i >> 8) & 0xFF) as u8;
            let sb_sz = encode_ebml_size((4 + payload_len) as u64);
            f.write_all(&[0xA3]).unwrap();
            f.write_all(&sb_sz).unwrap();
            f.write_all(&[0x81]).unwrap();
            f.write_all(&rel_tc.to_be_bytes()).unwrap();
            f.write_all(&[if i % 30 == 0 { 0x80 } else { 0x00 }])
                .unwrap();
            f.write_all(&payload).unwrap();
        }
        f.flush().unwrap();
    };

    write_large_webm(
        &vid_path,
        &video_track_entry(1, 1, 3840, 2160),
        frame_count,
        10,
    );
    write_large_webm(
        &aud_path,
        &audio_opus_track_entry(1, 1, &sample_opus_head()),
        frame_count,
        10,
    );

    mux_webm_video_and_audio(&vid_path, &aud_path, &out_path).expect("mux 64MB webm");

    let out_len = fs::metadata(&out_path).unwrap().len();
    assert!(
        out_len > 64 * 1024 * 1024,
        "expected > 64 MiB output, got {out_len}"
    );

    let parsed = parse_ebml_index(&out_path).expect("parse 64MB muxed webm");
    assert_eq!(parsed.frames.len(), frame_count * 2);
    let index_mem = parsed.frames.len() * std::mem::size_of::<EbmlFrameRef>();
    assert_eq!(index_mem, 2048 * 24);
    assert!(
        index_mem < 64 * 1024,
        "EbmlFrameRef index overhead for 64 MiB stream should be < 64 KiB, got {index_mem}"
    );
    // Spot-check first and last frame payloads
    let first = read_frame_bytes(&out_path, &parsed.frames[0]);
    assert_eq!(first.len(), payload_len);
    assert_eq!(first[0], 0);
    let last = read_frame_bytes(&out_path, parsed.frames.last().unwrap());
    assert_eq!(last.len(), payload_len);
    assert_eq!(last[0], ((frame_count - 1) & 0xFF) as u8);
}

#[test]
fn parses_unknown_size_clusters_and_zero_byte_timecode() {
    let tmp = tempfile::tempdir().unwrap();
    let live_webm = tmp.path().join("live_unknown_clusters.webm");

    let mut out = ebml_header("webm");
    out.extend_from_slice(&encode_ebml_id(0x1853_8067));
    out.extend_from_slice(&[0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
    out.extend_from_slice(&ebml_info(1_000_000));
    out.extend_from_slice(&ebml_elem(0x1654_AE6B, &video_track_entry(1, 1, 640, 360)));

    // Cluster 1: unknown size + 0-byte Timecode (0xE7 0x80 => 0 ms)
    out.extend_from_slice(&encode_ebml_id(0x1F43_B675));
    out.extend_from_slice(&[0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
    out.extend_from_slice(&[0xE7, 0x80]);
    out.extend_from_slice(&simple_block(1, 0, 0x80, &[0x10, 0x20]));

    // Cluster 2: unknown size + 2500 ms Timecode
    out.extend_from_slice(&encode_ebml_id(0x1F43_B675));
    out.extend_from_slice(&[0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
    out.extend_from_slice(&ebml_elem(0xE7, &encode_uint_be(2500)));
    out.extend_from_slice(&simple_block(1, 33, 0x00, &[0x30, 0x40]));

    fs::write(&live_webm, out).unwrap();

    let parsed = parse_ebml_index(&live_webm).expect("parse unknown-size clusters");
    assert_eq!(parsed.frames.len(), 2);
    assert_eq!(parsed.frames[0].ts_ms, 0);
    assert_eq!(
        read_frame_bytes(&live_webm, &parsed.frames[0]),
        vec![0x10, 0x20]
    );
    assert_eq!(parsed.frames[1].ts_ms, 2533);
    assert_eq!(
        read_frame_bytes(&live_webm, &parsed.frames[1]),
        vec![0x30, 0x40]
    );
}

#[test]
fn inspect_fmp4_moof_pssh_and_oversized_moof_fail_closed() {
    let tmp = tempfile::tempdir().unwrap();

    // 1. Fragmented MP4: ftyp + moov(mvex + trak) + moof(pssh) + mdat -> is_encrypted_drm == true
    let fmp4_drm = tmp.path().join("fmp4_drm.mp4");
    let ftyp = iso_box(b"ftyp", b"isom\x00\x00\x02\x00isommp41");

    let mut tkhd = vec![0u8; 80];
    tkhd[8..12].copy_from_slice(&1u32.to_be_bytes());
    let tkhd_box = iso_full_box(b"tkhd", 0, 1, &tkhd);
    let mut hdlr = vec![0u8; 4];
    hdlr.extend_from_slice(b"vide");
    hdlr.extend_from_slice(b"\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00Track\x00");
    let hdlr_box = iso_full_box(b"hdlr", 0, 0, &hdlr);
    let mut stsd_payload = Vec::new();
    stsd_payload.extend_from_slice(&1u32.to_be_bytes());
    stsd_payload.extend_from_slice(&iso_box(b"avc1", &[0u8; 28]));
    let stsd_box = iso_full_box(b"stsd", 0, 0, &stsd_payload);
    let mdia_box = iso_box(
        b"mdia",
        &[hdlr_box, iso_box(b"minf", &iso_box(b"stbl", &stsd_box))].concat(),
    );
    let trak_box = iso_box(b"trak", &[tkhd_box, mdia_box].concat());
    let trex_box = iso_full_box(b"trex", 0, 0, &[0u8; 20]);
    let mvex_box = iso_box(b"mvex", &trex_box);
    let moov_box = iso_box(b"moov", &[trak_box, mvex_box].concat());

    let pssh_box = iso_full_box(b"pssh", 0, 0, &[0xCC; 20]);
    let mfhd_box = iso_full_box(b"mfhd", 0, 0, &1u32.to_be_bytes());
    let moof_box = iso_box(b"moof", &[mfhd_box, pssh_box].concat());
    let mdat_box = iso_box(b"mdat", &[0x11u8; 32]);

    let mut fmp4_bytes = Vec::new();
    fmp4_bytes.extend_from_slice(&ftyp);
    fmp4_bytes.extend_from_slice(&moov_box);
    fmp4_bytes.extend_from_slice(&moof_box);
    fmp4_bytes.extend_from_slice(&mdat_box);
    fs::write(&fmp4_drm, &fmp4_bytes).unwrap();

    let insp = inspect_media_file(&fmp4_drm).expect("inspect fmp4 with moof/pssh");
    assert_eq!(insp.container, ContainerKind::Mp4);
    assert!(insp.has_video);
    assert!(
        insp.is_encrypted_drm,
        "pssh inside moof must mark fMP4 as DRM-encrypted"
    );

    // 2. Oversized moof (> 128 MiB) in sparse file and truncated header-only file must fail closed
    let oversized_moof_sparse = tmp.path().join("oversized_moof_sparse.mp4");
    let huge_moof_total: u32 = (128 * 1024 * 1024) + 64;
    let mut sparse_bytes = Vec::new();
    sparse_bytes.extend_from_slice(&ftyp);
    sparse_bytes.extend_from_slice(&moov_box);
    let moof_hdr_pos = sparse_bytes.len() as u64;
    sparse_bytes.extend_from_slice(&huge_moof_total.to_be_bytes());
    sparse_bytes.extend_from_slice(b"moof");
    {
        let mut f = File::create(&oversized_moof_sparse).unwrap();
        f.write_all(&sparse_bytes).unwrap();
        f.set_len(moof_hdr_pos + huge_moof_total as u64).unwrap();
    }
    assert!(
        matches!(
            inspect_media_file(&oversized_moof_sparse),
            Err(MhsError::MuxerError(_))
        ),
        "oversized moof (> 128 MiB) must fail closed with MuxerError"
    );

    let oversized_moof_hdr = tmp.path().join("oversized_moof_hdr.mp4");
    fs::write(&oversized_moof_hdr, &sparse_bytes).unwrap();
    assert!(
        matches!(
            inspect_media_file(&oversized_moof_hdr),
            Err(MhsError::MuxerError(_))
        ),
        "oversized moof header (> 128 MiB) must fail closed with MuxerError"
    );
}

#[test]
fn block_group_reference_block_before_block_clears_keyframe() {
    let tmp = tempfile::tempdir().unwrap();
    let webm_path = tmp.path().join("ref_before_block.webm");

    let make_blk = |track_num: u64, rel_tc: i16, payload: &[u8]| -> Vec<u8> {
        let mut blk = Vec::with_capacity(4 + payload.len());
        blk.push((0x80 | track_num) as u8);
        blk.extend_from_slice(&rel_tc.to_be_bytes());
        blk.push(0x00);
        blk.extend_from_slice(payload);
        ebml_elem(0xA1, &blk)
    };

    // Group 0: ReferenceBlock BEFORE Block -> non-keyframe
    let mut grp_ref_first = ebml_elem(0xFB, &(-33i16).to_be_bytes());
    grp_ref_first.extend_from_slice(&make_blk(1, 33, &[0xAA, 0xBB]));
    let bg_ref_first = ebml_elem(0xA0, &grp_ref_first);

    // Group 1: Block BEFORE ReferenceBlock -> non-keyframe
    let bg_ref_after = block_group_block(1, 66, &[0xCC, 0xDD], Some(-33));

    // Group 2: Block with NO ReferenceBlock -> keyframe
    let bg_keyframe = block_group_block(1, 0, &[0xEE, 0xFF], None);

    build_webm_file(
        &webm_path,
        &video_track_entry(1, 1, 640, 360),
        &[(0, vec![bg_ref_first, bg_ref_after, bg_keyframe])],
    );

    let parsed = parse_ebml_index(&webm_path).expect("parse BlockGroup ordering");
    assert_eq!(parsed.frames.len(), 3);
    assert_eq!(
        parsed.frames[0].flags & 0x80,
        0,
        "ReferenceBlock before Block must clear keyframe flag"
    );
    assert_eq!(
        parsed.frames[1].flags & 0x80,
        0,
        "ReferenceBlock after Block must clear keyframe flag"
    );
    assert_eq!(
        parsed.frames[2].flags & 0x80,
        0x80,
        "BlockGroup without ReferenceBlock must set keyframe flag"
    );
}

#[test]
fn mux_preserves_i16_min_relative_timestamp_and_rejects_out_of_range() {
    let tmp = tempfile::tempdir().unwrap();
    let aud_path = tmp.path().join("aud.webm");
    let opus_head = sample_opus_head();
    build_webm_file(
        &aud_path,
        &audio_opus_track_entry(1, 1, &opus_head),
        &[(0, vec![simple_block(1, 0, 0x80, &[0xA1; 8])])],
    );

    // 1. Exact i16::MIN (-32_768 ms) must be preserved without silent clamping to -32_000
    let vid_min_path = tmp.path().join("vid_min.webm");
    build_webm_file(
        &vid_min_path,
        &video_track_entry(1, 1, 640, 360),
        &[(0, vec![simple_block(1, i16::MIN, 0x80, &[0x11; 16])])],
    );
    let out_min = tmp.path().join("out_min.webm");
    mux_webm_video_and_audio(&vid_min_path, &aud_path, &out_min)
        .expect("mux with exact i16::MIN relative timestamp");
    let parsed_min = parse_ebml_index(&out_min).expect("re-parse exact i16::MIN webm");
    assert_eq!(parsed_min.frames.len(), 2);
    assert_eq!(
        parsed_min.frames[0].ts_ms,
        i64::from(i16::MIN),
        "exact -32768 ms timestamp must not be clamped to -32000"
    );

    // 2. Out-of-range negative timestamp (< -32_768 ms) via TimecodeScale = 2ms must fail closed
    let vid_oor_path = tmp.path().join("vid_oor.webm");
    let mut seg = Vec::new();
    seg.extend_from_slice(&ebml_info(2_000_000)); // 2 ms per tick -> -16385 * 2 = -32770 ms
    seg.extend_from_slice(&ebml_elem(0x1654_AE6B, &video_track_entry(1, 1, 640, 360)));
    let mut c_inner = ebml_elem(0xE7, &[0]);
    c_inner.extend_from_slice(&simple_block(1, -16_385, 0x80, &[0x22; 16]));
    seg.extend_from_slice(&ebml_elem(0x1F43_B675, &c_inner));

    let mut oor_bytes = ebml_header("webm");
    oor_bytes.extend_from_slice(&encode_ebml_id(0x1853_8067));
    oor_bytes.extend_from_slice(&[0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
    oor_bytes.extend_from_slice(&seg);
    fs::write(&vid_oor_path, oor_bytes).unwrap();

    let out_oor = tmp.path().join("out_oor.webm");
    let res = mux_webm_video_and_audio(&vid_oor_path, &aud_path, &out_oor);
    assert!(
        matches!(res, Err(MhsError::MuxerError(_))),
        "timestamp < -32768 ms must fail closed with MuxerError, got {res:?}"
    );
    assert!(!out_oor.exists());

    let leftovers: Vec<PathBuf> = fs::read_dir(tmp.path())
        .unwrap()
        .filter_map(|e| e.ok().map(|x| x.path()))
        .filter(|p| p.to_string_lossy().contains(".mux.tmp"))
        .collect();
    assert!(
        leftovers.is_empty(),
        "temp files leaked after out-of-range timestamp failure: {leftovers:?}"
    );
}

#[test]
#[ignore]
fn bench_ebml_4gb_streaming() {
    let tmp = tempfile::tempdir().unwrap();
    let vid_path = tmp.path().join("bench_4k_v.webm");
    let aud_path = tmp.path().join("bench_4k_a.webm");
    let out_path = tmp.path().join("bench_4k_muxed.webm");

    // 2 GiB video + 2 GiB audio = ~4 GiB total muxed stream across 1 MiB frames (4096 frames total)
    let frames_per_stream = 2048usize;
    let payload_len = 1024 * 1024usize;
    let payload = vec![0x7Cu8; payload_len];

    let write_2gb = |path: &Path, track_entry: &[u8]| {
        let mut f = std::io::BufWriter::with_capacity(256 * 1024, File::create(path).unwrap());
        f.write_all(&ebml_header("webm")).unwrap();
        f.write_all(&encode_ebml_id(0x1853_8067)).unwrap();
        f.write_all(&[0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF])
            .unwrap();
        f.write_all(&ebml_info(1_000_000)).unwrap();
        f.write_all(&ebml_elem(0x1654_AE6B, track_entry)).unwrap();

        for i in 0..frames_per_stream {
            let cluster_tc = ebml_elem(0xE7, &encode_uint_be((i as u64) * 33));
            let sb_sz = encode_ebml_size((4 + payload_len) as u64);
            let cluster_len = cluster_tc.len() + 1 + sb_sz.len() + 4 + payload_len;
            f.write_all(&encode_ebml_id(0x1F43_B675)).unwrap();
            f.write_all(&encode_ebml_size(cluster_len as u64)).unwrap();
            f.write_all(&cluster_tc).unwrap();
            f.write_all(&[0xA3]).unwrap();
            f.write_all(&sb_sz).unwrap();
            f.write_all(&[0x81, 0x00, 0x00, 0x80]).unwrap();
            f.write_all(&payload).unwrap();
        }
        f.flush().unwrap();
    };

    write_2gb(&vid_path, &video_track_entry(1, 1, 3840, 2160));
    write_2gb(
        &aud_path,
        &audio_opus_track_entry(1, 1, &sample_opus_head()),
    );

    let t0 = Instant::now();
    mux_webm_video_and_audio(&vid_path, &aud_path, &out_path).expect("4 GiB EBML mux");
    let elapsed = t0.elapsed();
    let out_bytes = fs::metadata(&out_path).unwrap().len();
    let mb_per_sec = (out_bytes as f64 / (1024.0 * 1024.0)) / elapsed.as_secs_f64();
    eprintln!(
        "bench_ebml_4gb_streaming: muxed {} bytes in {:.3}s ({:.1} MiB/s), index_bytes={}",
        out_bytes,
        elapsed.as_secs_f64(),
        mb_per_sec,
        frames_per_stream * 2 * std::mem::size_of::<EbmlFrameRef>()
    );
    assert!(out_bytes >= 4u64 * 1024 * 1024 * 1024);
}
