use crate::{NewznabPlugin, cooldown::Cooldown};
use reqwest::{Response, StatusCode, header::HeaderMap};
use roxmltree::{Document, ParsingOptions};
use suyori_contracts::connectrpc::ConnectError;
use url::Url;

pub(super) enum Access {
    Api,
    File,
}

const MAX_XML: usize = 8 * 1024 * 1024;

pub(super) fn document(xml: &str) -> Result<Document<'_>, ConnectError> {
    let options = ParsingOptions {
        nodes_limit: 100_000,
        ..Default::default()
    };
    Document::parse_with_options(xml, options)
        .map_err(|_| ConnectError::unavailable("invalid indexer XML"))
}

pub(super) fn same_origin(base: &Url, url: &Url) -> Result<(), ConnectError> {
    if base.origin() != url.origin() || !url.username().is_empty() || url.password().is_some() {
        return Err(ConnectError::permission_denied("indexer origin mismatch"));
    }
    Ok(())
}

impl NewznabPlugin {
    pub(super) async fn get(&self, mut url: Url, access: Access) -> Result<Response, ConnectError> {
        let (endpoint, client) = self.ready_client()?;
        same_origin(endpoint, &url)?;
        self.inner.cooldown.check()?;
        if matches!(access, Access::Api) {
            url.query_pairs_mut()
                .append_pair("apikey", self.inner.api_key.expose());
        }
        let response = client
            .get(url)
            .send()
            .await
            .map_err(|_| ConnectError::unavailable("indexer request failed"))?;
        match response.status() {
            StatusCode::TOO_MANY_REQUESTS => Err(self.inner.cooldown.record(response.headers())),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(ConnectError::unauthenticated(
                "indexer rejected configured API key",
            )),
            StatusCode::NOT_FOUND => Err(ConnectError::not_found("indexer resource not found")),
            _ => Ok(response),
        }
    }

    pub(super) async fn body(
        &self,
        mut response: Response,
        limit: usize,
    ) -> Result<Vec<u8>, ConnectError> {
        let limit_error =
            || ConnectError::resource_exhausted("indexer response exceeds configured size limit");
        if response.content_length().is_some_and(|n| n > limit as u64) {
            return Err(limit_error());
        }
        let mut body = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| ConnectError::unavailable("truncated indexer response"))?
        {
            if chunk.len() > limit - body.len() {
                return Err(limit_error());
            }
            body.extend_from_slice(&chunk);
        }
        if let Some(error) = api_error(&body, response.headers(), &self.inner.cooldown) {
            return Err(error);
        }
        if !response.status().is_success() {
            return Err(ConnectError::unavailable(format!(
                "indexer returned HTTP {}",
                response.status().as_u16()
            )));
        }
        Ok(body)
    }

    pub(super) async fn xml(&self, url: Url) -> Result<String, ConnectError> {
        let response = self.get(url, Access::Api).await?;
        let bytes = self.body(response, MAX_XML).await?;
        String::from_utf8(bytes)
            .map_err(|_| ConnectError::unavailable("invalid indexer XML encoding"))
    }
}

// Indexers can encode an error in a successful HTTP response. Never forward a
// description because it can include the original request and its credentials.
fn api_error(bytes: &[u8], headers: &HeaderMap, cooldown: &Cooldown) -> Option<ConnectError> {
    if !bytes.windows(5).take(4096).any(|w| w == b"error") {
        return None;
    }
    let xml = document(std::str::from_utf8(bytes).ok()?).ok()?;
    let root = xml.root_element();
    if root.tag_name().name() != "error" {
        return None;
    }
    let code = root
        .attribute("code")
        .and_then(|c| c.trim().parse::<u32>().ok())
        .unwrap_or(900);
    let msg = format!("indexer error {code}");
    Some(match code {
        100..=199 => ConnectError::unauthenticated(msg),
        200..=299 => ConnectError::invalid_argument(msg),
        300..=399 => ConnectError::not_found(msg),
        429 | 500 | 501 => cooldown.record(headers),
        400..=499 => ConnectError::resource_exhausted(msg),
        _ => ConnectError::unavailable(msg),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use suyori_contracts::connectrpc::ErrorCode;
    #[test]
    fn error_descriptions_never_leave_the_plugin() {
        for (n, code) in [
            (100, ErrorCode::Unauthenticated),
            (200, ErrorCode::InvalidArgument),
            (300, ErrorCode::NotFound),
            (500, ErrorCode::ResourceExhausted),
            (501, ErrorCode::ResourceExhausted),
            (900, ErrorCode::Unavailable),
        ] {
            let xml = format!(r#"<?xml version="1.0"?><error code="{n}" description="redacted"/>"#);
            let cooldown = Cooldown::default();
            let error = api_error(xml.as_bytes(), &HeaderMap::new(), &cooldown).expect("api error");
            assert_eq!(error.code, code);
            assert!(!error.to_string().contains("redacted"));
            assert_eq!(cooldown.check().is_err(), matches!(n, 500 | 501));
        }
    }
}
