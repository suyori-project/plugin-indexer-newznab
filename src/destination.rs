//! Credential scope for normalized download URLs. Static files are public,
// even when a reverse proxy serves them on the same origin as the indexer.

use suyori_contracts::connectrpc::ConnectError;
use url::Url;

pub(super) fn is_file(url: &Url) -> bool {
    url.path().to_ascii_lowercase().ends_with(".nzb")
}

pub(super) fn file_or_proxy(endpoint: &Url, mut url: Url) -> Result<Url, ConnectError> {
    url.set_fragment(None);
    if is_file(&url) {
        url.set_query(None);
        return Ok(url);
    }

    // Prowlarr publishes /<indexer>/api and /<indexer>/download as siblings.
    if !endpoint
        .join("download")
        .is_ok_and(|proxy| proxy.path() == url.path())
    {
        return Err(ConnectError::permission_denied("unexpected download route"));
    }
    let mut link = None;
    let mut file = None;
    for (k, v) in url.query_pairs() {
        match k.as_ref() {
            "link" => {
                if link.is_some()
                    || v.is_empty()
                    || !v
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'='))
                {
                    return Err(ConnectError::invalid_argument("invalid proxy link"));
                }
                link = Some(v.into_owned());
            }
            "file" if !v.contains(['?', '#', '&']) && !v.chars().any(char::is_control) => {
                file = Some(v.into_owned());
            }
            _ => {}
        }
    }
    let link = link.ok_or_else(|| ConnectError::invalid_argument("missing proxy link"))?;
    url.set_query(None);
    url.query_pairs_mut().append_pair("link", &link);
    if let Some(file) = file {
        url.query_pairs_mut().append_pair("file", &file);
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxy_credentials_stay_under_the_endpoint_prefix() {
        let base = Url::parse("https://example.invalid/feed/2/api").expect("endpoint");
        let normalize = |s| file_or_proxy(&base, base.join(s).expect("path"));
        let target =
            normalize("../files/release.nzb?apikey=redacted&signature=x#extra").expect("file");
        assert_eq!(
            target.as_str(),
            "https://example.invalid/feed/files/release.nzb"
        );
        assert!(is_file(&target));
        let target =
            normalize("download?link=opaque&file=release.nzb&apiKey=redacted").expect("proxy");
        assert_eq!(
            target.as_str(),
            "https://example.invalid/feed/2/download?link=opaque&file=release.nzb"
        );
        assert!(!is_file(&target));
        for raw in [
            "/2/download?link=opaque",
            "../3/download?link=opaque",
            "download?link=a&link=b",
            "release.html",
        ] {
            assert!(normalize(raw).is_err());
        }
    }
}
