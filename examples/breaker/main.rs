//! Simulate calls to a single dependency without a network connection.
use http::{Response, StatusCode};
use rust_msdk::{
    adapters::http::CircuitBreaker,
    components::flow::circuit_breaker::{Breaker, Error, Policy, State},
};
use serde::Deserialize;
use std::{convert::Infallible, future::ready, sync::Arc, time::Duration};

#[derive(Deserialize)]
struct Settings {
    failure_threshold: usize,
    window_ms: u32,
    open_for_ms: u32,
    statuses: Vec<u16>,
}

fn label(state: State) -> &'static str {
    match state {
        State::Closed => "closed",
        State::Open => "open",
        State::HalfOpen => "half-open",
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cfg: Settings = serde_json::from_slice(&std::fs::read("examples/breaker/policy.json")?)?;
    let p = Policy {
        failure_threshold: cfg.failure_threshold,
        window: Duration::from_millis(cfg.window_ms.into()),
        open_for: Duration::from_millis(cfg.open_for_ms.into()),
    };
    let breaker = Arc::new(Breaker::new(p)?);
    let statuses = cfg
        .statuses
        .into_iter()
        .map(StatusCode::from_u16)
        .collect::<Result<Vec<_>, _>>()?;
    let breaker_http = CircuitBreaker::<Infallible>::new(breaker.clone(), statuses);
    for (i, status) in [503, 400, 502, 200, 503, 200, 200].into_iter().enumerate() {
        if i == 4 || i == 6 {
            tokio::time::sleep(p.open_for).await
        }
        let before = label(breaker.state());
        let result = breaker_http
            .run(|| ready(Ok(Response::builder().status(status).body(()).unwrap())))
            .await;
        match result {
            Ok(response) => println!(
                "{before} {} -> {}",
                response.status().as_u16(),
                label(breaker.state())
            ),
            Err(Error::Open) => println!("{before} blocked"),
            Err(Error::Operation(never)) => match never {},
        }
    }
    Ok(())
}
