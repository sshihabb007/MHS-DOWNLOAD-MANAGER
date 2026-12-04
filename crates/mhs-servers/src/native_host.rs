use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use mhs_core::error::{MhsError, MhsResult};
use mhs_core::models::BridgeStatusReply;
use mhs_core::serde_compat::strip_utf8_bom;
use mhs_storage::StateStore;
use mhs_win32::{
    instance_mutex_name, is_installer_mutex_active, is_named_mutex_active,
    spawn_detached_shell_execute,
};
use serde::Deserialize;
use serde_json::json;

use crate::bridge_http::YouTubeStreamsReply;

/// Maximum Native Messaging frame length (`16 MiB`) matching Chrome/Firefox & `NativeMessagingHost.cs`.
pub const MAX_NATIVE_MESSAGE_BYTES: usize = 16 * 1024 * 1024;
/// Exact refusal message emitted when `Local\ShihabMehediIDM_InstallerActive` is held.
pub const INSTALLER_UPDATING_MESSAGE: &str =
    "MHS Download Manager is updating; please retry in a moment.";

const MAX_NATIVE_HTTP_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const DEFAULT_LAUNCH_POLL_TIMEOUT: Duration = Duration::from_millis(3200);
const DEFAULT_LAUNCH_POLL_INTERVAL: Duration = Duration::from_millis(200);

/// Hook returning whether the installer mutex is active (defaults to `mhs_win32::is_installer_mutex_active`).
pub type NativeBoolProbeFn = Arc<dyn Fn() -> bool + Send + Sync>;
/// Hook returning whether a desktop instance mutex is active for `port`.
pub type NativeInstanceProbeFn = Arc<dyn Fn(u16) -> bool + Send + Sync>;
/// Hook launching `mdm.exe /fromhost` detached when the bridge is offline.
pub type NativeLauncherFn = Arc<dyn Fn(u16) -> MhsResult<()> + Send + Sync>;
/// Optional offline fallback resolver for `action: "yt-streams"` (Phase 5 `mhs-media`).
pub type NativeYtStreamsFn = Arc<dyn Fn(&str, &str) -> YouTubeStreamsReply + Send + Sync>;

/// Configuration and injectable hooks for [`run_native_messaging_loop_with_io`] & [`handle_native_frame`].
#[derive(Clone)]
pub struct NativeHostOptions {
    pub bridge_port: u16,
    pub custom_config_dir: Option<PathBuf>,
    pub store: Option<Arc<StateStore>>,
    pub is_installer_active: Option<NativeBoolProbeFn>,
    pub is_instance_active: Option<NativeInstanceProbeFn>,
    pub launch_app: Option<NativeLauncherFn>,
    pub yt_streams_fallback: Option<NativeYtStreamsFn>,
    pub launch_poll_timeout: Duration,
    pub launch_poll_interval: Duration,
}

impl NativeHostOptions {
    /// Creates default production options for `bridge_port` and optional `--shihab-config-dir`.
    pub fn new(bridge_port: u16, custom_config_dir: Option<PathBuf>) -> Self {
        Self {
            bridge_port,
            custom_config_dir,
            store: None,
            is_installer_active: None,
            is_instance_active: None,
            launch_app: None,
            yt_streams_fallback: None,
            launch_poll_timeout: DEFAULT_LAUNCH_POLL_TIMEOUT,
            launch_poll_interval: DEFAULT_LAUNCH_POLL_INTERVAL,
        }
    }

    fn resolve_store(&self) -> MhsResult<Arc<StateStore>> {
        if let Some(ref s) = self.store {
            return Ok(s.clone());
        }
        Ok(Arc::new(StateStore::new(
            self.custom_config_dir.as_deref(),
        )?))
    }

    fn check_installer_active(&self) -> bool {
        match self.is_installer_active {
            Some(ref probe) => probe(),
            None => is_installer_mutex_active(),
        }
    }

    fn check_instance_active(&self) -> bool {
        match self.is_instance_active {
            Some(ref probe) => probe(self.bridge_port),
            None => is_named_mutex_active(&instance_mutex_name(self.bridge_port)),
        }
    }

