# Third-Party Notices

`suyori-project/plugin-indexer-newznab` is licensed under `AGPL-3.0-or-later`.

Key upstream dependencies (audited via `deny.toml` and `cargo-deny` in CI):
- `suyori-contracts`, `suyori-plugin-sdk` (`MIT OR Apache-2.0`) — Suyori ConnectRPC v1 contracts and plugin runtime helpers
- `reqwest`, `url` (`MIT OR Apache-2.0`) — Async HTTP client using `rustls` and WHATWG URL parsing
- `roxmltree` (`MIT OR Apache-2.0`) — Pure-Rust XML DOM parser for Newznab RSS 2.0 feeds
- `tokio`, `tracing`, `tracing-subscriber` (`MIT`) — Async runtime and structured JSON diagnostics
- `httpdate` (`MIT OR Apache-2.0`) — Parse HTTP retry deadlines
- `thiserror`, `time` (`MIT OR Apache-2.0`) — Error definitions and RFC 2822/RFC 3339 timestamp parsing
