use crate::model::*;
use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

#[derive(Debug)]
pub enum Verb {
    Node { id: String },
    Deps { id: String, dir: String, types: Vec<String>, depth: usize, external: bool },
    Search { term: String, kind: Option<String>, limit: usize },
    Impact { id: String, types: Vec<String>, direction: String },
    Cycles { min: usize, file: bool },
    Hotspots { top: usize },
    Trace { a: String, b: String, max_paths: usize, types: Vec<String> },
    Subgraph { id: String, types: Vec<String> },
    List { kind: Option<String>, package: Option<String>, limit: usize },
    Coverage { id: String },
    Stats,
}

pub struct Resp {
    pub items: Vec<Value>,
    pub doc: Option<Value>,
}

impl Resp {
    pub fn one(v: Value) -> Resp {
        Resp {
            doc: Some(v.clone()),
            items: vec![v],
        }
    }
}

pub fn execute(db: &Connection, verb: &Verb) -> Result<Resp, String> {
    match verb {
        Verb::Node { id } => node(db, id),
        Verb::Deps { id, dir, types, depth, external } => deps(db, id, dir, types, *depth, *external),
        Verb::Search { term, kind, limit } => search(db, term, kind.as_deref(), *limit),
        Verb::Impact { id, types, direction } => impact(db, id, types, direction),
        Verb::Cycles { min, file } => cycles(db, *min, *file),
        Verb::Hotspots { top } => hotspots(db, *top),
        Verb::Trace { a, b, max_paths, types } => trace(db, a, b, *max_paths, types),
        Verb::Subgraph { id, types } => subgraph(db, id, types),
        Verb::List { kind, package, limit } => list(db, kind.as_deref(), package.as_deref(), *limit),
        Verb::Coverage { id } => coverage(db, id),
        Verb::Stats => stats(db),
    }
}

fn get_meta(db: &Connection, key: &str) -> Result<String, String> {
    db.query_row("SELECT value FROM meta WHERE key=?1", rusqlite::params![key], |r| r.get(0))
        .map_err(|e| format!("meta {key}: {e}"))
}

fn meta_json<T: serde::de::DeserializeOwned>(db: &Connection, key: &str) -> Result<T, String> {
    serde_json::from_str(&get_meta(db, key)?).map_err(|e| format!("meta {key}: {e}"))
}

fn edge_rows(db: &Connection, id: &str, dir: &str, types: &[String]) -> Result<Vec<Edge>, String> {
    let mut sql = String::from("SELECT from_id, to_id, type, confidence, reason FROM edges WHERE ");
    match dir {
        "in" => sql.push_str("to_id=?1"),
        "out" => sql.push_str("from_id=?1"),
        _ => sql.push_str("(from_id=?1 OR to_id=?1)"),
    }
    if !types.is_empty() {
        sql.push_str(" AND type IN (");
        sql.push_str(&types.iter().map(|_| "?").collect::<Vec<_>>().join(","));
        sql.push(')');
    }
    sql.push_str(" ORDER BY from_id, type, to_id");
    let mut stmt = db.prepare(&sql).map_err(|e| e.to_string())?;
    let mut params: Vec<Box<dyn rusqlite::types::ToSql>> = vec![Box::new(id.to_string())];
    for t in types {
        params.push(Box::new(t.clone()));
    }
    let refs: Vec<&dyn rusqlite::types::ToSql> = params.iter().map(|b| b.as_ref()).collect();
    let rows = stmt
        .query_map(refs.as_slice(), |r| {
            Ok(Edge {
                from: r.get(0)?,
                to: r.get(1)?,
                kind: r.get(2)?,
                confidence: r.get(3)?,
                reason: r.get(4)?,
            })
        })
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| e.to_string())?);
    }
    Ok(out)
}

fn node_doc(db: &Connection, id: &str) -> Result<Option<Value>, String> {
    let r = db
        .query_row("SELECT doc FROM nodes WHERE id=?1", rusqlite::params![id], |r| r.get::<_, String>(0))
        .optional()
        .map_err(|e| e.to_string())?;
    match r {
        Some(doc) => Ok(Some(serde_json::from_str(&doc).map_err(|e| format!("node doc: {e}"))?)),
        None => Ok(None),
    }
}

use rusqlite::OptionalExtension;

