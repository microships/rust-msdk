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
