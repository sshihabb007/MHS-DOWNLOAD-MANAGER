use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use axum::response::Response;
use axum::routing::any;
use bytes::Bytes;
use futures_util::stream;
use mhs_core::checksum::{ChecksumAlgo, compute_reader_checksum};
use mhs_core::models::{AppConfig, DownloadDatabase, DownloadItem, SegmentChunk};
use mhs_net::{LoopbackPolicy, NetworkPolicyManager, NicBindingManager};
use sha2::{Digest, Sha256};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use mhs_engine::{
    AtomicSegmentSlot, BrowserRelayHub, DynamicSegmentEngine, MAX_RELAY_CHUNK_BYTES,
    MAX_RELAY_SEEK_GAP_BYTES, OverlappedDiskPool, RelayChunkStatus, RelayJobRequest, SegmentTable,
    googlevideo_burst_slice_bytes, sanitize_googlevideo_url,
};

fn fixture_path(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("tests")
        .join("fixtures")
        .join("v1_2_4_compat")
        .join(rel)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn loopback_policy(cfg: AppConfig) -> Arc<NetworkPolicyManager> {
    let nic = Arc::new(NicBindingManager::new(""));
    NetworkPolicyManager::with_components(cfg, nic, LoopbackPolicy::AllowLoopbackLiteral)
}

fn parse_range_header(headers: &HeaderMap, total: usize) -> Option<(usize, usize)> {
    let raw = headers.get(http::header::RANGE)?.to_str().ok()?;
    let spec = raw.strip_prefix("bytes=")?;
    let (s_str, e_str) = spec.split_once('-')?;
    let start: usize = s_str.trim().parse().ok()?;
    if start >= total {
        return None;
    }
    let end = if e_str.trim().is_empty() {
        total - 1
    } else {
        e_str.trim().parse::<usize>().ok()?.min(total - 1)
    };
    if end < start {
        return None;
    }
    Some((start, end))
}

async fn start_axum_server(router: Router) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    addr
}

#[tokio::test]
async fn multi_segment_download_and_live_cas_work_stealing_verifies_sha256() {
    assert_eq!(std::mem::align_of::<AtomicSegmentSlot>(), 64);
    assert_eq!(std::mem::size_of::<AtomicSegmentSlot>(), 64);

    // Direct SegmentTable unit invariant check
    let unit_tbl = SegmentTable::new(Some(2 * 1024 * 1024), 2, 64, true);
    assert_eq!(unit_tbl.allocated_len(), 2);
    let stolen = unit_tbl
        .try_steal_half(64)
        .expect("512 KiB+ segment should bisect");
    assert_eq!(stolen, 2);
    let donor = unit_tbl.slot(0).unwrap();
    let child = unit_tbl.slot(2).unwrap();
    assert_eq!(child.start.load(Ordering::Acquire) % 4096, 0);
    assert_eq!(
        donor.end.load(Ordering::Acquire) + 1,
        child.start.load(Ordering::Acquire)
    );
    assert!(child.start.load(Ordering::Acquire) > donor.start.load(Ordering::Acquire) + 131_072);

    // Live HTTP multi-segment transfer with intentional slow upper segment to force live CAS work-stealing
    let payload_len = 2 * 1024 * 1024usize;
    let payload: Arc<Vec<u8>> = Arc::new(
        (0..payload_len)
            .map(|i| ((i.wrapping_mul(131) ^ (i >> 7)) & 0xFF) as u8)
            .collect(),
    );
    let expected_sha = sha256_hex(&payload);

    #[derive(Clone)]
    struct StealState {
        data: Arc<Vec<u8>>,
        range_requests: Arc<AtomicUsize>,
    }

    let state = StealState {
        data: payload.clone(),
        range_requests: Arc::new(AtomicUsize::new(0)),
    };

    let router = Router::new()
        .route(
            "/big.bin",
            any(
                |State(st): State<StealState>, req: Request<Body>| async move {
                    let total = st.data.len();
                    let range = parse_range_header(req.headers(), total);
                    if req.method() == Method::HEAD {
                        return Response::builder()
                            .status(StatusCode::OK)
                            .header(http::header::CONTENT_LENGTH, total)
                            .header(http::header::ACCEPT_RANGES, "bytes")
                            .header(http::header::ETAG, "\"steal-v1\"")
                            .body(Body::empty())
                            .unwrap();
                    }
                    if let Some((start, end)) = range {
                        st.range_requests.fetch_add(1, Ordering::Relaxed);
                        let is_slow_upper = start >= 1_048_576 && end - start + 1 > 8192;
                        let slice = st.data[start..=end].to_vec();
                        let body = if is_slow_upper {
                            let chunks: Vec<Result<Bytes, std::io::Error>> = slice
                                .chunks(32 * 1024)
                                .map(|c| Ok(Bytes::copy_from_slice(c)))
                                .collect();
                            let slow_stream =
                                stream::unfold(chunks.into_iter(), |mut iter| async move {
                                    let item = iter.next()?;
                                    tokio::time::sleep(Duration::from_millis(8)).await;
                                    Some((item, iter))
                                });
                            Body::from_stream(slow_stream)
                        } else {
                            Body::from(slice)
                        };
                        Response::builder()
                            .status(StatusCode::PARTIAL_CONTENT)
                            .header(
                                http::header::CONTENT_RANGE,
                                format!("bytes {start}-{end}/{total}"),
                            )
                            .header(http::header::CONTENT_LENGTH, end - start + 1)
                            .header(http::header::ACCEPT_RANGES, "bytes")
                            .header(http::header::ETAG, "\"steal-v1\"")
                            .body(body)
                            .unwrap()
                    } else {
                        Response::builder()
                            .status(StatusCode::OK)
                            .header(http::header::CONTENT_LENGTH, total)
                            .header(http::header::ACCEPT_RANGES, "bytes")
                            .body(Body::from(st.data.as_ref().clone()))
                            .unwrap()
                    }
                },
            ),
        )
        .with_state(state);

    let addr = start_axum_server(router).await;
    let tmp = tempfile::tempdir().unwrap();
    let pool = Arc::new(OverlappedDiskPool::default_pool().unwrap());
    let relay = Arc::new(BrowserRelayHub::new(pool.clone()));
    let policy = loopback_policy(AppConfig::default());
    let engine = DynamicSegmentEngine::new(policy, pool, relay);

    let mut item = DownloadItem {
        url: format!("http://{addr}/big.bin"),
        file_name: "big.bin".into(),
        save_directory: tmp.path().to_string_lossy().into_owned(),
        max_connections: 2,
        ..Default::default()
    };

    let outcome = engine
        .download_item(&mut item, CancellationToken::new(), None)
        .await
        .expect("multi-segment download succeeds");

    assert_eq!(outcome.total_bytes, payload_len as u64);
    assert_eq!(outcome.sha256_hex, expected_sha);
    assert!(
        outcome.steals_performed >= 1,
        "expected at least 1 live CAS work-steal bisection, got {}",
        outcome.steals_performed
    );
    assert!(
        item.segments.len() >= 3,
        "expected >= 3 segments after CAS bisection, got {}",
        item.segments.len()
    );
    for seg in &item.segments {
        assert_eq!(
            seg.start_byte % 4096,
            0,
            "segment start {} must be 4 KiB page-aligned",
            seg.start_byte
        );
    }

    let disk_bytes = std::fs::read(&outcome.target_path).unwrap();
    assert_eq!(disk_bytes, *payload);
    assert!(!tmp.path().join("big.bin.mhs.part").exists());
}

