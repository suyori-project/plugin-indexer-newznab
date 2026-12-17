//! Integration and contract conformance tests for `suyori-plugin-indexer-newznab`.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use http::Uri;
use suyori_contracts::buffa::{EnumValue, MessageField};
use suyori_contracts::connectrpc::client::{ClientConfig, ServiceTransport};
use suyori_contracts::connectrpc::{ConnectRpcService, ErrorCode, Protocol, Router};
use suyori_contracts::suyori::common::v1::{
    CanonicalRef, EpisodeRef, ExternalId, HealthState, MediaDomain,
};
use suyori_contracts::suyori::plugin::v1::{
    FetchReleasePayloadRequest, GetIndexerCapabilitiesRequest, GetManifestRequest,
    HealthCheckRequest, IndexerPluginServiceClient, PluginCategory, PluginServiceClient,
    ReleaseProtocol, SearchByIdsRequest,
};
use suyori_plugin_indexer_newznab::{NewznabConfig, build_router};
use suyori_plugin_sdk::SecretString;
use suyori_plugin_sdk::conformance::assert_plugin_conformance;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use url::Url;

const TEST_API_KEY: &str = "test-newznab-key";

type MemTransport = ServiceTransport<ConnectRpcService<Router>>;

#[derive(Debug, Clone)]
struct RecordedRequest {
    target: String,
    headers: HashMap<String, String>,
}

struct MockResponse {
    status: u16,
    reason: &'static str,
    content_type: &'static str,
    extra_headers: Vec<(String, String)>,
    body: Vec<u8>,
}

struct MockNewznabServer {
    addr: SocketAddr,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

impl MockNewznabServer {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock Newznab listener");
        let addr = listener.local_addr().expect("mock local_addr");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let reqs_clone = Arc::clone(&requests);
        let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();

        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => break,
                    accepted = listener.accept() => {
                        let Ok((mut stream, _)) = accepted else { break };
                        let reqs = Arc::clone(&reqs_clone);
                        let addr_str = addr.to_string();
                        tokio::spawn(async move {
                            let Some(req) = read_http_request(&mut stream).await else {
                                return;
                            };
                            reqs.lock().expect("lock requests").push(req.clone());
                            let resp = handle_mock_request(&addr_str, &req);
                            let mut raw = format!(
                                "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n",
                                resp.status,
                                resp.reason,
                                resp.content_type,
                                resp.body.len()
                            )
                            .into_bytes();
                            for (k, v) in resp.extra_headers {
                                raw.extend_from_slice(format!("{k}: {v}\r\n").as_bytes());
                            }
                            raw.extend_from_slice(b"\r\n");
                            raw.extend_from_slice(&resp.body);
                            let _ = stream.write_all(&raw).await;
                            let _ = stream.shutdown().await;
                        });
                    }
                }
            }
        });

        Self {
            addr,
            requests,
            shutdown_tx: Some(shutdown_tx),
        }
    }

    fn endpoint(&self) -> String {
        format!("http://{}/api", self.addr)
    }

    fn recorded_requests(&self) -> Vec<RecordedRequest> {
        self.requests.lock().expect("lock requests").clone()
    }
}

impl Drop for MockNewznabServer {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}

async fn read_http_request(stream: &mut tokio::net::TcpStream) -> Option<RecordedRequest> {
    let mut buf = Vec::with_capacity(2048);
    let mut chunk = [0u8; 1024];
    loop {
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.windows(4).any(|w| w == b"\r\n\r\n") || buf.len() > 32 * 1024 {
            break;
        }
    }
    let text = String::from_utf8_lossy(&buf);
    let mut lines = text.split("\r\n");
    let first_line = lines.next()?;
    let mut parts = first_line.split_whitespace();
    let _method = parts.next()?;
    let target = parts.next()?.to_owned();
    let mut headers = HashMap::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
        }
    }
    Some(RecordedRequest { target, headers })
}

