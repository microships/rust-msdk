//! Exercise an HTTP policy without starting a server.
use http::{Request, Response};
use rust_msdk::{
    adapters::http::{
        keygen::{self, Attributes},
        middleware::RateLimitLayer,
    },
    components::{
        flow::ratelimit::{Limiter, Policy},
        key::{Generator, KeySpec},
    },
};
use std::{convert::Infallible, sync::Arc, time::Duration};
use tower::{Layer, ServiceExt, service_fn};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let raw = std::fs::read("examples/http_key/key.json")?;
    let spec: KeySpec = serde_json::from_slice(&raw)?;
    let generator = Generator::new(&spec, &keygen::sources())?;
    let limiter = Limiter::new(Policy {
        limit: 1,
        window: Duration::from_secs(60),
        max_keys: 100,
    })?;
    let service = RateLimitLayer::new(Arc::new(limiter), generator).layer(service_fn(
        |_: Request<()>| async {
            Ok::<_, Infallible>(Response::builder().status(204).body(()).unwrap())
        },
    ));
    for device in ["phone", "phone", "desktop"] {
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
