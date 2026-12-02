use crate::config::CartoConfig;
use crate::model::*;
use rusqlite::{Connection, OptionalExtension};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::process::Command;

pub struct PlanArgs {
    pub ids: Vec<String>,
    pub diff: Option<String>,
    pub include_ambiguous: bool,
}

pub fn run(
    db: &Connection,
    sources: &Path,
    observed_db: Option<&Path>,
    root: &Path,
    cfg: &CartoConfig,
    args: &PlanArgs,
) -> Result<Value, String> {
    let mut changed_files = changed_files(db, root, args)?;
    let mut changed_ids: BTreeSet<String> = BTreeSet::new();
    {
        let mut stmt = db
            .prepare("SELECT id, path FROM nodes WHERE path IS NOT NULL")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)))
            .map_err(|e| e.to_string())?;
        for row in rows {
            let (id, path) = row.map_err(|e| e.to_string())?;
            if let Some(p) = path {
                if changed_files.contains(&p) {
                    changed_ids.insert(id);
                }
            }
        }
    }
    for id in &args.ids {
        if let Ok(Some(p)) = db.query_row("SELECT path FROM nodes WHERE id=?1", rusqlite::params![id], |r| {
            r.get::<_, Option<String>>(0)
        }) {
            changed_files.insert(p);
        }
        changed_ids.insert(id.clone());
    }

    let tests = plan_tests(db, observed_db, &changed_ids, args.include_ambiguous)?;
    let regenerate = plan_regenerate(cfg, &changed_files);
    let docs = plan_docs(db, &changed_ids, &changed_files)?;
    let copies = plan_copies(db, sources, &changed_files)?;
    let consumers = plan_consumers(db, &changed_files, args.include_ambiguous)?;
    let risk = plan_risk(db, &changed_ids, &changed_files)?;

    Ok(json!({
        "changed_files": changed_files.iter().cloned().collect::<Vec<_>>(),
        "changed_ids": changed_ids.iter().cloned().collect::<Vec<_>>(),
        "tests": tests,
        "regenerate": regenerate,
        "docs": docs,
        "copies": copies,
        "consumers": consumers,
        "risk": risk,
    }))
}

fn changed_files(db: &Connection, root: &Path, args: &PlanArgs) -> Result<BTreeSet<String>, String> {
    let mut out: BTreeSet<String> = BTreeSet::new();
    if !args.ids.is_empty() {
        for id in &args.ids {
            if let Ok(Some(p)) = db.query_row("SELECT path FROM nodes WHERE id=?1", rusqlite::params![id], |r| {
                r.get::<_, Option<String>>(0)
            }) {
                out.insert(p);
            }
        }
    }
    if let Some(rev) = &args.diff {
        let mut cmd = Command::new("git");
        cmd.arg("-C").arg(root).arg("diff").arg("--name-only");
        if !rev.is_empty() {
            cmd.arg(rev);
        }
        if let Ok(o) = cmd.output() {
            if o.status.success() {
                for line in String::from_utf8_lossy(&o.stdout).lines() {
                    let l = line.trim();
                    if !l.is_empty() {
                        out.insert(l.to_string());
                    }
                }
            }
        }
    }
    Ok(out)
}

fn path_package(path: &str) -> Option<String> {
    let mut best: Option<String> = None;
    for part in path.split('/') {
        let _ = part;
    }
    if let Some(i) = path.find("crates/") {
        let rest = &path[i + 7..];
        if let Some(slash) = rest.find('/') {
            return Some(rest[..slash].to_string());
        }
    }
    best
}

