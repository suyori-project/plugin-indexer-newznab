use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use url::Url;

use super::TEST_API_KEY;

#[derive(Debug, Clone)]
pub(super) struct RecordedRequest {
    pub(super) target: String,
    headers: HashMap<String, String>,
}

struct MockResponse {
    status: u16,
    reason: &'static str,
    content_type: &'static str,
    extra_headers: Vec<(String, String)>,
    body: Vec<u8>,
}

pub(super) struct MockNewznabServer {
    pub(super) addr: SocketAddr,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

impl MockNewznabServer {
    pub(super) async fn start() -> Self {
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

    pub(super) fn endpoint(&self) -> String {
        format!("http://{}/api", self.addr)
    }

    pub(super) fn recorded_requests(&self) -> Vec<RecordedRequest> {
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
            body: br#"<?xml version="1.0" encoding="UTF-8"?><caps><server title="Mock Newznab" /><searching><tv-search available="yes" supportedParams="anidb,tvdbid,season,ep"/><movie-search available="yes" supportedParams="imdbid,tmdbid"/></searching></caps>"#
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