fn handle_mock_request(addr: &str, req: &RecordedRequest) -> MockResponse {
    let parsed = Url::parse(&format!("http://{addr}{}", req.target)).expect("parse target URL");
    let params: HashMap<String, String> = parsed.query_pairs().into_owned().collect();

    let key_valid = params.get("apikey").is_some_and(|v| v == TEST_API_KEY)
        || req
            .headers
            .get("x-api-key")
            .is_some_and(|v| v == TEST_API_KEY);

    if !key_valid {
        return MockResponse {
            status: 200,
            reason: "OK",
            content_type: "application/xml",
            extra_headers: Vec::new(),
            body: br#"<?xml version="1.0" encoding="UTF-8"?><error code="100" description="Incorrect user credentials" />"#
                .to_vec(),
        };
    }

    match params.get("t").map(String::as_str) {
        Some("caps") => MockResponse {
            status: 200,
            reason: "OK",
            content_type: "application/xml",
            extra_headers: Vec::new(),
            body: br#"<?xml version="1.0" encoding="UTF-8"?><caps><server title="Mock Newznab" /></caps>"#
                .to_vec(),
        },
        Some("get") => MockResponse {
            status: 200,
            reason: "OK",
            content_type: "application/x-nzb",
            extra_headers: vec![(
                "Content-Disposition".into(),
                "attachment; filename=\"Example.Movie.2024.nzb\"".into(),
            )],
            body: br#"<?xml version="1.0" encoding="UTF-8"?><nzb xmlns="http://www.newzbin.com/DTD/2003/nzb"><file subject="Example.Movie.2024.mkv"><groups><group>alt.binaries.example</group></groups><segments><segment bytes="1024" number="1">seg1@example.invalid</segment></segments></file></nzb>"#.to_vec(),
        },
        Some("tvsearch" | "movie" | "search") => {
            let xml = format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:newznab="http://www.newznab.com/DTD/2010/feeds/attributes/">
  <channel>
    <title>Mock Newznab Feed</title>
    <item>
      <title>Example.Movie.2024.2160p.BluRay.x265-GRP</title>
      <guid>http://{addr}/details/nzb-item-1</guid>
      <link>http://{addr}/api?t=get&amp;id=nzb-item-1</link>
      <pubDate>Fri, 14 Feb 2025 18:30:00 +0000</pubDate>
      <enclosure url="http://{addr}/api?t=get&amp;id=nzb-item-1" length="1024" type="application/x-nzb" />
      <newznab:attr name="size" value="28500000000" />
      <newznab:attr name="grabs" value="145" />
      <newznab:attr name="files" value="36" />
      <newznab:attr name="guid" value="nzb-item-1" />
      <newznab:attr name="category" value="2000" />
      <newznab:attr name="category" value="2045" />
    </item>
  </channel>
</rss>"#
            );
            MockResponse {
                status: 200,
                reason: "OK",
                content_type: "application/rss+xml",
                extra_headers: Vec::new(),
                body: xml.into_bytes(),
            }
        }
        _ => MockResponse {
            status: 404,
            reason: "Not Found",
            content_type: "text/plain",
            extra_headers: Vec::new(),
            body: b"not found".to_vec(),
        },
    }
}

fn in_memory_clients(
    config: NewznabConfig,
) -> (
    PluginServiceClient<MemTransport>,
    IndexerPluginServiceClient<MemTransport>,
) {
    let router = build_router(config);
    let transport = ServiceTransport::new(ConnectRpcService::new(router));
    let base_uri: Uri = "http://localhost".parse().expect("valid synthetic URI");
    let client_cfg = ClientConfig::new(base_uri).with_protocol(Protocol::Connect);
    (
        PluginServiceClient::new(transport.clone(), client_cfg.clone()),
        IndexerPluginServiceClient::new(transport, client_cfg),
    )
}

