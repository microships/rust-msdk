#![cfg(feature = "tokio")]
use rust_msdk::components::flow::{
    retry::{Policy, exponential, full_jitter, linear},
    timeout,
};
use std::{future::ready, time::Duration};
use tokio::time::Instant;

fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

#[test]
fn backoffs() {
    let line = linear(ms(100), ms(550));
    let exp = exponential(ms(100), ms(550));
    for (n, (a, b)) in [
        (0, 0),
        (100, 100),
        (200, 200),
        (300, 400),
        (400, 550),
        (500, 550),
        (550, 550),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(line(n as u32), ms(a));
        assert_eq!(exp(n as u32), ms(b));
    }
    let huge = exponential(Duration::from_nanos(1), Duration::MAX);
    assert_eq!(huge(u32::MAX), Duration::MAX);
    assert_eq!(
        linear(Duration::MAX / 2, Duration::MAX)(u32::MAX),
        Duration::MAX
    );
    let jitter = full_jitter(huge);
    assert_eq!(jitter(0), Duration::ZERO);
    for n in 1..=100 {
        assert!(jitter(n) < huge(n));
    }
}

#[tokio::test(start_paused = true)]
async fn select_errors_and_stop_on_exhaustion() {
    let p = Policy::new(3, exponential(ms(100), ms(1000)));
    for (events, expected, elapsed) in [
        (vec![Ok(42)], Ok(42), 0),
        (
            vec![Err("temporary"), Err("temporary"), Ok(42)],
            Ok(42),
            300,
        ),
        (
            vec![Err("temporary"), Err("permanent")],
            Err("permanent"),
            100,
        ),
        (vec![Err("temporary"); 4], Err("temporary"), 700),
    ] {
        let start = Instant::now();
        let mut events = events.into_iter();
        let result = p
            .run(|| ready(events.next().unwrap()), |err| *err == "temporary")
            .await;
        assert_eq!(result, expected);
        assert_eq!(events.len(), 0);
        assert_eq!(start.elapsed(), ms(elapsed));
    }
}

#[tokio::test(start_paused = true)]
async fn custom_and_zero_retries() {
    for retries in [0, 2] {
        let p = Policy::new(retries, |n| ms(u64::from(n * n) * 1000));
        let start = Instant::now();
        let mut calls = 0;
        let result = p
            .run(
                || {
                    calls += 1;
                    ready(Err::<(), _>("retry"))
                },
                |_| true,
            )
            .await;
        assert_eq!(result, Err("retry"));
        assert_eq!(calls, retries + 1);
        assert_eq!(start.elapsed(), if retries == 0 { ms(0) } else { ms(5000) });
    }
}

#[tokio::test(start_paused = true)]
async fn cancel_during_backoff() {
    let p = Policy::new(3, linear(ms(1000), ms(5000)));
    let budget = timeout::Policy::new(ms(200)).unwrap();
    let start = Instant::now();
    let mut calls = 0;
    let result = budget
        .run(p.run(
            || {
                calls += 1;
                ready(Err::<(), _>("busy"))
            },
            |_| true,
        ))
        .await;
    assert!(result.is_err());
    assert_eq!(calls, 1);
    assert_eq!(start.elapsed(), ms(200));
}

#[cfg(feature = "http")]
mod http_tests {
    use super::*;
    use http::{Response, StatusCode, header};
    use rust_msdk::adapters::http::retry;
    use std::sync::Arc;

    #[tokio::test(start_paused = true)]
    async fn status_and_transport() {
        let p = Policy::new(3, linear(ms(100), ms(1000)));
        let statuses = [
            StatusCode::TOO_MANY_REQUESTS,
            StatusCode::SERVICE_UNAVAILABLE,
        ];
        let start = Instant::now();
        let resource = Arc::new(());
        let mut calls = 0;
        let result = retry::run(
            &p,
            &statuses,
            |err| *err == "temporary",
            || {
                calls += 1;
                assert_eq!(Arc::strong_count(&resource), 1);
                let (status, hint) = match calls {
                    1 => return ready(Err("temporary")),
                    2 => (429, "2"),
                    3 => (503, "invalid"),
                    _ => (200, "0"),
                };
                ready(Ok(Response::builder()
                    .status(status)
                    .header(header::RETRY_AFTER, hint)
                    .body(resource.clone())
                    .unwrap()))
            },
        )
        .await
        .unwrap();
        assert_eq!(result.status(), 200);
        assert_eq!(Arc::strong_count(&resource), 2);
        assert_eq!(calls, 4);
        assert_eq!(start.elapsed(), ms(2400));
    }

    #[tokio::test(start_paused = true)]
    async fn final_response_and_unselected_errors() {
        let p = Policy::new(1, linear(ms(1000), ms(1000)));
        let statuses = [StatusCode::SERVICE_UNAVAILABLE];
        for (code, want_calls, elapsed) in [(400, 1, 0), (503, 2, 1000)] {
            let start = Instant::now();
            let mut calls = 0;
            let resp = retry::run(
                &p,
                &statuses,
                |_: &()| false,
                || {
                    calls += 1;
                    ready(Ok(Response::builder()
                        .status(code)
                        .header(header::RETRY_AFTER, "0")
                        .body("last")
                        .unwrap()))
                },
            )
            .await
            .unwrap();
            assert_eq!(resp.status(), code);
            assert_eq!(resp.body(), &"last");
            assert_eq!(calls, want_calls);
            assert_eq!(start.elapsed(), ms(elapsed));
        }
        let mut calls = 0;
        let err = retry::run(
            &p,
            &statuses,
            |_| false,
            || {
                calls += 1;
                ready(Err::<Response<()>, _>("permanent"))
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err, "permanent");
        assert_eq!(calls, 1);
    }
}
