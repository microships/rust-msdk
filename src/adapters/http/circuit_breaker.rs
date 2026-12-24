//! Outbound HTTP classification for a shared circuit breaker.
use crate::components::flow::circuit_breaker::{Breaker, Error, Outcome};
use http::{Response, StatusCode};

/// Count selected statuses and transport errors. Other 2xx and 3xx responses
/// are healthy. All other results are neutral. Response bodies are untouched.
pub async fn run<T, E, F: Future<Output = Result<Response<T>, E>>>(
    breaker: &Breaker,
    statuses: &[StatusCode],
    on_error: impl FnOnce(&E) -> bool,
    send: impl FnOnce() -> F,
) -> Result<Response<T>, Error<E>> {
    breaker
        .run_when(send, |result| match result {
            Err(e) => {
                if on_error(e) {
                    Outcome::Failure
                } else {
                    Outcome::Ignore
                }
            }
            Ok(response) if statuses.contains(&response.status()) => Outcome::Failure,
            Ok(response)
                if response.status().is_success() || response.status().is_redirection() =>
            {
                Outcome::Success
            }
            _ => Outcome::Ignore,
        })
        .await
}
