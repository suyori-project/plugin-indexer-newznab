use crate::{
    NewznabPlugin,
    newznab::parse_search_xml,
    query::{Lookup, Query},
};
use std::collections::HashSet;
use suyori_contracts::connectrpc::{ConnectError, ErrorCode};
use suyori_contracts::suyori::plugin::v1::{
    ReleaseCandidate, SearchByIdsRequest, SearchByIdsResponse,
};

const MAX_RESULTS: u32 = 1000;
const MAX_PAGES: u32 = 32;

#[derive(Default)]
struct Results {
    candidates: Vec<ReleaseCandidate>,
    accepted: HashSet<String>,
    limit: u32,
    page_size: u32,
}

impl NewznabPlugin {
    pub(super) async fn search(
        &self,
        request: SearchByIdsRequest,
    ) -> Result<SearchByIdsResponse, ConnectError> {
        let lookup = Lookup::new(&request)?;
        let caps = self.capabilities().await?;
        let (base, _) = self.ready_client()?;
        let limit = if request.max_results == 0 {
            caps.default
        } else {
            request.max_results.min(MAX_RESULTS)
        };
        let mut results = Results {
            limit,
            page_size: caps.max.min(limit),
            ..Default::default()
        };
        let query = |pack| lookup.query(base, &caps, &self.inner.categories, pack);
        self.pages(&query(false)?, &mut results).await?;
        if request.include_season_packs
            && request.episode.as_option().is_some_and(|ep| {
                ep.season_number.is_some()
                    && (ep.episode_number.is_some_and(|n| n > 0)
                        || ep.absolute_number.is_some_and(|n| n > 0))
            })
            && results.candidates.len() < limit as usize
            && let Err(error) = self.pages(&query(true)?, &mut results).await
        {
            if results.candidates.is_empty()
                || matches!(
                    error.code,
                    ErrorCode::Unauthenticated | ErrorCode::ResourceExhausted
                )
            {
                return Err(error);
            }
            tracing::warn!("Supplemental season search failed, returning episode results");
        }
        Ok(SearchByIdsResponse {
            candidates: results.candidates,
            ..Default::default()
        })
    }

    async fn pages(&self, query: &Query, results: &mut Results) -> Result<(), ConnectError> {
        let (base, _) = self.ready_client()?;
        let mut scanned = HashSet::new();
        let mut offset = 0;
        for _ in 0..MAX_PAGES {
            let xml = self.xml(query.page(offset, results.page_size)).await?;
            let page = parse_search_xml(
                &xml,
                base,
                &self.inner.indexer_name,
                self.inner.api_key.expose(),
            )?;
            if page.offset.is_some_and(|actual| actual != offset) || page.count == 0 {
                break;
            }
            let before = scanned.len();
            for release in page.candidates {
                if !scanned.insert(release.candidate_id.clone())
                    || !query.accepts(&release.title)
                    || !results.accepted.insert(release.candidate_id.clone())
                {
                    continue;
                }
                results.candidates.push(release);
                if results.candidates.len() == results.limit as usize {
                    return Ok(());
                }
            }
            offset = offset.saturating_add(page.count);
            if page.total.is_some_and(|total| offset >= total)
                || (page.total.is_none()
                    && (page.count < results.page_size || before == scanned.len()))
            {
                break;
            }
        }
        Ok(())
    }
}
