use std::collections::{BTreeMap, HashMap};
use std::io::Write as _;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{Path as AxumPath, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::get;
use flate2::Compression;
use flate2::write::GzEncoder;
use mhs_core::error::MhsError;
use mhs_core::models::AppConfig;
use mhs_net::{
    AdapterSource, LoopbackPolicy, NetworkAdapterInfo, NetworkPolicyManager, NicBindingManager,
    Win32AdapterSource, bound_socket_bind_count,
};
use mhs_torrent::bencode::{
    BencodeDecodeOptions, BencodeNode, MAX_BENCODE_DEPTH, compute_info_hash_v1,
    compute_info_hash_v2, decode_btih_hex_or_base32, encode_bencode, hex_lower, parse_bencode,
    parse_bencode_with_options, parse_bep53_select_only,
};
use mhs_torrent::blocklist::{MAX_BLOCKLIST_BYTES, PeerBlocklist};
use mhs_torrent::creator::{CreateTorrentRequest, create_torrent_file};
use mhs_torrent::legacy_btstate::TorrentBtState;
use mhs_torrent::session::{
    AddTorrentRequest, TorrentService, inspect_torrent_bytes, parse_magnet_uri,
};
use mhs_torrent::telemetry::TorrentSessionStatus;
use mhs_torrent::webseed::{MAX_PIECE_BYTES, build_webseed_file_url, fetch_webseed_piece};
use sha1::{Digest, Sha1};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio_util::sync::CancellationToken;

struct MockAdapterSource {
    adapters: RwLock<Vec<NetworkAdapterInfo>>,
}

impl MockAdapterSource {
    fn new(adapters: Vec<NetworkAdapterInfo>) -> Self {
        Self {
            adapters: RwLock::new(adapters),
        }
    }

    fn set_adapters(&self, adapters: Vec<NetworkAdapterInfo>) {
        *self.adapters.write().unwrap() = adapters;
    }
}

impl AdapterSource for MockAdapterSource {
    fn list_adapters(&self) -> mhs_core::error::MhsResult<Vec<NetworkAdapterInfo>> {
        Ok(self.adapters.read().unwrap().clone())
    }
}

fn make_adapter(
    name: &str,
    is_up: bool,
    ipv4: Vec<Ipv4Addr>,
    if_v4: u32,
    ipv6: Vec<Ipv6Addr>,
    if_v6: u32,
) -> NetworkAdapterInfo {
    NetworkAdapterInfo {
        adapter_id: format!("{{{name}-ID}}"),
        name: name.to_string(),
        description: format!("{name} Virtual Adapter"),
        if_index_v4: if_v4,
        if_index_v6: if_v6,
        is_up,
        is_loopback: false,
        ipv4_addrs: ipv4,
        ipv6_addrs: ipv6,
    }
}

fn make_loopback_service(cfg: AppConfig) -> TorrentService {
    let nic = Arc::new(NicBindingManager::with_source(
        "",
        Arc::new(MockAdapterSource::new(vec![])),
    ));
    let policy = NetworkPolicyManager::with_components(
        cfg.clone(),
        nic,
        LoopbackPolicy::AllowLoopbackLiteral,
    );
    TorrentService::with_policy(cfg, policy)
}

fn deterministic_bytes(len: usize, seed: u8) -> Vec<u8> {
    let mut out = Vec::with_capacity(len);
    let mut state = seed as u32 + 17;
    for i in 0..len {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        out.push(((state >> 16) as u8) ^ ((i % 251) as u8));
    }
    out
}

fn build_torrent_bytes_from_parts(
    name: &str,
    files: Vec<(&[&str], u64)>,
    piece_len: u32,
    pieces_sha1: &[u8],
    is_private: bool,
    trackers: &[&str],
    web_seeds: &[&str],
) -> Vec<u8> {
    let mut info = BTreeMap::new();
    if files.len() == 1 && files[0].0.is_empty() {
        info.insert(b"length".to_vec(), BencodeNode::int(files[0].1 as i64));
    } else {
        let mut file_nodes = Vec::new();
        for (segs, len) in files {
            let mut fdict = BTreeMap::new();
            fdict.insert(b"length".to_vec(), BencodeNode::int(len as i64));
            let path_nodes = segs.iter().map(|s| BencodeNode::str(s)).collect();
            fdict.insert(b"path".to_vec(), BencodeNode::list(path_nodes));
            file_nodes.push(BencodeNode::dict(fdict));
        }
        info.insert(b"files".to_vec(), BencodeNode::list(file_nodes));
    }
    info.insert(b"name".to_vec(), BencodeNode::str(name));
    info.insert(
        b"piece length".to_vec(),
        BencodeNode::int(i64::from(piece_len)),
    );
    info.insert(b"pieces".to_vec(), BencodeNode::bytes(pieces_sha1));
    if is_private {
        info.insert(b"private".to_vec(), BencodeNode::int(1));
    }

    let mut root = BTreeMap::new();
    if !trackers.is_empty() {
        root.insert(b"announce".to_vec(), BencodeNode::str(trackers[0]));
        let tiers = trackers
            .iter()
            .map(|t| BencodeNode::list(vec![BencodeNode::str(t)]))
            .collect();
        root.insert(b"announce-list".to_vec(), BencodeNode::list(tiers));
    }
    root.insert(b"info".to_vec(), BencodeNode::dict(info));
    if !web_seeds.is_empty() {
        let ws = web_seeds.iter().map(|w| BencodeNode::str(w)).collect();
        root.insert(b"url-list".to_vec(), BencodeNode::list(ws));
    }
    encode_bencode(&BencodeNode::dict(root))
}

fn sha1_pieces(data: &[u8], piece_len: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for chunk in data.chunks(piece_len) {
        out.extend_from_slice(&Sha1::digest(chunk));
    }
    out
}

// ---------------------------------------------------------------------------
// 1. Bencode roundtrip + malformed rejection + canonical info-hash SHA-1/SHA-256
// ---------------------------------------------------------------------------

#[test]
fn t1_bencode_roundtrip_malformed_rejection_and_info_hash_vectors() {
    let mut info = BTreeMap::new();
    info.insert(b"length".to_vec(), BencodeNode::int(1024));
    info.insert(b"name".to_vec(), BencodeNode::str("ubuntu.iso"));
    info.insert(b"piece length".to_vec(), BencodeNode::int(16384));
    info.insert(
        b"pieces".to_vec(),
        BencodeNode::bytes(b"01234567890123456789".to_vec()),
    );

    let mut root = BTreeMap::new();
    root.insert(
        b"announce".to_vec(),
        BencodeNode::str("http://tracker.example.com/announce"),
    );
    root.insert(b"info".to_vec(), BencodeNode::dict(info.clone()));
    root.insert(
        b"url-list".to_vec(),
        BencodeNode::list(vec![BencodeNode::str("https://mirror.example/ubuntu.iso")]),
    );

    let canonical_bytes = encode_bencode(&BencodeNode::dict(root));
    let parsed = parse_bencode(&canonical_bytes).expect("valid canonical bencode");
    assert_eq!(encode_bencode(&parsed), canonical_bytes);

    let info_node = parsed.dict_get(b"info").expect("info dict");
    let raw_info = &canonical_bytes[info_node.raw_range.clone()];
    let expected_raw_info = encode_bencode(&BencodeNode::dict(info));
    assert_eq!(raw_info, expected_raw_info.as_slice());

    let expected_v1: [u8; 20] = Sha1::digest(&expected_raw_info).into();
    assert_eq!(compute_info_hash_v1(raw_info), expected_v1);
    let v2 = compute_info_hash_v2(raw_info);
    assert_eq!(v2.len(), 32);

    // Known canonical BEP-3 vector: empty dictionary "de" -> SHA-1 = da39a3ee5e6b4b0d3255bfef95601890afd80709?
    // Actually SHA-1("") = da39..., SHA-1(b"de") = 9f9f...; verify against direct Sha1!
    assert_eq!(
        hex_lower(&compute_info_hash_v1(b"d4:name4:teste")),
        hex_lower(&Sha1::digest(b"d4:name4:teste"))
    );

    // Malformed rejections:
    let bad_inputs: &[&[u8]] = &[
        b"",               // empty
        b"ie",             // empty int
        b"i-0e",           // negative zero
        b"i01e",           // leading zero positive int
        b"i-01e",          // leading zero negative int
        b"i+1e",           // plus sign
        b"i123",           // unterminated int
        b"01:a",           // leading zero string length
        b"00:",            // leading zero empty string length
        b"10:short",       // truncated byte string (fail closed!)
        b"l3:abc",         // unterminated list
        b"d3:foo3:bar",    // unterminated dict
        b"di1e3:vale",     // non-string dict key
        b"d1:b1:11:a1:2e", // unsorted dict keys
        b"d1:a1:11:a1:2e", // duplicate dict keys
        b"i42eextra",      // trailing bytes in strict mode
    ];
    for &bad in bad_inputs {
        assert!(
            parse_bencode(bad).is_err(),
            "expected strict parse_bencode to reject {:?}",
            String::from_utf8_lossy(bad)
        );
    }

    // Depth limit > MAX_BENCODE_DEPTH (64) rejected cleanly without stack overflow
    let mut deep = vec![b'l'; MAX_BENCODE_DEPTH + 2];
    deep.extend(vec![b'e'; MAX_BENCODE_DEPTH + 2]);
    assert!(
        parse_bencode(&deep).is_err(),
        "expected depth > 64 rejection"
    );

    // Depth exactly MAX_BENCODE_DEPTH succeeds
    let mut ok_deep = vec![b'l'; MAX_BENCODE_DEPTH];
    ok_deep.extend(vec![b'e'; MAX_BENCODE_DEPTH]);
    assert!(parse_bencode(&ok_deep).is_ok());

    // Lenient prefix parsing handles out-of-order keys + trailing payload (needed for ut_metadata)
    let mut with_tail = b"d1:b1:11:a1:2eRAW_DATA".to_vec();
    let (node, consumed) = parse_bencode_with_options(
        &with_tail,
        BencodeDecodeOptions {
            strict_dict_order: false,
            allow_trailing: true,
            max_depth: MAX_BENCODE_DEPTH,
        },
    )
    .expect("lenient prefix decode");
    assert_eq!(&with_tail[consumed..], b"RAW_DATA");
    assert_eq!(
        node.dict_get(b"a").and_then(|n| n.as_bytes()),
        Some(&b"2"[..])
    );
    with_tail.clear();
}

// ---------------------------------------------------------------------------
// 2. Real loopback TCP swarm transfer (seeder -> leecher, SHA-1 verified, bit-identical)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn t2_loopback_tcp_swarm_seeder_to_leecher_bit_identical() {
    let tmp = tempfile::tempdir().unwrap();
    let seed_dir = tmp.path().join("seed");
    let leech_dir = tmp.path().join("leech");
    std::fs::create_dir_all(&seed_dir).unwrap();
    std::fs::create_dir_all(&leech_dir).unwrap();

    // 3.1 pieces (52 KiB across 16 KiB pieces) + multi-file spanning piece boundary!
    let data_a = deterministic_bytes(38 * 1024, 0x31);
    let data_b = deterministic_bytes(14 * 1024 + 513, 0x77);
    let bundle_dir = seed_dir.join("media_bundle");
    std::fs::create_dir_all(bundle_dir.join("sub")).unwrap();
    std::fs::write(bundle_dir.join("part1.bin"), &data_a).unwrap();
    std::fs::write(bundle_dir.join("sub").join("part2.bin"), &data_b).unwrap();

    let torrent_path = tmp.path().join("media_bundle.torrent");
    let created = create_torrent_file(&CreateTorrentRequest {
        source_path: bundle_dir.clone(),
        output_path: torrent_path.clone(),
        trackers: vec![],
        tracker_tiers: vec![],
        web_seeds: vec![],
        is_private: false,
        piece_length: Some(16 * 1024),
        comment: Some("Swarm Test".to_string()),
        created_by: None,
    })
    .unwrap();

    let seeder_svc = make_loopback_service(AppConfig {
        torrent_enable_dht: false,
        torrent_enable_lsd: false,
        torrent_listen_port: 0,
        ..Default::default()
    });
    let seed_handle = seeder_svc
        .add_torrent(AddTorrentRequest {
            target: Some(torrent_path.to_string_lossy().into_owned()),
            save_directory: seed_dir.clone(),
            keep_seeding: true,
            create_subfolder: true,
            ..Default::default()
        })
        .await
        .unwrap();

    let seeder_port = seed_handle.listen_port();
    assert!(seeder_port > 0, "seeder must bind TCP listener port");

    let leecher_svc = make_loopback_service(AppConfig {
        torrent_enable_dht: false,
        torrent_enable_lsd: false,
        torrent_listen_port: 0,
        ..Default::default()
    });
    let leech_handle = leecher_svc
        .add_torrent(AddTorrentRequest {
            target: Some(torrent_path.to_string_lossy().into_owned()),
            save_directory: leech_dir.clone(),
            keep_seeding: false,
            create_subfolder: true,
            direct_peers: vec![SocketAddr::new(
                IpAddr::V4(Ipv4Addr::LOCALHOST),
                seeder_port,
            )],
            ..Default::default()
        })
        .await
        .unwrap();

    let final_snap = leecher_svc
        .wait_for_completion(&leech_handle.info_hash_hex, Duration::from_secs(15))
        .await
        .expect("leecher completed transfer");

    assert_eq!(final_snap.status, TorrentSessionStatus::Completed);
    assert_eq!(final_snap.info_hash_hex, created.info_hash_hex);
    assert_eq!(final_snap.completed_pieces, final_snap.piece_count);
    assert!(
        final_snap
            .peers
            .iter()
            .any(|p| p.country_code == "LO" && p.country_badge.starts_with("[LO]")),
        "expected GeoIP [LO] badge on loopback peer, got {:?}",
        final_snap.peers
    );

    let out_a = std::fs::read(leech_dir.join("media_bundle").join("part1.bin")).unwrap();
    let out_b =
        std::fs::read(leech_dir.join("media_bundle").join("sub").join("part2.bin")).unwrap();
    assert_eq!(out_a, data_a);
    assert_eq!(out_b, data_b);

    // Pause/remove cleanly
    seeder_svc
        .remove(&seed_handle.info_hash_hex, false)
        .await
        .unwrap();
    leecher_svc
        .remove(&leech_handle.info_hash_hex, false)
        .await
        .unwrap();
}

