use std::sync::{Arc, OnceLock};

use chrono::{Local, NaiveDateTime};
use mhs_core::error::{MhsError, MhsResult};
use mhs_core::format::wildcard_matches;
use mhs_core::models::{AppConfig, RssFeedConfig};
use mhs_core::ssrf::{is_disallowed_hostname, validate_external_uri};
use mhs_net::{HttpRequestSpec, MhsHttpClient, NetworkPolicyManager, extract_filename_from_url};
use quick_xml::Reader;
use quick_xml::events::Event;
use regex::{Regex, RegexBuilder};
use reqwest::Method;
use reqwest::header::{ACCEPT, HeaderValue};

use crate::http_util::read_bounded_bytes;

/// Hard maximum XML feed payload size (`8 MiB`).
pub const MAX_FEED_BYTES: usize = 8 * 1024 * 1024;
const MAX_REGEX_BYTES: usize = 1024 * 1024;
const MAX_TRACKED_HISTORY: usize = 500;

/// Single parsed item/entry from an RSS 1.0/2.0, Atom, or Torznab/Newznab feed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RssEntryItem {
    pub guid_id: String,
    pub title: String,
    pub download_url: String,
    pub published_date: String,
    pub size_bytes: i64,
}

/// Parsed feed title and SSRF-filtered items returned by [`RssFeedManager::parse_feed_xml`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedRssFeed {
    pub feed_title: String,
    pub items: Vec<RssEntryItem>,
}

/// New RSS entry matched by subscription filters & episode dedup, ready to enqueue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchedRssItem {
    pub feed: RssFeedConfig,
    pub entry: RssEntryItem,
}

/// Outcome returned by [`RssFeedManager::poll_due_feeds`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RssPollOutcome {
    pub config_dirty: bool,
    pub matched_enqueues: Vec<MatchedRssItem>,
}

/// XXE-proof RSS/Atom/Torznab feed fetcher, filter engine, and background poller.
pub struct RssFeedManager {
    http: MhsHttpClient,
}

impl RssFeedManager {
    /// Creates an [`RssFeedManager`] sharing `policy` for SSRF/NIC/proxy compliance.
    pub fn new(policy: Arc<NetworkPolicyManager>) -> Self {
        Self {
            http: MhsHttpClient::new(policy),
        }
    }

    /// Fetches and parses an RSS/Atom feed from `feed_url` enforcing `8 MiB` cap and SSRF protection.
    pub async fn fetch_and_parse_feed(&self, feed_url: &str) -> MhsResult<ParsedRssFeed> {
        let trimmed = feed_url.trim();
        if trimmed.is_empty() {
            return Ok(ParsedRssFeed {
                feed_title: "RSS Feed".to_string(),
                items: Vec::new(),
            });
        }
        let mut spec = HttpRequestSpec::new(Method::GET, trimmed);
        spec.headers.insert(
            ACCEPT,
            HeaderValue::from_static(
                "application/rss+xml, application/atom+xml, application/xml, text/xml, */*",
            ),
        );
        let resp = self.http.send(spec).await?;
        let status = resp.status();
        let bytes = read_bounded_bytes(resp, MAX_FEED_BYTES, "RSS feed").await?;
        if !status.is_success() {
            return Err(MhsError::HttpStatus {
                status: status.as_u16(),
                message: format!("RSS endpoint returned HTTP {}", status.as_u16()),
            });
        }
        Self::parse_feed_xml(&bytes)
    }

