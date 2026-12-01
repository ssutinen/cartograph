use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

pub fn carto() -> Command {
    Command::new(env!("CARGO_BIN_EXE_carto"))
}

pub fn run(cmd: &mut Command) -> Output {
    let out = cmd.output().expect("spawn carto");
    out
}

pub fn stdout_json(out: &Output) -> Value {
    let text = String::from_utf8_lossy(&out.stdout);
    let first = text.lines().next().unwrap_or("");
    serde_json::from_str(first).expect("stdout is json")
}

pub fn fixture_dir(tag: &str) -> PathBuf {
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

pub fn git(dir: &Path, args: &[&str], date: &str) -> Output {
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

pub fn index(dir: &Path, out: &str) -> Output {
    let mut cmd = carto();
    let out_abs = dir.join(out);
    cmd.args(["index", "--root", dir.to_str().unwrap(), "--out", out_abs.to_str().unwrap()]);
    let o = run(&mut cmd);
    assert!(o.status.success(), "index failed: {}", String::from_utf8_lossy(&o.stderr));
    o
}

pub fn export(dir_graph: &Path, out: &Path) -> Output {
    let mut cmd = carto();
    cmd.args(["export", "--graph"]).arg(dir_graph.join("graph.db")).args(["--out"]).arg(out);
    let o = run(&mut cmd);
    assert!(o.status.success(), "export failed: {}", String::from_utf8_lossy(&o.stderr));
    o
}

pub fn query(dir_graph: &Path, args: &[&str]) -> Output {
    let mut cmd = carto();
    cmd.arg("query").arg("--graph").arg(dir_graph.join("graph.db"));
    cmd.args(args);
    run(&mut cmd)
}
