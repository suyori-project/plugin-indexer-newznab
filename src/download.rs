use crate::{NewznabPlugin, release::payload_url};
use crate::{destination::is_file, request::Access};
use reqwest::header::{CONTENT_DISPOSITION, LOCATION};
use suyori_contracts::connectrpc::ConnectError;
use suyori_contracts::suyori::plugin::v1::{
    FetchReleasePayloadRequest, FetchReleasePayloadResponse,
};
use url::Url;

const MAX_REDIRECTS: usize = 3;

// Some NZBs declare an external DTD. Permit the declaration without a resolver,
// and reject internal subsets before any entities can be processed.
fn valid_nzb(payload: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(payload) else {
        return false;
    };
    let options = roxmltree::ParsingOptions {
        allow_dtd: text.split_once("<!DOCTYPE").is_some_and(|(_, rest)| {
            rest.split_once('>').is_some_and(|(declaration, _)| {
                declaration.trim_start().starts_with("nzb ")
                    && !declaration.contains('[')
                    && !rest.contains("<!DOCTYPE")
                    && !text.contains("<!ENTITY")
            })
        }),
        nodes_limit: 500_000,
        ..Default::default()
    };
    let Ok(doc) = roxmltree::Document::parse_with_options(text, options) else {
        return false;
    };
    let root = doc.root_element();
    root.has_tag_name("nzb")
        && root
            .children()
            .filter(|node| node.has_tag_name("file"))
            .flat_map(|file| file.children())
            .filter(|node| node.has_tag_name("segments"))
            .flat_map(|node| node.children())
            .any(|node| {
                node.has_tag_name("segment") && node.text().is_some_and(|v| !v.trim().is_empty())
            })
}

impl NewznabPlugin {
    pub(super) async fn download(
        &self,
        req: FetchReleasePayloadRequest,
    ) -> Result<FetchReleasePayloadResponse, ConnectError> {
        let (base, _) = self.ready_client()?;
        let max = self.inner.max_payload_bytes;
        let mut current = payload_url(base, base, &req.payload_uri)?;
        for hop in 0..=MAX_REDIRECTS {
            let access = if is_file(&current) {
                Access::File
            } else {
                Access::Api
            };
            let response = self.get(current.clone(), access).await?;
            if response.status().is_redirection() {
                if hop == MAX_REDIRECTS {
                    break;
                }
                let location = response
                    .headers()
                    .get(LOCATION)
                    .and_then(|s| s.to_str().ok())
                    .ok_or_else(|| ConnectError::unavailable("missing redirect location"))?;
                let next = payload_url(base, &current, location)?;
                if is_file(&current) && !is_file(&next) {
                    return Err(ConnectError::permission_denied(
                        "static files cannot return to the indexer API",
                    ));
                }
                current = next;
                continue;
            }
            let disposition = response
                .headers()
                .get(CONTENT_DISPOSITION)
                .and_then(|s| s.to_str().ok())
                .map(str::to_owned);
            let payload = self.body(response, max).await?;
            if !valid_nzb(&payload) {
                return Err(ConnectError::unavailable("unrecognized NZB payload"));
            }
            let filename = filename(
                disposition.as_deref(),
                &current,
                &req.candidate_id,
                self.inner.api_key.expose(),
            );
            return Ok(FetchReleasePayloadResponse {
                content_type: "application/x-nzb".into(),
                payload,
                filename,
                ..Default::default()
            });
        }
        Err(ConnectError::failed_precondition(
            "too many indexer redirects",
        ))
    }
}

fn filename(disposition: Option<&str>, url: &Url, candidate: &str, key: &str) -> String {
    let header = disposition.and_then(|s| {
        s.split(';').skip(1).find_map(|part| {
            let (k, v) = part.split_once('=')?;
            k.trim()
                .eq_ignore_ascii_case("filename")
                .then_some(v.trim().trim_matches('"'))
        })
    });
    let path = url
        .path_segments()
        .and_then(|mut s| s.next_back())
        .filter(|s| s.ends_with(".nzb"));
    let name = header
        .or(path)
        .unwrap_or(candidate)
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .trim();
    let name = if name.is_empty()
        || name.contains(['?', '#', '&', ':'])
        || name.contains(key)
        || name.chars().any(char::is_control)
    {
        "release"
    } else {
        name
    };
    let name: String = name.chars().take(180).collect();
    if name.to_ascii_lowercase().ends_with(".nzb") {
        name
    } else {
        format!("{name}.nzb")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_nzb_declarations_and_rejects_error_pages_or_entities() {
        let body = r#"<nzb xmlns="http://www.newzbin.com/DTD/2003/nzb"><file><segments><segment number="1">id@example.invalid</segment></segments></file></nzb>"#;
        assert!(valid_nzb(body.as_bytes()));
        let declared = format!(
            r#"<!DOCTYPE nzb PUBLIC "-//newzBin//DTD NZB 1.1//EN" "http://www.newzbin.com/DTD/nzb/nzb-1.1.dtd">{body}"#
        );
        assert!(valid_nzb(declared.as_bytes()));
        for invalid in [
            "",
            "<nzb/>",
            "<html>Login</html>",
            &format!(r#"<!DOCTYPE nzb [<!ENTITY a "a">]>{body}"#),
        ] {
            assert!(!valid_nzb(invalid.as_bytes()));
        }
    }
}