    /// Parses raw RSS 1.0/2.0, Atom, or Torznab XML bytes with explicit XXE/DOCTYPE/entity rejection.
    pub fn parse_feed_xml(xml_bytes: &[u8]) -> MhsResult<ParsedRssFeed> {
        if xml_bytes.len() > MAX_FEED_BYTES {
            return Err(MhsError::Internal(format!(
                "RSS/Atom feed exceeds {MAX_FEED_BYTES} byte limit"
            )));
        }
        if contains_ascii_ci(xml_bytes, b"<!DOCTYPE") || contains_ascii_ci(xml_bytes, b"<!ENTITY") {
            return Err(MhsError::Internal(
                "XML DOCTYPE/ENTITY declarations are prohibited (XXE protection)".into(),
            ));
        }

        let mut reader = Reader::from_reader(xml_bytes);
        reader.config_mut().trim_text(false);

        let mut feed_title = String::new();
        let mut items: Vec<RssEntryItem> = Vec::new();
        let mut stack: Vec<String> = Vec::new();
        let mut current_text = String::new();
        let mut cur_rss: Option<RssBuilder> = None;
        let mut cur_atom: Option<AtomBuilder> = None;

        loop {
            match reader.read_event() {
                Ok(Event::DocType(_)) => {
                    return Err(MhsError::Internal(
                        "XML DOCTYPE/DTD declarations are prohibited (XXE protection)".into(),
                    ));
                }
                Ok(Event::Start(e)) => {
                    let local = local_tag_lower(e.name().as_ref());
                    current_text.clear();

                    if local == "item" {
                        cur_rss = Some(RssBuilder::default());
                    } else if local == "entry" {
                        cur_atom = Some(AtomBuilder::default());
                    } else if let Some(ref mut item) = cur_rss {
                        handle_rss_attrs(item, &local, &e)?;
                    } else if let Some(ref mut entry) = cur_atom {
                        handle_atom_attrs(entry, &local, &e)?;
                    }
                    stack.push(local);
                }
                Ok(Event::Empty(e)) => {
                    let local = local_tag_lower(e.name().as_ref());
                    if let Some(ref mut item) = cur_rss {
                        handle_rss_attrs(item, &local, &e)?;
                    } else if let Some(ref mut entry) = cur_atom {
                        handle_atom_attrs(entry, &local, &e)?;
                    }
                }
                Ok(Event::Text(t)) => {
                    let unescaped = t.unescape().map_err(|e| {
                        MhsError::Internal(format!(
                            "disallowed or malformed XML text/entity in RSS feed: {e}"
                        ))
                    })?;
                    if current_text.len() < 262_144 {
                        current_text.push_str(&unescaped);
                    }
                }
                Ok(Event::CData(c)) => {
                    let txt = std::str::from_utf8(c.as_ref()).map_err(|e| {
                        MhsError::Internal(format!("invalid UTF-8 in XML CDATA: {e}"))
                    })?;
                    if current_text.len() < 262_144 {
                        current_text.push_str(txt);
                    }
                }
                Ok(Event::End(e)) => {
                    let local = local_tag_lower(e.name().as_ref());
                    let text_val = current_text.trim().to_string();
                    current_text.clear();

                    if local == "item" {
                        if let Some(builder) = cur_rss.take()
                            && let Some(item) = builder.into_entry()
                        {
                            items.push(item);
                        }
                    } else if local == "entry" {
                        if let Some(builder) = cur_atom.take()
                            && let Some(item) = builder.into_entry()
                        {
                            items.push(item);
                        }
                    } else if let Some(ref mut item) = cur_rss {
                        match local.as_str() {
                            "title" if item.title.is_empty() => item.title = text_val,
                            "link" if item.link.is_empty() => item.link = text_val,
                            "guid" if item.guid.is_empty() => item.guid = text_val,
                            "pubdate" | "date" if item.pub_date.is_empty() => {
                                item.pub_date = text_val;
                            }
                            "magneturi"
                                if text_val
                                    .get(..8)
                                    .is_some_and(|p| p.eq_ignore_ascii_case("magnet:?")) =>
                            {
                                item.link = text_val;
                            }
                            _ => {}
                        }
                    } else if let Some(ref mut entry) = cur_atom {
                        match local.as_str() {
                            "title" if entry.title.is_empty() => entry.title = text_val,
                            "id" if entry.id.is_empty() => entry.id = text_val,
                            "updated" => entry.updated = text_val,
                            "published" if entry.updated.is_empty() => entry.updated = text_val,
                            _ => {}
                        }
                    } else if local == "title"
                        && feed_title.is_empty()
                        && !text_val.is_empty()
                        && stack
                            .iter()
                            .rev()
                            .nth(1)
                            .is_some_and(|p| p == "channel" || p == "feed")
                    {
                        feed_title = text_val;
                    }
                    let _ = stack.pop();
                }
                Ok(Event::Eof) => break,
                Ok(_) => {}
                Err(e) => {
                    return Err(MhsError::Internal(format!(
                        "malformed RSS/Atom XML payload: {e}"
                    )));
                }
            }
        }

        if feed_title.is_empty() {
            feed_title = "RSS Feed".to_string();
        }
        Ok(ParsedRssFeed { feed_title, items })
    }

