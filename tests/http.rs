#![cfg(feature = "http")]
use http::{Request, Response};
use rust_msdk::{
    adapters::http::{
        keygen::{self, Attributes},
        middleware::RateLimitLayer,
    },
    components::{
        flow::ratelimit::{Limiter, Policy},
        key::{Field, Generator, KeyGenerator},
    },
};
use std::{convert::Infallible, net::SocketAddr, sync::Arc, time::Duration};
use tower::{Layer, ServiceExt, service_fn};

#[tokio::test]
async fn http_admission() {
    // With HTTP alone the limiter uses std::time::Instant, which cannot be paused.
    #[cfg(feature = "tokio")]
    tokio::time::pause();
    let window = Duration::from_millis(1500);
    let spec = [
        Field::new("user", "subject"),
        Field::new("device", "device_id"),
    ];
    let g = Generator::new(&spec, &keygen::sources()).unwrap();
    let limiter = Limiter::new(Policy {
        limit: 1,
        window,
        max_keys: 3,
    })
    .unwrap();
    let service = RateLimitLayer::new(Arc::new(limiter), g).layer(service_fn(
        |r: Request<String>| async move {
            assert_eq!(r.body(), "payload");
            Ok::<_, Infallible>(Response::builder().status(204).body(String::new()).unwrap())
        },
    ));
    let call = |user: &str, device: &str| {
        let request = Request::post("/users?x=untrusted")
            .header("X-User-ID", "other")
            .header("X-Device-ID", "other")
            .extension(Attributes {
                subject: user.into(),
                device_id: device.into(),
                ..Attributes::default()
            })
            .body("payload".to_string())
            .unwrap();
        service.clone().oneshot(request)
    };
    for (user, device, status) in [
        ("", "phone", 400),
        ("a", "", 400),
        ("a", "phone", 204),
        ("a", "phone", 429),
        ("a", "desktop", 204),
        ("b", "phone", 204),
        ("c", "phone", 503),
    ] {
        let res = call(user, device).await.unwrap();
        assert_eq!(res.status(), status);
        if status != 204 {
            assert_eq!(res.headers()["cache-control"], "no-store");
            assert!(res.body().is_empty())
        }
        if status == 429 {
            assert_eq!(res.headers()["retry-after"], "2")
        }
    }
    tokio::time::sleep(window).await;
    assert_eq!(call("c", "phone").await.unwrap().status(), 204);
}

#[test]
fn http_sources() {
    let mut sources = keygen::sources();
    sources.insert("custom".into(), Arc::new(|_| Some("tenant".to_owned())));
    let spec = [
        Field::new("peer", "remote_ip"),
        Field::new("operation", "route"),
        Field::new("method", "method"),
        Field::new("org", "custom"),
    ];
    let g = Generator::new(&spec, &sources).unwrap();
    let (mut parts, _) = Request::get("/users/123?ignored=true")
        .header("X-Forwarded-For", "192.0.2.2")
        .extension(Attributes {
            route: "readUser".into(),
            ..Attributes::default()
        })
        .extension("[::ffff:192.0.2.1]:5000".parse::<SocketAddr>().unwrap())
        .body(())
        .unwrap()
        .into_parts();
    assert_eq!(
        g.generate(&parts).unwrap().as_str(),
        r#"["192.0.2.1","readUser","GET","tenant"]"#
    );
    parts.extensions.remove::<SocketAddr>();
    assert!(g.generate(&parts).is_err());
}

#[test]
fn presets_use_verified_attributes_and_the_tcp_peer() {
    let (mut parts, _) = Request::get("/")
        .header("X-User-ID", "untrusted")
        .extension("192.0.2.7:1234".parse::<SocketAddr>().unwrap())
        .body(())
        .unwrap()
        .into_parts();
    assert!(keygen::by_subject().generate(&parts).is_err());
    parts.extensions.insert(Attributes {
        subject: "42".into(),
        device_id: "phone".into(),
        ..Attributes::default()
    });
    for (generator, expected) in [
        (keygen::by_subject(), r#"["42"]"#),
        (keygen::by_subject_and_device(), r#"["42","phone"]"#),
        (keygen::by_remote_ip(), r#"["192.0.2.7"]"#),
    ] {
        assert_eq!(generator.generate(&parts).unwrap().as_str(), expected);
    }
}

#[tokio::test]
async fn reusable_http_breaker_classifies_selected_errors() {
    use rust_msdk::{adapters::http::CircuitBreaker, components::flow::circuit_breaker as cb};
    use std::{future::ready, io};
    let breaker = cb::Breaker::new(cb::Policy {
        failure_threshold: 1,
        window: Duration::from_secs(60),
        open_for: Duration::from_secs(60),
    })
    .unwrap();
    let protect = CircuitBreaker::new(breaker, [])
        .on_error(|err: &io::Error| err.kind() == io::ErrorKind::TimedOut);
    let send = |kind| ready(Err::<Response<()>, _>(io::Error::from(kind)));
    for kind in [io::ErrorKind::NotFound, io::ErrorKind::TimedOut] {
        assert!(
            matches!(protect.run(|| send(kind)).await, Err(cb::Error::Operation(e)) if e.kind()==kind)
        );
    }
    assert!(matches!(
        protect.run(|| ready(Ok(Response::new(())))).await,
        Err(cb::Error::Open)
    ));
}

#[cfg(feature = "tokio")]
#[tokio::test(start_paused = true)]
async fn retry_stops_at_shared_http_breaker() {
    use rust_msdk::{
        adapters::http::{CircuitBreaker, Retry},
        components::flow::{circuit_breaker as cb, retry},
    };
    use std::{cell::Cell, future::ready};
    let breaker = cb::Breaker::new(cb::Policy {
        failure_threshold: 2,
        window: Duration::from_secs(60),
        open_for: Duration::from_secs(60),
    })
    .unwrap();
    let statuses = [http::StatusCode::SERVICE_UNAVAILABLE];
    let protect = CircuitBreaker::<Infallible>::new(breaker, statuses);
    let policy = retry::Policy::new(4, |_| Duration::ZERO);
    let retry_http = Retry::new(policy, statuses);
    let calls = Cell::new(0);
    let send = || {
        calls.set(calls.get() + 1);
        ready(Ok(Response::builder().status(503).body(()).unwrap()))
    };
    for _ in 0..2 {
        let result = retry_http.run(|| protect.run(send)).await;
        assert!(matches!(result, Err(cb::Error::Open)));
        assert_eq!(calls.get(), 2);
    }
}

#[cfg(feature = "tokio")]
#[tokio::test(start_paused = true)]
async fn admission_precedes_timeout_across_clones() {
    use rust_msdk::{adapters::http::TimeoutLayer, components::flow::timeout};
    let limiter = Limiter::new(Policy {
        limit: 1,
        window: Duration::from_secs(60),
        max_keys: 5,
    })
    .unwrap();
    let budget = timeout::Policy::new(Duration::from_secs(1)).unwrap();
    let limit = RateLimitLayer::new(limiter.into(), keygen::by_subject());
    let service = tower::ServiceBuilder::new()
        .layer(limit)
        .layer(TimeoutLayer::new(budget))
        .service(service_fn(|_: Request<()>| async {
            tokio::time::sleep(Duration::from_secs(5)).await;
            Ok::<_, Infallible>(Response::new(()))
        }));
    for status in [503, 429] {
        let request = Request::get("/")
            .extension(Attributes {
                subject: "42".into(),
                ..Attributes::default()
            })
            .body(())
            .unwrap();
        assert_eq!(
            service.clone().oneshot(request).await.unwrap().status(),
            status
        );
    }
}
