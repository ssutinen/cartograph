use super::common::*;
use super::Resp;
use crate::model::*;
use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

pub(crate) fn node(db: &Connection, id: &str) -> Result<Resp, String> {
    require(db, id)?;
    let mut v = node_doc(db, id)?.expect("node exists");
    let mut children: Vec<String> = Vec::new();
    {
        let mut stmt = db
            .prepare("SELECT to_id FROM edges WHERE type='contains' AND from_id=?1 ORDER BY to_id")
            .map_err(|e| e.to_string())?;
        let rows = stmt.query_map(rusqlite::params![id], |r| r.get(0)).map_err(|e| e.to_string())?;
        for row in rows {
            children.push(row.map_err(|e| e.to_string())?);
        }
    }
    v["children"] = json!(children);
    Ok(Resp::one(v))
}

pub(crate) fn list(db: &Connection, kind: Option<&str>, package: Option<&str>, limit: usize) -> Result<Resp, String> {
    let mut where_clause = String::new();
    let mut params: Vec<String> = Vec::new();
    if let Some(k) = kind {
        where_clause.push_str("kind=? AND ");
        params.push(k.to_string());
    }
    if let Some(p) = package {
        where_clause.push_str("(package=? OR id=?) AND ");
        params.push(p.to_string());
        params.push(p.to_string());
    }
    where_clause.push_str("1=1");
    let total: i64 = {
        let sql = format!("SELECT COUNT(*) FROM nodes WHERE {where_clause}");
        let mut stmt = db.prepare(&sql).map_err(|e| e.to_string())?;
        let refs: Vec<&dyn rusqlite::types::ToSql> = params.iter().map(|p| p as &dyn rusqlite::types::ToSql).collect();
        stmt.query_row(refs.as_slice(), |r| r.get(0)).map_err(|e| e.to_string())?
    };
    let sql = format!("SELECT id, kind, label, path FROM nodes WHERE {where_clause} ORDER BY id LIMIT ?");
    let mut stmt = db.prepare(&sql).map_err(|e| e.to_string())?;
    let mut params2 = params.clone();
    params2.push(limit.to_string());
    let refs: Vec<&dyn rusqlite::types::ToSql> = params2.iter().map(|p| p as &dyn rusqlite::types::ToSql).collect();
    let rows = stmt
        .query_map(refs.as_slice(), |r| {
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "kind": r.get::<_, String>(1)?,
                "label": r.get::<_, Option<String>>(2)?,
                "path": r.get::<_, Option<String>>(3)?,
            }))
        })
        .map_err(|e| e.to_string())?;
    let mut items = Vec::new();
    for row in rows {
        items.push(row.map_err(|e| e.to_string())?);
    }
    let doc = json!({"kind": kind, "package": package, "total": total, "count": items.len(), "items": items});
    Ok(Resp {
        items: items.clone(),
        doc: Some(doc),
    })
}

