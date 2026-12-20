use std::collections::HashMap;

use suyori_contracts::connectrpc::ConnectError;
use suyori_contracts::suyori::common::v1::{CanonicalRef, MediaDomain};
use suyori_contracts::suyori::plugin::v1::SearchByIdsRequest;
use url::Url;

use crate::{
    caps::{Caps, IDS, Mode, allows},
    title::{Title, matches_release_numbers},
};

#[derive(Debug)]
pub(super) struct Query {
    url: Url,
    title: Option<Title>,
    season: Option<u32>,
    episode: Option<u32>,
    missing_filter: bool,
}

fn identifiers(media: &CanonicalRef) -> HashMap<&'static str, (f32, String)> {
    let mut values = HashMap::new();
    for id in &media.external_ids {
        let normalized = id.provider.trim().to_ascii_lowercase().replace('_', "");
        let provider = match normalized.as_str() {
            "myanimelist" => "mal",
            value => value.strip_suffix("id").unwrap_or(value),
        };
        let Some(&(name, _)) = IDS.iter().find(|(name, _)| *name == provider) else {
            continue;
        };
        if !media
            .domain
            .as_known()
            .is_some_and(|domain| allows(name, domain))
        {
            continue;
        }
        let mut value = id.value.trim();
        if name == "imdb" {
            value = value
                .strip_prefix("tt")
                .or_else(|| value.strip_prefix("TT"))
                .unwrap_or(value);
        }
        if !value.bytes().all(|b| b.is_ascii_digit()) || !value.parse::<u64>().is_ok_and(|v| v > 0)
        {
            continue;
        }
        let slot = values
            .entry(name)
            .or_insert((id.confidence, value.to_owned()));
        if id.confidence > slot.0 {
            *slot = (id.confidence, value.to_owned());
        }
    }
    values
}

fn choose<'a>(
    caps: &'a Caps,
    method: &str,
    ids: &HashMap<&str, (f32, String)>,
) -> Result<(&'a Mode, bool), ConnectError> {
    let modes = [method, "search"]
        .into_iter()
        .flat_map(|name| caps.modes.iter().filter(move |m| m.name == name));
    for mode in modes.clone() {
        if IDS
            .iter()
            .any(|&(name, param)| ids.contains_key(name) && mode.params.contains(param))
        {
            return Ok((mode, false));
        }
    }
    modes
        .into_iter()
        .find(|m| m.params.contains("q"))
        .map(|m| (m, true))
        .ok_or_else(|| {
            ConnectError::failed_precondition(
                "indexer supports neither matching IDs nor title search for this domain",
            )
        })
}

pub(super) struct Lookup<'a> {
    request: &'a SearchByIdsRequest,
    mode: &'static str,
    ids: HashMap<&'static str, (f32, String)>,
}

impl<'a> Lookup<'a> {
    pub(super) fn new(request: &'a SearchByIdsRequest) -> Result<Self, ConnectError> {
        let media = request
            .media
            .as_option()
            .ok_or_else(|| ConnectError::invalid_argument("media reference is required"))?;
        let mode = match media.domain.as_known() {
            Some(MediaDomain::MEDIA_DOMAIN_MOVIE) if !request.episode.is_set() => "movie",
            Some(MediaDomain::MEDIA_DOMAIN_SHOW | MediaDomain::MEDIA_DOMAIN_ANIME) => "tvsearch",
            _ => {
                return Err(ConnectError::invalid_argument(
                    "invalid media domain or episode",
                ));
            }
        };
        let ids = identifiers(media);
        if ids.is_empty() {
            return Err(ConnectError::invalid_argument(
                "valid external IDs required",
            ));
        }
        Ok(Self { request, mode, ids })
    }

    pub(super) fn query(
        &self,
        endpoint: &Url,
        caps: &Caps,
        categories: &[u32],
        pack: bool,
    ) -> Result<Query, ConnectError> {
        let request = self.request;
        let ids = &self.ids;
        let (method, use_title) = choose(caps, self.mode, ids)?;
        let season = request.episode.as_option().and_then(|ep| ep.season_number);
        let episode = request
            .episode
            .as_option()
            .filter(|_| !pack)
            .and_then(|ep| {
                (ep.episode_number > 0)
                    .then_some(ep.episode_number)
                    .or(ep.absolute_number.filter(|n| *n > 0))
            });
        let missing_filter = (season.is_some() && !method.params.contains("season"))
            || (episode.is_some() && !method.params.contains("ep"));
        let mut url = endpoint.clone();
        let mut pairs = url.query_pairs_mut();
        pairs
            .append_pair("t", method.name)
            .append_pair("extended", "1");
        let title = if use_title {
            if request.media.canonical_id.trim().is_empty() {
                return Err(ConnectError::invalid_argument(
                    "resolved canonical reference required for title search",
                ));
            }
            let title = Title::new(&request.search_title)?;
            let mut query = title.query.clone();
            if missing_filter {
                if let Some(n) = season {
                    query.push_str(&format!(" S{n:02}"));
                }
                if let Some(n) = episode {
                    if season.is_none() {
                        query.push(' ');
                    }
                    query.push_str(&format!("E{n:02}"));
                }
            }
            pairs.append_pair("q", &query);
            Some(title)
        } else {
            let mut sent = Vec::new();
            for &(name, param) in IDS {
                if method.params.contains(param)
                    && !sent.contains(&name)
                    && let Some((_, value)) = ids.get(name)
                {
                    pairs.append_pair(param, value);
                    sent.push(name);
                }
            }
            None
        };
        for (param, filter) in [("season", season), ("ep", episode)] {
            if method.params.contains(param)
                && let Some(value) = filter
            {
                pairs.append_pair(param, &value.to_string());
            }
        }
        if !categories.is_empty() {
            let joined = categories
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(",");
            pairs.append_pair("cat", &joined);
        }
        drop(pairs);
        Ok(Query {
            url,
            title,
            season,
            episode,
            missing_filter: missing_filter || pack,
        })
    }
}

impl Query {
    pub(super) fn accepts(&self, release: &str) -> bool {
        if let Some(title) = &self.title {
            return title.matches(release, self.season, self.episode);
        }
        !self.missing_filter || matches_release_numbers(release, self.season, self.episode)
    }

    pub(super) fn page(&self, offset: u32, limit: u32) -> Url {
        let mut url = self.url.clone();
        url.query_pairs_mut()
            .append_pair("limit", &limit.to_string())
            .append_pair("offset", &offset.to_string());
        url
    }
}
