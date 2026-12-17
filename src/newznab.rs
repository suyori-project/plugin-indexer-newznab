use std::collections::HashMap;

use roxmltree::{Document, Node};
use suyori_contracts::buffa::{EnumValue, MessageField};
use suyori_contracts::buffa_types::google::protobuf::Timestamp;
use suyori_contracts::connectrpc::ConnectError;
use suyori_contracts::suyori::common::v1::{CanonicalRef, EpisodeRef, MediaDomain};
use suyori_contracts::suyori::plugin::v1::{ReleaseCandidate, ReleaseProtocol};
use time::OffsetDateTime;
use time::format_description::well_known::{Rfc2822, Rfc3339};
use url::Url;

/// Maximum number of same-origin redirects followed during `.nzb` payload download.
pub(crate) const MAX_REDIRECT_HOPS: usize = 3;

/// Supported ID-first external identifiers for Newznab queries.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct NewznabExternalIds {
    pub anidb: Option<String>,
    pub tvdb: Option<String>,
    pub tmdb: Option<String>,
    pub imdb: Option<String>,
}

impl NewznabExternalIds {
    /// Extract highest-confidence supported IDs from `CanonicalRef.external_ids`.
    pub(crate) fn from_canonical_ref(media: &CanonicalRef) -> Self {
        let mut anidb: Option<(f32, String)> = None;
        let mut tvdb: Option<(f32, String)> = None;
        let mut tmdb: Option<(f32, String)> = None;
        let mut imdb: Option<(f32, String)> = None;

        for ext in &media.external_ids {
            let provider = ext.provider.trim().to_ascii_lowercase();
            let raw = ext.value.trim();
            if raw.is_empty() || raw.chars().any(|c| c.is_control() || c.is_whitespace()) {
                continue;
            }
            match provider.as_str() {
                "anidb" | "anidbid" | "anidb_id" => {
                    if let Some(norm) = normalize_numeric_id(raw) {
                        replace_if_higher_confidence(&mut anidb, ext.confidence, norm);
                    }
                }
                "tvdb" | "tvdbid" | "tvdb_id" => {
                    if let Some(norm) = normalize_numeric_id(raw) {
                        replace_if_higher_confidence(&mut tvdb, ext.confidence, norm);
                    }
                }
                "tmdb" | "tmdbid" | "tmdb_id" => {
                    if let Some(norm) = normalize_numeric_id(raw) {
                        replace_if_higher_confidence(&mut tmdb, ext.confidence, norm);
                    }
                }
                "imdb" | "imdbid" | "imdb_id" => {
                    if let Some(norm) = normalize_imdb_digits(raw) {
                        replace_if_higher_confidence(&mut imdb, ext.confidence, norm);
                    }
                }
                _ => {}
            }
        }

        Self {
            anidb: anidb.map(|(_, v)| v),
            tvdb: tvdb.map(|(_, v)| v),
            tmdb: tmdb.map(|(_, v)| v),
            imdb: imdb.map(|(_, v)| v),
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.anidb.is_none() && self.tvdb.is_none() && self.tmdb.is_none() && self.imdb.is_none()
    }
}

fn replace_if_higher_confidence(slot: &mut Option<(f32, String)>, confidence: f32, value: String) {
    let replace = match slot {
        None => true,
        Some((existing, _)) => confidence > *existing,
    };
    if replace {
        *slot = Some((confidence, value));
    }
}

fn normalize_numeric_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(trimmed.to_owned())
}

fn normalize_imdb_digits(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let digits = trimmed
        .strip_prefix("tt")
        .or_else(|| trimmed.strip_prefix("TT"))
        .unwrap_or(trimmed);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(digits.to_owned())
}

/// Validate and normalize a Newznab XML endpoint URL.
pub(crate) fn normalize_endpoint_url(raw: &str) -> Result<Url, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("endpoint must not be empty".into());
    }
    let mut parsed = Url::parse(trimmed).map_err(|err| format!("invalid endpoint URL: {err}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(format!(
            "endpoint scheme `{}` is not supported (expected http or https)",
            parsed.scheme()
        ));
    }
    if parsed.host_str().is_none() {
        return Err("endpoint URL must include a host".into());
    }
    parsed.set_fragment(None);
    Ok(parsed)
}

/// Format an `egress_hosts_hint` entry (`host` or `host:port`) from a parsed endpoint URL.
pub(crate) fn egress_host_hint(url: &Url) -> Option<String> {
    let host = url.host_str()?;
    match url.port() {
        Some(port) => Some(format!("{host}:{port}")),
        None => Some(host.to_owned()),
    }
}

