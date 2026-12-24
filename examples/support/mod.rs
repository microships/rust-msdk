//! Translate the example application's variables into a rate limit policy.
use rust_msdk::{components::flow::ratelimit::Policy, configs::Config};
use std::{env, time::Duration};

pub fn setting(app: &Config, name: &str) -> Result<usize, String> {
    let invalid = || format!("{name} must be a positive integer");
    let value = match env::var(name) {
        Ok(raw) => raw.parse().ok(),
        Err(env::VarError::NotPresent) => app.variable(name).and_then(|raw| raw.parse().ok()),
        Err(_) => None,
    };
    value.filter(|&n| n > 0).ok_or_else(invalid)
}

pub fn read_user_limit(app: &Config) -> Result<Policy, String> {
    let ms = setting(app, "READ_USER_WINDOW_MS")? as u64;
    if ms > i64::MAX as u64 / 1_000_000 {
        return Err("READ_USER_WINDOW_MS out of range".into());
    }
    Ok(Policy {
        limit: setting(app, "READ_USER_LIMIT")?,
        window: Duration::from_millis(ms),
        max_keys: setting(app, "READ_USER_MAX_KEYS")?,
    })
}
