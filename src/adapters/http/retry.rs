//! Opt-in retries for replay-safe HTTP calls. The application constructs a
//! fresh request and body for every attempt. No client is selected here.
#[cfg(feature = "tokio")]
use crate::components::flow::retry::{Decision, Policy};
#[cfg(feature = "tokio")]
use http::{Response, StatusCode, header};
use std::time::{Duration, SystemTime};

/// Explicitly select statuses and transport errors. The last response,
/// including a retryable status on exhaustion, is returned untouched.
#[cfg(feature = "tokio")]
pub async fn run<B, T, E, F>(
    policy: &Policy<B>,
    statuses: &[StatusCode],
    mut on_error: impl FnMut(&E) -> bool,
    send: impl FnMut() -> F,
) -> Result<Response<T>, E>
where
    B: Fn(u32) -> Duration,
    F: Future<Output = Result<Response<T>, E>>,
{
    policy
        .run_when(send, |result| match result {
            Err(e) if on_error(e) => Decision::RetryAfter(Duration::ZERO),
            Ok(response) if statuses.contains(&response.status()) => {
                let raw = response
                    .headers()
                    .get(header::RETRY_AFTER)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or_default();
                Decision::RetryAfter(retry_after(raw, SystemTime::now()))
            }
            _ => Decision::Stop,
        })
        .await
}

/// Parse Retry-After as either whole seconds or an HTTP date relative to now.
/// A missing, expired or invalid hint adds no minimum delay. Large values
/// saturate at the largest duration shared with the Go SDK.
pub fn retry_after(raw: &str, now: SystemTime) -> Duration {
    let value = raw.trim();
    if value.is_empty() {
        return Duration::ZERO;
    }
    let longest = Duration::from_nanos(i64::MAX as u64);
    if value.bytes().all(|b| b.is_ascii_digit()) {
        let seconds = value.parse().unwrap_or(u64::MAX);
        return Duration::from_secs(seconds).min(longest);
    }
    httpdate::parse_http_date(value)
        .ok()
        .and_then(|date| date.duration_since(now).ok())
        .unwrap_or_default()
        .min(longest)
}

/// Reusable adapter for replay-safe operations. Only the selected statuses
/// and errors explicitly selected by `on_error` can trigger a retry.
#[cfg(feature = "tokio")]
pub struct Retry<B, E> {
    policy: Policy<B>,
    statuses: Vec<StatusCode>,
    on_error: super::ErrorFilter<E>,
}

#[cfg(feature = "tokio")]
impl<B: Fn(u32) -> Duration, E> Retry<B, E> {
    pub fn new(policy: Policy<B>, statuses: impl Into<Vec<StatusCode>>) -> Self {
        Self {
            policy,
            statuses: statuses.into(),
            on_error: Box::new(|_| false),
        }
    }

    pub fn on_error(mut self, classify: impl Fn(&E) -> bool + Send + Sync + 'static) -> Self {
        self.on_error = Box::new(classify);
        self
    }

    /// Each call to send must build a fresh request, body and future.
    pub async fn run<T, F: Future<Output = Result<Response<T>, E>>>(
        &self,
        send: impl FnMut() -> F,
    ) -> Result<Response<T>, E> {
        run(&self.policy, &self.statuses, &self.on_error, send).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retry_after_http_dates() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let hint = httpdate::fmt_http_date(now + Duration::from_secs(5));
        assert_eq!(retry_after(&hint, now), Duration::from_secs(5));
        assert_eq!(
            retry_after(&hint, now + Duration::from_secs(10)),
            Duration::ZERO
        );
    }
}
