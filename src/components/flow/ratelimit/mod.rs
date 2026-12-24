//! Exact sliding windows per key. Each admission counts for the entire window.
//! Share one [Limiter] across callers. There is no release operation.
//!
//! ```
//! use rust_msdk::components::flow::ratelimit::{Limiter, Policy};
//! use std::time::Duration;
//!
//! let limiter = Limiter::new(Policy {
//!     limit: 5,
//!     window: Duration::from_secs(10),
//!     max_keys: 1_000,
//! })?;
//! let decision = limiter.try_acquire("user:42")?;
//! assert!(decision.allowed);
//! assert_eq!(decision.remaining, 4);
//! # Ok::<(), rust_msdk::components::flow::ratelimit::Error>(())
//! ```
//!
//! Enable the `tokio` feature for asynchronous waiting.

use std::{
    collections::{HashMap, VecDeque},
    fmt,
    sync::{Arc, Mutex},
    time::Duration,
};

#[cfg(not(feature = "tokio"))]
use std::time::Instant;
#[cfg(feature = "tokio")]
use tokio::time::Instant;

/// All fields must be positive.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct Policy {
    /// Maximum admissions per key in a rolling window.
    pub limit: usize,
    pub window: Duration,
    /// Maximum number of keys with live tickets.
    pub max_keys: usize,
}

/// Result of one attempt, measured at the time of the decision.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
#[must_use = "check allowed before executing the protected operation"]
pub struct Decision {
    pub allowed: bool,
    /// Unused slots for this key after the attempt.
    pub remaining: usize,
    /// Earliest possible retry after denial, otherwise zero.
    pub retry_after: Duration,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Error {
    InvalidPolicy,
    /// A new key would require evicting live tickets.
    Capacity,
    /// A previous panic interrupted a state update.
    Poisoned,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidPolicy => "ratelimit: limit, window and max keys must be positive",
            Self::Capacity => "ratelimit: too many active keys",
            Self::Poisoned => "ratelimit: interrupted state update",
        })
    }
}

impl std::error::Error for Error {}

/// Thread-safe, in-process budgets. Share by reference or with an `Arc`.
pub struct Limiter {
    policy: Policy,
    state: Mutex<State>,
}

impl Limiter {
    pub fn new(policy: Policy) -> Result<Self, Error> {
        if policy.limit == 0 || policy.window.is_zero() || policy.max_keys == 0 {
            return Err(Error::InvalidPolicy);
        }
        Ok(Self {
            policy,
            state: Mutex::default(),
        })
    }

    /// Attempt to consume a ticket immediately. A denial consumes nothing.
    pub fn try_acquire(&self, key: &str) -> Result<Decision, Error> {
        let mut state = self.state.lock().map_err(|_| Error::Poisoned)?;
        // Sample time after locking to preserve admission order across threads.
        state.acquire(self.policy, key, Instant::now())
    }

    /// Wait for admission on a Tokio runtime. Drop the future to cancel a wait.
    /// Sleepers do not hold the lock or reserve tickets. Admission order is not
    /// FIFO. Capacity errors are returned immediately.
    #[cfg(feature = "tokio")]
    pub async fn wait(&self, key: &str) -> Result<Decision, Error> {
        loop {
            let decision = self.try_acquire(key)?;
            if decision.allowed {
                return Ok(decision);
            }
            tokio::time::sleep(decision.retry_after).await;
        }
    }
}

#[derive(Default)]
struct State {
    keys: HashMap<Arc<str>, VecDeque<Instant>>,
    // One shared key per admission. Its timestamp is at the front of that
    // key's queue when the key reaches the front of this global queue.
    order: VecDeque<Arc<str>>,
}

impl State {
    fn acquire(&mut self, policy: Policy, key: &str, now: Instant) -> Result<Decision, Error> {
        self.expire(now, policy.window);
        let key = match self.keys.get_key_value(key) {
            Some((_, times)) if times.len() == policy.limit => {
                return Ok(Decision {
                    allowed: false,
                    remaining: 0,
                    retry_after: policy.window - now.duration_since(times[0]),
                });
            }
            Some((existing, _)) => Arc::clone(existing),
            None if self.keys.len() == policy.max_keys => return Err(Error::Capacity),
            None => Arc::from(key),
        };
        let times = self.keys.entry(Arc::clone(&key)).or_default();
        times.push_back(now);
        self.order.push_back(key);
        Ok(Decision {
            allowed: true,
            remaining: policy.limit - times.len(),
            retry_after: Duration::ZERO,
        })
    }

    // Retain exactly (now - window, now]. No work runs between attempts.
    fn expire(&mut self, now: Instant, window: Duration) {
        while let Some(key) = self.order.front() {
            let times = self.keys.get_mut(key).expect("each ticket has a key");
            if now.duration_since(times[0]) < window {
                break;
            }
            times.pop_front();
            if times.is_empty() {
                self.keys.remove(key);
            }
            self.order.pop_front();
        }
    }
}

#[cfg(test)]
mod tests;
