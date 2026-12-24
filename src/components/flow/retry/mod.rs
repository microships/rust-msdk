//! Retry explicitly selected operations. Dropping the future cancels pending
//! work and backoff. Each attempt calls the factory for a fresh future.
//!
//! ```
//! use rust_msdk::components::flow::retry::{Policy, exponential, full_jitter};
//! use std::{io, time::Duration};
//! # async fn demo() -> io::Result<()> {
//! let p = Policy::new(3, full_jitter(exponential(
//!     Duration::from_millis(100), Duration::from_secs(2),
//! )));
//! p.run(|| async { Ok(()) }, |e: &io::Error| e.kind() == io::ErrorKind::TimedOut).await
//! # }
//! ```
mod backoff;
pub use backoff::{exponential, full_jitter, linear};
use std::time::Duration;

/// A server hint can increase the computed delay, never shorten it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Stop,
    RetryAfter(Duration),
}

/// Max retries excludes the initial call. Backoff receives a one-based index.
#[derive(Clone, Copy)]
pub struct Policy<B> {
    max_retries: u32,
    backoff: B,
}

impl<B: Fn(u32) -> Duration> Policy<B> {
    pub fn new(max_retries: u32, backoff: B) -> Self {
        Self {
            max_retries,
            backoff,
        }
    }

    /// Retry only selected errors. Return the original result on exhaustion.
    pub async fn run<T, E, F: Future<Output = Result<T, E>>>(
        &self,
        work: impl FnMut() -> F,
        mut retry_if: impl FnMut(&E) -> bool,
    ) -> Result<T, E> {
        self.run_when(work, |result| match result {
            Err(e) if retry_if(e) => Decision::RetryAfter(Duration::ZERO),
            _ => Decision::Stop,
        })
        .await
    }

    /// Classify any result, including retryable HTTP responses. Discarded
    /// values are dropped before sleeping. The final result bypasses decide.
    pub async fn run_when<T, F: Future<Output = T>>(
        &self,
        mut work: impl FnMut() -> F,
        mut decide: impl FnMut(&T) -> Decision,
    ) -> T {
        for n in 1..=self.max_retries {
            let result = work().await;
            let Decision::RetryAfter(min_delay) = decide(&result) else {
                return result;
            };
            drop(result);
            let delay = (self.backoff)(n).max(min_delay);
            if delay.is_zero() {
                tokio::task::yield_now().await;
            } else {
                tokio::time::sleep(delay).await;
            }
        }
        work().await
    }
}
