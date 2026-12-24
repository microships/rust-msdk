//! Compile ordered fields once and generate an independent key for each input.

use serde::Deserialize;
use std::{
    collections::{HashMap, HashSet},
    fmt,
    sync::Arc,
};

/// Maximum encoded length, in UTF-8 bytes.
pub const MAX_BYTES: usize = 4096;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Field {
    pub name: String,
    pub source: String,
}

impl Field {
    pub fn new(name: &str, source: &str) -> Self {
        Self {
            name: name.into(),
            source: source.into(),
        }
    }
}

/// One ordered specification per limiter.
pub type KeySpec = Vec<Field>;
pub type Extractor<T> = Arc<dyn Fn(&T) -> Option<String> + Send + Sync>;

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Key(String);

impl Key {
    /// The compact JSON array. May contain sensitive identifiers.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted key]")
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    EmptySpec,
    InvalidField(usize),
    MissingValue(String),
    TooLong,
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptySpec => f.write_str("key: empty specification"),
            Self::InvalidField(i) => {
                write!(f, "key: duplicate, empty or unknown field at index {i}")
            }
            Self::MissingValue(name) => write!(f, "key: missing or invalid {name:?}"),
            Self::TooLong => f.write_str("key: too long"),
        }
    }
}
impl std::error::Error for Error {}

pub trait KeyGenerator<T> {
    fn generate(&self, input: &T) -> Result<Key, Error>;
}

/// Retains only the selected extractors and field names.
pub struct Generator<T> {
    fields: Vec<(String, Extractor<T>)>,
}

impl<T> Generator<T> {
    /// Validate and snapshot the ordered fields at startup.
    pub fn new(spec: &[Field], sources: &HashMap<String, Extractor<T>>) -> Result<Self, Error> {
        if spec.is_empty() {
            return Err(Error::EmptySpec);
        }
        let mut seen = HashSet::new();
        let mut fields = Vec::with_capacity(spec.len());
        for (i, field) in spec.iter().enumerate() {
            if field.name.is_empty() || field.source.is_empty() || !seen.insert(&field.name) {
                return Err(Error::InvalidField(i));
            }
            let extract = sources.get(&field.source).ok_or(Error::InvalidField(i))?;
            fields.push((field.name.clone(), Arc::clone(extract)));
        }
        Ok(Self { fields })
    }
}

impl<T> KeyGenerator<T> for Generator<T> {
    fn generate(&self, input: &T) -> Result<Key, Error> {
        let mut values = Vec::with_capacity(self.fields.len());
        let mut size = 0;
        for (name, extract) in &self.fields {
            let v = extract(input)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| Error::MissingValue(name.clone()))?;
            if v.len() > MAX_BYTES - size {
                return Err(Error::TooLong);
            }
            size += v.len();
            values.push(v);
        }
        // Match Go encoding/json, including HTML-sensitive characters and line separators.
        let raw = serde_json::to_string(&values).expect("string arrays are valid JSON");
        let encoded = if raw.contains(['&', '<', '>', '\u{2028}', '\u{2029}']) {
            raw.replace('&', "\\u0026")
                .replace('<', "\\u003c")
                .replace('>', "\\u003e")
                .replace('\u{2028}', "\\u2028")
                .replace('\u{2029}', "\\u2029")
        } else {
            raw
        };
        if encoded.len() > MAX_BYTES {
            return Err(Error::TooLong);
        }
        Ok(Key(encoded))
    }
}