/// Extract optional `(season, episode)` filters from an `EpisodeRef`.
pub(crate) fn extract_episode_filter(episode: Option<&EpisodeRef>) -> (Option<u32>, Option<u32>) {
    let Some(ep) = episode else {
        return (None, None);
    };
    let ep_num = if ep.episode_number > 0 {
        Some(ep.episode_number)
    } else {
        ep.absolute_number.filter(|&n| n > 0)
    };
    (ep.season_number, ep_num)
}

/// Select the Newznab `t=` query function for a canonical domain and ID set.
pub(crate) fn search_mode_for_domain(
    domain: MediaDomain,
    ids: &NewznabExternalIds,
    has_episode: bool,
) -> &'static str {
    match domain {
        MediaDomain::MEDIA_DOMAIN_MOVIE => "movie",
        MediaDomain::MEDIA_DOMAIN_SHOW => "tvsearch",
        MediaDomain::MEDIA_DOMAIN_ANIME => {
            if has_episode || ids.anidb.is_some() || ids.tvdb.is_some() {
                "tvsearch"
            } else {
                "search"
            }
        }
        MediaDomain::MEDIA_DOMAIN_UNSPECIFIED => "search",
    }
}

/// Build the Newznab `?t=caps&apikey=...` health/capabilities URL.
pub(crate) fn build_caps_url(endpoint: &Url, api_key: &str) -> Url {
    let mut url = endpoint.clone();
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("t", "caps");
        pairs.append_pair("apikey", api_key);
    }
    url
}

/// Build a strictly ID-first Newznab search URL (`?t=tvsearch|movie|search&apikey=...`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_search_url(
    endpoint: &Url,
    api_key: &str,
    mode: &str,
    ids: &NewznabExternalIds,
    season: Option<u32>,
    episode: Option<u32>,
    categories: &[u32],
    limit: u32,
) -> Url {
    let mut url = endpoint.clone();
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("t", mode);
        pairs.append_pair("apikey", api_key);
        pairs.append_pair("extended", "1");
        if let Some(anidb) = &ids.anidb {
            pairs.append_pair("anidb", anidb);
        }
        if let Some(tvdb) = &ids.tvdb {
            pairs.append_pair("tvdbid", tvdb);
        }
        if let Some(tmdb) = &ids.tmdb {
            pairs.append_pair("tmdbid", tmdb);
        }
        if let Some(imdb) = &ids.imdb {
            pairs.append_pair("imdbid", imdb);
        }
        if let Some(s) = season {
            pairs.append_pair("season", &s.to_string());
        }
        if let Some(ep) = episode {
            pairs.append_pair("ep", &ep.to_string());
        }
        if !categories.is_empty() {
            let joined: Vec<String> = categories.iter().map(u32::to_string).collect();
            pairs.append_pair("cat", &joined.join(","));
        }
        if limit > 0 {
            pairs.append_pair("limit", &limit.to_string());
        }
    }
    url
}

/// Structured error returned inside a Newznab XML `<error code="..." description="..."/>` body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NewznabApiError {
    pub code: String,
    pub description: String,
}

impl NewznabApiError {
    pub(crate) fn is_auth_error(&self) -> bool {
        matches!(self.code.trim(), "100" | "101" | "102" | "103" | "104")
    }

    pub(crate) fn to_connect_error(&self) -> ConnectError {
        let code_num: u32 = self.code.trim().parse().unwrap_or(0);
        let msg = format!(
            "Newznab indexer error {}: {}",
            self.code.trim(),
            self.description.trim()
        );
        match code_num {
            100..=199 => ConnectError::unauthenticated(msg),
            200..=299 => ConnectError::invalid_argument(msg),
            300..=399 => ConnectError::not_found(msg),
            400..=499 => ConnectError::resource_exhausted(msg),
            _ => ConnectError::unavailable(msg),
        }
    }
}

/// Errors encountered while parsing Newznab XML responses.
#[derive(Debug)]
pub(crate) enum XmlParseError {
    Api(NewznabApiError),
    Malformed(String),
}

/// Summary parsed from a Newznab `?t=caps` XML response.
#[derive(Debug, Default)]
pub(crate) struct CapsSummary {
    pub server_title: Option<String>,
}