fn plan_tests(
    db: &Connection,
    observed_db: Option<&Path>,
    changed_ids: &BTreeSet<String>,
    include_ambiguous: bool,
) -> Result<Vec<Value>, String> {
    let mut test_ids: BTreeSet<String> = BTreeSet::new();
    let mut seen: HashSet<String> = changed_ids.iter().cloned().collect();
    let mut frontier: Vec<String> = changed_ids.iter().cloned().collect();
    while !frontier.is_empty() {
        let mut next: Vec<String> = Vec::new();
        for id in &frontier {
            let mut stmt = db
                .prepare("SELECT from_id FROM edges WHERE type IN ('calls','tests') AND to_id=?1 AND (?2 OR reason IS NULL OR reason NOT LIKE '%ambiguous%')")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(rusqlite::params![id, include_ambiguous], |r| r.get::<_, String>(0))
                .map_err(|e| e.to_string())?;
            for row in rows {
                let from = row.map_err(|e| e.to_string())?;
                if from.starts_with("test:") {
                    test_ids.insert(from.clone());
                }
                if seen.insert(from.clone()) {
                    next.push(from);
                }
            }
        }
        frontier = next;
    }
    let observed: HashSet<String> = match observed_db {
        Some(p) if p.exists() => {
            let obs = crate::trace::open_observed(p)?;
            let mut stmt = obs
                .prepare("SELECT DISTINCT s.test_id FROM spans s JOIN events e ON e.session_id=s.session_id AND e.span=s.span WHERE s.test_id IS NOT NULL")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| r.get::<_, String>(0))
                .map_err(|e| e.to_string())?;
            let mut s = HashSet::new();
            for row in rows {
                s.insert(row.map_err(|e| e.to_string())?);
            }
            s
        }
        _ => HashSet::new(),
    };
    let pkg_label: Option<String> = db
        .query_row("SELECT label FROM nodes WHERE kind='package' LIMIT 1", [], |r| r.get(0))
        .optional()
        .map_err(|e| e.to_string())?;
    let pkg_flag = match &pkg_label {
        Some(p) => format!("-p {p} "),
        None => String::new(),
    };
    let mut by_cmd: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for tid in &test_ids {
        let path: Option<String> = db
            .query_row("SELECT path FROM nodes WHERE id=?1", rusqlite::params![tid], |r| r.get(0))
            .optional()
            .map_err(|e| e.to_string())?;
        let label: Option<String> = db
            .query_row("SELECT label FROM nodes WHERE id=?1", rusqlite::params![tid], |r| r.get(0))
            .optional()
            .map_err(|e| e.to_string())?;
        let (path, label) = match (path, label) {
            (Some(p), Some(l)) => (p, l),
            _ => continue,
        };
        let (cmd, why) = if let Some(crate_name) = path_package(&path) {
            if let Some(rest) = path.strip_prefix(&format!("crates/{crate_name}/tests/")) {
                let stem = rest.trim_end_matches(".rs");
                (
                    format!("cargo test -p {crate_name} --test {stem}"),
                    format!("tests edge from changed code; integration test target crates/{crate_name}/tests/{stem}.rs"),
                )
            } else if path.starts_with(&format!("crates/{crate_name}/")) {
                let qual = tid
                    .strip_prefix("test:")
                    .unwrap_or(tid)
                    .strip_prefix(&format!("{path}::"))
                    .unwrap_or("")
                    .to_string();
                (
                    format!("cargo test -p {crate_name} {qual}"),
                    format!("tests edge from changed code; unit test in crates/{crate_name}"),
                )
            } else {
                continue;
            }
        } else if path.ends_with("_test.go") {
            let dir = std::path::Path::new(&path).parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
            (
                format!("go test ./{dir} -run {label}"),
                format!("tests edge from changed code; Go test in {path}"),
            )
        } else if path.ends_with(".test.mjs") || path.ends_with(".test.ts") || path.ends_with(".test.js") {
            (
                format!("node --test {path}"),
                format!("tests edge from changed code; TS/JS test file {path}"),
            )
        } else if let Some(stem) = path.strip_prefix("tests/").and_then(|r| r.strip_suffix(".rs")) {
            (
                format!("cargo test {pkg_flag}--test {stem}"),
                format!("tests edge from changed code; integration test target tests/{stem}.rs"),
            )
        } else if path.starts_with("src/") {
            let qual = tid
                .strip_prefix("test:")
                .unwrap_or(tid)
                .strip_prefix(&format!("{path}::"))
                .unwrap_or("")
                .to_string();
            (
                format!("cargo test {pkg_flag}{qual}"),
                format!("tests edge from changed code; unit test in {path}"),
            )
        } else {
            continue;
        };
        let is_observed = observed.contains(tid);
        by_cmd.entry(cmd).or_default().push(json!({
            "test": tid,
            "label": label,
            "path": path,
            "observed": if observed.is_empty() { Value::Null } else { json!(is_observed) },
            "why": why,
        }));
    }
    Ok(by_cmd
        .into_iter()
        .map(|(cmd, tests)| json!({"command": cmd, "tests": tests}))
        .collect())
}

