//! A shared, in-process circuit breaker per dependency or operation.
//! Calls are classified on completion. One probe is admitted after each cooldown.
#[cfg(not(feature = "tokio"))]
use std::time::Instant;
use std::{collections::VecDeque, fmt, sync::Mutex, time::Duration};
#[cfg(feature = "tokio")]
use tokio::time::Instant;

/// Count selected failures in (now - window, now]. All fields must be positive.
#[derive(Debug, Clone, Copy)]
pub struct Policy {
    pub failure_threshold: usize,
    pub window: Duration,
    pub open_for: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Closed,
    Open,
    HalfOpen,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// No evidence. A neutral probe makes room for a new probe.
    Ignore,
    Success,
    Failure,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidPolicy;
impl fmt::Display for InvalidPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("circuit breaker: threshold, window and open duration must be positive")
    }
}
impl std::error::Error for InvalidPolicy {}

#[derive(Debug, PartialEq, Eq)]
pub enum Error<E> {
    /// The operation was not invoked. This includes a busy half-open probe.
    Open,
    /// The operation ran and returned this error.
    Operation(E),
}
impl<E: fmt::Display> fmt::Display for Error<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Open => f.write_str("circuit breaker: open"),
            Self::Operation(err) => fmt::Display::fmt(err, f),
        }
    }
}
impl<E: std::error::Error + 'static> std::error::Error for Error<E> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Open => None,
            Self::Operation(err) => Some(err),
        }
    }
}

/// Share by reference or Arc. No lock is held across application code or an await.
pub struct Breaker {
    policy: Policy,
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    generation: u64,
    failures: VecDeque<Instant>,
    opened_at: Option<Instant>,
    probing: bool,
}
impl Inner {
    fn state(&self, open_for: Duration) -> State {
        match self.opened_at {
            None => State::Closed,
            Some(at) if at.elapsed() < open_for => State::Open,
            Some(_) => State::HalfOpen,
        }
    }
}

impl Breaker {
    pub fn new(policy: Policy) -> Result<Self, InvalidPolicy> {
        if policy.failure_threshold == 0 || policy.window.is_zero() || policy.open_for.is_zero() {
            return Err(InvalidPolicy);
        }
        Ok(Self {
            policy,
            inner: Mutex::default(),
        })
    }

    /// Inspect the state without reserving a probe.
    pub fn state(&self) -> State {
        self.inner
            .lock()
            .expect("breaker state")
            .state(self.policy.open_for)
    }

    /// Count only selected errors. Unselected errors are neutral.
    pub async fn run<T, E, F: Future<Output = Result<T, E>>>(
        &self,
        work: impl FnOnce() -> F,
        is_failure: impl FnOnce(&E) -> bool,
    ) -> Result<T, Error<E>> {
        self.run_when(work, |result| match result {
            Ok(_) => Outcome::Success,
            Err(e) => {
                if is_failure(e) {
                    Outcome::Failure
                } else {
                    Outcome::Ignore
                }
            }
        })
        .await
    }

    /// Invoke the factory only after admission. Dropping the future releases
    /// a probe without treating cancellation as a dependency failure.
    pub async fn run_when<T, E, F: Future<Output = Result<T, E>>>(
        &self,
        work: impl FnOnce() -> F,
        classify: impl FnOnce(&Result<T, E>) -> Outcome,
    ) -> Result<T, Error<E>> {
        let mut permit = self.admit().ok_or(Error::Open)?;
        let result = work().await;
        permit.outcome = classify(&result);
        result.map_err(Error::Operation)
    }

    fn admit(&self) -> Option<Permit<'_>> {
        let mut inner = self.inner.lock().expect("breaker state");
        match inner.state(self.policy.open_for) {
            State::Closed => {}
            State::Open => return None,
            State::HalfOpen if inner.probing => return None,
            State::HalfOpen => inner.probing = true,
        }
        Some(Permit {
            breaker: self,
            generation: inner.generation,
            outcome: Outcome::Ignore,
        })
    }
}

struct Permit<'a> {
    breaker: &'a Breaker,
    generation: u64,
    outcome: Outcome,
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        let mut inner = self.breaker.inner.lock().expect("breaker state");
        // Late completions cannot affect a circuit that has already tripped.
        if inner.generation != self.generation {
            return;
        }
        let now = Instant::now();
        if inner.probing {
            inner.probing = false;
            match self.outcome {
                Outcome::Success => inner.opened_at = None,
                Outcome::Failure => inner.opened_at = Some(now),
                Outcome::Ignore => {}
            }
            return;
        }
        if self.outcome != Outcome::Failure {
            return;
        }
        let policy = self.breaker.policy;
        while inner
            .failures
            .front()
            .is_some_and(|at| now.duration_since(*at) >= policy.window)
        {
            inner.failures.pop_front();
        }
        inner.failures.push_back(now);
        if inner.failures.len() >= policy.failure_threshold {
            inner.generation = inner.generation.wrapping_add(1);
            inner.failures.clear();
            inner.opened_at = Some(now);
        }
    }
}
