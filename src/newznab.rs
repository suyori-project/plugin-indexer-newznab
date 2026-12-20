use std::collections::HashMap;

use roxmltree::Node;
use suyori_contracts::buffa::{EnumValue, MessageField};
use suyori_contracts::buffa_types::google::protobuf::Timestamp;
use suyori_contracts::connectrpc::ConnectError;
use suyori_contracts::suyori::plugin::v1::{ReleaseCandidate, ReleaseProtocol};
use time::OffsetDateTime;
use time::format_description::well_known::{Rfc2822, Rfc3339};
use url::Url;

use crate::{
    release::{get_by_id, guid, payload_url},
    request::document,
};

pub(super) struct Page {
    pub(super) candidates: Vec<ReleaseCandidate>,
    pub(super) count: u32,
    pub(super) total: Option<u32>,
    pub(super) offset: Option<u32>,
}

pub(super) fn parse_search_xml(
    xml: &str,
    base: &Url,
    fallback: &str,
    key: &str,
) -> Result<Page, ConnectError> {
    let doc = document(xml)?;
    let root = doc.root_element();
    if !root.has_tag_name("rss") {
        return Err(ConnectError::unavailable("expected RSS response"));
    }
    let channel = root
        .children()
        .find(|n| n.has_tag_name("channel"))
        .ok_or_else(|| ConnectError::unavailable("missing RSS channel"))?;
    let name = child_text(channel, "title")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| fallback.to_owned());
    let metadata = channel.children().find(|n| n.has_tag_name("response"));
    let number = |attr| {
        metadata
            .and_then(|n| n.attribute(attr))
            .and_then(|s| s.parse().ok())
    };
    let mut page = Page {
        candidates: vec![],
        count: 0,
        total: number("total"),
        offset: number("offset"),
    };
    for item in channel.children().filter(|n| n.has_tag_name("item")) {
        page.count += 1;
        if let Some(release) = parse_item_node(item, base, &name, key) {
            page.candidates.push(release);
        }
    }
    Ok(page)
}

fn parse_item_node(
    item: Node<'_, '_>,
    endpoint: &Url,
    indexer_name: &str,
    key: &str,
) -> Option<ReleaseCandidate> {
    let title = child_text(item, "title").unwrap_or_default();
    let rss_guid = child_text(item, "guid").and_then(|s| guid(endpoint, &s));
    let size_elem = child_text(item, "size").and_then(|s| s.parse::<u64>().ok());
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
        if name.is_empty()
            || val.is_empty()
            || (!name.eq_ignore_ascii_case("guid") && val.contains(['?', '&', '=']))
        {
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
                attr_guid = guid(endpoint, val);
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
            other @ ("imdbid" | "tmdbid" | "tvdbid" | "anidb" | "year" | "season" | "episode"
            | "genre" | "resolution" | "source" | "codec" | "group" | "completion"
            | "comments" | "nfo" | "usenetage") => {
                attributes.insert(format!("newznab.{other}"), val.to_owned());
            }
            _ => {}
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

    let payload_uri = [enclosure_url.as_deref(), link.as_deref()]
        .into_iter()
        .flatten()
        .find_map(|s| payload_url(endpoint, endpoint, s).ok())
        .or_else(|| guid.as_deref().map(|id| get_by_id(endpoint, id)))?
        .to_string();
    if title.is_empty() {
        return None;
    }

    let size_bytes = attr_size.or(size_elem).or(enclosure_len).unwrap_or(0);
    let published_at = pub_date
        .as_deref()
        .and_then(parse_rss_timestamp)
        .or_else(|| usenet_date.as_deref().and_then(parse_rss_timestamp))
        .map(MessageField::some)
        .unwrap_or_else(MessageField::none);

    let candidate_id = guid.unwrap_or_else(|| format!("newznab:{title}"));
    if [&candidate_id, &title, &payload_uri]
        .into_iter()
        .chain(languages.iter())
        .chain(attributes.values())
        .map(String::as_str)
        .chain([indexer_name])
        .any(|s| s.contains(key) || s.to_ascii_lowercase().contains("apikey="))
    {
        return None;
    }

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_newznab_rss_items_and_attrs() {
        let endpoint = Url::parse("http://indexer.example.invalid/api").expect("url");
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

        let items = parse_search_xml(xml, &endpoint, "fallback", "redacted")
            .expect("parse XML")
            .candidates;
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

    #[test]
    fn reads_captured_proxy_response_without_exposing_credentials() {
        let base = Url::parse("http://prowlarr.example.invalid:9696/2/api").expect("base");
        let page = parse_search_xml(
            include_str!("../tests/fixtures/newznab-tvsearch.xml"),
            &base,
            "fallback",
            "REDACTED",
        )
        .expect("captured XML");
        let item = &page.candidates[0];
        assert_eq!(item.grabs, Some(9));
        assert_eq!(item.size_bytes, 1073741824);
        assert_eq!(item.attributes["newznab.categories"], "5040,105040");
        assert_eq!(item.attributes["newznab.guid"], "release-1");
        assert!(item.payload_uri.contains("/2/download?link=opaque&file="));
        assert!(!format!("{item:?}").contains("REDACTED"));
    }

    #[test]
    fn details_guid_is_never_used_as_a_download_id_verbatim() {
        let base = Url::parse("https://example.invalid/api").expect("base");
        for guid in [
            "https://example.invalid/details/a-1?apikey=redacted",
            "/rss/viewnzb/a-1",
            "a-1",
            "/api?t=details&amp;id=a-1",
        ] {
            let xml = format!(
                r#"<rss><channel><item><title>Example</title><guid>{guid}</guid>
                <attr name="apikey" value="redacted"/></item></channel></rss>"#
            );
            let page = parse_search_xml(&xml, &base, "fallback", "redacted").expect("guid");
            let item = &page.candidates[0];
            assert_eq!(item.candidate_id, "a-1");
            assert_eq!(item.payload_uri, "https://example.invalid/api?t=get&id=a-1");
            assert!(!format!("{item:?}").contains("redacted"));
        }
        let xml = "<rss><channel><item><title>Example</title><guid>https://outside.invalid/details/a-1</guid></item></channel></rss>";
        assert!(
            parse_search_xml(xml, &base, "fallback", "redacted")
                .expect("guid")
                .candidates
                .is_empty()
        );
    }
}
