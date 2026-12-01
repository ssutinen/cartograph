#![allow(unused_imports)]
mod common;
use common::*;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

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

