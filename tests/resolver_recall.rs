#![allow(unused_imports)]
mod common;
use common::*;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

fn rust_recall_fixture(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("carto-fixture-{}-{}", tag, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let files: &[(&str, &str)] = &[
        (".gitignore", "/.carto\n"),
        (".carto.toml", "languages = [\"rust\"]\n\n[repo]\nname = \"recall\"\n"),
        ("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n"),
        (
            "crates/transit-log/Cargo.toml",
            "[package]\nname = \"transit-log\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        (
            "crates/transit-log/src/lib.rs",
            "pub mod receive;\npub use receive::receive;\npub use receive::{extra as bonus};\n\npub fn fold(x: u32) -> u32 {\n    x + 1\n}\n",
        ),
        (
            "crates/transit-log/src/receive.rs",
            "pub fn receive(x: u32) -> u32 {\n    x\n}\n\npub fn extra(x: u32) -> u32 {\n    x\n}\n",
        ),
        (
            "crates/cap-log/Cargo.toml",
            "[package]\nname = \"cap-log\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\ntransit-log = { path = \"../transit-log\" }\n\n[dev-dependencies]\ntransit-log = { path = \"../transit-log\" }\n",
        ),
        (
            "crates/cap-log/src/lib.rs",
            "mod inner;\n\npub fn ship(x: u32) -> u32 {\n    transit_log::receive(x) + transit_log::fold(x) + transit_log::bonus(x) + crate::inner::deep(x) + transit_log::receive::nope(x)\n}\n",
        ),
        ("crates/cap-log/src/inner.rs", "pub fn deep(x: u32) -> u32 {\n    x\n}\n"),
    ];
    for (path, content) in files {
        let p = dir.join(path);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, content).unwrap();
    }
    git(&dir, &["init", "-q"], "2026-01-01T00:00:00+00:00");
    git(&dir, &["add", "-A"], "2026-01-01T00:00:00+00:00");
    git(&dir, &["commit", "-qm", "initial"], "2026-01-01T00:00:00+00:00");
    dir
}