/// Parse a Newznab `?t=caps` XML response.
pub(crate) fn parse_caps_xml(xml: &str) -> Result<CapsSummary, XmlParseError> {
    let doc = Document::parse(xml).map_err(|err| XmlParseError::Malformed(err.to_string()))?;
    let root = doc.root_element();
    if let Some(api_err) = parse_error_element(root) {
        return Err(XmlParseError::Api(api_err));
    }
    if root.tag_name().name() != "caps" {
        return Err(XmlParseError::Malformed(format!(
            "unexpected root XML element `<{}>` (expected `<caps>`)",
            root.tag_name().name()
        )));
    }
    let server_title = root
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "server")
        .and_then(|n| n.attribute("title"))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    Ok(CapsSummary { server_title })
}

/// Parse a Newznab RSS 2.0 XML response containing `<item>` and `<newznab:attr>` elements.
pub(crate) fn parse_search_xml(
    xml: &str,
    endpoint: &Url,
    fallback_indexer_name: &str,
) -> Result<Vec<ReleaseCandidate>, XmlParseError> {
    let doc = Document::parse(xml).map_err(|err| XmlParseError::Malformed(err.to_string()))?;
    let root = doc.root_element();
    if let Some(api_err) = parse_error_element(root) {
        return Err(XmlParseError::Api(api_err));
    }

    let channel = root
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "channel")
        .ok_or_else(|| XmlParseError::Malformed("RSS feed missing `<channel>` element".into()))?;

    let channel_title = child_text(channel, "title")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| fallback_indexer_name.to_owned());

    let mut candidates = Vec::new();
    for (idx, item) in channel
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "item")
        .enumerate()
    {
        if let Some(cand) = parse_item_node(item, endpoint, &channel_title, idx) {
            candidates.push(cand);
        }
    }

    Ok(candidates)
}

/// Detect whether raw bytes represent a Newznab `<error .../>` XML document.
pub(crate) fn detect_xml_error_payload(bytes: &[u8]) -> Option<NewznabApiError> {
    let trimmed = trim_ascii_start(bytes);
    if !trimmed.starts_with(b"<?xml") && !trimmed.starts_with(b"<error") {
        return None;
    }
    let text = std::str::from_utf8(bytes).ok()?;
    let doc = Document::parse(text).ok()?;
    parse_error_element(doc.root_element())
}

fn parse_error_element(root: Node<'_, '_>) -> Option<NewznabApiError> {
    if root.tag_name().name() != "error" {
        return None;
    }
    let code = root.attribute("code").unwrap_or("900").trim().to_owned();
    let description = root
        .attribute("description")
        .or_else(|| root.text())
        .unwrap_or("unknown Newznab error")
        .trim()
        .to_owned();
    Some(NewznabApiError { code, description })
}

fn parse_item_node(
    item: Node<'_, '_>,
    endpoint: &Url,
    indexer_name: &str,
    index: usize,
) -> Option<ReleaseCandidate> {
    let title = child_text(item, "title").unwrap_or_default();
    let rss_guid = child_text(item, "guid").filter(|s| !s.is_empty());
    let link = child_text(item, "link").filter(|s| !s.is_empty());
    let pub_date = child_text(item, "pubDate").filter(|s| !s.is_empty());

    let enclosure = item
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "enclosure");
    let enclosure_url = enclosure
        .and_then(|n| n.attribute("url"))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let enclosure_len = enclosure
        .and_then(|n| n.attribute("length"))
        .and_then(|s| s.trim().parse::<u64>().ok());

    let mut attr_size: Option<u64> = None;
    let mut grabs: Option<u32> = None;
    let mut attr_guid: Option<String> = None;
    let mut usenet_date: Option<String> = None;
    let mut categories: Vec<String> = Vec::new();
    let mut languages: Vec<String> = Vec::new();
    let mut attributes: HashMap<String, String> = HashMap::new();

    for child in item.children().filter(|n| n.is_element()) {
        if child.tag_name().name() != "attr" {
            continue;
        }
        let Some(name) = child.attribute("name").map(str::trim) else {
            continue;
        };
        let Some(val) = child.attribute("value").map(str::trim) else {
            continue;
        };
        if name.is_empty() || val.is_empty() {
            continue;
        }

        match name.to_ascii_lowercase().as_str() {
            "size" => {
                attr_size = val.parse::<u64>().ok();
            }
            "grabs" => {
                grabs = val.parse::<u32>().ok();
            }
            "files" => {
                attributes.insert("newznab.files".to_owned(), val.to_owned());
            }
            "guid" => {
                attr_guid = Some(val.to_owned());
                attributes.insert("newznab.guid".to_owned(), val.to_owned());
            }
            "category" => {
                if !categories.iter().any(|c| c == val) {
                    categories.push(val.to_owned());
                }
            }
            "usenetdate" => {
                usenet_date = Some(val.to_owned());
                attributes.insert("newznab.usenetdate".to_owned(), val.to_owned());
            }
            "language" | "subs" => {
                for lang in val
                    .split([',', '/', ';'])
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if !languages.iter().any(|l| l.eq_ignore_ascii_case(lang)) {
                        languages.push(lang.to_owned());
                    }
                }
            }
            other => {
                attributes.insert(format!("newznab.{other}"), val.to_owned());
            }
        }
    }

    let guid = attr_guid.or(rss_guid);
    if let Some(g) = &guid {
        attributes
            .entry("newznab.guid".to_owned())
            .or_insert_with(|| g.clone());
    }
    if !categories.is_empty() {
        attributes.insert("newznab.categories".to_owned(), categories.join(","));
    }

    let payload_uri = enclosure_url.or(link).or_else(|| {
        guid.as_deref().map(|g| {
            let mut url = endpoint.clone();
            url.query_pairs_mut()
                .append_pair("t", "get")
                .append_pair("id", g);
            url.to_string()
        })
    })?;

    if title.is_empty() {
        return None;
    }

    let size_bytes = attr_size.or(enclosure_len).unwrap_or(0);
    let published_at = pub_date
        .as_deref()
        .and_then(parse_rss_timestamp)
        .or_else(|| usenet_date.as_deref().and_then(parse_rss_timestamp))
        .map(MessageField::some)
        .unwrap_or_else(MessageField::none);

    let candidate_id = guid.unwrap_or_else(|| format!("newznab:{index}"));

    Some(ReleaseCandidate {
        candidate_id,
        title,
        protocol: EnumValue::from(ReleaseProtocol::RELEASE_PROTOCOL_USENET_NZB),
        indexer_name: indexer_name.to_owned(),
        size_bytes,
        published_at,
        info_hash: String::new(),
        payload_uri,
        seeders: None,
        leechers: None,
        grabs,
        languages,
        attributes: attributes.into_iter().collect(),
        ..Default::default()
    })
}

