use std::convert::Infallible;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::os::windows::io::AsRawSocket;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use bytes::Bytes;
use http::{HeaderMap, HeaderValue, Method, Request, Response, StatusCode, Uri};
use hyper::body::{Body, Frame, Incoming, SizeHint};
use hyper::server::conn::http1 as server_http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use mhs_core::error::{MhsError, MhsResult};
use mhs_core::models::AppConfig;
use rand::RngCore;
use rand::rngs::OsRng;
use socket2::{Domain, Protocol, Socket, Type};
use subtle::ConstantTimeEq;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};
use zeroize::Zeroizing;

use crate::client::NetworkPolicyManager;
use crate::nic_watcher::{ResolvedNicBinding, dial_tcp_bound};
use crate::pac::{PacRoute, parse_pac_route, sanitize_host_token};

/// Maximum concurrent connections accepted by [`SubprocessLoopbackProxy`] (`48`, matching C#).
pub const MAX_CONCURRENT_SUBPROCESS_CONNECTIONS: usize = 48;
const UPSTREAM_CONNECT_TIMEOUT: Duration = Duration::from_secs(8);

enum ProxyBody {
    Empty,
    Full(Option<Bytes>),
    Incoming(Incoming),
}

impl Body for ProxyBody {
    type Data = Bytes;
    type Error = hyper::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        match &mut *self {
            Self::Empty => Poll::Ready(None),
            Self::Full(opt) => match opt.take() {
                Some(b) if !b.is_empty() => Poll::Ready(Some(Ok(Frame::data(b)))),
                _ => Poll::Ready(None),
            },
            Self::Incoming(inc) => Pin::new(inc).poll_frame(cx),
        }
    }

    fn is_end_stream(&self) -> bool {
        match self {
            Self::Empty => true,
            Self::Full(opt) => opt.as_ref().is_none_or(Bytes::is_empty),
            Self::Incoming(inc) => inc.is_end_stream(),
        }
    }

    fn size_hint(&self) -> SizeHint {
        match self {
            Self::Empty => SizeHint::with_exact(0),
            Self::Full(opt) => SizeHint::with_exact(opt.as_ref().map_or(0, Bytes::len) as u64),
            Self::Incoming(inc) => inc.size_hint(),
        }
    }
}

#[derive(Debug, Clone)]
enum UpstreamRoute {
    Direct,
    HttpProxy {
        host: String,
        port: u16,
        user: String,
        pass: Zeroizing<String>,
    },
    Socks5 {
        host: String,
        port: u16,
        user: String,
        pass: Zeroizing<String>,
    },
}

struct UpstreamConnection {
    stream: TcpStream,
    is_upstream_http_proxy: bool,
    upstream_proxy_auth: Option<Zeroizing<String>>,
    tunnel_leftover: Vec<u8>,
}

struct ProxyState {
    policy: Arc<NetworkPolicyManager>,
    username: String,
    password: Zeroizing<String>,
    expected_auth_header: Zeroizing<String>,
    semaphore: Arc<Semaphore>,
}

/// Ephemeral authenticated loopback HTTP/`CONNECT` proxy for external child tools (`yt-dlp`, `gallery-dl`).
///
/// Binds `127.0.0.1:0` with `WSA_FLAG_NO_HANDLE_INHERIT`, uses constant-time Basic auth
/// (`mhs_<16hex>:<32hex>`), caps concurrency at 48 connections, and enforces SSRF + VPN NIC binding.
pub struct SubprocessLoopbackProxy {
    state: Arc<ProxyState>,
    listen_addr: SocketAddr,
    listener_raw_socket: isize,
    shutdown_tx: watch::Sender<bool>,
    accept_task: MutexHandle,
}

struct MutexHandle(std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>);

