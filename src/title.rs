//! Narrow release-title fallback when the gateway cannot search the given IDs.
//! Ranking and metadata decisions belong to Core.

use suyori_contracts::connectrpc::ConnectError;

#[derive(Debug)]
pub(super) struct Title {
    pub(super) query: String,
    tokens: Vec<String>,
}

fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase)
        .collect()
}

impl Title {
    pub(super) fn new(text: &str) -> Result<Self, ConnectError> {
        let query = text.trim();
        if query.len() > 512 || query.chars().any(char::is_control) || query.contains(['{', '}']) {
            return Err(ConnectError::invalid_argument(
                "invalid canonical search title",
            ));
        }
        let tokens = words(query);
        if tokens.is_empty() {
            return Err(ConnectError::failed_precondition(
                "canonical search title required for these IDs",
            ));
        }
        Ok(Self {
            query: query.to_string(),
            tokens,
        })
    }

    pub(super) fn matches(&self, release: &str, season: Option<u32>, episode: Option<u32>) -> bool {
        if release.len() > 4096 {
            return false;
        }
        let mut name = release.trim();
        while let Some((_, tail)) = name.strip_prefix('[').and_then(|s| s.split_once(']')) {
            name = tail.trim_start();
        }
        let tokens = words(name);
        tokens.starts_with(&self.tokens)
            && matches_numbering(&tokens[self.tokens.len()..], season, episode)
    }
}

pub(super) fn matches_release_numbers(
    release: &str,
    season: Option<u32>,
    episode: Option<u32>,
) -> bool {
    release.len() <= 4096 && matches_numbering(&words(release), season, episode)
}

fn number(token: &str) -> Option<u32> {
    let token = match token.split_once('v') {
        Some((n, revision)) if revision.parse::<u32>().is_ok() => n,
        _ => token,
    };
    token.parse::<u32>().ok()
}

fn matches_numbering(suffix: &[String], season: Option<u32>, episode: Option<u32>) -> bool {
    if season.is_none() && episode.is_none() {
        return true;
    }
    let mut found_season = None;
    let mut found_episode = None;
    for (i, word) in suffix.iter().enumerate() {
        let next = suffix.get(i + 1).and_then(|t| number(t));
        if let Some((s, e)) = word
            .strip_prefix('s')
            .and_then(|w| w.split_once('e'))
            .or_else(|| word.split_once('x'))
            && let (Some(s), Some(e)) = (number(s), number(e))
        {
            found_season = Some(s);
            found_episode = Some(e);
            break;
        }
        if let Some(s) = word
            .strip_prefix('s')
            .and_then(number)
            .or_else(|| (word == "season").then_some(next).flatten())
        {
            found_season = Some(s);
            continue;
        }
        if let Some(e) = word
            .strip_prefix("ep")
            .or_else(|| word.strip_prefix('e'))
            .and_then(number)
            .or_else(|| {
                matches!(word.as_str(), "episode" | "ep")
                    .then_some(next)
                    .flatten()
            })
        {
            found_episode = Some(e);
            break;
        }
        if i == 0 && season.is_none() && episode.is_some() {
            found_episode = number(word);
            if found_episode.is_some() {
                break;
            }
        }
    }
    season.is_none_or(|s| found_season == Some(s)) && episode == found_episode
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_complete_title_tokens_and_episode_or_pack() {
        let title = Title::new("Example Series").expect("title");
        for valid in [
            "[Example] Example.Series.S01E05.1080p",
            "Example-Series.1x5.WEB",
            "Example Series Season 1 Episode 5",
        ] {
            assert!(title.matches(valid, Some(1), Some(5)));
            assert!(!title.matches(valid, Some(1), None));
        }
        for bad in [
            "NotExample.Series.S01E05",
            "Another.Example.Series.S01E05",
            "Different.Series.S01E05",
            "Example.Series.S01E06",
            "Example.Series.S02E05",
            "Example.Series.S01.1080p",
        ] {
            assert!(!title.matches(bad, Some(1), Some(5)));
        }
        assert!(title.matches("Example.Series.S01.1080p", Some(1), None));
        assert!(title.matches("[Group] Example Series - 05v2 [1080p]", None, Some(5)));
        assert!(!title.matches("Example Series - 06", None, Some(5)));
        assert!(Title::new(" ").is_err());
        assert!(Title::new("{ImdbId:tt1234567}").is_err());
    }
}
