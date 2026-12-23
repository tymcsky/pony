//! The desktop and Android apps have lock files of their own. Their builds stop if a crate here got
//! a new dependency that is missing there.

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

use toml::{Table, Value};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(path: &str) -> Table {
    fs::read_to_string(root().join(path))
        .unwrap()
        .parse()
        .unwrap()
}

/// What a crate needs outside its own tests, on any system.
fn needed(manifest: &Table) -> BTreeSet<String> {
    let systems = manifest.get("target").and_then(Value::as_table);
    let systems = systems.into_iter().flat_map(Table::values);
    let tables = systems.filter_map(Value::as_table).chain([manifest]);
    let kinds = tables.flat_map(|t| [t.get("dependencies"), t.get("build-dependencies")]);
    let names = kinds.flatten().filter_map(Value::as_table);
    // An app can leave out what is only for a feature.
    let is_optional = |value: &Value| value.get("optional").and_then(Value::as_bool) == Some(true);
    let names = names.flatten().filter(|(_, value)| !is_optional(value));
    names.map(|(name, _)| name.clone()).collect()
}

/// What a lock file has for a crate.
fn locked(package: &Value) -> BTreeSet<String> {
    let all = package.get("dependencies").and_then(Value::as_array);
    let all = all.into_iter().flatten().filter_map(Value::as_str);
    // A version follows the name where there are several.
    all.filter_map(|text| text.split(' ').next().map(String::from))
        .collect()
}

#[test]
fn the_apps_know_all_dependencies() {
    for path in ["apps/desktop/Cargo.lock", "apps/android/native/Cargo.lock"] {
        let lock = read(path);
        let mut checked = 0;
        for package in lock["package"].as_array().unwrap() {
            let name = package["name"].as_str().unwrap();
            let manifest = format!("crates/{name}/Cargo.toml");
            // The apps themselves are somewhere else.
            if package.get("source").is_some() || !root().join(&manifest).exists() {
                continue;
            }
            let needed = needed(&read(&manifest));
            let missing: Vec<_> = needed.difference(&locked(package)).cloned().collect();
            assert!(missing.is_empty(), "{path} lacks {missing:?} for {name}");
            checked += 1;
        }
        assert!(checked > 0, "{path}");
    }
}