    /// Evaluates wildcard or case-insensitive bounded regex include/exclude subscription rules.
    pub fn matches_filter(
        title: &str,
        url: &str,
        include_pattern: &str,
        exclude_pattern: &str,
    ) -> bool {
        let haystack = format!("{title} {url}").trim().to_string();
        let must = if include_pattern.trim().is_empty() {
            "*"
        } else {
            include_pattern.trim()
        };
        if must != "*" && !wildcard_matches(&haystack, must) {
            match compile_safe_regex(must) {
                Ok(rx) if rx.is_match(&haystack) => {}
                _ => return false,
            }
        }

        let excl = exclude_pattern.trim();
        if !excl.is_empty() {
            if wildcard_matches(&haystack, excl) {
                return false;
            }
            if let Ok(rx) = compile_safe_regex(excl)
                && rx.is_match(&haystack)
            {
                return false;
            }
        }
        true
    }

    /// Polls all due RSS subscriptions in `cfg`, seeds initial backlogs safely, deduplicates by
    /// GUID and normalized `S##E###` episode key, and returns newly matched auto-download items.
    pub async fn poll_due_feeds(&self, cfg: &mut AppConfig) -> RssPollOutcome {
        let mut outcome = RssPollOutcome::default();
        if cfg.rss_feeds.is_empty() {
            return outcome;
        }

        let now = Local::now();
        for sub in &mut cfg.rss_feeds {
            if sub.feed_url.trim().is_empty() {
                continue;
            }
            let interval_mins = i64::from(sub.check_interval_minutes.max(5));
            if !sub.last_checked.trim().is_empty()
                && let Some(last) = parse_local_timestamp(&sub.last_checked)
                && (now.naive_local() - last).num_minutes() < interval_mins
            {
                continue;
            }

            let Ok(parsed) = self.fetch_and_parse_feed(&sub.feed_url).await else {
                continue;
            };

            if (sub.title.trim().is_empty() || sub.title == "RSS Feed")
                && !parsed.feed_title.trim().is_empty()
            {
                sub.title = parsed.feed_title.clone();
            }
            sub.last_checked = now.format("%Y-%m-%d %H:%M:%S").to_string();

            if !sub.initial_backlog_seeded {
                for entry in parsed.items {
                    if !entry.guid_id.is_empty() && !sub.seen_item_guids.contains(&entry.guid_id) {
                        push_bounded(&mut sub.seen_item_guids, entry.guid_id, MAX_TRACKED_HISTORY);
                    }
                }
                sub.initial_backlog_seeded = true;
                outcome.config_dirty = true;
                continue;
            }

            for entry in parsed.items {
                if entry.guid_id.is_empty() || sub.seen_item_guids.contains(&entry.guid_id) {
                    continue;
                }
                push_bounded(
                    &mut sub.seen_item_guids,
                    entry.guid_id.clone(),
                    MAX_TRACKED_HISTORY,
                );
                outcome.config_dirty = true;

                if !sub.auto_download
                    || !Self::matches_filter(
                        &entry.title,
                        &entry.download_url,
                        &sub.filter_pattern,
                        &sub.exclude_pattern,
                    )
                {
                    continue;
                }

                if let Some(ep_key) = extract_episode_identity_key(&entry.title) {
                    if sub.downloaded_episode_keys.contains(&ep_key) {
                        continue;
                    }
                    push_bounded(
                        &mut sub.downloaded_episode_keys,
                        ep_key,
                        MAX_TRACKED_HISTORY,
                    );
                }

                outcome.matched_enqueues.push(MatchedRssItem {
                    feed: sub.clone(),
                    entry,
                });
            }
        }

        outcome
    }
}

