//! Normalize release identifiers without propagating RSS credentials to clients.

use crate::request::same_origin;
use suyori_contracts::connectrpc::ConnectError;
use url::Url;

fn identifier(raw: &str) -> Option<String> {
    (!raw.is_empty()
        && raw.len() <= 256
        && raw.bytes().any(|b| b.is_ascii_alphanumeric())
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')))
    .then(|| raw.to_owned())
}

fn endpoint_uri(base: &Url, raw: &str) -> Result<Url, ConnectError> {
    let raw = raw.trim();
    if raw.is_empty() || raw.chars().any(char::is_control) {
        return Err(ConnectError::invalid_argument("invalid release URL"));
    }
    let url = base
        .join(raw)
        .map_err(|_| ConnectError::invalid_argument("invalid release URL"))?;
    same_origin(base, &url)?;
    Ok(url)
}

// Legacy feeds can carry RSS credentials after the ID in the path itself.
fn permalink(url: &Url) -> Option<String> {
    let mut segments = url.path().trim_end_matches('/').rsplit('/');
    let id = segments.next()?.split('&').next()?;
    let route = segments.next()?.to_ascii_lowercase();
    if route == "details"
        || (matches!(route.as_str(), "viewnzb" | "nzb")
            && segments
                .next()
                .is_some_and(|p| p.eq_ignore_ascii_case("rss")))
    {
        identifier(id)
    } else {
        None
    }
}

fn query_id(url: &Url) -> Option<String> {
    let mut ids = url
        .query_pairs()
        .filter(|(k, _)| k.eq_ignore_ascii_case("id") || k.eq_ignore_ascii_case("guid"));
    let (_, id) = ids.next()?;
    if ids.next().is_some() {
        return None;
    }
    identifier(&id)
}

pub(super) fn guid(base: &Url, raw: &str) -> Option<String> {
    if let Some(id) = identifier(raw) {
        return Some(id);
    }
    let url = endpoint_uri(base, raw).ok()?;
    permalink(&url).or_else(|| {
        if url.path() == base.path() || url.path().trim_end_matches('/').ends_with("/details") {
            query_id(&url)
        } else {
            None
        }
    })
}

pub(super) fn get_by_id(endpoint: &Url, id: &str) -> Url {
    let mut url = endpoint.clone();
    url.query_pairs_mut()
        .append_pair("t", "get")
        .append_pair("id", id);
    url
}

fn secret_name(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().replace(['_', '-'], "").as_str(),
        "apikey"
            | "passkey"
            | "token"
            | "auth"
            | "key"
            | "accesstoken"
            | "authorization"
            | "password"
            | "i"
            | "r"
            | "signature"
            | "sig"
    )
}

pub(super) fn payload_url(endpoint: &Url, base: &Url, raw: &str) -> Result<Url, ConnectError> {
    let mut url = endpoint_uri(base, raw)?;
    same_origin(endpoint, &url)?;
    if let Some(id) = permalink(&url) {
        return Ok(get_by_id(endpoint, &id));
    }
    if url.path().contains(['&', '=']) {
        return Err(ConnectError::invalid_argument("invalid download path"));
    }
    let fields: Vec<_> = url
        .query_pairs()
        .into_owned()
        .filter(|(name, _)| !secret_name(name))
        .collect();
    let mut methods = fields
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case("t"));
    let method = methods.next();
    if methods.next().is_some()
        || method
            .is_some_and(|(_, v)| !matches!(v.to_ascii_lowercase().as_str(), "get" | "details"))
    {
        return Err(ConnectError::permission_denied("invalid download method"));
    }
    if method.is_some()
        || url.path() == endpoint.path()
        || url.path().trim_end_matches('/').ends_with("/details")
    {
        let id =
            query_id(&url).ok_or_else(|| ConnectError::invalid_argument("missing release ID"))?;
        return Ok(get_by_id(endpoint, &id));
    }
    url.set_fragment(None);
    url.set_query(None);
    if !fields.is_empty() {
        url.query_pairs_mut().extend_pairs(fields);
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supports_plain_and_permalink_release_ids() {
        let base = Url::parse("https://example.invalid/api").expect("base");
        for value in [
            "release-7",
            "https://example.invalid/details/release-7?apikey=redacted",
            "/details/release-7/",
            "/details?id=release-7#title",
            "/rss/viewnzb/release-7",
            "/rss/nzb/release-7&i=1&r=redacted",
            "/api?t=details&guid=release-7",
        ] {
            assert_eq!(guid(&base, value).as_deref(), Some("release-7"));
        }
        for value in [
            "",
            "https://other.invalid/details/7",
            "/details/",
            "urn:example:7",
            "/details/%2F",
            "/api?id=123&id=456",
            "https://example.invalid/other/7",
        ] {
            assert!(guid(&base, value).is_none(), "{value}");
        }
    }

    #[test]
    fn rebuilds_get_requests_and_scrubs_proxied_links() {
        let base = Url::parse("https://example.invalid/api").expect("base");
        for raw in [
            "?t=get&id=9&APIKEy=a&%61pi_key=b&token=x#extra",
            "/rss/nzb/9&i=1&r=redacted",
            "/details/9",
            "?t=details&id=9",
        ] {
            let url = payload_url(&base, &base, raw).expect("link");
            assert_eq!(url.as_str(), "https://example.invalid/api?t=get&id=9");
        }
        let proxy = payload_url(
            &base,
            &base,
            "/2/download?link=opaque&API_key=redacted&token=redacted#x",
        )
        .expect("proxy");
        assert_eq!(
            proxy.as_str(),
            "https://example.invalid/2/download?link=opaque"
        );
        for raw in [
            "https://outside.invalid/download",
            "//user@example.invalid/path",
            "?t=search",
            "?t=get&id=https://example.invalid/details/9",
            "?t=get&id=7&t=delete",
        ] {
            assert!(payload_url(&base, &base, raw).is_err());
        }
    }
}
