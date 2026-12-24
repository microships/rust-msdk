//! Demonstrate application-owned construction without opening a database.
use rust_msdk::configs::{self, Ports};

// A real factory could return a concrete implementation of the UserStore trait.
enum StorePlan<'a> {
    Memory,
    Sqlite(&'a str),
}

fn user_store(exits: &Ports) -> Result<StorePlan<'_>, &'static str> {
    let port = exits
        .get("userStore")
        .filter(|p| p.contract == "UserStore")
        .ok_or("expected exit.userStore implementing UserStore")?;
    match port.adapter.name.as_str() {
        "memory" => Ok(StorePlan::Memory),
        "sqlite" => port
            .adapter
            .params
            .text("path")
            .filter(|s| !s.is_empty())
            .map(StorePlan::Sqlite)
            .ok_or("sqlite requires a path"),
        _ => Err("unsupported userStore adapter"),
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let app = configs::load("examples/users", "")?;
    let driver = match user_store(&app.exit)? {
        StorePlan::Memory => "memory",
        StorePlan::Sqlite(_path) => "sqlite",
    };
    println!("{} / exit.userStore -> {driver}", app.env);
    Ok(())
}
