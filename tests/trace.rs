mod common;
use common::*;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

fn write_trace(traces: &Path, name: &str, lines: &[&str]) -> PathBuf {
    fs::create_dir_all(traces).unwrap();
    let p = traces.join(name);
    fs::write(&p, lines.join("\n") + "\n").unwrap();
    p
}

fn trace_cmd(args: &[&str]) -> Output {
    let mut cmd = carto();
    cmd.arg("trace");
    cmd.args(args);
    run(&mut cmd)
}

fn good_trace_lines() -> Vec<String> {
    vec![
        r#"{"t":0,"span":"s1","runtime":"rust-test","event":"span_begin","confidence":"certain","test_id":"test:crates/alpha/src/lib.rs::test_run"}"#.to_string(),
        r#"{"t":5,"span":"s1","runtime":"rust-test","event":"call","confidence":"certain","from":"test:crates/alpha/src/lib.rs::test_run","to":"symbol:crates/alpha/src/lib.rs::run"}"#.to_string(),
        r#"{"t":7,"span":"s1","runtime":"rust-test","event":"call","confidence":"inferred","from":"symbol:crates/alpha/src/lib.rs::run","to":"symbol:crates/alpha/src/util.rs::helper","reason":"sampling-profiler-attribution"}"#.to_string(),
        r#"{"t":9,"span":"s1","runtime":"rust-test","event":"read","confidence":"certain","node":"doc:docs/notes.md","identity":"sha256:abc123"}"#.to_string(),
        r#"{"t":10,"span":"s1","runtime":"rust-test","event":"call","confidence":"certain","from":"symbol:crates/alpha/src/lib.rs::run","to":"symbol:crates/ghost/src/lib.rs::phantom"}"#.to_string(),
        r#"{"t":12,"span":"s1","runtime":"rust-test","event":"span_end","confidence":"certain","status":"pass"}"#.to_string(),
    ]
}

