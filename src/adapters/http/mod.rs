//! Build HTTP layers for inbound services and reusable adapters for outbound calls.
pub mod circuit_breaker;
pub mod keygen;
pub mod middleware;
pub mod retry;

pub use circuit_breaker::CircuitBreaker;
pub use middleware::RateLimitLayer;
#[cfg(feature = "tokio")]
pub use middleware::TimeoutLayer;
#[cfg(feature = "tokio")]
pub use retry::Retry;

type ErrorFilter<E> = Box<dyn Fn(&E) -> bool + Send + Sync>;
