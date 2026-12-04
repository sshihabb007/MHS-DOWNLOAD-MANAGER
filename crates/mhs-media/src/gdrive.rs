use regex::Regex;
use reqwest::Method;
use reqwest::header::CONTENT_TYPE;
use std::sync::OnceLock;
use url::{Url, form_urlencoded};

use mhs_core::ssrf::{is_disallowed_hostname, validate_external_uri};
use mhs_net::{HttpRequestSpec, MhsHttpClient};

use crate::http_util::read_bounded_bytes;

const MAX_CONFIRM_HTML_BYTES: usize = 2 * 1024 * 1024;
const ALLOWED_GDRIVE_HOSTS: &[&str] = &[
    "drive.google.com",
    "drive.usercontent.google.com",
    "docs.google.com",
];

/// Resolved direct-download URL and optional suggested filename for Google Drive / Google Docs links.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoogleDriveResolvedUrl {
    pub direct_url: String,
    pub suggested_file_name: Option<String>,
}

/// Stateless resolver for Google Docs/Sheets/Slides export URLs, Google Drive `/file/d/` & `?id=`
/// links, and HTML virus-scan confirmation forms.
pub struct GoogleDriveResolver;

impl GoogleDriveResolver {
    /// Resolves Google Docs/Sheets/Slides or Google Drive file links to direct export/download URLs.
    pub fn try_resolve_url(input_url: &str) -> Option<GoogleDriveResolvedUrl> {
        let parsed = Url::parse(input_url.trim()).ok()?;
        let host = parsed.host_str()?.to_ascii_lowercase();

        if host == "docs.google.com"
            && let Some(caps) = docs_path_regex().captures(parsed.path())
        {
            let kind = caps.get(1)?.as_str().to_ascii_lowercase();
            let doc_id = caps.get(2)?.as_str();
            let fmt = match kind.as_str() {
                "spreadsheets" => "xlsx",
                "presentation" => "pptx",
                _ => "docx",
            };
            let prefix: String = doc_id.chars().take(8).collect();
            let direct_url =
                format!("https://docs.google.com/{kind}/d/{doc_id}/export?format={fmt}");
            let suggested_file_name = Some(format!("google_{kind}_{prefix}.{fmt}"));
            return Some(GoogleDriveResolvedUrl {
                direct_url,
                suggested_file_name,
            });
        }

        if host == "drive.google.com" || host == "drive.usercontent.google.com" {
            let mut file_id = String::new();
            if let Some(caps) = drive_path_id_regex().captures(parsed.path()) {
                file_id = caps.get(1)?.as_str().to_string();
            }
            if file_id.is_empty() {
                for (k, v) in parsed.query_pairs() {
                    if (k.eq_ignore_ascii_case("id") || k.eq_ignore_ascii_case("docid"))
                        && is_valid_drive_id(&v)
                    {
                        file_id = v.into_owned();
                        break;
                    }
                }
            }
            if file_id.is_empty()
                && let Some(frag) = parsed.fragment()
            {
                if let Some(caps) = drive_path_id_regex().captures(frag) {
                    file_id = caps.get(1)?.as_str().to_string();
                } else if let Some(caps) = drive_query_id_regex().captures(frag) {
                    file_id = caps.get(1)?.as_str().to_string();
                }
            }
            if !file_id.is_empty() {
                let encoded_id: String =
                    form_urlencoded::byte_serialize(file_id.as_bytes()).collect();
                return Some(GoogleDriveResolvedUrl {
                    direct_url: format!(
                        "https://drive.usercontent.google.com/download?id={encoded_id}&export=download&confirm=t"
                    ),
                    suggested_file_name: None,
                });
            }

            if drive_folder_path_regex().is_match(parsed.path())
                && let Some(idx) = find_ascii_ci(parsed.path(), "/file/")
            {
                let tail = parsed.path()[idx + 6..].trim_matches('/');
                let candidate = tail.split('/').next().unwrap_or("");
                if candidate.len() >= 10 && is_valid_drive_id(candidate) {
                    let encoded_id: String =
                        form_urlencoded::byte_serialize(candidate.as_bytes()).collect();
                    return Some(GoogleDriveResolvedUrl {
                        direct_url: format!(
                            "https://drive.usercontent.google.com/download?id={encoded_id}&export=download&confirm=t"
                        ),
                        suggested_file_name: None,
                    });
                }
            }
        }

        None
    }