fn require(db: &Connection, id: &str) -> Result<(), String> {
    let n: Option<String> = db
        .query_row("SELECT id FROM nodes WHERE id=?1", rusqlite::params![id], |r| r.get(0))
        .optional()
        .map_err(|e| e.to_string())?;
    if n.is_some() {
        Ok(())
    } else {
        Err(unknown_node(db, id))
    }
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0usize; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        for j in 1..=b.len() {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

fn unknown_node(db: &Connection, id: &str) -> String {
    let prefix = id.split(':').next().unwrap_or("");
    let pat = format!("{prefix}:%");
    let mut stmt = match db.prepare("SELECT id FROM nodes WHERE id LIKE ?1") {
        Ok(s) => s,
        Err(_) => return format!("unknown node: {id}"),
    };
    let rows = stmt.query_map(rusqlite::params![pat], |r| r.get::<_, String>(0));
    let candidates: Vec<String> = match rows {
        Ok(rs) => rs.filter_map(|r| r.ok()).collect(),
        Err(_) => Vec::new(),
    };
    let id_lc = id.to_lowercase();
    let threshold = (id_lc.len() / 3).max(3);
    let mut scored: Vec<(usize, i64, String)> = candidates
        .into_iter()
        .filter(|c| *c != id)
        .map(|c| {
            let d = levenshtein(&c.to_lowercase(), &id_lc);
            let f = fuzzy(&c.to_lowercase(), &id_lc).unwrap_or(i64::MIN);
            (d, -f, c)
        })
        .filter(|(d, _, _)| *d <= threshold)
        .collect();
    scored.sort();
    let suggestions: Vec<String> = scored.into_iter().take(5).map(|(_, _, c)| c).collect();
    if suggestions.is_empty() {
        format!("unknown node: {id}")
    } else {
        format!("unknown node: {id} (did you mean: {}?)", suggestions.join(", "))
    }
}

fn card_from_doc(id: &str, doc: Option<&Value>) -> Value {
    match doc {
        Some(v) => {
            let mut c = json!({
                "id": id,
                "kind": v.get("kind").cloned().unwrap_or(Value::Null),
                "label": v.get("label").cloned().unwrap_or(Value::Null),
                "path": v.get("path").cloned().unwrap_or(Value::Null),
                "signature": v.get("signature").cloned().unwrap_or(Value::Null),
                "loc": v.get("loc").cloned().unwrap_or(Value::Null),
                "package": v.get("package").cloned().unwrap_or(Value::Null),
            });
            if c.get("label").unwrap().is_null() {
                c.as_object_mut().unwrap().remove("label");
            }
            c
        }
        None => json!({"id": id}),
    }
}

fn card(db: &Connection, cache: &mut HashMap<String, Value>, id: &str) -> Result<Value, String> {
    if let Some(v) = cache.get(id) {
        return Ok(v.clone());
    }
    let v = card_from_doc(id, node_doc(db, id)?.as_ref());
    cache.insert(id.to_string(), v.clone());
    Ok(v)
}

fn tier(kind: &str) -> u8 {
    match kind {
        "contains" => 2,
        "references" => 1,
        _ => 0,
    }
}

fn list(db: &Connection, kind: Option<&str>, package: Option<&str>, limit: usize) -> Result<Resp, String> {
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

fn stats(db: &Connection) -> Result<Resp, String> {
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
        "packageFanIn": top(fan_in),
        "packageFanOut": top(fan_out),
        "hotspotsTop10": hot.items,
    });
    Ok(Resp::one(doc))
}

pub fn diff(a: &Connection, b: &Connection) -> Result<Resp, String> {
    let ids = |db: &Connection| -> Result<HashMap<String, String>, String> {
        let mut stmt = db.prepare("SELECT id, doc FROM nodes").map_err(|e| e.to_string())?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(|e| e.to_string())?;
        let mut m = HashMap::new();
        for row in rows {
            let (id, doc) = row.map_err(|e| e.to_string())?;
            m.insert(id, doc);
        }
        Ok(m)
    };
    let edge_keys = |db: &Connection| -> Result<HashSet<(String, String, String, String, Option<String>)>, String> {
        let mut stmt = db
            .prepare("SELECT from_id, to_id, type, confidence, reason FROM edges")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        let mut s = HashSet::new();
        for row in rows {
            s.insert(row.map_err(|e| e.to_string())?);
        }
        Ok(s)
    };
    let na = ids(a)?;
    let nb = ids(b)?;
    let mut added_nodes: Vec<String> = nb.keys().filter(|k| !na.contains_key(*k)).cloned().collect();
    let mut removed_nodes: Vec<String> = na.keys().filter(|k| !nb.contains_key(*k)).cloned().collect();
    added_nodes.sort();
    removed_nodes.sort();
    let mut changed_nodes: Vec<Value> = Vec::new();
    for (id, doc_b) in &nb {
        if let Some(doc_a) = na.get(id) {
            if doc_a != doc_b {
                let va: Value = serde_json::from_str(doc_a).map_err(|e| e.to_string())?;
                let vb: Value = serde_json::from_str(doc_b).map_err(|e| e.to_string())?;
                let mut fields: Vec<String> = Vec::new();
                if let (Some(oa), Some(ob)) = (va.as_object(), vb.as_object()) {
                    let mut keys: BTreeSet<&String> = oa.keys().collect();
                    keys.extend(ob.keys());
                    for k in keys {
                        if oa.get(k) != ob.get(k) {
                            fields.push(k.clone());
                        }
                    }
                }
                fields.sort();
                changed_nodes.push(json!({"id": id, "fields": fields}));
            }
        }
    }
    let ea = edge_keys(a)?;
    let eb = edge_keys(b)?;
    let edge_json = |es: HashSet<(String, String, String, String, Option<String>)>| -> Vec<Value> {
        let mut v: Vec<Value> = es
            .into_iter()
            .map(|(from, to, kind, confidence, reason)| {
                json!({"from": from, "to": to, "type": kind, "confidence": confidence, "reason": reason})
            })
            .collect();
        v.sort_by(|x, y| x.to_string().cmp(&y.to_string()));
        v
    };
    let added_edges: HashSet<_> = eb.difference(&ea).cloned().collect();
    let removed_edges: HashSet<_> = ea.difference(&eb).cloned().collect();
    let repo_a: RepoInfo = meta_json(a, "repo")?;
    let repo_b: RepoInfo = meta_json(b, "repo")?;
    let doc = json!({
        "from": repo_a.id,
        "to": repo_b.id,
        "counts": {
            "addedNodes": added_nodes.len(),
            "removedNodes": removed_nodes.len(),
            "changedNodes": changed_nodes.len(),
            "addedEdges": added_edges.len(),
            "removedEdges": removed_edges.len(),
        },
        "addedNodes": added_nodes,
        "removedNodes": removed_nodes,
        "changedNodes": changed_nodes,
        "addedEdges": edge_json(added_edges),
        "removedEdges": edge_json(removed_edges),
    });
    Ok(Resp::one(doc))
}

fn node(db: &Connection, id: &str) -> Result<Resp, String> {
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

fn deps(db: &Connection, id: &str, dir: &str, types: &[String], depth: usize, external: bool) -> Result<Resp, String> {
    require(db, id)?;
    let mut seen_edges: BTreeMap<(String, String, String), (Edge, String)> = BTreeMap::new();
    let mut nodes: HashSet<String> = HashSet::from([id.to_string()]);
    let mut frontier: Vec<(String, u8)> = vec![(id.to_string(), 0)];
    for _ in 0..depth.max(1) {
        let mut next: Vec<(String, u8)> = Vec::new();
        for (cur, _) in &frontier {
            for e in edge_rows(db, cur, dir, types)? {
                let other = if e.from == *cur { e.to.clone() } else { e.from.clone() };
                seen_edges.insert((e.from.clone(), e.kind.clone(), e.to.clone()), (e.clone(), other.clone()));
                if nodes.insert(other.clone()) {
                    next.push((other, tier(&e.kind)));
                }
            }
        }
        next.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
        frontier = next;
    }
    let mut cache: HashMap<String, Value> = HashMap::new();
    let mut edges: Vec<Value> = Vec::new();
    for (e, other) in seen_edges.values() {
        let mut v = serde_json::to_value(e).expect("edge serializes");
        v["id"] = json!(other);
        v["node"] = card(db, &mut cache, other)?;
        edges.push(v);
    }
    let mut node_list: Vec<String> = nodes.into_iter().collect();
    node_list.sort();
    let mut doc = json!({
        "id": id,
        "direction": dir,
        "depth": depth,
        "edges": edges,
        "nodes": node_list,
    });
    if external {
        let mut ext: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for n in &node_list {
            if let Some(v) = node_doc(db, n)? {
                if v.get("kind").and_then(|k| k.as_str()) == Some(KIND_FILE) {
                    if let Some(ei) = v.get("external_imports").and_then(|e| e.as_array()) {
                        let names: Vec<String> = ei.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect();
                        if !names.is_empty() {
                            ext.insert(n.clone(), names);
                        }
                    }
                }
            }
        }
        doc["external"] = json!(ext);
    }
    Ok(Resp {
        items: edges,
        doc: Some(doc),
    })
}

fn coverage(db: &Connection, id: &str) -> Result<Resp, String> {
    require(db, id)?;
    let mut test_ids: BTreeSet<String> = BTreeSet::new();
    for e in edge_rows(db, id, "in", &[EDGE_TESTS.to_string()])? {
        test_ids.insert(e.from.clone());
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
        }
    }
    let mut cache: HashMap<String, Value> = HashMap::new();
    let items: Vec<Value> = test_ids
        .iter()
        .map(|t| card(db, &mut cache, t))
        .collect::<Result<Vec<_>, String>>()?;
    let list: Vec<String> = test_ids.into_iter().collect();
    let doc = json!({"id": id, "count": list.len(), "tests": list});
    Ok(Resp { items, doc: Some(doc) })
}

fn fuzzy(term: &str, target: &str) -> Option<i64> {
    let t: Vec<char> = term.chars().collect();
    let s: Vec<char> = target.chars().collect();
    if t.is_empty() {
        return None;
    }
    let mut ti = 0usize;
    let mut first: Option<usize> = None;
    let mut last = 0usize;
    let mut consec = 0i64;
    let mut max_consec = 0i64;
    for (i, c) in s.iter().enumerate() {
        if ti < t.len() && *c == t[ti] {
            if first.is_none() {
                first = Some(i);
            }
            if ti > 0 && last == i.wrapping_sub(1) {
                consec += 1;
            } else {
                consec = 1;
            }
            max_consec = max_consec.max(consec);
            last = i;
            ti += 1;
        }
    }
    if ti < t.len() {
        return None;
    }
    let span = (last - first.unwrap_or(0)) as i64;
    let mut score = t.len() as i64 * 10 - span + max_consec * 3;
    if s.len() >= t.len() && s[..t.len()] == t[..] {
        score += 20;
    }
    if s == t {
        score += 100;
    }
    Some(score)
}

fn search(db: &Connection, term: &str, kind: Option<&str>, limit: usize) -> Result<Resp, String> {
    if term.trim().is_empty() {
        return Err("empty search term".to_string());
    }
    let t = term.to_lowercase();
    let sql = match kind {
        Some(k) => format!("SELECT id, kind, label FROM nodes WHERE kind='{k}' ORDER BY id"),
        None => "SELECT id, kind, label FROM nodes ORDER BY id".to_string(),
    };
    let mut stmt = db.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?)))
        .map_err(|e| e.to_string())?;
    let mut hits: Vec<(i64, String, Value)> = Vec::new();
    for row in rows {
        let (id, k, label) = row.map_err(|e| e.to_string())?;
        let label = label.unwrap_or_default().to_lowercase();
        let s_id = fuzzy(&t, &id.to_lowercase());
        let s_label = fuzzy(&t, &label);
        if let Some(score) = [s_id, s_label].into_iter().flatten().max() {
            hits.push((
                -score,
                id.clone(),
                json!({"id": id, "kind": k, "label": label, "score": score}),
            ));
        }
    }
    hits.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    hits.truncate(limit);
    let items: Vec<Value> = hits.into_iter().map(|h| h.2).collect();
    let doc = json!({"term": term, "count": items.len(), "results": items});
    Ok(Resp { doc: Some(doc), items })
}

