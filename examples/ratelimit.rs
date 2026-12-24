//! Example of an application-owned policy loaded once from public engine settings.
mod support;
use rust_msdk::{components::flow::ratelimit::Limiter, configs};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let app = configs::load("examples/users", "")?;
    let read_user = Limiter::new(support::read_user_limit(&app)?)?;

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