/// Extracts canonical normalized episode dedup key (`series:s##e##`) from `S01E02` or `1x02` titles.
pub fn extract_episode_identity_key(title: &str) -> Option<String> {
    if title.trim().is_empty() {
        return None;
    }
    if let Some(caps) = season_episode_rx().captures(title) {
        let m = caps.get(0)?;
        let season: u32 = caps.get(1)?.as_str().parse().ok()?;
        let episode: u32 = caps.get(2)?.as_str().parse().ok()?;
        let prefix = normalize_series_prefix(&title[..m.start()]);
        return Some(format!("{prefix}:s{season:02}e{episode:02}"));
    }
    if let Some(caps) = alt_season_episode_rx().captures(title) {
        let m = caps.get(0)?;
        let season: u32 = caps.get(1)?.as_str().parse().ok()?;
        let episode: u32 = caps.get(2)?.as_str().parse().ok()?;
        let prefix = normalize_series_prefix(&title[..m.start()]);
        return Some(format!("{prefix}:s{season:02}e{episode:02}"));
    }
    None
}

#[derive(Default)]
struct RssBuilder {
    title: String,
    link: String,
    guid: String,
    pub_date: String,
    size_bytes: i64,
}

impl RssBuilder {
    fn into_entry(self) -> Option<RssEntryItem> {
        if !is_allowed_rss_item_url(&self.link) {
            return None;
        }
        let guid_id = if self.guid.trim().is_empty() {
            self.link.clone()
        } else {
            self.guid
        };
        let title = if self.title.trim().is_empty() {
            extract_filename_from_url(&self.link)
        } else {
            self.title
        };
        Some(RssEntryItem {
            guid_id,
            title,
            download_url: self.link,
            published_date: self.pub_date,
            size_bytes: if self.size_bytes > 0 {
                self.size_bytes
            } else {
                -1
            },
        })
    }
}

#[derive(Default)]
struct AtomBuilder {
    title: String,
    id: String,
    href: String,
    updated: String,
    size_bytes: i64,
}

impl AtomBuilder {
    fn into_entry(self) -> Option<RssEntryItem> {
        if !is_allowed_rss_item_url(&self.href) {
            return None;
        }
        let guid_id = if self.id.trim().is_empty() {
            self.href.clone()
        } else {
            self.id
        };
        let title = if self.title.trim().is_empty() {
            extract_filename_from_url(&self.href)
        } else {
            self.title
        };
        Some(RssEntryItem {
            guid_id,
            title,
            download_url: self.href,
            published_date: self.updated,
            size_bytes: if self.size_bytes > 0 {
                self.size_bytes
            } else {
                -1
            },
        })
    }
}

fn handle_rss_attrs(
    item: &mut RssBuilder,
    local: &str,
    ev: &quick_xml::events::BytesStart<'_>,
) -> MhsResult<()> {
    if local == "attr" {
        let mut attr_name = String::new();
        let mut attr_val = String::new();
        for a in ev.attributes().flatten() {
            let k = local_tag_lower(a.key.as_ref());
            let v = a
                .unescape_value()
                .map_err(|e| MhsError::Internal(format!("invalid XML attribute value: {e}")))?
                .into_owned();
            if k == "name" {
                attr_name = v;
            } else if k == "value" {
                attr_val = v;
            }
        }
        if attr_name.eq_ignore_ascii_case("magneturl") && !attr_val.trim().is_empty() {
            item.link = attr_val.trim().to_string();
        } else if attr_name.eq_ignore_ascii_case("size")
            && let Ok(sz) = attr_val.trim().parse::<i64>()
        {
            item.size_bytes = sz;
        }
    } else if local == "enclosure" {
        for a in ev.attributes().flatten() {
            let k = local_tag_lower(a.key.as_ref());
            let v = a
                .unescape_value()
                .map_err(|e| MhsError::Internal(format!("invalid XML attribute value: {e}")))?
                .into_owned();
            if k == "url"
                && !v.trim().is_empty()
                && !item
                    .link
                    .get(..8)
                    .is_some_and(|p| p.eq_ignore_ascii_case("magnet:?"))
            {
                item.link = v.trim().to_string();
            } else if k == "length"
                && item.size_bytes <= 0
                && let Ok(sz) = v.trim().parse::<i64>()
            {
                item.size_bytes = sz;
            }
        }
    }
    Ok(())
}