fn impact(db: &Connection, id: &str, types: &[String], direction: &str) -> Result<Resp, String> {
    require(db, id)?;
    let mut visited: HashSet<String> = HashSet::from([id.to_string()]);
    let mut rings: Vec<Vec<String>> = vec![vec![id.to_string()]];
    let mut frontier = vec![id.to_string()];
    while !frontier.is_empty() {
        let mut next = Vec::new();
        for cur in &frontier {
            for e in edge_rows(db, cur, direction, types)? {
                let nb = if direction == "out" {
                    if e.from == *cur { e.to.clone() } else { e.from.clone() }
                } else if direction == "in" {
                    if e.to == *cur { e.from.clone() } else { e.to.clone() }
                } else {
                    if e.from == *cur { e.to.clone() } else { e.from.clone() }
                };
                if visited.insert(nb.clone()) {
                    next.push(nb);
                }
            }
        }
        if !next.is_empty() {
            next.sort();
            rings.push(next.clone());
        }
        frontier = next;
    }
    let mut cache: HashMap<String, Value> = HashMap::new();
    let mut items = Vec::new();
    for (hop, ring) in rings.iter().enumerate() {
        for n in ring {
            let mut v = card(db, &mut cache, n)?;
            v["hop"] = json!(hop);
            items.push(v);
        }
    }
    let mut set: Vec<String> = visited.into_iter().collect();
    set.sort();
    let doc = json!({"id": id, "direction": direction, "set": set, "rings": rings});
    Ok(Resp {
        items,
        doc: Some(doc),
    })
}

