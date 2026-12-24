//! Example of an application-owned policy loaded once from public engine settings.
use rust_msdk::{
    components::flow::ratelimit::{Limiter, Policy},
    configs::{self, Config},
};
use std::{env, time::Duration};

fn setting(app: &Config, name: &str) -> Result<usize, String> {
    let invalid = || format!("{name} must be a positive integer");
    let value = match env::var(name) {
        Ok(raw) => raw.parse().ok(),
        Err(env::VarError::NotPresent) => app.variable(name).and_then(|raw| raw.parse().ok()),
        Err(_) => None,
    };
    value.filter(|&n| n > 0).ok_or_else(invalid)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let app = configs::load("examples/users", "")?;
    let ms = setting(&app, "READ_USER_WINDOW_MS")? as u64;
    if ms > i64::MAX as u64 / 1_000_000 {
        return Err("READ_USER_WINDOW_MS out of range".into());
    }
    let read_user = Limiter::new(Policy {
        limit: setting(&app, "READ_USER_LIMIT")?,
        window: Duration::from_millis(ms),
        max_keys: setting(&app, "READ_USER_MAX_KEYS")?,
    })?;

    // Derive a key from the authenticated caller on each request.
    for key in ["user:42", "user:42", "user:42", "user:7"] {
        let decision = read_user.try_acquire(key)?;
        println!(
            "{key} allowed={} remaining={}",
            decision.allowed, decision.remaining
        );
    }
    Ok(())
}
