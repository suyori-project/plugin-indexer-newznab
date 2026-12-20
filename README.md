# Suyori Newznab Indexer Plugin

Pre-alpha. The container tests cover all six ConnectRPC methods with captured XML and a controlled HTTP server. See [issue #1](https://github.com/suyori-project/plugin-indexer-newznab/issues/1) for integration status.

Generic Newznab XML indexer plugin for [Suyori](https://github.com/suyori-project), licensed under `AGPL-3.0-or-later`.

The plugin reads [Newznab capabilities](https://newznab.readthedocs.io/en/latest/misc/api.html) before each search and uses only advertised query methods and ID parameters. If the indexer accepts no matching ID, a resolved canonical reference and title can enable a text query. The plugin checks the returned titles and requested episode or season locally.

Downloads stay on the configured origin. The plugin sends the mounted key only to the API and its adjacent download proxy. Static `.nzb` requests carry no key or query parameters and cannot redirect back to a credentialed endpoint. A release carries a scrubbed link to an NZB file. If a feed only supplies a details link, the plugin extracts the release ID and requests the NZB with `t=get`. HTTP 429 and XML allowance errors 500 and 501 pause upstream requests for the retry interval, defaulting to 60 seconds.

## Configuration

| Environment variable | Required | Default | Description |
| --- | --- | --- | --- |
| `SUYORI_LISTEN_ADDR` | No | `0.0.0.0:8081` | TCP listen address for ConnectRPC/gRPC traffic |
| `NEWZNAB_ENDPOINT` | Yes | — | Newznab XML API endpoint URL (for example `https://indexer.example/api`) |
| `NEWZNAB_API_KEY_FILE` | Yes | — | Mounted key file, for example `file:///run/secrets/indexer` |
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
cargo deny check
./tests/container.sh
```

The container test needs Docker or `CONTAINER_RUNTIME=podman` and OpenSSL. It runs the production image on an isolated network, tests failure and recovery, and repeats the startup and search checks after a restart. See the [fixture provenance](tests/fixtures/README.md).
