use rust_msdk::components::flow::circuit_breaker::{Breaker, Error, Policy, State};
use std::{future::ready, time::Duration};

const POLICY: Policy = Policy {
    failure_threshold: 2,
    window: Duration::from_secs(10),
    open_for: Duration::from_secs(3),
};

async fn call(b: &Breaker, result: Result<(), &'static str>) -> Result<(), Error<&'static str>> {
    b.run(|| ready(result), |e| *e == "failed").await
}

#[test]
fn invalid_policy() {
    for p in [
        Policy {
            failure_threshold: 0,
            ..POLICY
        },
        Policy {
            window: Duration::ZERO,
            ..POLICY
        },
        Policy {
            open_for: Duration::ZERO,
            ..POLICY
        },
    ] {
        assert!(Breaker::new(p).is_err());
    }
}

#[tokio::test]
async fn blocks_before_calling_factory() {
    let b = Breaker::new(POLICY).unwrap();
    for _ in 0..2 {
        assert_eq!(
            call(&b, Err("failed")).await,
            Err(Error::Operation("failed"))
        )
    }
    assert_eq!(b.state(), State::Open);
    let mut called = false;
    let result = b
        .run(
            || {
                called = true;
                ready(Ok::<_, ()>(42))
            },
            |_| false,
        )
        .await;
    assert_eq!(result, Err(Error::Open));
    assert!(!called);
}

#[cfg(feature = "tokio")]
mod timed {
    use super::*;
    use std::sync::Arc;
    use tokio::time::{advance, sleep};
    #[tokio::test(start_paused = true)]
    async fn window_and_fixed_recovery() {
        let b = Breaker::new(POLICY).unwrap();
        let _ = call(&b, Err("failed")).await;
        advance(POLICY.window).await;
        let _ = call(&b, Err("failed")).await;
        assert_eq!(b.state(), State::Closed);
        call(&b, Ok(())).await.unwrap();
        let _ = call(&b, Err("ignored")).await;
        assert_eq!(
            call(&b, Err("failed")).await,
            Err(Error::Operation("failed"))
        );
        assert_eq!(b.state(), State::Open);
        for _ in 0..3 {
            advance(POLICY.open_for - Duration::from_nanos(1)).await;
            assert_eq!(call(&b, Ok(())).await, Err(Error::Open));
            advance(Duration::from_nanos(1)).await;
            assert_eq!(b.state(), State::HalfOpen);
            let _ = call(&b, Err("failed")).await;
            assert_eq!(b.state(), State::Open);
        }
        advance(POLICY.open_for).await;
        let _ = call(&b, Err("ignored")).await;
        assert_eq!(b.state(), State::HalfOpen);
        call(&b, Ok(())).await.unwrap();
        let _ = call(&b, Err("failed")).await;
        assert_eq!(b.state(), State::Closed);
    }

    #[tokio::test(start_paused = true)]
    async fn single_probe_and_stale_completion() {
        let b = Arc::new(
            Breaker::new(Policy {
                failure_threshold: 1,
                ..POLICY
            })
            .unwrap(),
        );
        let start = |seconds, result: Result<(), &'static str>| {
            let b = Arc::clone(&b);
            tokio::spawn(async move {
                b.run(
                    || async move {
                        sleep(Duration::from_secs(seconds)).await;
                        result
                    },
                    |_| true,
                )
                .await
            })
        };
        let old = start(5, Err("late"));
        tokio::task::yield_now().await;
        let _ = call(&b, Err("failed")).await;
        advance(POLICY.open_for).await;
        let probe = start(1, Ok(()));
        tokio::task::yield_now().await;
        let mut calls = tokio::task::JoinSet::new();
        for _ in 0..32 {
            let b = Arc::clone(&b);
            calls.spawn(async move { call(&b, Ok(())).await });
        }
        while let Some(r) = calls.join_next().await {
            assert_eq!(r.unwrap(), Err(Error::Open))
        }
        probe.await.unwrap().unwrap();
        assert_eq!(b.state(), State::Closed);
        assert_eq!(old.await.unwrap(), Err(Error::Operation("late")));
        assert_eq!(b.state(), State::Closed);
    }

    #[tokio::test(start_paused = true)]
    async fn dropping_a_probe_releases_its_slot() {
        let b = Breaker::new(Policy {
            failure_threshold: 1,
            ..POLICY
        })
        .unwrap();
        let _ = call(&b, Err("failed")).await;
        advance(POLICY.open_for).await;
        let probe = b.run(std::future::pending::<Result<(), ()>>, |_| true);
        assert!(
            tokio::time::timeout(Duration::from_millis(50), probe)
                .await
                .is_err()
        );
        assert_eq!(b.state(), State::HalfOpen);
        call(&b, Ok(())).await.unwrap();
        assert_eq!(b.state(), State::Closed);
    }
}

#[cfg(feature = "http")]
#[tokio::test]
async fn http_counts_selected_failures_and_preserves_response() {
    use http::{Response, StatusCode};
    use rust_msdk::adapters::http::circuit_breaker;
    let b = Breaker::new(POLICY).unwrap();
    let send = |result| {
        circuit_breaker::run(
            &b,
            &[StatusCode::SERVICE_UNAVAILABLE],
            |e| *e == "transport",
            move || ready(result),
        )
    };
    for code in [400, 500] {
        send(Ok(Response::builder().status(code).body("other").unwrap()))
            .await
            .unwrap();
    }
    let _ = send(Err("ignored")).await;
    assert_eq!(
        send(Err("transport")).await.unwrap_err(),
        Error::Operation("transport")
    );
    assert_eq!(b.state(), State::Closed);
    let response = send(Ok(Response::builder().status(503).body("busy").unwrap()))
        .await
        .unwrap();
    assert_eq!(response.status(), 503);
    assert_eq!(response.body(), &"busy");
    assert_eq!(b.state(), State::Open);
    assert_eq!(
        send(Ok(Response::new("ok"))).await.unwrap_err(),
        Error::Open
    );
}

#[cfg(feature = "tokio")]
#[tokio::test(start_paused = true)]
async fn retry_stops_when_the_circuit_opens() {
    use rust_msdk::components::flow::retry;
    use std::cell::Cell;
    let b = Breaker::new(POLICY).unwrap();
    let policy = retry::Policy::new(5, |_| Duration::from_millis(10));
    let calls = Cell::new(0);
    let attempts = Cell::new(0);
    let result = policy
        .run(
            || {
                attempts.set(attempts.get() + 1);
                b.run(
                    || {
                        calls.set(calls.get() + 1);
                        ready(Err::<(), _>("transport"))
                    },
                    |_| true,
                )
            },
            |err| matches!(err, Error::Operation("transport")),
        )
        .await;
    assert_eq!(result, Err(Error::Open));
    assert_eq!(attempts.get(), 3);
    assert_eq!(calls.get(), 2);
}
