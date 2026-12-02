#![allow(unused_imports)]
mod common;
use common::*;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

fn write_fixture(tag: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("carto-fixture-{}-{}", tag, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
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

fn json_out(o: &std::process::Output) -> Value {
    let stdout = String::from_utf8_lossy(&o.stdout);
    if !stdout.trim().is_empty() {
        return serde_json::from_str(&stdout).unwrap();
    }
    serde_json::from_str(&String::from_utf8_lossy(&o.stderr)).unwrap()
}

#[test]
fn intra_crate_file_cycles_are_not_reported() {
    let dir = write_fixture(
        "cyc",
        &[
            (".gitignore", "/.carto\n"),
            (".carto.toml", "languages = [\"rust\"]\n\n[repo]\nname = \"cyc\"\n"),
            ("Cargo.toml", "[workspace]\nmembers = [\"crates/cyc\"]\n"),
            ("crates/cyc/Cargo.toml", "[package]\nname = \"cyc\"\n"),
            (
                "crates/cyc/src/lib.rs",
                "mod left;\nmod right;\npub fn root() -> u8 { left::l() + right::r() }\n",
            ),
            (
                "crates/cyc/src/left.rs",
                "pub fn l() -> u8 { crate::root() }\n",
            ),
            (
                "crates/cyc/src/right.rs",
                "pub fn r() -> u8 { crate::root() + crate::left::l() }\n",
            ),
        ],
    );
    index(&dir, ".carto");
    let graph = dir.join(".carto");
    let o = query(&graph, &["cycles", "--file", "--json"]);
    let v = json_out(&o);
    let empty = v["empty"].as_bool().unwrap_or(false);
    let cycles_empty = v["cycles"]
        .as_array()
        .map(|c| c.is_empty())
        .unwrap_or(true);
    assert!(
        empty || cycles_empty,
        "intra-crate file cycles must not be reported: {v}"
    );
}

#[test]
fn ts_file_cycles_still_detected() {
    let dir = write_fixture(
        "tscyc",
        &[
            (".gitignore", "/.carto\n"),
            (".carto.toml", "languages = [\"typescript\"]\n\n[repo]\nname = \"tscyc\"\n"),
            ("web/package.json", "{\"name\": \"tscyc-web\", \"private\": true}\n"),
            ("web/src/a.ts", "import { b } from \"./b\";\nexport function a() { return b(); }\n"),
            ("web/src/b.ts", "import { a } from \"./a\";\nexport function b() { return a(); }\n"),
        ],
    );
    index(&dir, ".carto");
    let graph = dir.join(".carto");
    let o = query(&graph, &["cycles", "--file", "--json"]);
    let v = json_out(&o);
    let cycles = v["cycles"].as_array().unwrap();
    assert!(!cycles.is_empty(), "real TS file cycle must be detected");
}

#[test]
fn trace_does_not_route_through_docs() {
    let dir = write_fixture(
        "trdoc",
        &[
            (".gitignore", "/.carto\n"),
            (".carto.toml", "languages = [\"rust\"]\n\n[repo]\nname = \"trdoc\"\n"),
            ("Cargo.toml", "[workspace]\nmembers = [\"crates/trdoc\"]\n"),
            ("crates/trdoc/Cargo.toml", "[package]\nname = \"trdoc\"\n"),
            (
                "crates/trdoc/src/lib.rs",
                "pub fn alpha_core() -> u8 { 1 }\npub fn omega_core() -> u8 { 2 }\n",
            ),
            (
                "docs/notes.md",
                "# Notes\n\nalpha_core and omega_core are described here.\n",
            ),
        ],
    );
    index(&dir, ".carto");
    let graph = dir.join(".carto");
    let o = query(
        &graph,
        &[
            "trace",
            "symbol:crates/trdoc/src/lib.rs::alpha_core",
            "symbol:crates/trdoc/src/lib.rs::omega_core",
            "--max-paths",
            "5",
            "--json",
        ],
    );
    let v = json_out(&o);
    for p in v["paths"].as_array().unwrap() {
        for n in p["nodes"].as_array().unwrap() {
            let id = n.as_str().unwrap();
            assert!(
                !id.starts_with("doc:"),
                "trace path must not route through doc nodes: {}",
                serde_json::to_string(p).unwrap()
            );
        }
    }
}

#[test]
fn coverage_falls_back_to_crate_file_when_entry_unresolved() {
    let dir = write_fixture(
        "covfb",
        &[
            (".gitignore", "/.carto\n"),
            (".carto.toml", "languages = [\"rust\"]\n\n[repo]\nname = \"covfb\"\n"),
            ("Cargo.toml", "[workspace]\nmembers = [\"crates/one\"]\n"),
            ("crates/one/Cargo.toml", "[package]\nname = \"one\"\n"),
            (
                "crates/one/src/lib.rs",
                "pub fn handled() -> u8 { 1 }\n",
            ),
            (
                "crates/one/tests/lifecycle_test.rs",
                "#[test]\nfn t_exercises_one() {\n    assert_eq!(one::generated_entry(), one::handled());\n}\n",
            ),
        ],
    );
    index(&dir, ".carto");
    let graph = dir.join(".carto");
    let o = query(&graph, &["coverage", "file:crates/one/src/lib.rs", "--json"]);
    let v = json_out(&o);
    let tests = v["tests"].as_array().unwrap();
    assert!(
        tests.iter().any(|t| t.as_str().unwrap().contains("t_exercises_one")),
        "integration test must cover the crate root file via fallback: {tests:?}"
    );
}

#[test]
fn doc_references_skip_common_names_and_keep_rare_ones() {
    let mut files: Vec<(String, String)> = vec![
        (".gitignore".into(), "/.carto\n".into()),
        (".carto.toml".into(), "languages = [\"rust\"]\n\n[repo]\nname = \"docref\"\n".into()),
        ("Cargo.toml".into(), "[workspace]\nmembers = [\"crates/many\"]\n".into()),
        ("crates/many/Cargo.toml".into(), "[package]\nname = \"many\"\n".into()),
    ];
    for i in 0..7 {
        files.push((format!("crates/many/src/m{i}.rs"), format!("pub fn helper_{i}() -> u8 {{ {i} }}\n")));
    }
    files.push(("crates/many/src/unique.rs".into(), "pub fn zephyr_only_here() -> u8 { 9 }\n".into()));
    files.push(("crates/many/src/lib.rs".into(), "mod m0;\nmod m1;\nmod m2;\nmod m3;\nmod m4;\nmod m5;\nmod m6;\nmod unique;\n".into()));
    let mut refs = String::from("# Refs\n\n");
    for _ in 0..7 {
        refs.push_str("helper ");
    }
    refs.push_str("zephyr_only_here\n");
    files.push(("docs/refs.md".into(), refs));
    let files_ref: Vec<(&str, &str)> = files.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    let dir = write_fixture("docref", &files_ref);
    index(&dir, ".carto");
    let graph = dir.join(".carto");
    let o = query(&graph, &["deps", "doc:docs/refs.md", "--out", "--json"]);
    let v = json_out(&o);
    let edges = v["edges"].as_array().unwrap();
    let targets: Vec<&str> = edges.iter().map(|e| e["to"].as_str().unwrap()).collect();
    assert!(
        targets.iter().any(|t| t.contains("zephyr_only_here")),
        "rare name must still produce a doc reference: {targets:?}"
    );
    assert!(
        !targets.iter().any(|t| t.contains("helper_")),
        "common names (many files) must not produce doc references: {targets:?}"
    );
}

#[test]
fn colocated_doc_references_are_scoped_to_their_package() {
    let dir = write_fixture(
        "docscope",
        &[
            (".gitignore", "/.carto\n"),
            (".carto.toml", "languages = [\"rust\"]\n\n[repo]\nname = \"docscope\"\n"),
            ("Cargo.toml", "[workspace]\nmembers = [\"crates/aaa\", \"crates/bbb\"]\n"),
            ("crates/aaa/Cargo.toml", "[package]\nname = \"aaa\"\n"),
            ("crates/bbb/Cargo.toml", "[package]\nname = \"bbb\"\n"),
            ("crates/aaa/src/lib.rs", "pub fn cyclone_rare() -> u8 { 1 }\n"),
            ("crates/bbb/src/lib.rs", "pub fn cyclone_rare() -> u8 { 2 }\n"),
            ("crates/aaa/OPS.md", "# Ops\n\ncyclone_rare is ours.\n"),
        ],
    );
    index(&dir, ".carto");
    let graph = dir.join(".carto");
    let o = query(&graph, &["deps", "doc:crates/aaa/OPS.md", "--out", "--json"]);
    let v = json_out(&o);
    let edges = v["edges"].as_array().unwrap();
    let targets: Vec<&str> = edges.iter().map(|e| e["to"].as_str().unwrap()).collect();
    assert!(
        targets.iter().any(|t| t.starts_with("symbol:crates/aaa/")),
        "colocated doc must reference its own crate: {targets:?}"
    );
    assert!(
        !targets.iter().any(|t| t.starts_with("symbol:crates/bbb/")),
        "colocated doc must not reference other crates: {targets:?}"
    );
}

#[test]
fn search_matches_doc_titles() {
    let dir = write_fixture(
        "docsearch",
        &[
            (".gitignore", "/.carto\n"),
            (".carto.toml", "languages = [\"rust\"]\n\n[repo]\nname = \"docsearch\"\n"),
            ("Cargo.toml", "[workspace]\nmembers = [\"crates/empty\"]\n"),
            ("crates/empty/Cargo.toml", "[package]\nname = \"empty\"\n"),
            ("crates/empty/src/lib.rs", "pub fn nothing() {}\n"),
            ("docs/architecture/bus.md", "# The capability bus\n\nBus docs.\n"),
        ],
    );
    index(&dir, ".carto");
    let graph = dir.join(".carto");
    let o = query(&graph, &["search", "capability", "--kind", "doc", "--json"]);
    let v = json_out(&o);
    let results = v["results"].as_array().unwrap();
    assert!(
        results.iter().any(|r| r["id"].as_str().unwrap() == "doc:docs/architecture/bus.md"),
        "doc title match must find bus.md: {results:?}"
    );
    let o = query(&graph, &["search", "bus", "--kind", "doc", "--json"]);
    let v = json_out(&o);
    let results = v["results"].as_array().unwrap();
    assert!(
        results.iter().any(|r| r["id"].as_str().unwrap() == "doc:docs/architecture/bus.md"),
        "label match must still find bus.md: {results:?}"
    );
}

#[test]
fn plan_docs_are_capped_and_ranked() {
    let mut files: Vec<(String, String)> = vec![
        (".gitignore".into(), "/.carto\n".into()),
        (".carto.toml".into(), "languages = [\"rust\"]\n\n[repo]\nname = \"plandoc\"\n".into()),
        ("Cargo.toml".into(), "[workspace]\nmembers = [\"crates/one\"]\n".into()),
        ("crates/one/Cargo.toml".into(), "[package]\nname = \"one\"\n".into()),
        ("crates/one/src/lib.rs".into(), "pub fn zephyr_entry() -> u8 { 1 }\n".into()),
    ];
    for i in 0..14 {
        files.push((format!("docs/d{i:02}.md"), format!("# Doc {i}\n\nzephyr_entry\n")));
    }
    let files_ref: Vec<(&str, &str)> = files.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    let dir = write_fixture("plandoc", &files_ref);
    index(&dir, ".carto");
    let graph = dir.join(".carto");
    let o = query(&graph, &["node", "symbol:crates/one/src/lib.rs::zephyr_entry"]);
    let _ = json_out(&o);
    let mut cmd = carto();
    cmd.arg("plan").arg("symbol:crates/one/src/lib.rs::zephyr_entry").arg("--json").arg("--root").arg(dir.to_str().unwrap()).arg("--graph").arg(graph.join("graph.db"));
    let out = run(&mut cmd);
    assert!(out.status.success(), "plan failed: {}", String::from_utf8_lossy(&out.stderr));
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&out.stdout)).unwrap();
    let docs = v["docs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d.get("doc").is_some())
        .count();
    assert!(
        docs <= 10,
        "plan docs section must be capped at 10: {}",
        docs
    );
}

#[test]
fn dev_dependencies_do_not_count_as_drift() {
    let dir = write_fixture(
        "devdrift",
        &[
            (".gitignore", "/.carto\n"),
            (".carto.toml", "languages = [\"rust\"]\n\n[repo]\nname = \"devdrift\"\n"),
            ("Cargo.toml", "[workspace]\nmembers = [\"crates/app\", \"crates/helper\"]\n"),
            ("crates/app/Cargo.toml", "[package]\nname = \"app\"\n\n[dev-dependencies]\nhelper = { path = \"../helper\" }\n"),
            ("crates/helper/Cargo.toml", "[package]\nname = \"helper\"\n"),
            ("crates/helper/src/lib.rs", "pub fn support() -> u8 { 1 }\n"),
            (
                "crates/app/src/lib.rs",
                "pub fn run() -> u8 { 0 }\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() { assert_eq!(helper::support(), 1); }\n}\n",
            ),
        ],
    );
    index(&dir, ".carto");
    let graph = dir.join(".carto");
    let o = query(&graph, &["node", "package:app", "--json"]);
    let v = json_out(&o);
    let n = v.get("node").unwrap_or(&v);
    assert!(
        n.get("drift").is_none(),
        "dev-dependency used by tests must not be drift: {n}"
    );
}

#[test]
fn dupes_protocol_jsonl_lines_are_never_null() {
    let dir = write_fixture(
        "dupesproto",
        &[
            (".gitignore", "/.carto\n"),
            (".carto.toml", "languages = [\"typescript\"]\n\n[repo]\nname = \"dupesproto\"\n"),
            ("web/package.json", "{\"name\": \"dupesproto-web\", \"private\": true}\n"),
            (
                "web/src/a.ts",
                "export function warmBoot(mod: any) {\n  const m = WebAssembly.compile(mod);\n  const digest = crypto.digest(m);\n  return digest;\n}\n",
            ),
            (
                "web/src/b.ts",
                "export function hotBoot(mod: any) {\n  const m = WebAssembly.compile(mod);\n  const digest = crypto.digest(m);\n  return digest;\n}\n",
            ),
            (
                "web/src/c.ts",
                "export function unrelated(x: number) {\n  return x + 1;\n}\n",
            ),
        ],
    );
    index(&dir, ".carto");
    let graph = dir.join(".carto");
    let o = query(&graph, &["dupes", "--protocol", "--min-loc", "2", "--limit", "5"]);
    let stdout = String::from_utf8_lossy(&o.stdout);
    assert!(!stdout.trim().is_empty(), "dupes --protocol should emit lines");
    for line in stdout.lines() {
        assert!(
            !line.contains("null"),
            "dupes --protocol JSONL line must not contain nulls: {line}"
        );
    }
}

#[test]
fn go_bindings_bridge_generated_types_and_force_include_gitignored_out() {
    let dir = write_fixture(
        "gobind",
        &[
            (".gitignore", "/.carto\nserver/ops/ops.go\n"),
            (".carto.toml", "languages = [\"rust\", \"go\"]\n\n[repo]\nname = \"gobind\"\n\n[[bindings]]\ntool = \"go\"\nout = \"server/ops/ops.go\"\nrecipe = \"just:caps\"\n"),
            ("Cargo.toml", "[workspace]\nmembers = [\"crates/cap-demo\"]\n"),
            ("crates/cap-demo/Cargo.toml", "[package]\nname = \"cap-demo\"\n"),
            ("crates/cap-demo/src/lib.rs", "pub struct Held {\n    pub version: String,\n}\npub fn run() -> u8 { 0 }\n"),
            ("go.mod", "module gobind\n\ngo 1.22\n"),
            ("server/ops/ops.go", "package ops\n\ntype Held struct {\n\tVersion string\n}\n"),
        ],
    );
    index(&dir, ".carto");
    let graph = dir.join(".carto");
    let o = query(
        &graph,
        &[
            "deps",
            "symbol:server/ops/ops.go::Held",
            "--in",
            "--type",
            "generates",
            "--json",
        ],
    );
    let v = json_out(&o);
    let edges = v["edges"].as_array().unwrap();
    let froms: Vec<&str> = edges.iter().map(|e| e["from"].as_str().unwrap()).collect();
    assert!(
        froms.contains(&"symbol:crates/cap-demo/src/lib.rs::Held"),
        "go binding must bridge the Rust type to the generated Go type: {froms:?}"
    );
    let o = query(&graph, &["node", "file:server/ops/ops.go", "--json"]);
    let v = json_out(&o);
    assert!(v.get("node").is_some() || v.get("id").is_some(), "gitignored binding out must be indexed");
}
