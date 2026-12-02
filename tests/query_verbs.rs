#![allow(unused_imports)]
mod common;
use common::*;
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

#[test]
fn query_verbs_answer() {
    let dir = fixture_dir("verbs");
    index(&dir, ".carto");
    let graph = dir.join(".carto");

    let o = query(&graph, &["node", "file:crates/alpha/src/lib.rs", "--json"]);
    assert_eq!(o.status.code(), Some(0));
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert_eq!(v["kind"], "file");
    assert_eq!(v["language"], "rust");
    let children = v["children"].as_array().unwrap().clone();
    assert!(children.iter().any(|c| c.as_str().unwrap().starts_with("symbol:crates/alpha/src/lib.rs::run")));
    assert!(children.iter().any(|c| c.as_str().unwrap().starts_with("module:")));
    assert!(children.iter().any(|c| c.as_str().unwrap().starts_with("test:")));

    let o = query(&graph, &["deps", "package:alpha", "--type", "imports", "--json"]);
    assert_eq!(o.status.code(), Some(0));
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let edges = v["edges"].as_array().unwrap();
    assert!(edges.iter().any(|e| e["from"] == "package:alpha" && e["to"] == "package:beta" && e["type"] == "imports"));

    let o = query(&graph, &["node", "package:alpha", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert_eq!(v["declared_deps"][0], "package:beta");
    assert_eq!(v["actual_deps"][0], "package:beta");

    let o = query(&graph, &["impact", "package:beta", "--json"]);
    assert_eq!(o.status.code(), Some(0));
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let set: Vec<&str> = v["set"].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    assert!(set.contains(&"package:alpha"), "impact(beta) must include alpha: {set:?}");

    let o = query(&graph, &["impact", "contract:alpha-abi", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let set: Vec<&str> = v["set"].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    assert!(set.contains(&"deployable:ui"), "impact(contract) must include the host: {set:?}");

    let o = query(&graph, &["cycles", "--json"]);
    assert_eq!(o.status.code(), Some(0));
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let cycles = v["cycles"].as_array().unwrap();
    assert!(cycles.iter().any(|c| {
        let nodes: Vec<&str> = c.as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
        nodes.contains(&"package:alpha") && nodes.contains(&"package:beta")
    }), "package cycle alpha<->beta expected: {cycles:?}");

    let o = query(&graph, &["cycles", "--file", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert!(v["cycles"].as_array().unwrap().iter().map(|c| c.as_array().unwrap().len()).sum::<usize>() >= 2);

    let o = query(&graph, &["hotspots", "--top", "5", "--json"]);
    assert_eq!(o.status.code(), Some(0));
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let top = v["hotspots"].as_array().unwrap();
    assert!(top.iter().any(|h| h["id"] == "file:crates/alpha/src/util.rs" && h["commits"] == 2),
        "util.rs touched twice must be a hotspot: {top:?}");

    let o = query(&graph, &["search", "helper"]);
    assert_eq!(o.status.code(), Some(0));
    let text = String::from_utf8_lossy(&o.stdout);
    assert!(text.contains("symbol:crates/alpha/src/util.rs::helper"), "search: {text}");

    let o = query(&graph, &["search", "helper", "--kind", "symbol"]);
    assert_eq!(o.status.code(), Some(0));
    let o = query(&graph, &["search", "helper", "--kind", "package"]);
    assert_eq!(o.status.code(), Some(1), "no package matches -> exit 1");

    let o = query(&graph, &["trace", "file:crates/alpha/src/lib.rs", "file:crates/beta/src/lib.rs", "--json"]);
    assert_eq!(o.status.code(), Some(0));
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert!(!v["paths"].as_array().unwrap().is_empty());

    let o = query(&graph, &["subgraph", "deployable:ui", "--json"]);
    assert_eq!(o.status.code(), Some(0));
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let used: Vec<&str> = v["used"].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    assert!(used.contains(&"contract:alpha-abi"));
    assert!(!v["dead_weight"].as_array().unwrap().is_empty());

    let o = query(&graph, &["node", "package:nope"]);
    assert_eq!(o.status.code(), Some(2), "unknown node -> exit 2");

    let o = query(&graph, &["deps", "doc:docs/notes.md"]);
    let text = String::from_utf8_lossy(&o.stdout);
    assert!(text.contains("\"references\""), "doc references edges: {text}");

    let o = query(&graph, &["deps", "symbol:crates/alpha/src/lib.rs::run", "--out", "--type", "calls", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let cross = v["edges"].as_array().unwrap().iter().any(|e| {
        e["to"] == "symbol:crates/alpha/src/util.rs::helper" && e["confidence"] == "certain"
    });
    assert!(cross, "cross-file call run->helper resolved certain through `use util::helper`: {:?}", v["edges"]);

    let o = query(&graph, &["node", "package:alpha", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert_eq!(v["declared_deps"][0], "package:beta");
    assert_eq!(v["dev_dependencies"][0], "external:proptest");
    assert!(v.get("drift").is_none() || v["drift"].is_null(), "dev-deps must not count as drift: {v}");

    let o = query(&graph, &["list", "--kind", "package"]);
    assert_eq!(o.status.code(), Some(0));
    let text = String::from_utf8_lossy(&o.stdout);
    assert!(text.contains("package:alpha") && text.contains("package:beta"));

    let o = query(&graph, &["list", "--kind", "symbol", "--package", "package:alpha"]);
    assert_eq!(o.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&o.stdout).contains("symbol:crates/alpha/src/lib.rs::run"));

    let o = query(&graph, &["stats", "--json"]);
    assert_eq!(o.status.code(), Some(0));
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert!(v["byKind"]["package"].as_u64().unwrap() == 6);
    assert!(v["byEdge"]["calls:inferred"].as_u64().unwrap() >= 1, "cross-file calls counted: {v}");

    index(&dir, ".carto-b");
    let o = query(&graph, &["diff", dir.join(".carto/graph.db").to_str().unwrap(), dir.join(".carto-b/graph.db").to_str().unwrap(), "--json"]);
    assert_eq!(o.status.code(), Some(0));
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert_eq!(v["counts"]["changedNodes"], 0, "identical trees diff clean: {v}");

    fs::write(dir.join("crates/alpha/src/util.rs"), "pub fn helper() -> u32 {\n    1 + 1\n}\n\n// touched\n").unwrap();
    index(&dir, ".carto-c");
    let o = query(&graph, &["diff", dir.join(".carto/graph.db").to_str().unwrap(), dir.join(".carto-c/graph.db").to_str().unwrap(), "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let changed: Vec<&str> = v["changedNodes"].as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap()).collect();
    assert!(changed.contains(&"file:crates/alpha/src/util.rs"), "util.rs change detected: {changed:?}");

    let o = query(&graph, &["list", "--kind", "package", "--limit", "100"]);
    let text = String::from_utf8_lossy(&o.stdout);
    for want in ["package:server", "package:server/util", "package:fixture-web", "package:cap-alpha"] {
        assert!(text.contains(want), "missing {want} in package list: {text}");
    }

    let o = query(&graph, &["node", "file:server/main.go", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert_eq!(v["language"], "go");

    let o = query(&graph, &["deps", "package:server", "--out", "--type", "imports"]);
    assert!(String::from_utf8_lossy(&o.stdout).contains("package:server/util"), "go pkg imports");

    let o = query(&graph, &["deps", "symbol:server/main.go::main", "--out", "--type", "calls", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert!(v["edges"].as_array().unwrap().iter().any(|e| e["to"] == "symbol:server/util/util.go::Do"), "go cross-package call: {:?}", v["edges"]);

    let o = query(&graph, &["deps", "file:web/src/app.ts", "--out", "--type", "imports"]);
    assert!(String::from_utf8_lossy(&o.stdout).contains("file:web/src/util.ts"), "ts import resolution");

    let o = query(&graph, &["deps", "symbol:web/src/app.ts::main", "--out", "--type", "calls"]);
    assert!(String::from_utf8_lossy(&o.stdout).contains("symbol:web/src/util.ts::helper"), "ts cross-file call");

    let o = query(&graph, &["deps", "deployable:server", "--out", "--type", "hosts"]);
    let text = String::from_utf8_lossy(&o.stdout);
    assert!(text.contains("contract:alpha-abi") && text.contains("package:cap-alpha"), "hosts edges (config + capabilities.json): {text}");

    let o = query(&graph, &["deps", "package:cap-alpha", "--out", "--type", "implements"]);
    assert!(String::from_utf8_lossy(&o.stdout).contains("contract:alpha-abi"), "implements edge from config glob");

    let o = query(&graph, &["deps", "file:web/src/app.ts", "--out", "--type", "loads"]);
    assert!(String::from_utf8_lossy(&o.stdout).contains("generated:assemblies"), "loads edge via alias mention");
}

#[test]
fn query_analysis_verbs_answer() {
    let dir = fixture_dir("analysis");
    index(&dir, ".carto");
    let graph = dir.join(".carto");

    let o = query(&graph, &["smells", "--min-complexity", "1", "--min-loc", "3", "--json"]);
    assert_eq!(o.status.code(), Some(0));
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let smells = v["smells"].as_array().unwrap();
    assert!(!smells.is_empty(), "fixture must have smells: {v}");
    assert!(smells.iter().all(|s| s["smell"].as_str().unwrap() == "long-method"
        || s["smell"].as_str().unwrap() == "god-file"), "smell names: {smells:?}");

    let o = query(&graph, &["coupling", "--top", "20", "--json"]);
    assert_eq!(o.status.code(), Some(0));
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let coupling = v["coupling"].as_array().unwrap();
    let alpha = coupling.iter().find(|c| c["id"] == "package:alpha").expect("package:alpha in coupling");
    assert_eq!(alpha["fanOut"], 1, "alpha imports beta: {alpha}");
    assert_eq!(alpha["fanIn"], 1, "beta imports alpha: {alpha}");
    assert_eq!(alpha["instability"], 0.5, "alpha instability: {alpha}");

    let o = query(&graph, &["cochange", "--min", "1", "--top", "10", "--json"]);
    assert_eq!(o.status.code(), Some(0));
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let pairs = v["pairs"].as_array().unwrap();
    assert!(!pairs.is_empty(), "initial commit touches many files: {v}");
    assert!(pairs.iter().all(|p| p["commits"].as_u64().unwrap() >= 1));

    let o = query(&graph, &["cochange", "--min", "99", "--json"]);
    assert_eq!(o.status.code(), Some(1), "no pair with 99 commits -> exit 1");

    let o = query(&graph, &["dupes", "--min-loc", "2", "--threshold", "0.5", "--json"]);
    assert_eq!(o.status.code(), Some(0));
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let pairs = v["pairs"].as_array().unwrap();
    assert!(pairs.iter().any(|p| {
        let a = p["a"].as_str().unwrap();
        let b = p["b"].as_str().unwrap();
        (a.contains("lib.rs::run") && b.contains("lib.rs::go"))
            || (a.contains("lib.rs::go") && b.contains("lib.rs::run"))
    }), "run() and go() are near-duplicates: {pairs:?}");
}


#[test]
fn query_source_trace_type_and_deps_id() {
    let dir = fixture_dir("agent");
    index(&dir, ".carto");
    let graph = dir.join(".carto");

    let o = query(&graph, &["source", "file:crates/alpha/src/lib.rs"]);
    assert_eq!(o.status.code(), Some(0));
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert!(v["text"].as_str().unwrap().contains("pub fn run()"), "whole file text: {v}");

    let o = query(&graph, &["source", "symbol:crates/alpha/src/lib.rs::run", "--json"]);
    assert_eq!(o.status.code(), Some(0));
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let t = v["text"].as_str().unwrap();
    assert!(t.contains("helper() + go()"), "symbol span slice: {t}");
    assert!(!t.contains("mod util"), "symbol slice must not be the whole file: {t}");

    let o = query(&graph, &["source", "package:alpha"]);
    assert_eq!(o.status.code(), Some(1), "node without source text -> exit 1");
    let o = query(&graph, &["source", "bogus:x"]);
    assert_eq!(o.status.code(), Some(2), "unknown node -> exit 2");

    let o = query(&graph, &["deps", "package:alpha", "--type", "imports"]);
    assert_eq!(o.status.code(), Some(0));
    let text = String::from_utf8_lossy(&o.stdout);
    for line in text.lines() {
        let v: Value = serde_json::from_str(line).unwrap();
        assert!(v.get("id").is_some(), "deps items carry id: {line}");
    }
    assert!(text.contains("\"id\":\"package:beta\""), "neighbor id present: {text}");

    let o = query(&graph, &["trace", "file:crates/alpha/src/lib.rs", "file:crates/beta/src/lib.rs", "--type", "imports", "--json"]);
    assert_eq!(o.status.code(), Some(0));
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let paths = v["paths"].as_array().unwrap();
    assert!(!paths.is_empty(), "import path alpha->beta expected: {v}");
    for p in paths {
        for k in p["edge_kinds"].as_array().unwrap() {
            assert_eq!(k.as_str().unwrap(), "imports", "trace --type must filter edge kinds: {p}");
        }
    }
}


#[test]
fn query_grep_cards_and_tiers() {
    let dir = fixture_dir("cards");
    index(&dir, ".carto");
    let graph = dir.join(".carto");

    let o = query(&graph, &["grep", "helper"]);
    assert_eq!(o.status.code(), Some(0));
    let hits: Vec<Value> = String::from_utf8_lossy(&o.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let util = hits
        .iter()
        .find(|h| h["path"] == "crates/alpha/src/util.rs")
        .expect("grep finds util.rs");
    assert_eq!(util["line"], 1);
    assert!(util["col"].as_u64().unwrap() >= 1);
    assert!(util["text"].as_str().unwrap().contains("pub fn helper"));

    let o = query(&graph, &["grep", "run", "--path", "crates/beta"]);
    assert!(String::from_utf8_lossy(&o.stdout).contains("crates/beta/src/lib.rs"), "grep --path filter");

    let o = query(&graph, &["grep", "zzz-no-such-string"]);
    assert_eq!(o.status.code(), Some(1), "grep no match -> exit 1");

    let o = query(&graph, &["deps", "symbol:crates/alpha/src/lib.rs::run", "--out", "--type", "calls", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let helper = v["edges"].as_array().unwrap().iter()
        .find(|e| e["id"] == "symbol:crates/alpha/src/util.rs::helper")
        .expect("run->helper edge");
    assert!(helper["node"]["signature"].as_str().unwrap().contains("pub fn helper"), "node card on deps item: {helper}");

    let o = query(&graph, &["impact", "package:beta", "--full"]);
    let items: Vec<Value> = String::from_utf8_lossy(&o.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let alpha = items.iter().find(|i| i["id"] == "package:alpha").expect("alpha in impact(beta)");
    assert_eq!(alpha["label"], "alpha");
    assert!(alpha["hop"].as_u64().unwrap() >= 1);
    let o = query(&graph, &["impact", "package:beta"]);
    let text = String::from_utf8_lossy(&o.stdout);
    assert!(text.lines().all(|l| !l.contains("\"signature\"")), "impact default is brief: {text}");

    let o = query(&graph, &["subgraph", "file:crates/alpha/src/lib.rs", "--type", "imports", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let used: Vec<&str> = v["used"].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    assert!(used.contains(&"file:crates/alpha/src/util.rs"), "imports traversal reaches util.rs: {used:?}");
    assert!(!used.contains(&"module:crates/alpha/src/lib.rs::util"), "contains filtered out: {used:?}");

    let o = query(&graph, &["subgraph", "file:crates/alpha/src/lib.rs", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let used: Vec<&str> = v["used"].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    assert!(used.contains(&"module:crates/alpha/src/lib.rs::util"), "unfiltered keeps contains: {used:?}");
}

#[test]
fn query_ux_suggestions_coverage_external_and_empty() {
    let dir = fixture_dir("ux");
    index(&dir, ".carto");
    let graph = dir.join(".carto");

    let o = query(&graph, &["node", "package:alpah"]);
    assert_eq!(o.status.code(), Some(2), "unknown node -> exit 2");
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("did you mean:") && err.contains("package:alpha"), "suggestion in error: {err}");

    let o = query(&graph, &["coverage", "symbol:crates/alpha/src/lib.rs::run", "--json"]);
    assert_eq!(o.status.code(), Some(0));
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let tests: Vec<&str> = v["tests"].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    assert!(tests.contains(&"test:crates/alpha/src/lib.rs::test_run"), "coverage(run) lists test_run: {tests:?}");

    let o = query(&graph, &["coverage", "file:crates/alpha/src/lib.rs", "--json"]);
    assert_eq!(o.status.code(), Some(0));
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert!(v["count"].as_u64().unwrap() >= 1, "file coverage finds tests in file: {v}");

    let o = query(&graph, &["coverage", "symbol:crates/alpha/src/util.rs::helper", "--json"]);
    assert_eq!(o.status.code(), Some(0));
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let tests: Vec<&str> = v["tests"].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    assert_eq!(v["direct"], 0, "helper has no direct tests edge: {v}");
    assert!(tests.contains(&"test:crates/alpha/src/lib.rs::test_run"),
        "transitive coverage: test_run covers helper via run->helper call: {tests:?}");

    let o = query(&graph, &["suggest", "symbol:crates/alpha/src/lib.rs::run", "--json"]);
    assert_eq!(o.status.code(), Some(0));
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert_eq!(v["id"], "symbol:crates/alpha/src/lib.rs::run");
    assert!(v["coverageTests"].as_u64().unwrap() >= 1, "suggest reports coverage: {v}");
    assert!(v["suggestions"].as_array().unwrap().iter().all(|s| s["kind"].is_string()), "suggestions: {v}");

    let o = query(&graph, &["deps", "file:crates/alpha/src/lib.rs", "--external", "--json"]);
    assert_eq!(o.status.code(), Some(0));
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert!(v.get("external").is_some(), "--external adds external map: {v}");

    let o = query(&graph, &["deps", "file:crates/alpha/src/lib.rs", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert!(v.get("external").is_none(), "no --external -> no external key: {v}");

    let o = query(&graph, &["search", "zzz-no-such-thing", "--kind", "package"]);
    assert_eq!(o.status.code(), Some(1), "empty result -> exit 1");
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("\"empty\":true") || err.contains("\"empty\": true"), "explicit empty marker on stderr: {err}");
    assert!(o.stdout.is_empty(), "stdout stays clean for piping");

    let mut cmd = carto();
    cmd.args(["validate", "--graph"]).arg(graph.join("graph.db")).arg("--json");
    let o = run(&mut cmd);
    assert_eq!(o.status.code(), Some(0));
    let text = String::from_utf8_lossy(&o.stdout);
    assert_eq!(text.lines().count(), 1, "validate --json is a single line: {text}");
    let v: Value = serde_json::from_str(text.trim()).unwrap();
    assert_eq!(v["ok"], true);
}


#[test]
fn deps_brief_is_default_and_full_fields_selectable() {
    let dir = fixture_dir("brief");
    index(&dir, ".carto");
    let graph = dir.join(".carto");
    let o = query(&graph, &["deps", "symbol:crates/alpha/src/lib.rs::run", "--out", "--type", "calls"]);
    let text = String::from_utf8_lossy(&o.stdout);
    for line in text.lines() {
        let v: Value = serde_json::from_str(line).unwrap();
        assert!(v.get("node").is_none(), "brief line carries no full node: {line}");
        assert!(v.get("id").is_some() && v.get("type").is_some() && v.get("confidence").is_some() && v.get("path").is_some());
        assert!(line.len() < 200, "brief line under 200 bytes: {line}");
    }
    let o = query(&graph, &["deps", "symbol:crates/alpha/src/lib.rs::run", "--out", "--type", "calls", "--full"]);
    let text = String::from_utf8_lossy(&o.stdout);
    assert!(text.contains("\"node\""), "--full keeps today's output: {text}");
    let o = query(&graph, &["deps", "symbol:crates/alpha/src/lib.rs::run", "--out", "--type", "calls", "--fields", "id,reason"]);
    let text = String::from_utf8_lossy(&o.stdout);
    for line in text.lines() {
        let v: Value = serde_json::from_str(line).unwrap();
        assert!(v.as_object().unwrap().keys().all(|k| k == "id" || k == "reason"), "only chosen fields: {line}");
    }
}

#[test]
fn index_changed_reports_stale_and_reindexes_fast() {
    let dir = fixture_dir("changed");
    index(&dir, ".carto");
    let graph = dir.join(".carto");
    let target = dir.join("crates/alpha/src/util.rs");
    fs::write(&target, "pub fn helper() -> u32 {\n    42\n}\n").unwrap();
    let o = query(&graph, &["node", "symbol:crates/alpha/src/util.rs::helper", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert_eq!(v["stale"], json!(["crates/alpha/src/util.rs"]), "edited file is stale: {v}");
    let mut cmd = carto();
    cmd.args(["index", "--root", dir.to_str().unwrap(), "--out", graph.to_str().unwrap(), "--changed"]);
    let t = std::time::Instant::now();
    let o = run(&mut cmd);
    assert_eq!(o.status.code(), Some(0), "index --changed: {}", String::from_utf8_lossy(&o.stderr));
    let v: Value = stdout_json(&o);
    assert_eq!(v["changed"], json!(["crates/alpha/src/util.rs"]));
    assert!(t.elapsed().as_secs() < 3, "index --changed under 3s: {:?}", t.elapsed());
    let o = query(&graph, &["node", "symbol:crates/alpha/src/util.rs::helper", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert!(v.get("stale").is_none(), "no stale after reindex: {v}");
    assert_eq!(v["signature"], "pub fn helper() -> u32");
}

#[test]
fn dupes_protocol_groups_by_shared_abi_names() {
    let dir = std::env::temp_dir().join(format!("carto-fixture-proto-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let files: &[(&str, &str)] = &[
        (".gitignore", "/.carto\n"),
        (".carto.toml", "languages = [\"rust\", \"typescript\"]\n\n[repo]\nname = \"proto\"\n"),
        ("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n"),
        ("crates/abi/Cargo.toml", "[package]\nname = \"abi\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
        (
            "crates/abi/src/lib.rs",
            "#[no_mangle]\npub extern \"C\" fn widget_alloc(len: usize) -> usize {\n    len\n}\n#[no_mangle]\npub extern \"C\" fn widget_invoke(ptr: usize) -> usize {\n    ptr\n}\n",
        ),
        ("web/a.mjs", "const ex = getExports();\nexport function runA(p) {\n  const ptr = ex.widget_alloc(p.length);\n  return ex.widget_invoke(ptr);\n}\n"),
        ("tools/b.mjs", "const ex = getExports();\nexport function runB(p) {\n  const ptr = ex.widget_alloc(p.length);\n  return ex.widget_invoke(ptr);\n}\n"),
        ("web/unrelated.ts", "export function format(x: number) {\n  return x.toFixed(2);\n}\n"),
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
    let o = query(&graph, &["dupes", "--protocol", "--by", "file", "--min-loc", "1", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let groups = v["groups"].as_array().unwrap();
    let hit = groups.iter().find(|g| {
        let ps: Vec<&str> = g["paths"].as_array().unwrap().iter().filter_map(|x| x.as_str()).collect();
        ps.iter().any(|p| p.contains("a.mjs")) && ps.iter().any(|p| p.contains("b.mjs"))
    });
    assert!(hit.is_some(), "a.mjs and b.mjs share the ABI protocol: {v}");
    let o = query(&graph, &["dupes", "--protocol", "--between", "web", "tools", "--min-loc", "1", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let pairs = v["pairs"].as_array().unwrap();
    assert!(
        pairs.iter().any(|p| {
            let a = p["pathA"].as_str().unwrap_or("");
            let b = p["pathB"].as_str().unwrap_or("");
            (a.contains("a.mjs") && b.contains("b.mjs")) || (b.contains("a.mjs") && a.contains("b.mjs"))
        }),
        "--between web tools shows the a/b pair: {v}"
    );
}

#[test]
fn dupes_protocol_survives_multibyte_idents() {
    let dir = std::env::temp_dir().join(format!("carto-fixture-proto-utf8-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let files: &[(&str, &str)] = &[
        (".gitignore", "/.carto\n"),
        (".carto.toml", "languages = [\"rust\", \"typescript\"]\n\n[repo]\nname = \"proto-utf8\"\n"),
        ("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n"),
        ("crates/abi/Cargo.toml", "[package]\nname = \"abi\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
        (
            "crates/abi/src/lib.rs",
            "#[no_mangle]\npub extern \"C\" fn widget_alloc(len: usize) -> usize {\n    len\n}\n",
        ),
        (
            "web/a.mjs",
            "// 設定ファイル: multibyte comment\nexport function runA(p) {\n  const 設定 = getExports();\n  const ptr = 設定.widget_alloc(p.length);\n  return ptr;\n}\n",
        ),
        ("tools/b.mjs", "const ex = getExports();\nexport function runB(p) {\n  return ex.widget_alloc(p.length);\n}\n"),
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
    let o = query(&graph, &["dupes", "--protocol", "--by", "file", "--min-loc", "1", "--json"]);
    let stderr = String::from_utf8_lossy(&o.stderr);
    assert!(!stderr.contains("panicked"), "dupes --protocol must not panic on multibyte idents: {stderr}");
    assert_eq!(o.status.code(), Some(0), "dupes --protocol failed: {stderr}");
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout))
        .unwrap_or_else(|e| panic!("output must be JSON, not a panic: {e}: {}", String::from_utf8_lossy(&o.stdout)));
    let groups = v["groups"].as_array().unwrap();
    let hit = groups.iter().find(|g| {
        let ps: Vec<&str> = g["paths"].as_array().unwrap().iter().filter_map(|x| x.as_str()).collect();
        ps.iter().any(|p| p.contains("a.mjs")) && ps.iter().any(|p| p.contains("b.mjs"))
    });
    assert!(hit.is_some(), "a.mjs and b.mjs share the ABI protocol despite multibyte idents: {v}");
}

#[test]
fn suggest_blast_radius_uses_semantic_edges_only() {
    let dir = fixture_dir("radius");
    index(&dir, ".carto");
    let graph = dir.join(".carto");
    let o = query(&graph, &["suggest", "symbol:crates/alpha/src/lib.rs::run", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let n = v["impactSet"].as_u64().unwrap();
    assert!(n < 200, "semantic radius is small: {n}");
    assert!(n >= 1, "radius still lists real callers: {n}");
}

#[test]
fn plan_lists_tests_regenerate_docs_copies_risk() {
    let dir = std::env::temp_dir().join(format!("carto-fixture-plan-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let files: &[(&str, &str)] = &[
        (".gitignore", "/.carto\n"),
        (".carto.toml", "languages = [\"rust\"]\n\n[repo]\nname = \"plan\"\n\n[[generated]]\npath = \"assemblies\"\nrecipe = \"just:caps\"\nfast_recipe = \"just:caps-fast\"\nfast_when = [\"crates/cap-*/*\"]\n"),
        ("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n"),
        ("crates/app/Cargo.toml", "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
        (
            "crates/app/src/lib.rs",
            "pub fn compute(x: u32) -> u32 {\n    x + 1\n}\n",
        ),
        (
            "crates/app/tests/app_test.rs",
            "use app::compute;\n#[test]\nfn computes() {\n    assert_eq!(compute(1), 2);\n}\n",
        ),
        ("docs/notes.md", "# Notes\nSee crates/app/src/lib.rs compute.\n"),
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
    let mut cmd = carto();
    cmd.args(["plan", "symbol:crates/app/src/lib.rs::compute", "--root", dir.to_str().unwrap(), "--graph"])
        .arg(dir.join(".carto/graph.db"))
        .arg("--json");
    let o = run(&mut cmd);
    assert_eq!(o.status.code(), Some(0), "plan: {}", String::from_utf8_lossy(&o.stderr));
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let cmds: Vec<&str> = v["tests"].as_array().unwrap().iter().filter_map(|t| t["command"].as_str()).collect();
    assert!(cmds.iter().any(|c| *c == "cargo test -p app --test app_test"), "plan lists the covering cargo command: {cmds:?}");
    assert!(v["docs"].as_array().unwrap().iter().any(|d| d["doc"].as_str().unwrap_or("").contains("notes.md")), "plan lists referencing docs: {v}");
    assert!(v["regenerate"].is_array());
    assert!(v["risk"].is_array());
}

#[test]
fn plan_lists_tests_for_single_package_repo() {
    let dir = std::env::temp_dir().join(format!("carto-fixture-plan-solo-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let files: &[(&str, &str)] = &[
        (".gitignore", "/.carto\n"),
        (".carto.toml", "languages = [\"rust\"]\n\n[repo]\nname = \"solo\"\n"),
        ("Cargo.toml", "[package]\nname = \"solo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
        (
            "src/lib.rs",
            "pub fn compute(x: u32) -> u32 {\n    x + 1\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn computes() {\n        assert_eq!(super::compute(1), 2);\n    }\n}\n",
        ),
        (
            "tests/it.rs",
            "use solo::compute;\n#[test]\nfn integrates() {\n    assert_eq!(compute(2), 3);\n}\n",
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
    index(&dir, ".carto");
    let mut cmd = carto();
    cmd.args(["plan", "symbol:src/lib.rs::compute", "--root", dir.to_str().unwrap(), "--graph"])
        .arg(dir.join(".carto/graph.db"))
        .arg("--json");
    let o = run(&mut cmd);
    assert_eq!(o.status.code(), Some(0), "plan: {}", String::from_utf8_lossy(&o.stderr));
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let cmds: Vec<&str> = v["tests"].as_array().unwrap().iter().filter_map(|t| t["command"].as_str()).collect();
    assert!(cmds.iter().any(|c| *c == "cargo test -p solo --test it"), "plan lists integration test target: {cmds:?}");
    assert!(
        cmds.iter().any(|c| *c == "cargo test -p solo tests::computes"),
        "plan lists unit test: {cmds:?}"
    );
}

#[test]
fn overview_combines_stats_modules_hotspots_smells() {
    let dir = fixture_dir("overview");
    index(&dir, ".carto");
    let graph = dir.join(".carto");
    let o = query(&graph, &["overview", "--json"]);
    assert_eq!(o.status.code(), Some(0), "overview: {}", String::from_utf8_lossy(&o.stderr));
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert!(v["stats"]["byKind"]["symbol"].as_u64().unwrap() > 0, "stats embedded: {v}");
    assert!(v["packages"].as_array().unwrap().iter().any(|p| p.as_str().unwrap().starts_with("package:")));
    assert!(!v["modules"].as_array().unwrap().is_empty(), "modules listed: {v}");
    assert!(!v["hotspotsTop5"].as_array().unwrap().is_empty());
    assert!(v["smellsTop5"].is_array());
}