#[tokio::test]
async fn plugin_conformance_and_health_checks_pass() {
    let server = MockNewznabServer::start().await;
    let dir = std::env::temp_dir().join(format!("suyori-newznab-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("mkdir");
    let secret_path = dir.join("api-key");
    std::fs::write(&secret_path, format!("{TEST_API_KEY}\n")).expect("write key");

    let cfg = NewznabConfig::from_secret_file(
        server.endpoint(),
        &format!("file://{}", secret_path.display()),
    )
    .expect("load config from secret file");

    assert_plugin_conformance(build_router(cfg.clone()))
        .await
        .expect("conformance should pass");

    let (plugin_client, _) = in_memory_clients(cfg);
    let manifest = plugin_client
        .get_manifest(GetManifestRequest::default())
        .await
        .expect("GetManifest")
        .into_view()
        .to_owned_message()
        .manifest
        .into_option()
        .expect("manifest");
    assert_eq!(manifest.id, "indexer_newznab");
    assert_eq!(manifest.license_spdx, "AGPL-3.0-or-later");
    assert_eq!(
        manifest.categories,
        vec![EnumValue::from(PluginCategory::PLUGIN_CATEGORY_INDEXER)]
    );
    assert_eq!(
        manifest.supported_domains,
        vec![
            EnumValue::from(MediaDomain::MEDIA_DOMAIN_ANIME),
            EnumValue::from(MediaDomain::MEDIA_DOMAIN_SHOW),
            EnumValue::from(MediaDomain::MEDIA_DOMAIN_MOVIE),
        ]
    );

    let health = plugin_client
        .health_check(HealthCheckRequest::default())
        .await
        .expect("HealthCheck")
        .into_view()
        .to_owned_message();
    assert_eq!(
        health.state,
        EnumValue::from(HealthState::HEALTH_STATE_HEALTHY)
    );

    let (bad_client, _) = in_memory_clients(NewznabConfig::new(
        server.endpoint(),
        SecretString::new("wrong-key"),
    ));
    let bad_health = bad_client
        .health_check(HealthCheckRequest::default())
        .await
        .expect("HealthCheck bad key")
        .into_view()
        .to_owned_message();
    assert_eq!(
        bad_health.state,
        EnumValue::from(HealthState::HEALTH_STATE_UNHEALTHY)
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn search_by_ids_and_fetch_nzb_payload_work_end_to_end() {
    let server = MockNewznabServer::start().await;
    let (_, indexer_client) = in_memory_clients(
        NewznabConfig::new(server.endpoint(), SecretString::new(TEST_API_KEY))
            .with_categories(vec![2045]),
    );

    let caps = indexer_client
        .get_indexer_capabilities(GetIndexerCapabilitiesRequest::default())
        .await
        .expect("GetIndexerCapabilities")
        .into_view()
        .to_owned_message()
        .capabilities
        .into_option()
        .expect("capabilities");
    assert_eq!(
        caps.supported_protocols,
        vec![EnumValue::from(
            ReleaseProtocol::RELEASE_PROTOCOL_USENET_NZB
        )]
    );
    assert_eq!(
        caps.supported_id_providers,
        vec!["anidb", "tvdb", "tmdb", "imdb"]
    );

    // Search for a movie with IMDb + TMDb IDs
    let movie_search = indexer_client
        .search_by_ids(SearchByIdsRequest {
            media: MessageField::some(CanonicalRef {
                canonical_id: "0194f000-0000-7000-8000-000000000020".into(),
                domain: EnumValue::from(MediaDomain::MEDIA_DOMAIN_MOVIE),
                external_ids: vec![
                    ExternalId {
                        provider: "imdb".into(),
                        value: "tt0133093".into(),
                        confidence: 1.0,
                        ..Default::default()
                    },
                    ExternalId {
                        provider: "tmdb".into(),
                        value: "603".into(),
                        confidence: 1.0,
                        ..Default::default()
                    },
                ],
                ..Default::default()
            }),
            include_season_packs: false,
            max_results: 15,
            ..Default::default()
        })
        .await
        .expect("SearchByIds movie")
        .into_view()
        .to_owned_message();

    assert_eq!(movie_search.candidates.len(), 1);
    let cand = &movie_search.candidates[0];
    assert_eq!(cand.candidate_id, "nzb-item-1");
    assert_eq!(cand.indexer_name, "Mock Newznab Feed");
    assert_eq!(
        cand.protocol,
        EnumValue::from(ReleaseProtocol::RELEASE_PROTOCOL_USENET_NZB)
    );
    assert_eq!(cand.size_bytes, 28_500_000_000);
    assert_eq!(cand.grabs, Some(145));
    assert_eq!(cand.seeders, None);
    assert_eq!(cand.leechers, None);
    assert_eq!(
        cand.attributes.get("newznab.files").map(String::as_str),
        Some("36")
    );
    assert_eq!(
        cand.attributes
            .get("newznab.categories")
            .map(String::as_str),
        Some("2000,2045")
    );
    assert!(cand.published_at.is_set());

    // Also test TV episode search parameters (anidb, tvdbid, season, ep)
    let _tv_search = indexer_client
        .search_by_ids(SearchByIdsRequest {
            media: MessageField::some(CanonicalRef {
                canonical_id: "0194f000-0000-7000-8000-000000000021".into(),
                domain: EnumValue::from(MediaDomain::MEDIA_DOMAIN_SHOW),
                external_ids: vec![
                    ExternalId {
                        provider: "tvdb".into(),
                        value: "81189".into(),
                        confidence: 1.0,
                        ..Default::default()
                    },
                    ExternalId {
                        provider: "anidb".into(),
                        value: "12345".into(),
                        confidence: 0.8,
                        ..Default::default()
                    },
                ],
                ..Default::default()
            }),
            episode: MessageField::some(EpisodeRef {
                canonical_episode_id: "0194f000-0000-7000-8000-000000000022".into(),
                canonical_media_id: "0194f000-0000-7000-8000-000000000021".into(),
                season_number: Some(2),
                episode_number: 7,
                ..Default::default()
            }),
            include_season_packs: false,
            max_results: 10,
            ..Default::default()
        })
        .await
        .expect("SearchByIds tv");

    let recorded = server.recorded_requests();
    assert_eq!(recorded.len(), 2);

    let movie_url =
        Url::parse(&format!("http://{}{}", server.addr, recorded[0].target)).expect("movie url");
    let movie_qp: HashMap<String, String> = movie_url.query_pairs().into_owned().collect();
    assert_eq!(movie_qp.get("t").map(String::as_str), Some("movie"));
    assert_eq!(
        movie_qp.get("apikey").map(String::as_str),
        Some(TEST_API_KEY)
    );
    assert_eq!(movie_qp.get("imdbid").map(String::as_str), Some("0133093"));
    assert_eq!(movie_qp.get("tmdbid").map(String::as_str), Some("603"));
    assert_eq!(movie_qp.get("cat").map(String::as_str), Some("2045"));

    let tv_url =
        Url::parse(&format!("http://{}{}", server.addr, recorded[1].target)).expect("tv url");
    let tv_qp: HashMap<String, String> = tv_url.query_pairs().into_owned().collect();
    assert_eq!(tv_qp.get("t").map(String::as_str), Some("tvsearch"));
    assert_eq!(tv_qp.get("tvdbid").map(String::as_str), Some("81189"));
    assert_eq!(tv_qp.get("anidb").map(String::as_str), Some("12345"));
    assert_eq!(tv_qp.get("season").map(String::as_str), Some("2"));
    assert_eq!(tv_qp.get("ep").map(String::as_str), Some("7"));

    // Fetch .nzb XML payload bytes
    let fetched = indexer_client
        .fetch_release_payload(FetchReleasePayloadRequest {
            candidate_id: cand.candidate_id.clone(),
            payload_uri: cand.payload_uri.clone(),
            ..Default::default()
        })
        .await
        .expect("FetchReleasePayload")
        .into_view()
        .to_owned_message();
    assert_eq!(fetched.content_type, "application/x-nzb");
    assert_eq!(fetched.filename, "Example.Movie.2024.nzb");
    let xml_body = String::from_utf8(fetched.payload).expect("utf8 nzb");
    assert!(xml_body.contains("<nzb "));

    // Reject cross-origin payload download
    let cross_err = indexer_client
        .fetch_release_payload(FetchReleasePayloadRequest {
            candidate_id: "evil".into(),
            payload_uri: "http://evil.example.invalid/api?t=get&id=1".into(),
            ..Default::default()
        })
        .await
        .expect_err("cross-origin URI must be rejected");
    assert_eq!(cross_err.code, ErrorCode::PermissionDenied);

    // Reject search with no supported IDs
    let no_ids_err = indexer_client
        .search_by_ids(SearchByIdsRequest {
            media: MessageField::some(CanonicalRef {
                canonical_id: "0194f000-0000-7000-8000-000000000099".into(),
                domain: EnumValue::from(MediaDomain::MEDIA_DOMAIN_MOVIE),
                external_ids: vec![],
                ..Default::default()
            }),
            ..Default::default()
        })
        .await
        .expect_err("search without IDs must fail");
    assert_eq!(no_ids_err.code, ErrorCode::InvalidArgument);
}