fn cycles(db: &Connection, min: usize, file: bool) -> Result<Resp, String> {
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

fn hotspots(db: &Connection, top: usize) -> Result<Resp, String> {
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

fn trace(db: &Connection, a: &str, b: &str, max_paths: usize, types: &[String]) -> Result<Resp, String> {
    require(db, a)?;
    require(db, b)?;
    let neighbors = |cur: &str| -> Result<Vec<(String, String)>, String> {
        let mut v: Vec<(String, String)> = edge_rows(db, cur, "both", types)?
            .into_iter()
            .map(|e| {
                if e.from == cur {
                    (e.to, e.kind)
                } else {
                    (e.from, e.kind)
                }
            })
            .collect();
        v.sort_by(|x, y| tier(&x.1).cmp(&tier(&y.1)).then_with(|| x.0.cmp(&y.0)));
        Ok(v)
    };
    let mut dist: HashMap<String, usize> = HashMap::from([(a.to_string(), 0)]);
    let mut preds: HashMap<String, Vec<(String, String)>> = HashMap::new();
    let mut queue = VecDeque::from([a.to_string()]);
    while let Some(cur) = queue.pop_front() {
        let d = dist[&cur];
        for (nb, kind) in neighbors(&cur)? {
            if !dist.contains_key(&nb) {
                dist.insert(nb.clone(), d + 1);
                preds.entry(nb.clone()).or_default().push((cur.clone(), kind));
                queue.push_back(nb);
            } else if dist[&nb] == d + 1 {
                preds.entry(nb.clone()).or_default().push((cur.clone(), kind));
            }
        }
    }
    if !dist.contains_key(b) {
        return Ok(Resp {
            items: Vec::new(),
            doc: Some(json!({"a": a, "b": b, "paths": []})),
        });
    }
    let mut paths: Vec<(Vec<String>, Vec<String>)> = Vec::new();
    fn walk(
        cur: &str,
        a: &str,
        preds: &HashMap<String, Vec<(String, String)>>,
        path: &mut Vec<String>,
        kinds: &mut Vec<String>,
        out: &mut Vec<(Vec<String>, Vec<String>)>,
        limit: usize,
    ) {
        if out.len() >= limit {
            return;
        }
        if cur == a {
            let mut p = path.clone();
            p.push(cur.to_string());
            p.reverse();
            let mut k = kinds.clone();
            k.reverse();
            out.push((p, k));
            return;
        }
        if let Some(ps) = preds.get(cur) {
            for (p, k) in ps {
                path.push(cur.to_string());
                kinds.push(k.clone());
                walk(p, a, preds, path, kinds, out, limit);
                path.pop();
                kinds.pop();
            }
        }
    }
    walk(b, a, &preds, &mut Vec::new(), &mut Vec::new(), &mut paths, max_paths);
    let items: Vec<Value> = paths
        .iter()
        .map(|(p, k)| json!({"nodes": p, "edge_kinds": k}))
        .collect();
    let doc = json!({"a": a, "b": b, "paths": items});
    Ok(Resp {
        items,
        doc: Some(doc),
    })
}

pub fn grep(
    sources: &std::path::Path,
    pattern: &str,
    path_prefix: Option<&str>,
    limit: usize,
) -> Result<Resp, String> {
    if pattern.is_empty() {
        return Err("empty grep pattern".to_string());
    }
    fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        if let Ok(rd) = std::fs::read_dir(dir) {
            for ent in rd.flatten() {
                let p = ent.path();
                if p.is_dir() {
                    walk(&p, out);
                } else {
                    out.push(p);
                }
            }
        }
    }
    let mut files: Vec<std::path::PathBuf> = Vec::new();
    walk(sources, &mut files);
    files.sort();
    let mut hits: Vec<Value> = Vec::new();
    'outer: for f in files {
        let rel = f
            .strip_prefix(sources)
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        if let Some(pre) = path_prefix {
            if !rel.starts_with(pre) {
                continue;
            }
        }
        let text = match std::fs::read_to_string(&f) {
            Ok(t) => t,
            Err(_) => continue,
        };
        for (lineno, line) in text.lines().enumerate() {
            let mut from = 0usize;
            while let Some(pos) = line[from..].find(pattern) {
                let col = from + pos + 1;
                let mut snippet = line.to_string();
                if snippet.len() > 240 {
                    snippet.truncate(240);
                }
                hits.push(json!({"path": rel, "line": lineno + 1, "col": col, "text": snippet}));
                from = from + pos + pattern.len();
                if hits.len() >= limit {
                    break 'outer;
                }
            }
        }
    }
    let doc = json!({
        "pattern": pattern,
        "path": path_prefix,
        "returned": hits.len(),
        "results": hits,
    });
    Ok(Resp {
        items: hits.clone(),
        doc: Some(doc),
    })
}

