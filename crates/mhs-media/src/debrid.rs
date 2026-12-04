use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::Bytes;
use chrono::{TimeZone as _, Utc};
use mhs_core::error::{MhsError, MhsResult};
use mhs_core::models::{AppConfig, DebridAccount};
use mhs_core::secret::SecretString;
use mhs_core::ssrf::{is_disallowed_hostname, validate_external_uri};
use mhs_net::{HttpRequestSpec, MhsHttpClient, NetworkPolicyManager};
use mhs_storage::SecretsVault;
use mhs_win32::scrub_sensitive_text;
use reqwest::Method;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderValue};
use serde_json::Value;
use tokio_util::sync::CancellationToken;
use url::form_urlencoded;
use zeroize::Zeroizing;

use crate::http_util::read_bounded_bytes;

const MAX_DEBRID_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const DYNAMIC_DOMAIN_TTL: Duration = Duration::from_secs(6 * 3600);
const MAX_DYNAMIC_DOMAINS: usize = 4096;

const SUPPORTED_PREMIUM_HOST_KEYWORDS: &[&str] = &[
    "rapidgator.net",
    "rg.to",
    "uploaded.net",
    "ul.to",
    "nitroflare.com",
    "turbobit.net",
    "1fichier.com",
    "mega.nz",
    "mediafire.com",
    "katfile.com",
    "ddownload.com",
    "filerice.com",
    "filefactory.com",
    "uptobox.com",
    "keep2share.cc",
    "k2s.cc",
    "alfafile.net",
    "hitfile.net",
    "sendspace.com",
    "clicknupload.click",
    "drop.download",
    "hexupload.net",
    "usersdrive.com",
];

/// Configurable API base URLs for all 5 Debrid providers (production defaults + test overrides).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebridEndpoints {
    pub real_debrid: String,
    pub all_debrid: String,
    pub premiumize: String,
    pub torbox: String,
    pub mega_debrid: String,
}

impl Default for DebridEndpoints {
    fn default() -> Self {
        Self {
            real_debrid: "https://api.real-debrid.com".to_string(),
            all_debrid: "https://api.alldebrid.com".to_string(),
            premiumize: "https://www.premiumize.me".to_string(),
            torbox: "https://api.torbox.app".to_string(),
            mega_debrid: "https://www.mega-debrid.eu".to_string(),
        }
    }
}

/// Successful link or magnet unrestrict result returned by [`DebridManager`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebridUnlockResult {
    pub unrestricted_url: String,
    pub file_name: String,
    pub provider_used: String,
    pub max_chunks: i32,
}

/// Result of [`DebridManager::verify_account`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebridAccountCheck {
    pub active: bool,
    pub status_summary: String,
}

struct DynamicDomainCache {
    domains: HashSet<String>,
    order: VecDeque<String>,
    expires_at: Option<Instant>,
}

impl DynamicDomainCache {
    fn new() -> Self {
        Self {
            domains: HashSet::new(),
            order: VecDeque::new(),
            expires_at: None,
        }
    }
}

/// Async multi-provider Debrid client supporting Real-Debrid, AllDebrid, Premiumize, TorBox, and Mega-Debrid.
pub struct DebridManager {
    http: MhsHttpClient,
    vault: SecretsVault,
    endpoints: DebridEndpoints,
    dynamic_domains: Mutex<DynamicDomainCache>,
}

impl DebridManager {
    /// Creates a [`DebridManager`] targeting the official production HTTPS APIs.
    pub fn new(policy: Arc<NetworkPolicyManager>, vault: SecretsVault) -> Self {
        Self::with_endpoints(policy, vault, DebridEndpoints::default())
    }

    /// Creates a [`DebridManager`] with explicit provider API base URLs (for deterministic mock tests).
    pub fn with_endpoints(
        policy: Arc<NetworkPolicyManager>,
        vault: SecretsVault,
        endpoints: DebridEndpoints,
    ) -> Self {
        Self {
            http: MhsHttpClient::new(policy),
            vault,
            endpoints,
            dynamic_domains: Mutex::new(DynamicDomainCache::new()),
        }
    }

    /// Returns `true` if `url` targets a known file-hoster domain (or cached dynamic hoster).
    pub fn is_potential_debrid_host(&self, url: &str) -> bool {
        let Ok(parsed) = url::Url::parse(url.trim()) else {
            return false;
        };
        let Some(host) = parsed.host_str().map(str::to_ascii_lowercase) else {
            return false;
        };
        if matches_static_hoster(&host) {
            return true;
        }
        let guard = self
            .dynamic_domains
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        matches_cached_host(&guard.domains, &host)
    }

