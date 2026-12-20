//! A shared upstream backoff deadline across search, health and download calls.

use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use reqwest::header::{HeaderMap, HeaderValue, RETRY_AFTER};
use suyori_contracts::connectrpc::ConnectError;

const DEFAULT_BACKOFF: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(super) struct Cooldown(Mutex<Option<(Instant, Duration)>>);

fn remaining(entry: Option<(Instant, Duration)>) -> Duration {
    entry.map_or(Duration::ZERO, |(start, delay)| {
        delay.saturating_sub(start.elapsed())
    })
}

impl Cooldown {
    pub(super) fn check(&self) -> Result<(), ConnectError> {
        let delay = remaining(*self.0.lock().unwrap_or_else(|err| err.into_inner()));
        if delay.is_zero() {
            Ok(())
        } else {
            Err(rate_limited(delay))
        }
    }

    pub(super) fn record(&self, headers: &HeaderMap) -> ConnectError {
        self.start(retry_delay(headers, SystemTime::now()))
    }

    pub(super) fn start(&self, delay: Duration) -> ConnectError {
        let mut deadline = self.0.lock().unwrap_or_else(|err| err.into_inner());
        // Concurrent responses must never shorten an outstanding backoff.
        let delay = delay.max(remaining(*deadline));
        *deadline = Some((Instant::now(), delay));
        rate_limited(delay)
    }
}

fn retry_delay(headers: &HeaderMap, now: SystemTime) -> Duration {
    let Some(raw) = headers
        .get(RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
    else {
        return DEFAULT_BACKOFF;
    };
    if let Ok(seconds) = raw.parse::<u64>() {
        return Duration::from_secs(seconds);
    }
    httpdate::parse_http_date(raw)
        .map(|end| end.duration_since(now).unwrap_or_default())
        .unwrap_or(DEFAULT_BACKOFF)
}

fn rate_limited(delay: Duration) -> ConnectError {
    let seconds = delay
        .as_secs()
        .saturating_add(u64::from(delay.subsec_nanos() != 0));
    let mut headers = HeaderMap::new();
    headers.insert(RETRY_AFTER, HeaderValue::from(seconds));
    ConnectError::resource_exhausted(format!(
        "upstream rate limited, retry after {seconds} seconds"
    ))
    .with_headers(headers)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_http_dates_and_delay_seconds_and_defaults_invalid_headers() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        let mut headers = HeaderMap::new();
        assert_eq!(retry_delay(&headers, now), DEFAULT_BACKOFF);
        for (value, expected) in [
            ("invalid", 60),
            ("13", 13),
            ("0", 0),
            ("Sun, 09 Sep 2001 01:47:40 GMT", 60),
            ("Sun, 09 Sep 2001 01:45:00 GMT", 0),
        ] {
            headers.insert(RETRY_AFTER, HeaderValue::from_static(value));
            assert_eq!(retry_delay(&headers, now).as_secs(), expected);
        }
    }

    #[test]
    fn concurrent_responses_never_shorten_cooldown() {
        let limit = Cooldown::default();
        limit.start(Duration::from_secs(30));
        limit.start(Duration::ZERO);
        assert!(limit.check().is_err());
    }
}
