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

/// Bind the HTTP failure classifier once per dependency. Share the same breaker
/// across calls. Transport errors are neutral until selected with `on_error`.
pub struct CircuitBreaker<E> {
    breaker: std::sync::Arc<Breaker>,
    statuses: Vec<StatusCode>,
    on_error: super::ErrorFilter<E>,
}

impl<E> CircuitBreaker<E> {
    pub fn new(
        breaker: impl Into<std::sync::Arc<Breaker>>,
        statuses: impl Into<Vec<StatusCode>>,
    ) -> Self {
        Self {
            breaker: breaker.into(),
            statuses: statuses.into(),
            on_error: Box::new(|_| false),
        }
    }

    pub fn on_error(mut self, classify: impl Fn(&E) -> bool + Send + Sync + 'static) -> Self {
        self.on_error = Box::new(classify);
        self
    }

    /// A blocked call returns Error::Open without constructing the operation.
    pub async fn run<T, F: Future<Output = Result<Response<T>, E>>>(
        &self,
        send: impl FnOnce() -> F,
    ) -> Result<Response<T>, Error<E>> {
        run(&self.breaker, &self.statuses, &self.on_error, send).await
    }
}
