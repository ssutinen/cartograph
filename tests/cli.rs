use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn carto() -> Command {
    Command::new(env!("CARGO_BIN_EXE_carto"))
}

fn run(cmd: &mut Command) -> Output {
    let out = cmd.output().expect("spawn carto");
    out
}

fn stdout_json(out: &Output) -> Value {
    let text = String::from_utf8_lossy(&out.stdout);
    let first = text.lines().next().unwrap_or("");
    serde_json::from_str(first).expect("stdout is json")
}

fn fixture_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("carto-fixture-{}-{}", tag, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let files: &[(&str, &str)] = &[
        (
            ".gitignore",
            "/.carto\ntarget/\n",
        ),
        (
            ".carto.toml",
            "[repo]\nname = \"fixture\"\nlanguages = [\"rust\", \"go\", \"typescript\"]\nignore = [\"target\"]\n\n[[contracts]]\nname = \"alpha-abi\"\npath = \"crates/alpha\"\nimplemented_by = [\"cap-*\"]\n\n[[deployables]]\nname = \"ui\"\npath = \"web\"\nhosts = [\"contract:alpha-abi\"]\n\n[[deployables]]\nname = \"server\"\npath = \"server\"\nhosts = [\"contract:alpha-abi\"]\n\n[[generated]]\npath = \"assemblies\"\nrecipe = \"just:caps\"\naliases = [\"caps/\"]\n",
        ),
        ("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n"),
        (
            "crates/alpha/Cargo.toml",
            "[package]\nname = \"alpha\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\nbeta = { path = \"../beta\" }\n\n[dev-dependencies]\nproptest = \"1\"\n",
        ),
        (
            "crates/alpha/src/lib.rs",
            "//! Alpha library.\nmod util;\nuse beta::go;\nuse util::helper;\n\npub fn run() -> u32 {\n    helper() + go()\n}\n\n#[test]\nfn test_run() {\n    assert_eq!(run(), 3);\n}\n",
        ),
        (
            "crates/alpha/src/util.rs",
            "pub fn helper() -> u32 {\n    1\n}\n",
        ),
        (
            "crates/beta/Cargo.toml",
            "[package]\nname = \"beta\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\nalpha = { path = \"../alpha\" }\n",
        ),
        (
            "crates/beta/src/lib.rs",
            "use alpha::run;\n\npub fn go() -> u32 {\n    run()\n}\n",
        ),
        (
            "docs/notes.md",
            "# Notes\n\nSee crates/alpha/src/lib.rs for the entry point. The helper function and run are linked here.\n",
        ),
        ("web/index.html", "<html></html>\n"),
        ("assemblies/.gitkeep", ""),
        ("crates/cap-alpha/Cargo.toml", "[package]\nname = \"cap-alpha\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
        ("crates/cap-alpha/src/lib.rs", "pub fn abi() -> u32 {\n    1\n}\n"),
        ("server/go.mod", "module example.com/fixture/server\n\ngo 1.27\n\nrequire (\n\tgithub.com/tetratelabs/wazero v1.12.0\n\texample.com/fixture/server/util v0.0.0\n)\n"),
        ("server/capabilities.json", "[\"alpha\"]\n"),
        ("server/main.go", "package main\n\nimport (\n\t\"fmt\"\n\t\"example.com/fixture/server/util\"\n)\n\ntype Server struct{ Name string }\n\nfunc main() {\n\tfmt.Println(util.Do())\n}\n\nfunc (s *Server) Run() {\n\tutil.Do()\n}\n"),
        ("server/util/util.go", "package util\n\nfunc Do() int {\n\treturn 1\n}\n"),
        ("web/package.json", "{\"name\": \"fixture-web\", \"private\": true, \"dependencies\": {\"maplibre-gl\": \"^6.0.0\"}}\n"),
        ("web/src/app.ts", "import { helper } from \"./util\";\n\nexport function main() {\n  helper();\n  fetch(\"caps/manifest.json\");\n}\n"),
        ("web/src/util.ts", "export function helper() {\n  return 1;\n}\n"),
    ];
    for (path, content) in files {
        let p = dir.join(path);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, content).unwrap();
    }
    git(&dir, &["init", "-q"], "2026-01-01T00:00:00+00:00");
    git(&dir, &["add", "-A"], "2026-01-01T00:00:00+00:00");
    git(&dir, &["commit", "-qm", "initial"], "2026-01-01T00:00:00+00:00");
    fs::write(
        dir.join("crates/alpha/src/util.rs"),
        "pub fn helper() -> u32 {\n    1 + 1\n}\n",
    )
    .unwrap();
    git(&dir, &["add", "-A"], "2026-02-02T00:00:00+00:00");
    git(&dir, &["commit", "-qm", "touch util"], "2026-02-02T00:00:00+00:00");
    dir
}