fn handle_atom_attrs(
    entry: &mut AtomBuilder,
    local: &str,
    ev: &quick_xml::events::BytesStart<'_>,
) -> MhsResult<()> {
    if local != "link" {
        return Ok(());
    }
    let mut href = String::new();
    let mut rel = String::new();
    let mut length: i64 = -1;
    for a in ev.attributes().flatten() {
        let k = local_tag_lower(a.key.as_ref());
        let v = a
            .unescape_value()
            .map_err(|e| MhsError::Internal(format!("invalid XML attribute value: {e}")))?
            .into_owned();
        if k == "href" {
            href = v.trim().to_string();
        } else if k == "rel" {
            rel = v.trim().to_string();
        } else if k == "length"
            && let Ok(sz) = v.trim().parse::<i64>()
        {
            length = sz;
        }
    }
    if !href.is_empty() && (entry.href.is_empty() || rel.eq_ignore_ascii_case("enclosure")) {
        entry.href = href;
        if length > 0 {
            entry.size_bytes = length;
        }
    }
    Ok(())
}

fn local_tag_lower(raw_name: &[u8]) -> String {
    let local = match raw_name.iter().rposition(|&b| b == b':') {
        Some(pos) => &raw_name[pos + 1..],
        None => raw_name,
    };
    String::from_utf8_lossy(local).to_ascii_lowercase()
}

fn is_allowed_rss_item_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed
        .get(..8)
        .is_some_and(|p| p.eq_ignore_ascii_case("magnet:?"))
    {
        return trimmed
            .as_bytes()
            .windows(12)
            .any(|w| w.eq_ignore_ascii_case(b"xt=urn:btih:"));
    }
    let Ok(parsed) = validate_external_uri(trimmed, false) else {
        return false;
    };
    if !matches!(
        parsed.scheme().to_ascii_lowercase().as_str(),
        "http" | "https" | "ftp" | "ftps"
    ) {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    !is_disallowed_hostname(host)
}

fn contains_ascii_ci(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || needle.len() > haystack.len() {
        return false;
    }
    haystack
        .windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle))
}

fn normalize_series_prefix(raw: &str) -> String {
    series_prefix_rx()
        .replace_all(raw, "_")
        .trim_matches('_')
        .to_ascii_lowercase()
}

fn compile_safe_regex(pattern: &str) -> Result<Regex, regex::Error> {
    RegexBuilder::new(pattern)
        .case_insensitive(true)
        .size_limit(MAX_REGEX_BYTES)
        .build()
}

fn parse_local_timestamp(raw: &str) -> Option<NaiveDateTime> {
    let s = raw.trim();
    NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S")
        .ok()
        .or_else(|| {
            chrono::DateTime::parse_from_rfc3339(s)
                .ok()
                .map(|dt| dt.with_timezone(&Local).naive_local())
        })
}

fn push_bounded(vec: &mut Vec<String>, val: String, cap: usize) {
    vec.push(val);
    while vec.len() > cap {
        vec.remove(0);
    }
}

fn season_episode_rx() -> &'static Regex {
    static RX: OnceLock<Regex> = OnceLock::new();
    RX.get_or_init(|| Regex::new(r"(?i)\bS([0-9]{1,2})E([0-9]{1,3})\b").expect("S##E## regex"))
}

fn alt_season_episode_rx() -> &'static Regex {
    static RX: OnceLock<Regex> = OnceLock::new();
    RX.get_or_init(|| Regex::new(r"(?i)\b([0-9]{1,2})x([0-9]{2,3})\b").expect("#x## regex"))
}

fn series_prefix_rx() -> &'static Regex {
    static RX: OnceLock<Regex> = OnceLock::new();
    RX.get_or_init(|| Regex::new(r"[^a-zA-Z0-9]+").expect("series prefix regex"))
}
