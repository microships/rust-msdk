use super::{Config, Error, Zone};
use std::{collections::BTreeMap, env, fs, io::ErrorKind, path::Path};

/// Compare all fields with a trusted allowlist. Variable excludes the leading dollar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reference {
    pub name: String,
    pub version: String,
    pub env: String,
    pub zone: Zone,
    pub port: String,
    pub adapter: String,
    pub param: String,
    pub variable: String,
    pub secret: bool,
}

pub(super) fn variable(name: &str) -> bool {
    name.as_bytes()
        .first()
        .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_')
        && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

pub(super) fn settings(
    dir: &Path,
    source: &str,
    env: &str,
) -> Result<BTreeMap<String, String>, Error> {
    let file = format!("{source}/{env}.env");
    let mut vars = BTreeMap::new();
    let text = match fs::read_to_string(dir.join(&file)) {
        Ok(v) => v,
        Err(e) if source == "secrets" && e.kind() == ErrorKind::NotFound => return Ok(vars),
        Err(_) => return Err(Error(format!("cannot read {file} as UTF-8"))),
    };
    for (i, line) in text.lines().enumerate() {
        let invalid = || Error(format!("invalid {file} line {}", i + 1));
        if line.contains('\0') {
            return Err(invalid());
        }
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let (name, value) = line.split_once('=').ok_or_else(invalid)?;
        if !variable(name)
            || name == "MSA_ENV"
            || vars.insert(name.to_owned(), value.to_owned()).is_some()
        {
            return Err(invalid());
        }
    }
    Ok(vars)
}

pub(super) fn resolve(
    dir: &Path,
    app: &mut Config,
    refs: Vec<Reference>,
    allow: impl Fn(&Reference) -> bool,
) -> Result<(), Error> {
    let mut classification = BTreeMap::new();
    for r in &refs {
        if classification
            .insert(&r.variable, r.secret)
            .is_some_and(|old| old != r.secret)
        {
            return Err(Error("mixed public and private reference".into()));
        }
        if !allow(r) {
            return Err(Error(format!(
                "{}.{}.{}: reference denied",
                r.zone.dir(),
                r.port,
                r.param
            )));
        }
    }
    let mut private = None;
    let mut cache = BTreeMap::new();
    for r in refs {
        let invalid = || {
            Error(format!(
                "{}.{}.{}: missing or invalid input",
                r.zone.dir(),
                r.port,
                r.param
            ))
        };
        let value = match cache.entry(r.variable.clone()) {
            std::collections::btree_map::Entry::Occupied(v) => v.into_mut(),
            std::collections::btree_map::Entry::Vacant(slot) => {
                let value = match env::var(&r.variable) {
                    Ok(value) => value,
                    Err(env::VarError::NotPresent) if r.secret => {
                        if private.is_none() {
                            private = Some(settings(dir, "secrets", &app.env)?)
                        }
                        private
                            .as_ref()
                            .and_then(|values| values.get(&r.variable))
                            .cloned()
                            .ok_or_else(invalid)?
                    }
                    _ => return Err(invalid()),
                };
                if value.is_empty() {
                    return Err(invalid());
                }
                slot.insert(value)
            }
        };
        let ports = match r.zone {
            Zone::Entry => &mut app.entry,
            Zone::Exit => &mut app.exit,
        };
        let port = ports.0.get_mut(&r.port).ok_or_else(invalid)?;
        port.adapter
            .params
            .0
            .insert(r.param, toml::Value::String(value.clone()));
    }
    Ok(())
}
