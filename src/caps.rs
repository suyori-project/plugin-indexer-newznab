use std::collections::HashSet;

use crate::request::document;
use suyori_contracts::connectrpc::ConnectError;
use suyori_contracts::suyori::common::v1::MediaDomain;
use suyori_contracts::suyori::plugin::v1::{IndexerCapabilities, ReleaseProtocol};

use crate::NewznabPlugin;

// ID names in the public contract and the names used in supportedParams.
pub(super) const IDS: &[(&str, &str)] = &[
    ("anidb", "anidb"),
    ("anidb", "anidbid"),
    ("tvdb", "tvdbid"),
    ("tmdb", "tmdbid"),
    ("imdb", "imdbid"),
    ("tvmaze", "tvmazeid"),
    ("mal", "malid"),
    ("anilist", "anilistid"),
];

pub(super) fn allows(provider: &str, domain: MediaDomain) -> bool {
    match provider {
        "anidb" | "mal" | "anilist" => domain == MediaDomain::MEDIA_DOMAIN_ANIME,
        "tvdb" | "tvmaze" => domain != MediaDomain::MEDIA_DOMAIN_MOVIE,
        _ => true,
    }
}

#[derive(Debug)]
pub(super) struct Mode {
    pub(super) name: &'static str,
    pub(super) params: HashSet<String>,
}

#[derive(Debug)]
pub(super) struct Caps {
    pub(super) modes: Vec<Mode>,
    pub(super) max: u32,
    pub(super) default: u32,
}

impl NewznabPlugin {
    pub(super) async fn capabilities(&self) -> Result<Caps, ConnectError> {
        let (endpoint, _) = self.ready_client()?;
        let mut url = endpoint.clone();
        url.query_pairs_mut().append_pair("t", "caps");
        let xml = self.xml(url).await?;
        Caps::parse(&xml)
    }
}

impl Caps {
    pub(super) fn parse(xml: &str) -> Result<Self, ConnectError> {
        let doc = document(xml)?;
        let root = doc.root_element();
        if !root.has_tag_name("caps") {
            return Err(ConnectError::unavailable("expected capabilities XML"));
        }
        let limits = root.children().find(|n| n.has_tag_name("limits"));
        let number = |name| {
            limits
                .and_then(|n| n.attribute(name))
                .and_then(|s| s.trim().parse::<u32>().ok())
                .filter(|&v| v > 0)
        };
        let max = number("max").unwrap_or(100).min(1000);
        let default = number("default").unwrap_or(max).min(max);

        let mut modes = Vec::new();
        for node in root
            .children()
            .filter(|n| n.has_tag_name("searching"))
            .flat_map(|n| n.children())
            .filter(|n| n.is_element())
        {
            if !matches!(
                node.attribute("available")
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase()
                    .as_str(),
                "yes" | "true" | "1"
            ) {
                continue;
            }
            let name = match node.tag_name().name() {
                "tv-search" => "tvsearch",
                "movie-search" => "movie",
                "search" => "search",
                _ => continue,
            };
            let params: HashSet<String> = node
                .attributes()
                .find(|a| a.name().eq_ignore_ascii_case("supportedparams"))
                .map(|a| a.value())
                .unwrap_or_default()
                .split([',', ' '])
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_ascii_lowercase)
                .collect();
            let domain = if name == "movie" {
                MediaDomain::MEDIA_DOMAIN_MOVIE
            } else {
                MediaDomain::MEDIA_DOMAIN_ANIME
            };
            if params.contains("q")
                || IDS
                    .iter()
                    .any(|(provider, param)| allows(provider, domain) && params.contains(*param))
            {
                modes.push(Mode { name, params });
            }
        }
        if modes.is_empty() {
            return Err(ConnectError::failed_precondition(
                "indexer advertises no supported search methods",
            ));
        }
        Ok(Self {
            modes,
            max,
            default,
        })
    }

    pub(super) fn report(&self) -> IndexerCapabilities {
        let supported_domains = [
            (MediaDomain::MEDIA_DOMAIN_ANIME, "tvsearch"),
            (MediaDomain::MEDIA_DOMAIN_SHOW, "tvsearch"),
            (MediaDomain::MEDIA_DOMAIN_MOVIE, "movie"),
        ]
        .into_iter()
        .filter(|(domain, name)| {
            self.modes.iter().any(|mode| {
                (mode.name == *name || mode.name == "search")
                    && (mode.params.contains("q")
                        || IDS.iter().any(|(provider, param)| {
                            allows(provider, *domain) && mode.params.contains(*param)
                        }))
            })
        })
        .map(|(domain, _)| domain.into())
        .collect();
        let mut providers = Vec::new();
        for &(name, param) in IDS {
            if self.modes.iter().any(|m| {
                m.params.contains(param)
                    && (m.name != "movie" || allows(name, MediaDomain::MEDIA_DOMAIN_MOVIE))
            }) && !providers.iter().any(|n| n == name)
            {
                providers.push(name.to_owned());
            }
        }
        let supports = |param: &str| {
            self.modes
                .iter()
                .any(|m| m.name != "movie" && m.params.contains(param))
        };
        IndexerCapabilities {
            supported_domains,
            supported_protocols: vec![ReleaseProtocol::RELEASE_PROTOCOL_USENET_NZB.into()],
            supported_id_providers: providers,
            supports_episode_filter: supports("ep"),
            supports_season_packs: supports("season"),
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_live_caps_and_limits() {
        let caps =
            Caps::parse(include_str!("../tests/fixtures/newznab-caps.xml")).expect("live caps");
        assert_eq!((caps.default, caps.max), (50, 100));
        assert_eq!(
            caps.report().supported_id_providers,
            ["tvdb", "tmdb", "imdb"]
        );
        assert!(caps.report().supports_season_packs);
    }
    #[test]
    fn only_reports_domains_with_applicable_params() {
        let caps = Caps::parse(
            r#"<caps><searching><search available="yes" supportedParams="anidb"/><movie-search available="yes" supportedParams="tvdbid"/></searching></caps>"#,
        ).expect("anime search");
        let report = caps.report();
        assert_eq!(report.supported_id_providers, ["anidb"]);
        assert_eq!(report.supported_domains.len(), 1);
        assert_eq!(
            report.supported_domains[0].as_known(),
            Some(MediaDomain::MEDIA_DOMAIN_ANIME)
        );
        assert!(!report.supports_episode_filter);
        assert!(!report.supports_season_packs);
    }

    #[test]
    fn rejects_unavailable_or_unsupported_modes() {
        for node in [
            r#"<search available="no" supportedParams="q"/>"#,
            r#"<tv-search available="yes" supportedParams="ep,season"/>"#,
            "",
        ] {
            assert!(Caps::parse(&format!("<caps><searching>{node}</searching></caps>")).is_err());
        }
    }
}
