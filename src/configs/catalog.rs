use super::{Adapter, Config, Error, Params, Port, Ports, Reference, Zone, inputs::variable};
use serde::{Deserialize, de::DeserializeOwned};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};
use toml::{Table, Value};

pub(super) fn identifier(s: &str) -> bool {
    s.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}
fn distinct(names: &[String]) -> bool {
    let mut seen = BTreeSet::new();
    !names.is_empty() && names.iter().all(|s| identifier(s) && seen.insert(s))
}

// Raw TOML diagnostics can contain credentials. Only return file context.
pub(super) fn document<T: DeserializeOwned>(dir: &Path, file: &str) -> Result<T, Error> {
    let data =
        fs::read_to_string(dir.join(file)).map_err(|_| Error(format!("cannot read {file}")))?;
    toml::from_str(&data).map_err(|_| Error(format!("invalid TOML or schema in {file}")))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Declaration {
    contract: String,
    #[serde(rename = "description")]
    _description: Option<String>,
    transport: Option<String>,
    operations: Option<Vec<String>>,
    method: Option<String>,
    path: Option<String>,
    open: Option<bool>,
    query: Option<Vec<String>>,
    body: Option<Vec<String>>,
}

impl Declaration {
    fn valid(&self, zone: Zone) -> bool {
        if !identifier(&self.contract) {
            return false;
        }
        let http = self.method.is_some()
            || self.path.is_some()
            || self.open.is_some()
            || self.query.is_some()
            || self.body.is_some();
        match zone {
            Zone::Exit => {
                !http
                    && self.transport.is_none()
                    && self.operations.as_deref().is_some_and(distinct)
            }
            Zone::Entry => {
                self.operations.is_none()
                    && match self.transport.as_deref() {
                        Some("http") => self.valid_http(),
                        Some(t) => identifier(t) && !http,
                        None => false,
                    }
            }
        }
    }
    fn valid_http(&self) -> bool {
        let Some(path) = self.path.as_deref() else {
            return false;
        };
        match self.method.as_deref() {
            Some("GET") if self.body.is_none() => {}
            Some("POST")
                if !self.open.unwrap_or(false)
                    && self.body.as_ref().is_none_or(|b| !b.is_empty()) => {}
            _ => return false,
        }
        let mut args = BTreeSet::new();
        if path != "/" {
            let Some(rest) = path.strip_prefix('/') else {
                return false;
            };
            for segment in rest.split('/') {
                if let Some(key) = segment.strip_prefix('{').and_then(|p| p.strip_suffix('}')) {
                    if !identifier(key) || !args.insert(key) {
                        return false;
                    }
                } else if segment.is_empty()
                    || !segment
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                {
                    return false;
                }
            }
        }
        self.query
            .iter()
            .chain(&self.body)
            .flatten()
            .all(|key| identifier(key) && args.insert(key.as_str()))
    }
}

#[derive(Deserialize, PartialEq, Eq, Copy, Clone)]
#[serde(rename_all = "lowercase")]
enum Kind {
    String,
    Secret,
    Integer,
    Boolean,
    Float,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Implementation {
    implements: Vec<String>,
    transport: Option<String>,
    #[serde(default)]
    params: BTreeMap<String, Kind>,
}

impl Implementation {
    fn valid(&self, zone: Zone, contracts: &BTreeSet<&str>) -> bool {
        let transport = match zone {
            Zone::Exit => self.transport.is_none(),
            Zone::Entry => {
                self.transport.as_deref().is_some_and(identifier)
                    && (self.transport.as_deref() != Some("http")
                        || self.params.get("origin") == Some(&Kind::String))
            }
        };
        transport
            && distinct(&self.implements)
            && self
                .implements
                .iter()
                .all(|c| contracts.contains(c.as_str()))
            && self.params.keys().all(|k| identifier(k) && k != "adapter")
    }
}

fn parameter(kind: Kind, value: &mut Value) -> Result<Option<String>, ()> {
    match value {
        Value::String(s) if s.starts_with("$$") && kind == Kind::String => {
            s.remove(0);
        }
        Value::String(s)
            if s.starts_with('$')
                && matches!(kind, Kind::Secret | Kind::String)
                && variable(&s[1..]) =>
        {
            return Ok(Some(s[1..].to_owned()));
        }
        Value::String(s) if kind == Kind::String && !s.starts_with('$') => {}
        Value::Integer(_) if kind == Kind::Integer => {}
        Value::Float(v) if kind == Kind::Float && v.is_finite() => {}
        Value::Boolean(_) if kind == Kind::Boolean => {}
        _ => return Err(()),
    }
    Ok(None)
}

pub(super) fn bind(
    root: &Path,
    zone: Zone,
    app: &Config,
    refs: &mut Vec<Reference>,
) -> Result<Ports, Error> {
    let dir = root.join("config").join(zone.dir());
    let ports: BTreeMap<String, Declaration> = document(&dir, "ports.toml")?;
    let adapters: BTreeMap<String, Implementation> = document(&dir, "adapters.toml")?;
    let mut plugs: BTreeMap<String, Table> = document(&dir, &format!("plugs/{}.toml", app.env))?;
    let side = zone.dir();
    let mut contracts = BTreeSet::new();
    for (key, p) in &ports {
        if !identifier(key) || !p.valid(zone) {
            return Err(Error(format!("{side}: invalid port declaration")));
        }
        contracts.insert(p.contract.as_str());
    }
    for (key, a) in &adapters {
        if !identifier(key) || !a.valid(zone, &contracts) {
            return Err(Error(format!("{side}: invalid adapter declaration")));
        }
    }
    let mut out = Ports::default();
    for (key, p) in ports {
        let invalid = || Error(format!("{side}.{key}: missing or incompatible plug"));
        let mut params = plugs.remove(&key).ok_or_else(invalid)?;
        let Some(Value::String(name)) = params.remove("adapter") else {
            return Err(invalid());
        };
        let a = adapters.get(&name).ok_or_else(invalid)?;
        if !a.implements.contains(&p.contract)
            || p.transport != a.transport
            || params.len() != a.params.len()
        {
            return Err(invalid());
        }
        for (param, &kind) in &a.params {
            let value = params.get_mut(param).ok_or_else(invalid)?;
            if let Some(variable) = parameter(kind, value)
                .map_err(|_| Error(format!("{side}.{key}.{param}: invalid parameter")))?
            {
                refs.push(Reference {
                    name: app.name.clone(),
                    version: app.version.clone(),
                    env: app.env.clone(),
                    zone,
                    port: key.clone(),
                    adapter: name.clone(),
                    param: param.clone(),
                    variable,
                    secret: kind == Kind::Secret,
                });
            }
        }
        out.0.insert(
            key.clone(),
            Port {
                zone,
                key,
                contract: p.contract,
                adapter: Adapter {
                    name,
                    params: Params(params),
                },
            },
        );
    }
    if !plugs.is_empty() {
        return Err(Error(format!("{side}: undeclared plug")));
    }
    Ok(out)
}