// ---------------------------------------------------------------------------
// 3. Magnet URI parsing including so=0,2-4 BEP-53 selective file indices
// ---------------------------------------------------------------------------

#[tokio::test]
async fn t3_magnet_uri_parsing_including_bep53_select_only_and_base32() {
    let magnet = "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=Ubuntu+Linux%20ISO&tr=https%3A%2F%2Ftracker.example%2Fannounce&ws=https%3A%2F%2Fcdn.example%2Fubuntu.iso&so=0,2-4&x.pe=198.51.100.9:6881";
    let svc = TorrentService::new(AppConfig::default());
    let meta = svc.inspect_target(magnet).await.expect("valid magnet URI");

    assert_eq!(
        meta.info_hash_hex,
        "0123456789abcdef0123456789abcdef01234567"
    );
    assert_eq!(meta.name, "Ubuntu Linux ISO");
    assert_eq!(meta.trackers, vec!["https://tracker.example/announce"]);
    assert_eq!(meta.web_seeds, vec!["https://cdn.example/ubuntu.iso"]);
    assert_eq!(meta.direct_peer_hints, vec!["198.51.100.9:6881"]);
    assert_eq!(meta.select_only_indices, vec![0, 2, 3, 4]);
    assert!(meta.is_magnet_pending_metadata);

    // Base32 32-char BTIH decoding parity (RFC 4648)
    let raw20 = [0xABu8; 20];
    // 20 bytes = 160 bits = 32 base32 chars ('V' = 21 = 0b10101, 0xAB = 10101011...)
    // Use standard vector: all zeroes -> 32 'A's
    assert_eq!(
        decode_btih_hex_or_base32("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA").unwrap(),
        [0u8; 20]
    );
    let _ = raw20;
    assert_eq!(parse_bep53_select_only("0,2-4,2,99-95"), vec![0, 2, 3, 4]);

    // Missing xt or v2-only btmh rejected cleanly
    assert!(parse_magnet_uri("magnet:?dn=NoHash").is_err());
    assert!(
        parse_magnet_uri("magnet:?xt=urn:btmh:1220aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").is_err()
    );
}

// ---------------------------------------------------------------------------
// 4. BEP-27 private torrent enforces dht=false && pex=false && lsd=false
// ---------------------------------------------------------------------------

#[tokio::test]
async fn t4_bep27_private_torrent_hard_disables_dht_pex_lsd() {
    let payload = deterministic_bytes(16 * 1024, 0x44);
    let pieces = sha1_pieces(&payload, 16 * 1024);
    let tor_bytes = build_torrent_bytes_from_parts(
        "private_release.bin",
        vec![(&[][..], payload.len() as u64)],
        16 * 1024,
        &pieces,
        true,
        &["http://127.0.0.1:9/announce"],
        &[],
    );
    let meta = inspect_torrent_bytes(&tor_bytes, "fallback").unwrap();
    assert!(meta.is_private);

    let cfg = AppConfig {
        torrent_enable_dht: true,
        torrent_enable_pex: true,
        torrent_enable_lsd: true,
        ..Default::default()
    };
    let svc = make_loopback_service(cfg);
    let policy = svc.privacy_policy_for(meta.is_private);
    assert!(!policy.dht_enabled);
    assert!(!policy.pex_enabled);
    assert!(!policy.lsd_enabled);

    // Even when added to a live session with global DHT/PEX/LSD enabled, telemetry & handshake enforce BEP-27!
    let tmp = tempfile::tempdir().unwrap();
    let handle = svc
        .add_torrent(AddTorrentRequest {
            metadata: Some(meta),
            save_directory: tmp.path().to_path_buf(),
            keep_seeding: true,
            ..Default::default()
        })
        .await
        .unwrap();

    assert!(!handle.privacy_policy().dht_enabled);
    assert!(!handle.privacy_policy().pex_enabled);
    assert!(!handle.privacy_policy().lsd_enabled);
    let snap = svc.live_telemetry(&handle.info_hash_hex).unwrap();
    assert!(snap.is_private);
    assert!(!snap.dht_enabled);
    assert!(!snap.pex_enabled);
    assert!(!snap.lsd_enabled);

    // Inspect actual TCP handshake from a peer connecting to this private seeder: DHT bit (byte 27 & 0x01) MUST be 0!
    let port = handle.listen_port();
    assert!(port > 0);
    let mut sock = tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port))
        .await
        .unwrap();
    let mut hs = [0u8; 68];
    hs[0] = 19;
    hs[1..20].copy_from_slice(b"BitTorrent protocol");
    hs[25] = 0x10; // BEP-10 ext
    hs[28..48].copy_from_slice(&hex_to_20(&handle.info_hash_hex));
    hs[48..68].copy_from_slice(b"-UT3500-123456789012");
    sock.write_all(&hs).await.unwrap();

    let mut peer_hs = [0u8; 68];
    sock.read_exact(&mut peer_hs).await.unwrap();
    assert_eq!(
        peer_hs[27] & 0x01,
        0,
        "private torrent must NOT advertise DHT bit"
    );

    // Read BEP-10 extended handshake (first message when peerHs[25] & 0x10 != 0) and ensure ut_pex is absent!
    let mut len_buf = [0u8; 4];
    sock.read_exact(&mut len_buf).await.unwrap();
    let msg_len = u32::from_be_bytes(len_buf) as usize;
    let mut body = vec![0u8; msg_len];
    sock.read_exact(&mut body).await.unwrap();
    assert_eq!(body[0], 20);
    assert_eq!(body[1], 0);
    let ext_dict = parse_bencode(&body[2..]).unwrap();
    let m_dict = ext_dict.dict_get(b"m").unwrap();
    assert!(
        m_dict.dict_get(b"ut_pex").is_none(),
        "private torrent must NOT advertise ut_pex in BEP-10 handshake"
    );

    svc.remove(&handle.info_hash_hex, false).await.unwrap();
}

fn hex_to_20(hex: &str) -> [u8; 20] {
    let mut out = [0u8; 20];
    for i in 0..20 {
        out[i] = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap();
    }
    out
}

// ---------------------------------------------------------------------------
// 5. Strict SOCKS5 privacy mode disables DHT/LSD/uTP/UDP trackers/listener & zero UDP leaks
// ---------------------------------------------------------------------------

