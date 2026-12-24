//! Apply one configured policy to two independent calls.
use rust_msdk::{components::flow::timeout::Policy, configs};
use std::{env, time::Duration};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let app = configs::load("examples/users", "")?;
    let ms = match env::var("READ_USER_TIMEOUT_MS") {
        Ok(raw) => raw.parse::<u32>()?,
        Err(env::VarError::NotPresent) => app
            .variable("READ_USER_TIMEOUT_MS")
            .ok_or("missing READ_USER_TIMEOUT_MS")?
            .parse()?,
        Err(e) => return Err(e.into()),
    };
    let policy = Policy::new(Duration::from_millis(ms.into()))?;
    for delay in [10, 300] {
        let result = policy
            .run(async {
                tokio::time::sleep(Duration::from_millis(delay)).await;
                "ok"
            })
            .await;
        println!(
            "work={delay}ms budget={ms}ms {}",
            result.unwrap_or("timeout")
        );
    }
    Ok(())
}