#[test]
fn rust_path_qualified_calls_and_reexports_resolve_without_use() {
    let dir = rust_recall_fixture("recall");
    index(&dir, ".carto");
    let graph = dir.join(".carto");

    let mut cmd = carto();
    cmd.args(["validate", "--graph"]).arg(graph.join("graph.db"));
    let o = run(&mut cmd);
    assert_eq!(o.status.code(), Some(0), "validate: {}", String::from_utf8_lossy(&o.stdout));

    let ship = "symbol:crates/cap-log/src/lib.rs::ship";

    let o = query(&graph, &["deps", "symbol:crates/transit-log/src/receive.rs::receive", "--in", "--type", "calls", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let edges = v["edges"].as_array().unwrap();
    assert!(
        edges.iter().any(|e| e["from"] == ship && e["confidence"] == "certain"),
        "path-qualified re-exported call must be a certain edge: {edges:?}"
    );

    let o = query(&graph, &["deps", "symbol:crates/transit-log/src/lib.rs::fold", "--in", "--type", "calls", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let froms: Vec<&str> = v["edges"].as_array().unwrap().iter().map(|e| e["from"].as_str().unwrap()).collect();
    assert!(froms.contains(&ship), "full-path call to crate-root fn: {froms:?}");

    let o = query(&graph, &["deps", "symbol:crates/transit-log/src/receive.rs::extra", "--in", "--type", "calls", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let froms: Vec<&str> = v["edges"].as_array().unwrap().iter().map(|e| e["from"].as_str().unwrap()).collect();
    assert!(froms.contains(&ship), "renamed grouped re-export (bonus -> extra): {froms:?}");

    let o = query(&graph, &["deps", "symbol:crates/cap-log/src/inner.rs::deep", "--in", "--type", "calls", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let froms: Vec<&str> = v["edges"].as_array().unwrap().iter().map(|e| e["from"].as_str().unwrap()).collect();
    assert!(froms.contains(&ship), "crate:: path must resolve within own crate: {froms:?}");

    let o = query(&graph, &["impact", "package:transit-log", "--direction", "in", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let set: Vec<&str> = v["set"].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    assert!(set.contains(&"package:cap-log"), "impact must walk manifest dep edges: {set:?}");

    let o = query(&graph, &["deps", "package:cap-log", "--out", "--type", "imports", "--json"]);
    let text = String::from_utf8_lossy(&o.stdout);
    assert!(text.contains("package:transit-log"), "manifest imports edge: {text}");

    let o = query(&graph, &["deps", "package:cap-log", "--out", "--type", "dev_imports", "--json"]);
    let text = String::from_utf8_lossy(&o.stdout);
    assert!(text.contains("package:transit-log"), "dev dependency on separate edge type: {text}");

    let o = query(&graph, &["node", "package:cap-log", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let actual: Vec<&str> = v["actual_deps"].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    assert!(actual.contains(&"package:transit-log"), "path-named crate counts as used: {actual:?}");
    assert!(v.get("drift").is_none() || v["drift"].is_null(), "no drift for path-only usage: {v}");

    let o = query(&graph, &["node", "file:crates/cap-log/src/lib.rs", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert_eq!(
        v["unresolved_sites"].as_u64(),
        Some(1),
        "transit_log::receive::nope must terminate resolution and count as unresolved: {v}"
    );
}

fn go_store_fixture(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("carto-fixture-{}-{}", tag, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("store")).unwrap();
    let files: &[(&str, &str)] = &[
        (".gitignore", "/.carto\n"),
        (".carto.toml", "languages = [\"go\"]\n\n[repo]\nname = \"gostore\"\n"),
        ("go.mod", "module example.com/store\n\ngo 1.27\n"),
        ("store/a.go", "package store\n\nfunc sealOf(x int) int {\n\treturn x\n}\n"),
        ("store/b.go", "package store\n\nfunc verify(x int) int {\n\treturn sealOf(x)\n}\n"),
        ("store/a_test.go", "package store\n\nfunc TestSeal() {\n\tsealOf(1)\n}\n"),
    ];
    for (path, content) in files {
        fs::write(dir.join(path), content).unwrap();
    }
    git(&dir, &["init", "-q"], "2026-01-01T00:00:00+00:00");
    git(&dir, &["add", "-A"], "2026-01-01T00:00:00+00:00");
    git(&dir, &["commit", "-qm", "initial"], "2026-01-01T00:00:00+00:00");
    dir
}

#[test]
fn go_calls_resolve_across_files_in_one_package() {
    let dir = go_store_fixture("gostore");
    index(&dir, ".carto");
    let graph = dir.join(".carto");

    let o = query(&graph, &["deps", "symbol:store/a.go::sealOf", "--in", "--type", "calls", "--json"]);
    assert_eq!(o.status.code(), Some(0), "deps: {}", String::from_utf8_lossy(&o.stderr));
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let froms: Vec<&str> = v["edges"].as_array().unwrap().iter().map(|e| e["from"].as_str().unwrap()).collect();
    assert!(froms.contains(&"symbol:store/b.go::verify"), "bare call from another file in the package: {froms:?}");
    assert!(froms.contains(&"test:store/a_test.go::TestSeal"), "bare call from a test file: {froms:?}");
}

#[test]
fn unresolved_sites_are_counted_and_reported() {
    let dir = std::env::temp_dir().join(format!("carto-fixture-unresolved-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join(".gitignore"), "/.carto\n").unwrap();
    fs::write(dir.join(".carto.toml"), "languages = [\"rust\"]\n\n[repo]\nname = \"unres\"\n").unwrap();
    fs::write(dir.join("Cargo.toml"), "[package]\nname = \"unres\"\nversion = \"0.1.0\"\n").unwrap();
    fs::write(
        dir.join("src/main.rs"),
        "fn main() {\n    known();\n    missing_fn();\n}\n\nfn known() {}\n",
    )
    .unwrap();
    git(&dir, &["init", "-q"], "2026-01-01T00:00:00+00:00");
    git(&dir, &["add", "-A"], "2026-01-01T00:00:00+00:00");
    git(&dir, &["commit", "-qm", "initial"], "2026-01-01T00:00:00+00:00");
    index(&dir, ".carto");
    let graph = dir.join(".carto");

    let o = query(&graph, &["node", "file:src/main.rs", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert_eq!(v["unresolved_sites"].as_u64(), Some(1), "one unresolvable call site: {v}");

    let o = query(&graph, &["deps", "file:src/main.rs", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert_eq!(v["unresolved_sites"].as_u64(), Some(1), "deps doc carries the count: {v}");
    assert!(v["unresolved_files"].as_array().unwrap().iter().any(|f| f[0] == "file:src/main.rs"), "deps lists the file: {v}");

    let o = query(&graph, &["impact", "file:src/main.rs", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert!(v["unresolved_sites"].as_u64().unwrap() >= 1, "impact doc carries the count: {v}");

    let o = query(&graph, &["subgraph", "file:src/main.rs", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert!(v["unresolved_sites"].as_u64().unwrap() >= 1, "subgraph doc carries the count: {v}");

    let o = query(&graph, &["stats", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert_eq!(v["unresolvedSites"].as_u64(), Some(1), "stats total: {v}");
}
