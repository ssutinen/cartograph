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
        (".carto.toml", "languages = [\"rust\"]\n\n[repo]\nname = \"cfgtest\"\n"),
        ("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n"),
        (
            "crates/sync/Cargo.toml",
            "[package]\nname = \"sync\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        (
            "crates/sync/src/lib.rs",
            "pub fn write(x: u32) -> u32 {\n    x\n}\n\n#[cfg(test)]\nmod tests {\n    fn record(id: &str) -> u32 {\n        id.len() as u32\n    }\n\n    #[test]\n    fn keeps_record() {\n        assert!(record(\"a\") > 0);\n    }\n}\n",
        ),
        (
            "crates/consumer/Cargo.toml",
            "[package]\nname = \"consumer\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\nsync = { path = \"../sync\" }\n",
        ),
        (
            "crates/consumer/src/lib.rs",
            "use sync::write;\n\npub fn edits(x: u32) -> u32 {\n    let record = |id: &str| id.len() as u32;\n    let _ = record(\"local\");\n    write(x)\n}\n\npub fn bare(x: u32) -> u32 {\n    write(x) + record_like(x)\n}\n\nfn record_like(x: u32) -> u32 {\n    x\n}\n",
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

fn query(dir: &PathBuf, args: &[&str]) -> Value {
    let mut cmd = carto();
    cmd.args(["query"]).args(args).arg("--graph").arg(dir.join(".carto/graph.db"));
    let o = run(&mut cmd);
    assert_eq!(o.status.code(), Some(0), "query failed: {}", String::from_utf8_lossy(&o.stdout));
    serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).expect("stdout is json")
}

#[test]
fn local_let_closure_does_not_call_cross_crate_name() {
    let dir = fixture("local-closure");
    index(&dir, ".carto");
    let deps = query(
        &dir,
        &["deps", "symbol:crates/consumer/src/lib.rs::edits", "--out", "--type", "calls", "--json"],
    );
    let empty: Vec<Value> = Vec::new();
    let targets: Vec<&str> = deps["edges"]
        .as_array()
        .unwrap_or(&empty)
        .iter()
        .filter_map(|r| r["id"].as_str())
        .collect();
    assert!(
        !targets.iter().any(|t| t.contains("::tests::")),
        "closure-bound call leaked to tests module: {targets:?}"
    );
    assert!(targets.contains(&"symbol:crates/sync/src/lib.rs::write"));
}

#[test]
fn no_cross_file_calls_edges_into_cfg_test_or_private_items() {
    let dir = fixture("cfg-guard");
    index(&dir, ".carto");
    let db = dir.join(".carto/graph.db");
    let conn = rusqlite::Connection::open(&db).unwrap();
    let n: i64 = conn
        .query_row(
            "select count(*) from edges e join nodes f on f.id=e.from_id join nodes t on t.id=e.to_id \
             where e.type='calls' and t.id like '%::tests::%' and f.path<>t.path",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 0, "cross-file calls edges into cfg(test) items remain");
}
