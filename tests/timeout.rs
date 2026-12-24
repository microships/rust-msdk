#![cfg(feature = "tokio")]

use rust_msdk::components::flow::timeout::{InvalidDuration, Policy};
use std::{future::pending, time::Duration};
use tokio::time::{Instant, sleep};

#[test]
fn valid_policy() {
    assert_eq!(Policy::new(Duration::ZERO), Err(InvalidDuration));
    assert_eq!(
        Policy::new(Duration::from_secs(2)).unwrap().duration(),
        Duration::from_secs(2)
    );
}

#[tokio::test(start_paused = true)]
async fn fresh_budget_and_operation_errors() {
    let policy = Policy::new(Duration::from_secs(1)).unwrap();
    for _ in 0..2 {
        let value = policy
            .run(async {
                sleep(Duration::from_millis(750)).await;
                42
            })
            .await;
        assert_eq!(value.unwrap(), 42);
    }
    let result = policy
        .run(async { Err::<(), _>("store unavailable") })
        .await;
    assert_eq!(result.unwrap(), Err("store unavailable"));
}

#[tokio::test(start_paused = true)]
async fn earlier_deadline_wins() {
    let short = Policy::new(Duration::from_millis(100)).unwrap();
    let long = Policy::new(Duration::from_secs(1)).unwrap();
    let start = Instant::now();
    assert!(short.run(long.run(pending::<()>())).await.is_err());
    assert_eq!(start.elapsed(), short.duration());
    let start = Instant::now();
    assert!(long.run(short.run(pending::<()>())).await.unwrap().is_err());
    assert_eq!(start.elapsed(), short.duration());
}

#[tokio::test(start_paused = true)]
async fn cancellation_drops_the_operation() {
    use std::sync::Arc;
    let policy = Policy::new(Duration::from_secs(1)).unwrap();
    let resource = Arc::new(());
    let operation = |handle: Arc<()>| async move {
        pending::<()>().await;
        drop(handle)
    };
    let task = tokio::spawn(policy.run(operation(Arc::clone(&resource))));
    tokio::task::yield_now().await;
    assert_eq!(Arc::strong_count(&resource), 2);
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    assert_eq!(Arc::strong_count(&resource), 1);
    assert!(policy.run(operation(Arc::clone(&resource))).await.is_err());
    assert_eq!(Arc::strong_count(&resource), 1);
}

#[cfg(feature = "http")]
#[tokio::test(start_paused = true)]
async fn http_deadline_discards_late_response_and_preserves_errors() {
    use http::{Request, Response};
    use rust_msdk::adapters::http::middleware::TimeoutLayer;
    use tower::{Layer, ServiceExt, service_fn};
    let policy = Policy::new(Duration::from_secs(1)).unwrap();
    let service = TimeoutLayer::new(policy).layer(service_fn(|r: Request<()>| async move {
        match r.uri().path() {
            "/slow" => sleep(Duration::from_secs(2)).await,
            "/error" => return Err("unavailable"),
            _ => {}
        }
        Ok(Response::builder()
            .status(201)
            .header("X-Result", "ok")
            .body("created".to_string())
            .unwrap())
    }));
    let call = |path: &str| {
        service
            .clone()
            .oneshot(Request::get(path).body(()).unwrap())
    };
    let fast = call("/fast").await.unwrap();
    assert_eq!(fast.status(), 201);
    assert_eq!(fast.body(), "created");
    assert_eq!(fast.headers()["x-result"], "ok");
    assert_eq!(call("/error").await.unwrap_err(), "unavailable");
    let start = Instant::now();
    let slow = call("/slow").await.unwrap();
    assert_eq!(start.elapsed(), policy.duration());
    assert_eq!(slow.status(), 503);
    assert_eq!(slow.headers()["cache-control"], "no-store");
    assert!(slow.body().is_empty());
}