fn child_text(node: Node<'_, '_>, tag: &str) -> Option<String> {
    node.children()
        .find(|n| n.is_element() && n.tag_name().name() == tag)
        .and_then(|n| n.text())
        .map(str::trim)
        .map(str::to_owned)
}

/// Parse RSS 2.0 `<pubDate>` (RFC 2822, with RFC 3339 fallback) into a Protobuf `Timestamp`.
pub(crate) fn parse_rss_timestamp(raw: &str) -> Option<Timestamp> {
    let trimmed = raw.trim();
    let normalized = if let Some(prefix) = trimmed.strip_suffix(" UTC") {
        format!("{prefix} +0000")
    } else {
        trimmed.to_owned()
    };
    let dt = OffsetDateTime::parse(&normalized, &Rfc2822)
        .or_else(|_| OffsetDateTime::parse(trimmed, &Rfc3339))
        .ok()?;
    Some(Timestamp {
        seconds: dt.unix_timestamp(),
        nanos: i32::try_from(dt.nanosecond()).unwrap_or(0),
        ..Default::default()
    })
}

/// Validate that a payload URL is HTTP/HTTPS and strictly same-origin with `endpoint`.
pub(crate) fn validate_same_origin_url(endpoint: &Url, raw_uri: &str) -> Result<Url, ConnectError> {
    let trimmed = raw_uri.trim();
    if trimmed.is_empty() {
        return Err(ConnectError::invalid_argument(
            "payload_uri must not be empty",
        ));
    }

    let resolved = if trimmed.starts_with('/') {
        endpoint
            .join(trimmed)
            .map_err(|_| ConnectError::invalid_argument("invalid relative payload_uri"))?
    } else {
        Url::parse(trimmed)
            .map_err(|_| ConnectError::invalid_argument("invalid payload_uri URL"))?
    };

    if !matches!(resolved.scheme(), "http" | "https") {
        return Err(ConnectError::invalid_argument(format!(
            "unsupported payload_uri scheme `{}`",
            resolved.scheme()
        )));
    }
    if !is_same_origin(endpoint, &resolved) {
        return Err(ConnectError::permission_denied(
            "payload_uri origin does not match configured Newznab endpoint",
        ));
    }

    Ok(resolved)
}

/// Check whether two URLs share identical scheme, host, and effective port.
pub(crate) fn is_same_origin(expected: &Url, candidate: &Url) -> bool {
    expected.scheme() == candidate.scheme()
        && expected.host() == candidate.host()
        && expected.port_or_known_default() == candidate.port_or_known_default()
}

