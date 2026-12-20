//! Generic Newznab XML indexer plugin for Suyori.
//!
//! Exposes both a library router constructor ([`build_router`]) for in-process mounting
//! and a standalone ConnectRPC binary (`suyori-plugin-indexer-newznab`).

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod caps;
mod config;
mod cooldown;
mod destination;
mod download;
mod lifecycle;
mod newznab;
mod query;
mod release;
mod request;
mod search;
mod title;

use std::sync::Arc;
use std::time::Duration;
use suyori_contracts::buffa::{EnumValue, MessageField};
use suyori_contracts::connectrpc::{
    ConnectError, Encodable, RequestContext, Response, Router, ServiceRequest, ServiceResult,
};
use suyori_contracts::suyori::common::v1::MediaDomain;
use suyori_contracts::suyori::plugin::v1::{
    FetchReleasePayloadRequest, FetchReleasePayloadResponse, GetIndexerCapabilitiesRequest,
    GetIndexerCapabilitiesResponse, IndexerPluginService, IndexerPluginServiceExt, PluginCategory,
    PluginManifest, SearchByIdsRequest, SearchByIdsResponse,
};
use suyori_plugin_sdk::{ManifestBuilder, PluginServer, SecretString};
use url::Url;

pub use config::{
    DEFAULT_MAX_PAYLOAD_BYTES, DEFAULT_TIMEOUT_MS, NewznabConfig, NewznabConfigError,
};
use config::{egress_host_hint, normalize_endpoint_url};
use cooldown::Cooldown;

struct NewznabInner {
    manifest: PluginManifest,
    cooldown: Cooldown,
    endpoint: Result<Url, String>,
    api_key: SecretString,
    indexer_name: String,
    categories: Vec<u32>,
    max_payload_bytes: usize,
    http: Result<reqwest::Client, String>,
}

/// ConnectRPC handler implementing `PluginLifecycle` and `IndexerPluginService` for Newznab.
#[derive(Clone)]
pub struct NewznabPlugin {
    inner: Arc<NewznabInner>,
}

impl NewznabPlugin {
    /// Construct a new Newznab plugin handler from [`NewznabConfig`].
    pub fn new(config: NewznabConfig) -> Self {
        let parsed_url = normalize_endpoint_url(&config.endpoint);
        let mut builder = ManifestBuilder::new(
            "indexer_newznab",
            "Newznab Indexer",
            env!("CARGO_PKG_VERSION"),
            "AGPL-3.0-or-later",
        )
        .category(PluginCategory::PLUGIN_CATEGORY_INDEXER)
        .domain(MediaDomain::MEDIA_DOMAIN_ANIME)
        .domain(MediaDomain::MEDIA_DOMAIN_SHOW)
        .domain(MediaDomain::MEDIA_DOMAIN_MOVIE)
        .supports_batching(false);

        if let Ok(url) = &parsed_url
            && let Some(host) = egress_host_hint(url)
        {
            builder = builder.egress_host(host);
        }

        let manifest = builder.build().unwrap_or_else(|_| PluginManifest {
            id: "indexer_newznab".into(),
            name: "Newznab Indexer".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            contract_version: suyori_contracts::CONTRACT_VERSION.into(),
            license_spdx: "AGPL-3.0-or-later".into(),
            categories: vec![EnumValue::from(PluginCategory::PLUGIN_CATEGORY_INDEXER)],
            supported_domains: vec![
                EnumValue::from(MediaDomain::MEDIA_DOMAIN_ANIME),
                EnumValue::from(MediaDomain::MEDIA_DOMAIN_SHOW),
                EnumValue::from(MediaDomain::MEDIA_DOMAIN_MOVIE),
            ],
            ..Default::default()
        });

        let timeout = if config.timeout.is_zero() {
            Duration::from_millis(DEFAULT_TIMEOUT_MS)
        } else {
            config.timeout
        };
        let http = reqwest::Client::builder()
            .timeout(timeout)
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(concat!(
                "suyori-plugin-indexer-newznab/",
                env!("CARGO_PKG_VERSION")
            ))
            .build()
            .map_err(|err| format!("failed to initialize HTTP client: {err}"));

        let max_payload_bytes = if config.max_payload_bytes == 0 {
            DEFAULT_MAX_PAYLOAD_BYTES
        } else {
            config.max_payload_bytes
        };

        Self {
            inner: Arc::new(NewznabInner {
                manifest,
                cooldown: Cooldown::default(),
                endpoint: parsed_url,
                api_key: config.api_key,
                indexer_name: config.indexer_name,
                categories: config.categories,
                max_payload_bytes,
                http,
            }),
        }
    }

    fn ready_client(&self) -> Result<(&Url, &reqwest::Client), ConnectError> {
        if self.inner.api_key.expose().trim().is_empty() {
            return Err(ConnectError::failed_precondition(
                "empty Newznab credential",
            ));
        }
        let endpoint = self
            .inner
            .endpoint
            .as_ref()
            .map_err(|err| ConnectError::failed_precondition(err.clone()))?;
        let http = self
            .inner
            .http
            .as_ref()
            .map_err(|err| ConnectError::internal(err.clone()))?;
        Ok((endpoint, http))
    }
}
impl IndexerPluginService for NewznabPlugin {
    async fn get_indexer_capabilities<'a>(
        &'a self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, GetIndexerCapabilitiesRequest>,
    ) -> ServiceResult<impl Encodable<GetIndexerCapabilitiesResponse> + Send + use<'a>> {
        Ok(Response::new(GetIndexerCapabilitiesResponse {
            capabilities: MessageField::some(self.capabilities().await?.report()),
            ..Default::default()
        }))
    }
    async fn search_by_ids<'a>(
        &'a self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, SearchByIdsRequest>,
    ) -> ServiceResult<impl Encodable<SearchByIdsResponse> + Send + use<'a>> {
        self.search(request.to_owned_message())
            .await
            .map(Response::new)
    }
    async fn fetch_release_payload<'a>(
        &'a self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, FetchReleasePayloadRequest>,
    ) -> ServiceResult<impl Encodable<FetchReleasePayloadResponse> + Send + use<'a>> {
        self.download(request.to_owned_message())
            .await
            .map(Response::new)
    }
}
/// Assemble a ConnectRPC [`Router`] registering both `PluginService` and `IndexerPluginService`.
pub fn build_router(config: NewznabConfig) -> Router {
    let plugin = NewznabPlugin::new(config);
    PluginServer::with_lifecycle(plugin.clone())
        .register(|router| Arc::new(plugin).register(router))
        .into_router()
}