    /// Attempts to unrestrict `original_url` through enabled Debrid accounts in configured order.
    pub async fn try_unrestrict_url(
        &self,
        original_url: &str,
        link_password: &str,
        cfg: &AppConfig,
    ) -> Option<DebridUnlockResult> {
        let cancel = CancellationToken::new();
        self.try_unrestrict_url_with_cancel(original_url, link_password, cfg, &cancel)
            .await
    }

    /// Attempts to unrestrict `original_url` with cancellation support.
    pub async fn try_unrestrict_url_with_cancel(
        &self,
        original_url: &str,
        link_password: &str,
        cfg: &AppConfig,
        cancel: &CancellationToken,
    ) -> Option<DebridUnlockResult> {
        if original_url.trim().is_empty() || cfg.debrid_accounts.is_empty() {
            return None;
        }

        if !self.is_potential_debrid_host(original_url) {
            self.refresh_real_debrid_hosts_if_due(cfg).await;
            if !self.is_potential_debrid_host(original_url) {
                return None;
            }
        }

        for acct in &cfg.debrid_accounts {
            if cancel.is_cancelled() {
                return None;
            }
            if !acct.enabled {
                continue;
            }
            let Some(token) = self.unseal_token(&acct.encrypted_api_token) else {
                continue;
            };

            let provider = acct.provider.trim();
            let attempt = if provider.eq_ignore_ascii_case("Real-Debrid") {
                self.unrestrict_real_debrid(original_url, link_password, &token)
                    .await
                    .ok()
            } else if provider.eq_ignore_ascii_case("AllDebrid") {
                self.unrestrict_all_debrid(original_url, link_password, &token, cancel)
                    .await
                    .ok()
            } else if provider.eq_ignore_ascii_case("Premiumize") {
                self.unrestrict_premiumize(original_url, &token).await.ok()
            } else if provider.eq_ignore_ascii_case("TorBox") {
                self.unrestrict_torbox(original_url, link_password, &token)
                    .await
                    .ok()
            } else if provider.eq_ignore_ascii_case("Mega-Debrid") {
                self.unrestrict_mega_debrid(original_url, link_password, &token)
                    .await
                    .ok()
            } else {
                None
            };

            if let Some(mut unlocked) = attempt
                && let Some(safe_url) =
                    normalize_safe_external_download_url(&unlocked.unrestricted_url)
            {
                unlocked.unrestricted_url = safe_url;
                return Some(unlocked);
            }
        }

        None
    }

    /// Resolves a `magnet:?` URI through enabled cloud-torrent Debrid accounts.
    pub async fn try_unlock_torrent_or_magnet(
        &self,
        magnet_uri: &str,
        cfg: &AppConfig,
        cancel: &CancellationToken,
    ) -> Option<DebridUnlockResult> {
        let trimmed = magnet_uri.trim();
        if cfg.debrid_accounts.is_empty()
            || !trimmed
                .get(..8)
                .is_some_and(|p| p.eq_ignore_ascii_case("magnet:?"))
        {
            return None;
        }

        for acct in &cfg.debrid_accounts {
            if cancel.is_cancelled() {
                return None;
            }
            if !acct.enabled {
                continue;
            }
            let Some(token) = self.unseal_token(&acct.encrypted_api_token) else {
                continue;
            };
            let provider = acct.provider.trim();
            let attempt = if provider.eq_ignore_ascii_case("Real-Debrid") {
                self.unlock_magnet_real_debrid(trimmed, &token, cancel)
                    .await
                    .ok()
            } else if provider.eq_ignore_ascii_case("AllDebrid") {
                self.unlock_magnet_all_debrid(trimmed, &token, cancel)
                    .await
                    .ok()
            } else if provider.eq_ignore_ascii_case("TorBox") {
                self.unlock_magnet_torbox(trimmed, &token, cancel)
                    .await
                    .ok()
            } else if provider.eq_ignore_ascii_case("Premiumize") {
                self.unrestrict_premiumize(trimmed, &token)
                    .await
                    .ok()
                    .map(|mut r| {
                        r.provider_used = "Premiumize Cloud".to_string();
                        r
                    })
            } else {
                None
            };

            if let Some(mut unlocked) = attempt
                && let Some(safe_url) =
                    normalize_safe_external_download_url(&unlocked.unrestricted_url)
            {
                unlocked.unrestricted_url = safe_url;
                return Some(unlocked);
            }
        }

        None
    }

