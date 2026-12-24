//! HTTP policies for Tower services.
#[cfg(feature = "tokio")]
mod timeout;
#[cfg(feature = "tokio")]
pub use timeout::{Timeout, TimeoutLayer};

use crate::components::{flow::ratelimit::Limiter, key::KeyGenerator};
use futures_util::future::{Either, Ready, ready};
use http::{Request, Response, StatusCode, header, request::Parts};
use std::{
    sync::Arc,
    task::{Context, Poll},
};
use tower_layer::Layer;
use tower_service::Service;

/// Clones share the limiter and compiled generator. Install after authentication
/// when the specification requires verified attributes.
#[derive(Clone)]
pub struct RateLimitLayer {
    limiter: Arc<Limiter>,
    generator: Arc<dyn KeyGenerator<Parts> + Send + Sync>,
}

impl RateLimitLayer {
    pub fn new(
        limiter: Arc<Limiter>,
        generator: impl KeyGenerator<Parts> + Send + Sync + 'static,
    ) -> Self {
        Self {
            limiter,
            generator: Arc::new(generator),
        }
    }

    fn rejection<B: Default>(&self, parts: &Parts) -> Option<Response<B>> {
        let key = match self.generator.generate(parts) {
            Ok(k) => k,
            Err(_) => return Some(reject(StatusCode::BAD_REQUEST)),
        };
        let d = match self.limiter.try_acquire(key.as_str()) {
            Ok(d) => d,
            Err(_) => return Some(reject(StatusCode::SERVICE_UNAVAILABLE)),
        };
        if d.allowed {
            return None;
        }
        let seconds = d.retry_after.as_secs() + u64::from(d.retry_after.subsec_nanos() != 0);
        let mut response = reject(StatusCode::TOO_MANY_REQUESTS);
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, seconds.into());
        Some(response)
    }
}

fn reject<B: Default>(status: StatusCode) -> Response<B> {
    let mut response = Response::new(B::default());
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}

impl<S> Layer<S> for RateLimitLayer {
    type Service = RateLimit<S>;
    fn layer(&self, inner: S) -> Self::Service {
        RateLimit {
            inner,
            layer: self.clone(),
        }
    }
}

/// Wraps an HTTP service without consuming or buffering the request body.
#[derive(Clone)]
pub struct RateLimit<S> {
    inner: S,
    layer: RateLimitLayer,
}

impl<S, B, R> Service<Request<B>> for RateLimit<S>
where
    S: Service<Request<B>, Response = Response<R>>,
    R: Default,
{
    type Response = Response<R>;
    type Error = S::Error;
    type Future = Either<S::Future, Ready<Result<Self::Response, Self::Error>>>;
    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }
    fn call(&mut self, request: Request<B>) -> Self::Future {
        let (parts, body) = request.into_parts();
        if let Some(response) = self.layer.rejection(&parts) {
            return Either::Right(ready(Ok(response)));
        }
        Either::Left(self.inner.call(Request::from_parts(parts, body)))
    }
}