#[tokio::test]
async fn http_200_no_range_graceful_single_stream_fallback_cancels_siblings() {
    let payload_len = 512 * 1024usize;
    let payload: Arc<Vec<u8>> = Arc::new(
        (0..payload_len)
            .map(|i| ((i * 73 + 9) & 0xFF) as u8)
            .collect(),
    );
    let expected_sha = sha256_hex(&payload);

    #[derive(Clone)]
    struct NoRangeState {
        data: Arc<Vec<u8>>,
        get_count: Arc<AtomicUsize>,
        cancelled_streams: Arc<AtomicUsize>,
    }

    struct DropCounter(Arc<AtomicUsize>, bool);
    impl Drop for DropCounter {
        fn drop(&mut self) {
            if !self.1 {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    let state = NoRangeState {
        data: payload.clone(),
        get_count: Arc::new(AtomicUsize::new(0)),
        cancelled_streams: Arc::new(AtomicUsize::new(0)),
    };

    let router = Router::new()
        .route(
            "/norange.bin",
            any(
                |State(st): State<NoRangeState>, req: Request<Body>| async move {
                    let total = st.data.len();
                    let range_hdr = req
                        .headers()
                        .get(http::header::RANGE)
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_string);
                    if range_hdr.as_deref() == Some("bytes=0-0") {
                        // Initial probe sees Accept-Ranges / 206 so engine tries multi-segment,
                        // then subsequent range requests ignore Range and return HTTP 200 OK.
                        return Response::builder()
                            .status(StatusCode::PARTIAL_CONTENT)
                            .header(http::header::CONTENT_RANGE, format!("bytes 0-0/{total}"))
                            .header(http::header::CONTENT_LENGTH, 1)
                            .header(http::header::ACCEPT_RANGES, "bytes")
                            .body(Body::from(vec![st.data[0]]))
                            .unwrap();
                    }

                    st.get_count.fetch_add(1, Ordering::Relaxed);
                    let data = st.data.clone();
                    let cancelled = st.cancelled_streams.clone();
                    let body_stream = stream::unfold(
                        (0usize, DropCounter(cancelled, false)),
                        move |(offset, mut guard)| {
                            let data = data.clone();
                            async move {
                                if offset >= data.len() {
                                    guard.1 = true;
                                    let _ = guard.1;
                                    return None;
                                }
                                let end = (offset + 64 * 1024).min(data.len());
                                let chunk = Bytes::copy_from_slice(&data[offset..end]);
                                if offset > 0 {
                                    tokio::time::sleep(Duration::from_millis(2)).await;
                                }
                                Some((Ok::<Bytes, std::io::Error>(chunk), (end, guard)))
                            }
                        },
                    );
                    Response::builder()
                        .status(StatusCode::OK)
                        .header(http::header::CONTENT_LENGTH, total)
                        .body(Body::from_stream(body_stream))
                        .unwrap()
                },
            ),
        )
        .with_state(state.clone());

    let addr = start_axum_server(router).await;
    let tmp = tempfile::tempdir().unwrap();
    let pool = Arc::new(OverlappedDiskPool::default_pool().unwrap());
    let relay = Arc::new(BrowserRelayHub::new(pool.clone()));
    let engine = DynamicSegmentEngine::new(loopback_policy(AppConfig::default()), pool, relay);

    let mut item = DownloadItem {
        url: format!("http://{addr}/norange.bin"),
        file_name: "norange.bin".into(),
        save_directory: tmp.path().to_string_lossy().into_owned(),
        max_connections: 4,
        ..Default::default()
    };

    let outcome = engine
        .download_item(&mut item, CancellationToken::new(), None)
        .await
        .expect("HTTP 200 single-stream fallback succeeds");

    assert!(outcome.fell_back_to_single_stream);
    assert!(!item.resume_supported);
    assert_eq!(outcome.total_bytes, payload_len as u64);
    assert_eq!(outcome.sha256_hex, expected_sha);
    assert_eq!(std::fs::read(&outcome.target_path).unwrap(), *payload);
    assert!(
        state.cancelled_streams.load(Ordering::Relaxed) >= 1,
        "expected sibling 200 OK streams to be cancelled cleanly"
    );
}

#[tokio::test]
async fn golden_suite_c_v124_mhs_part_resume_matches_expected_byte_for_byte() {
    let raw_db = std::fs::read(fixture_path("downloads/mehedi_downloads_full_v124.json")).unwrap();
    let db: DownloadDatabase = serde_json::from_slice(&raw_db).unwrap();
    let mut item = db.items[0].clone();
    item.normalize_after_load();
    assert_eq!(item.segments.len(), 4);

    let expected_bytes =
        Arc::new(std::fs::read(fixture_path("downloads/sample.bin.expected")).unwrap());
    let expected_sha = sha256_hex(&expected_bytes);

    let tmp = tempfile::tempdir().unwrap();
    let part_dest = tmp.path().join("sample.bin.mhs.part");
    std::fs::copy(fixture_path("downloads/sample.bin.mhs.part"), &part_dest).unwrap();

    #[derive(Clone)]
    struct ResumeState {
        data: Arc<Vec<u8>>,
        observed_ranges: Arc<Mutex<Vec<String>>>,
    }

    let state = ResumeState {
        data: expected_bytes.clone(),
        observed_ranges: Arc::new(Mutex::new(Vec::new())),
    };

    let router = Router::new()
        .route(
            "/releases/sample.bin",
            any(
                |State(st): State<ResumeState>, req: Request<Body>| async move {
                    let total = st.data.len();
                    if let Some(r) = req
                        .headers()
                        .get(http::header::RANGE)
                        .and_then(|v| v.to_str().ok())
                    {
                        st.observed_ranges.lock().unwrap().push(r.to_string());
                    }
                    if let Some((start, end)) = parse_range_header(req.headers(), total) {
                        Response::builder()
                            .status(StatusCode::PARTIAL_CONTENT)
                            .header(
                                http::header::CONTENT_RANGE,
                                format!("bytes {start}-{end}/{total}"),
                            )
                            .header(http::header::CONTENT_LENGTH, end - start + 1)
                            .header(http::header::ACCEPT_RANGES, "bytes")
                            .header(http::header::ETAG, "\"abc123strong\"")
                            .body(Body::from(st.data[start..=end].to_vec()))
                            .unwrap()
                    } else {
                        Response::builder()
                            .status(StatusCode::OK)
                            .header(http::header::CONTENT_LENGTH, total)
                            .header(http::header::ACCEPT_RANGES, "bytes")
                            .header(http::header::ETAG, "\"abc123strong\"")
                            .body(Body::from(st.data.as_ref().clone()))
                            .unwrap()
                    }
                },
            ),
        )
        .with_state(state.clone());

    let addr = start_axum_server(router).await;
    item.url = format!("http://{addr}/releases/sample.bin");
    item.save_directory = tmp.path().to_string_lossy().into_owned();
    item.part_file_path = part_dest.to_string_lossy().into_owned();

    let pool = Arc::new(OverlappedDiskPool::default_pool().unwrap());
    let relay = Arc::new(BrowserRelayHub::new(pool.clone()));
    let engine = DynamicSegmentEngine::new(loopback_policy(AppConfig::default()), pool, relay);

    let outcome = engine
        .download_item(&mut item, CancellationToken::new(), None)
        .await
        .expect("Golden Suite C .mhs.part resume succeeds");

    assert_eq!(outcome.sha256_hex, expected_sha);
    assert_eq!(outcome.total_bytes, expected_bytes.len() as u64);
    assert!(!outcome.restarted_from_overlap_mismatch);

    // Confirm 64-byte overlap Range requests were issued for the 4 partially-filled segments
    let ranges = state.observed_ranges.lock().unwrap().clone();
    assert!(
        ranges.iter().any(|r| r == "bytes=32704-65535"),
        "expected 64-byte overlap range bytes=32704-65535, got {ranges:?}"
    );
    assert!(
        ranges.iter().any(|r| r == "bytes=98240-131071"),
        "expected 64-byte overlap range bytes=98240-131071, got {ranges:?}"
    );
    assert!(
        ranges.iter().any(|r| r == "bytes=163776-196607"),
        "expected 64-byte overlap range bytes=163776-196607, got {ranges:?}"
    );
    assert!(
        ranges.iter().any(|r| r == "bytes=229312-262143"),
        "expected 64-byte overlap range bytes=229312-262143, got {ranges:?}"
    );

    let final_bytes = std::fs::read(&outcome.target_path).unwrap();
    assert_eq!(final_bytes, *expected_bytes);
    let mut f = std::fs::File::open(&outcome.target_path).unwrap();
    assert_eq!(
        compute_reader_checksum(&mut f, ChecksumAlgo::Sha256).unwrap(),
        expected_sha
    );
    assert!(
        !part_dest.exists(),
        ".mhs.part should be moved to final target"
    );
}

#[tokio::test]
async fn overlap_mismatch_wipes_part_file_and_restarts_cleanly_from_byte_zero() {
    let total_len = 262_144usize;
    let new_payload: Arc<Vec<u8>> = Arc::new(
        (0..total_len)
            .map(|i| ((i.wrapping_mul(17) ^ 0x5A) & 0xFF) as u8)
            .collect(),
    );
    let expected_sha = sha256_hex(&new_payload);

    let tmp = tempfile::tempdir().unwrap();
    let part_dest = tmp.path().join("mutated.bin.mhs.part");
    // Pre-populate stale .mhs.part with 0xAA bytes so 64-byte overlap MUST mismatch server bytes
    let mut stale_part = vec![0u8; total_len];
    for s in 0..4usize {
        let start = s * 65_536;
        stale_part[start..start + 32_768].fill(0xAA);
    }
    std::fs::write(&part_dest, &stale_part).unwrap();

    let server_data = new_payload.clone();
    let router = Router::new().route(
        "/mutated.bin",
        any(move |req: Request<Body>| {
            let data = server_data.clone();
            async move {
                let total = data.len();
                // Weak ETag + same Content-Length so header validator does NOT trigger early,
                // forcing 64-byte wire overlap verification to catch the mutation.
                if let Some((start, end)) = parse_range_header(req.headers(), total) {
                    Response::builder()
                        .status(StatusCode::PARTIAL_CONTENT)
                        .header(
                            http::header::CONTENT_RANGE,
                            format!("bytes {start}-{end}/{total}"),
                        )
                        .header(http::header::CONTENT_LENGTH, end - start + 1)
                        .header(http::header::ACCEPT_RANGES, "bytes")
                        .header(http::header::ETAG, "W/\"weak-etag\"")
                        .body(Body::from(data[start..=end].to_vec()))
                        .unwrap()
                } else {
                    Response::builder()
                        .status(StatusCode::OK)
                        .header(http::header::CONTENT_LENGTH, total)
                        .header(http::header::ACCEPT_RANGES, "bytes")
                        .body(Body::from(data.as_ref().clone()))
                        .unwrap()
                }
            }
        }),
    );

    let addr = start_axum_server(router).await;
    let pool = Arc::new(OverlappedDiskPool::default_pool().unwrap());
    let relay = Arc::new(BrowserRelayHub::new(pool.clone()));
    let engine = DynamicSegmentEngine::new(loopback_policy(AppConfig::default()), pool, relay);

    let mut item = DownloadItem {
        url: format!("http://{addr}/mutated.bin"),
        file_name: "mutated.bin".into(),
        save_directory: tmp.path().to_string_lossy().into_owned(),
        part_file_path: part_dest.to_string_lossy().into_owned(),
        total_bytes: total_len as i64,
        downloaded_bytes: 131_072,
        resume_supported: true,
        segments: (0..4)
            .map(|i| SegmentChunk {
                segment_index: i,
                start_byte: (i as i64) * 65_536,
                end_byte: ((i as i64) + 1) * 65_536 - 1,
                downloaded_bytes: 32_768,
                segment_state: "Paused".into(),
                part_file_path: String::new(),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };

    let outcome = engine
        .download_item(&mut item, CancellationToken::new(), None)
        .await
        .expect("overlap mismatch cleanly restarts and completes");

    assert!(outcome.restarted_from_overlap_mismatch);
    assert_eq!(outcome.sha256_hex, expected_sha);
    assert_eq!(std::fs::read(&outcome.target_path).unwrap(), *new_payload);
    assert!(!part_dest.exists());
}

#[tokio::test]
async fn browser_relay_hub_notify_wakeup_chunk_write_and_410_gone_cancellation() {
    let tmp = tempfile::tempdir().unwrap();
    let pool = Arc::new(OverlappedDiskPool::default_pool().unwrap());
    let hub = Arc::new(BrowserRelayHub::new(pool.clone()));

    let out_path = tmp.path().join("relayed.bin");
    let out_file = pool
        .open_or_create(out_path.clone(), None, true)
        .await
        .unwrap();

    // 1. Measure Notify wakeup latency (< 5 ms target, should be < 1.5 ms)
    let wait_cancel = CancellationToken::new();
    let hub_waiter = hub.clone();
    let wait_tok = wait_cancel.clone();
    let ready_flag = Arc::new(AtomicBool::new(false));
    let ready_flag_w = ready_flag.clone();
    let waiter_handle = tokio::spawn(async move {
        ready_flag_w.store(true, Ordering::Release);
        hub_waiter
            .wait_for_jobs(Duration::from_secs(20), &wait_tok)
            .await
    });

    while !ready_flag.load(Ordering::Acquire) {
        tokio::task::yield_now().await;
    }
    tokio::time::sleep(Duration::from_millis(5)).await;

    let job_cancel = CancellationToken::new();
    let t_enqueue = Instant::now();
    let job_handle = hub.enqueue_job(
        RelayJobRequest {
            url: "https://video.example/protected.mp4".into(),
            source_tab_id: 42,
            referer: "https://video.example/watch".into(),
            origin: "https://video.example".into(),
            omit_cookies: false,
            expected_total_bytes: 16_384,
        },
        out_file.clone(),
        job_cancel.clone(),
        None,
    );

    let claimed = waiter_handle.await.unwrap();
    let wakeup_elapsed = t_enqueue.elapsed();
    assert_eq!(claimed.len(), 1);
    assert_eq!(claimed[0].job_id, job_handle.job_id());
    assert_eq!(claimed[0].tab_id, 42);
    assert!(
        wakeup_elapsed < Duration::from_millis(5),
        "Notify wakeup took {:?} (>= 5 ms)",
        wakeup_elapsed
    );

    // 2. Push valid chunks & enforce bounds
    let chunk1 = Bytes::from(vec![0x11u8; 8192]);
    let chunk2 = Bytes::from(vec![0x22u8; 8192]);
    assert_eq!(
        hub.push_chunk(job_handle.job_id(), 0, 16_384, chunk1).await,
        RelayChunkStatus::Ok
    );
    assert_eq!(
        hub.push_chunk(job_handle.job_id(), 8192, 16_384, chunk2)
            .await,
        RelayChunkStatus::Ok
    );

    // Oversized chunk (> 32 MiB) -> BadRequest (400)
    let too_big = Bytes::from(vec![0u8; MAX_RELAY_CHUNK_BYTES + 1]);
    assert_eq!(
        hub.push_chunk(job_handle.job_id(), 0, 16_384, too_big)
            .await,
        RelayChunkStatus::BadRequest
    );

    // Seek gap > 32 MiB -> BadRequest (400)
    assert_eq!(
        hub.push_chunk(
            job_handle.job_id(),
            (16_384 + MAX_RELAY_SEEK_GAP_BYTES + 1) as i64,
            -1,
            Bytes::from_static(b"x"),
        )
        .await,
        RelayChunkStatus::BadRequest
    );

    // Cancel job -> subsequent push_chunk returns 410 Gone (Cancelled)
    assert!(hub.cancel_job(job_handle.job_id()));
    assert_eq!(
        hub.push_chunk(
            job_handle.job_id(),
            16_384,
            16_384,
            Bytes::from_static(b"late")
        )
        .await,
        RelayChunkStatus::Cancelled
    );

    pool.flush_all(out_file.clone()).await.unwrap();
    drop(out_file);
    let written = std::fs::read(&out_path).unwrap();
    assert_eq!(written.len(), 16_384);
    assert!(written[..8192].iter().all(|&b| b == 0x11));
    assert!(written[8192..].iter().all(|&b| b == 0x22));

    // 3. Test 403 -> BrowserRelayHub automatic fallback in DynamicSegmentEngine
    let router = Router::new().route("/auth-only.bin", any(|| async { StatusCode::FORBIDDEN }));
    let addr = start_axum_server(router).await;
    let engine = DynamicSegmentEngine::new(
        loopback_policy(AppConfig::default()),
        pool.clone(),
        hub.clone(),
    );

    let relay_payload = vec![0x7Eu8; 32_768];
    let relay_payload_copy = relay_payload.clone();
    let hub_feeder = hub.clone();
    let feed_tok = CancellationToken::new();
    let feed_tok_inner = feed_tok.clone();
    let feeder = tokio::spawn(async move {
        let jobs = hub_feeder
            .wait_for_jobs(Duration::from_secs(5), &feed_tok_inner)
            .await;
        assert_eq!(jobs.len(), 1);
        let jid = &jobs[0].job_id;
        assert_eq!(
            hub_feeder
                .push_chunk(
                    jid,
                    0,
                    relay_payload_copy.len() as i64,
                    Bytes::from(relay_payload_copy)
                )
                .await,
            RelayChunkStatus::Ok
        );
        assert!(hub_feeder.complete_job(jid, true, None));
    });

    let mut relay_item = DownloadItem {
        url: format!("http://{addr}/auth-only.bin"),
        file_name: "auth_only.bin".into(),
        save_directory: tmp.path().to_string_lossy().into_owned(),
        source_tab_id: 9,
        ..Default::default()
    };

    let relay_outcome = engine
        .download_item(&mut relay_item, CancellationToken::new(), None)
        .await
        .expect("403 with source_tab_id >= 0 falls back to BrowserRelayHub");
    feeder.await.unwrap();

    assert!(relay_outcome.used_browser_relay);
    assert_eq!(relay_outcome.total_bytes, relay_payload.len() as u64);
    assert_eq!(relay_outcome.sha256_hex, sha256_hex(&relay_payload));
    assert_eq!(
        std::fs::read(&relay_outcome.target_path).unwrap(),
        relay_payload
    );

    // GoogleVideo sanitizer & adaptive 429 check
    let (clean_gv, clen) = sanitize_googlevideo_url(
        "https://rr1---sn-test.googlevideo.com/videoplayback?itag=137&clen=8388608&mime=video%2Fmp4&alr=yes&rn=4&rbuf=0&ump=1&sabr=1&range=0-1024&sparams=clen,mime",
    );
    assert_eq!(clen, Some(8_388_608));
    assert!(!clean_gv.contains("alr="));
    assert!(!clean_gv.contains("rn="));
    assert!(!clean_gv.contains("rbuf="));
    assert!(!clean_gv.contains("ump="));
    assert!(!clean_gv.contains("sabr="));
    assert!(!clean_gv.contains("range="));
    assert_eq!(googlevideo_burst_slice_bytes(&clean_gv), Some(4_194_304));
    assert_eq!(
        googlevideo_burst_slice_bytes(
            "https://rr1---sn-test.googlevideo.com/videoplayback?mime=audio%2Fmp4&clen=100"
        ),
        Some(1_048_576)
    );

    let throttle_item = DownloadItem {
        max_connections: 8,
        ..Default::default()
    };
    engine.record_host_throttle("cdn.slow.example", Some("1"), 8);
    assert_eq!(
        engine.effective_host_cap("cdn.slow.example", &throttle_item, None),
        4
    );
    engine.record_host_throttle("cdn.slow.example", Some("1"), 4);
    assert_eq!(
        engine.effective_host_cap("cdn.slow.example", &throttle_item, None),
        2
    );
    engine.record_host_throttle("cdn.slow.example", Some("1"), 2);
    assert_eq!(
        engine.effective_host_cap("cdn.slow.example", &throttle_item, None),
        1
    );
    engine.record_host_throttle("cdn.slow.example", Some("1"), 1);
    assert_eq!(
        engine.effective_host_cap("cdn.slow.example", &throttle_item, None),
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn bench_32seg_loopback() {
    let total_len = 64 * 1024 * 1024usize; // 64 MiB
    let payload: Arc<Bytes> = Arc::new(Bytes::from(vec![0x5Cu8; total_len]));

    let server_data = payload.clone();
    let router = Router::new().route(
        "/bench.bin",
        any(move |req: Request<Body>| {
            let data = server_data.clone();
            async move {
                let total = data.len();
                if let Some((start, end)) = parse_range_header(req.headers(), total) {
                    let slice = data.slice(start..=end);
                    Response::builder()
                        .status(StatusCode::PARTIAL_CONTENT)
                        .header(
                            http::header::CONTENT_RANGE,
                            format!("bytes {start}-{end}/{total}"),
                        )
                        .header(http::header::CONTENT_LENGTH, end - start + 1)
                        .header(http::header::ACCEPT_RANGES, "bytes")
                        .body(Body::from(slice))
                        .unwrap()
                } else {
                    Response::builder()
                        .status(StatusCode::OK)
                        .header(http::header::CONTENT_LENGTH, total)
                        .header(http::header::ACCEPT_RANGES, "bytes")
                        .body(Body::from(data.as_ref().clone()))
                        .unwrap()
                }
            }
        }),
    );

    let addr = start_axum_server(router).await;
    let tmp = tempfile::tempdir().unwrap();
    let pool = Arc::new(OverlappedDiskPool::default_pool().unwrap());
    let relay = Arc::new(BrowserRelayHub::new(pool.clone()));
    let engine = DynamicSegmentEngine::new(loopback_policy(AppConfig::default()), pool, relay);

    let mut item = DownloadItem {
        url: format!("http://{addr}/bench.bin"),
        file_name: "bench.bin".into(),
        save_directory: tmp.path().to_string_lossy().into_owned(),
        max_connections: 32,
        ..Default::default()
    };

    let t0 = Instant::now();
    let outcome = engine
        .download_item(&mut item, CancellationToken::new(), None)
        .await
        .expect("32-segment loopback bench succeeds");
    let elapsed = t0.elapsed();
    let gbps = (total_len as f64) / elapsed.as_secs_f64() / 1_000_000_000.0;
    let gibps = (total_len as f64) / elapsed.as_secs_f64() / (1024.0 * 1024.0 * 1024.0);
    println!(
        "bench_32seg_loopback: {} MiB in {:?} ({:.2} GB/s | {:.2} GiB/s)",
        total_len / (1024 * 1024),
        elapsed,
        gbps,
        gibps
    );
    assert_eq!(outcome.total_bytes, total_len as u64);
}

#[test]
fn concurrent_try_steal_half_maintains_exact_disjoint_coverage() {
    let total = 32 * 1024 * 1024u64;
    let table = Arc::new(SegmentTable::new(Some(total), 4, 128, true));

    // Simulate concurrent worker claim advances mixed with multi-threaded CAS stealing.
    let worker_handles: Vec<_> = (0..4)
        .map(|slot_idx| {
            let tbl = table.clone();
            std::thread::spawn(move || {
                let slot = tbl.slot(slot_idx).unwrap();
                let start = slot.start.load(Ordering::Relaxed);
                for _ in 0..16 {
                    let cur = slot.downloaded.load(Ordering::Acquire);
                    let add = 131_072u64;
                    slot.claimed
                        .store(cur.saturating_add(add), Ordering::SeqCst);
                    let end = slot.end.load(Ordering::SeqCst);
                    let allowed = end
                        .saturating_sub(start)
                        .saturating_add(1)
                        .saturating_sub(cur);
                    if allowed == 0 {
                        slot.claimed.store(cur, Ordering::Release);
                        break;
                    }
                    let take = add.min(allowed);
                    slot.claimed
                        .store(cur.saturating_add(take), Ordering::Release);
                    slot.downloaded.fetch_add(take, Ordering::Release);
                }
            })
        })
        .collect();

    let stealer_handles: Vec<_> = (0..8)
        .map(|_| {
            let tbl = table.clone();
            std::thread::spawn(move || {
                for _ in 0..8 {
                    let _ = tbl.try_steal_half(128);
                    std::thread::yield_now();
                }
            })
        })
        .collect();

    for h in worker_handles {
        h.join().unwrap();
    }
    for h in stealer_handles {
        h.join().unwrap();
    }

    let persisted = table.to_persisted_segments("ignored.part");
    assert!(
        persisted.len() > 4,
        "expected concurrent stealing to expand segments, got {}",
        persisted.len()
    );
    let mut cursor = 0i64;
    for seg in &persisted {
        assert_eq!(seg.start_byte, cursor, "gap or overlap at segment {seg:?}");
        assert!(seg.end_byte >= seg.start_byte);
        assert!(
            seg.downloaded_bytes <= seg.end_byte - seg.start_byte + 1,
            "worker over-wrote beyond stolen boundary in {seg:?}"
        );
        cursor = seg.end_byte + 1;
    }
    assert_eq!(cursor as u64, total);
}

#[tokio::test]
async fn ttfb_preemption_and_http_429_cooldown_recover_cleanly() {
    let payload_len = 512 * 1024usize;
    let payload: Arc<Vec<u8>> = Arc::new((0..payload_len).map(|i| (i & 0xFF) as u8).collect());
    let expected_sha = sha256_hex(&payload);

    #[derive(Clone)]
    struct FaultState {
        data: Arc<Vec<u8>>,
        ttfb_hits: Arc<AtomicUsize>,
        rl_hits: Arc<AtomicUsize>,
    }

    let state = FaultState {
        data: payload.clone(),
        ttfb_hits: Arc::new(AtomicUsize::new(0)),
        rl_hits: Arc::new(AtomicUsize::new(0)),
    };

    let router = Router::new()
        .route(
            "/stalled-ttfb.bin",
            any(
                |State(st): State<FaultState>, req: Request<Body>| async move {
                    let total = st.data.len();
                    let range_hdr = req
                        .headers()
                        .get(http::header::RANGE)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("");
                    if range_hdr == "bytes=0-0" {
                        return Response::builder()
                            .status(StatusCode::PARTIAL_CONTENT)
                            .header(http::header::CONTENT_RANGE, format!("bytes 0-0/{total}"))
                            .header(http::header::CONTENT_LENGTH, 1)
                            .header(http::header::ACCEPT_RANGES, "bytes")
                            .body(Body::from(vec![st.data[0]]))
                            .unwrap();
                    }

                    let hit = st.ttfb_hits.fetch_add(1, Ordering::Relaxed);
                    if hit == 0 {
                        // Stall headers longer than test TTFB preemption timeout (80 ms).
                        tokio::time::sleep(Duration::from_millis(250)).await;
                    }
                    if let Some((start, end)) = parse_range_header(req.headers(), total) {
                        Response::builder()
                            .status(StatusCode::PARTIAL_CONTENT)
                            .header(
                                http::header::CONTENT_RANGE,
                                format!("bytes {start}-{end}/{total}"),
                            )
                            .header(http::header::CONTENT_LENGTH, end - start + 1)
                            .header(http::header::ACCEPT_RANGES, "bytes")
                            .body(Body::from(st.data[start..=end].to_vec()))
                            .unwrap()
                    } else {
                        Response::builder()
                            .status(StatusCode::OK)
                            .header(http::header::CONTENT_LENGTH, total)
                            .body(Body::from(st.data.as_ref().clone()))
                            .unwrap()
                    }
                },
            ),
        )
        .route(
            "/rate-limited.bin",
            any(
                |State(st): State<FaultState>, req: Request<Body>| async move {
                    let total = st.data.len();
                    let range_hdr = req
                        .headers()
                        .get(http::header::RANGE)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("");
                    if range_hdr == "bytes=0-0" {
                        return Response::builder()
                            .status(StatusCode::PARTIAL_CONTENT)
                            .header(http::header::CONTENT_RANGE, format!("bytes 0-0/{total}"))
                            .header(http::header::CONTENT_LENGTH, 1)
                            .header(http::header::ACCEPT_RANGES, "bytes")
                            .body(Body::from(vec![st.data[0]]))
                            .unwrap();
                    }
                    let hit = st.rl_hits.fetch_add(1, Ordering::Relaxed);
                    if hit == 0 {
                        return Response::builder()
                            .status(StatusCode::TOO_MANY_REQUESTS)
                            .header(http::header::RETRY_AFTER, "1")
                            .body(Body::empty())
                            .unwrap();
                    }
                    if let Some((start, end)) = parse_range_header(req.headers(), total) {
                        Response::builder()
                            .status(StatusCode::PARTIAL_CONTENT)
                            .header(
                                http::header::CONTENT_RANGE,
                                format!("bytes {start}-{end}/{total}"),
                            )
                            .header(http::header::CONTENT_LENGTH, end - start + 1)
                            .header(http::header::ACCEPT_RANGES, "bytes")
                            .body(Body::from(st.data[start..=end].to_vec()))
                            .unwrap()
                    } else {
                        Response::builder()
                            .status(StatusCode::OK)
                            .header(http::header::CONTENT_LENGTH, total)
                            .body(Body::from(st.data.as_ref().clone()))
                            .unwrap()
                    }
                },
            ),
        )
        .with_state(state.clone());

    let addr = start_axum_server(router).await;
    let tmp = tempfile::tempdir().unwrap();
    let pool = Arc::new(OverlappedDiskPool::default_pool().unwrap());
    let relay = Arc::new(BrowserRelayHub::new(pool.clone()));
    let engine = DynamicSegmentEngine::new(loopback_policy(AppConfig::default()), pool, relay)
        .with_timeouts(Duration::from_millis(80), Duration::from_secs(10));

    let mut ttfb_item = DownloadItem {
        url: format!("http://{addr}/stalled-ttfb.bin"),
        file_name: "stalled-ttfb.bin".into(),
        save_directory: tmp.path().to_string_lossy().into_owned(),
        max_connections: 1,
        ..Default::default()
    };

    let ttfb_outcome = engine
        .download_item(&mut ttfb_item, CancellationToken::new(), None)
        .await
        .expect("TTFB-preempted worker respawns and succeeds");
    assert_eq!(ttfb_outcome.sha256_hex, expected_sha);
    assert!(
        state.ttfb_hits.load(Ordering::Relaxed) >= 2,
        "expected initial stalled GET to be preempted and retried"
    );

    // 429 cooldown + concurrency halving
    let mut rl_item = DownloadItem {
        url: format!("http://{addr}/rate-limited.bin"),
        file_name: "rate-limited.bin".into(),
        save_directory: tmp.path().to_string_lossy().into_owned(),
        max_connections: 4,
        ..Default::default()
    };
    let rl_outcome = engine
        .download_item(&mut rl_item, CancellationToken::new(), None)
        .await
        .expect("429 Retry-After cooldown recovers cleanly");
    assert_eq!(rl_outcome.sha256_hex, expected_sha);
    assert_eq!(engine.effective_host_cap("127.0.0.1", &rl_item, None), 2);
}

#[tokio::test]
async fn slow_connection_shedding_cancels_slow_worker_and_completes() {
    let payload_len = 2 * 1024 * 1024usize;
    let payload: Arc<Vec<u8>> =
        Arc::new((0..payload_len).map(|i| ((i * 31) & 0xFF) as u8).collect());
    let expected_sha = sha256_hex(&payload);

    #[derive(Clone)]
    struct ShedState {
        data: Arc<Vec<u8>>,
        slow_attempts: Arc<AtomicUsize>,
    }

    let state = ShedState {
        data: payload.clone(),
        slow_attempts: Arc::new(AtomicUsize::new(0)),
    };

    let router = Router::new()
        .route(
            "/shed.bin",
            any(
                |State(st): State<ShedState>, req: Request<Body>| async move {
                    let total = st.data.len();
                    let Some((start, end)) = parse_range_header(req.headers(), total) else {
                        return Response::builder()
                            .status(StatusCode::OK)
                            .header(http::header::CONTENT_LENGTH, total)
                            .header(http::header::ACCEPT_RANGES, "bytes")
                            .body(Body::from(st.data.as_ref().clone()))
                            .unwrap();
                    };
                    if start == 0 && end == 0 {
                        return Response::builder()
                            .status(StatusCode::PARTIAL_CONTENT)
                            .header(http::header::CONTENT_RANGE, format!("bytes 0-0/{total}"))
                            .header(http::header::CONTENT_LENGTH, 1)
                            .header(http::header::ACCEPT_RANGES, "bytes")
                            .body(Body::from(vec![st.data[0]]))
                            .unwrap();
                    }

                    let slice = st.data[start..=end].to_vec();
                    let body = if start >= 1_048_576
                        && st.slow_attempts.fetch_add(1, Ordering::Relaxed) == 0
                    {
                        // First attempt on upper segment starts slowly (< 25% of peak) then stalls to force slow-shedding.
                        let head = Bytes::copy_from_slice(&slice[..32_768]);
                        let tail = Bytes::copy_from_slice(&slice[32_768..]);
                        let s = stream::unfold(0u8, move |phase| {
                            let head = head.clone();
                            let tail = tail.clone();
                            async move {
                                match phase {
                                    0 => Some((Ok::<Bytes, std::io::Error>(head), 1)),
                                    1 => {
                                        tokio::time::sleep(Duration::from_millis(280)).await;
                                        Some((Ok(Bytes::copy_from_slice(&tail[..4096])), 2))
                                    }
                                    2 => {
                                        tokio::time::sleep(Duration::from_millis(600)).await;
                                        Some((Ok(tail.slice(4096..)), 3))
                                    }
                                    _ => None,
                                }
                            }
                        });
                        Body::from_stream(s)
                    } else if start < 1_048_576 {
                        // Fast worker completes first burst rapidly, ticking EWMA rate well above 65_536 B/s.
                        let mid = (slice.len() / 2).max(1);
                        let a = Bytes::copy_from_slice(&slice[..mid]);
                        let b = Bytes::copy_from_slice(&slice[mid..]);
                        let s = stream::unfold(0u8, move |phase| {
                            let a = a.clone();
                            let b = b.clone();
                            async move {
                                match phase {
                                    0 => Some((Ok::<Bytes, std::io::Error>(a), 1)),
                                    1 => {
                                        tokio::time::sleep(Duration::from_millis(270)).await;
                                        Some((Ok(b), 2))
                                    }
                                    2 => {
                                        tokio::time::sleep(Duration::from_millis(250)).await;
                                        Some((Ok(Bytes::new()), 3))
                                    }
                                    _ => None,
                                }
                            }
                        });
                        Body::from_stream(s)
                    } else {
                        Body::from(slice)
                    };

                    Response::builder()
                        .status(StatusCode::PARTIAL_CONTENT)
                        .header(
                            http::header::CONTENT_RANGE,
                            format!("bytes {start}-{end}/{total}"),
                        )
                        .header(http::header::CONTENT_LENGTH, end - start + 1)
                        .header(http::header::ACCEPT_RANGES, "bytes")
                        .body(body)
                        .unwrap()
                },
            ),
        )
        .with_state(state.clone());

    let addr = start_axum_server(router).await;
    let tmp = tempfile::tempdir().unwrap();
    let pool = Arc::new(OverlappedDiskPool::default_pool().unwrap());
    let relay = Arc::new(BrowserRelayHub::new(pool.clone()));
    let cfg = AppConfig {
        shed_slow_connections: true,
        ..Default::default()
    };
    let engine = DynamicSegmentEngine::new(loopback_policy(cfg), pool, relay)
        .with_timeouts(Duration::from_secs(10), Duration::from_millis(120));

    let mut item = DownloadItem {
        url: format!("http://{addr}/shed.bin"),
        file_name: "shed.bin".into(),
        save_directory: tmp.path().to_string_lossy().into_owned(),
        max_connections: 2,
        ..Default::default()
    };

    let outcome = engine
        .download_item(&mut item, CancellationToken::new(), None)
        .await
        .expect("slow-shed respawned download succeeds");
    assert_eq!(outcome.sha256_hex, expected_sha);
    assert!(
        state.slow_attempts.load(Ordering::Relaxed) >= 2,
        "expected slow connection to be shed and respawned"
    );
}