    /// Verifies credentials and account status for `acct`, updating `username`, `expires_at`, and `account_status`.
    pub async fn verify_account(&self, acct: &mut DebridAccount) -> MhsResult<DebridAccountCheck> {
        let Some(token) = self.unseal_token(&acct.encrypted_api_token) else {
            acct.account_status = "No API token set".to_string();
            return Ok(DebridAccountCheck {
                active: false,
                status_summary: acct.account_status.clone(),
            });
        };

        let provider = acct.provider.trim().to_string();
        let token_ref = token.trim();
        let (url, auth) = if provider.eq_ignore_ascii_case("AllDebrid") {
            (
                format!("{}/v4/user?agent=MHS-Download-Manager", self.ad_base()),
                DebridAuth::Bearer(token_ref),
            )
        } else if provider.eq_ignore_ascii_case("Premiumize") {
            (
                format!("{}/api/account/info", self.pm_base()),
                DebridAuth::Bearer(token_ref),
            )
        } else if provider.eq_ignore_ascii_case("TorBox") {
            (
                format!("{}/v1/api/user/me", self.tb_base()),
                DebridAuth::Bearer(token_ref),
            )
        } else if provider.eq_ignore_ascii_case("Mega-Debrid") {
            (
                format!(
                    "{}/api.php?action=getUserHistory&token={}",
                    self.md_base(),
                    url_encode(token_ref)
                ),
                DebridAuth::RedactOnly(token_ref),
            )
        } else {
            (
                format!("{}/rest/1.0/user", self.rd_base()),
                DebridAuth::Bearer(token_ref),
            )
        };

        let spec = build_json_request(Method::GET, &url, auth.bearer_token(), None)
            .map_err(|e| sanitize_debrid_error(e, Some(token_ref)))?;
        let resp = match self.http.send(spec).await {
            Ok(r) => r,
            Err(err) => {
                let clean = sanitize_debrid_error(err, Some(token_ref));
                acct.account_status = format!("Verification failed: {clean}");
                return Err(clean);
            }
        };
        let status = resp.status();
        let body_bytes =
            match read_bounded_bytes(resp, MAX_DEBRID_RESPONSE_BYTES, "debrid verify").await {
                Ok(b) => b,
                Err(err) => {
                    let clean = sanitize_debrid_error(err, Some(token_ref));
                    acct.account_status = format!("Verification failed: {clean}");
                    return Err(clean);
                }
            };
        let text = String::from_utf8_lossy(&body_bytes);
        if !status.is_success() {
            let summary = format!("Error: HTTP {}", status.as_u16());
            acct.account_status = summary.clone();
            return Ok(DebridAccountCheck {
                active: false,
                status_summary: summary,
            });
        }

        let json: Value = match serde_json::from_str(&text) {
            Ok(v) => v,
            Err(e) => {
                let clean_msg = redact_debrid_secret(
                    &format!("invalid debrid account JSON: {e}"),
                    Some(token_ref),
                );
                acct.account_status = format!("Verification failed: {clean_msg}");
                return Err(MhsError::Internal(clean_msg));
            }
        };

        let has_err = json_str(&json, &["status"]).is_some_and(|s| s.eq_ignore_ascii_case("error"))
            || json_str(&json, &["response_code"]).is_some_and(|s| s.eq_ignore_ascii_case("error"))
            || json.get("success").and_then(Value::as_bool) == Some(false);
        if has_err {
            let err_msg = json_str(&json, &["message"])
                .or_else(|| json_str(&json, &["detail"]))
                .or_else(|| json_str(&json, &["response_text"]))
                .unwrap_or("Invalid token");
            let clean_err = redact_debrid_secret(err_msg, Some(token_ref));
            acct.account_status = format!("Error: {clean_err}");
            return Ok(DebridAccountCheck {
                active: false,
                status_summary: acct.account_status.clone(),
            });
        }

        let user = json_str_deep(&json, &["username", "email", "customer_id"])
            .unwrap_or(&acct.provider)
            .to_string();
        let account_type = json_str_deep(&json, &["type"]).unwrap_or("").to_string();
        let mut exp = json_str_deep(&json, &["expiration", "premium_expires_at"])
            .unwrap_or("")
            .to_string();
        if exp.is_empty()
            && let Some(unix_ts) = json_i64_deep(&json, &["premiumUntil", "premium_until"])
            && unix_ts > 0
            && let Some(dt) = Utc.timestamp_opt(unix_ts, 0).single()
        {
            exp = dt.format("%Y-%m-%d").to_string();
        }

        if !user.is_empty() && user != acct.provider {
            acct.username = user.clone();
        }
        if !exp.is_empty() {
            acct.expires_at = exp.clone();
        }

        let type_suffix = if account_type.is_empty() {
            String::new()
        } else {
            format!(" - {account_type}")
        };
        let exp_suffix = if exp.is_empty() {
            String::new()
        } else {
            format!(", exp {exp}")
        };
        acct.account_status = format!("Active ({user}{type_suffix}{exp_suffix})");
        Ok(DebridAccountCheck {
            active: true,
            status_summary: acct.account_status.clone(),
        })
    }