#[tokio::test]
async fn t5_strict_socks5_zero_udp_leak_and_connect_tunnel_transfer() {
    let tmp = tempfile::tempdir().unwrap();
    let seed_dir = tmp.path().join("seed");
    let leech_dir = tmp.path().join("leech");
    std::fs::create_dir_all(&seed_dir).unwrap();
    std::fs::create_dir_all(&leech_dir).unwrap();

    let payload = deterministic_bytes(32 * 1024 + 17, 0x99);
    let seed_file = seed_dir.join("privacy.bin");
    std::fs::write(&seed_file, &payload).unwrap();

    let torrent_path = tmp.path().join("privacy.torrent");
    create_torrent_file(&CreateTorrentRequest {
        source_path: seed_file,
        output_path: torrent_path.clone(),
        trackers: vec![],
        tracker_tiers: vec![],
        web_seeds: vec![],
        is_private: false,
        piece_length: Some(16 * 1024),
        comment: None,
        created_by: None,
    })
    .unwrap();

    let seeder_svc = make_loopback_service(AppConfig {
        torrent_enable_dht: false,
        torrent_enable_lsd: false,
        ..Default::default()
    });
    let seed_handle = seeder_svc
        .add_torrent(AddTorrentRequest {
            target: Some(torrent_path.to_string_lossy().into_owned()),
            save_directory: seed_dir.clone(),
            keep_seeding: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let seeder_port = seed_handle.listen_port();

    // Canary UDP tracker socket: must NEVER receive a single packet under SOCKS5!
    let udp_canary = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let udp_port = udp_canary.local_addr().unwrap().port();
    let udp_hits = Arc::new(AtomicUsize::new(0));
    let udp_hits_c = udp_hits.clone();
    tokio::spawn(async move {
        let mut buf = [0u8; 512];
        while let Ok((_n, _src)) = udp_canary.recv_from(&mut buf).await {
            udp_hits_c.fetch_add(1, Ordering::SeqCst);
        }
    });

    // Local mock SOCKS5 server verifying CONNECT ATYP=0x01/0x04/0x03 + optional user/pass auth
    let socks_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let socks_port = socks_listener.local_addr().unwrap().port();
    let socks_connects = Arc::new(AtomicUsize::new(0));
    let socks_connects_c = socks_connects.clone();
    tokio::spawn(async move {
        while let Ok((mut client, _)) = socks_listener.accept().await {
            let connects = socks_connects_c.clone();
            tokio::spawn(async move {
                let mut g = [0u8; 2];
                if client.read_exact(&mut g).await.is_err() || g[0] != 0x05 {
                    return;
                }
                let mut methods = vec![0u8; usize::from(g[1])];
                if client.read_exact(&mut methods).await.is_err() {
                    return;
                }
                // Require user/pass 0x02
                if !methods.contains(&0x02) {
                    let _ = client.write_all(&[0x05, 0xFF]).await;
                    return;
                }
                let _ = client.write_all(&[0x05, 0x02]).await;

                let mut uh = [0u8; 2];
                if client.read_exact(&mut uh).await.is_err() || uh[0] != 0x01 {
                    return;
                }
                let mut user = vec![0u8; usize::from(uh[1])];
                if client.read_exact(&mut user).await.is_err() {
                    return;
                }
                let mut plen = [0u8; 1];
                if client.read_exact(&mut plen).await.is_err() {
                    return;
                }
                let mut pass = vec![0u8; usize::from(plen[0])];
                if client.read_exact(&mut pass).await.is_err() {
                    return;
                }
                if user != b"alice" || pass != b"s3cr3t" {
                    let _ = client.write_all(&[0x01, 0x01]).await;
                    return;
                }
                let _ = client.write_all(&[0x01, 0x00]).await;

                let mut hdr = [0u8; 4];
                if client.read_exact(&mut hdr).await.is_err() || hdr[0] != 0x05 || hdr[1] != 0x01 {
                    return;
                }
                let target: SocketAddr = match hdr[3] {
                    0x01 => {
                        let mut ip4 = [0u8; 4];
                        let mut port_b = [0u8; 2];
                        let _ = client.read_exact(&mut ip4).await;
                        let _ = client.read_exact(&mut port_b).await;
                        SocketAddr::new(IpAddr::V4(Ipv4Addr::from(ip4)), u16::from_be_bytes(port_b))
                    }
                    0x04 => {
                        let mut ip6 = [0u8; 16];
                        let mut port_b = [0u8; 2];
                        let _ = client.read_exact(&mut ip6).await;
                        let _ = client.read_exact(&mut port_b).await;
                        SocketAddr::new(IpAddr::V6(Ipv6Addr::from(ip6)), u16::from_be_bytes(port_b))
                    }
                    _ => return,
                };

                let Ok(mut upstream) = tokio::net::TcpStream::connect(target).await else {
                    let _ = client
                        .write_all(&[0x05, 0x05, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
                        .await;
                    return;
                };
                connects.fetch_add(1, Ordering::SeqCst);
                let _ = client
                    .write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0])
                    .await;
                let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
            });
        }
    });

    let mut leech_cfg = AppConfig {
        proxy_mode: "SOCKS5".to_string(),
        use_socks_proxy: true,
        socks_host: "127.0.0.1".to_string(),
        socks_port: i32::from(socks_port),
        proxy_user: "alice".to_string(),
        torrent_enable_dht: true,
        torrent_enable_lsd: true,
        torrent_enable_pex: true,
        ..Default::default()
    };
    leech_cfg.proxy_password.set_plain("s3cr3t".to_string());

    let leecher_svc = make_loopback_service(leech_cfg);
    let priv_policy = leecher_svc.privacy_policy_for(false);
    assert!(priv_policy.zero_udp_leak_enforced());
    assert!(!priv_policy.dht_enabled);
    assert!(!priv_policy.lsd_enabled);
    assert!(!priv_policy.utp_enabled);
    assert!(!priv_policy.upnp_natpmp_enabled);
    assert!(!priv_policy.udp_trackers_enabled);
    assert!(!priv_policy.inbound_listener_enabled);

    // Build metadata including a UDP tracker to verify UDP tracker is skipped with ZERO UDP packets!
    let mut meta = leecher_svc
        .inspect_target(torrent_path.to_str().unwrap())
        .await
        .unwrap();
    meta.trackers
        .push(format!("udp://127.0.0.1:{udp_port}/announce"));

    let leech_handle = leecher_svc
        .add_torrent(AddTorrentRequest {
            metadata: Some(meta),
            save_directory: leech_dir.clone(),
            direct_peers: vec![SocketAddr::new(
                IpAddr::V4(Ipv4Addr::LOCALHOST),
                seeder_port,
            )],
            ..Default::default()
        })
        .await
        .unwrap();

    assert_eq!(
        leech_handle.listen_port(),
        0,
        "SOCKS5 mode must not open an inbound TCP listener"
    );
    assert!(leech_handle.privacy_policy().zero_udp_leak_enforced());

    let snap = leecher_svc
        .wait_for_completion(&leech_handle.info_hash_hex, Duration::from_secs(15))
        .await
        .unwrap();
    assert_eq!(snap.status, TorrentSessionStatus::Completed);
    assert!(snap.zero_udp_leak_enforced);
    assert_eq!(snap.listen_port, 0);
    assert_eq!(
        udp_hits.load(Ordering::SeqCst),
        0,
        "SOCKS5 zero-UDP-leak violated: UDP packet hit canary socket!"
    );
    assert_eq!(
        leecher_svc.udp_sockets_opened_count(),
        0,
        "SOCKS5 zero-UDP-leak violated: service opened UDP socket!"
    );
    assert!(
        socks_connects.load(Ordering::SeqCst) >= 1,
        "expected outbound peer traffic to route through SOCKS5 CONNECT"
    );
    assert_eq!(
        std::fs::read(leech_dir.join("privacy.bin")).unwrap(),
        payload
    );

    seeder_svc
        .remove(&seed_handle.info_hash_hex, false)
        .await
        .unwrap();
    leecher_svc
        .remove(&leech_handle.info_hash_hex, false)
        .await
        .unwrap();
}

// ---------------------------------------------------------------------------
// 6. Blocklist parses P2P, eMule, CIDR, .gz, merges overlaps, O(log N) lookup
// ---------------------------------------------------------------------------

#[test]
fn t6_blocklist_p2p_emule_cidr_gzip_merge_and_binary_search() {
    let raw = "\
# Comment line
// Another comment
BadPeer:1.2.3.0-1.2.3.255
005.006.007.000 - 005.006.007.255 , 000 , Bogus eMule
10.20.0.0/16
OverlapA:198.51.100.0-198.51.100.100
OverlapB:198.51.100.50-198.51.100.200
Adjacent:198.51.100.201-198.51.100.255
";
    let bl = PeerBlocklist::parse_bytes(raw.as_bytes()).unwrap();
    // 1.2.3.0/24, 5.6.7.0/24, 10.20.0.0/16, 198.51.100.0/24 (merged 3 into 1!)
    assert_eq!(
        bl.len(),
        4,
        "expected 4 merged disjoint intervals, got {:?}",
        bl.intervals()
    );

    assert!(bl.is_blocked(IpAddr::V4(Ipv4Addr::new(1, 2, 3, 0))));
    assert!(bl.is_blocked(IpAddr::V4(Ipv4Addr::new(1, 2, 3, 255))));
    assert!(!bl.is_blocked(IpAddr::V4(Ipv4Addr::new(1, 2, 4, 0))));

    // IPv4-mapped IPv6 bypass check
    assert!(bl.is_blocked(IpAddr::V6("::ffff:1.2.3.42".parse().unwrap())));

    // eMule zero-padded range
    assert!(bl.is_blocked(IpAddr::V4(Ipv4Addr::new(5, 6, 7, 128))));
    assert!(!bl.is_blocked(IpAddr::V4(Ipv4Addr::new(5, 6, 8, 1))));

    // CIDR
    assert!(bl.is_blocked(IpAddr::V4(Ipv4Addr::new(10, 20, 255, 254))));
    assert!(!bl.is_blocked(IpAddr::V4(Ipv4Addr::new(10, 21, 0, 1))));

    // Merged overlap + adjacent
    assert!(bl.is_blocked(IpAddr::V4(Ipv4Addr::new(198, 51, 100, 150))));
    assert!(bl.is_blocked(IpAddr::V4(Ipv4Addr::new(198, 51, 100, 255))));

    // .gz decompression support
    let mut enc = GzEncoder::new(Vec::new(), Compression::default());
    enc.write_all(raw.as_bytes()).unwrap();
    let gz_bytes = enc.finish().unwrap();
    let bl_gz = PeerBlocklist::parse_bytes(&gz_bytes).unwrap();
    assert_eq!(bl_gz, bl);

    let _ = MAX_BLOCKLIST_BYTES;
}

// ---------------------------------------------------------------------------
// 7. BEP-19 WebSeed downloads missing pieces from local axum server (0 peers)
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct WebSeedMockState {
    files: Arc<HashMap<String, Vec<u8>>>,
    range_requests: Arc<AtomicUsize>,
}

fn parse_range_header(headers: &HeaderMap, total: usize) -> Option<(usize, usize)> {
    let raw = headers.get(axum::http::header::RANGE)?.to_str().ok()?;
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

async fn handle_webseed_file(
    State(st): State<WebSeedMockState>,
    AxumPath(path): AxumPath<String>,
    headers: HeaderMap,
) -> Response<Body> {
    let key = path.trim_start_matches('/').to_string();
    let Some(data) = st.files.get(&key) else {
        return Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Body::empty())
            .unwrap();
    };
    if let Some((start, end)) = parse_range_header(&headers, data.len()) {
        st.range_requests.fetch_add(1, Ordering::SeqCst);
        let slice = data[start..=end].to_vec();
        return Response::builder()
            .status(StatusCode::PARTIAL_CONTENT)
            .header(
                "content-range",
                format!("bytes {start}-{end}/{}", data.len()),
            )
            .header("content-length", slice.len().to_string())
            .body(Body::from(slice))
            .unwrap();
    }
    Response::builder()
        .status(StatusCode::OK)
        .header("content-length", data.len().to_string())
        .body(Body::from(data.clone()))
        .unwrap()
}

#[tokio::test]
async fn t7_bep19_webseed_single_and_multifile_with_zero_peers() {
    let single_data = deterministic_bytes(40 * 1024 + 99, 0x2A);
    let multi_a = deterministic_bytes(20 * 1024, 0x55);
    let multi_b = deterministic_bytes(18 * 1024 + 7, 0x66);

    let mut file_map = HashMap::new();
    file_map.insert("iso/single.bin".to_string(), single_data.clone());
    file_map.insert("seed/bundle/a.dat".to_string(), multi_a.clone());
    file_map.insert("seed/bundle/sub/b.dat".to_string(), multi_b.clone());

    let range_hits = Arc::new(AtomicUsize::new(0));
    let state = WebSeedMockState {
        files: Arc::new(file_map),
        range_requests: range_hits.clone(),
    };

    let app = Router::new()
        .route("/{*path}", get(handle_webseed_file))
        .with_state(state);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let tmp = tempfile::tempdir().unwrap();

    // Case A: Single-file WebSeed (0 peers!)
    let single_ws = format!("http://127.0.0.1:{port}/iso/single.bin");
    let single_tor = build_torrent_bytes_from_parts(
        "single.bin",
        vec![(&[][..], single_data.len() as u64)],
        16 * 1024,
        &sha1_pieces(&single_data, 16 * 1024),
        false,
        &[],
        &[&single_ws],
    );
    let single_tor_path = tmp.path().join("single.torrent");
    std::fs::write(&single_tor_path, &single_tor).unwrap();

    let svc = make_loopback_service(AppConfig {
        torrent_enable_dht: false,
        torrent_enable_lsd: false,
        ..Default::default()
    });
    let out_single = tmp.path().join("out_single");
    std::fs::create_dir_all(&out_single).unwrap();
    let h1 = svc
        .add_torrent(AddTorrentRequest {
            target: Some(single_tor_path.to_string_lossy().into_owned()),
            save_directory: out_single.clone(),
            ..Default::default()
        })
        .await
        .unwrap();
    let snap1 = svc
        .wait_for_completion(&h1.info_hash_hex, Duration::from_secs(10))
        .await
        .unwrap();
    assert_eq!(snap1.status, TorrentSessionStatus::Completed);
    assert_eq!(
        std::fs::read(out_single.join("single.bin")).unwrap(),
        single_data
    );
    assert!(range_hits.load(Ordering::SeqCst) >= 3);

    // Case B: Multi-file WebSeed (0 peers!)
    let mut concat = Vec::new();
    concat.extend_from_slice(&multi_a);
    concat.extend_from_slice(&multi_b);
    let multi_ws = format!("http://127.0.0.1:{port}/seed/");
    let multi_tor = build_torrent_bytes_from_parts(
        "bundle",
        vec![
            (&["a.dat"][..], multi_a.len() as u64),
            (&["sub", "b.dat"][..], multi_b.len() as u64),
        ],
        16 * 1024,
        &sha1_pieces(&concat, 16 * 1024),
        false,
        &[],
        &[&multi_ws],
    );
    let multi_tor_path = tmp.path().join("multi.torrent");
    std::fs::write(&multi_tor_path, &multi_tor).unwrap();
    let out_multi = tmp.path().join("out_multi");
    std::fs::create_dir_all(&out_multi).unwrap();

    let h2 = svc
        .add_torrent(AddTorrentRequest {
            target: Some(multi_tor_path.to_string_lossy().into_owned()),
            save_directory: out_multi.clone(),
            create_subfolder: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let snap2 = svc
        .wait_for_completion(&h2.info_hash_hex, Duration::from_secs(10))
        .await
        .unwrap();
    assert_eq!(snap2.status, TorrentSessionStatus::Completed);
    assert_eq!(
        std::fs::read(out_multi.join("bundle").join("a.dat")).unwrap(),
        multi_a
    );
    assert_eq!(
        std::fs::read(out_multi.join("bundle").join("sub").join("b.dat")).unwrap(),
        multi_b
    );

    // SSRF fail-closed check: default LoopbackPolicy::Deny blocks localhost WebSeed!
    let prod_svc = TorrentService::new(AppConfig::default());
    let h_ssrf = prod_svc
        .add_torrent(AddTorrentRequest {
            target: Some(single_tor_path.to_string_lossy().into_owned()),
            save_directory: tmp.path().join("out_ssrf"),
            ..Default::default()
        })
        .await
        .unwrap();
    let err_res = prod_svc
        .wait_for_completion(&h_ssrf.info_hash_hex, Duration::from_secs(5))
        .await;
    assert!(
        err_res.is_err(),
        "production SSRF policy must block loopback WebSeed!"
    );
}

// ---------------------------------------------------------------------------
// 8. .torrent creator single-file & multi-file roundtrip + inspect_target
// ---------------------------------------------------------------------------

#[tokio::test]
async fn t8_torrent_creator_single_and_multifile_roundtrip_and_validation() {
    let tmp = tempfile::tempdir().unwrap();
    let svc = TorrentService::new(AppConfig::default());

    // Single-file creation
    let single_src = tmp.path().join("installer.exe");
    let single_bytes = deterministic_bytes(50 * 1024 + 321, 0x11);
    std::fs::write(&single_src, &single_bytes).unwrap();
    let single_out = tmp.path().join("single_created.torrent");

    let created_path = svc
        .create_torrent_file(&CreateTorrentRequest {
            source_path: single_src,
            output_path: single_out.clone(),
            trackers: vec!["https://tracker.example.org/announce".to_string()],
            tracker_tiers: vec![],
            web_seeds: vec!["https://mirror.example.org/installer.exe".to_string()],
            is_private: true,
            piece_length: Some(16 * 1024),
            comment: Some("Single release".to_string()),
            created_by: None,
        })
        .unwrap();
    assert_eq!(created_path, single_out);

    let meta1 = svc
        .inspect_target(single_out.to_str().unwrap())
        .await
        .unwrap();
    assert!(!meta1.is_multi_file);
    assert!(meta1.is_private);
    assert_eq!(meta1.name, "installer.exe");
    assert_eq!(meta1.total_size_bytes, single_bytes.len() as u64);
    assert_eq!(meta1.piece_length, 16 * 1024);
    assert_eq!(meta1.piece_count, 4);
    assert_eq!(meta1.pieces_sha1, sha1_pieces(&single_bytes, 16 * 1024));
    assert_eq!(meta1.comment, "Single release");
    assert_eq!(meta1.trackers, vec!["https://tracker.example.org/announce"]);
    assert_eq!(
        meta1.web_seeds,
        vec!["https://mirror.example.org/installer.exe"]
    );

    // Multi-file creation
    let multi_dir = tmp.path().join("dist_pkg");
    std::fs::create_dir_all(multi_dir.join("docs")).unwrap();
    let f1 = deterministic_bytes(10_000, 0xA1);
    let f2 = deterministic_bytes(25_000, 0xB2);
    std::fs::write(multi_dir.join("docs").join("readme.txt"), &f1).unwrap();
    std::fs::write(multi_dir.join("payload.bin"), &f2).unwrap();
    let multi_out = tmp.path().join("multi_created.torrent");

    let created2 = create_torrent_file(&CreateTorrentRequest {
        source_path: multi_dir,
        output_path: multi_out.clone(),
        trackers: vec!["udp://tracker.example.org:6969/announce".to_string()],
        tracker_tiers: vec![],
        web_seeds: vec![],
        is_private: false,
        piece_length: None, // auto
        comment: None,
        created_by: None,
    })
    .unwrap();

    let meta2 = svc
        .inspect_target(multi_out.to_str().unwrap())
        .await
        .unwrap();
    assert!(meta2.is_multi_file);
    assert!(!meta2.is_private);
    assert_eq!(meta2.info_hash_hex, created2.info_hash_hex);
    assert_eq!(meta2.total_size_bytes, (f1.len() + f2.len()) as u64);
    assert_eq!(meta2.files.len(), 2);

    // Empty directory rejected
    let empty_dir = tmp.path().join("empty_src");
    std::fs::create_dir_all(&empty_dir).unwrap();
    assert!(
        create_torrent_file(&CreateTorrentRequest {
            source_path: empty_dir,
            output_path: tmp.path().join("empty.torrent"),
            ..Default::default()
        })
        .is_err()
    );
}

// ---------------------------------------------------------------------------
// 9. .mhs.btstate legacy format loads bitfield/selected-files/ratio and skips verified pieces
// ---------------------------------------------------------------------------

#[tokio::test]
async fn t9_legacy_btstate_resume_skips_verified_pieces_and_catches_corruption() {
    let tmp = tempfile::tempdir().unwrap();
    let save_dir = tmp.path().join("resume_dir");
    std::fs::create_dir_all(&save_dir).unwrap();

    let full_data = deterministic_bytes(32 * 1024, 0x3B); // exactly 2 pieces of 16 KiB
    let piece0 = &full_data[..16 * 1024];
    let piece1 = &full_data[16 * 1024..];

    let tor_bytes = build_torrent_bytes_from_parts(
        "resumable.bin",
        vec![(&[][..], full_data.len() as u64)],
        16 * 1024,
        &sha1_pieces(&full_data, 16 * 1024),
        false,
        &[],
        &[],
    );
    let meta = inspect_torrent_bytes(&tor_bytes, "resumable").unwrap();

    // Serve via WebSeed that tracks EXACT byte ranges requested!
    let requested_ranges = Arc::new(Mutex::new(Vec::<String>::new()));
    let req_ranges_c = requested_ranges.clone();
    let full_arc = Arc::new(full_data.clone());

    let app = Router::new().route(
        "/resumable.bin",
        get(move |headers: HeaderMap| {
            let rr = req_ranges_c.clone();
            let bytes = full_arc.clone();
            async move {
                let raw_range = headers
                    .get(axum::http::header::RANGE)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_string();
                rr.lock().unwrap().push(raw_range.clone());
                let (s, e) = parse_range_header(&headers, bytes.len()).unwrap();
                let slice = bytes[s..=e].to_vec();
                Response::builder()
                    .status(StatusCode::PARTIAL_CONTENT)
                    .header("content-range", format!("bytes {s}-{e}/{}", bytes.len()))
                    .header("content-length", slice.len().to_string())
                    .body(Body::from(slice))
                    .unwrap()
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let mut meta_ws = meta.clone();
    meta_ws
        .web_seeds
        .push(format!("http://127.0.0.1:{port}/resumable.bin"));

    // Write valid piece 0 (and zeros for piece 1) to disk + write v1.2.4 legacy ASCII "10" .mhs.btstate
    let mut partial_disk = vec![0u8; full_data.len()];
    partial_disk[..16 * 1024].copy_from_slice(piece0);
    std::fs::write(save_dir.join("resumable.bin"), &partial_disk).unwrap();

    let state_path = TorrentBtState::state_file_path(&save_dir, &meta_ws.info_hash_hex).unwrap();
    let mut legacy_state = TorrentBtState::new(&meta_ws.info_hash_hex, 2);
    legacy_state.piece_bitfield = vec![true, false];
    legacy_state.selected_files = vec![0];
    legacy_state.uploaded_bytes = 65536;
    legacy_state.downloaded_bytes = 16384;
    legacy_state.seeding_elapsed_secs = 42;
    // Verify BOTH JSON save/load AND raw v1.2.4 ASCII bitstring load!
    legacy_state.save(&state_path).unwrap();
    let loaded_json = TorrentBtState::load(&state_path, 2).unwrap();
    assert_eq!(loaded_json.piece_bitfield, vec![true, false]);
    assert_eq!(loaded_json.selected_files, vec![0]);
    assert_eq!(loaded_json.uploaded_bytes, 65536);
    assert_eq!(loaded_json.seeding_elapsed_secs, 42);
    assert!((loaded_json.share_ratio() - 4.0).abs() < 1e-6);

    // Overwrite state_path with literal v1.2.4 ASCII "10" to verify legacy v1.2.4 format compatibility too
    legacy_state.save_legacy_bitstring(&state_path).unwrap();
    let loaded_ascii = TorrentBtState::load(&state_path, 2).unwrap();
    assert_eq!(loaded_ascii.piece_bitfield, vec![true, false]);

    let svc = make_loopback_service(AppConfig {
        torrent_enable_dht: false,
        torrent_enable_lsd: false,
        ..Default::default()
    });
    let h = svc
        .add_torrent(AddTorrentRequest {
            metadata: Some(meta_ws.clone()),
            save_directory: save_dir.clone(),
            ..Default::default()
        })
        .await
        .unwrap();

    let snap = svc
        .wait_for_completion(&h.info_hash_hex, Duration::from_secs(10))
        .await
        .unwrap();
    assert_eq!(snap.status, TorrentSessionStatus::Completed);
    assert_eq!(
        std::fs::read(save_dir.join("resumable.bin")).unwrap(),
        full_data
    );

    // Piece 0 (bytes=0-16383) MUST have been skipped; ONLY piece 1 (bytes=16384-32767) requested!
    let ranges = requested_ranges.lock().unwrap().clone();
    assert_eq!(
        ranges,
        vec!["bytes=16384-32767".to_string()],
        "expected piece 0 to be skipped on resume, got ranges: {ranges:?}"
    );
    assert!(
        !state_path.exists(),
        ".mhs.btstate should be cleaned up upon completion"
    );
    svc.remove(&h.info_hash_hex, false).await.unwrap();

    // Corruption safety test: write stale state "11" while piece 1 on disk is corrupted -> re-downloads piece 1!
    let _ = piece1;
    let corrupt_dir = tmp.path().join("corrupt_dir");
    std::fs::create_dir_all(&corrupt_dir).unwrap();
    let mut corrupt_disk = full_data.clone();
    corrupt_disk[20_000] ^= 0xFF; // corrupt piece 1!
    std::fs::write(corrupt_dir.join("resumable.bin"), &corrupt_disk).unwrap();
    let corrupt_state_path =
        TorrentBtState::state_file_path(&corrupt_dir, &meta_ws.info_hash_hex).unwrap();
    let mut all_one = TorrentBtState::new(&meta_ws.info_hash_hex, 2);
    all_one.piece_bitfield = vec![true, true];
    all_one.save(&corrupt_state_path).unwrap();

    requested_ranges.lock().unwrap().clear();
    let h2 = svc
        .add_torrent(AddTorrentRequest {
            metadata: Some(meta_ws),
            save_directory: corrupt_dir.clone(),
            ..Default::default()
        })
        .await
        .unwrap();
    svc.wait_for_completion(&h2.info_hash_hex, Duration::from_secs(10))
        .await
        .unwrap();
    assert_eq!(
        std::fs::read(corrupt_dir.join("resumable.bin")).unwrap(),
        full_data
    );
    assert_eq!(
        requested_ranges.lock().unwrap().as_slice(),
        &["bytes=16384-32767".to_string()]
    );
}

// ---------------------------------------------------------------------------
// 10. Path-traversal torrent entry (../../evil.exe), ADS, and reserved device names fail closed
// ---------------------------------------------------------------------------

#[tokio::test]
async fn t10_path_traversal_and_unsafe_entries_rejected_fail_closed() {
    let dummy_hash = [0x42u8; 20];
    let bad_multi_paths: &[&[&str]] = &[
        &["..", "..", "evil.exe"],
        &["sub", "..", "..", "evil.exe"],
        &["../../evil.exe"],
        &["foo:stream.exe"],
        &["CON"],
        &["sub", "LPT1.txt"],
        &["trailing."],
    ];

    for bad_segs in bad_multi_paths {
        let tor = build_torrent_bytes_from_parts(
            "safe_bundle",
            vec![(*bad_segs, 1024)],
            16 * 1024,
            &dummy_hash,
            false,
            &[],
            &[],
        );
        let err = inspect_torrent_bytes(&tor, "bad")
            .expect_err(&format!("expected fail-closed rejection for {bad_segs:?}"));
        assert!(
            matches!(
                err,
                MhsError::PathUnsafe(_) | MhsError::ReservedDeviceName(_)
            ),
            "unexpected error variant for {bad_segs:?}: {err:?}"
        );
    }

    // Single-file torrent with traversal name "../../evil.exe" must ALSO fail closed!
    let bad_single = build_torrent_bytes_from_parts(
        "../../evil.exe",
        vec![(&[][..], 1024)],
        16 * 1024,
        &dummy_hash,
        false,
        &[],
        &[],
    );
    let err_single = inspect_torrent_bytes(&bad_single, "bad_single")
        .expect_err("expected single-file traversal ../../evil.exe rejection");
    assert!(matches!(err_single, MhsError::PathUnsafe(_)));

    // Multi-file torrent with unsafe outer directory name "../escape" must ALSO fail closed!
    let bad_outer = build_torrent_bytes_from_parts(
        "../escape",
        vec![(&["good.bin"][..], 1024)],
        16 * 1024,
        &dummy_hash,
        false,
        &[],
        &[],
    );
    let err_outer = inspect_torrent_bytes(&bad_outer, "bad_outer")
        .expect_err("expected unsafe outer folder name rejection");
    assert!(matches!(err_outer, MhsError::PathUnsafe(_)));
}

// ---------------------------------------------------------------------------
// 11. Bonus Parity & Security: BEP-53 selective file download + BEP-5 DHT + BEP-15 UDP tracker
//     + BEP-23 HTTP tracker + BEP-9 ut_metadata + VPN NIC Kill-Switch & IP_UNICAST_IF
// ---------------------------------------------------------------------------

#[tokio::test]
async fn t11_selective_bep53_magnet_ut_metadata_and_trackers() {
    let tmp = tempfile::tempdir().unwrap();
    let seed_dir = tmp.path().join("seed");
    let leech_dir = tmp.path().join("leech");
    std::fs::create_dir_all(&seed_dir).unwrap();
    std::fs::create_dir_all(&leech_dir).unwrap();

    let pkg = seed_dir.join("selective_pkg");
    std::fs::create_dir_all(&pkg).unwrap();
    let f0 = deterministic_bytes(20 * 1024, 0x10);
    let f1 = deterministic_bytes(20 * 1024, 0x20);
    let f2 = deterministic_bytes(20 * 1024, 0x30);
    std::fs::write(pkg.join("00_alpha.bin"), &f0).unwrap();
    std::fs::write(pkg.join("01_skip.bin"), &f1).unwrap();
    std::fs::write(pkg.join("02_omega.bin"), &f2).unwrap();

    let tor_path = tmp.path().join("selective.torrent");
    let created = create_torrent_file(&CreateTorrentRequest {
        source_path: pkg,
        output_path: tor_path.clone(),
        trackers: vec![],
        tracker_tiers: vec![],
        web_seeds: vec![],
        is_private: false,
        piece_length: Some(16 * 1024),
        comment: None,
        created_by: None,
    })
    .unwrap();

    let seeder_svc = make_loopback_service(AppConfig {
        torrent_enable_dht: false,
        torrent_enable_lsd: false,
        ..Default::default()
    });
    let seed_h = seeder_svc
        .add_torrent(AddTorrentRequest {
            target: Some(tor_path.to_string_lossy().into_owned()),
            save_directory: seed_dir.clone(),
            keep_seeding: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let seeder_port = seed_h.listen_port();

    // Local BEP-23 compact HTTP tracker returning 127.0.0.1:<seeder_port>
    let mut compact_peer = [0u8; 6];
    compact_peer[0..4].copy_from_slice(&[127, 0, 0, 1]);
    compact_peer[4..6].copy_from_slice(&seeder_port.to_be_bytes());
    let compact_vec = compact_peer.to_vec();

    let http_tr = Router::new().route(
        "/announce",
        get(move |RawQuery(_q): RawQuery| {
            let pv = compact_vec.clone();
            async move {
                let mut d = BTreeMap::new();
                d.insert(b"complete".to_vec(), BencodeNode::int(1));
                d.insert(b"incomplete".to_vec(), BencodeNode::int(0));
                d.insert(b"interval".to_vec(), BencodeNode::int(60));
                d.insert(b"peers".to_vec(), BencodeNode::bytes(pv));
                encode_bencode(&BencodeNode::dict(d))
            }
        }),
    );
    let tr_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let tr_port = tr_listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        axum::serve(tr_listener, http_tr).await.unwrap();
    });

    // Magnet URI without .torrent file: resolves info dict via BEP-9 ut_metadata + HTTP tracker + so=0,2!
    let magnet = format!(
        "magnet:?xt=urn:btih:{}&dn=selective_pkg&tr=http%3A%2F%2F127.0.0.1%3A{tr_port}%2Fannounce&so=0,2",
        created.info_hash_hex
    );

    let leecher_svc = make_loopback_service(AppConfig {
        torrent_enable_dht: false,
        torrent_enable_lsd: false,
        ..Default::default()
    });
    let leech_h = leecher_svc
        .add_torrent(AddTorrentRequest {
            target: Some(magnet),
            save_directory: leech_dir.clone(),
            sequential: true,
            first_last_piece_priority: true,
            ..Default::default()
        })
        .await
        .unwrap();

    let snap = leecher_svc
        .wait_for_completion(&leech_h.info_hash_hex, Duration::from_secs(15))
        .await
        .unwrap();
    assert_eq!(snap.status, TorrentSessionStatus::Completed);
    assert!(
        snap.trackers
            .iter()
            .any(|t| t.peers_returned >= 1 && t.seeders == 1),
        "expected HTTP tracker telemetry, got {:?}",
        snap.trackers
    );

    assert_eq!(
        std::fs::read(leech_dir.join("selective_pkg").join("00_alpha.bin")).unwrap(),
        f0
    );
    assert_eq!(
        std::fs::read(leech_dir.join("selective_pkg").join("02_omega.bin")).unwrap(),
        f2
    );
    assert!(
        !leech_dir.join("selective_pkg").join("01_skip.bin").exists(),
        "unselected file 01_skip.bin should not be created!"
    );

    // Pause, force_recheck, and remove(delete_data = true)
    seeder_svc.pause(&seed_h.info_hash_hex).await.unwrap();
    seeder_svc
        .force_recheck(&seed_h.info_hash_hex)
        .await
        .unwrap();
    assert_eq!(
        seeder_svc
            .live_telemetry(&seed_h.info_hash_hex)
            .unwrap()
            .completed_pieces,
        4
    );
    let (big_states, big_avail) = mhs_torrent::telemetry::downsample_piece_buckets(
        &vec![true; 1024],
        &vec![false; 1024],
        &vec![3; 1024],
    );
    assert_eq!(big_states.len(), 512);
    assert_eq!(big_avail.len(), 512);
    leecher_svc
        .remove(&leech_h.info_hash_hex, true)
        .await
        .unwrap();
    assert!(
        !leech_dir.join("selective_pkg").exists(),
        "remove(delete_data=true) should remove downloaded folder"
    );
    seeder_svc
        .remove(&seed_h.info_hash_hex, false)
        .await
        .unwrap();
}

#[tokio::test]
async fn t12_vpn_kill_switch_fail_closed_and_real_nic_unicast_if() {
    let tmp = tempfile::tempdir().unwrap();
    let payload = deterministic_bytes(16 * 1024, 0xCC);
    let tor = build_torrent_bytes_from_parts(
        "vpn_check.bin",
        vec![(&[][..], payload.len() as u64)],
        16 * 1024,
        &sha1_pieces(&payload, 16 * 1024),
        false,
        &[],
        &[],
    );
    let meta = inspect_torrent_bytes(&tor, "vpn_check").unwrap();

    // 1. Mock VPN adapter starts UP, then drops DOWN via set_adapters -> fails closed with VpnKillSwitch!
    let mock_src = Arc::new(MockAdapterSource::new(vec![make_adapter(
        "WireGuard",
        true,
        vec![Ipv4Addr::new(10, 99, 0, 2)],
        19,
        vec![],
        0,
    )]));
    let nic = Arc::new(NicBindingManager::with_source(
        "WireGuard",
        mock_src.clone(),
    ));
    let cfg_vpn = AppConfig {
        bound_network_adapter: "WireGuard".to_string(),
        ..Default::default()
    };
    let policy_vpn =
        NetworkPolicyManager::with_components(cfg_vpn.clone(), nic.clone(), LoopbackPolicy::Deny);
    let svc_vpn = TorrentService::with_policy(cfg_vpn, policy_vpn);
    assert!(svc_vpn.privacy_policy_for(false).inbound_listener_enabled);

    mock_src.set_adapters(vec![make_adapter(
        "WireGuard",
        false,
        vec![],
        19,
        vec![],
        0,
    )]);
    nic.notify_adapter_changed();

    let err = svc_vpn
        .add_torrent(AddTorrentRequest {
            metadata: Some(meta.clone()),
            save_directory: tmp.path().join("down"),
            ..Default::default()
        })
        .await
        .unwrap_err();
    assert!(
        matches!(err, MhsError::VpnKillSwitch(_)),
        "expected VpnKillSwitch when bound VPN is down, got {err:?}"
    );

    // 2. Active real Windows adapter test: verify bound_socket_bind_count() increments via IP_UNICAST_IF
    //    on BOTH the bound listener AND outbound dial!
    let real_src = Win32AdapterSource::new();
    if let Some(up_v4) = real_src
        .list_adapters()
        .unwrap()
        .into_iter()
        .find(|a| a.is_up && !a.is_loopback && !a.ipv4_addrs.is_empty() && a.if_index_v4 > 0)
    {
        let seed_dir = tmp.path().join("nic_seed");
        let leech_dir = tmp.path().join("nic_leech");
        std::fs::create_dir_all(&seed_dir).unwrap();
        std::fs::create_dir_all(&leech_dir).unwrap();
        std::fs::write(seed_dir.join("vpn_check.bin"), &payload).unwrap();

        let binds_before = bound_socket_bind_count();
        let nic_cfg = AppConfig {
            bound_network_adapter: up_v4.name.clone(),
            torrent_enable_dht: false,
            torrent_enable_lsd: false,
            ..Default::default()
        };
        let real_nic = Arc::new(NicBindingManager::new(up_v4.name.clone()));
        let real_policy =
            NetworkPolicyManager::with_components(nic_cfg.clone(), real_nic, LoopbackPolicy::Deny);
        let nic_svc = TorrentService::with_policy(nic_cfg, real_policy);

        let nic_seed_h = nic_svc
            .add_torrent(AddTorrentRequest {
                metadata: Some(meta.clone()),
                save_directory: seed_dir.clone(),
                keep_seeding: true,
                ..Default::default()
            })
            .await
            .unwrap();
        let nic_ip = up_v4.ipv4_addrs[0];
        let nic_seed_port = nic_seed_h.listen_port();
        assert!(nic_seed_port > 0);

        let binds_after_listener = bound_socket_bind_count();
        assert!(
            binds_after_listener > binds_before,
            "expected NIC-bound listener to call bind_socket_to_nic (IP_UNICAST_IF)"
        );
        nic_svc
            .remove(&nic_seed_h.info_hash_hex, false)
            .await
            .unwrap();

        // Start a loopback seeder so inbound peer SSRF policy stays strictly LoopbackPolicy::Deny on production NICs
        // while `leech_svc` still exercises real NIC-bound outbound `dial_tcp_bound(..., Some(&binding))`.
        let lo_seeder = make_loopback_service(AppConfig {
            torrent_enable_dht: false,
            torrent_enable_lsd: false,
            ..Default::default()
        });
        let seed_h = lo_seeder
            .add_torrent(AddTorrentRequest {
                metadata: Some(meta.clone()),
                save_directory: seed_dir,
                keep_seeding: true,
                ..Default::default()
            })
            .await
            .unwrap();
        let seed_port = seed_h.listen_port();
        assert!(seed_port > 0);

        // Local SOCKS5 relay bound on the real NIC IP so outbound dial uses dial_tcp_bound(Some(&binding))
        // with IP_UNICAST_IF, and forwards CONNECT 127.0.0.1:<seed_port> to the loopback seeder.
        let socks_listener = TcpListener::bind((nic_ip, 0)).await.unwrap();
        let socks_port = socks_listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut client, _)) = socks_listener.accept().await {
                tokio::spawn(async move {
                    let mut g = [0u8; 2];
                    if client.read_exact(&mut g).await.is_err() || g[0] != 0x05 {
                        return;
                    }
                    let mut ms = vec![0u8; usize::from(g[1])];
                    if client.read_exact(&mut ms).await.is_err() {
                        return;
                    }
                    let _ = client.write_all(&[0x05, 0x00]).await;
                    let mut hdr = [0u8; 4];
                    if client.read_exact(&mut hdr).await.is_err()
                        || hdr[0] != 0x05
                        || hdr[1] != 0x01
                    {
                        return;
                    }
                    let target = match hdr[3] {
                        0x01 => {
                            let mut ip4 = [0u8; 4];
                            let mut port_b = [0u8; 2];
                            if client.read_exact(&mut ip4).await.is_err()
                                || client.read_exact(&mut port_b).await.is_err()
                            {
                                return;
                            }
                            SocketAddr::new(
                                IpAddr::V4(Ipv4Addr::from(ip4)),
                                u16::from_be_bytes(port_b),
                            )
                        }
                        0x04 => {
                            let mut ip6 = [0u8; 16];
                            let mut port_b = [0u8; 2];
                            if client.read_exact(&mut ip6).await.is_err()
                                || client.read_exact(&mut port_b).await.is_err()
                            {
                                return;
                            }
                            SocketAddr::new(
                                IpAddr::V6(Ipv6Addr::from(ip6)),
                                u16::from_be_bytes(port_b),
                            )
                        }
                        _ => return,
                    };
                    if let Ok(mut up) = tokio::net::TcpStream::connect(target).await {
                        let _ = client
                            .write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0])
                            .await;
                        let _ = tokio::io::copy_bidirectional(&mut client, &mut up).await;
                    }
                });
            }
        });

        let leech_cfg = AppConfig {
            bound_network_adapter: up_v4.name.clone(),
            proxy_mode: "SOCKS5".to_string(),
            use_socks_proxy: true,
            socks_host: nic_ip.to_string(),
            socks_port: i32::from(socks_port),
            torrent_enable_dht: false,
            torrent_enable_lsd: false,
            ..Default::default()
        };
        let leech_svc = TorrentService::with_policy(
            leech_cfg.clone(),
            NetworkPolicyManager::with_components(
                leech_cfg,
                Arc::new(NicBindingManager::new(up_v4.name)),
                LoopbackPolicy::AllowLoopbackLiteral,
            ),
        );
        let leech_h = leech_svc
            .add_torrent(AddTorrentRequest {
                metadata: Some(meta),
                save_directory: leech_dir.clone(),
                direct_peers: vec![SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), seed_port)],
                ..Default::default()
            })
            .await
            .unwrap();
        let snap = leech_svc
            .wait_for_completion(&leech_h.info_hash_hex, Duration::from_secs(10))
            .await
            .unwrap();
        assert_eq!(snap.status, TorrentSessionStatus::Completed);
        assert!(
            bound_socket_bind_count() > binds_after_listener,
            "expected outbound peer dial to call bind_socket_to_nic (IP_UNICAST_IF)"
        );
        assert_eq!(
            std::fs::read(leech_dir.join("vpn_check.bin")).unwrap(),
            payload
        );
        lo_seeder
            .remove(&seed_h.info_hash_hex, false)
            .await
            .unwrap();
        leech_svc
            .remove(&leech_h.info_hash_hex, false)
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn t13_bep5_dht_and_bep15_udp_tracker_discovery_loopback() {
    let tmp = tempfile::tempdir().unwrap();
    let seed_dir = tmp.path().join("seed");
    let leech_dir = tmp.path().join("leech");
    std::fs::create_dir_all(&seed_dir).unwrap();
    std::fs::create_dir_all(&leech_dir).unwrap();

    let payload = deterministic_bytes(32 * 1024 + 13, 0x5E);
    std::fs::write(seed_dir.join("dht_udp.bin"), &payload).unwrap();

    // Start local BEP-15 UDP tracker mock
    let udp_tr_sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let udp_tr_port = udp_tr_sock.local_addr().unwrap().port();

    // Start local BEP-5 KRPC DHT node mock
    let dht_sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let dht_port = dht_sock.local_addr().unwrap().port();

    let tor_bytes = build_torrent_bytes_from_parts(
        "dht_udp.bin",
        vec![(&[][..], payload.len() as u64)],
        16 * 1024,
        &sha1_pieces(&payload, 16 * 1024),
        false,
        &[&format!("udp://127.0.0.1:{udp_tr_port}/announce")],
        &[],
    );
    let tor_path = tmp.path().join("dht_udp.torrent");
    std::fs::write(&tor_path, &tor_bytes).unwrap();

    let seeder_svc = make_loopback_service(AppConfig {
        torrent_enable_dht: false,
        torrent_enable_lsd: false,
        ..Default::default()
    });
    let seed_h = seeder_svc
        .add_torrent(AddTorrentRequest {
            target: Some(tor_path.to_string_lossy().into_owned()),
            save_directory: seed_dir,
            keep_seeding: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let seeder_port = seed_h.listen_port();

    let mut compact_peer = [0u8; 6];
    compact_peer[0..4].copy_from_slice(&[127, 0, 0, 1]);
    compact_peer[4..6].copy_from_slice(&seeder_port.to_be_bytes());

    // Serve BEP-15 UDP tracker connect + announce
    tokio::spawn(async move {
        let mut buf = [0u8; 512];
        while let Ok((n, src)) = udp_tr_sock.recv_from(&mut buf).await {
            if n >= 16 && buf[0..8] == 0x0000_0417_2710_1980u64.to_be_bytes() {
                let tx = &buf[12..16];
                let mut resp = [0u8; 16];
                resp[0..4].copy_from_slice(&0u32.to_be_bytes());
                resp[4..8].copy_from_slice(tx);
                resp[8..16].copy_from_slice(&0xCAFE_BABE_1234_5678u64.to_be_bytes());
                let _ = udp_tr_sock.send_to(&resp, src).await;
            } else if n >= 98 && buf[8..12] == 1u32.to_be_bytes() {
                let tx = &buf[12..16];
                let mut resp = Vec::with_capacity(26);
                resp.extend_from_slice(&1u32.to_be_bytes());
                resp.extend_from_slice(tx);
                resp.extend_from_slice(&60u32.to_be_bytes());
                resp.extend_from_slice(&0u32.to_be_bytes());
                resp.extend_from_slice(&1u32.to_be_bytes());
                resp.extend_from_slice(&compact_peer);
                let _ = udp_tr_sock.send_to(&resp, src).await;
            }
        }
    });

    // Serve BEP-5 KRPC DHT get_peers returning token + values
    tokio::spawn(async move {
        let mut buf = [0u8; 2048];
        while let Ok((n, src)) = dht_sock.recv_from(&mut buf).await {
            if let Ok(req) = parse_bencode(&buf[..n])
                && req.dict_get_str("q").and_then(BencodeNode::as_str) == Some("get_peers")
                && let Some(t_bytes) = req.dict_get_str("t").and_then(BencodeNode::as_bytes)
            {
                let mut r_dict = BTreeMap::new();
                r_dict.insert(b"id".to_vec(), BencodeNode::bytes([0x11u8; 20]));
                r_dict.insert(b"token".to_vec(), BencodeNode::str("tok1"));
                r_dict.insert(
                    b"values".to_vec(),
                    BencodeNode::list(vec![BencodeNode::bytes(compact_peer.to_vec())]),
                );
                let mut root = BTreeMap::new();
                root.insert(b"r".to_vec(), BencodeNode::dict(r_dict));
                root.insert(b"t".to_vec(), BencodeNode::bytes(t_bytes.to_vec()));
                root.insert(b"y".to_vec(), BencodeNode::str("r"));
                let pkt = encode_bencode(&BencodeNode::dict(root));
                let _ = dht_sock.send_to(&pkt, src).await;
            }
        }
    });

    let leecher_svc = make_loopback_service(AppConfig {
        torrent_enable_dht: true,
        torrent_enable_lsd: false,
        ..Default::default()
    });
    leecher_svc.set_dht_bootstrap_override(vec![SocketAddr::new(
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        dht_port,
    )]);
    let leech_h = leecher_svc
        .add_torrent(AddTorrentRequest {
            target: Some(tor_path.to_string_lossy().into_owned()),
            save_directory: leech_dir.clone(),
            ..Default::default()
        })
        .await
        .unwrap();

    let snap = leecher_svc
        .wait_for_completion(&leech_h.info_hash_hex, Duration::from_secs(12))
        .await
        .unwrap();
    assert_eq!(snap.status, TorrentSessionStatus::Completed);
    assert!(
        snap.trackers
            .iter()
            .any(|t| t.url.starts_with("udp://") && t.status == "OK" && t.peers_returned >= 1),
        "expected UDP tracker OK telemetry, got {:?}",
        snap.trackers
    );
    assert_eq!(
        std::fs::read(leech_dir.join("dht_udp.bin")).unwrap(),
        payload
    );

    seeder_svc
        .remove(&seed_h.info_hash_hex, false)
        .await
        .unwrap();
    leecher_svc
        .remove(&leech_h.info_hash_hex, false)
        .await
        .unwrap();
}

#[tokio::test]
async fn t14_blocklist_drops_blocked_peer_in_live_swarm() {
    let tmp = tempfile::tempdir().unwrap();
    let payload = deterministic_bytes(16 * 1024, 0x88);
    let tor = build_torrent_bytes_from_parts(
        "blocked.bin",
        vec![(&[][..], payload.len() as u64)],
        16 * 1024,
        &sha1_pieces(&payload, 16 * 1024),
        false,
        &[],
        &[],
    );
    let meta = inspect_torrent_bytes(&tor, "blocked").unwrap();

    // Canary TCP listener that must NOT receive any handshake when 127.0.0.1 is blocklisted.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let canary_port = listener.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_c = hits.clone();
    tokio::spawn(async move {
        while let Ok((_s, _)) = listener.accept().await {
            hits_c.fetch_add(1, Ordering::SeqCst);
        }
    });

    let svc = make_loopback_service(AppConfig {
        torrent_enable_dht: false,
        torrent_enable_lsd: false,
        ..Default::default()
    });
    svc.set_blocklist(PeerBlocklist::parse_bytes(b"Loopback:127.0.0.0-127.0.0.255").unwrap());

    let h = svc
        .add_torrent(AddTorrentRequest {
            metadata: Some(meta),
            save_directory: tmp.path().join("out"),
            direct_peers: vec![SocketAddr::new(
                IpAddr::V4(Ipv4Addr::LOCALHOST),
                canary_port,
            )],
            ..Default::default()
        })
        .await
        .unwrap();

    let res = svc
        .wait_for_completion(&h.info_hash_hex, Duration::from_secs(5))
        .await;
    assert!(
        res.is_err(),
        "swarm with only blocklisted peer must fail incomplete"
    );
    assert_eq!(
        hits.load(Ordering::SeqCst),
        0,
        "blocklisted peer IP must never be dialed"
    );
}

// ---------------------------------------------------------------------------
// Round 1 Security, Privacy & Protocol Regression Tests
// ---------------------------------------------------------------------------

#[tokio::test]
async fn t15_round1_concurrent_multipeer_swarm_cancel_safe_framing() {
    let tmp = tempfile::tempdir().unwrap();
    let seed1_dir = tmp.path().join("seed1");
    let seed2_dir = tmp.path().join("seed2");
    let leech1_dir = tmp.path().join("leech1");
    let leech2_dir = tmp.path().join("leech2");
    for d in [&seed1_dir, &seed2_dir, &leech1_dir, &leech2_dir] {
        std::fs::create_dir_all(d).unwrap();
    }

    // 12 pieces * 16 KiB = 192 KiB to heavily exercise concurrent Have / Unchoke / Block framing
    let payload = deterministic_bytes(12 * 16 * 1024 + 513, 0x6A);
    std::fs::write(seed1_dir.join("swarm.bin"), &payload).unwrap();
    std::fs::write(seed2_dir.join("swarm.bin"), &payload).unwrap();

    let tor_bytes = build_torrent_bytes_from_parts(
        "swarm.bin",
        vec![(&[][..], payload.len() as u64)],
        16 * 1024,
        &sha1_pieces(&payload, 16 * 1024),
        false,
        &[],
        &[],
    );
    let tor_path = tmp.path().join("swarm.torrent");
    std::fs::write(&tor_path, &tor_bytes).unwrap();

    let cfg = AppConfig {
        torrent_enable_dht: false,
        torrent_enable_lsd: false,
        ..Default::default()
    };
    let s1_svc = make_loopback_service(cfg.clone());
    let s2_svc = make_loopback_service(cfg.clone());
    let l1_svc = make_loopback_service(cfg.clone());
    let l2_svc = make_loopback_service(cfg);

    let s1_h = s1_svc
        .add_torrent(AddTorrentRequest {
            target: Some(tor_path.to_string_lossy().into_owned()),
            save_directory: seed1_dir,
            keep_seeding: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let s2_h = s2_svc
        .add_torrent(AddTorrentRequest {
            target: Some(tor_path.to_string_lossy().into_owned()),
            save_directory: seed2_dir,
            keep_seeding: true,
            ..Default::default()
        })
        .await
        .unwrap();

    let peers = vec![
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), s1_h.listen_port()),
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), s2_h.listen_port()),
    ];

    let l1_h = l1_svc
        .add_torrent(AddTorrentRequest {
            target: Some(tor_path.to_string_lossy().into_owned()),
            save_directory: leech1_dir.clone(),
            direct_peers: peers.clone(),
            ..Default::default()
        })
        .await
        .unwrap();
    let l2_h = l2_svc
        .add_torrent(AddTorrentRequest {
            target: Some(tor_path.to_string_lossy().into_owned()),
            save_directory: leech2_dir.clone(),
            direct_peers: peers,
            ..Default::default()
        })
        .await
        .unwrap();

    let (r1, r2) = tokio::join!(
        l1_svc.wait_for_completion(&l1_h.info_hash_hex, Duration::from_secs(20)),
        l2_svc.wait_for_completion(&l2_h.info_hash_hex, Duration::from_secs(20))
    );
    assert_eq!(r1.unwrap().status, TorrentSessionStatus::Completed);
    assert_eq!(r2.unwrap().status, TorrentSessionStatus::Completed);
    assert_eq!(
        std::fs::read(leech1_dir.join("swarm.bin")).unwrap(),
        payload
    );
    assert_eq!(
        std::fs::read(leech2_dir.join("swarm.bin")).unwrap(),
        payload
    );

    s1_svc.shutdown().await;
    s2_svc.shutdown().await;
    l1_svc.shutdown().await;
    l2_svc.shutdown().await;
}

#[test]
fn t16_round1_non_ascii_40_byte_btih_rejected_without_panic() {
    // 1 ASCII + 2-byte UTF-8 'é' + 37 ASCII '0' = exact byte len 40 with non-ASCII boundary at index 1..3
    let raw_40 = format!("a\u{00E9}{}", "0".repeat(37));
    assert_eq!(raw_40.len(), 40);
    let err = decode_btih_hex_or_base32(&raw_40).unwrap_err();
    assert!(matches!(err, MhsError::InvalidUrl(_)));

    let magnet = format!("magnet:?xt=urn:btih:a%C3%A9{}", "0".repeat(37));
    let m_err = parse_magnet_uri(&magnet).unwrap_err();
    assert!(matches!(m_err, MhsError::InvalidUrl(_)));

    // 2-byte UTF-8 'é' + 30 ASCII 'A' = exact byte len 32 (non-ASCII Base32)
    let raw_32 = format!("\u{00E9}{}", "A".repeat(30));
    assert_eq!(raw_32.len(), 32);
    let b32_err = decode_btih_hex_or_base32(&raw_32).unwrap_err();
    assert!(matches!(b32_err, MhsError::InvalidUrl(_)));
}

#[tokio::test]
async fn t17_round1_empty_socks5_fails_closed_across_torrent_methods() {
    let tmp = tempfile::tempdir().unwrap();
    let payload = deterministic_bytes(16 * 1024, 0x33);
    let tor = build_torrent_bytes_from_parts(
        "socks_fail.bin",
        vec![(&[][..], payload.len() as u64)],
        16 * 1024,
        &sha1_pieces(&payload, 16 * 1024),
        false,
        &[],
        &[],
    );
    let tor_path = tmp.path().join("socks_fail.torrent");
    std::fs::write(&tor_path, &tor).unwrap();

    let empty_socks_cfg = AppConfig {
        proxy_mode: "SOCKS5".to_string(),
        use_socks_proxy: true,
        socks_host: String::new(),
        socks_port: 1080,
        torrent_blocklist_url: "https://example.com/blocklist.txt".to_string(),
        ..Default::default()
    };
    let svc = make_loopback_service(empty_socks_cfg.clone());

    assert!(matches!(
        svc.inspect_target("https://example.com/test.torrent").await,
        Err(MhsError::InvalidUrl(_))
    ));
    assert!(matches!(
        svc.inspect_target(tor_path.to_str().unwrap()).await,
        Err(MhsError::InvalidUrl(_))
    ));
    assert!(matches!(
        svc.reload_blocklist_from_config().await,
        Err(MhsError::InvalidUrl(_))
    ));
    assert!(matches!(
        svc.add_torrent(AddTorrentRequest {
            target: Some(tor_path.to_string_lossy().into_owned()),
            save_directory: tmp.path().join("out"),
            ..Default::default()
        })
        .await,
        Err(MhsError::InvalidUrl(_))
    ));

    // Also verify `resume` rejects empty SOCKS5 after config update!
    let meta = inspect_torrent_bytes(&tor, "socks_fail").unwrap();
    let direct_svc = make_loopback_service(AppConfig {
        torrent_enable_dht: false,
        torrent_enable_lsd: false,
        ..Default::default()
    });
    let h = direct_svc
        .add_torrent(AddTorrentRequest {
            metadata: Some(meta),
            save_directory: tmp.path().join("resume_out"),
            ..Default::default()
        })
        .await
        .unwrap();
    direct_svc.pause(&h.info_hash_hex).await.unwrap();
    direct_svc.update_config(empty_socks_cfg);
    assert!(matches!(
        direct_svc.resume(&h.info_hash_hex).await,
        Err(MhsError::InvalidUrl(_))
    ));
    direct_svc.shutdown().await;
}

#[tokio::test]
async fn t18_round1_bound_listen_port_unicast_if_live_kill_switch_and_update_config_socks5() {
    let tmp = tempfile::tempdir().unwrap();
    let payload = deterministic_bytes(16 * 1024, 0x77);
    let tor = build_torrent_bytes_from_parts(
        "live_ctrl.bin",
        vec![(&[][..], payload.len() as u64)],
        16 * 1024,
        &sha1_pieces(&payload, 16 * 1024),
        false,
        &[],
        &[],
    );
    let meta = inspect_torrent_bytes(&tor, "live_ctrl").unwrap();

    // 1. Live `update_config` enabling SOCKS5 mid-seeding tears down inbound listener cleanly!
    let seed_dir = tmp.path().join("seed_cfg");
    std::fs::create_dir_all(&seed_dir).unwrap();
    std::fs::write(seed_dir.join("live_ctrl.bin"), &payload).unwrap();

    let svc = make_loopback_service(AppConfig {
        torrent_enable_dht: false,
        torrent_enable_lsd: false,
        ..Default::default()
    });
    let h = svc
        .add_torrent(AddTorrentRequest {
            metadata: Some(meta.clone()),
            save_directory: seed_dir,
            keep_seeding: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let active_port = h.listen_port();
    assert!(active_port > 0);
    assert!(
        TcpStream::connect(("127.0.0.1", active_port)).await.is_ok(),
        "seeder listener must accept TCP before SOCKS5 switch"
    );

    svc.update_config(AppConfig {
        proxy_mode: "SOCKS5".to_string(),
        use_socks_proxy: true,
        socks_host: "127.0.0.1".to_string(),
        socks_port: 1080,
        torrent_enable_dht: false,
        torrent_enable_lsd: false,
        ..Default::default()
    });

    let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
    let mut switched = false;
    while tokio::time::Instant::now() < deadline {
        if let Some(snap) = svc.live_telemetry(&h.info_hash_hex)
            && snap.listen_port == 0
            && h.privacy_policy().zero_udp_leak_enforced
        {
            switched = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        switched,
        "mid-session update_config enabling SOCKS5 must tear down listener and enforce zero-UDP-leak"
    );
    assert!(
        TcpStream::connect(("127.0.0.1", active_port))
            .await
            .is_err(),
        "old inbound port must refuse connections after SOCKS5 switch"
    );
    svc.shutdown().await;

    // 2. Explicit `torrent_listen_port > 0` with real Windows adapter enforces IP_UNICAST_IF
    //    AND live VpnKillSwitchTripped cancels active seeder + closes listener!
    let real_src = Win32AdapterSource::new();
    if let Some(up_v4) = real_src
        .list_adapters()
        .unwrap()
        .into_iter()
        .find(|a| a.is_up && !a.is_loopback && !a.ipv4_addrs.is_empty() && a.if_index_v4 > 0)
    {
        let nic_ip = up_v4.ipv4_addrs[0];
        let probe = std::net::TcpListener::bind((nic_ip, 0)).unwrap();
        let chosen_port = probe.local_addr().unwrap().port();
        drop(probe);

        let vpn_dir = tmp.path().join("seed_vpn");
        std::fs::create_dir_all(&vpn_dir).unwrap();
        std::fs::write(vpn_dir.join("live_ctrl.bin"), &payload).unwrap();

        let mock_src = Arc::new(MockAdapterSource::new(vec![up_v4.clone()]));
        let nic = Arc::new(NicBindingManager::with_source(
            up_v4.name.clone(),
            mock_src.clone(),
        ));
        let cfg = AppConfig {
            bound_network_adapter: up_v4.name.clone(),
            torrent_listen_port: i32::from(chosen_port),
            torrent_enable_dht: false,
            torrent_enable_lsd: false,
            ..Default::default()
        };
        let policy =
            NetworkPolicyManager::with_components(cfg.clone(), nic.clone(), LoopbackPolicy::Deny);
        let vpn_svc = TorrentService::with_policy(cfg, policy);

        let binds_before = bound_socket_bind_count();
        let vpn_h = vpn_svc
            .add_torrent(AddTorrentRequest {
                metadata: Some(meta),
                save_directory: vpn_dir,
                keep_seeding: true,
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(vpn_h.listen_port(), chosen_port);
        assert!(
            bound_socket_bind_count() > binds_before,
            "explicit torrent_listen_port > 0 must call bind_socket_to_nic_with_port (IP_UNICAST_IF)"
        );

        // Wait until seeding is active, then drop adapter -> live VpnKillSwitchTripped!
        tokio::time::sleep(Duration::from_millis(120)).await;
        mock_src.set_adapters(vec![make_adapter(
            &up_v4.name,
            false,
            vec![],
            up_v4.if_index_v4,
            vec![],
            0,
        )]);
        nic.notify_adapter_changed();

        let ks_err = vpn_svc
            .wait_for_completion(&vpn_h.info_hash_hex, Duration::from_secs(4))
            .await
            .unwrap_err();
        assert!(
            matches!(ks_err, MhsError::VpnKillSwitch(_)),
            "live adapter drop must fail active session with VpnKillSwitch, got {ks_err:?}"
        );
        let snap = vpn_svc.live_telemetry(&vpn_h.info_hash_hex).unwrap();
        assert_eq!(snap.listen_port, 0);
        assert!(TcpStream::connect((nic_ip, chosen_port)).await.is_err());
        vpn_svc.shutdown().await;
    }
}

#[tokio::test]
async fn t19_round1_webseed_content_range_path_and_max_piece_bounds() {
    let tmp = tempfile::tempdir().unwrap();
    let payload = deterministic_bytes(16 * 1024, 0x55);
    let tor = build_torrent_bytes_from_parts(
        "range_check.bin",
        vec![(&[][..], payload.len() as u64)],
        16 * 1024,
        &sha1_pieces(&payload, 16 * 1024),
        false,
        &[],
        &[],
    );
    let meta = inspect_torrent_bytes(&tor, "range_check").unwrap();

    // 1. Mismatched Content-Range on HTTP 206 must fail closed!
    let body_bad = Arc::new(payload.clone());
    let app = Router::new()
        .route(
            "/bad_range",
            get({
                let b = body_bad.clone();
                move || {
                    let b = b.clone();
                    async move {
                        Response::builder()
                            .status(StatusCode::PARTIAL_CONTENT)
                            .header("content-range", "bytes 0-100/16384")
                            .header("content-length", b.len().to_string())
                            .body(Body::from((*b).clone()))
                            .unwrap()
                    }
                }
            }),
        )
        .route(
            "/missing_range",
            get(move || {
                let b = body_bad.clone();
                async move {
                    Response::builder()
                        .status(StatusCode::PARTIAL_CONTENT)
                        .header("content-length", b.len().to_string())
                        .body(Body::from((*b).clone()))
                        .unwrap()
                }
            }),
        );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let cfg = AppConfig::default();
    let nic = Arc::new(NicBindingManager::with_source(
        "",
        Arc::new(MockAdapterSource::new(vec![])),
    ));
    let policy =
        NetworkPolicyManager::with_components(cfg, nic, LoopbackPolicy::AllowLoopbackLiteral);
    let client = policy.http_client().unwrap();
    let cancel = CancellationToken::new();

    let err_bad = fetch_webseed_piece(
        &client,
        &format!("http://127.0.0.1:{port}/bad_range"),
        &meta,
        0,
        &cancel,
    )
    .await
    .unwrap_err();
    assert!(matches!(err_bad, MhsError::Io(_)));

    let err_missing = fetch_webseed_piece(
        &client,
        &format!("http://127.0.0.1:{port}/missing_range"),
        &meta,
        0,
        &cancel,
    )
    .await
    .unwrap_err();
    assert!(matches!(err_missing, MhsError::Io(_)));

    // 2. WebSeed path traversal URL segment rejection
    assert!(matches!(
        build_webseed_file_url("https://cdn.example.com/files/", "ok", true, "../evil.exe"),
        Err(MhsError::PathUnsafe(_))
    ));
    assert!(matches!(
        build_webseed_file_url("https://cdn.example.com/files/", "..", false, ""),
        Err(MhsError::PathUnsafe(_))
    ));

    // 3. Oversized piece_length > MAX_PIECE_BYTES (64 MiB) rejected before allocation
    let mut big_meta = meta.clone();
    big_meta.piece_length = MAX_PIECE_BYTES + 1;
    assert!(matches!(
        fetch_webseed_piece(
            &client,
            &format!("http://127.0.0.1:{port}/bad_range"),
            &big_meta,
            0,
            &cancel,
        )
        .await,
        Err(MhsError::ArchiveUnsafe(_))
    ));

    let svc = make_loopback_service(AppConfig::default());
    assert!(matches!(
        svc.add_torrent(AddTorrentRequest {
            metadata: Some(big_meta),
            save_directory: tmp.path().join("big_out"),
            ..Default::default()
        })
        .await,
        Err(MhsError::ArchiveUnsafe(_))
    ));
    let oversized_tor = build_torrent_bytes_from_parts(
        "huge_piece.bin",
        vec![(&[][..], 16 * 1024)],
        128 * 1024 * 1024,
        &[0x11u8; 20],
        false,
        &[],
        &[],
    );
    assert!(matches!(
        inspect_torrent_bytes(&oversized_tor, "huge_piece"),
        Err(MhsError::ArchiveUnsafe(_))
    ));
}

#[tokio::test]
async fn t20_round1_drop_teardown_and_safe_remove_with_reparse_guard() {
    let tmp = tempfile::tempdir().unwrap();
    let payload = deterministic_bytes(32 * 1024 + 7, 0x9E);

    // 1. `Drop` on TorrentService cancels active seeding session and frees TCP listen port!
    let drop_seed_dir = tmp.path().join("drop_seed");
    std::fs::create_dir_all(&drop_seed_dir).unwrap();
    std::fs::write(drop_seed_dir.join("drop_me.bin"), &payload).unwrap();
    let tor_drop = build_torrent_bytes_from_parts(
        "drop_me.bin",
        vec![(&[][..], payload.len() as u64)],
        16 * 1024,
        &sha1_pieces(&payload, 16 * 1024),
        false,
        &[],
        &[],
    );
    let meta_drop = inspect_torrent_bytes(&tor_drop, "drop_me").unwrap();
    let drop_svc = make_loopback_service(AppConfig {
        torrent_enable_dht: false,
        torrent_enable_lsd: false,
        ..Default::default()
    });
    let drop_h = drop_svc
        .add_torrent(AddTorrentRequest {
            metadata: Some(meta_drop),
            save_directory: drop_seed_dir,
            keep_seeding: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let freed_port = drop_h.listen_port();
    assert!(freed_port > 0);
    // Keep `drop_h` alive to prove TorrentHandle doesn't leak TorrentServiceLifecycle!
    drop(drop_svc);
    let mut rebound = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
    while tokio::time::Instant::now() < deadline {
        if std::net::TcpListener::bind(("0.0.0.0", freed_port)).is_ok() {
            rebound = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        rebound,
        "dropping TorrentService must stop listener and free port {freed_port} even while TorrentHandle exists"
    );
    drop(drop_h);

    // 2. Post-transfer `remove(delete_data = true)` deletes files cleanly without ERROR_SHARING_VIOLATION!
    let seed_dir = tmp.path().join("rm_seed");
    let leech_dir = tmp.path().join("rm_leech");
    std::fs::create_dir_all(&seed_dir).unwrap();
    std::fs::create_dir_all(&leech_dir).unwrap();
    std::fs::write(seed_dir.join("drop_me.bin"), &payload).unwrap();
    let meta_rm = inspect_torrent_bytes(&tor_drop, "drop_me").unwrap();

    let s_svc = make_loopback_service(AppConfig {
        torrent_enable_dht: false,
        torrent_enable_lsd: false,
        ..Default::default()
    });
    let l_svc = make_loopback_service(AppConfig {
        torrent_enable_dht: false,
        torrent_enable_lsd: false,
        ..Default::default()
    });
    let sh = s_svc
        .add_torrent(AddTorrentRequest {
            metadata: Some(meta_rm.clone()),
            save_directory: seed_dir.clone(),
            keep_seeding: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let lh = l_svc
        .add_torrent(AddTorrentRequest {
            metadata: Some(meta_rm),
            save_directory: leech_dir.clone(),
            direct_peers: vec![SocketAddr::new(
                IpAddr::V4(Ipv4Addr::LOCALHOST),
                sh.listen_port(),
            )],
            ..Default::default()
        })
        .await
        .unwrap();
    l_svc
        .wait_for_completion(&lh.info_hash_hex, Duration::from_secs(10))
        .await
        .unwrap();
    l_svc.remove(&lh.info_hash_hex, true).await.unwrap();
    s_svc.remove(&sh.info_hash_hex, true).await.unwrap();
    assert!(!leech_dir.join("drop_me.bin").exists());
    assert!(!seed_dir.join("drop_me.bin").exists());

    // 3. `remove(delete_data = true)` returns PathUnsafe on planted NTFS junction and preserves victim!
    let victim_dir = tmp.path().join("victim");
    std::fs::create_dir_all(&victim_dir).unwrap();
    std::fs::write(victim_dir.join("secret.txt"), b"DO_NOT_DELETE").unwrap();

    let junc_tor = build_torrent_bytes_from_parts(
        "bundle_dir",
        vec![(&["sub", "item.bin"][..], 16 * 1024)],
        16 * 1024,
        &[0x22u8; 20],
        false,
        &[],
        &[],
    );
    let junc_meta = inspect_torrent_bytes(&junc_tor, "bundle_dir").unwrap();
    let junc_save = tmp.path().join("junc_save");
    std::fs::create_dir_all(&junc_save).unwrap();
    let junc_svc = make_loopback_service(AppConfig {
        torrent_enable_dht: false,
        torrent_enable_lsd: false,
        ..Default::default()
    });
    let jh = junc_svc
        .add_torrent(AddTorrentRequest {
            metadata: Some(junc_meta),
            save_directory: junc_save.clone(),
            create_subfolder: true,
            ..Default::default()
        })
        .await
        .unwrap();
    junc_svc.pause(&jh.info_hash_hex).await.unwrap();

    let root_folder = junc_save.join("bundle_dir");
    if root_folder.exists() {
        mhs_win32::safe_delete_dir_no_follow(&root_folder).unwrap();
    }
    let mklink_out = std::process::Command::new("cmd")
        .args([
            "/C",
            "mklink",
            "/J",
            &root_folder.to_string_lossy(),
            &victim_dir.to_string_lossy(),
        ])
        .output()
        .unwrap();
    assert!(
        mklink_out.status.success(),
        "mklink /J failed: {}",
        String::from_utf8_lossy(&mklink_out.stderr)
    );

    let rm_err = junc_svc.remove(&jh.info_hash_hex, true).await.unwrap_err();
    assert!(
        matches!(rm_err, MhsError::PathUnsafe(_)),
        "expected PathUnsafe when deleting through NTFS junction, got {rm_err:?}"
    );
    assert_eq!(
        std::fs::read(victim_dir.join("secret.txt")).unwrap(),
        b"DO_NOT_DELETE"
    );
    let _ = mhs_win32::safe_delete_dir_no_follow(&root_folder);
}

// ---------------------------------------------------------------------------
// Round 2 Security & Concurrency Regression Test
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t21_round2_op_lock_concurrency_and_post_shutdown_fail_closed() {
    let tmp = tempfile::tempdir().unwrap();
    let payload = deterministic_bytes(256 * 1024, 0xA5); // 16 pieces * 16 KiB
    let tor = build_torrent_bytes_from_parts(
        "resurrect.bin",
        vec![(&[][..], payload.len() as u64)],
        16 * 1024,
        &sha1_pieces(&payload, 16 * 1024),
        false,
        &[],
        &[],
    );
    let meta = inspect_torrent_bytes(&tor, "resurrect").unwrap();

    // 1. Stress concurrent `remove(true)` vs `resume` / `force_recheck` / `pause` over 12 rounds.
    //    After every round: zero orphan session, status == Stopped, listen_port == 0, and NO resurrected files!
    for round in 0..12 {
        let save_dir = tmp.path().join(format!("race_{round}"));
        std::fs::create_dir_all(&save_dir).unwrap();
        std::fs::write(save_dir.join("resurrect.bin"), &payload).unwrap();

        let svc = make_loopback_service(AppConfig {
            torrent_enable_dht: false,
            torrent_enable_lsd: false,
            ..Default::default()
        });
        let h = svc
            .add_torrent(AddTorrentRequest {
                metadata: Some(meta.clone()),
                save_directory: save_dir.clone(),
                keep_seeding: true,
                ..Default::default()
            })
            .await
            .unwrap();
        let ih = h.info_hash_hex.clone();
        let port = h.listen_port();
        assert!(port > 0);

        let barrier = Arc::new(tokio::sync::Barrier::new(4));
        let t_rem = {
            let s = svc.clone();
            let id = ih.clone();
            let b = barrier.clone();
            tokio::spawn(async move {
                b.wait().await;
                s.remove(&id, true).await
            })
        };
        let t_res = {
            let s = svc.clone();
            let id = ih.clone();
            let b = barrier.clone();
            tokio::spawn(async move {
                b.wait().await;
                s.resume(&id).await
            })
        };
        let t_chk = {
            let s = svc.clone();
            let id = ih.clone();
            let b = barrier.clone();
            tokio::spawn(async move {
                b.wait().await;
                s.force_recheck(&id).await
            })
        };
        let t_pau = {
            let s = svc.clone();
            let id = ih.clone();
            let b = barrier.clone();
            tokio::spawn(async move {
                b.wait().await;
                s.pause(&id).await
            })
        };

        let (r_rem, r_res, r_chk, r_pau) = tokio::join!(t_rem, t_res, t_chk, t_pau);
        r_rem.unwrap().expect("remove must succeed");
        for other in [r_res.unwrap(), r_chk.unwrap(), r_pau.unwrap()] {
            assert!(
                other.is_ok() || matches!(other, Err(MhsError::NotFound(_))),
                "unexpected error from concurrent op: {other:?}"
            );
        }

        // Allow any runtime yield to settle, then assert zero resurrections!
        tokio::time::sleep(Duration::from_millis(25)).await;
        assert!(
            svc.live_telemetry(&ih).is_none(),
            "removed session must not remain in service map (round {round})"
        );
        let snap = h.telemetry();
        assert_eq!(snap.status, TorrentSessionStatus::Stopped);
        assert_eq!(snap.listen_port, 0);
        assert!(
            !save_dir.join("resurrect.bin").exists(),
            "resurrect.bin must stay deleted (round {round})"
        );
        let has_btstate = std::fs::read_dir(&save_dir)
            .unwrap()
            .filter_map(Result::ok)
            .any(|e| e.file_name().to_string_lossy().ends_with(".mhs.btstate"));
        assert!(
            !has_btstate,
            "no .mhs.btstate may be recreated after remove (round {round})"
        );
    }

    // 2. Post-`shutdown()` calls (`add_torrent`, `resume`, `pause`, `force_recheck`) fail closed with Cancelled.
    let sd_dir = tmp.path().join("sd_active");
    std::fs::create_dir_all(&sd_dir).unwrap();
    std::fs::write(sd_dir.join("resurrect.bin"), &payload).unwrap();

    let svc = make_loopback_service(AppConfig {
        torrent_enable_dht: false,
        torrent_enable_lsd: false,
        ..Default::default()
    });
    let h_sd = svc
        .add_torrent(AddTorrentRequest {
            metadata: Some(meta.clone()),
            save_directory: sd_dir,
            keep_seeding: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let old_port = h_sd.listen_port();
    assert!(old_port > 0);

    svc.shutdown().await;
    assert!(svc.live_telemetry(&h_sd.info_hash_hex).is_none());
    assert_eq!(h_sd.telemetry().status, TorrentSessionStatus::Stopped);
    assert_eq!(h_sd.listen_port(), 0);
    assert!(TcpStream::connect(("127.0.0.1", old_port)).await.is_err());

    let post_add_dir = tmp.path().join("post_shutdown_add");
    assert!(matches!(
        svc.add_torrent(AddTorrentRequest {
            metadata: Some(meta.clone()),
            save_directory: post_add_dir.clone(),
            keep_seeding: true,
            ..Default::default()
        })
        .await,
        Err(MhsError::Cancelled)
    ));
    assert!(!post_add_dir.exists());
    assert!(matches!(
        svc.resume(&h_sd.info_hash_hex).await,
        Err(MhsError::Cancelled)
    ));
    assert!(matches!(
        svc.pause(&h_sd.info_hash_hex).await,
        Err(MhsError::Cancelled)
    ));
    assert!(matches!(
        svc.force_recheck(&h_sd.info_hash_hex).await,
        Err(MhsError::Cancelled)
    ));

    // 3. Concurrent `shutdown()` racing with `add_torrent`, `resume`, and `force_recheck` leaves zero orphans.
    for round in 0..8 {
        let dir_a = tmp.path().join(format!("sd_race_a_{round}"));
        let dir_b = tmp.path().join(format!("sd_race_b_{round}"));
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::write(dir_a.join("resurrect.bin"), &payload).unwrap();

        let svc_r = make_loopback_service(AppConfig {
            torrent_enable_dht: false,
            torrent_enable_lsd: false,
            ..Default::default()
        });
        let h_a = svc_r
            .add_torrent(AddTorrentRequest {
                metadata: Some(meta.clone()),
                save_directory: dir_a,
                keep_seeding: true,
                ..Default::default()
            })
            .await
            .unwrap();
        let port_a = h_a.listen_port();

        let tor_b_bytes = build_torrent_bytes_from_parts(
            "resurrect_b.bin",
            vec![(&[][..], payload.len() as u64)],
            16 * 1024,
            &sha1_pieces(&payload, 16 * 1024),
            false,
            &[],
            &[],
        );
        let meta_b = inspect_torrent_bytes(&tor_b_bytes, "resurrect_b").unwrap();

        let barrier = Arc::new(tokio::sync::Barrier::new(4));
        let j_sd = {
            let s = svc_r.clone();
            let b = barrier.clone();
            tokio::spawn(async move {
                b.wait().await;
                s.shutdown().await;
            })
        };
        let j_add = {
            let s = svc_r.clone();
            let m = meta_b.clone();
            let db = dir_b.clone();
            let b = barrier.clone();
            tokio::spawn(async move {
                b.wait().await;
                s.add_torrent(AddTorrentRequest {
                    metadata: Some(m),
                    save_directory: db,
                    keep_seeding: true,
                    ..Default::default()
                })
                .await
            })
        };
        let j_res = {
            let s = svc_r.clone();
            let id = h_a.info_hash_hex.clone();
            let b = barrier.clone();
            tokio::spawn(async move {
                b.wait().await;
                s.resume(&id).await
            })
        };
        let j_chk = {
            let s = svc_r.clone();
            let id = h_a.info_hash_hex.clone();
            let b = barrier.clone();
            tokio::spawn(async move {
                b.wait().await;
                s.force_recheck(&id).await
            })
        };

        let (_, res_add, res_res, res_chk) = tokio::join!(j_sd, j_add, j_res, j_chk);
        match res_add.unwrap() {
            Ok(hb) => {
                assert_eq!(hb.telemetry().status, TorrentSessionStatus::Stopped);
                assert_eq!(hb.listen_port(), 0);
            }
            Err(e) => assert!(
                matches!(e, MhsError::Cancelled),
                "unexpected add error: {e:?}"
            ),
        }
        let _ = res_res.unwrap();
        let _ = res_chk.unwrap();

        tokio::time::sleep(Duration::from_millis(25)).await;
        assert!(svc_r.live_telemetry(&h_a.info_hash_hex).is_none());
        assert!(svc_r.live_telemetry(&meta_b.info_hash_hex).is_none());
        assert!(TcpStream::connect(("127.0.0.1", port_a)).await.is_err());
    }
}