    fn invoke_launch_app(&self) -> MhsResult<()> {
        if let Some(ref launcher) = self.launch_app {
            return launcher(self.bridge_port);
        }
        let exe = std::env::current_exe()?;
        spawn_detached_shell_execute(&exe, "/fromhost", false)
            .map_err(|e| MhsError::Io(std::io::Error::other(e.to_string())))
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NativeEnvelope {
    action: Option<String>,
    capture: Option<serde_json::Value>,
    batch: Option<serde_json::Value>,
    video_id: Option<String>,
    visitor_data: Option<String>,
}

enum HeaderRead {
    CleanEof,
    Truncated,
    Length(usize),
}

/// Runs the Chrome/Firefox Native Messaging 4-byte LE stdio loop on `stdin`/`stdout`.
///
/// Never writes any diagnostic text to `stdout`.
pub fn run_native_messaging_loop(
    bridge_port: u16,
    custom_config_dir: Option<&Path>,
) -> MhsResult<i32> {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let options = NativeHostOptions::new(bridge_port, custom_config_dir.map(Path::to_path_buf));
    run_native_messaging_loop_with_io(stdin.lock(), stdout.lock(), &options)
}

/// Runs the Native Messaging 4-byte LE framed JSON loop over arbitrary `Read`/`Write` streams.
pub fn run_native_messaging_loop_with_io<R: Read, W: Write>(
    mut reader: R,
    mut writer: W,
    options: &NativeHostOptions,
) -> MhsResult<i32> {
    loop {
        let msg_len = match read_frame_header(&mut reader)? {
            HeaderRead::CleanEof => break,
            HeaderRead::Truncated => return Ok(1),
            HeaderRead::Length(len) => len,
        };

        if msg_len == 0 || msg_len > MAX_NATIVE_MESSAGE_BYTES {
            break;
        }

        let mut payload = vec![0u8; msg_len];
        if !read_exact_payload(&mut reader, &mut payload)? {
            break;
        }

        let input_json = String::from_utf8_lossy(&payload);
        let reply_json = handle_native_frame(&input_json, options);
        let reply_bytes = reply_json.as_bytes();
        let reply_bytes = if reply_bytes.len() > MAX_NATIVE_MESSAGE_BYTES {
            br#"{"ok":false,"app":"MHS Download Manager","message":"NativeHost reply exceeded 16 MiB limit"}"#
        } else {
            reply_bytes
        };

        let out_len = u32::try_from(reply_bytes.len())
            .map_err(|_| MhsError::Internal("native reply length overflow".into()))?;
        writer.write_all(&out_len.to_le_bytes())?;
        writer.write_all(reply_bytes)?;
        writer.flush()?;
    }

    Ok(0)
}

/// Processes a single UTF-8 JSON Native Messaging frame according to `NativeMessagingHost.cs`.
pub fn handle_native_frame(raw_json: &str, options: &NativeHostOptions) -> String {
    let clean = raw_json.trim_start_matches('\u{FEFF}').trim();
    let env: NativeEnvelope = match serde_json::from_str(clean) {
        Ok(v) => v,
        Err(err) => return build_native_error_json(&format!("NativeHost error: {err}")),
    };

    let action = env
        .action
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase)
        .unwrap_or_else(|| "ping".to_string());

    if action == "get-bridge-token" {
        return match options
            .resolve_store()
            .and_then(|s| s.load_or_create_bridge_token())
        {
            Ok(token) => json!({
                "ok": true,
                "port": options.bridge_port,
                "token": token,
            })
            .to_string(),
            Err(err) => build_native_error_json(&format!("NativeHost error: {err}")),
        };
    }

    // Passive ping NEVER auto-launches mdm.exe.
    if action == "ping" {
        return match get_local_ping(options.bridge_port, Duration::from_millis(600)) {
            Ok(body) => body,
            Err(err) => build_native_error_json(&format!("NativeHost error: {err}")),
        };
    }

    // yt-streams proxies /shihab/yt-streams (or optional Phase 5 fallback) and NEVER auto-launches mdm.exe.
    if action == "yt-streams" {
        return handle_yt_streams(&env, options);
    }

    if options.check_installer_active() {
        return build_native_error_json(INSTALLER_UPDATING_MESSAGE);
    }

    if ensure_desktop_app_running(options) == LaunchGuardStatus::InstallerActive {
        return build_native_error_json(INSTALLER_UPDATING_MESSAGE);
    }

    let result = match action.as_str() {
        "capture" => match env.capture {
            Some(cap) => post_local_json(options, "/shihab/capture", &cap.to_string()),
            None => get_local_ping(options.bridge_port, Duration::from_millis(800)),
        },
        "capture-batch" => match env.batch {
            Some(batch) => post_local_json(options, "/shihab/capture-batch", &batch.to_string()),
            None => get_local_ping(options.bridge_port, Duration::from_millis(800)),
        },
        "show" => post_local_json(options, "/shihab/show", "{}"),
        "open-updater" => post_local_json(options, "/shihab/open-updater", "{}"),
        "toggle" => post_local_json(options, "/shihab/toggle", "{}"),
        "start-queue" => post_local_json(options, "/shihab/start-queue", "{}"),
        "exit" => post_local_json(options, "/shihab/exit", "{}"),
        _ => get_local_ping(options.bridge_port, Duration::from_millis(800)),
    };

    match result {
        Ok(body) => body,
        Err(err) => build_native_error_json(&format!("NativeHost error: {err}")),
    }
}

fn handle_yt_streams(env: &NativeEnvelope, options: &NativeHostOptions) -> String {
    let video_id = env.video_id.as_deref().unwrap_or("").trim();
    if video_id.is_empty() {
        let reply = YouTubeStreamsReply {
            ok: false,
            video_id: String::new(),
            error: "Invalid YouTube videoId.".to_string(),
            ..Default::default()
        };
        return serde_json::to_string(&reply)
            .unwrap_or_else(|_| r#"{"ok":false,"error":"Invalid YouTube videoId."}"#.to_string());
    }

    let visitor_data = env.visitor_data.as_deref().unwrap_or("").trim();
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    query.append_pair("videoId", video_id);
    if !visitor_data.is_empty() {
        query.append_pair("visitorData", visitor_data);
    }
    let path = format!("/shihab/yt-streams?{}", query.finish());

    let token = options
        .resolve_store()
        .and_then(|s| s.load_or_create_bridge_token())
        .ok();

    if let Ok((status, body)) = http_loopback_request(
        options.bridge_port,
        "GET",
        &path,
        token.as_deref(),
        None,
        Duration::from_millis(3500),
    ) && (status == 200 || status == 400)
        && serde_json::from_str::<serde_json::Value>(&body).is_ok()
    {
        return body;
    }

    if let Some(ref fallback) = options.yt_streams_fallback {
        let reply = fallback(video_id, visitor_data);
        if let Ok(text) = serde_json::to_string(&reply) {
            return text;
        }
    }

    let offline_reply = YouTubeStreamsReply {
        ok: false,
        video_id: video_id.to_string(),
        error: "MHS Download Manager bridge is offline".to_string(),
        ..Default::default()
    };
    serde_json::to_string(&offline_reply).unwrap_or_else(|_| {
        r#"{"ok":false,"error":"MHS Download Manager bridge is offline"}"#.to_string()
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LaunchGuardStatus {
    ReadyOrTimeout,
    InstallerActive,
}

fn ensure_desktop_app_running(options: &NativeHostOptions) -> LaunchGuardStatus {
    if get_local_ping(options.bridge_port, Duration::from_millis(500)).is_ok() {
        return LaunchGuardStatus::ReadyOrTimeout;
    }

    if options.check_installer_active() {
        return LaunchGuardStatus::InstallerActive;
    }

    if !options.check_instance_active() {
        let _ = options.invoke_launch_app();
    }

    let deadline = Instant::now() + options.launch_poll_timeout;
    let poll_interval = options.launch_poll_interval.max(Duration::from_millis(10));
    while Instant::now() < deadline {
        std::thread::sleep(poll_interval);
        if get_local_ping(options.bridge_port, Duration::from_millis(400)).is_ok() {
            return LaunchGuardStatus::ReadyOrTimeout;
        }
    }

    LaunchGuardStatus::ReadyOrTimeout
}

fn get_local_ping(port: u16, timeout: Duration) -> Result<String, String> {
    let effective = timeout.max(Duration::from_millis(250));
    let (status, body) = http_loopback_request(port, "GET", "/shihab/ping", None, None, effective)?;
    if (200..300).contains(&status) {
        Ok(body)
    } else {
        Err(format!("Bridge /shihab/ping returned HTTP {status}"))
    }
}

fn post_local_json(
    options: &NativeHostOptions,
    path: &str,
    json_body: &str,
) -> Result<String, String> {
    let token = options
        .resolve_store()
        .and_then(|s| s.load_or_create_bridge_token())
        .ok();
    let (status, body) = http_loopback_request(
        options.bridge_port,
        "POST",
        path,
        token.as_deref(),
        Some(json_body.as_bytes()),
        Duration::from_millis(3000),
    )?;
    if (200..300).contains(&status) || serde_json::from_str::<serde_json::Value>(&body).is_ok() {
        Ok(body)
    } else {
        Err(format!("Bridge {path} returned HTTP {status}"))
    }
}

fn http_loopback_request(
    port: u16,
    method: &str,
    path_and_query: &str,
    token: Option<&str>,
    body: Option<&[u8]>,
    timeout: Duration,
) -> Result<(u16, String), String> {
    if port == 0 {
        return Err("invalid bridge port 0".to_string());
    }
    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    let mut stream =
        TcpStream::connect_timeout(&addr, timeout).map_err(|e| format!("connect failed: {e}"))?;
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let mut req = Vec::with_capacity(256 + body.map_or(0, <[u8]>::len));
    let _ = write!(
        req,
        "{method} {path_and_query} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n"
    );
    if let Some(tok) = token
        && !tok.trim().is_empty()
    {
        let _ = write!(req, "X-MHS-Bridge-Token: {}\r\n", tok.trim());
    }
    if let Some(payload) = body {
        let _ = write!(
            req,
            "Content-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\n",
            payload.len()
        );
        req.extend_from_slice(b"\r\n");
        req.extend_from_slice(payload);
    } else {
        req.extend_from_slice(b"\r\n");
    }

    stream
        .write_all(&req)
        .and_then(|()| stream.flush())
        .map_err(|e| format!("write failed: {e}"))?;

    let mut raw = Vec::with_capacity(2048);
    let mut chunk = [0u8; 4096];
    let mut header_end: Option<usize> = None;
    let mut content_len: Option<usize> = None;
    let mut is_chunked = false;
    let mut status_code: u16 = 0;

    loop {
        let n = match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => n,
            Err(ref e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("read failed: {e}")),
        };
        if raw.len().saturating_add(n) > MAX_NATIVE_HTTP_RESPONSE_BYTES {
            return Err("bridge HTTP response exceeded 4 MiB limit".to_string());
        }
        raw.extend_from_slice(&chunk[..n]);

        if header_end.is_none()
            && let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n")
        {
            header_end = Some(pos);
            let head_str = String::from_utf8_lossy(&raw[..pos]);
            status_code = head_str
                .lines()
                .next()
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|c| c.parse::<u16>().ok())
                .ok_or_else(|| "invalid HTTP status line".to_string())?;
            for line in head_str.lines().skip(1) {
                if let Some((k, v)) = line.split_once(':') {
                    let k_trim = k.trim();
                    let v_trim = v.trim();
                    if k_trim.eq_ignore_ascii_case("content-length") {
                        content_len = v_trim.parse::<usize>().ok();
                    } else if k_trim.eq_ignore_ascii_case("transfer-encoding")
                        && v_trim.to_ascii_lowercase().contains("chunked")
                    {
                        is_chunked = true;
                    }
                }
            }
        }

        if let Some(h_end) = header_end {
            let body_len = raw.len().saturating_sub(h_end + 4);
            if let Some(expected) = content_len
                && body_len >= expected
            {
                break;
            }
            if is_chunked && is_chunked_complete(&raw[h_end + 4..]) {
                break;
            }
        }
    }

    let Some(h_end) = header_end else {
        return Err("incomplete HTTP response headers".to_string());
    };
    let raw_body = &raw[h_end + 4..];
    let decoded_body = if is_chunked {
        decode_chunked_body(raw_body)?
    } else if let Some(expected) = content_len {
        let take = expected.min(raw_body.len());
        raw_body[..take].to_vec()
    } else {
        raw_body.to_vec()
    };

    let clean_bytes = strip_utf8_bom(&decoded_body);
    let body_str = String::from_utf8_lossy(clean_bytes).into_owned();
    Ok((status_code, body_str))
}

fn is_chunked_complete(mut input: &[u8]) -> bool {
    while let Some(crlf) = input.windows(2).position(|w| w == b"\r\n") {
        let Ok(size_line) = std::str::from_utf8(&input[..crlf]) else {
            return false;
        };
        let hex_part = size_line.split(';').next().unwrap_or("").trim();
        let Ok(chunk_len) = usize::from_str_radix(hex_part, 16) else {
            return false;
        };
        input = &input[crlf + 2..];
        if chunk_len == 0 {
            return input.starts_with(b"\r\n");
        }
        if input.len() < chunk_len + 2 {
            return false;
        }
        input = &input[chunk_len + 2..];
    }
    false
}

fn decode_chunked_body(mut input: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    while let Some(crlf) = input.windows(2).position(|w| w == b"\r\n") {
        let size_line =
            std::str::from_utf8(&input[..crlf]).map_err(|_| "non-UTF8 chunk header".to_string())?;
        let hex_part = size_line.split(';').next().unwrap_or("").trim();
        let chunk_len =
            usize::from_str_radix(hex_part, 16).map_err(|_| "invalid chunk size".to_string())?;
        input = &input[crlf + 2..];
        if chunk_len == 0 {
            break;
        }
        if input.len() < chunk_len {
            return Err("truncated chunked response body".to_string());
        }
        if out.len().saturating_add(chunk_len) > MAX_NATIVE_HTTP_RESPONSE_BYTES {
            return Err("chunked response exceeded 4 MiB limit".to_string());
        }
        out.extend_from_slice(&input[..chunk_len]);
        input = &input[chunk_len..];
        if input.starts_with(b"\r\n") {
            input = &input[2..];
        }
    }
    Ok(out)
}

fn build_native_error_json(message: &str) -> String {
    let reply = BridgeStatusReply {
        ok: false,
        app: Some("MHS Download Manager".to_string()),
        version: Some(env!("CARGO_PKG_VERSION").to_string()),
        message: Some(message.to_string()),
        ..Default::default()
    };
    serde_json::to_string(&reply).unwrap_or_else(|_| {
        format!(
            r#"{{"ok":false,"app":"MHS Download Manager","message":{}}}"#,
            serde_json::to_string(message).unwrap_or_else(|_| "\"error\"".to_string())
        )
    })
}

fn read_frame_header<R: Read>(reader: &mut R) -> MhsResult<HeaderRead> {
    let mut buf = [0u8; 4];
    let mut offset = 0usize;
    while offset < 4 {
        match reader.read(&mut buf[offset..]) {
            Ok(0) => {
                return Ok(if offset == 0 {
                    HeaderRead::CleanEof
                } else {
                    HeaderRead::Truncated
                });
            }
            Ok(n) => offset += n,
            Err(ref e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(MhsError::Io(e)),
        }
    }
    let len = u32::from_le_bytes(buf) as usize;
    Ok(HeaderRead::Length(len))
}

fn read_exact_payload<R: Read>(reader: &mut R, dst: &mut [u8]) -> MhsResult<bool> {
    let mut offset = 0usize;
    while offset < dst.len() {
        match reader.read(&mut dst[offset..]) {
            Ok(0) => return Ok(false),
            Ok(n) => offset += n,
            Err(ref e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(MhsError::Io(e)),
        }
    }
    Ok(true)
}
