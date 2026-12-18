# Suyori Newznab Indexer Plugin

> **Status:** Pre-alpha plugin — paused pending Milestone 1. Verified against loopback mocks only; `?t=caps` enforcement, `<guid>` URL fallback, API key scrubbing, HTTP 429 handling, and `core` `FetchReleasePayload` wiring are tracked for post-Milestone 1. See [issue #1](https://github.com/suyori-project/plugin-indexer-newznab/issues/1) and the [Suyori Roadmap](https://github.com/orgs/suyori-project/projects/1).

Generic Newznab XML indexer plugin for [Suyori](https://github.com/suyori-project), licensed under `AGPL-3.0-or-later`.

`suyori-plugin-indexer-newznab` translates Suyori's `PluginService` and `IndexerPluginService` ConnectRPC contracts into standard ID-first Newznab XML queries (`t=caps`, `t=tvsearch`, `t=movie`, `t=search`), parses RSS 2.0 items with `<newznab:attr>` metadata into Usenet NZB candidates, and downloads same-origin `.nzb` payloads.

## Configuration

| Environment variable | Required | Default | Description |
| --- | --- | --- | --- |
| `SUYORI_LISTEN_ADDR` | No | `0.0.0.0:8081` | TCP listen address for ConnectRPC/gRPC traffic |
| `NEWZNAB_ENDPOINT` | Yes | — | Newznab XML API endpoint URL (for example `https://indexer.example/api`) |
| `NEWZNAB_API_KEY_FILE` | Yes | — | `file://` URI or local path containing the Newznab API key |
| `NEWZNAB_INDEXER_NAME` | No | `newznab` | Fallback indexer display name when RSS `<channel><title>` is absent |
| `NEWZNAB_TIMEOUT_MS` | No | `15000` | Upstream HTTP request timeout in milliseconds |
| `NEWZNAB_CATEGORIES` | No | — | Optional comma-separated Newznab category IDs (`cat=...`) |
| `NEWZNAB_MAX_PAYLOAD_BYTES` | No | `16777216` | Maximum downloadable `.nzb` payload size in bytes |

## Links

- Operator setup and configuration guides: [`suyori-project/docs`](https://github.com/suyori-project/docs)
- Protobuf and ConnectRPC v1 contracts: [`suyori-project/contracts`](https://github.com/suyori-project/contracts)

## Building and Testing

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
```