fn git(dir: &Path, args: &[&str], date: &str) -> Output {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "carto test")
        .env("GIT_AUTHOR_EMAIL", "carto@test")
        .env("GIT_COMMITTER_NAME", "carto test")
        .env("GIT_COMMITTER_EMAIL", "carto@test")
        .env("GIT_AUTHOR_DATE", date)
        .env("GIT_COMMITTER_DATE", date)
        .env("TZ", "UTC")
        .output()
        .expect("spawn git");
    assert!(out.status.success(), "git {:?} failed: {}", args, String::from_utf8_lossy(&out.stderr));
    out
}

fn index(dir: &Path, out: &str) -> Output {
    let mut cmd = carto();
    let out_abs = dir.join(out);
    cmd.args(["index", "--root", dir.to_str().unwrap(), "--out", out_abs.to_str().unwrap()]);
    let o = run(&mut cmd);
    assert!(o.status.success(), "index failed: {}", String::from_utf8_lossy(&o.stderr));
    o
}

fn export(dir_graph: &Path, out: &Path) -> Output {
    let mut cmd = carto();
    cmd.args(["export", "--graph"]).arg(dir_graph.join("graph.db")).args(["--out"]).arg(out);
    let o = run(&mut cmd);
    assert!(o.status.success(), "export failed: {}", String::from_utf8_lossy(&o.stderr));
    o
}

fn query(dir_graph: &Path, args: &[&str]) -> Output {
    let mut cmd = carto();
    cmd.arg("query").arg("--graph").arg(dir_graph.join("graph.db"));
    cmd.args(args);
    run(&mut cmd)
}

#[test]
fn init_writes_config_with_detected_languages() {
    let dir = std::env::temp_dir().join(format!("carto-init-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join("src/lib.rs"), "fn main() {}\n").unwrap();
    fs::write(dir.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
    let mut cmd = carto();
    cmd.args(["init", "--root", dir.to_str().unwrap()]);
    let o = run(&mut cmd);
    assert!(o.status.success(), "init failed: {}", String::from_utf8_lossy(&o.stderr));
    let text = fs::read_to_string(dir.join(".carto.toml")).unwrap();
    assert!(text.contains("languages = [\"rust\"]"), "config: {text}");
    let mut cmd = carto();
    cmd.args(["init", "--root", dir.to_str().unwrap()]);
    let o = run(&mut cmd);
    assert_eq!(o.status.code(), Some(2), "second init without --force must fail");
}

#[test]
fn index_is_deterministic_and_validates() {
    let dir = fixture_dir("det");
    let o1 = index(&dir, ".carto");
    let g1 = stdout_json(&o1);
    assert_eq!(g1["repo"], "repo:fixture");
    assert!(g1["nodes"].as_u64().unwrap() > 10);
    assert!(g1["edges"].as_u64().unwrap() > 10);
    let tmp = std::env::temp_dir();
    let e1 = tmp.join(format!("carto-e1-{}.json", std::process::id()));
    let e2 = tmp.join(format!("carto-e2-{}.json", std::process::id()));
    export(&dir.join(".carto"), &e1);
    index(&dir, ".carto-b");
    export(&dir.join(".carto-b"), &e2);
    let bytes1 = fs::read(&e1).unwrap();
    let bytes2 = fs::read(&e2).unwrap();
    assert_eq!(bytes1, bytes2, "same tree + HEAD must give byte-identical export");
    assert!(dir.join(".carto/sources/crates/alpha/src/lib.rs").exists());

    let mut cmd = carto();
    cmd.args(["validate", "--graph"]).arg(dir.join(".carto/graph.db"));
    let o = run(&mut cmd);
    assert_eq!(o.status.code(), Some(0), "validate: {}", String::from_utf8_lossy(&o.stdout));
    let report: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert_eq!(report["ok"], true);
    for c in report["checks"].as_array().unwrap() {
        assert_eq!(c["ok"], true, "check {} failed: {:?}", c["name"], c["violations"]);
    }
}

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
        e["to"] == "symbol:crates/alpha/src/util.rs::helper"
            && e["confidence"] == "inferred"
            && e["reason"] == "imported-name-match"
    });
    assert!(cross, "cross-file call run->helper via import: {:?}", v["edges"]);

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
fn golden_snapshot_matches() {
    let dir = fixture_dir("golden");
    index(&dir, ".carto");
    let produced_path = dir.join("export.json");
    export(&dir.join(".carto"), &produced_path);
    let produced = fs::read(&produced_path).unwrap();
    let golden_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/snapshots/fixture.graph.json");
    if std::env::var("CARTO_UPDATE_GOLDEN").is_ok() {
        fs::create_dir_all(golden_path.parent().unwrap()).unwrap();
        fs::write(&golden_path, &produced).unwrap();
        return;
    }
    let golden = fs::read(&golden_path).expect("golden snapshot missing; run with CARTO_UPDATE_GOLDEN=1");
    assert_eq!(produced, golden, "export drifted from golden snapshot");
}

fn base64_decode(s: &str) -> Vec<u8> {
    let table: Vec<u8> = (0..=255u8).map(|b| {
        match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => 255,
        }
    }).collect();
    let mut out = Vec::new();
    let mut buf = 0u32;
    let mut nbits = 0;
    for &c in s.as_bytes() {
        if c == b'=' { break; }
        let v = table[c as usize];
        if v == 255 { continue; }
        buf = (buf << 6) | v as u32;
        nbits += 6;
        if nbits >= 8 {
            nbits -= 8;
            out.push((buf >> nbits) as u8);
        }
    }
    out
}

