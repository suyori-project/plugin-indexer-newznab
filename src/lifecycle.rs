use crate::{NewznabPlugin, normalize_endpoint_url};
use suyori_contracts::buffa_types::google::protobuf::{Struct, value};
use suyori_contracts::suyori::plugin::v1::PluginManifest;
use suyori_plugin_sdk::{ConfigValidation, HealthReport, PluginLifecycle};

impl PluginLifecycle for NewznabPlugin {
    fn manifest(&self) -> &PluginManifest {
        &self.inner.manifest
    }

    async fn health_check(&self) -> HealthReport {
        match self.capabilities().await {
            Ok(caps) => HealthReport::healthy("Newznab search capabilities available")
                .with_detail("search_modes", caps.modes.len().to_string()),
            Err(e) => HealthReport::unhealthy(
                e.message
                    .unwrap_or_else(|| "Newznab health check failed".into()),
            ),
        }
    }
    async fn validate_config(&self, config: Option<&Struct>) -> ConfigValidation {
        let mut validation = ConfigValidation::ok();

        if let Err(err) = &self.inner.endpoint {
            validation = validation.with_error(format!("runtime endpoint invalid: {err}"));
        }

        let Some(cfg) = config else {
            return validation;
        };

        if let Some(val) = cfg.fields.get("endpoint") {
            match &val.kind {
                Some(value::Kind::StringValue(raw)) => {
                    if let Err(err) = normalize_endpoint_url(raw) {
                        validation = validation.with_error(err);
                    }
                }
                _ => {
                    validation = validation.with_error("endpoint must be a string");
                }
            }
        }

        if let Some(val) = cfg.fields.get("timeout_ms") {
            match &val.kind {
                Some(value::Kind::NumberValue(ms)) if *ms > 0.0 && *ms <= 120_000.0 => {}
                _ => {
                    validation =
                        validation.with_error("timeout_ms must be a number between 1 and 120000");
                }
            }
        }

        if cfg.fields.contains_key("api_key") {
            validation = validation.with_error(
                "api_key must be supplied via secret_files instead of inline YAML config",
            );
        }

        validation
    }
}