#[test]
fn trace_pipeline_record_merge_query() {
    let dir = fixture_dir("trace");
    index(&dir, ".carto");
    let graph = dir.join(".carto");
    let traces = graph.join("traces");
    let lines = good_trace_lines();
    let refs: Vec<&str> = lines.iter().map(|s| s.as_str()).collect();
    write_trace(&traces, "rust-test-20260301T000000-1.trace", &refs);
    write_trace(
        &traces,
        "rust-test-20260301T000100-2.trace",
        &[
            r#"{"t":0,"event":"span_begin"}"#,
            r#"{"t":1,"span":"s9","runtime":"rust-test","event":"call","confidence":"inferred","from":"symbol:crates/alpha/src/lib.rs::run","to":"symbol:crates/alpha/src/util.rs::helper"}"#,
        ],
    );

    let g = graph.join("graph.db");
    let t = traces.to_str().unwrap();

    let o = trace_cmd(&["record", "--graph", g.to_str().unwrap(), "--traces", t]);
    assert_eq!(o.status.code(), Some(0), "record: {}", String::from_utf8_lossy(&o.stderr));
    let v: Value = stdout_json(&o);
    assert_eq!(v["totals"]["files"], 2);
    assert_eq!(v["totals"]["events"], 6, "only valid lines count: {v}");
    assert_eq!(v["totals"]["malformed"], 2, "bad json + inferred-without-reason: {v}");
    assert_eq!(v["totals"]["unresolved"], 1, "ghost symbol: {v}");
    assert_eq!(v["totals"]["inferred"], 1);
    let unresolved = &v["files"][0]["unresolved"];
    assert_eq!(unresolved[0]["ref"], "symbol:crates/ghost/src/lib.rs::phantom");

    let o = trace_cmd(&["record", "--graph", g.to_str().unwrap(), "--traces", t, "--check"]);
    assert_eq!(o.status.code(), Some(1), "--check exits 1 on findings: {o:?}");

    let o = trace_cmd(
        &[
            "merge",
            "--graph",
            g.to_str().unwrap(),
            "--traces",
            t,
            "--out",
            graph.join("observed.db").to_str().unwrap(),
            "--root",
            dir.to_str().unwrap(),
        ],
    );
    assert_eq!(o.status.code(), Some(0), "merge: {}", String::from_utf8_lossy(&o.stderr));
    let v: Value = stdout_json(&o);
    assert_eq!(v["sessions"], 2);
    assert_eq!(v["events"], 6);
    assert_eq!(v["unresolved"], 1);
    assert!(v["head"].as_str().map(|h| h.len() == 40).unwrap_or(false), "merge stamps HEAD sha: {v}");
    assert_eq!(v["malformed"].as_array().unwrap().len(), 2, "malformed reported, never silently skipped: {v}");

    let o = trace_cmd(
        &[
            "merge",
            "--graph",
            g.to_str().unwrap(),
            "--traces",
            t,
            "--out",
            graph.join("observed.db").to_str().unwrap(),
            "--root",
            dir.to_str().unwrap(),
        ],
    );
    let v: Value = stdout_json(&o);
    assert_eq!(v["merged"].as_array().unwrap().len(), 0, "re-merge is idempotent per session: {v}");
    assert_eq!(v["skipped"].as_array().unwrap().len(), 2);

    let o = query(&graph, &["observed", "symbol:crates/alpha/src/util.rs::helper", "--json"]);
    assert_eq!(o.status.code(), Some(0), "observed: {}", String::from_utf8_lossy(&o.stderr));
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert_eq!(v["executed"], true);
    assert_eq!(v["hits"], 1);
    assert_eq!(v["edges_in"][0]["from"], "symbol:crates/alpha/src/lib.rs::run");
    assert_eq!(v["edges_in"][0]["inferred_hits"], 1);
    assert_eq!(v["provenance"]["session_count"], 2);
    assert!(v["scope"].as_str().unwrap().contains("2 ingested session"));

    let o = query(&graph, &["observed", "symbol:crates/beta/src/lib.rs::go", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert_eq!(v["executed"], false, "never executed in these sessions: {v}");

    let o = query(&graph, &["drift", "--json"]);
    assert_eq!(o.status.code(), Some(0));
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let pno: Vec<&str> = v["possible_not_observed"]["items"].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    assert!(pno.contains(&"symbol:crates/beta/src/lib.rs::go"), "test-reachable but never executed: {pno:?}");
    assert!(!pno.contains(&"symbol:crates/cap-alpha/src/lib.rs::abi"), "cap-alpha is not test-reachable; default drift excludes it: {pno:?}");
    let onp: Vec<String> = v["observed_not_provable"]["items"].as_array().unwrap().iter().map(|x| x.to_string()).collect();
    assert!(onp.iter().any(|x| x.contains("symbol:crates/ghost/src/lib.rs::phantom")), "ghost in observed_not_provable: {onp:?}");
    let pnoe: Vec<String> = v["possible_not_observed_edges"]["items"].as_array().unwrap().iter().map(|x| format!("{}->{}", x["from"].as_str().unwrap(), x["to"].as_str().unwrap())).collect();
    assert!(pnoe.iter().any(|e| e == "symbol:crates/alpha/src/lib.rs::run->symbol:crates/beta/src/lib.rs::go"), "static edge never fired: {pnoe:?}");
    assert!(!pnoe.iter().any(|e| e == "symbol:crates/alpha/src/lib.rs::run->symbol:crates/alpha/src/util.rs::helper"), "observed edge not flagged: {pnoe:?}");
    assert_eq!(v["stale_evidence"]["count"], 0, "sessions merged at current HEAD are fresh: {v}");

    let o = query(&graph, &["drift", "--all", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let pno: Vec<&str> = v["possible_not_observed"]["items"].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    assert!(pno.contains(&"symbol:crates/cap-alpha/src/lib.rs::abi"), "--all includes non-test-reachable symbols: {pno:?}");

    let o = query(&graph, &["coverage", "symbol:crates/alpha/src/util.rs::helper", "--observed", "--json"]);
    assert_eq!(o.status.code(), Some(0), "coverage --observed: {}", String::from_utf8_lossy(&o.stderr));
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert_eq!(v["observed"], true);
    assert_eq!(v["tests"].as_array().unwrap(), &vec![Value::from("test:crates/alpha/src/lib.rs::test_run")]);

    fs::write(dir.join("docs/notes.md"), "# Notes\n\nChanged.\n").unwrap();
    git(&dir, &["add", "-A"], "2026-03-03T00:00:00+00:00");
    git(&dir, &["commit", "-qm", "move head"], "2026-03-03T00:00:00+00:00");
    let o = query(&graph, &["drift", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert_eq!(v["stale_evidence"]["count"], 2, "evidence at old sha is labeled stale, not mixed: {v}");
    assert_eq!(v["stale_evidence"]["items"][0]["label"], "stale");

    let obs_db = graph.join("observed.db");
    let bak = graph.join("observed.db.bak");
    fs::rename(&obs_db, &bak).unwrap();
    let o = query(&graph, &["coverage", "symbol:crates/alpha/src/util.rs::helper", "--observed", "--json"]);
    assert_eq!(o.status.code(), Some(0));
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert_eq!(v["observed"], false, "no observed.db -> static fallback: {v}");
    assert!(v["fallback"].as_str().unwrap().contains("static"));
    assert!(v["tests"].as_array().unwrap().iter().any(|t| t.as_str().unwrap() == "test:crates/alpha/src/lib.rs::test_run"));
    let o = query(&graph, &["observed", "symbol:crates/alpha/src/util.rs::helper", "--json"]);
    assert_eq!(o.status.code(), Some(0), "observed degrades gracefully without observed.db");
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert_eq!(v["executed"], false);
    assert!(v["note"].as_str().unwrap().contains("carto trace merge"));
    let o = query(&graph, &["drift", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert_eq!(v["possible_not_observed"]["count"], 0);
    fs::rename(&bak, &obs_db).unwrap();

    let o = trace_cmd(&["forget", "--traces", t, "--before", "2000-01-01"]);
    let v: Value = stdout_json(&o);
    assert_eq!(v["deleted_count"], 0);
    assert_eq!(v["kept"], 2);
    let o = trace_cmd(&["forget", "--traces", t, "--before", "2999-01-01"]);
    let v: Value = stdout_json(&o);
    assert_eq!(v["deleted_count"], 2);
    assert!(!traces.join("rust-test-20260301T000000-1.trace").exists());
}

#[test]
fn trace_adapt_cargo_test_emits_span_events() {
    let dir = fixture_dir("adapt");
    index(&dir, ".carto");
    let graph = dir.join(".carto");
    let input = dir.join("cargo-test-output.txt");
    fs::write(
        &input,
        "running 2 tests\ntest test_run ... ok\ntest ghost_test ... FAILED\n\ntest result: FAILED. 1 passed; 1 failed; 0 ignored\n",
    )
    .unwrap();
    let out_dir = graph.join("traces");
    let mut cmd = carto();
    cmd.args([
        "trace",
        "adapt",
        "cargo-test",
        "--graph",
        graph.join("graph.db").to_str().unwrap(),
        "--input",
        input.to_str().unwrap(),
        "--out-dir",
        out_dir.to_str().unwrap(),
    ]);
    let o = run(&mut cmd);
    assert_eq!(o.status.code(), Some(0), "adapt: {}", String::from_utf8_lossy(&o.stderr));
    let v: Value = stdout_json(&o);
    assert_eq!(v["tests"], 2);
    assert_eq!(v["resolved"], 1);
    assert_eq!(v["unresolved"][0], "ghost_test");
    let out_path = out_dir.join(v["out"].as_str().unwrap().rsplit('/').next().unwrap());
    let text = fs::read_to_string(&out_path).unwrap();
    let lines: Vec<Value> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(lines.len(), 4);
    let begin = &lines[0];
    assert_eq!(begin["event"], "span_begin");
    assert_eq!(begin["confidence"], "certain");
    assert_eq!(begin["test_id"], "test:crates/alpha/src/lib.rs::test_run");
    assert_eq!(lines[1]["event"], "span_end");
    assert_eq!(lines[1]["status"], "pass");
    assert_eq!(lines[2]["test_id"], Value::Null, "unmatched name kept out of test_id: {lines:?}");
    assert_eq!(lines[3]["status"], "fail");

    let o = trace_cmd(
        &["record", "--graph", graph.join("graph.db").to_str().unwrap(), "--traces", out_dir.to_str().unwrap()],
    );
    let v: Value = stdout_json(&o);
    assert_eq!(v["totals"]["events"], 4);
    assert_eq!(v["findings"], 0, "adapter output resolves cleanly against the graph: {v}");
}

#[test]
fn trace_adapt_llvm_cov_and_evidence_uncertainty() {
    let dir = fixture_dir("lcov");
    index(&dir, ".carto");
    let graph = dir.join(".carto");
    let cov = dir.join("coverage.json");
    fs::write(
        &cov,
        r#"{"data":[{"files":[],"functions":[
            {"name":"alpha::run","count":3,"filenames":["crates/alpha/src/lib.rs"]},
            {"name":"alpha::util::helper","count":3,"filenames":["crates/alpha/src/util.rs"]},
            {"name":"alpha::ghost_fn","count":1,"filenames":["crates/alpha/src/lib.rs"]},
            {"name":"alpha::never_called","count":0,"filenames":["crates/alpha/src/lib.rs"]}
        ]}],"type":"llvm.coverage.json.export","version":"2.0.1"}"#,
    )
    .unwrap();
    let out_dir = graph.join("traces");
    let mut cmd = carto();
    cmd.args([
        "trace",
        "adapt",
        "llvm-cov",
        "--graph",
        graph.join("graph.db").to_str().unwrap(),
        "--input",
        cov.to_str().unwrap(),
        "--out-dir",
        out_dir.to_str().unwrap(),
        "--root",
        dir.to_str().unwrap(),
    ]);
    let o = run(&mut cmd);
    assert_eq!(o.status.code(), Some(0), "adapt llvm-cov: {}", String::from_utf8_lossy(&o.stderr));
    let v: Value = stdout_json(&o);
    assert_eq!(v["functions_covered"], 3, "count=0 functions are not executed: {v}");
    assert_eq!(v["resolved"], 2);
    assert_eq!(v["unresolved"].as_array().unwrap().len(), 1);
    assert!(v["unresolved"][0].as_str().unwrap().contains("ghost_fn"));

    let g = graph.join("graph.db");
    let t = out_dir.to_str().unwrap();
    let o = trace_cmd(&["record", "--graph", g.to_str().unwrap(), "--traces", t, "--check"]);
    assert_eq!(o.status.code(), Some(1), "ghost_fn is an unresolved-id finding: {o:?}");

    let o = trace_cmd(&[
        "merge",
        "--graph",
        g.to_str().unwrap(),
        "--traces",
        t,
        "--out",
        graph.join("observed.db").to_str().unwrap(),
        "--root",
        dir.to_str().unwrap(),
    ]);
    assert_eq!(o.status.code(), Some(0), "merge: {}", String::from_utf8_lossy(&o.stderr));

    let o = query(&graph, &["observed", "symbol:crates/alpha/src/lib.rs::run", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert_eq!(v["executed"], true);
    assert_eq!(v["hits"], 3, "llvm-cov count becomes hit count: {v}");

    let o = query(&graph, &["drift", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let pno: Vec<&str> = v["possible_not_observed"]["items"].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    assert!(!pno.contains(&"symbol:crates/alpha/src/lib.rs::run"), "run is now observed: {pno:?}");
    assert!(pno.contains(&"symbol:crates/beta/src/lib.rs::go"), "go still unobserved: {pno:?}");
    let onp: Vec<String> = v["observed_not_provable"]["items"].as_array().unwrap().iter().map(|x| x.to_string()).collect();
    assert!(onp.iter().any(|x| x.contains("ghost_fn")), "ran-but-not-in-graph lands in observed_not_provable: {onp:?}");
    assert!(v["possible_not_observed_edges"]["label"].as_str().unwrap().contains("no call-level evidence"), "execute-only sessions say edge drift is not computable: {v}");

    let o = query(&graph, &["coverage", "symbol:crates/alpha/src/lib.rs::run", "--observed", "--json"]);
    assert_eq!(o.status.code(), Some(1), "no per-test spans -> empty result, but doc still printed");
    let stdout_text = String::from_utf8_lossy(&o.stdout);
    let out_lines: Vec<&str> = stdout_text.lines().filter(|l| !l.trim().is_empty()).collect();
    assert_eq!(out_lines.len(), 1, "coverage --observed prints exactly one result line: {stdout_text}");
    let v: Value = serde_json::from_str(out_lines[0]).unwrap();
    assert_eq!(v["observed"], true);
    assert_eq!(v["executed"], true);
    assert_eq!(v["executed_hits"], 3);
    assert_eq!(v["tests"].as_array().unwrap().len(), 0);
    assert!(v["attribution"].as_str().unwrap().contains("session-level"));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("zero-observed"), "machine-readable reason stays on stderr: {err}");

    let obs_db = graph.join("observed.db");
    let bak = graph.join("observed.db.bak");
    fs::rename(&obs_db, &bak).unwrap();
    let o = query(&graph, &["coverage", "symbol:crates/cap-alpha/src/lib.rs::abi", "--observed", "--json"]);
    assert_eq!(o.status.code(), Some(1));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("no-evidence"), "no observed.db -> no-evidence, not zero-observed: {err}");
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert_eq!(v["observed"], false, "static fallback doc: {v}");
    fs::rename(&bak, &obs_db).unwrap();
}

#[test]
fn trace_adapt_go_test_emits_span_events() {
    let dir = fixture_dir("gotest");
    fs::write(
        dir.join("server/util/util_test.go"),
        "package util\n\nimport \"testing\"\n\nfunc TestDo(t *testing.T) {\n\tif Do() != 1 {\n\t\tt.Fail()\n\t}\n}\n",
    )
    .unwrap();
    index(&dir, ".carto");
    let graph = dir.join(".carto");
    let input = dir.join("go-test.json");
    fs::write(
        &input,
        concat!(
            r#"{"Time":"2026-03-04T00:00:00Z","Action":"run","Package":"example.com/fixture/server/util","Test":"TestDo"}"#,
            "\n",
            r#"{"Time":"2026-03-04T00:00:00Z","Action":"output","Package":"example.com/fixture/server/util","Test":"TestDo","Output":"=== RUN   TestDo\n"}"#,
            "\n",
            r#"{"Time":"2026-03-04T00:00:00Z","Action":"pass","Package":"example.com/fixture/server/util","Test":"TestDo","Elapsed":0.004}"#,
            "\n",
            r#"{"Time":"2026-03-04T00:00:00Z","Action":"run","Package":"example.com/fixture/server/util","Test":"TestGhost/sub"}"#,
            "\n",
            r#"{"Time":"2026-03-04T00:00:00Z","Action":"fail","Package":"example.com/fixture/server/util","Test":"TestGhost/sub","Elapsed":0.001}"#,
            "\n",
            r#"{"Time":"2026-03-04T00:00:00Z","Action":"pass","Package":"example.com/fixture/server/util","Elapsed":0.01}"#,
            "\n",
        ),
    )
    .unwrap();
    let out_dir = graph.join("traces");
    let mut cmd = carto();
    cmd.args([
        "trace",
        "adapt",
        "go-test",
        "--graph",
        graph.join("graph.db").to_str().unwrap(),
        "--input",
        input.to_str().unwrap(),
        "--out-dir",
        out_dir.to_str().unwrap(),
        "--root",
        dir.to_str().unwrap(),
    ]);
    let o = run(&mut cmd);
    assert_eq!(o.status.code(), Some(0), "adapt go-test: {}", String::from_utf8_lossy(&o.stderr));
    let v: Value = stdout_json(&o);
    assert_eq!(v["tests"], 2, "package-level pass (no Test) ignored: {v}");
    assert_eq!(v["resolved"], 1);
    assert!(v["unresolved"][0].as_str().unwrap().contains("TestGhost"));
    let out_path = out_dir.join(v["out"].as_str().unwrap().rsplit('/').next().unwrap());
    let lines: Vec<Value> = fs::read_to_string(&out_path).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(lines.len(), 4);
    assert_eq!(lines[0]["event"], "span_begin");
    assert_eq!(lines[0]["test_id"], "test:server/util/util_test.go::TestDo");
    assert_eq!(lines[0]["runtime"], "go-test");
    assert_eq!(lines[1]["event"], "span_end");
    assert_eq!(lines[1]["status"], "pass");
    assert_eq!(lines[1]["t"], 4, "Elapsed seconds become span duration ms");
    assert_eq!(lines[3]["status"], "fail");
    assert_eq!(lines[2]["test_id"], Value::Null);

    let g = graph.join("graph.db");
    let t = out_dir.to_str().unwrap();
    let o = trace_cmd(&["record", "--graph", g.to_str().unwrap(), "--traces", t, "--check"]);
    assert_eq!(o.status.code(), Some(0), "unmatched names carry no test_id, so record stays clean: {}", String::from_utf8_lossy(&o.stderr));
    let o = trace_cmd(&["merge", "--graph", g.to_str().unwrap(), "--traces", t, "--out", graph.join("observed.db").to_str().unwrap(), "--root", dir.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0));
    let o = query(&graph, &["observed", "test:server/util/util_test.go::TestDo", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert_eq!(v["executed"], true);
    assert_eq!(v["spans"][0]["status"], "pass");
    assert_eq!(v["spans"][0]["duration_ms"], 4, "span duration from go Elapsed: {v}");
}

#[test]
fn coverage_observed_with_zero_events_prints_one_line() {
    let dir = fixture_dir("cov-one-line");
    index(&dir, ".carto");
    let graph = dir.join(".carto");
    let traces = graph.join("traces");
    write_trace(
        &traces,
        "rust-test-20260301T000000-1.trace",
        &[
            r#"{"t":0,"span":"s1","runtime":"rust-test","event":"span_begin","confidence":"certain","test_id":"test:crates/alpha/src/lib.rs::test_run"}"#,
            r#"{"t":1,"span":"s1","runtime":"rust-test","event":"call","confidence":"certain","from":"test:crates/alpha/src/lib.rs::test_run","to":"symbol:crates/alpha/src/lib.rs::run"}"#,
            r#"{"t":2,"span":"s1","runtime":"rust-test","event":"span_end","confidence":"certain","status":"pass"}"#,
        ],
    );
    let g = graph.join("graph.db");
    let t = traces.to_str().unwrap();
    let o = trace_cmd(&["record", "--graph", g.to_str().unwrap(), "--traces", t]);
    assert_eq!(o.status.code(), Some(0));
    let o = trace_cmd(&["merge", "--graph", g.to_str().unwrap(), "--traces", t, "--out", graph.join("observed.db").to_str().unwrap(), "--root", dir.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0));
    let mut cmd = carto();
    cmd.args(["query", "coverage", "symbol:crates/alpha/src/util.rs::helper", "--observed", "--graph"])
        .arg(graph.join("graph.db"));
    let o = run(&mut cmd);
    let stdout = String::from_utf8_lossy(&o.stdout);
    let lines: Vec<&str> = stdout.lines().filter(|l| !l.trim().is_empty()).collect();
    assert_eq!(lines.len(), 1, "coverage --observed must print exactly one line, got: {stdout}");
    let v: Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(v["observed"], true);
    assert_eq!(v["executed"], false);
}

#[test]
fn trace_adapt_cargo_test_resolves_duplicate_names_by_binary() {
    let dir = std::env::temp_dir().join(format!("carto-fixture-adapt-dup-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let files: &[(&str, &str)] = &[
        (".gitignore", "/.carto\n"),
        (".carto.toml", "languages = [\"rust\"]\n\n[repo]\nname = \"dup\"\n"),
        ("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n"),
        ("crates/cap-one/Cargo.toml", "[package]\nname = \"cap-one\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
        (
            "crates/cap-one/tests/dispatch_test.rs",
            "#[test]\nfn json_seam_round_trips_the_tagged_form() {}\n#[test]\nfn unique_to_one() {}\n",
        ),
        ("crates/cap-two/Cargo.toml", "[package]\nname = \"cap-two\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
        (
            "crates/cap-two/tests/dispatch_test.rs",
            "#[test]\nfn json_seam_round_trips_the_tagged_form() {}\n",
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
    let graph = dir.join(".carto");
    let input = dir.join("out.txt");
    fs::write(
        &input,
        "     Running tests/dispatch_test.rs (target/debug/build/cap-two/abc123/out/dispatch_test-abc123)\n\nrunning 2 tests\ntest json_seam_round_trips_the_tagged_form ... ok\ntest unique_to_one ... FAILED\n",
    )
    .unwrap();
    let out_dir = graph.join("traces");
    let mut cmd = carto();
    cmd.args([
        "trace", "adapt", "cargo-test",
        "--graph", graph.join("graph.db").to_str().unwrap(),
        "--input", input.to_str().unwrap(),
        "--out-dir", out_dir.to_str().unwrap(),
    ]);
    let o = run(&mut cmd);
    assert_eq!(o.status.code(), Some(0), "adapt: {}", String::from_utf8_lossy(&o.stderr));
    let v: Value = stdout_json(&o);
    assert_eq!(v["resolved"], 1, "duplicate name resolves inside the current binary: {v}");
    assert_eq!(v["unresolved"][0], "unique_to_one", "name not in cap-two stays unresolved: {v}");
    let out_path = out_dir.join(v["out"].as_str().unwrap().rsplit('/').next().unwrap());
    let text = fs::read_to_string(&out_path).unwrap();
    assert!(
        text.contains("test:crates/cap-two/tests/dispatch_test.rs::json_seam_round_trips_the_tagged_form"),
        "resolved to the cap-two copy, not cap-one: {text}"
    );
}
