//! Simulate a replay-safe read without sending requests.
use http::{Response, StatusCode};
use rust_msdk::{
    adapters::http::retry as http_retry,
    components::flow::{
        retry::{self, Policy},
        timeout,
    },
};
use serde::Deserialize;
use std::{future::ready, io, time::Duration};

#[derive(Deserialize)]
struct Settings {
    max_retries: u32,
    backoff: String,
    initial_ms: u32,
    max_delay_ms: u32,
    jitter: bool,
    statuses: Vec<u16>,
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cfg: Settings = serde_json::from_slice(&std::fs::read("examples/retry/policy.json")?)?;
    if cfg.initial_ms == 0 || cfg.initial_ms > cfg.max_delay_ms {
        return Err("expected 0 < initial_ms <= max_delay_ms".into());
    }
    let initial = Duration::from_millis(cfg.initial_ms.into());
    let cap = Duration::from_millis(cfg.max_delay_ms.into());
    let mut backoff: Box<dyn Fn(u32) -> Duration> = match cfg.backoff.as_str() {
        "linear" => Box::new(retry::linear(initial, cap)),
        "exponential" => Box::new(retry::exponential(initial, cap)),
        _ => return Err("unknown backoff".into()),
    };
    if cfg.jitter {
        backoff = Box::new(retry::full_jitter(backoff));
    }
    let policy = Policy::new(cfg.max_retries, backoff);
    let statuses = cfg
        .statuses
        .into_iter()
        .map(StatusCode::from_u16)
        .collect::<Result<Vec<_>, _>>()?;
    let budget = timeout::Policy::new(Duration::from_secs(5))?;
    let mut calls = 0;
    let operation = http_retry::run(
        &policy,
        &statuses,
        |err: &io::Error| err.kind() == io::ErrorKind::TimedOut,
        || {
            calls += 1;
            if calls == 1 {
                println!("transport error");
                return ready(Err(io::ErrorKind::TimedOut.into()));
            }
            let status = if calls == 2 {
                StatusCode::SERVICE_UNAVAILABLE
            } else {
                StatusCode::OK
            };
            println!("HTTP {}", status.as_u16());
            let mut response = Response::new(());
            *response.status_mut() = status;
            ready(Ok(response))
        },
    );
    let response = budget.run(operation).await??;
    println!("calls={calls} final={}", response.status().as_u16());
    Ok(())
}
