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

fn two_crate_fixture(tag: &str, beta_lib: &str, alpha_lib: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("carto-fixture-{}-{}", tag, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let files: &[(&str, &str)] = &[
        (".gitignore", "/.carto\n"),
        (".carto.toml", "languages = [\"rust\"]\n\n[repo]\nname = \"two\"\n"),
        ("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n"),
        ("crates/alpha/Cargo.toml", "[package]\nname = \"alpha\"\nversion = \"0.1.0\"\n"),
        ("crates/alpha/src/lib.rs", alpha_lib),
        (
            "crates/beta/Cargo.toml",
            "[package]\nname = \"beta\"\nversion = \"0.1.0\"\n\n[dependencies]\nalpha = { path = \"../alpha\" }\n",
        ),
        ("crates/beta/src/lib.rs", beta_lib),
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
fn unresolved_sites_count_only_workspace_misses() {
    let beta_lib = "pub fn work() {\n    let s = String::new();\n    let _ = s.clone();\n    let v: Vec<u32> = Vec::new();\n    let _ = v.iter().map(|x| x);\n    let _ = s.to_string();\n    let _ = serde_json::to_string(&1);\n    let _ = alpha::missing_fn();\n}\n";
    let dir = two_crate_fixture("unres", beta_lib, "pub struct Plans;\n");
    index(&dir, ".carto");
    let graph = dir.join(".carto");

    let o = query(&graph, &["node", "file:crates/beta/src/lib.rs", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert_eq!(v["unresolved_sites"].as_u64(), Some(1), "only the workspace path counts: {v}");
    assert_eq!(v["unresolved_external"].as_u64(), Some(7), "std methods/ctors + external crate are noise: {v}");

    let o = query(&graph, &["deps", "file:crates/beta/src/lib.rs", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert_eq!(v["unresolved_sites"].as_u64(), Some(1), "deps doc carries the count: {v}");
    assert!(v["unresolved_files"].as_array().unwrap().iter().any(|f| f[0] == "file:crates/beta/src/lib.rs"), "deps lists the file: {v}");

    let o = query(&graph, &["impact", "file:crates/beta/src/lib.rs", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert_eq!(v["unresolved_sites"].as_u64(), Some(1), "impact doc carries the count: {v}");

    let o = query(&graph, &["subgraph", "file:crates/beta/src/lib.rs", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert_eq!(v["unresolved_sites"].as_u64(), Some(1), "subgraph doc carries the count: {v}");

    let o = query(&graph, &["stats", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert_eq!(v["unresolvedSites"].as_u64(), Some(1), "stats total: {v}");
    assert_eq!(v["unresolvedExternalSites"].as_u64(), Some(7), "stats external total: {v}");
}

#[test]
fn crate_named_only_in_type_path_counts_as_used() {
    let beta_lib = "pub struct Cfg {\n    pub plans: Option<alpha::Plans>,\n}\n";
    let dir = two_crate_fixture("typedep", beta_lib, "pub struct Plans;\n");
    index(&dir, ".carto");
    let graph = dir.join(".carto");

    let o = query(&graph, &["node", "package:beta", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let actual: Vec<&str> = v["actual_deps"].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    assert!(actual.contains(&"package:alpha"), "type-path names the crate: {actual:?}");
    assert!(v.get("drift").is_none() || v["drift"].is_null(), "no drift for type-only usage: {v}");
}

#[test]
fn reexport_namespace_split_resolves_module_and_value_paths() {
    let other_lib = "pub mod foo;\npub use foo::foo;\n";
    let foo_rs = "pub fn foo() -> u32 {\n    1\n}\n\npub fn helper() -> u32 {\n    2\n}\n";
    let user_lib = "pub fn use_it() -> u32 {\n    other::foo() + other::foo::helper()\n}\n";
    let dir = std::env::temp_dir().join(format!("carto-fixture-ns-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let files: &[(&str, &str)] = &[
        (".gitignore", "/.carto\n"),
        (".carto.toml", "languages = [\"rust\"]\n\n[repo]\nname = \"ns\"\n"),
        ("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n"),
        ("crates/other/Cargo.toml", "[package]\nname = \"other\"\nversion = \"0.1.0\"\n"),
        ("crates/other/src/lib.rs", other_lib),
        ("crates/other/src/foo.rs", foo_rs),
        (
            "crates/user/Cargo.toml",
            "[package]\nname = \"user\"\nversion = \"0.1.0\"\n\n[dependencies]\nother = { path = \"../other\" }\n",
        ),
        ("crates/user/src/lib.rs", user_lib),
    ];
    for (path, content) in files {
        let p = dir.join(path);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, content).unwrap();
    }
    git(&dir, &["init", "-q"], "2026-01-01T00:00:00+00:00");
    git(&dir, &["add", "-A"], "2026-01-01T00:00:00+00:00");
    git(&dir, &["commit", "-qm", "initial"], "2026-01-01T00:00:00+00:00");
    index(&dir, ".carto");
    let graph = dir.join(".carto");

    let o = query(&graph, &["deps", "symbol:crates/other/src/foo.rs::foo", "--in", "--type", "calls", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let froms: Vec<&str> = v["edges"].as_array().unwrap().iter().map(|e| e["from"].as_str().unwrap()).collect();
    assert!(froms.contains(&"symbol:crates/user/src/lib.rs::use_it"), "value re-export resolves: {froms:?}");

    let o = query(&graph, &["deps", "symbol:crates/other/src/foo.rs::helper", "--in", "--type", "calls", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let froms: Vec<&str> = v["edges"].as_array().unwrap().iter().map(|e| e["from"].as_str().unwrap()).collect();
    assert!(froms.contains(&"symbol:crates/user/src/lib.rs::use_it"), "module path resolves past the fn re-export: {froms:?}");
}

#[test]
fn self_recursive_calls_get_an_edge() {
    let dir = std::env::temp_dir().join(format!("carto-fixture-rec-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join(".gitignore"), "/.carto\n").unwrap();
    fs::write(dir.join(".carto.toml"), "languages = [\"rust\"]\n\n[repo]\nname = \"rec\"\n").unwrap();
    fs::write(dir.join("Cargo.toml"), "[package]\nname = \"rec\"\nversion = \"0.1.0\"\n").unwrap();
    fs::write(
        dir.join("src/main.rs"),
        "fn visit(n: u32) -> u32 {\n    if n > 0 { visit(n - 1) } else { 0 }\n}\n\nfn main() {\n    visit(3);\n}\n",
    )
    .unwrap();
    git(&dir, &["init", "-q"], "2026-01-01T00:00:00+00:00");
    git(&dir, &["add", "-A"], "2026-01-01T00:00:00+00:00");
    git(&dir, &["commit", "-qm", "initial"], "2026-01-01T00:00:00+00:00");
    index(&dir, ".carto");
    let graph = dir.join(".carto");

    let o = query(&graph, &["deps", "symbol:src/main.rs::visit", "--in", "--type", "calls", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let froms: Vec<&str> = v["edges"].as_array().unwrap().iter().map(|e| e["from"].as_str().unwrap()).collect();
    assert!(froms.contains(&"symbol:src/main.rs::main"), "main->visit: {froms:?}");
    assert!(froms.contains(&"symbol:src/main.rs::visit"), "self-recursive visit->visit must not be dropped: {froms:?}");
}

#[test]
fn ts_top_level_and_svelte_callback_calls_resolve_to_file() {
    let dir = std::env::temp_dir().join(format!("carto-fixture-ts-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("web/src")).unwrap();
    let files: &[(&str, &str)] = &[
        (".gitignore", "/.carto\n"),
        (".carto.toml", "languages = [\"typescript\"]\n\n[repo]\nname = \"tsfix\"\n"),
        ("web/package.json", "{\"name\": \"tsfix-web\", \"private\": true}\n"),
        (
            "web/src/engine.ts",
            "export function ask(q: string): string {\n  return q;\n}\n\nexport function run() {\n  ask(\"in-fn\");\n  onMount(() => ask(\"in-cb\"));\n}\n\nask(\"top-level\");\n",
        ),
        (
            "web/src/comp.svelte",
            "<script lang=\"ts\">\n  import { ask } from \"./engine\";\n  export function go() {\n    ask(\"svelte-fn\");\n  }\n  onMount(() => ask(\"svelte-top-cb\"));\n</script>\n",
        ),
    ];
    for (path, content) in files {
        fs::write(dir.join(path), content).unwrap();
    }
    git(&dir, &["init", "-q"], "2026-01-01T00:00:00+00:00");
    git(&dir, &["add", "-A"], "2026-01-01T00:00:00+00:00");
    git(&dir, &["commit", "-qm", "initial"], "2026-01-01T00:00:00+00:00");
    index(&dir, ".carto");
    let graph = dir.join(".carto");

    let o = query(&graph, &["deps", "symbol:web/src/engine.ts::ask", "--in", "--type", "calls", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let froms: Vec<&str> = v["edges"].as_array().unwrap().iter().map(|e| e["from"].as_str().unwrap()).collect();
    assert!(froms.contains(&"symbol:web/src/engine.ts::run"), "in-function call: {froms:?}");
    assert!(froms.contains(&"file:web/src/engine.ts"), "top-level call attributed to the file: {froms:?}");
    assert!(froms.contains(&"symbol:web/src/comp.svelte::go"), "svelte function call: {froms:?}");
    assert!(froms.contains(&"file:web/src/comp.svelte"), "svelte top-level callback attributed to the file: {froms:?}");
}