pub(crate) fn stats(db: &Connection) -> Result<Resp, String> {
    let repo: RepoInfo = meta_json(db, "repo")?;
    let format_version: u32 = get_meta(db, "formatVersion")?.parse::<u32>().map_err(|e| e.to_string())?;
    let cycles: CycleReport = meta_json(db, "cycles")?;
    let mut by_kind: BTreeMap<String, usize> = BTreeMap::new();
    {
        let mut stmt = db.prepare("SELECT kind, COUNT(*) FROM nodes GROUP BY kind").map_err(|e| e.to_string())?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))).map_err(|e| e.to_string())?;
        for row in rows {
            let (k, c) = row.map_err(|e| e.to_string())?;
            by_kind.insert(k, c as usize);
        }
    }
    let mut by_edge: BTreeMap<String, usize> = BTreeMap::new();
    {
        let mut stmt = db
            .prepare("SELECT type || ':' || confidence, COUNT(*) FROM edges GROUP BY type, confidence")
            .map_err(|e| e.to_string())?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))).map_err(|e| e.to_string())?;
        for row in rows {
            let (k, c) = row.map_err(|e| e.to_string())?;
            by_edge.insert(k, c as usize);
        }
    }
    let fan = |col: &str| -> Result<BTreeMap<String, usize>, String> {
        let sql = format!(
            "SELECT {col}, COUNT(*) FROM edges WHERE type='imports' AND from_id LIKE 'package:%' AND to_id LIKE 'package:%' GROUP BY {col}"
        );
        let mut stmt = db.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))).map_err(|e| e.to_string())?;
        let mut m = BTreeMap::new();
        for row in rows {
            let (k, c) = row.map_err(|e| e.to_string())?;
            m.insert(k, c as usize);
        }
        Ok(m)
    };
    let fan_in = fan("to_id")?;
    let fan_out = fan("from_id")?;
    let top = |m: BTreeMap<String, usize>| -> Vec<(String, usize)> {
        let mut v: Vec<(String, usize)> = m.into_iter().collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        v.truncate(10);
        v
    };
    let mut drift_entries = 0usize;
    let mut drift_pkgs = 0usize;
    {
        let mut stmt = db.prepare("SELECT drift FROM nodes WHERE drift IS NOT NULL").map_err(|e| e.to_string())?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0)).map_err(|e| e.to_string())?;
        for row in rows {
            let d = row.map_err(|e| e.to_string())?;
            if let Ok(arr) = serde_json::from_str::<Vec<String>>(&d) {
                if !arr.is_empty() {
                    drift_pkgs += 1;
                    drift_entries += arr.len();
                }
            }
        }
    }
    let mut unresolved_sites_total = 0u64;
    let mut unresolved_external_total = 0u64;
    {
        let mut stmt = db
            .prepare("SELECT doc FROM nodes WHERE kind='file'")
            .map_err(|e| e.to_string())?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0)).map_err(|e| e.to_string())?;
        for row in rows {
            let d = row.map_err(|e| e.to_string())?;
            if let Ok(v) = serde_json::from_str::<Value>(&d) {
                if let Some(n) = v.get("unresolved_sites").and_then(|x| x.as_u64()) {
                    unresolved_sites_total += n;
                }
                if let Some(n) = v.get("unresolved_external").and_then(|x| x.as_u64()) {
                    unresolved_external_total += n;
                }
            }
        }
    }
    let hot = hotspots(db, 10)?;
    let doc = json!({
        "repo": repo,
        "formatVersion": format_version,
        "nodes": by_kind.values().sum::<usize>(),
        "edges": by_edge.values().sum::<usize>(),
        "byKind": by_kind,
        "byEdge": by_edge,
        "cycles": {"package": cycles.package.len(), "file": cycles.file.len()},
        "drift": {"packagesWithDrift": drift_pkgs, "entries": drift_entries},
        "unresolvedSites": unresolved_sites_total,
        "unresolvedExternalSites": unresolved_external_total,
        "packageFanIn": top(fan_in),
        "packageFanOut": top(fan_out),
        "hotspotsTop10": hot.items,
    });
    Ok(Resp::one(doc))
}

pub(crate) fn cycles(db: &Connection, min: usize, file: bool) -> Result<Resp, String> {
    let cs: CycleReport = meta_json(db, "cycles")?;
    let cs = if file { &cs.file } else { &cs.package };
    let filtered: Vec<&Vec<String>> = cs.iter().filter(|c| c.len() >= min).collect();
    let items: Vec<Value> = filtered
        .iter()
        .map(|c| json!({"nodes": c, "size": c.len()}))
        .collect();
    let doc = json!({
        "level": if file { "file" } else { "package" },
        "min": min,
        "cycles": filtered,
    });
    Ok(Resp {
        items,
        doc: Some(doc),
    })
}