/// Append `apikey` query parameter to a download URL if not already present.
pub(crate) fn attach_apikey_query_if_missing(url: &Url, api_key: &str) -> Url {
    let has_apikey = url
        .query_pairs()
        .any(|(k, _)| k.eq_ignore_ascii_case("apikey"));
    if has_apikey {
        return url.clone();
    }
    let mut updated = url.clone();
    updated.query_pairs_mut().append_pair("apikey", api_key);
    updated
}

/// Determine canonical content type and safe filename for a downloaded `.nzb` XML payload.
pub(crate) fn detect_nzb_metadata(
    content_type_header: Option<&str>,
    content_disposition: Option<&str>,
    final_url: &Url,
    candidate_id: &str,
) -> (String, String) {
    let content_type = content_type_header
        .and_then(|raw| raw.split(';').next())
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "application/octet-stream")
        .map(str::to_ascii_lowercase)
        .map(|ct| {
            if ct == "application/xml" || ct == "text/xml" {
                "application/x-nzb".to_owned()
            } else {
                ct
            }
        })
        .unwrap_or_else(|| "application/x-nzb".to_owned());

    let filename = content_disposition
        .and_then(parse_content_disposition_filename)
        .or_else(|| {
            final_url
                .path_segments()
                .and_then(|mut segs| segs.next_back())
                .map(sanitize_filename)
                .filter(|s| s.ends_with(".nzb"))
        })
        .unwrap_or_else(|| {
            let base = sanitize_filename(candidate_id);
            let stem = if base.is_empty() { "release" } else { &base };
            if stem.ends_with(".nzb") {
                stem.to_owned()
            } else {
                format!("{stem}.nzb")
            }
        });

    (content_type, filename)
}

fn trim_ascii_start(bytes: &[u8]) -> &[u8] {
    let idx = bytes
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(bytes.len());
    &bytes[idx..]
}

fn parse_content_disposition_filename(header: &str) -> Option<String> {
    for part in header.split(';').skip(1) {
        let trimmed = part.trim();
        if trimmed.to_ascii_lowercase().starts_with("filename=") {
            let value = trimmed
                .get(9..)
                .unwrap_or_default()
                .trim()
                .trim_matches('"');
            let clean = sanitize_filename(value);
            if !clean.is_empty() {
                return Some(clean);
            }
        }
    }
    None
}

fn sanitize_filename(raw: &str) -> String {
    let last_segment = raw.rsplit(['/', '\\']).next().unwrap_or_default().trim();
    last_segment
        .chars()
        .filter(|c| !c.is_control() && *c != '/' && *c != '\\' && *c != '\0')
        .take(180)
        .collect()
}

/// Format a `reqwest::Error` with URL and query parameters stripped to avoid secret leakage.
pub(crate) fn format_http_error(err: reqwest::Error) -> String {
    err.without_url().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_newznab_rss_items_and_attrs() {
        let endpoint = normalize_endpoint_url("http://indexer.example.invalid/api").expect("url");
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:newznab="http://www.newznab.com/DTD/2010/feeds/attributes/">
  <channel>
    <title>Generic Newznab</title>
    <item>
      <title>Example.Movie.2024.2160p.BluRay.x265-GRP</title>
      <guid>https://indexer.example.invalid/details/nzb-guid-1</guid>
      <pubDate>Fri, 14 Feb 2025 18:30:00 +0000</pubDate>
      <enclosure url="http://indexer.example.invalid/api?t=get&amp;id=nzb-guid-1" length="1024" type="application/x-nzb" />
      <newznab:attr name="size" value="24500000000" />
      <newznab:attr name="grabs" value="88" />
      <newznab:attr name="files" value="42" />
      <newznab:attr name="guid" value="nzb-guid-1" />
      <newznab:attr name="category" value="2000" />
      <newznab:attr name="category" value="2045" />
    </item>
  </channel>
</rss>"#;

        let items = parse_search_xml(xml, &endpoint, "fallback").expect("parse XML");
        assert_eq!(items.len(), 1);
        let item = &items[0];
        assert_eq!(item.candidate_id, "nzb-guid-1");
        assert_eq!(
            item.protocol,
            EnumValue::from(ReleaseProtocol::RELEASE_PROTOCOL_USENET_NZB)
        );
        assert_eq!(item.indexer_name, "Generic Newznab");
        assert_eq!(item.size_bytes, 24_500_000_000);
        assert_eq!(item.grabs, Some(88));
        assert_eq!(
            item.attributes.get("newznab.files").map(String::as_str),
            Some("42")
        );
        assert_eq!(
            item.attributes
                .get("newznab.categories")
                .map(String::as_str),
            Some("2000,2045")
        );
        assert!(item.published_at.is_set());
    }
}
