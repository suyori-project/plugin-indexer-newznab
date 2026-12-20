//! Standalone ConnectRPC server binary for `suyori-plugin-indexer-newznab`.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

use std::net::SocketAddr;
use std::process::ExitCode;
use std::sync::Arc;

use suyori_contracts::suyori::plugin::v1::IndexerPluginServiceExt;
use suyori_plugin_indexer_newznab::{NewznabConfig, NewznabPlugin};
use suyori_plugin_sdk::PluginServer;

const DEFAULT_LISTEN_ADDR: &str = "0.0.0.0:8081";

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .json()
        .init();

    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            tracing::error!(error = %err, "suyori-plugin-indexer-newznab exited with error");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), String> {
    let listen_raw = std::env::var("SUYORI_LISTEN_ADDR")
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| DEFAULT_LISTEN_ADDR.to_owned());
    let addr: SocketAddr = listen_raw
        .parse()
        .map_err(|err| format!("invalid SUYORI_LISTEN_ADDR `{listen_raw}`: {err}"))?;

    let config = NewznabConfig::from_env().map_err(|err| err.to_string())?;
    let plugin = NewznabPlugin::new(config);

    PluginServer::with_lifecycle(plugin.clone())
        .register(|router| Arc::new(plugin).register(router))
        .bind(addr)
        .await
        .map_err(|err| err.to_string())?
        .serve_until_signal()
        .await
        .map_err(|err| err.to_string())
}