fn plan_regenerate(cfg: &CartoConfig, changed: &BTreeSet<String>) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    for gen in &cfg.generated {
        let hit_direct = changed.iter().any(|f| f.starts_with(&gen.path) || gen.aliases.iter().any(|a| f.contains(a)));
        if hit_direct {
            out.push(json!({
                "recipe": gen.recipe,
                "why": format!("changed files touch generated path {} or its aliases", gen.path),
            }));
            continue;
        }
        let hit_fast = !gen.fast_when.is_empty()
            && changed.iter().any(|f| gen.fast_when.iter().any(|pat| crate::lang::glob_match(pat, f) || f.starts_with(pat.trim_end_matches('*'))));
        if hit_fast {
            if let Some(fast) = &gen.fast_recipe {
                out.push(json!({
                    "recipe": fast,
                    "why": format!("changed files match fast_when {:?} of generated {}", gen.fast_when, gen.path),
                }));
            } else {
                out.push(json!({
                    "recipe": gen.recipe,
                    "why": format!("changed files match fast_when {:?} of generated {}", gen.fast_when, gen.path),
                }));
            }
        }
    }
    for b in &cfg.bindings {
        if let Some(recipe) = &b.recipe {
            let hit = changed.iter().any(|f| {
                f.ends_with(".rs") && (f.contains("crates/") || f.contains("src/"))
            });
            if hit {
                out.push(json!({
                    "recipe": recipe,
                    "why": format!("a Rust source changed; regenerate bindings via {} into {}", b.tool, b.out),
                }));
            }
        }
    }
    out
}

fn plan_docs(
    db: &Connection,
    changed_ids: &BTreeSet<String>,
    changed_files: &BTreeSet<String>,
) -> Result<Vec<Value>, String> {
    let mut out: Vec<Value> = Vec::new();
    let mut stmt = db
        .prepare("SELECT from_id, to_id, reason FROM edges WHERE type='references'")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    let mut doc_seen: HashMap<String, Vec<String>> = HashMap::new();
    for row in rows {
        let (from, to, reason) = row.map_err(|e| e.to_string())?;
        if changed_ids.contains(&to) {
            doc_seen.entry(from).or_default().push(format!("{to} ({})", reason.unwrap_or_default()));
        }
    }
    let mut doc_keys: Vec<(&String, &Vec<String>)> = doc_seen.iter().collect();
    doc_keys.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then_with(|| a.0.cmp(b.0)));
    doc_keys.truncate(10);
    for (k, refs) in doc_keys {
        out.push(json!({
            "doc": k,
            "references": refs,
            "why": format!("references edge(s) to {} changed id(s)", refs.len()),
        }));
    }
    if let Ok(Some(raw)) = db
        .query_row("SELECT value FROM meta WHERE key='cochange'", [], |r| r.get::<_, String>(0))
        .optional()
        .map_err(|e| e.to_string())
    {
        if let Ok(arr) = serde_json::from_str::<Vec<Value>>(&raw) {
            let mut partners: BTreeMap<String, u64> = BTreeMap::new();
            for p in arr {
                let a = p.get("a").and_then(|x| x.as_str()).unwrap_or_default().to_string();
                let c = p.get("commits").and_then(|x| x.as_u64()).unwrap_or(0);
                let b = p.get("b").and_then(|x| x.as_str()).unwrap_or_default().to_string();
                if changed_files.contains(&a) {
                    *partners.entry(b.clone()).or_default() += c;
                }
                if changed_files.contains(&b) {
                    *partners.entry(a.clone()).or_default() += c;
                }
            }
            let mut v: Vec<(String, u64)> = partners.into_iter().collect();
            v.sort_by(|x, y| y.1.cmp(&x.1).then_with(|| x.0.cmp(&y.0)));
            for (p, c) in v.into_iter().take(10) {
                out.push(json!({
                    "cochange_partner": p,
                    "commits": c,
                    "why": format!("co-changed with a changed file in {c} commits"),
                }));
            }
        }
    }
    Ok(out)
}

