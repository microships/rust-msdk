//! A reusable duration with a fresh deadline per operation.
//!
//! ```
//! use rust_msdk::components::flow::timeout::Policy;
//! use std::time::Duration;
//!
//! # async fn demo() -> Result<(), Box<dyn std::error::Error>> {
//! let policy = Policy::new(Duration::from_secs(2))?;
//! let value = policy.run(async { 42 }).await?;
//! assert_eq!(value, 42);
//! # Ok(())
//! # }
//! ```
use std::{fmt, time::Duration};
use tokio::time::{Timeout, timeout};

/// Returned when constructing a policy with a zero duration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidDuration;

impl fmt::Display for InvalidDuration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("timeout: duration must be positive")
    }
}
impl std::error::Error for InvalidDuration {}

/// One time budget per call. Share the policy across tasks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Policy(Duration);

impl Policy {
    pub fn new(duration: Duration) -> Result<Self, InvalidDuration> {
        if duration.is_zero() {
            return Err(InvalidDuration);
        }
        Ok(Self(duration))
    }

    pub fn duration(self) -> Duration {
        self.0
    }

    /// Start the timer now. Await this on a Tokio runtime with time enabled.
    /// An elapsed timer returns Err(Elapsed). The operation's output, including
    /// its own errors, is preserved inside Ok. Drop the wrapper to cancel it.
    /// Use cooperative futures. Detached tasks can outlive the deadline.
    pub fn run<F: Future>(self, work: F) -> Timeout<F> {
        timeout(self.0, work)
    }
}
