//! Exercise an HTTP policy without starting a server.
#[path = "../support/mod.rs"]
mod support;
use http::{Request, Response};
use rust_msdk::{
    adapters::http::{
        RateLimitLayer,
        keygen::{self, Attributes},
    },
    components::{
        flow::ratelimit::Limiter,
        key::{Generator, KeySpec},
    },
    configs,
};
use std::convert::Infallible;
use tower::{ServiceBuilder, ServiceExt, service_fn};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let raw = std::fs::read("examples/http_key/key.json")?;
    let spec: KeySpec = serde_json::from_slice(&raw)?;
    let generator = Generator::new(&spec, &keygen::sources())?;
    let app = configs::load("examples/users", "")?;
    let limiter = Limiter::new(support::read_user_limit(&app)?)?;
    let limit = RateLimitLayer::new(limiter.into(), generator);
    let stack = ServiceBuilder::new().layer(limit);
    #[cfg(feature = "tokio")]
    let stack = {
        use rust_msdk::{adapters::http::TimeoutLayer, components::flow::timeout};
        let ms = support::setting(&app, "READ_USER_TIMEOUT_MS")? as u64;
        let budget = timeout::Policy::new(std::time::Duration::from_millis(ms))?;
        stack.layer(TimeoutLayer::new(budget))
    };
    let service = stack.service(service_fn(|_: Request<()>| async {
        Ok::<_, Infallible>(Response::builder().status(204).body(()).unwrap())
    }));
    for device in ["phone", "phone", "phone", "desktop"] {
        // Simulate attributes supplied by authentication and routing middleware.
        let req = Request::get("/users/me")
            .extension(Attributes {
                subject: "42".into(),
                device_id: device.into(),
                route: "readUser".into(),
            })
            .body(())?;
        let res = service.clone().oneshot(req).await?;
        println!("{device} {}", res.status().as_u16());
    }
    Ok(())
}