pub fn source(db: &Connection, id: &str, sources: &std::path::Path) -> Result<Resp, String> {
    require(db, id)?;
    let v = node_doc(db, id)?.expect("node exists");
    let kind = v.get("kind").and_then(|k| k.as_str()).unwrap_or_default().to_string();
    if !matches!(kind.as_str(), KIND_FILE | KIND_DOC | KIND_SYMBOL | KIND_TEST | KIND_MODULE) {
        return Ok(Resp { items: Vec::new(), doc: None });
    }
    let path = match v.get("path").and_then(|p| p.as_str()) {
        Some(p) => p.to_string(),
        None => return Ok(Resp { items: Vec::new(), doc: None }),
    };
    let full = sources.join(&path);
    let text = std::fs::read_to_string(&full)
        .map_err(|e| format!("read source {}: {e} (run `carto index`, or pass --sources)", full.display()))?;
    let span = v.get("span").cloned();
    let body = match &span {
        Some(Value::Array(a)) if a.len() == 2 => {
            let bytes = text.as_bytes();
            let lo = a[0].as_u64().unwrap_or(0) as usize;
            let hi = a[1].as_u64().unwrap_or(0) as usize;
            let lo = lo.min(bytes.len());
            let hi = hi.min(bytes.len()).max(lo);
            String::from_utf8_lossy(&bytes[lo..hi]).to_string()
        }
        _ => text,
    };
    let out = json!({
        "id": id,
        "kind": v.get("kind").cloned().unwrap_or(Value::Null),
        "path": path,
        "span": span,
        "loc": v.get("loc").cloned().unwrap_or(Value::Null),
        "bytes": body.len(),
        "text": body,
    });
    Ok(Resp::one(out))
}

