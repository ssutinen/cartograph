use super::common::*;
use super::Resp;
use crate::model::{Edge, KIND_FILE, EDGE_IMPORTS};
use rusqlite::{Connection, OptionalExtension};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

pub(crate) fn deps(
    db: &Connection,
    id: &str,
    dir: &str,
    types: &[String],
    depth: usize,
    external: bool,
    include_ambiguous: bool,
) -> Result<Resp, String> {
    require(db, id)?;
    let mut seen_edges: BTreeMap<(String, String, String), (Edge, String)> = BTreeMap::new();
    let mut nodes: HashSet<String> = HashSet::from([id.to_string()]);
    let mut frontier: Vec<(String, u8)> = vec![(id.to_string(), 0)];
    for _ in 0..depth.max(1) {
        let mut next: Vec<(String, u8)> = Vec::new();
        for (cur, _) in &frontier {
            for e in edge_rows_opts(db, cur, dir, types, include_ambiguous)? {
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
    let unresolved = unresolved_sites(db, &node_list)?;
    let unresolved_files = unresolved_files(db, &node_list)?;
    let mut doc = json!({
        "id": id,
        "direction": dir,
        "depth": depth,
        "edges": edges,
        "nodes": node_list,
        "unresolved_sites": unresolved,
        "unresolved_files": unresolved_files,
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

pub(crate) fn impact(
    db: &Connection,
    id: &str,
    types: &[String],
    direction: &str,
    include_ambiguous: bool,
) -> Result<Resp, String> {
    require(db, id)?;
    let mut visited: HashSet<String> = HashSet::from([id.to_string()]);
    let mut rings: Vec<Vec<String>> = vec![vec![id.to_string()]];
    let mut frontier = vec![id.to_string()];
    while !frontier.is_empty() {
        let mut next = Vec::new();
        for cur in &frontier {
            for e in edge_rows_opts(db, cur, direction, types, include_ambiguous)? {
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
    let unresolved = unresolved_sites(db, &set)?;
    let doc = json!({"id": id, "direction": direction, "set": set, "rings": rings, "unresolved_sites": unresolved});
    Ok(Resp {
        items,
        doc: Some(doc),
    })
}

pub(crate) fn trace(
    db: &Connection,
    a: &str,
    b: &str,
    max_paths: usize,
    types: &[String],
    include_ambiguous: bool,
) -> Result<Resp, String> {
    require(db, a)?;
    require(db, b)?;
    let neighbors = |cur: &str| -> Result<Vec<(String, String)>, String> {
        let mut v: Vec<(String, String)> = edge_rows_opts(db, cur, "both", types, include_ambiguous)?
            .into_iter()
            .filter(|e| !(e.from.starts_with("doc:") || e.to.starts_with("doc:")))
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

pub(crate) fn subgraph(db: &Connection, id: &str, types: &[String], include_ambiguous: bool) -> Result<Resp, String> {
    require(db, id)?;
    let mut reachable: HashSet<String> = HashSet::from([id.to_string()]);
    let mut queue = VecDeque::from([id.to_string()]);
    while let Some(cur) = queue.pop_front() {
        for e in edge_rows_opts(db, &cur, "out", types, include_ambiguous)? {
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
    let unresolved = unresolved_sites(db, &used)?;
    let mut cache: HashMap<String, Value> = HashMap::new();
    let mut items = Vec::new();
    for u in &used {
        items.push(card(db, &mut cache, u)?);
    }
    let doc = json!({"id": id, "used": used, "dead_weight": dead_weight, "unresolved_sites": unresolved});
    Ok(Resp {
        items,
        doc: Some(doc),
    })
}