    fn rd_base(&self) -> &str {
        self.endpoints.real_debrid.trim_end_matches('/')
    }
    fn ad_base(&self) -> &str {
        self.endpoints.all_debrid.trim_end_matches('/')
    }
    fn pm_base(&self) -> &str {
        self.endpoints.premiumize.trim_end_matches('/')
    }
    fn tb_base(&self) -> &str {
        self.endpoints.torbox.trim_end_matches('/')
    }
    fn md_base(&self) -> &str {
        self.endpoints.mega_debrid.trim_end_matches('/')
    }

    fn unseal_token(&self, secret: &SecretString) -> Option<Zeroizing<String>> {
        let plain = secret.expose().trim();
        if !plain.is_empty() {
            return Some(Zeroizing::new(plain.to_string()));
        }
        let raw = secret.raw_persisted()?;
        let unsealed = self.vault.unprotect(raw).ok()?;
        let trimmed = unsealed.expose().trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(Zeroizing::new(trimmed.to_string()))
        }
    }

    async fn refresh_real_debrid_hosts_if_due(&self, cfg: &AppConfig) {
        let has_rd = cfg
            .debrid_accounts
            .iter()
            .any(|a| a.enabled && a.provider.eq_ignore_ascii_case("Real-Debrid"));
        if !has_rd {
            return;
        }
        {
            let mut guard = self
                .dynamic_domains
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let now = Instant::now();
            if guard.expires_at.is_some_and(|exp| now < exp) {
                return;
            }
            guard.expires_at = Some(now + DYNAMIC_DOMAIN_TTL);
        }

        let url = format!("{}/rest/1.0/hosts/domains", self.rd_base());
        let Ok(spec) = build_json_request(Method::GET, &url, None, None) else {
            return;
        };
        let Ok(resp) = self.http.send(spec).await else {
            return;
        };
        if !resp.status().is_success() {
            return;
        }
        let Ok(bytes) = read_bounded_bytes(resp, MAX_DEBRID_RESPONSE_BYTES, "rd hosts").await
        else {
            return;
        };
        let Ok(list) = serde_json::from_slice::<Vec<String>>(&bytes) else {
            return;
        };

        let mut guard = self
            .dynamic_domains
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.domains.clear();
        guard.order.clear();
        for dom in list.into_iter().take(MAX_DYNAMIC_DOMAINS) {
            let clean = dom.trim().to_ascii_lowercase();
            if !clean.is_empty() && guard.domains.insert(clean.clone()) {
                guard.order.push_back(clean);
            }
        }
    }

    async fn unrestrict_real_debrid(
        &self,
        link: &str,
        password: &str,
        token: &str,
    ) -> MhsResult<DebridUnlockResult> {
        let endpoint = format!("{}/rest/1.0/unrestrict/link", self.rd_base());
        let mut form = format!("link={}", url_encode(link));
        if !password.is_empty() {
            form.push_str("&password=");
            form.push_str(&url_encode(password));
        }
        let json = self
            .send_json(Method::POST, &endpoint, Some(token), Some(form))
            .await?;
        let direct_url = json_str(&json, &["download"])
            .ok_or_else(|| MhsError::NotFound("Real-Debrid response missing download URL".into()))?
            .to_string();
        let file_name = json_str(&json, &["filename"]).unwrap_or("").to_string();
        let max_chunks = json
            .get("chunks")
            .and_then(Value::as_i64)
            .and_then(|v| i32::try_from(v).ok())
            .unwrap_or(0);
        Ok(DebridUnlockResult {
            unrestricted_url: direct_url,
            file_name,
            provider_used: "Real-Debrid".to_string(),
            max_chunks,
        })
    }

    async fn unrestrict_all_debrid(
        &self,
        link: &str,
        password: &str,
        token: &str,
        cancel: &CancellationToken,
    ) -> MhsResult<DebridUnlockResult> {
        let mut url = format!(
            "{}/v4/link/unlock?agent=MHS-Download-Manager&link={}",
            self.ad_base(),
            url_encode(link)
        );
        if !password.is_empty() {
            url.push_str("&password=");
            url.push_str(&url_encode(password));
        }
        let json = self.send_json(Method::GET, &url, Some(token), None).await?;
        if let Some(direct_url) = json_str_deep(&json, &["link"]) {
            let file_name = json_str_deep(&json, &["filename"])
                .unwrap_or("")
                .to_string();
            let max_chunks = json_i64_deep(&json, &["max_chunks"])
                .and_then(|v| i32::try_from(v).ok())
                .unwrap_or(0);
            return Ok(DebridUnlockResult {
                unrestricted_url: direct_url.to_string(),
                file_name,
                provider_used: "AllDebrid".to_string(),
                max_chunks,
            });
        }

        let delayed_id = json_str_deep(&json, &["delayed"])
            .map(str::to_string)
            .or_else(|| json_i64_deep(&json, &["delayed"]).map(|n| n.to_string()));
        if let Some(id) = delayed_id {
            for _ in 0..6 {
                if sleep_with_cancel(Duration::from_millis(1500), cancel).await {
                    return Err(MhsError::Cancelled);
                }
                let poll_url = format!(
                    "{}/v4/link/delayed?agent=MHS-Download-Manager&id={}",
                    self.ad_base(),
                    url_encode(&id)
                );
                if let Ok(pjson) = self
                    .send_json(Method::GET, &poll_url, Some(token), None)
                    .await
                    && let Some(direct_url) = json_str_deep(&pjson, &["link"])
                {
                    let file_name = json_str_deep(&pjson, &["filename"])
                        .unwrap_or("")
                        .to_string();
                    return Ok(DebridUnlockResult {
                        unrestricted_url: direct_url.to_string(),
                        file_name,
                        provider_used: "AllDebrid".to_string(),
                        max_chunks: 0,
                    });
                }
            }
        }

        Err(MhsError::NotFound(
            "AllDebrid did not return an unlocked link".into(),
        ))
    }

    async fn unrestrict_premiumize(
        &self,
        link: &str,
        token: &str,
    ) -> MhsResult<DebridUnlockResult> {
        let endpoint = format!("{}/api/transfer/directdl", self.pm_base());
        let form = format!("src={}", url_encode(link));
        let json = self
            .send_json(Method::POST, &endpoint, Some(token), Some(form))
            .await?;
        let direct_url = json_str(&json, &["location"])
            .ok_or_else(|| MhsError::NotFound("Premiumize response missing location".into()))?
            .to_string();
        let file_name = json_str(&json, &["filename"]).unwrap_or("").to_string();
        Ok(DebridUnlockResult {
            unrestricted_url: direct_url,
            file_name,
            provider_used: "Premiumize".to_string(),
            max_chunks: 0,
        })
    }

    async fn unrestrict_torbox(
        &self,
        link: &str,
        password: &str,
        token: &str,
    ) -> MhsResult<DebridUnlockResult> {
        let create_ep = format!("{}/v1/api/webdl/createwebdownload", self.tb_base());
        let mut form = format!("link={}", url_encode(link));
        if !password.is_empty() {
            form.push_str("&password=");
            form.push_str(&url_encode(password));
        }
        let created = self
            .send_json(Method::POST, &create_ep, Some(token), Some(form))
            .await?;
        let web_id = json_i64_deep(&created, &["webdownload_id", "id"])
            .filter(|&id| id > 0)
            .ok_or_else(|| MhsError::NotFound("TorBox createwebdownload returned no id".into()))?;
        let file_name = json_str_deep(&created, &["name"]).unwrap_or("").to_string();

        let dl_ep = format!(
            "{}/v1/api/webdl/requestdl?web_id={web_id}&zip_link=false",
            self.tb_base()
        );
        let dl_json = self
            .send_json(Method::GET, &dl_ep, Some(token), None)
            .await?;
        let direct_url = json_str_deep(&dl_json, &["data", "link"])
            .ok_or_else(|| MhsError::NotFound("TorBox requestdl returned no link".into()))?
            .to_string();
        Ok(DebridUnlockResult {
            unrestricted_url: direct_url,
            file_name,
            provider_used: "TorBox".to_string(),
            max_chunks: 0,
        })
    }

    async fn unrestrict_mega_debrid(
        &self,
        link: &str,
        password: &str,
        token: &str,
    ) -> MhsResult<DebridUnlockResult> {
        let endpoint = format!(
            "{}/api.php?action=getLink&token={}",
            self.md_base(),
            url_encode(token.trim())
        );
        let mut form = format!("link={}", url_encode(link));
        if !password.is_empty() {
            form.push_str("&password=");
            form.push_str(&url_encode(password));
        }
        let json = self
            .send_json_with_auth(
                Method::POST,
                &endpoint,
                DebridAuth::RedactOnly(token.trim()),
                Some(form),
            )
            .await?;
        let direct_url = json_str(&json, &["debridLink", "link"])
            .ok_or_else(|| MhsError::NotFound("Mega-Debrid returned no link".into()))?
            .to_string();
        let file_name = json_str(&json, &["filename"]).unwrap_or("").to_string();
        Ok(DebridUnlockResult {
            unrestricted_url: direct_url,
            file_name,
            provider_used: "Mega-Debrid".to_string(),
            max_chunks: 0,
        })
    }

    async fn unlock_magnet_real_debrid(
        &self,
        magnet: &str,
        token: &str,
        cancel: &CancellationToken,
    ) -> MhsResult<DebridUnlockResult> {
        let add_ep = format!("{}/rest/1.0/torrents/addMagnet", self.rd_base());
        let added = self
            .send_json(
                Method::POST,
                &add_ep,
                Some(token),
                Some(format!("magnet={}", url_encode(magnet))),
            )
            .await?;
        let torrent_id = json_str(&added, &["id"])
            .filter(|s| !s.is_empty())
            .ok_or_else(|| MhsError::NotFound("Real-Debrid addMagnet returned no id".into()))?
            .to_string();

        let sel_ep = format!(
            "{}/rest/1.0/torrents/selectFiles/{}",
            self.rd_base(),
            url_encode(&torrent_id)
        );
        let sel_spec = build_json_request(
            Method::POST,
            &sel_ep,
            Some(token),
            Some("files=all".to_string()),
        )
        .map_err(|e| sanitize_debrid_error(e, Some(token)))?;
        let _ = self
            .http
            .send(sel_spec)
            .await
            .map_err(|e| sanitize_debrid_error(e, Some(token)))?;

        let info_ep = format!(
            "{}/rest/1.0/torrents/info/{}",
            self.rd_base(),
            url_encode(&torrent_id)
        );
        for poll in 0..5 {
            if poll > 0 && sleep_with_cancel(Duration::from_millis(1500), cancel).await {
                return Err(MhsError::Cancelled);
            }
            let info = self
                .send_json(Method::GET, &info_ep, Some(token), None)
                .await?;
            if let Some(first_link) = info
                .get("links")
                .and_then(Value::as_array)
                .and_then(|arr| arr.first())
                .and_then(Value::as_str)
                && let Ok(mut res) = self.unrestrict_real_debrid(first_link, "", token).await
            {
                res.provider_used = "Real-Debrid Cloud".to_string();
                return Ok(res);
            }
            if let Some(st) = json_str(&info, &["status"])
                && matches!(
                    st.to_ascii_lowercase().as_str(),
                    "error" | "dead" | "magnet_error"
                )
            {
                break;
            }
        }
        Err(MhsError::NotFound(
            "Real-Debrid cloud torrent produced no download link".into(),
        ))
    }

    async fn unlock_magnet_all_debrid(
        &self,
        magnet: &str,
        token: &str,
        cancel: &CancellationToken,
    ) -> MhsResult<DebridUnlockResult> {
        let up_ep = format!(
            "{}/v4/magnet/upload?agent=MHS-Download-Manager",
            self.ad_base()
        );
        let uploaded = self
            .send_json(
                Method::POST,
                &up_ep,
                Some(token),
                Some(format!("magnets[]={}", url_encode(magnet))),
            )
            .await?;
        let mag_id = json_i64_deep(&uploaded, &["id"])
            .filter(|&id| id > 0)
            .ok_or_else(|| MhsError::NotFound("AllDebrid magnet upload returned no id".into()))?;
        let base_name = json_str_deep(&uploaded, &["name"])
            .unwrap_or("")
            .to_string();

        for poll in 0..5 {
            if poll > 0 && sleep_with_cancel(Duration::from_millis(1500), cancel).await {
                return Err(MhsError::Cancelled);
            }
            let st_url = format!(
                "{}/v4/magnet/status?agent=MHS-Download-Manager&id={mag_id}",
                self.ad_base()
            );
            let st_json = self
                .send_json(Method::GET, &st_url, Some(token), None)
                .await?;
            if let Some(host_link) = json_str_deep(&st_json, &["link"])
                && host_link
                    .get(..4)
                    .is_some_and(|p| p.eq_ignore_ascii_case("http"))
                && let Ok(mut res) = self
                    .unrestrict_all_debrid(host_link, "", token, cancel)
                    .await
            {
                if res.file_name.is_empty() {
                    res.file_name = base_name;
                }
                res.provider_used = "AllDebrid Cloud".to_string();
                return Ok(res);
            }
        }
        Err(MhsError::NotFound(
            "AllDebrid cloud magnet not cached/ready".into(),
        ))
    }

    async fn unlock_magnet_torbox(
        &self,
        magnet: &str,
        token: &str,
        cancel: &CancellationToken,
    ) -> MhsResult<DebridUnlockResult> {
        let create_ep = format!("{}/v1/api/torrents/createtorrent", self.tb_base());
        let created = self
            .send_json(
                Method::POST,
                &create_ep,
                Some(token),
                Some(format!("magnet={}", url_encode(magnet))),
            )
            .await?;
        let tor_id = json_i64_deep(&created, &["torrent_id", "id"])
            .filter(|&id| id > 0)
            .ok_or_else(|| MhsError::NotFound("TorBox createtorrent returned no id".into()))?;
        let file_name = json_str_deep(&created, &["name"]).unwrap_or("").to_string();

        for poll in 0..5 {
            if poll > 0 && sleep_with_cancel(Duration::from_millis(1500), cancel).await {
                return Err(MhsError::Cancelled);
            }
            let dl_ep = format!(
                "{}/v1/api/torrents/requestdl?torrent_id={tor_id}&zip_link=true",
                self.tb_base()
            );
            if let Ok(dl_json) = self.send_json(Method::GET, &dl_ep, Some(token), None).await
                && let Some(direct_url) = json_str_deep(&dl_json, &["data", "link"])
            {
                return Ok(DebridUnlockResult {
                    unrestricted_url: direct_url.to_string(),
                    file_name,
                    provider_used: "TorBox Cloud".to_string(),
                    max_chunks: 0,
                });
            }
        }
        Err(MhsError::NotFound(
            "TorBox cloud torrent produced no download link".into(),
        ))
    }

    async fn send_json(
        &self,
        method: Method,
        url: &str,
        bearer_token: Option<&str>,
        form_body: Option<String>,
    ) -> MhsResult<Value> {
        let auth = match bearer_token {
            Some(t) => DebridAuth::Bearer(t),
            None => DebridAuth::None,
        };
        self.send_json_with_auth(method, url, auth, form_body).await
    }

    async fn send_json_with_auth(
        &self,
        method: Method,
        url: &str,
        auth: DebridAuth<'_>,
        form_body: Option<String>,
    ) -> MhsResult<Value> {
        let secret = auth.redaction_secret();
        let spec = build_json_request(method, url, auth.bearer_token(), form_body)
            .map_err(|e| sanitize_debrid_error(e, secret))?;
        let resp = self
            .http
            .send(spec)
            .await
            .map_err(|e| sanitize_debrid_error(e, secret))?;
        let status = resp.status();
        let bytes = read_bounded_bytes(resp, MAX_DEBRID_RESPONSE_BYTES, "debrid")
            .await
            .map_err(|e| sanitize_debrid_error(e, secret))?;
        if !status.is_success() {
            return Err(MhsError::HttpStatus {
                status: status.as_u16(),
                message: format!("Debrid API returned HTTP {}", status.as_u16()),
            });
        }
        serde_json::from_slice(&bytes).map_err(|e| {
            MhsError::Internal(redact_debrid_secret(
                &format!("invalid Debrid JSON response: {e}"),
                secret,
            ))
        })
    }
}