#[test]
fn html_writes_self_contained_bundle() {
    let dir = fixture_dir("html");
    index(&dir, ".carto");
    let out = dir.join("dist/index.html");
    let mut cmd = carto();
    cmd.args(["html", "--graph"])
        .arg(dir.join(".carto/graph.db"))
        .arg("--out")
        .arg(&out);
    let o = run(&mut cmd);
    assert_eq!(o.status.code(), Some(0), "html failed: {}", String::from_utf8_lossy(&o.stderr));
    let report: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout).lines().next().unwrap()).unwrap();
    assert_eq!(report["ok"], true);
    assert!(report["bytes"].as_u64().unwrap() < 15 * 1024 * 1024);
    assert!(report["sourcesInlined"].as_u64().unwrap() > 0);
    let html = fs::read_to_string(&out).unwrap();
    assert!(html.contains("window.__CARTO_PAYLOAD__"));
    let payload = html.split("window.__CARTO_PAYLOAD__ = ").nth(1).unwrap();
    let payload = payload.split(";</script>").next().unwrap();
    let payload: Value = serde_json::from_str(payload).unwrap();
    let gz = base64_decode(payload["graphGz"].as_str().unwrap());
    let mut dec = flate2::read::GzDecoder::new(&gz[..]);
    let mut graph_text = String::new();
    use std::io::Read;
    dec.read_to_string(&mut graph_text).unwrap();
    assert!(graph_text.contains("repo:fixture"), "graph payload embedded");
    assert!(!html.contains("https://"), "no external https refs");
    assert!(!html.contains("http://"), "no external http refs");
    assert!(!html.contains("<script src"), "no external scripts");
    for marker in ["btnImpact", "btnSub", "saveView", "viewsList", "computeImpact", "computeSubgraph"] {
        assert!(html.contains(marker), "v0.4 marker missing: {marker}");
    }
    assert!(!html.contains("<link "), "no external stylesheets");
}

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

    let o = query(&graph, &["deps", "file:crates/app/src/outer/inner.rs", "--in", "--type", "contains"]);
    let text = String::from_utf8_lossy(&o.stdout);
    assert!(text.contains("\"from\":\"module:crates/app/src/outer/mod.rs::inner\""), "inner.rs contained by its module: {text}");

    let o = query(&graph, &["deps", "file:crates/app/src/outer/inner/deep.rs", "--in", "--type", "contains"]);
    let text = String::from_utf8_lossy(&o.stdout);
    assert!(text.contains("\"from\":\"module:crates/app/src/outer/inner.rs::deep\""), "deep.rs contained by its module: {text}");

    let o = query(&graph, &["deps", "symbol:crates/app/src/lib.rs::root", "--out", "--type", "calls", "--depth", "2", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let tos: Vec<&str> = v["edges"].as_array().unwrap().iter().filter_map(|e| e["to"].as_str()).collect();
    assert!(tos.contains(&"symbol:crates/app/src/outer/inner.rs::f"), "root->f: {tos:?}");
    assert!(tos.contains(&"symbol:crates/app/src/outer/inner/deep.rs::g"), "f->g through nested mod: {tos:?}");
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

    let o = query(&graph, &["deps", "file:crates/app/src/outer/mod.rs", "--in", "--type", "contains"]);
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

    let o = query(&graph, &["impact", "package:beta"]);
    let items: Vec<Value> = String::from_utf8_lossy(&o.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let alpha = items.iter().find(|i| i["id"] == "package:alpha").expect("alpha in impact(beta)");
    assert_eq!(alpha["label"], "alpha");
    assert!(alpha["hop"].as_u64().unwrap() >= 1);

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
