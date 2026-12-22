//! `licenses/` is what the shared release step reads. It must hold the same
//! texts as the license files next to the code and data, and name every
//! vocabulary feature.

use std::{collections::BTreeSet, fs, path::Path};

fn crate_dir() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn read(path: &str) -> String {
    let path = crate_dir().join(path);
    fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

fn components() -> Vec<serde_json::Value> {
    serde_json::from_str(&read("licenses/components.json"))
        .expect("components.json is a JSON array")
}

#[test]
fn license_copies_match_their_originals() {
    let mut originals = vec![("LICENSE-oh-my-pi".to_owned(), "oh-my-pi".to_owned())];
    for entry in fs::read_dir(crate_dir().join("data")).expect("data/ is readable") {
        let name = entry
            .expect("entry")
            .file_name()
            .into_string()
            .expect("UTF-8");
        if let Some(suffix) = name.strip_prefix("LICENSE.") {
            originals.push((format!("data/{name}"), suffix.to_owned()));
        }
    }
    assert!(originals.len() > 1, "no license files found in data/");
    for (original, copy) in originals {
        let copy = format!("licenses/{copy}.txt");
        assert!(
            read(&original) == read(&copy),
            "{copy} differs from {original}"
        );
    }
}

#[test]
fn every_text_and_every_vocabulary_feature_is_listed() {
    let components = components();
    let field = |name: &str| -> BTreeSet<String> {
        components
            .iter()
            .filter_map(|entry| entry[name].as_str().map(str::to_owned))
            .collect()
    };
    let texts: BTreeSet<String> = fs::read_dir(crate_dir().join("licenses"))
        .expect("licenses/ is readable")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .into_string()
                .expect("UTF-8")
        })
        .filter(|name| name != "components.json")
        .collect();
    assert_eq!(field("text_file"), texts);

    let manifest = read("Cargo.toml");
    let features: BTreeSet<String> = manifest
        .split("[features]")
        .nth(1)
        .and_then(|rest| rest.split("\n[").next())
        .expect("Cargo.toml has [features]")
        .lines()
        .filter_map(|line| line.strip_suffix(" = []").map(str::to_owned))
        .collect();
    assert!(
        features.contains("kimi"),
        "cannot read the features: {features:?}"
    );
    assert_eq!(field("feature"), features);
}