fn plan_consumers(db: &Connection, changed_files: &BTreeSet<String>, include_ambiguous: bool) -> Result<Vec<Value>, String> {
    let mut out: Vec<Value> = Vec::new();
        let mut stmt = db
            .prepare("SELECT from_id, to_id, type FROM edges WHERE type IN ('reads','constructs') AND (?1 OR reason IS NULL OR reason NOT LIKE '%ambiguous%')")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(rusqlite::params![include_ambiguous], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))
            .map_err(|e| e.to_string())?;
        let mut changed_field_ids: HashSet<String> = HashSet::new();
        {
            let mut st = db.prepare("SELECT id, path FROM nodes WHERE path IS NOT NULL").map_err(|e| e.to_string())?;
            let rs = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))).map_err(|e| e.to_string())?;
            for row in rs {
                let (id, path) = row.map_err(|e| e.to_string())?;
                if let Some(p) = path {
                    if changed_files.contains(&p) && id.matches("::").count() >= 2 {
                        changed_field_ids.insert(id);
                    }
                }
            }
        }
        let mut consumers: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for row in rows {
            let (from, to, kind) = row.map_err(|e| e.to_string())?;
            if changed_field_ids.contains(&to) {
                let fpath: Option<String> = db.query_row("SELECT path FROM nodes WHERE id=?1", rusqlite::params![from], |r| r.get(0)).optional().map_err(|e| e.to_string())?;
                if let Some(fp) = fpath {
                    consumers.entry(fp).or_default().insert(format!("{kind} {to}"));
                }
            }
        }
        for (fp, whys) in consumers {
            if changed_files.contains(&fp) {
                continue;
            }
            out.push(json!({
                "mode": "consumer",
                "file": fp,
                "why": format!("reads/constructs changed fields: {}", whys.iter().cloned().collect::<Vec<_>>().join(", ")),
            }));
        }
    
    out.sort_by(|a, b| {
        let rank = |m: &Value| -> u8 {
            let f = m["file"].as_str().unwrap_or("");
            if f.starts_with("web/") || f.starts_with("tools/") { 0 } else { 1 }
        };
        rank(a).cmp(&rank(b)).then_with(|| a["file"].as_str().cmp(&b["file"].as_str()))
    });
    out.truncate(20);
    Ok(out)
}

fn plan_copies(db: &Connection, sources: &Path, changed_files: &BTreeSet<String>) -> Result<Vec<Value>, String> {
    let mut out: Vec<Value> = Vec::new();
    let text = crate::query::dupes(db, sources, 8, 0.8, 200, None, Some("file"))?;
    if let Some(doc) = text.doc {
        for p in doc.get("pairs").and_then(|v| v.as_array()).unwrap_or(&vec![]) {
            let a = p["a"].as_str().unwrap_or_default();
            let b = p["b"].as_str().unwrap_or_default();
            if changed_files.contains(a) || changed_files.contains(b) {
                out.push(json!({
                    "mode": "text",
                    "a": a,
                    "b": b,
                    "similarity": p["similarity"],
                    "why": "token-similar duplicate of a changed file (dupes)",
                }));
            }
        }
    }
    let proto = crate::query::dupes_protocol(db, sources, 8, 0.4, 200, None, Some("file"))?;
    if let Some(doc) = proto.doc {
        for g in doc.get("groups").and_then(|v| v.as_array()).unwrap_or(&vec![]) {
            let paths: Vec<&str> = g["paths"].as_array().map(|a| a.iter().filter_map(|x| x.as_str()).collect()).unwrap_or_default();
            if paths.iter().any(|p| changed_files.contains(*p)) {
                out.push(json!({
                    "mode": "protocol",
                    "group": paths,
                    "meanJaccard": g["meanJaccard"],
                    "why": "shared external protocol names with a changed file (dupes --protocol)",
                }));
            }
        }
    }
    Ok(out)
}

fn plan_risk(db: &Connection, changed_ids: &BTreeSet<String>, changed_files: &BTreeSet<String>) -> Result<Vec<Value>, String> {
    let mut out: Vec<Value> = Vec::new();
    let mut stmt = db
        .prepare("SELECT from_id, to_id, type, reason FROM edges WHERE confidence='inferred'")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    for row in rows {
        let (from, to, kind, reason) = row.map_err(|e| e.to_string())?;
        if changed_ids.contains(&from) || changed_ids.contains(&to) {
            out.push(json!({
                "edge": {"from": from, "to": to, "type": kind},
                "why": format!("inferred edge on the change path ({})", reason.unwrap_or_default()),
            }));
        }
    }
    out.sort_by(|a, b| a["edge"]["from"].as_str().cmp(&b["edge"]["from"].as_str()));
    out.truncate(25);
    let mut stmt2 = db
        .prepare("SELECT id, doc FROM nodes WHERE kind='file'")
        .map_err(|e| e.to_string())?;
    let rows2 = stmt2
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(|e| e.to_string())?;
    for row in rows2 {
        let (id, doc) = row.map_err(|e| e.to_string())?;
        let dv: Value = serde_json::from_str(&doc).map_err(|e| format!("node doc: {e}"))?;
        let unresolved = dv
            .get("unresolved_sites")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let path = dv.get("path").and_then(|p| p.as_str()).unwrap_or_default();
        if unresolved > 0 && changed_files.contains(path) {
            out.push(json!({
                "file": id,
                "unresolved_sites": unresolved,
                "why": format!("changed file has {unresolved} unresolved call sites"),
            }));
        }
    }
    Ok(out)
}