impl SubprocessLoopbackProxy {
    /// Returns `true` when external subprocesses require the local proxy (SOCKS5, PAC, non-System DNS, or bound NIC).
    pub fn needs_local_relay(cfg: &AppConfig) -> bool {
        let p_mode = cfg.proxy_mode.trim();
        if (p_mode.eq_ignore_ascii_case("SOCKS5") || cfg.use_socks_proxy)
            && (!cfg.socks_host.trim().is_empty() || !cfg.proxy_address.trim().is_empty())
        {
            return true;
        }
        if p_mode.eq_ignore_ascii_case("PAC") && !cfg.pac_script_url.trim().is_empty() {
            return true;
        }
        if !cfg.dns_mode.trim().is_empty() && !cfg.dns_mode.trim().eq_ignore_ascii_case("System") {
            return true;
        }
        if !cfg.bound_network_adapter.trim().is_empty()
            && !crate::nic_watcher::is_any_adapter_spec(&cfg.bound_network_adapter)
        {
            return true;
        }
        false
    }

    /// Starts the ephemeral loopback proxy on `127.0.0.1:0` with `WSA_FLAG_NO_HANDLE_INHERIT`.
    pub async fn start(policy: Arc<NetworkPolicyManager>) -> MhsResult<Self> {
        let sock = Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP))?;
        sock.set_no_inherit(true)?;
        let raw_socket = sock.as_raw_socket() as isize;
        let _ = mhs_win32::disable_handle_inheritance(raw_socket);
        sock.set_nonblocking(true)?;

        let bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        sock.bind(&bind_addr.into())?;
        sock.listen(128)?;

        let std_listener: std::net::TcpListener = sock.into();
        let listen_addr = std_listener.local_addr()?;
        let listener = TcpListener::from_std(std_listener)?;

        let username = format!("mhs_{}", random_hex(8));
        let password = Zeroizing::new(random_hex(16));
        let raw_pair = Zeroizing::new(format!("{username}:{}", password.as_str()));
        let expected_auth_header =
            Zeroizing::new(format!("Basic {}", STANDARD.encode(raw_pair.as_bytes())));

        let state = Arc::new(ProxyState {
            policy,
            username,
            password,
            expected_auth_header,
            semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_SUBPROCESS_CONNECTIONS)),
        });

        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
        let loop_state = state.clone();
        let accept_handle = tokio::spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    changed = shutdown_rx.changed() => {
                        if changed.is_err() || *shutdown_rx.borrow() {
                            break;
                        }
                    }
                    accepted = listener.accept() => {
                        let Ok((stream, _)) = accepted else {
                            continue;
                        };
                        let Ok(permit) = loop_state.semaphore.clone().try_acquire_owned() else {
                            drop(stream);
                            continue;
                        };
                        let conn_state = loop_state.clone();
                        tokio::spawn(async move {
                            handle_connection(stream, conn_state, permit).await;
                        });
                    }
                }
            }
        });

        Ok(Self {
            state,
            listen_addr,
            listener_raw_socket: raw_socket,
            shutdown_tx,
            accept_task: MutexHandle(std::sync::Mutex::new(Some(accept_handle))),
        })
    }

    /// Returns the bound loopback socket address (`127.0.0.1:<port>`).
    pub fn listen_addr(&self) -> SocketAddr {
        self.listen_addr
    }

    /// Returns the raw Win32 socket handle of the listener for inheritance checks.
    pub fn listener_raw_socket(&self) -> isize {
        self.listener_raw_socket
    }

    /// Returns the ephemeral `mhs_<16hex>` username.
    pub fn username(&self) -> &str {
        &self.state.username
    }

    /// Returns the ephemeral `<32hex>` password.
    pub fn password(&self) -> &str {
        self.state.password.as_str()
    }

    /// Returns the authenticated `http://mhs_<16hex>:<32hex>@127.0.0.1:<port>` proxy URL.
    pub fn proxy_url(&self) -> Zeroizing<String> {
        Zeroizing::new(format!(
            "http://{}:{}@127.0.0.1:{}",
            self.state.username,
            self.state.password.as_str(),
            self.listen_addr.port()
        ))
    }

    /// Returns either the loopback relay URL (if needed) or direct Manual HTTP proxy URL.
    pub fn effective_subprocess_proxy_url(&self) -> Zeroizing<String> {
        let cfg = self.state.policy.config_snapshot();
        if Self::needs_local_relay(&cfg) {
            return self.proxy_url();
        }
        if (cfg.proxy_mode.trim().eq_ignore_ascii_case("Manual") || cfg.use_http_proxy)
            && !cfg.proxy_address.trim().is_empty()
            && let Some(clean_host) = sanitize_host_token(&cfg.proxy_address)
        {
            let port = if cfg.proxy_port > 0 && cfg.proxy_port <= 65535 {
                cfg.proxy_port as u16
            } else {
                8080
            };
            if !cfg.proxy_user.trim().is_empty() {
                let u: String =
                    url::form_urlencoded::byte_serialize(cfg.proxy_user.trim().as_bytes())
                        .collect();
                let p: String =
                    url::form_urlencoded::byte_serialize(cfg.proxy_password.expose().as_bytes())
                        .collect();
                return Zeroizing::new(format!("http://{u}:{p}@{clean_host}:{port}"));
            }
            return Zeroizing::new(format!("http://{clean_host}:{port}"));
        }
        Zeroizing::new(String::new())
    }

    /// Signals the accept loop to stop immediately.
    pub fn stop(&self) {
        let _ = self.shutdown_tx.send(true);
        if let Some(handle) = self
            .accept_task
            .0
            .lock()
            .expect("accept_task lock poisoned")
            .take()
        {
            handle.abort();
        }
    }
}

