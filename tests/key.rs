use rust_msdk::components::key::{Extractor, Field, Generator, KeyGenerator, MAX_BYTES};
use serde::Deserialize;
use std::{collections::HashMap, sync::Arc};

#[derive(Deserialize)]
struct Case {
    input: [String; 2],
    expected: String,
}

#[test]
fn encoding() {
    let cases: Vec<Case> =
        serde_json::from_str(include_str!("../src/components/key/testdata/vectors.json")).unwrap();
    let spec = [
        Field::new("user", "second"),
        Field::new("operation", "first"),
    ];
    let mut sources: HashMap<String, Extractor<[String; 2]>> = HashMap::new();
    sources.insert("first".into(), Arc::new(|v| Some(v[0].clone())));
    sources.insert("second".into(), Arc::new(|v| Some(v[1].clone())));
    let gen_key = Generator::new(&spec, &sources).unwrap();
    drop(sources);
    std::thread::scope(|scope| {
        for case in &cases {
            scope.spawn(|| {
                let k = gen_key.generate(&case.input).unwrap();
                assert_eq!(k.as_str(), case.expected);
                assert_eq!(format!("{k:?}"), "[redacted key]");
            });
        }
    });
}

#[test]
fn reject_invalid() {
    let mut sources: HashMap<String, Extractor<String>> = HashMap::new();
    sources.insert("input".into(), Arc::new(|v| Some(v.clone())));
    let f = Field::new("user", "input");
    for spec in [
        vec![],
        vec![f.clone(), f.clone()],
        vec![Field::new("x", "unknown")],
        vec![Field::new("", "input")],
    ] {
        assert!(Generator::new(&spec, &sources).is_err());
    }
    let g = Generator::new(&[f], &sources).unwrap();
    for v in [String::new(), "a".repeat(MAX_BYTES - 3), "<".repeat(1000)] {
        assert!(g.generate(&v).is_err());
    }
    assert!(g.generate(&"a".repeat(MAX_BYTES - 4)).is_ok());
}
