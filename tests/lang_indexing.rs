#![allow(unused_imports)]
mod common;
use common::*;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

fn nested_fixture_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("carto-fixture-{}-{}", tag, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let files: &[(&str, &str)] = &[
        (".gitignore", "/.carto\n"),
        (".carto.toml", "[repo]\nname = \"nested\"\nlanguages = [\"rust\"]\n"),
        ("Cargo.toml", "[workspace]\nmembers = [\"crates/app\"]\n"),
        ("crates/app/Cargo.toml", "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
        (
            "crates/app/src/lib.rs",
            "pub mod outer;\nuse crate::outer::inner::f;\n\npub fn root() -> u32 {\n    f()\n}\n",
        ),
        ("crates/app/src/outer/mod.rs", "mod inner;\n"),
        (
            "crates/app/src/outer/inner.rs",
            "mod deep;\nuse crate::outer::inner::deep::g;\n\npub fn f() -> u32 {\n    g()\n}\n",
        ),
        ("crates/app/src/outer/inner/deep.rs", "pub fn g() -> u32 {\n    1\n}\n"),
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
fn nested_mod_rs_modules_form_a_forest() {
    let dir = nested_fixture_dir("nested");
    index(&dir, ".carto");
    let graph = dir.join(".carto");

    let mut cmd = carto();
    cmd.args(["validate", "--graph"]).arg(graph.join("graph.db"));
    let o = run(&mut cmd);
    assert_eq!(o.status.code(), Some(0), "validate must pass on mod.rs nesting: {}", String::from_utf8_lossy(&o.stdout));
    let report: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    for c in report["checks"].as_array().unwrap() {
        assert_eq!(c["ok"], true, "check {} failed: {:?}", c["name"], c["violations"]);
    }

    for mid in [
        "module:crates/app/src/lib.rs::outer",
        "module:crates/app/src/outer/mod.rs::inner",
        "module:crates/app/src/outer/inner.rs::deep",
    ] {
        let o = query(&graph, &["node", mid]);
        assert_eq!(o.status.code(), Some(0), "module node {mid} must exist: {}", String::from_utf8_lossy(&o.stdout));
    }

    let o = query(&graph, &["deps", "file:crates/app/src/outer/inner.rs", "--in", "--type", "contains", "--full"]);
    let text = String::from_utf8_lossy(&o.stdout);
    assert!(text.contains("\"from\":\"module:crates/app/src/outer/mod.rs::inner\""), "inner.rs contained by its module: {text}");

    let o = query(&graph, &["deps", "file:crates/app/src/outer/inner/deep.rs", "--in", "--type", "contains", "--full"]);
    let text = String::from_utf8_lossy(&o.stdout);
    assert!(text.contains("\"from\":\"module:crates/app/src/outer/inner.rs::deep\""), "deep.rs contained by its module: {text}");

    let o = query(&graph, &["deps", "symbol:crates/app/src/lib.rs::root", "--out", "--type", "calls", "--depth", "2", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let tos: Vec<&str> = v["edges"].as_array().unwrap().iter().filter_map(|e| e["to"].as_str()).collect();
    assert!(tos.contains(&"symbol:crates/app/src/outer/inner.rs::f"), "root->f: {tos:?}");
    assert!(tos.contains(&"symbol:crates/app/src/outer/inner/deep.rs::g"), "f->g through nested mod: {tos:?}");
}


fn macro_fixture_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("carto-fixture-{}-{}", tag, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let files: &[(&str, &str)] = &[
        (".gitignore", "/.carto\n"),
        (".carto.toml", "[repo]\nname = \"macrofixture\"\nlanguages = [\"rust\"]\n"),
        ("Cargo.toml", "[workspace]\nmembers = [\"crates/app\"]\n"),
        ("crates/app/Cargo.toml", "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
        (
            "crates/app/src/lib.rs",
            "cfg_rt! {\n    mod outer;\n}\n\nuse crate::outer::inner::f;\n\npub fn root() -> u32 {\n    f()\n}\n",
        ),
        ("crates/app/src/outer/mod.rs", "cfg_feature! {\n    mod inner;\n}\n"),
        (
            "crates/app/src/outer/inner.rs",
            "cfg_rt! {\n    pub fn f() -> u32 {\n        1\n    }\n}\n",
        ),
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
fn macro_wrapped_mods_and_items_are_indexed() {
    let dir = macro_fixture_dir("macro");
    index(&dir, ".carto");
    let graph = dir.join(".carto");

    let mut cmd = carto();
    cmd.args(["validate", "--graph"]).arg(graph.join("graph.db"));
    let o = run(&mut cmd);
    assert_eq!(o.status.code(), Some(0), "validate must pass: {}", String::from_utf8_lossy(&o.stdout));

    for mid in [
        "module:crates/app/src/lib.rs::outer",
        "module:crates/app/src/outer/mod.rs::inner",
        "symbol:crates/app/src/outer/inner.rs::f",
    ] {
        let o = query(&graph, &["node", mid]);
        assert_eq!(o.status.code(), Some(0), "macro-wrapped item {mid} must be a node: {}", String::from_utf8_lossy(&o.stdout));
    }

    let o = query(&graph, &["deps", "file:crates/app/src/outer/mod.rs", "--in", "--type", "contains", "--full"]);
    let text = String::from_utf8_lossy(&o.stdout);
    assert!(text.contains("\"from\":\"module:crates/app/src/lib.rs::outer\""), "outer/mod.rs contained by macro-declared module: {text}");

    let o = query(&graph, &["deps", "symbol:crates/app/src/lib.rs::root", "--out", "--type", "calls", "--depth", "2", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let tos: Vec<&str> = v["edges"].as_array().unwrap().iter().filter_map(|e| e["to"].as_str()).collect();
    assert!(tos.contains(&"symbol:crates/app/src/outer/inner.rs::f"), "root->f through macro-wrapped mods: {tos:?}");

    let o = query(&graph, &["source", "symbol:crates/app/src/outer/inner.rs::f", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert!(v["text"].as_str().unwrap().contains("pub fn f()"), "source span offset must be correct inside macro: {v}");
}


#[test]
fn go_calls_resolve_by_receiver_type_and_go_tests_are_indexed() {
    let dir = std::env::temp_dir().join(format!("carto-fixture-go-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(".gitignore"), "/.carto\n").unwrap();
    fs::write(
        dir.join(".carto.toml"),
        "[repo]\nname = \"gofixture\"\nlanguages = [\"go\"]\n",
    )
    .unwrap();
    fs::write(dir.join("go.mod"), "module example.com/mux\n\ngo 1.27\n").unwrap();
    fs::write(
        dir.join("mux.go"),
        "package mux\n\nimport (\n\t\"net/http\"\n\t\"sync\"\n)\n\ntype Mux struct {\n\tpool    sync.Pool\n\ttree    *node\n\thandler http.Handler\n}\n\ntype node struct{}\n\nfunc (n *node) FindRoute() (*node, http.Handler) { return n, nil }\n\nfunc (mx *Mux) Get(pattern string) {}\n\nfunc (mx *Mux) NotFoundHandler() {}\n\nfunc (mx *Mux) routeHTTP() {}\n\nfunc (mx *Mux) updateRouteHandler() {\n\tmx.handler = http.HandlerFunc(mx.routeHTTP)\n}\n\nfunc (mx *Mux) ServeHTTP() {\n\tmx.pool.Get()\n\tmx.NotFoundHandler()\n\tmx.tree.FindRoute()\n\tmx.handler.ServeHTTP()\n}\n\nfunc (mx *Mux) Run(h http.Handler, n *node) {\n\th.ServeHTTP()\n\tn.FindRoute()\n}\n\nfunc (mx *Mux) Route() {\n\t_, h := mx.tree.FindRoute()\n\th.ServeHTTP()\n}\n",
    )
    .unwrap();
    fs::write(
        dir.join("mux_test.go"),
        "package mux\n\nfunc TestServeHTTP() {\n\t(&Mux{}).ServeHTTP()\n}\n\nfunc TestServeHTTPWithArgs() {\n\t(&Mux{}).ServeHTTP()\n}\n",
    )
    .unwrap();
    git(&dir, &["init", "-q"], "2026-01-01T00:00:00+00:00");
    git(&dir, &["add", "-A"], "2026-01-01T00:00:00+00:00");
    git(&dir, &["commit", "-qm", "initial"], "2026-01-01T00:00:00+00:00");

    let out = dir.join(".carto");
    index(&dir, ".carto");
    let graph = out;

    let o = query(&graph, &["deps", "symbol:mux.go::Mux::ServeHTTP", "--out", "--type", "calls", "--json"]);
    assert_eq!(o.status.code(), Some(0), "deps: {}", String::from_utf8_lossy(&o.stderr));
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let edges = v["edges"].as_array().unwrap();
    let tos: Vec<&str> = edges.iter().map(|e| e["to"].as_str().unwrap()).collect();
    assert!(
        edges.iter().any(|e| e["to"] == "symbol:mux.go::Mux::NotFoundHandler" && e["reason"] == "receiver-type-match"),
        "mx.NotFoundHandler() must resolve to Mux::NotFoundHandler: {tos:?}"
    );
    assert!(
        tos.contains(&"symbol:mux.go::node::FindRoute"),
        "mx.tree.FindRoute() must resolve through struct field type: {tos:?}"
    );
    assert!(
        !tos.contains(&"symbol:mux.go::Mux::Get"),
        "mx.pool.Get() must not match Mux::Get (field type sync.Pool): {tos:?}"
    );
    assert!(
        edges.iter().any(|e| e["to"] == "symbol:mux.go::Mux::routeHTTP" && e["reason"] == "field-assignment-match"),
        "mx.handler.ServeHTTP() must resolve to routeHTTP via the handler field assignment: {tos:?}"
    );

    let o = query(&graph, &["deps", "symbol:mux.go::Mux::Run", "--out", "--type", "calls", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let redges = v["edges"].as_array().unwrap();
    let rtos: Vec<&str> = redges.iter().map(|e| e["to"].as_str().unwrap()).collect();
    assert!(
        !rtos.contains(&"symbol:mux.go::Mux::ServeHTTP"),
        "h.ServeHTTP() with h http.Handler must not match Mux::ServeHTTP: {rtos:?}"
    );
    assert!(
        rtos.contains(&"symbol:mux.go::node::FindRoute"),
        "n.FindRoute() with n *node (param type) must resolve to node::FindRoute: {rtos:?}"
    );

    let o = query(&graph, &["deps", "symbol:mux.go::Mux::Route", "--out", "--type", "calls", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let redges = v["edges"].as_array().unwrap();
    let rtos: Vec<&str> = redges.iter().map(|e| e["to"].as_str().unwrap()).collect();
    assert!(
        rtos.contains(&"symbol:mux.go::node::FindRoute"),
        "mx.tree.FindRoute() must resolve via struct field type: {rtos:?}"
    );
    assert!(
        !rtos.contains(&"symbol:mux.go::Mux::ServeHTTP"),
        "h.ServeHTTP() with h inferred as http.Handler (FindRoute result) must not match Mux::ServeHTTP: {rtos:?}"
    );

    let o = query(&graph, &["list", "--kind", "test"]);
    let text = String::from_utf8_lossy(&o.stdout);
    assert!(text.contains("test:mux_test.go::TestServeHTTP"), "go test node indexed: {text}");

    let o = query(&graph, &["coverage", "symbol:mux.go::Mux::ServeHTTP", "--json"]);
    assert_eq!(o.status.code(), Some(0), "coverage: {}", String::from_utf8_lossy(&o.stderr));
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert!(v["count"].as_u64().unwrap() >= 1, "TestServeHTTP covers ServeHTTP: {v}");
    let covered: Vec<&str> = v["tests"].as_array().unwrap().iter().map(|t| t.as_str().unwrap()).collect();
    assert!(
        covered.contains(&"test:mux_test.go::TestServeHTTPWithArgs"),
        "suffixed test TestServeHTTPWithArgs must link via prefix match: {covered:?}"
    );
}

#[test]
fn go_root_module_subpackages_get_package_nodes() {
    let dir = std::env::temp_dir().join(format!("carto-fixture-goroot-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("internal/foo")).unwrap();
    fs::create_dir_all(dir.join("cmd/app")).unwrap();
    fs::write(dir.join("go.mod"), "module example.com/rootmod\n\ngo 1.27\n").unwrap();
    fs::write(dir.join("internal/foo/foo.go"), "package foo\n\nfunc Foo() int {\n    return 1\n}\n").unwrap();
    fs::write(
        dir.join("cmd/app/main.go"),
        "package main\n\nimport \"example.com/rootmod/internal/foo\"\n\nfunc main() {\n    _ = foo.Foo()\n}\n",
    )
    .unwrap();
    fs::write(dir.join(".carto.toml"), "[repo]\nname = \"goroot\"\nlanguages = [\"go\"]\n").unwrap();
    git(&dir, &["init", "-q"], "2026-01-01T00:00:00+00:00");
    git(&dir, &["add", "-A"], "2026-01-01T00:00:00+00:00");
    git(&dir, &["commit", "-qm", "initial"], "2026-01-01T00:00:00+00:00");

    index(&dir, ".carto");
    let graph = dir.join(".carto");

    let o = query(&graph, &["node", "package:internal/foo", "--json"]);
    assert_eq!(o.status.code(), Some(0), "root-module subpackage node must exist: {}", String::from_utf8_lossy(&o.stderr));

    let o = query(&graph, &["deps", "file:cmd/app/main.go", "--out", "--type", "imports", "--json"]);
    assert_eq!(o.status.code(), Some(0));
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let edges = v["edges"].as_array().unwrap();
    assert!(edges.iter().any(|e| e["to"] == "package:internal/foo"), "import edge resolves: {edges:?}");

    let mut cmd = carto();
    cmd.args(["validate", "--graph"]).arg(graph.join("graph.db"));
    let o = run(&mut cmd);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert_eq!(v["ok"], true, "validate must pass on a root go module: {v}");
}

#[test]
fn go_shared_results_are_shared_not_cloned_per_file() {
    let mut shared: std::collections::HashMap<String, Vec<String>> = std::collections::HashMap::new();
    shared.insert("foo.go::Bar".to_string(), vec!["x".to_string()]);
    let shared = std::sync::Arc::new(shared);
    let src = b"package foo\n\nfunc Bar() (x int) { return 1 }\n";
    let pf = carto::goparse::parse_go_shared("foo.go", src, &shared);
    assert!(
        std::sync::Arc::ptr_eq(&pf.results, &shared),
        "ParsedFile.results must share the Arc, not deep-clone the shared map per file"
    );
}