impl Drop for SubprocessLoopbackProxy {
    fn drop(&mut self) {
        self.stop();
    }
}

fn random_hex(byte_count: usize) -> String {
    let mut buf = Zeroizing::new(vec![0u8; byte_count]);
    OsRng.fill_bytes(&mut buf);
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(byte_count * 2);
    for &b in buf.iter() {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
    out
}

fn verify_proxy_auth(headers: &HeaderMap, expected: &str) -> bool {
    for val in headers.get_all(http::header::PROXY_AUTHORIZATION) {
        let Ok(raw) = val.to_str() else {
            continue;
        };
        let trimmed = raw.trim();
        let expected_token = expected.strip_prefix("Basic ").unwrap_or(expected);
        if trimmed.len() == expected.len()
            && trimmed
                .get(..6)
                .is_some_and(|p| p.eq_ignore_ascii_case("Basic "))
            && bool::from(trimmed.as_bytes()[6..].ct_eq(expected_token.as_bytes()))
        {
            return true;
        }
    }
    false
}

fn response_with_status(status: StatusCode, msg: &str) -> Response<ProxyBody> {
    let body = if msg.is_empty() {
        ProxyBody::Empty
    } else {
        ProxyBody::Full(Some(Bytes::copy_from_slice(msg.as_bytes())))
    };
    let mut resp = Response::new(body);
    *resp.status_mut() = status;
    resp
}

fn response_407() -> Response<ProxyBody> {
    let mut resp = response_with_status(StatusCode::PROXY_AUTHENTICATION_REQUIRED, "");
    resp.headers_mut().insert(
        http::header::PROXY_AUTHENTICATE,
        HeaderValue::from_static("Basic realm=\"MHS\""),
    );
    resp
}

async fn handle_connection(
    stream: TcpStream,
    state: Arc<ProxyState>,
    _permit: OwnedSemaphorePermit,
) {
    let _ = stream.set_nodelay(true);
    let io = TokioIo::new(stream);
    let svc = service_fn(move |req: Request<Incoming>| {
        let st = state.clone();
        async move { Ok::<_, Infallible>(handle_proxy_request(req, st).await) }
    });

    let _ = server_http1::Builder::new()
        .preserve_header_case(true)
        .title_case_headers(true)
        .serve_connection(io, svc)
        .with_upgrades()
        .await;
}

async fn handle_proxy_request(
    mut req: Request<Incoming>,
    state: Arc<ProxyState>,
) -> Response<ProxyBody> {
    if !verify_proxy_auth(req.headers(), state.expected_auth_header.as_str()) {
        return response_407();
    }

    if req.method() == Method::CONNECT {
        let Some((target_host, target_port)) = parse_connect_authority(req.uri()) else {
            return response_with_status(StatusCode::BAD_REQUEST, "invalid CONNECT authority");
        };
        let full_url = format!("https://{target_host}:{target_port}/");

        let upstream =
            match connect_upstream_tcp(&target_host, target_port, &full_url, true, &state.policy)
                .await
            {
                Ok(up) => up,
                Err(MhsError::SsrfBlocked(msg)) => {
                    return response_with_status(
                        StatusCode::FORBIDDEN,
                        &format!("SSRF blocked: {msg}"),
                    );
                }
                Err(e) => {
                    return response_with_status(
                        StatusCode::BAD_GATEWAY,
                        &format!("MHS Proxy Error: {e}"),
                    );
                }
            };

        let leftover = upstream.tunnel_leftover;
        let on_upgrade = hyper::upgrade::on(&mut req);
        tokio::spawn(async move {
            if let Ok(upgraded) = on_upgrade.await {
                let mut client_io = TokioIo::new(upgraded);
                if !leftover.is_empty() && client_io.write_all(&leftover).await.is_err() {
                    return;
                }
                let mut upstream_io = upstream.stream;
                let _ = tokio::io::copy_bidirectional(&mut client_io, &mut upstream_io).await;
            }
        });

        return response_with_status(StatusCode::OK, "");
    }

    let uri = req.uri().clone();
    let Some(scheme) = uri.scheme_str() else {
        return response_with_status(StatusCode::BAD_REQUEST, "proxy URI missing scheme");
    };
    if !scheme.eq_ignore_ascii_case("http") {
        return response_with_status(
            StatusCode::BAD_REQUEST,
            "plain HTTP forwarding requires http:// URI",
        );
    }
    let Some(raw_host) = uri.host() else {
        return response_with_status(StatusCode::BAD_REQUEST, "proxy URI missing host");
    };
    let Some(target_host) = sanitize_host_token(raw_host) else {
        return response_with_status(StatusCode::BAD_REQUEST, "invalid target host");
    };
    let target_port = uri.port_u16().unwrap_or(80);
    let full_url = uri.to_string();

    let upstream = match connect_upstream_tcp(
        &target_host,
        target_port,
        &full_url,
        false,
        &state.policy,
    )
    .await
    {
        Ok(up) => up,
        Err(MhsError::SsrfBlocked(msg)) => {
            return response_with_status(StatusCode::FORBIDDEN, &format!("SSRF blocked: {msg}"));
        }
        Err(e) => {
            return response_with_status(StatusCode::BAD_GATEWAY, &format!("MHS Proxy Error: {e}"));
        }
    };

    let (parts, body) = req.into_parts();
    let forward_uri: Uri = if upstream.is_upstream_http_proxy {
        parts.uri
    } else {
        let pq = parts
            .uri
            .path_and_query()
            .map(|p| p.as_str())
            .unwrap_or("/");
        match pq.parse::<Uri>() {
            Ok(u) => u,
            Err(_) => {
                return response_with_status(StatusCode::BAD_REQUEST, "invalid target path");
            }
        }
    };

    let mut out_req = Request::builder()
        .method(parts.method)
        .uri(forward_uri)
        .version(http::Version::HTTP_11)
        .body(ProxyBody::Incoming(body))
        .expect("valid hyper request");

    for (name, val) in &parts.headers {
        let lower = name.as_str().to_ascii_lowercase();
        if lower == "proxy-authorization" || lower == "proxy-connection" {
            continue;
        }
        out_req.headers_mut().append(name, val.clone());
    }
    if let Some(auth_val) = upstream.upstream_proxy_auth
        && let Ok(hv) = HeaderValue::from_str(auth_val.as_str())
    {
        out_req
            .headers_mut()
            .insert(http::header::PROXY_AUTHORIZATION, hv);
    }

    let up_io = TokioIo::new(upstream.stream);
    let (mut sender, conn) = match hyper::client::conn::http1::handshake(up_io).await {
        Ok(pair) => pair,
        Err(e) => {
            return response_with_status(
                StatusCode::BAD_GATEWAY,
                &format!("upstream HTTP handshake failed: {e}"),
            );
        }
    };
    tokio::spawn(async move {
        let _ = conn.await;
    });

    match sender.send_request(out_req).await {
        Ok(resp) => resp.map(ProxyBody::Incoming),
        Err(e) => response_with_status(
            StatusCode::BAD_GATEWAY,
            &format!("upstream HTTP request failed: {e}"),
        ),
    }
}

fn parse_connect_authority(uri: &Uri) -> Option<(String, u16)> {
    let auth = uri.authority()?.as_str();
    if let Some(rest) = auth.strip_prefix('[') {
        let end = rest.find(']')?;
        let host = sanitize_host_token(&rest[..end])?;
        let port_part = rest[end + 1..].trim();
        let port = if let Some(p) = port_part.strip_prefix(':') {
            p.parse::<u16>().ok().filter(|&v| v > 0)?
        } else {
            443
        };
        return Some((host, port));
    }
    if let Some((h, p)) = auth.rsplit_once(':') {
        let host = sanitize_host_token(h)?;
        let port = p.parse::<u16>().ok().filter(|&v| v > 0)?;
        Some((host, port))
    } else {
        let host = sanitize_host_token(auth)?;
        Some((host, 443))
    }
}

async fn resolve_effective_route(
    full_url: &str,
    target_host: &str,
    policy: &NetworkPolicyManager,
) -> MhsResult<UpstreamRoute> {
    let cfg = policy.config_snapshot();
    let mode = cfg.proxy_mode.trim();
    let user = cfg.proxy_user.trim().to_string();
    let pass = Zeroizing::new(cfg.proxy_password.expose().to_string());

    if mode.eq_ignore_ascii_case("SOCKS5") || cfg.use_socks_proxy {
        let raw_host = if !cfg.socks_host.trim().is_empty() {
            cfg.socks_host.trim()
        } else {
            cfg.proxy_address.trim()
        };
        if let Some(host) = sanitize_host_token(raw_host) {
            let port = if cfg.socks_port > 0 && cfg.socks_port <= 65535 {
                cfg.socks_port as u16
            } else {
                1080
            };
            return Ok(UpstreamRoute::Socks5 {
                host,
                port,
                user,
                pass,
            });
        }
    }

    if (mode.eq_ignore_ascii_case("Manual") || cfg.use_http_proxy)
        && !cfg.proxy_address.trim().is_empty()
        && let Some(host) = sanitize_host_token(&cfg.proxy_address)
    {
        let port = if cfg.proxy_port > 0 && cfg.proxy_port <= 65535 {
            cfg.proxy_port as u16
        } else {
            8080
        };
        return Ok(UpstreamRoute::HttpProxy {
            host,
            port,
            user,
            pass,
        });
    }

    if mode.eq_ignore_ascii_case("PAC") && !cfg.pac_script_url.trim().is_empty() {
        let pac_client = policy.build_client()?;
        let script = policy
            .pac_evaluator()
            .load_pac_script(
                cfg.pac_script_url.trim(),
                &pac_client,
                policy.nic_manager(),
                policy.resolver(),
            )
            .await?;
        let token = crate::pac::evaluate_pac_find_proxy_for_url(&script, full_url, target_host);
        return match parse_pac_route(&token) {
            PacRoute::Direct => Ok(UpstreamRoute::Direct),
            PacRoute::HttpProxy { host, port } => Ok(UpstreamRoute::HttpProxy {
                host,
                port,
                user,
                pass,
            }),
            PacRoute::Socks5 { host, port } => Ok(UpstreamRoute::Socks5 {
                host,
                port,
                user,
                pass,
            }),
        };
    }

    Ok(UpstreamRoute::Direct)
}

async fn dial_proxy_endpoint(
    proxy_host: &str,
    proxy_port: u16,
    binding: Option<&ResolvedNicBinding>,
    policy: &NetworkPolicyManager,
) -> MhsResult<TcpStream> {
    let clean = proxy_host.trim().trim_matches(['[', ']']);
    let addrs: Vec<SocketAddr> = if let Ok(ip) = clean.parse::<IpAddr>() {
        vec![SocketAddr::new(ip, proxy_port)]
    } else {
        policy
            .resolver()
            .resolve_socket_addrs(clean, proxy_port)
            .await?
    };

    // If user configured a local loopback proxy (e.g. 127.0.0.1:9050), dial loopback directly
    // AFTER VPN NIC status was already validated above.
    let eff_binding = if addrs.iter().all(|a| a.ip().is_loopback()) {
        None
    } else {
        binding
    };
    dial_tcp_bound(&addrs, eff_binding, UPSTREAM_CONNECT_TIMEOUT).await
}

async fn connect_upstream_tcp(
    target_host: &str,
    target_port: u16,
    full_url: &str,
    is_connect_tunnel: bool,
    policy: &NetworkPolicyManager,
) -> MhsResult<UpstreamConnection> {
    // 1. Fail-closed VPN kill-switch validation before any DNS or socket call.
    let binding = policy.nic_manager().resolve_active_binding()?;

    // 2. Enforce SSRF host/IP policy on target BEFORE resolving or forwarding through any upstream proxy.
    policy.resolver().validate_target_host(target_host)?;

    let route = resolve_effective_route(full_url, target_host, policy).await?;
    match route {
        UpstreamRoute::Socks5 {
            host,
            port,
            user,
            pass,
        } => {
            let mut stream = dial_proxy_endpoint(&host, port, binding.as_ref(), policy).await?;
            socks5_connect_domain(&mut stream, target_host, target_port, &user, pass.as_str())
                .await?;
            Ok(UpstreamConnection {
                stream,
                is_upstream_http_proxy: false,
                upstream_proxy_auth: None,
                tunnel_leftover: Vec::new(),
            })
        }
        UpstreamRoute::HttpProxy {
            host,
            port,
            user,
            pass,
        } => {
            let mut stream = dial_proxy_endpoint(&host, port, binding.as_ref(), policy).await?;
            let auth_hdr = (!user.is_empty()).then(|| {
                let raw = Zeroizing::new(format!("{user}:{}", pass.as_str()));
                Zeroizing::new(format!("Basic {}", STANDARD.encode(raw.as_bytes())))
            });
            if is_connect_tunnel {
                let mut cmd = format!(
                    "CONNECT {target_host}:{target_port} HTTP/1.1\r\nHost: {target_host}:{target_port}\r\n"
                );
                if let Some(ref auth) = auth_hdr {
                    cmd.push_str("Proxy-Authorization: ");
                    cmd.push_str(auth.as_str());
                    cmd.push_str("\r\n");
                }
                cmd.push_str("\r\n");
                stream.write_all(cmd.as_bytes()).await?;
                let tunnel_leftover = read_upstream_connect_200(&mut stream).await?;
                Ok(UpstreamConnection {
                    stream,
                    is_upstream_http_proxy: false,
                    upstream_proxy_auth: None,
                    tunnel_leftover,
                })
            } else {
                Ok(UpstreamConnection {
                    stream,
                    is_upstream_http_proxy: true,
                    upstream_proxy_auth: auth_hdr,
                    tunnel_leftover: Vec::new(),
                })
            }
        }
        UpstreamRoute::Direct => {
            let addrs = policy
                .resolver()
                .resolve_socket_addrs(target_host, target_port)
                .await?;
            let stream = dial_tcp_bound(&addrs, binding.as_ref(), UPSTREAM_CONNECT_TIMEOUT).await?;
            Ok(UpstreamConnection {
                stream,
                is_upstream_http_proxy: false,
                upstream_proxy_auth: None,
                tunnel_leftover: Vec::new(),
            })
        }
    }
}

async fn read_upstream_connect_200(stream: &mut TcpStream) -> MhsResult<Vec<u8>> {
    let mut acc = Vec::with_capacity(512);
    let mut tmp = [0u8; 512];
    let hdr_end;
    loop {
        let n = stream.read(&mut tmp).await?;
        if n == 0 {
            return Err(MhsError::Io(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "upstream HTTP proxy closed during CONNECT",
            )));
        }
        acc.extend_from_slice(&tmp[..n]);
        if let Some(pos) = acc.windows(4).position(|w| w == b"\r\n\r\n") {
            hdr_end = pos;
            break;
        }
        if acc.len() > 16_384 {
            return Err(MhsError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "upstream HTTP proxy CONNECT header exceeded 16 KiB",
            )));
        }
    }
    let text = String::from_utf8_lossy(&acc[..hdr_end]);
    let status_line = text.lines().next().unwrap_or("");
    if !status_line.contains(" 200 ") && !status_line.ends_with(" 200") {
        return Err(MhsError::Io(std::io::Error::other(format!(
            "upstream HTTP proxy refused CONNECT: {status_line}"
        ))));
    }
    Ok(acc[hdr_end + 4..].to_vec())
}

