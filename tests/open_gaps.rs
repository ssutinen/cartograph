#![allow(unused_imports)]
mod common;
use common::*;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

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

fn callers_of(graph: &Path, id: &str) -> Vec<String> {
    let o = query(graph, &["deps", id, "--in", "--type", "calls", "--json"]);
    assert_eq!(o.status.code(), Some(0), "deps {id}: {}", String::from_utf8_lossy(&o.stderr));
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    v["edges"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["from"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn gap1_ts_calls_in_variable_declarations_are_read() {
    let dir = write_fixture(
        "gap1",
        &[
            (".gitignore", "/.carto\n"),
            (".carto.toml", "languages = [\"typescript\"]\n\n[repo]\nname = \"gap1\"\n"),
            ("web/package.json", "{\"name\": \"gap1-web\", \"private\": true}\n"),
            (
                "web/src/engine.ts",
                "export async function ask(c: string, o: string, a: object): Promise<any> { return {}; }\nexport function sync(x: number): number { return x; }\n",
            ),
            (
                "web/src/use.ts",
                "import { ask, sync } from \"./engine\";\nexport async function plainAwait() { const r = await ask(\"a\", \"b\", {}); return r; }\nexport async function destructured() { const { walks } = await ask(\"a\", \"b\", {}); return walks; }\nexport function destructSync() { const { a } = { a: sync(3) }; return a; }\nexport function destructArr() { const [a] = [sync(4)]; return a; }\nexport const top = sync(5);\n",
            ),
        ],
    );
    index(&dir, ".carto");
    let graph = dir.join(".carto");

    let ask_callers = callers_of(&graph, "symbol:web/src/engine.ts::ask");
    for f in [
        "symbol:web/src/use.ts::plainAwait",
        "symbol:web/src/use.ts::destructured",
    ] {
        assert!(ask_callers.iter().any(|c| c == f), "{f} must call ask: {ask_callers:?}");
    }
    let sync_callers = callers_of(&graph, "symbol:web/src/engine.ts::sync");
    for f in [
        "symbol:web/src/use.ts::destructSync",
        "symbol:web/src/use.ts::destructArr",
        "file:web/src/use.ts",
    ] {
        assert!(sync_callers.iter().any(|c| c == f), "{f} must call sync: {sync_callers:?}");
    }

    let o = query(&graph, &["list", "--kind", "symbol", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let ids: Vec<&str> = v["items"].as_array().unwrap().iter().map(|i| i["id"].as_str().unwrap()).collect();
    assert!(!ids.contains(&"symbol:web/src/use.ts::r"), "local const r must not be a symbol: {ids:?}");
    assert!(!ids.contains(&"symbol:web/src/use.ts::{ walks }"), "destructured locals must not be symbols: {ids:?}");
    assert!(ids.contains(&"symbol:web/src/use.ts::top"), "module-level const stays a symbol: {ids:?}");
}

#[test]
fn gap7_method_call_does_not_match_unimported_bare_function() {
    let dir = write_fixture(
        "gap7",
        &[
            (".gitignore", "/.carto\n"),
            (".carto.toml", "languages = [\"typescript\"]\n\n[repo]\nname = \"gap7\"\n"),
            ("web/package.json", "{\"name\": \"gap7-web\", \"private\": true}\n"),
            ("web/probe.mjs", "export class Probe {}\nexport function round(x) { return x; }\n"),
            ("web/run.mjs", "import { Probe } from \"./probe.mjs\";\nconst n = Math.round(1.5);\nexport { n, Probe };\n"),
            (
                "web/ns.mjs",
                "import * as engine from \"./probe.mjs\";\nexport function go() { return engine.round(2); }\n",
            ),
        ],
    );
    index(&dir, ".carto");
    let graph = dir.join(".carto");

    let round_callers = callers_of(&graph, "symbol:web/probe.mjs::round");
    assert!(
        !round_callers.iter().any(|c| c == "file:web/run.mjs"),
        "Math.round must not match probe.mjs::round: {round_callers:?}"
    );
    assert!(
        round_callers.iter().any(|c| c == "symbol:web/ns.mjs::go"),
        "ns.round() via `import * as engine` must match: {round_callers:?}"
    );
}

#[test]
fn gap6_and_gap5_ts_test_calls_become_test_nodes_and_cover() {
    let dir = write_fixture(
        "gap6",
        &[
            (".gitignore", "/.carto\n"),
            (".carto.toml", "languages = [\"typescript\"]\n\n[repo]\nname = \"gap6\"\n"),
            ("web/package.json", "{\"name\": \"gap6-web\", \"private\": true}\n"),
            ("web/src/engine.ts", "export function sync(x: number): number { return x; }\n"),
            (
                "web/tests/t.test.mjs",
                "import { test } from \"node:test\";\nimport { sync } from \"../src/engine.ts\";\ntest(\"covers sync\", () => { sync(1); });\n",
            ),
        ],
    );
    index(&dir, ".carto");
    let graph = dir.join(".carto");

    let o = query(&graph, &["list", "--kind", "test", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let ids: Vec<&str> = v["items"].as_array().unwrap().iter().map(|i| i["id"].as_str().unwrap()).collect();
    assert!(
        ids.contains(&"test:web/tests/t.test.mjs::covers sync"),
        "test() call must become a test node: {ids:?}"
    );

    let sync_callers = callers_of(&graph, "symbol:web/src/engine.ts::sync");
    assert!(
        sync_callers.iter().any(|c| c == "test:web/tests/t.test.mjs::covers sync"),
        "test body call must credit the test node: {sync_callers:?}"
    );

    let o = query(&graph, &["coverage", "symbol:web/src/engine.ts::sync", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let tests: Vec<&str> = v["tests"].as_array().unwrap().iter().map(|t| t.as_str().unwrap()).collect();
    assert!(
        tests.contains(&"test:web/tests/t.test.mjs::covers sync"),
        "coverage must count test nodes' calls edges: {tests:?}"
    );
}

#[test]
fn gap4_svelte_markup_calls_are_read() {
    let dir = write_fixture(
        "gap4",
        &[
            (".gitignore", "/.carto\n"),
            (".carto.toml", "languages = [\"typescript\"]\n\n[repo]\nname = \"gap4\"\n"),
            ("web/package.json", "{\"name\": \"gap4-web\", \"private\": true}\n"),
            (
                "web/src/engine.ts",
                "export function ask(a: string): string { return a; }\nexport function sync(x: number): number { return x; }\nexport function rows(x: number): number[] { return [x]; }\nexport function ok(x: number): boolean { return x > 0; }\n",
            ),
            (
                "web/src/Comp.svelte",
                "<script lang=\"ts\">\n  import { ask, sync, rows, ok } from \"./engine\";\n</script>\n<button onclick={() => ask(\"a\")}>{sync(5)}</button>\n{#each rows(1) as r}{r}{/each}\n{#if ok(2)}yes{/if}\n",
            ),
        ],
    );
    index(&dir, ".carto");
    let graph = dir.join(".carto");

    let file_id = "file:web/src/Comp.svelte";
    for sym in ["ask", "sync", "rows", "ok"] {
        let callers = callers_of(&graph, &format!("symbol:web/src/engine.ts::{sym}"));
        assert!(callers.iter().any(|c| c == file_id), "markup call to {sym} must credit the component file: {callers:?}");
    }
}

#[test]
fn gap4_svelte_markup_with_multibyte_text_does_not_panic() {
    let dir = write_fixture(
        "gap4mb",
        &[
            (".gitignore", "/.carto\n"),
            (".carto.toml", "languages = [\"typescript\"]\n\n[repo]\nname = \"gap4mb\"\n"),
            ("web/package.json", "{\"name\": \"gap4mb-web\", \"private\": true}\n"),
            ("web/src/engine.ts", "export function sync(x: number): number { return x; }\n"),
            (
                "web/src/Comp.svelte",
                "<script lang=\"ts\">\n  import { sync } from \"./engine\";\n</script>\n<p>— em dash and ünïcödé before the tag —</p>\n<button onclick={() => sync(1)}>— {sync(2)} —</button>\n",
            ),
        ],
    );
    index(&dir, ".carto");
    let graph = dir.join(".carto");
    let callers = callers_of(&graph, "symbol:web/src/engine.ts::sync");
    assert!(
        callers.iter().any(|c| c == "file:web/src/Comp.svelte"),
        "markup calls must survive multibyte text: {callers:?}"
    );
}

#[test]
fn ts_path_aliases_and_sveltekit_lib_resolve() {
    let dir = write_fixture(
        "alias",
        &[
            (".gitignore", "/.carto\n"),
            (".carto.toml", "languages = [\"typescript\"]\n\n[repo]\nname = \"alias\"\n"),
            (
                "web/package.json",
                "{\"name\": \"alias-web\", \"private\": true, \"imports\": {\"#lib\": \"./src/lib/index.js\", \"#lib/*\": \"./src/lib/*\"}}\n",
            ),
            ("web/svelte.config.js", "export default {};\n"),
            (
                "web/tsconfig.json",
                "{\n  // jsonc comment\n  \"compilerOptions\": {\n    \"baseUrl\": \".\",\n    \"paths\": { \"@/*\": [\"./src/*\"] }\n  }\n}\n",
            ),
            (
                "web/src/lib/utils/styles.ts",
                "export function cn(...xs: string[]): string { return xs.join(\" \"); }\n",
            ),
            ("web/src/lib/helper.ts", "export function helper(x: number): number { return x; }\n"),
            (
                "web/src/app.ts",
                "import { helper } from \"@/lib/helper.js\";\nexport function boot() { const v = helper(1); return v; }\n",
            ),
            (
                "web/src/Comp.svelte",
                "<script lang=\"ts\">\n  import { cn } from \"#lib/utils/styles.js\";\n</script>\n<div class={cn(\"a\", \"b\")}>x</div>\n",
            ),
        ],
    );
    index(&dir, ".carto");
    let graph = dir.join(".carto");

    let cn_callers = callers_of(&graph, "symbol:web/src/lib/utils/styles.ts::cn");
    assert!(
        cn_callers.iter().any(|c| c == "file:web/src/Comp.svelte"),
        "#lib alias markup call must resolve: {cn_callers:?}"
    );
    let helper_callers = callers_of(&graph, "symbol:web/src/lib/helper.ts::helper");
    assert!(
        helper_callers.iter().any(|c| c == "symbol:web/src/app.ts::boot"),
        "@/* tsconfig path alias call must resolve: {helper_callers:?}"
    );
    let o = query(&graph, &["deps", "file:web/src/Comp.svelte", "--out", "--type", "imports", "--json"]);
    let text = String::from_utf8_lossy(&o.stdout);
    assert!(text.contains("file:web/src/lib/utils/styles.ts"), "#lib import edge: {text}");
}

#[test]
fn gap8_class_field_arrows_are_symbols() {
    let dir = write_fixture(
        "gap8",
        &[
            (".gitignore", "/.carto\n"),
            (".carto.toml", "languages = [\"typescript\"]\n\n[repo]\nname = \"gap8\"\n"),
            ("web/package.json", "{\"name\": \"gap8-web\", \"private\": true}\n"),
            ("web/src/engine.ts", "export function sync(x: number): number { return x; }\n"),
            (
                "web/src/host.ts",
                "import { sync } from \"./engine\";\nexport class Host {\n  field = () => sync(1);\n}\n",
            ),
        ],
    );
    index(&dir, ".carto");
    let graph = dir.join(".carto");

    let o = query(&graph, &["node", "symbol:web/src/host.ts::Host::field", "--json"]);
    assert_eq!(o.status.code(), Some(0), "Host::field must be a symbol: {}", String::from_utf8_lossy(&o.stderr));
    let sync_callers = callers_of(&graph, "symbol:web/src/engine.ts::sync");
    assert!(
        sync_callers.iter().any(|c| c == "symbol:web/src/host.ts::Host::field"),
        "field arrow body call must credit Host::field: {sync_callers:?}"
    );
}

#[test]
fn gap2_rust_bare_names_imported_through_reexports_resolve() {
    let dir = write_fixture(
        "gap2",
        &[
            (".gitignore", "/.carto\n"),
            (".carto.toml", "languages = [\"rust\"]\n\n[repo]\nname = \"gap2\"\n"),
            ("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n"),
            ("crates/a/Cargo.toml", "[package]\nname = \"a\"\nversion = \"0.1.0\"\n"),
            (
                "crates/a/src/lib.rs",
                "mod m;\nmod other;\npub use m::f;\n\npub fn g() { crate::f(); }\n",
            ),
            ("crates/a/src/m.rs", "pub fn f() {}\n"),
            ("crates/a/src/other.rs", "use crate::f;\n\npub fn h() { f(); }\n"),
            (
                "crates/b/Cargo.toml",
                "[package]\nname = \"b\"\nversion = \"0.1.0\"\n\n[dependencies]\na = { path = \"../a\" }\n",
            ),
            ("crates/b/src/lib.rs", "use a::{f};\n\npub fn k() { f(); }\n"),
        ],
    );
    index(&dir, ".carto");
    let graph = dir.join(".carto");

    let f_id = "symbol:crates/a/src/m.rs::f";
    let o = query(&graph, &["deps", f_id, "--in", "--type", "calls", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let edges = v["edges"].as_array().unwrap();
    for caller in ["symbol:crates/a/src/other.rs::h", "symbol:crates/b/src/lib.rs::k"] {
        assert!(
            edges.iter().any(|e| e["from"] == caller && e["confidence"] == "certain"),
            "{caller} -> a::m::f must be certain via use+re-export: {edges:?}"
        );
    }
}

#[test]
fn gap3_rust_calls_inside_macro_arguments_are_read() {
    let dir = write_fixture(
        "gap3",
        &[
            (".gitignore", "/.carto\n"),
            (".carto.toml", "languages = [\"rust\"]\n\n[repo]\nname = \"gap3\"\n"),
            ("Cargo.toml", "[workspace]\nmembers = [\"crates/app\"]\n"),
            ("crates/app/Cargo.toml", "[package]\nname = \"app\"\nversion = \"0.1.0\"\n"),
            (
                "crates/app/src/lib.rs",
                "pub fn f() -> u32 { 1 }\n\n#[test]\nfn t() { assert_eq!(f(), 1); let v = vec![f()]; }\n\nfn j() -> u32 { let _ = format!(\"{:?}\", f()); 0 }\n",
            ),
        ],
    );
    index(&dir, ".carto");
    let graph = dir.join(".carto");

    let f_callers = callers_of(&graph, "symbol:crates/app/src/lib.rs::f");
    assert!(f_callers.iter().any(|c| c == "test:crates/app/src/lib.rs::t"), "assert_eq!/vec! bodies must credit t: {f_callers:?}");
    assert!(f_callers.iter().any(|c| c == "symbol:crates/app/src/lib.rs::j"), "format! body must credit j: {f_callers:?}");

    let o = query(&graph, &["deps", "symbol:crates/app/src/lib.rs::f", "--in", "--type", "calls", "--json"]);
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let macro_edge = v["edges"].as_array().unwrap().iter().any(|e| {
        e["from"] == "test:crates/app/src/lib.rs::t" && e["confidence"] == "inferred" && e["reason"] == "macro-body"
    });
    assert!(macro_edge, "macro-argument calls must be inferred with reason macro-body: {}", String::from_utf8_lossy(&o.stdout));
}

#[test]
fn gap5_rust_coverage_counts_test_calls_edges() {
    let dir = write_fixture(
        "gap5",
        &[
            (".gitignore", "/.carto\n"),
            (".carto.toml", "languages = [\"rust\"]\n\n[repo]\nname = \"gap5\"\n"),
            ("Cargo.toml", "[workspace]\nmembers = [\"crates/log\"]\n"),
            ("crates/log/Cargo.toml", "[package]\nname = \"log\"\nversion = \"0.1.0\"\n"),
            (
                "crates/log/src/lib.rs",
                "pub fn seal(x: u32) -> u32 { x }\n\n#[test]\nfn a_fold_stops_at_the_seal() { assert_eq!(seal(1), 1); }\n",
            ),
        ],
    );
    index(&dir, ".carto");
    let graph = dir.join(".carto");

    let o = query(&graph, &["coverage", "symbol:crates/log/src/lib.rs::seal", "--json"]);
    assert_eq!(o.status.code(), Some(0), "coverage: {}", String::from_utf8_lossy(&o.stderr));
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let tests: Vec<&str> = v["tests"].as_array().unwrap().iter().map(|t| t.as_str().unwrap()).collect();
    assert!(
        tests.contains(&"test:crates/log/src/lib.rs::a_fold_stops_at_the_seal"),
        "coverage must include the test node that calls seal: {tests:?}"
    );
}

#[test]
fn gap9_version_names_the_build_commit() {
    let mut cmd = carto();
    cmd.arg("version");
    let o = run(&mut cmd);
    assert_eq!(o.status.code(), Some(0));
    let v = stdout_json(&o);
    assert_eq!(v["name"], "carto");
    assert_eq!(v["version"], env!("CARGO_PKG_VERSION"));
    let head = Command::new("git")
        .args(["-C", env!("CARGO_MANIFEST_DIR"), "rev-parse", "HEAD"])
        .output()
        .expect("git rev-parse");
    let head = String::from_utf8_lossy(&head.stdout).trim().to_string();
    assert_eq!(v["commit"].as_str(), Some(head.as_str()), "carto version must name the build commit: {v}");
    assert!(v["dirty"].is_boolean(), "carto version must report dirty flag: {v}");
}
