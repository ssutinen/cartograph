#![allow(unused_imports)]
mod common;
use common::*;
use serde_json::Value;
use std::fs;
use std::path::PathBuf;

fn fixture(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("carto-fixture-{}-{}", tag, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let files: &[(&str, &str)] = &[
        (".gitignore", "/.carto\n"),
        (".carto.toml", "languages = [\"rust\", \"typescript\"]\n\n[repo]\nname = \"fields\"\n"),
        ("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n"),
        ("crates/app/Cargo.toml", "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
        (
            "crates/app/src/lib.rs",
            "pub struct Overlap {\n    pub a: String,\n    pub stack_stop: Option<String>,\n}\n\npub fn make() -> Overlap {\n    Overlap { a: \"x\".into(), stack_stop: None }\n}\n\n#[cfg(test)]\nmod tests {\n    use super::*;\n    #[test]\n    fn reads_field() {\n        let o = make();\n        assert!(o.stack_stop.is_none());\n    }\n}\n",
        ),
        ("web/types.ts", "export interface Row {\n  stack_stop: string | null;\n  a: string;\n}\n"),
        ("web/use.ts", "import type { Row } from \"./types\";\nexport function show(r: Row) {\n  return r.stack_stop;\n}\n"),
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
fn struct_fields_are_nodes_with_constructs_and_reads_edges() {
    let dir = fixture("fields");
    index(&dir, ".carto");
    let graph = dir.join(".carto");
    let field = "symbol:crates/app/src/lib.rs::Overlap::stack_stop";
    let o = query(&graph, &["deps", field, "--in", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let kinds: Vec<(&str, &str)> = v["edges"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| (e["type"].as_str().unwrap(), e["id"].as_str().unwrap()))
        .collect();
    assert!(
        kinds.contains(&("constructs", "symbol:crates/app/src/lib.rs::make")),
        "make constructs the field: {kinds:?}"
    );
    assert!(
        kinds.iter().any(|(t, id)| *t == "reads" && id.contains("reads_field")),
        "test reads the field: {kinds:?}"
    );
    let o = query(&graph, &["search", "stack_stop", "--kind", "symbol", "--limit", "5"]);
    let text = String::from_utf8_lossy(&o.stdout);
    assert!(text.contains(field), "search finds the field: {text}");
    assert!(text.contains("web/types.ts"), "ts interface field is indexed too: {text}");
}

#[test]
fn bindings_config_links_ts_rs_exports_to_generated_files() {
    let dir = std::env::temp_dir().join(format!("carto-fixture-bind-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let files: &[(&str, &str)] = &[
        (".gitignore", "/.carto\nweb/src/types/\n"),
        (".carto.toml", "languages = [\"rust\", \"typescript\"]\n\n[repo]\nname = \"bind\"\n\n[[bindings]]\ntool = \"ts-rs\"\nout = \"web/src/types\"\n"),
        ("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n"),
        ("crates/app/Cargo.toml", "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
        (
            "crates/app/src/lib.rs",
            "#[derive(ts_rs::TS)]\n#[ts(export)]\npub struct Overlap {\n    pub stack_stop: Option<String>,\n}\n",
        ),
        ("web/src/types/Overlap.ts", "export type Overlap = { stack_stop: string | null, };\n"),
        ("web/src/use.ts", "import type { Overlap } from \"./types/Overlap\";\nexport function show(o: Overlap) {\n  return o.stack_stop;\n}\n"),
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
    let o = query(&graph, &["deps", "symbol:crates/app/src/lib.rs::Overlap::stack_stop", "--out", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let tos: Vec<(&str, &str)> = v["edges"].as_array().unwrap().iter().map(|e| (e["type"].as_str().unwrap(), e["id"].as_str().unwrap())).collect();
    assert!(
        tos.contains(&("generates", "symbol:web/src/types/Overlap.ts::Overlap::stack_stop")),
        "rust field generates ts field: {tos:?}"
    );
    let o = query(&graph, &["deps", "symbol:crates/app/src/lib.rs::Overlap", "--out", "--type", "generates", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let tos: Vec<&str> = v["edges"].as_array().unwrap().iter().filter_map(|e| e["id"].as_str()).collect();
    assert!(tos.contains(&"file:web/src/types/Overlap.ts"), "type generates file: {tos:?}");
}