    /// Parses a Google Drive HTML virus-scan warning page (`<form id="download-form">` or confirm
    /// link) and returns the validated HTTPS confirmation URL on an official Drive host.
    pub fn try_parse_confirmation_html(html_body: &str, base_url: &Url) -> Option<String> {
        if html_body.is_empty() {
            return None;
        }
        let body = truncate_utf8_at(html_body, MAX_CONFIRM_HTML_BYTES);
        if find_ascii_ci(body, "download-form").is_none()
            && find_ascii_ci(body, "uc-download-link").is_none()
            && find_ascii_ci(body, "confirm=").is_none()
        {
            return None;
        }

        for tag_m in form_tag_regex().find_iter(body) {
            let form_tag = tag_m.as_str();
            let Some(id_caps) = attr_id_regex().captures(form_tag) else {
                continue;
            };
            if !id_caps
                .get(1)?
                .as_str()
                .eq_ignore_ascii_case("download-form")
            {
                continue;
            }
            let Some(action_caps) = attr_action_regex().captures(form_tag) else {
                continue;
            };
            let action = decode_html_entities(action_caps.get(1)?.as_str());

            let mut pairs = Vec::new();
            for input_m in input_tag_regex().find_iter(body).take(64) {
                let tag = input_m.as_str();
                let is_hidden = attr_type_regex()
                    .captures(tag)
                    .and_then(|c| c.get(1))
                    .is_some_and(|m| m.as_str().eq_ignore_ascii_case("hidden"));
                if !is_hidden {
                    continue;
                }
                if let Some(name_caps) = attr_name_regex().captures(tag) {
                    let name = decode_html_entities(name_caps.get(1)?.as_str());
                    let val = attr_value_regex()
                        .captures(tag)
                        .and_then(|c| c.get(1))
                        .map(|m| decode_html_entities(m.as_str()))
                        .unwrap_or_default();
                    pairs.push((name, val));
                }
            }

            if !pairs.is_empty()
                && let Some(resolved) = build_and_validate_drive_url(base_url, &action, &pairs)
            {
                return Some(resolved);
            }
        }

        for href_caps in confirm_href_regex().captures_iter(body).take(16) {
            let raw_href = decode_html_entities(href_caps.get(1)?.as_str());
            if let Some(validated) = validate_allowed_drive_url(base_url, &raw_href) {
                return Some(validated);
            }
        }

        None
    }

    /// Fetches `target_url` via `MhsHttpClient` (SSRF/redirect/NIC-safe, bounded `<= 2 MiB`)
    /// and extracts any Google Drive virus-scan confirmation download URL.
    pub async fn try_resolve_confirmation_page(
        http: &MhsHttpClient,
        target_url: &str,
    ) -> Option<String> {
        let validated = validate_allowed_drive_url(
            &Url::parse("https://drive.google.com/").ok()?,
            target_url.trim(),
        )?;
        let base = Url::parse(&validated).ok()?;
        let resp = http
            .send(HttpRequestSpec::new(Method::GET, &validated))
            .await
            .ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let ct = resp
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        let bytes = read_bounded_bytes(resp, MAX_CONFIRM_HTML_BYTES, "gdrive confirm")
            .await
            .ok()?;
        let html = String::from_utf8_lossy(&bytes);
        if !ct.contains("html") && !html.trim_start().starts_with('<') {
            return None;
        }
        Self::try_parse_confirmation_html(&html, &base)
    }
}

fn build_and_validate_drive_url(
    base_url: &Url,
    action: &str,
    params: &[(String, String)],
) -> Option<String> {
    let mut url = base_url.join(action.trim()).ok()?;
    {
        let mut ser = url.query_pairs_mut();
        for (k, v) in params {
            ser.append_pair(k, v);
        }
    }
    validate_allowed_drive_url(base_url, url.as_str())
}