pub(crate) fn overview(db: &Connection) -> Result<Resp, String> {
    let stats = stats(db)?;
    let stats_doc = stats.doc.clone().unwrap_or(Value::Null);
    let lean_stats = json!({
        "repo": stats_doc.get("repo").cloned().unwrap_or(Value::Null),
        "nodes": stats_doc.get("nodes").cloned().unwrap_or(Value::Null),
        "edges": stats_doc.get("edges").cloned().unwrap_or(Value::Null),
        "byKind": stats_doc.get("byKind").cloned().unwrap_or(Value::Null),
        "cycles": stats_doc.get("cycles").cloned().unwrap_or(Value::Null),
        "drift": stats_doc.get("drift").cloned().unwrap_or(Value::Null),
    });
    let hot = hotspots(db, 5)?;
    let sm = super::analysis::smells(db, 0, 0, 5)?;
    let lean_hot: Vec<Value> = hot
        .items
        .iter()
        .map(|h| json!({"id": h["id"], "score": h["score"]}))
        .collect();
    let lean_smells: Vec<Value> = sm
        .items
        .iter()
        .map(|s| json!({"id": s["id"], "smell": s["smell"]}))
        .collect();
    let ids_of = |kind: &str| -> Result<Vec<String>, String> {
        let mut stmt = db
            .prepare("SELECT id FROM nodes WHERE kind=?1 ORDER BY id")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(rusqlite::params![kind], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| e.to_string())?);
        }
        Ok(out)
    };
    let packages = ids_of("package")?;
    let modules = ids_of("module")?;
    let doc = json!({
        "stats": lean_stats,
        "packages": packages,
        "modules": modules,
        "hotspotsTop5": lean_hot,
        "smellsTop5": lean_smells,
    });
    Ok(Resp::one(doc))
}

pub(crate) fn hotspots(db: &Connection, top: usize) -> Result<Resp, String> {
    let mut stmt = db
        .prepare("SELECT id, kind, complexity, churn FROM nodes WHERE complexity IS NOT NULL")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    let mut hs: Vec<(u64, String, Value)> = Vec::new();
    for row in rows {
        let (id, kind, complexity, churn) = row.map_err(|e| e.to_string())?;
        let (commits, last_touch) = match churn {
            Some(c) => {
                let cv: Value = serde_json::from_str(&c).unwrap_or(Value::Null);
                (
                    cv.get("commits").and_then(|x| x.as_u64()).unwrap_or(0),
                    cv.get("last_touch").and_then(|x| x.as_str()).map(|s| s.to_string()),
                )
            }
            None => (0, None),
        };
        let cx = complexity as u64;
        let score = cx * (1 + commits);
        hs.push((
            score,
            id.clone(),
            json!({
                "id": id,
                "kind": kind,
                "score": score,
                "complexity": cx,
                "commits": commits,
                "last_touch": last_touch,
            }),
        ));
    }
    hs.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    hs.truncate(top);
    let items: Vec<Value> = hs.into_iter().map(|h| h.2).collect();
    let doc = json!({"top": top, "hotspots": items});
    Ok(Resp {
        items,
        doc: Some(doc),
    })
}

