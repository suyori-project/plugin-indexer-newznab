use std::time::Duration;
use suyori_plugin_sdk::{SdkError, SecretString, read_secret_file};
use thiserror::Error;
use url::Url;

/// Default upstream HTTP timeout in milliseconds.
pub const DEFAULT_TIMEOUT_MS: u64 = 15_000;

/// Default maximum downloadable `.nzb` payload size (16 MiB).
pub const DEFAULT_MAX_PAYLOAD_BYTES: usize = 16 * 1024 * 1024;

/// Configuration errors produced while loading [`NewznabConfig`].
#[derive(Debug, Error)]
pub enum NewznabConfigError {
    /// Required environment variable is missing or blank.
    #[error("missing required environment variable `{0}`")]
    MissingEnv(&'static str),

    /// Environment variable value failed validation.
    #[error("invalid value for `{name}`: {reason}")]
    InvalidEnv {
        /// Environment variable name.
        name: &'static str,
        /// Validation error detail.
        reason: String,
    },

    /// Secret file could not be read via `suyori-plugin-sdk`.
    #[error("failed to read API key secret: {0}")]
    Secret(#[from] SdkError),
}

/// Runtime configuration for the generic Newznab XML indexer plugin.
#[derive(Debug, Clone)]
pub struct NewznabConfig {
    /// Newznab XML API endpoint URL (e.g., `https://indexer.example/api`).
    pub endpoint: String,
    /// Newznab API key loaded from a mounted secret file.
    pub api_key: SecretString,
    /// Fallback indexer display name used when RSS `<channel><title>` is empty.
    pub indexer_name: String,
    /// Upstream HTTP request timeout.
    pub timeout: Duration,
    /// Optional Newznab category IDs passed as `cat=...`.
    pub categories: Vec<u32>,
    /// Maximum allowed `.nzb` payload download size in bytes.
    pub max_payload_bytes: usize,
}

impl NewznabConfig {
    /// Construct a configuration from an endpoint URL and preloaded [`SecretString`].
    pub fn new(endpoint: impl Into<String>, api_key: SecretString) -> Self {
        Self {
            endpoint: endpoint.into(),
            api_key,
            indexer_name: "newznab".to_owned(),
            timeout: Duration::from_millis(DEFAULT_TIMEOUT_MS),
            categories: Vec::new(),
            max_payload_bytes: DEFAULT_MAX_PAYLOAD_BYTES,
        }
    }

    /// Construct a configuration with a mounted `file://` secret.
    pub fn from_secret_file(
        endpoint: impl Into<String>,
        api_key_file: &str,
    ) -> Result<Self, NewznabConfigError> {
        if !api_key_file.starts_with("file://") {
            return Err(NewznabConfigError::InvalidEnv {
                name: "NEWZNAB_API_KEY_FILE",
                reason: "expected file:// secret reference".into(),
            });
        }
        let endpoint = endpoint.into();
        normalize_endpoint_url(&endpoint).map_err(|reason| NewznabConfigError::InvalidEnv {
            name: "NEWZNAB_ENDPOINT",
            reason,
        })?;
        let api_key = read_secret_file(api_key_file)?;
        Ok(Self::new(endpoint, api_key))
    }

    /// Load configuration from standard plugin environment variables.
    ///
    /// Required variables: `NEWZNAB_ENDPOINT` and `NEWZNAB_API_KEY_FILE`.
    pub fn from_env() -> Result<Self, NewznabConfigError> {
        let endpoint = std::env::var("NEWZNAB_ENDPOINT")
            .ok()
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
            .ok_or(NewznabConfigError::MissingEnv("NEWZNAB_ENDPOINT"))?;

        let api_key_file = std::env::var("NEWZNAB_API_KEY_FILE")
            .ok()
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
            .ok_or(NewznabConfigError::MissingEnv("NEWZNAB_API_KEY_FILE"))?;
        let mut config = Self::from_secret_file(endpoint, &api_key_file)?;

        let indexer_name = std::env::var("NEWZNAB_INDEXER_NAME")
            .ok()
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "newznab".to_owned());

        let timeout_ms = match std::env::var("NEWZNAB_TIMEOUT_MS") {
            Ok(raw) if !raw.trim().is_empty() => {
                let parsed: u64 =
                    raw.trim()
                        .parse()
                        .map_err(|err| NewznabConfigError::InvalidEnv {
                            name: "NEWZNAB_TIMEOUT_MS",
                            reason: format!("must be a positive integer: {err}"),
                        })?;
                if parsed == 0 || parsed > 120_000 {
                    return Err(NewznabConfigError::InvalidEnv {
                        name: "NEWZNAB_TIMEOUT_MS",
                        reason: "must be between 1 and 120000".into(),
                    });
                }
                parsed
            }
            _ => DEFAULT_TIMEOUT_MS,
        };

        let categories = match std::env::var("NEWZNAB_CATEGORIES") {
            Ok(raw) if !raw.trim().is_empty() => raw
                .split(',')
                .map(str::trim)
                .filter(|part| !part.is_empty())
                .map(|part| {
                    part.parse::<u32>()
                        .map_err(|err| NewznabConfigError::InvalidEnv {
                            name: "NEWZNAB_CATEGORIES",
                            reason: format!("invalid category ID `{part}`: {err}"),
                        })
                })
                .collect::<Result<Vec<_>, _>>()?,
            _ => Vec::new(),
        };

        let max_payload_bytes = match std::env::var("NEWZNAB_MAX_PAYLOAD_BYTES") {
            Ok(raw) if !raw.trim().is_empty() => {
                let parsed: usize =
                    raw.trim()
                        .parse()
                        .map_err(|err| NewznabConfigError::InvalidEnv {
                            name: "NEWZNAB_MAX_PAYLOAD_BYTES",
                            reason: format!("must be a positive integer: {err}"),
                        })?;
                if parsed == 0 {
                    return Err(NewznabConfigError::InvalidEnv {
                        name: "NEWZNAB_MAX_PAYLOAD_BYTES",
                        reason: "must be greater than 0".into(),
                    });
                }
                parsed
            }
            _ => DEFAULT_MAX_PAYLOAD_BYTES,
        };

        config.indexer_name = indexer_name;
        config.timeout = Duration::from_millis(timeout_ms);
        config.categories = categories;
        config.max_payload_bytes = max_payload_bytes;
        Ok(config)
    }

    /// Set the fallback display name for this indexer.
    pub fn with_indexer_name(mut self, name: impl Into<String>) -> Self {
        self.indexer_name = name.into();
        self
    }

    /// Override upstream HTTP request timeout.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Restrict searches to specific Newznab category IDs.
    pub fn with_categories(mut self, categories: Vec<u32>) -> Self {
        self.categories = categories;
        self
    }

    /// Override the maximum payload download size in bytes.
    pub fn with_max_payload_bytes(mut self, max_payload_bytes: usize) -> Self {
        self.max_payload_bytes = max_payload_bytes;
        self
    }
}

/// Validate and normalize a Newznab XML endpoint URL.
pub(crate) fn normalize_endpoint_url(raw: &str) -> Result<Url, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("endpoint must not be empty".into());
    }
    let parsed = Url::parse(trimmed).map_err(|err| format!("invalid endpoint URL: {err}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(format!(
            "endpoint scheme `{}` is not supported (expected http or https)",
            parsed.scheme()
        ));
    }
    if parsed.host_str().is_none() {
        return Err("endpoint URL must include a host".into());
    }
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err("endpoint must not include credentials, a query or a fragment".into());
    }
    Ok(parsed)
}

/// Format an `egress_hosts_hint` entry (`host` or `host:port`) from a parsed endpoint URL.
pub(crate) fn egress_host_hint(url: &Url) -> Option<String> {
    let host = url.host_str()?;
    match url.port() {
        Some(port) => Some(format!("{host}:{port}")),
        None => Some(host.to_owned()),
    }
}
