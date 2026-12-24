//! Key sources for HTTP request parts. No forwarding or identity headers are read.
use crate::components::key::{Extractor, Field, Generator};
use http::request::Parts;
use std::{collections::HashMap, net::SocketAddr, sync::Arc};

/// Insert into request extensions after authenticating and routing the request.
/// Route should be an operation name or template, never a raw URL.
#[derive(Default, Clone)]
pub struct Attributes {
    pub subject: String,
    pub device_id: String,
    pub route: String,
}

/// Extend this registry with application-specific sources before compilation.
/// The transport must insert the TCP peer as a SocketAddr to use remote_ip.
pub fn sources() -> HashMap<String, Extractor<Parts>> {
    let mut out: HashMap<String, Extractor<Parts>> = HashMap::new();
    out.insert("method".into(), Arc::new(|p| Some(p.method.to_string())));
    out.insert(
        "remote_ip".into(),
        Arc::new(|p| {
            Some(
                p.extensions
                    .get::<SocketAddr>()?
                    .ip()
                    .to_canonical()
                    .to_string(),
            )
        }),
    );
    out.insert("subject".into(), attribute(|a| &a.subject));
    out.insert("device_id".into(), attribute(|a| &a.device_id));
    out.insert("route".into(), attribute(|a| &a.route));
    out
}

fn attribute(read: fn(&Attributes) -> &str) -> Extractor<Parts> {
    Arc::new(move |p| Some(read(p.extensions.get::<Attributes>()?).to_owned()))
}

/// One budget across all devices of an authenticated caller.
pub fn by_subject() -> Generator<Parts> {
    preset(&["subject"])
}

/// One budget for each verified subject/device pair.
pub fn by_subject_and_device() -> Generator<Parts> {
    preset(&["subject", "device_id"])
}

/// Use the direct TCP peer supplied in request extensions.
pub fn by_remote_ip() -> Generator<Parts> {
    preset(&["remote_ip"])
}

fn preset(names: &[&str]) -> Generator<Parts> {
    let fields: Vec<_> = names.iter().map(|name| Field::new(name, name)).collect();
    Generator::new(&fields, &sources()).expect("built-in HTTP key sources must be registered")
}