pub(crate) fn coverage(db: &Connection, id: &str, include_ambiguous: bool) -> Result<Resp, String> {
    require(db, id)?;
    let mut test_ids: BTreeSet<String> = BTreeSet::new();
    for e in edge_rows_opts(db, id, "in", &[EDGE_TESTS.to_string()], include_ambiguous)? {
        test_ids.insert(e.from.clone());
    }
    let direct = test_ids.len();
    let mut reachable: HashSet<String> = HashSet::from([id.to_string()]);
    let mut frontier = vec![id.to_string()];
    while !frontier.is_empty() {
        let mut next = Vec::new();
        for cur in &frontier {
            for e in edge_rows_opts(db, cur, "in", &[EDGE_CALLS.to_string()], include_ambiguous)? {
                if reachable.insert(e.from.clone()) {
                    next.push(e.from);
                }
            }
        }
        frontier = next;
    }
    for r in &reachable {
        for e in edge_rows_opts(db, r, "in", &[EDGE_TESTS.to_string()], include_ambiguous)? {
            test_ids.insert(e.from.clone());
        }
        for e in edge_rows_opts(db, r, "in", &[EDGE_CALLS.to_string()], include_ambiguous)? {
            if e.from.starts_with("test:") {
                test_ids.insert(e.from.clone());
            }
        }
    }
    if let Some(v) = node_doc(db, id)? {
        if v.get("kind").and_then(|k| k.as_str()) == Some(KIND_FILE) {
            if let Some(path) = v.get("path").and_then(|p| p.as_str()) {
                let prefix = format!("test:{path}::");
                let mut stmt = db
                    .prepare("SELECT id FROM nodes WHERE kind=?1 AND id LIKE ?2 ORDER BY id")
                    .map_err(|e| e.to_string())?;
                let rows = stmt
                    .query_map(rusqlite::params![KIND_TEST, format!("{prefix}%")], |r| r.get::<_, String>(0))
                    .map_err(|e| e.to_string())?;
                for row in rows {
                    test_ids.insert(row.map_err(|e| e.to_string())?);
                }
            }
            let mut stmt = db
                .prepare(
                    "SELECT from_id FROM edges WHERE to_id=?1 AND type IN ('tests','calls') AND from_id LIKE 'test:%'",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(rusqlite::params![id], |r| r.get::<_, String>(0))
                .map_err(|e| e.to_string())?;
            for row in rows {
                test_ids.insert(row.map_err(|e| e.to_string())?);
            }
        }
    }
    let mut cache: HashMap<String, Value> = HashMap::new();
    let items: Vec<Value> = test_ids
        .iter()
        .map(|t| card(db, &mut cache, t))
        .collect::<Result<Vec<_>, String>>()?;
    let list: Vec<String> = test_ids.into_iter().collect();
    let doc = json!({"id": id, "count": list.len(), "direct": direct, "tests": list});
    Ok(Resp { items, doc: Some(doc) })
}

pub(crate) fn search(db: &Connection, term: &str, kind: Option<&str>, limit: usize) -> Result<Resp, String> {
    if term.trim().is_empty() {
        return Err("empty search term".to_string());
    }
    let t = term.to_lowercase();
    let sql = match kind {
        Some(k) => format!("SELECT id, kind, label, path, doc FROM nodes WHERE kind='{k}' ORDER BY id"),
        None => "SELECT id, kind, label, path, doc FROM nodes ORDER BY id".to_string(),
    };
    let mut stmt = db.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, String>(4)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    let mut hits: Vec<(i64, String, Value)> = Vec::new();
    for row in rows {
        let (id, k, label, path, doc_json) = row.map_err(|e| e.to_string())?;
        let label_lc = label.as_deref().unwrap_or_default().to_lowercase();
        let s_id = fuzzy(&t, &id.to_lowercase());
        let s_label = fuzzy(&t, &label_lc);
        let mut title: Option<String> = None;
        let mut s_title = None;
        if k == "doc" {
            if let Ok(dv) = serde_json::from_str::<Value>(&doc_json) {
                title = dv
                    .get("title")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                if let Some(t_ref) = &title {
                    s_title = fuzzy(&t, &t_ref.to_lowercase());
                }
            }
        }
        if let Some(score) = [s_id, s_label, s_title].into_iter().flatten().max() {
            hits.push((
                -score,
                id.clone(),
                json!({"id": id, "kind": k, "label": label, "path": path, "title": title, "score": score}),
            ));
        }
    }
    hits.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    hits.truncate(limit);
    let items: Vec<Value> = hits.into_iter().map(|h| h.2).collect();
    let doc = json!({"term": term, "count": items.len(), "results": items});
    Ok(Resp { doc: Some(doc), items })
}