#[derive(Clone, Copy)]
enum DebridAuth<'a> {
    Bearer(&'a str),
    RedactOnly(&'a str),
    None,
}

impl<'a> DebridAuth<'a> {
    fn bearer_token(self) -> Option<&'a str> {
        match self {
            Self::Bearer(t) => Some(t),
            Self::RedactOnly(_) | Self::None => None,
        }
    }

    fn redaction_secret(self) -> Option<&'a str> {
        match self {
            Self::Bearer(t) | Self::RedactOnly(t) => Some(t),
            Self::None => None,
        }
    }
}

fn redact_debrid_secret(raw: &str, secret: Option<&str>) -> String {
    let mut text = raw.to_string();
    if let Some(tok) = secret.map(str::trim).filter(|t| t.len() >= 6) {
        if text.contains(tok) {
            text = text.replace(tok, "<REDACTED>");
        }
        let encoded = url_encode(tok);
        if encoded.len() >= 6 && text.contains(&encoded) {
            text = text.replace(&encoded, "<REDACTED>");
        }
    }
    scrub_sensitive_text(&text)
}

fn sanitize_debrid_error(err: MhsError, secret: Option<&str>) -> MhsError {
    match err {
        MhsError::Io(io_err) => MhsError::Io(std::io::Error::new(
            io_err.kind(),
            redact_debrid_secret(&io_err.to_string(), secret),
        )),
        MhsError::InvalidUrl(s) => MhsError::InvalidUrl(redact_debrid_secret(&s, secret)),
        MhsError::SsrfBlocked(s) => MhsError::SsrfBlocked(redact_debrid_secret(&s, secret)),
        MhsError::HttpStatus { status, message } => MhsError::HttpStatus {
            status,
            message: redact_debrid_secret(&message, secret),
        },
        MhsError::AuthRequired(s) => MhsError::AuthRequired(redact_debrid_secret(&s, secret)),
        MhsError::RateLimited(s) => MhsError::RateLimited(redact_debrid_secret(&s, secret)),
        MhsError::NotFound(s) => MhsError::NotFound(redact_debrid_secret(&s, secret)),
        MhsError::Internal(s) => MhsError::Internal(redact_debrid_secret(&s, secret)),
        other => other,
    }
}

