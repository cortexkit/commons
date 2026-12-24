//! Compares the names with those of the macOS apps, which this repository keeps in
//! another file. The package on crates.io leaves this test out, because the file isn't
//! in it.

use std::collections::BTreeMap;

use cortexkit_windows_program_info::module_name;

/// The modules whose macOS app has another name on purpose. macOS asks for a permission
/// once per app, so modules that need the same one share an app. Windows shows each
/// program by itself.
const SHARED_ON_MACOS: &[(&str, &str)] = &[
    ("aft", "Code Tools"),
    ("basal", "CortexKit"),
    ("engram", "CortexKit"),
    ("entorhinal", "CortexKit"),
    ("magic-context", "CortexKit"),
    ("motor", "CortexKit"),
    ("occipital", "CortexKit"),
    ("prefrontal", "CortexKit"),
    ("thalamus-harness", "Code Tools"),
];

/// It has a macOS app but no name here: it runs once for each local MCP server, under
/// the name that its person gave the server.
const WITHOUT_A_NAME: &str = "mcp-stdio-adapter";

#[test]
fn a_module_has_the_same_name_as_its_macos_app_unless_it_shares_the_app() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../.github/actions/macos-module-app/modules.json"
    );
    let json = std::fs::read_to_string(path).unwrap_or_else(|error| panic!("{path}: {error}"));
    let json: serde_json::Value = serde_json::from_str(&json).unwrap();

    let mut same = 0;
    let mut different = BTreeMap::new();
    for app in json["apps"].as_array().unwrap() {
        let name = app["name"].as_str().unwrap();
        for id in app["modules"].as_object().unwrap().keys() {
            if id == WITHOUT_A_NAME {
                continue;
            }
            if module_name(id) == name {
                same += 1;
            } else {
                different.insert(id.as_str(), name);
            }
        }
    }
    assert_eq!(different, SHARED_ON_MACOS.iter().copied().collect());
    assert!(same > 0);
}
