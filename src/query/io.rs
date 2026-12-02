use super::common::*;
use super::Resp;
use crate::model::*;
use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap, HashSet};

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

pub fn source(db: &Connection, id: &str, sources: &std::path::Path, head: Option<usize>) -> Result<Resp, String> {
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
    let (body, truncated) = match head {
        Some(n) => {
            let lines: Vec<&str> = body.lines().collect();
            let cut = lines.len().min(n);
            (lines[..cut].join("\n"), cut < lines.len())
        }
        None => (body, false),
    };
    let out = json!({
        "id": id,
        "kind": v.get("kind").cloned().unwrap_or(Value::Null),
        "path": path,
        "span": span,
        "loc": v.get("loc").cloned().unwrap_or(Value::Null),
        "bytes": body.len(),
        "truncated": truncated,
        "text": body,
    });
    Ok(Resp::one(out))
}