fn build_json_request(
    method: Method,
    url: &str,
    bearer_token: Option<&str>,
    form_body: Option<String>,
) -> MhsResult<HttpRequestSpec> {
    let mut spec = HttpRequestSpec::new(method, url);
    if let Some(tok) = bearer_token
        && !tok.trim().is_empty()
    {
        let hv = HeaderValue::from_str(&format!("Bearer {}", tok.trim()))
            .map_err(|e| MhsError::AuthRequired(format!("invalid Bearer token header: {e}")))?;
        spec.headers.insert(AUTHORIZATION, hv);
    }
    if let Some(body) = form_body {
        spec.headers.insert(
            CONTENT_TYPE,
            HeaderValue::from_static("application/x-www-form-urlencoded"),
        );
        spec.post_body = Some(Bytes::from(body));
    }
    Ok(spec)
}

fn matches_static_hoster(host_lower: &str) -> bool {
    SUPPORTED_PREMIUM_HOST_KEYWORDS.iter().any(|&kw| {
        host_lower == kw
            || (host_lower.len() > kw.len()
                && host_lower.ends_with(kw)
                && host_lower.as_bytes()[host_lower.len() - kw.len() - 1] == b'.')
    })
}

fn matches_cached_host(domains: &HashSet<String>, host_lower: &str) -> bool {
    if domains.contains(host_lower) {
        return true;
    }
    host_lower
        .split_once('.')
        .is_some_and(|(_, parent)| domains.contains(parent))
}

