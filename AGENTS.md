# Repository Instructions (`plugin-indexer-newznab`)

## Scope
Generic Newznab XML indexer plugin (`indexer_newznab`, `AGPL-3.0-or-later`) implementing `suyori.plugin.v1.PluginService` and `suyori.plugin.v1.IndexerPluginService`.

## Rules
- Keep this plugin a thin protocol mediator: translate ID-first `SearchByIds` requests into standard Newznab XML queries (`anidb`, `tvdbid`, `tmdbid`, `imdbid`, `season`, `ep`) and parse `<newznab:attr>` items into `RELEASE_PROTOCOL_USENET_NZB` candidates without adding local ranking or caching policy.
- Enforce `#![forbid(unsafe_code)]`, `#![warn(missing_docs)]`, and zero `.unwrap()`/`.expect()` in production paths.
- Load API keys strictly from `file://` secret files via `suyori_plugin_sdk::read_secret_file`; never log secrets or unredacted URLs containing `apikey`.
- Validate same-origin URLs and disallow cross-origin redirects on `FetchReleasePayload`.
- Remain strictly protocol-generic; never mention private repositories, unofficial sites, or commercial debrid providers.

## Validation
Run `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace --locked`, and `cargo-deny check` before committing (`git commit -S`).