fn validate_allowed_drive_url(base_url: &Url, candidate: &str) -> Option<String> {
    let resolved = base_url.join(candidate.trim()).ok()?;
    let validated = validate_external_uri(resolved.as_str(), false).ok()?;
    if !validated.scheme().eq_ignore_ascii_case("https") {
        return None;
    }
    if !validated.username().is_empty() || validated.password().is_some() {
        return None;
    }
    let host = validated.host_str()?.to_ascii_lowercase();
    if is_disallowed_hostname(&host) {
        return None;
    }
    if ALLOWED_GDRIVE_HOSTS.contains(&host.as_str()) {
        Some(validated.to_string())
    } else {
        None
    }
}

fn is_valid_drive_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn find_ascii_ci(haystack: &str, needle: &str) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.len() > h.len() {
        return None;
    }
    h.windows(n.len()).position(|w| w.eq_ignore_ascii_case(n))
}

fn truncate_utf8_at(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut idx = max_bytes;
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    &s[..idx]
}

fn decode_html_entities(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ")
}

fn docs_path_regex() -> &'static Regex {
    static RX: OnceLock<Regex> = OnceLock::new();
    RX.get_or_init(|| {
        Regex::new(r"(?i)/(document|spreadsheets|presentation)/d/([a-zA-Z0-9_\-]+)")
            .expect("valid docs regex")
    })
}

fn drive_path_id_regex() -> &'static Regex {
    static RX: OnceLock<Regex> = OnceLock::new();
    RX.get_or_init(|| Regex::new(r"(?i)/file/d/([a-zA-Z0-9_\-]+)").expect("valid drive path regex"))
}

fn drive_folder_path_regex() -> &'static Regex {
    static RX: OnceLock<Regex> = OnceLock::new();
    RX.get_or_init(|| {
        Regex::new(r"(?i)/drive/(?:u/\d+/)?folders/([a-zA-Z0-9_\-]+)").expect("valid folder regex")
    })
}

fn drive_query_id_regex() -> &'static Regex {
    static RX: OnceLock<Regex> = OnceLock::new();
    RX.get_or_init(|| {
        Regex::new(r"(?i)(?:^|[?&])(?:id|docid)=([a-zA-Z0-9_\-]+)")
            .expect("valid drive query regex")
    })
}

fn form_tag_regex() -> &'static Regex {
    static RX: OnceLock<Regex> = OnceLock::new();
    RX.get_or_init(|| Regex::new(r"(?is)<form\b[^>]*>").expect("valid form tag regex"))
}

fn input_tag_regex() -> &'static Regex {
    static RX: OnceLock<Regex> = OnceLock::new();
    RX.get_or_init(|| Regex::new(r"(?is)<input\b[^>]*>").expect("valid input tag regex"))
}

fn attr_id_regex() -> &'static Regex {
    static RX: OnceLock<Regex> = OnceLock::new();
    RX.get_or_init(|| Regex::new(r#"(?i)\bid\s*=\s*["']([^"']+)["']"#).expect("valid id regex"))
}

fn attr_action_regex() -> &'static Regex {
    static RX: OnceLock<Regex> = OnceLock::new();
    RX.get_or_init(|| {
        Regex::new(r#"(?i)\baction\s*=\s*["']([^"']+)["']"#).expect("valid action regex")
    })
}

fn attr_type_regex() -> &'static Regex {
    static RX: OnceLock<Regex> = OnceLock::new();
    RX.get_or_init(|| Regex::new(r#"(?i)\btype\s*=\s*["']([^"']+)["']"#).expect("valid type regex"))
}

fn attr_name_regex() -> &'static Regex {
    static RX: OnceLock<Regex> = OnceLock::new();
    RX.get_or_init(|| Regex::new(r#"(?i)\bname\s*=\s*["']([^"']+)["']"#).expect("valid name regex"))
}

fn attr_value_regex() -> &'static Regex {
    static RX: OnceLock<Regex> = OnceLock::new();
    RX.get_or_init(|| {
        Regex::new(r#"(?i)\bvalue\s*=\s*["']([^"']*)["']"#).expect("valid value regex")
    })
}

fn confirm_href_regex() -> &'static Regex {
    static RX: OnceLock<Regex> = OnceLock::new();
    RX.get_or_init(|| {
        Regex::new(r#"(?i)\bhref\s*=\s*["']([^"']*confirm=[^"']+)["']"#)
            .expect("valid confirm href regex")
    })
}