fn normalize_safe_external_download_url(raw: &str) -> Option<String> {
    let validated = validate_external_uri(raw.trim(), false).ok()?;
    if !matches!(validated.scheme(), "http" | "https") {
        return None;
    }
    let host = validated.host_str()?;
    if is_disallowed_hostname(host) {
        return None;
    }
    Some(validated.to_string())
}

fn url_encode(val: &str) -> String {
    form_urlencoded::byte_serialize(val.as_bytes()).collect()
}

fn json_str<'a>(val: &'a Value, keys: &[&str]) -> Option<&'a str> {
    for &key in keys {
        if let Some(s) = val
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(s);
        }
    }
    None
}

fn json_str_deep<'a>(val: &'a Value, keys: &[&str]) -> Option<&'a str> {
    if let Some(s) = json_str(val, keys) {
        return Some(s);
    }
    match val {
        Value::Object(map) => {
            for v in map.values() {
                if let Some(found) = json_str_deep(v, keys) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => {
            for v in arr {
                if let Some(found) = json_str_deep(v, keys) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

fn json_i64_deep(val: &Value, keys: &[&str]) -> Option<i64> {
    for &key in keys {
        if let Some(n) = val.get(key).and_then(Value::as_i64) {
            return Some(n);
        }
    }
    match val {
        Value::Object(map) => {
            for v in map.values() {
                if let Some(found) = json_i64_deep(v, keys) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => {
            for v in arr {
                if let Some(found) = json_i64_deep(v, keys) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

async fn sleep_with_cancel(dur: Duration, cancel: &CancellationToken) -> bool {
    tokio::select! {
        () = cancel.cancelled() => true,
        () = tokio::time::sleep(dur) => false,
    }
}