fn subgraph(db: &Connection, id: &str, types: &[String]) -> Result<Resp, String> {
    require(db, id)?;
    let mut reachable: HashSet<String> = HashSet::from([id.to_string()]);
    let mut queue = VecDeque::from([id.to_string()]);
    while let Some(cur) = queue.pop_front() {
        for e in edge_rows(db, &cur, "out", types)? {
            if reachable.insert(e.to.clone()) {
                queue.push_back(e.to);
            }
        }
    }
    let parent: Option<String> = db
        .query_row(
            "SELECT from_id FROM edges WHERE type='contains' AND to_id=?1",
            rusqlite::params![id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let dead_weight: Vec<String> = match &parent {
        Some(p) => {
            let mut v = Vec::new();
            let mut stmt = db
                .prepare("SELECT to_id FROM edges WHERE type='contains' AND from_id=?1 ORDER BY to_id")
                .map_err(|e| e.to_string())?;
            let rows = stmt.query_map(rusqlite::params![p], |r| r.get(0)).map_err(|e| e.to_string())?;
            for row in rows {
                let c: String = row.map_err(|e| e.to_string())?;
                if c != id && !reachable.contains(&c) {
                    v.push(c);
                }
            }
            v
        }
        None => Vec::new(),
    };
    let mut used: Vec<String> = reachable.iter().cloned().collect();
    used.sort();
    let mut cache: HashMap<String, Value> = HashMap::new();
    let mut items = Vec::new();
    for u in &used {
        items.push(card(db, &mut cache, u)?);
    }
    let doc = json!({"id": id, "used": used, "dead_weight": dead_weight});
    Ok(Resp {
        items,
        doc: Some(doc),
    })
}
