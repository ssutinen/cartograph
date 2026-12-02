#![allow(unused_imports)]
mod common;
use common::*;
use serde_json::Value;
use std::fs;
use std::path::PathBuf;

fn pinned_fixture(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("carto-fixture-{}-{}", tag, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let files: &[(&str, &str)] = &[
        (".gitignore", "/.carto\n"),
        (".carto.toml", "languages = [\"rust\", \"typescript\"]\n\n[repo]\nname = \"pinned\"\n"),
        ("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n"),
        (
            "crates/analysis/Cargo.toml",
            "[package]\nname = \"analysis\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        (
            "crates/analysis/src/lib.rs",
            "pub mod exports;\npub mod inner;\n\npub use exports::*;\npub use exports::renamed_src as alias_named;\n\npub fn compute(x: u32) -> u32 {\n    x + 1\n}\n\npub fn helper(x: u32) -> u32 {\n    x * 2\n}\n\npub struct Other {\n    pub name: String,\n}\n",
        ),
        (
            "crates/analysis/src/inner.rs",
            "pub fn deep(x: u32) -> u32 {\n    x\n}\n",
        ),
        (
            "crates/analysis/src/exports.rs",
            "pub mod sub;\n\npub use sub::*;\n\npub fn named() -> u32 {\n    1\n}\n\npub fn renamed_src() -> u32 {\n    2\n}\n",
        ),
        (
            "crates/analysis/src/exports/sub.rs",
            "pub fn chained() -> u32 {\n    3\n}\n",
        ),
        (
            "crates/cap/Cargo.toml",
            "[package]\nname = \"cap\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\nanalysis = { path = \"../analysis\" }\n",
        ),
        (
            "crates/cap/src/lib.rs",
            "use analysis::compute;\n\npub struct Wrap {\n    pub val: u32,\n    pub name: String,\n}\n\npub enum Resp {\n    Ok2 { payload: u32 },\n}\n\npub fn dispatch() -> Resp {\n    compute(1);\n    Resp::Ok2 { payload: analysis::inner::deep(2) }\n}\n\npub fn make_wrap() -> Wrap {\n    let base = Wrap { val: 0, name: String::new() };\n    Wrap { val: analysis::helper(3), name: format!(\"{}\", base.name), ..base }\n}\n\npub fn in_macro() -> Vec<Wrap> {\n    vec![Wrap { val: analysis::inner::deep(4), name: String::new() }]\n}\n\npub fn shorthand() -> Wrap {\n    let val = 9;\n    Wrap { val, name: String::new() }\n}\n\npub fn via_glob() -> u32 {\n    analysis::named() + analysis::alias_named() + analysis::chained()\n}\n\npub fn read_ambiguous(o: &analysis::Other, w: &Wrap) -> String {\n    format!(\"{}{}\", o.name, w.name)\n}\n",
        ),
        ("web/package.json", "{\"name\": \"pinned-web\", \"private\": true}\n"),
        (
            "web/src/core/engine.ts",
            "export function ask(q: string): string {\n  return q;\n}\n\nexport function keep(x: number): number {\n  return x;\n}\n",
        ),
        ("web/src/more.ts", "export function load(f: string): string {\n  return f;\n}\n"),
        ("web/src/renamed.ts", "export function orig(): number {\n  return 1;\n}\n"),
        (
            "web/src/engine.ts",
            "export * from \"./core/engine.ts\";\nexport { load } from \"./more.ts\";\nexport { orig as renamed } from \"./renamed.ts\";\n",
        ),
        ("web/src/chain.ts", "export * from \"./engine.ts\";\n"),
        ("web/src/amb1.ts", "export function dup(): number {\n  return 1;\n}\n"),
        ("web/src/amb2.ts", "export function dup(): number {\n  return 2;\n}\n"),
        (
            "web/src/amb.ts",
            "export * from \"./amb1.ts\";\nexport * from \"./amb2.ts\";\n",
        ),
        ("web/src/cycleA.ts", "export * from \"./cycleB.ts\";\n"),
        ("web/src/cycleB.ts", "export * from \"./cycleA.ts\";\n"),
        (
            "web/src/page.ts",
            "import { ask, keep, load, renamed } from \"./engine\";\nimport { ask as ask2 } from \"./chain\";\nimport { dup } from \"./amb\";\n\nconst bootVal = ask(\"init\");\n\nexport const boot = () => {\n  ask(\"a\");\n  keep(1);\n  load(\"f\");\n  renamed();\n  ask2(\"b\");\n  dup();\n  return bootVal;\n};\n",
        ),
        (
            "web/src/comp.svelte",
            "<script lang=\"ts\">\n  import { ask } from \"./engine\";\n  export function go() {\n    ask(\"svelte-fn\");\n  }\n</script>\n<div>{ask(\"markup\")}</div>\n",
        ),
        (
            "web/src/use.ts",
            "export function show(r: { name: string }) {\n  return r.name;\n}\n",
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

fn calls_edges(dir: &PathBuf) -> Vec<(String, String, String, Option<String>)> {
    let out = dir.join("export.json");
    export(&dir.join(".carto"), &out);
    let v: Value = serde_json::from_str(&fs::read_to_string(&out).unwrap()).unwrap();
    let mut edges: Vec<(String, String, String, Option<String>)> = v["edges"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["type"] == "calls")
        .map(|e| {
            (
                e["from"].as_str().unwrap().to_string(),
                e["to"].as_str().unwrap().to_string(),
                e["confidence"].as_str().unwrap().to_string(),
                e["reason"].as_str().map(|s| s.to_string()),
            )
        })
        .collect();
    edges.sort();
    edges.dedup();
    edges
}

fn has_edge(edges: &[(String, String, String, Option<String>)], from: &str, to: &str, conf: &str) -> bool {
    edges.iter().any(|(f, t, c, _)| f == from && t == to && c == conf)
}

fn query_json(graph: &std::path::Path, args: &[&str]) -> Value {
    let o = query(graph, args);
    let text = String::from_utf8_lossy(&o.stdout);
    if text.trim().is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&text).unwrap()
    }
}

#[test]
fn pinned_recall_fixture_exact_calls_edge_set() {
    let dir = pinned_fixture("pinned");
    index(&dir, ".carto");
    let graph = dir.join(".carto");

    let mut cmd = carto();
    cmd.args(["validate", "--graph"]).arg(graph.join("graph.db"));
    let o = run(&mut cmd);
    assert_eq!(o.status.code(), Some(0), "validate: {}", String::from_utf8_lossy(&o.stdout));

    let edges = calls_edges(&dir);
    let d = "symbol:crates/cap/src/lib.rs::dispatch";
    let mw = "symbol:crates/cap/src/lib.rs::make_wrap";
    let im = "symbol:crates/cap/src/lib.rs::in_macro";
    let vg = "symbol:crates/cap/src/lib.rs::via_glob";
    let compute = "symbol:crates/analysis/src/lib.rs::compute";
    let helper = "symbol:crates/analysis/src/lib.rs::helper";
    let deep = "symbol:crates/analysis/src/inner.rs::deep";
    let named = "symbol:crates/analysis/src/exports.rs::named";
    let renamed = "symbol:crates/analysis/src/exports.rs::renamed_src";
    let chained = "symbol:crates/analysis/src/exports/sub.rs::chained";

    assert!(has_edge(&edges, d, compute, "certain"), "plain call through use: {edges:?}");
    assert!(
        has_edge(&edges, d, deep, "certain"),
        "call inside enum-variant struct literal field value: {edges:?}"
    );
    assert!(
        has_edge(&edges, mw, helper, "certain"),
        "call inside struct literal field value: {edges:?}"
    );
    assert!(
        has_edge(&edges, im, deep, "inferred"),
        "call inside struct literal in macro argument: {edges:?}"
    );
    assert!(has_edge(&edges, vg, named, "certain"), "call through pub use glob: {edges:?}");
    assert!(has_edge(&edges, vg, renamed, "certain"), "call through renamed pub use: {edges:?}");
    assert!(has_edge(&edges, vg, chained, "certain"), "call through two-level pub use glob chain: {edges:?}");

    let ask = "symbol:web/src/core/engine.ts::ask";
    let keep = "symbol:web/src/core/engine.ts::keep";
    let load = "symbol:web/src/more.ts::load";
    let orig = "symbol:web/src/renamed.ts::orig";
    let boot = "symbol:web/src/page.ts::boot";
    let go = "symbol:web/src/comp.svelte::go";
    assert!(has_edge(&edges, boot, ask, "certain"), "call through star re-export barrel: {edges:?}");
    assert!(has_edge(&edges, boot, keep, "certain"), "second name through star re-export: {edges:?}");
    assert!(has_edge(&edges, boot, load, "certain"), "call through named re-export: {edges:?}");
    assert!(has_edge(&edges, boot, orig, "certain"), "call through renamed re-export: {edges:?}");
    assert!(has_edge(&edges, go, ask, "certain"), "svelte script call through barrel: {edges:?}");
    assert!(
        has_edge(&edges, "file:web/src/comp.svelte", ask, "certain"),
        "svelte markup call through barrel: {edges:?}"
    );
    assert!(
        has_edge(&edges, "file:web/src/page.ts", ask, "certain"),
        "ts const initializer call: {edges:?}"
    );

    let dup1 = "symbol:web/src/amb1.ts::dup";
    let dup2 = "symbol:web/src/amb2.ts::dup";
    let amb_edges: Vec<&(String, String, String, Option<String>)> = edges
        .iter()
        .filter(|(f, t, _, r)| f == boot && (t == dup1 || t == dup2))
        .collect();
    assert_eq!(amb_edges.len(), 2, "double star re-export marks both candidates: {edges:?}");
    assert!(
        amb_edges.iter().all(|(_, _, c, r)| *c == "inferred" && r.as_deref() == Some("ambiguous-reexport")),
        "ambiguity reason pinned: {amb_edges:?}"
    );

    let expected: Vec<(String, String, String, Option<String>)> = vec![
        (boot.to_string(), ask.to_string(), "certain".to_string(), None),
        (boot.to_string(), keep.to_string(), "certain".to_string(), None),
        (boot.to_string(), load.to_string(), "certain".to_string(), None),
        (boot.to_string(), orig.to_string(), "certain".to_string(), None),
        (boot.to_string(), dup1.to_string(), "inferred".to_string(), Some("ambiguous-reexport".to_string())),
        (boot.to_string(), dup2.to_string(), "inferred".to_string(), Some("ambiguous-reexport".to_string())),
        (d.to_string(), compute.to_string(), "certain".to_string(), None),
        (d.to_string(), deep.to_string(), "certain".to_string(), None),
        (mw.to_string(), helper.to_string(), "certain".to_string(), None),
        (im.to_string(), deep.to_string(), "inferred".to_string(), Some("macro-body".to_string())),
        (vg.to_string(), named.to_string(), "certain".to_string(), None),
        (vg.to_string(), renamed.to_string(), "certain".to_string(), None),
        (vg.to_string(), chained.to_string(), "certain".to_string(), None),
        (go.to_string(), ask.to_string(), "certain".to_string(), None),
        ("file:web/src/comp.svelte".to_string(), ask.to_string(), "certain".to_string(), None),
        ("file:web/src/page.ts".to_string(), ask.to_string(), "certain".to_string(), None),
    ];
    let mut expected = expected;
    expected.sort();
    assert_eq!(edges, expected, "exact pinned calls edge set");

    let v = query_json(&graph, &["deps", dup1, "--in", "--type", "calls", "--json"]);
    assert!(
        v["edges"].as_array().map(|a| a.is_empty()).unwrap_or(true),
        "ambiguous edges are skipped by default: {v}"
    );
    let v = query_json(&graph, &["deps", dup1, "--in", "--type", "calls", "--include-ambiguous", "--json"]);
    let reasons: Vec<&str> = v["edges"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["reason"].as_str())
        .collect();
    assert!(reasons.contains(&"ambiguous-reexport"), "--include-ambiguous shows them: {v}");
}

#[test]
fn struct_literal_fields_produce_constructs_and_no_ambiguous_read_edges() {
    let dir = pinned_fixture("pinned-fields");
    index(&dir, ".carto");
    let graph = dir.join(".carto");

    let payload = "symbol:crates/cap/src/lib.rs::Ok2::payload";
    let o = query(&graph, &["deps", payload, "--in", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let kinds: Vec<&str> = v["edges"].as_array().unwrap().iter().map(|e| e["type"].as_str().unwrap()).collect();
    assert!(kinds.contains(&"constructs"), "enum variant literal constructs edge: {kinds:?}");

    let wrap_val = "symbol:crates/cap/src/lib.rs::Wrap::val";
    let o = query(&graph, &["deps", wrap_val, "--in", "--type", "constructs", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let froms: Vec<&str> = v["edges"].as_array().unwrap().iter().map(|e| e["from"].as_str().unwrap()).collect();
    for f in ["make_wrap", "in_macro", "shorthand"] {
        assert!(
            froms.contains(&format!("symbol:crates/cap/src/lib.rs::{f}").as_str()),
            "{f} constructs Wrap::val: {froms:?}"
        );
    }

    let wrap_name = "symbol:crates/cap/src/lib.rs::Wrap::name";
    let o = query(&graph, &["deps", wrap_name, "--in", "--type", "reads", "--include-ambiguous", "--json"]);
    let text = String::from_utf8_lossy(&o.stdout);
    let readers: Vec<String> = if text.trim().is_empty() {
        Vec::new()
    } else {
        let v: Value = serde_json::from_str(&text).unwrap();
        v["edges"].as_array().unwrap().iter().map(|e| e["from"].as_str().unwrap().to_string()).collect()
    };
    assert!(
        readers.iter().all(|r| r.starts_with("symbol:crates/") || r.starts_with("test:crates/")),
        "no cross-language name-only reads edges, even with --include-ambiguous: {readers:?}"
    );
    assert!(
        !readers.iter().any(|r| r.contains("web/")),
        "web/use.ts r.name must not reach the rust field: {readers:?}"
    );

    let o = query(&graph, &["node", wrap_name, "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert_eq!(
        v["ambiguous_reads"].as_u64(),
        Some(3),
        "name-only ambiguous reads counted on the field node, not stored as edges: {v}"
    );

    let out = dir.join("export.json");
    export(&graph, &out);
    let v: Value = serde_json::from_str(&fs::read_to_string(&out).unwrap()).unwrap();
    let mut reasons: Vec<&str> = v["edges"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["reason"].as_str())
        .filter(|r| r.contains("ambiguous"))
        .collect();
    reasons.sort();
    reasons.dedup();
    assert_eq!(
        reasons,
        vec!["ambiguous-reexport"],
        "no field-name-ambiguous edges are stored anymore: {reasons:?}"
    );
    assert!(
        v["edges"].as_array().unwrap().iter().all(|e| !(e["type"] == "reads" && e["reason"].as_str().map(|r| r.contains("ambiguous")).unwrap_or(false))),
        "no ambiguous reads edges at all"
    );
}