async fn socks5_connect_domain(
    stream: &mut TcpStream,
    target_host: &str,
    target_port: u16,
    user: &str,
    pass: &str,
) -> MhsResult<()> {
    let host_bytes = target_host.as_bytes();
    if host_bytes.is_empty() || host_bytes.len() > 255 {
        return Err(MhsError::InvalidUrl(
            "target host exceeds SOCKS5 255-byte domain limit".into(),
        ));
    }

    let has_auth = !user.is_empty();
    let greeting: &[u8] = if has_auth {
        &[0x05, 0x02, 0x00, 0x02]
    } else {
        &[0x05, 0x01, 0x00]
    };
    stream.write_all(greeting).await?;

    let mut choice = [0u8; 2];
    stream.read_exact(&mut choice).await?;
    if choice[0] != 0x05 || choice[1] == 0xFF {
        return Err(MhsError::Io(std::io::Error::other(
            "SOCKS5 proxy rejected authentication methods",
        )));
    }
    if choice[1] == 0x02 {
        let u_bytes = user.as_bytes();
        let p_bytes = pass.as_bytes();
        if u_bytes.len() > 255 || p_bytes.len() > 255 {
            return Err(MhsError::AuthRequired(
                "SOCKS5 credentials exceed RFC 1929 255-byte limit".into(),
            ));
        }
        let mut pkt = Zeroizing::new(Vec::with_capacity(3 + u_bytes.len() + p_bytes.len()));
        pkt.push(0x01);
        pkt.push(u_bytes.len() as u8);
        pkt.extend_from_slice(u_bytes);
        pkt.push(p_bytes.len() as u8);
        pkt.extend_from_slice(p_bytes);
        stream.write_all(&pkt).await?;

        let mut auth_resp = [0u8; 2];
        stream.read_exact(&mut auth_resp).await?;
        if auth_resp[1] != 0x00 {
            return Err(MhsError::AuthRequired(
                "SOCKS5 username/password authentication failed".into(),
            ));
        }
    }

    // Remote DNS resolution (`ATYP = 0x03`) guarantees zero local DNS leaks.
    let mut req = Vec::with_capacity(7 + host_bytes.len());
    req.extend_from_slice(&[0x05, 0x01, 0x00, 0x03, host_bytes.len() as u8]);
    req.extend_from_slice(host_bytes);
    req.push((target_port >> 8) as u8);
    req.push((target_port & 0xFF) as u8);
    stream.write_all(&req).await?;

    let mut hdr = [0u8; 4];
    stream.read_exact(&mut hdr).await?;
    if hdr[1] != 0x00 {
        return Err(MhsError::Io(std::io::Error::other(format!(
            "SOCKS5 CONNECT failed with code {}",
            hdr[1]
        ))));
    }
    let skip_len = match hdr[3] {
        0x01 => 4 + 2,
        0x04 => 16 + 2,
        0x03 => {
            let mut dlen = [0u8; 1];
            stream.read_exact(&mut dlen).await?;
            usize::from(dlen[0]) + 2
        }
        _ => 0,
    };
    if skip_len > 0 {
        let mut discard = vec![0u8; skip_len];
        stream.read_exact(&mut discard).await?;
    }
    Ok(())
}
