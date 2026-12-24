use super::reject;
use crate::components::flow::timeout::Policy;
use futures_util::future::{FutureExt, Map};
use http::{Request, Response, StatusCode};
use std::task::{Context, Poll};
use tokio::time::error::Elapsed;
use tower_layer::Layer;
use tower_service::Service;

/// One deadline per call, ending when the service produces a response.
/// Readiness and subsequent response body streaming are outside this budget.
#[derive(Clone, Copy, Debug)]
pub struct TimeoutLayer(Policy);

impl TimeoutLayer {
    pub fn new(policy: Policy) -> Self {
        Self(policy)
    }
}

impl<S> Layer<S> for TimeoutLayer {
    type Service = Timeout<S>;
    fn layer(&self, inner: S) -> Self::Service {
        Timeout {
            inner,
            policy: self.0,
        }
    }
}

/// HTTP wrapper that preserves inner errors and responds with 503 on timeout.
#[derive(Clone)]
pub struct Timeout<S> {
    inner: S,
    policy: Policy,
}

type Outcome<R, E> = Result<Response<R>, E>;
type Finish<R, E> = fn(Result<Outcome<R, E>, Elapsed>) -> Outcome<R, E>;

impl<S, B, R> Service<Request<B>> for Timeout<S>
where
    S: Service<Request<B>, Response = Response<R>>,
    R: Default,
{
    type Response = Response<R>;
    type Error = S::Error;
    type Future = Map<tokio::time::Timeout<S::Future>, Finish<R, S::Error>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }
    fn call(&mut self, request: Request<B>) -> Self::Future {
        self.policy
            .run(self.inner.call(request))
            .map(|result| result.unwrap_or_else(|_| Ok(reject(StatusCode::SERVICE_UNAVAILABLE))))
    }
}
