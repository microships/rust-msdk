//! Load one MSA 0.4.0 snapshot at startup and share it across factories.
//!
//! ```
//! use rust_msdk::configs;
//! let app = configs::load("examples/users", "local")?;
//! let port = app.exit.get("userStore").unwrap();
//! assert_eq!(port.adapter.name, "sqlite");
//! assert_eq!(port.adapter.params.text("path"), Some("users.db"));
//! # Ok::<(), configs::Error>(())
//! ```
mod catalog;
mod inputs;

pub use inputs::Reference;
use serde::Deserialize;
use std::{collections::BTreeMap, env, fmt, fs, io::ErrorKind, path::Path};

#[derive(Debug)]
pub struct Error(String);
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

/// One side of the microship boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    Entry,
    Exit,
}

impl Zone {
    fn dir(self) -> &'static str {
        match self {
            Self::Entry => "entry",
            Self::Exit => "exit",
        }
    }
}

/// The application owns this snapshot. Share by reference or with an Arc.
pub struct Config {
    pub name: String,
    pub version: String,
    pub env: String,
    pub entry: Ports,
    pub exit: Ports,
    variables: BTreeMap<String, String>,
}

impl Config {
    /// Public file setting, without process overrides.
    pub fn variable(&self, name: &str) -> Option<&str> {
        self.variables.get(name).map(String::as_str)
    }
}

/// Read-only port index for one zone.
#[derive(Debug, Default)]
pub struct Ports(BTreeMap<String, Port>);
impl Ports {
    pub fn get(&self, key: &str) -> Option<&Port> {
        self.0.get(key)
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Identity is (zone, key). The contract names the required interface.
#[derive(Debug)]
pub struct Port {
    pub zone: Zone,
    pub key: String,
    pub contract: String,
    pub adapter: Adapter,
}

/// The plug selects this adapter. The application's factory constructs it.
#[derive(Debug)]
pub struct Adapter {
    pub name: String,
    pub params: Params,
}

/// Accessors return None on absence or type mismatch. Debug omits all values.
pub struct Params(toml::Table);
impl fmt::Debug for Params {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}

impl Params {
    /// Text can include resolved secrets. Avoid logging return values.
    pub fn text(&self, key: &str) -> Option<&str> {
        self.0.get(key)?.as_str()
    }
    pub fn integer(&self, key: &str) -> Option<i64> {
        self.0.get(key)?.as_integer()
    }
    pub fn boolean(&self, key: &str) -> Option<bool> {
        self.0.get(key)?.as_bool()
    }
    pub fn float(&self, key: &str) -> Option<f64> {
        self.0.get(key)?.as_float()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    name: String,
    version: String,
    msa: String,
    format: i64,
    env: Option<String>,
    #[serde(default)]
    commands: BTreeMap<String, String>,
}

fn valid_environment(env: &str) -> bool {
    matches!(env, "local" | "stage" | "production")
}

/// Load a project root containing .mship. An empty env uses MSA_ENV, then the
/// manifest's default, then local. References require [load_with_policy].
pub fn load(root: impl AsRef<Path>, env: &str) -> Result<Config, Error> {
    load_with_policy(root, env, |_| false)
}

/// Fresh literal-only load in the current directory. Share a [Config] for multiple factories.
pub fn load_ports(zone: Zone, env: &str) -> Result<Ports, Error> {
    let app = load(".", env)?;
    Ok(match zone {
        Zone::Entry => app.entry,
        Zone::Exit => app.exit,
    })
}

/// Validate both zones and authorize every reference before looking up any input.
/// Nothing is cached across calls.
pub fn load_with_policy(
    root: impl AsRef<Path>,
    env: &str,
    allow: impl Fn(&Reference) -> bool,
) -> Result<Config, Error> {
    let dir = root.as_ref().join(".mship");
    for old in [
        "configs",
        "env",
        "variables/prod.env",
        "config/entry/plugs/prod.toml",
        "config/exit/plugs/prod.toml",
    ] {
        let legacy_path = fs::symlink_metadata(dir.join(old));
        if !matches!(legacy_path, Err(e) if e.kind() == ErrorKind::NotFound) {
            return Err(Error("mixed or inaccessible MSA layout".into()));
        }
    }
    let m: Manifest = catalog::document(&dir, "mship.toml")?;
    if m.format != 3
        || m.msa != "0.4.0"
        || !catalog::identifier(&m.name)
        || m.version.trim().is_empty()
        || m.commands
            .iter()
            .any(|(k, v)| !catalog::identifier(k) || v.contains('\0'))
    {
        return Err(Error(
            "invalid manifest or unsupported MSA edition/format".into(),
        ));
    }
    if m.env
        .as_deref()
        .is_some_and(|e| !e.is_empty() && !valid_environment(e))
    {
        return Err(Error("invalid default environment".into()));
    }
    let selected = if env.is_empty() {
        match env::var("MSA_ENV") {
            Ok(s) => s,
            Err(env::VarError::NotPresent) => String::new(),
            Err(_) => return Err(Error("invalid MSA_ENV".into())),
        }
    } else {
        env.to_owned()
    };
    let env = if selected.is_empty() {
        m.env
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "local".into())
    } else {
        selected
    };
    if !valid_environment(&env) {
        return Err(Error("expected local, stage or production".into()));
    }
    let mut app = Config {
        name: m.name,
        version: m.version,
        variables: inputs::settings(&dir, "variables", &env)?,
        env,
        entry: Ports::default(),
        exit: Ports::default(),
    };
    let mut refs = Vec::new();
    app.entry = catalog::bind(&dir, Zone::Entry, &app, &mut refs)?;
    app.exit = catalog::bind(&dir, Zone::Exit, &app, &mut refs)?;
    inputs::resolve(&dir, &mut app, refs, allow)?;
    Ok(app)
}
