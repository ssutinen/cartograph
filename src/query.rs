use crate::model::*;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

pub enum Verb {
    Node { id: String },
    Deps { id: String, dir: String, types: Vec<String>, depth: usize },
    Search { term: String, kind: Option<String>, limit: usize },
    Impact { id: String, types: Vec<String>, direction: String },
    Cycles { min: usize, file: bool },
    Hotspots { top: usize },
    Trace { a: String, b: String, max_paths: usize, types: Vec<String> },
    Subgraph { id: String, types: Vec<String> },
    List { kind: Option<String>, package: Option<String>, limit: usize },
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

pub fn execute(graph: &Graph, verb: &Verb) -> Result<Resp, String> {
    match verb {
        Verb::Node { id } => node(graph, id),
        Verb::Deps { id, dir, types, depth } => deps(graph, id, dir, types, *depth),
        Verb::Search { term, kind, limit } => search(graph, term, kind.as_deref(), *limit),
        Verb::Impact { id, types, direction } => impact(graph, id, types, direction),
        Verb::Cycles { min, file } => cycles(graph, *min, *file),
        Verb::Hotspots { top } => hotspots(graph, *top),
        Verb::Trace { a, b, max_paths, types } => trace(graph, a, b, *max_paths, types),
        Verb::Subgraph { id, types } => subgraph(graph, id, types),
        Verb::List { kind, package, limit } => list(graph, kind.as_deref(), package.as_deref(), *limit),
        Verb::Stats => stats(graph),
    }
}

fn list(graph: &Graph, kind: Option<&str>, package: Option<&str>, limit: usize) -> Result<Resp, String> {
    let mut items: Vec<Value> = Vec::new();
    for (id, n) in &graph.nodes {
        if let Some(k) = kind {
            if n.kind != k {
                continue;
            }
        }
        if let Some(p) = package {
            if n.package.as_deref() != Some(p) && id != p {
                continue;
            }
        }
        items.push(json!({"id": id, "kind": n.kind, "label": n.label, "path": n.path}));
    }
    let total = items.len();
    items.truncate(limit);
    let doc = json!({"kind": kind, "package": package, "total": total, "count": items.len(), "items": items});
    Ok(Resp {
        items: items.clone(),
        doc: Some(doc),
    })
}

fn stats(graph: &Graph) -> Result<Resp, String> {
    let mut by_kind: BTreeMap<String, usize> = BTreeMap::new();
    for n in graph.nodes.values() {
        *by_kind.entry(n.kind.clone()).or_default() += 1;
    }
    let mut by_edge: BTreeMap<String, usize> = BTreeMap::new();
    for e in &graph.edges {
        *by_edge.entry(format!("{}:{}", e.kind, e.confidence)).or_default() += 1;
    }
    let mut fan_in: BTreeMap<String, usize> = BTreeMap::new();
    let mut fan_out: BTreeMap<String, usize> = BTreeMap::new();
    for e in &graph.edges {
        if e.kind == EDGE_IMPORTS && e.from.starts_with("package:") && e.to.starts_with("package:") {
            *fan_in.entry(e.to.clone()).or_default() += 1;
            *fan_out.entry(e.from.clone()).or_default() += 1;
        }
    }
    let top = |m: BTreeMap<String, usize>| -> Vec<(String, usize)> {
        let mut v: Vec<(String, usize)> = m.into_iter().collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        v.truncate(10);
        v
    };
    let mut drift_entries = 0usize;
    let mut drift_pkgs = 0usize;
    for n in graph.nodes.values() {
        if let Some(d) = &n.drift {
            if !d.is_empty() {
                drift_pkgs += 1;
                drift_entries += d.len();
            }
        }
    }
    let hot = hotspots(graph, 10)?;
    let doc = json!({
        "repo": graph.repo,
        "formatVersion": graph.format_version,
        "nodes": graph.nodes.len(),
        "edges": graph.edges.len(),
        "byKind": by_kind,
        "byEdge": by_edge,
        "cycles": {"package": graph.cycles.package.len(), "file": graph.cycles.file.len()},
        "drift": {"packagesWithDrift": drift_pkgs, "entries": drift_entries},
        "packageFanIn": top(fan_in),
        "packageFanOut": top(fan_out),
        "hotspotsTop10": hot.items,
    });
    Ok(Resp::one(doc))
}

pub fn diff(a: &Graph, b: &Graph) -> Result<Resp, String> {
    let added_nodes: Vec<String> = b.nodes.keys().filter(|k| !a.nodes.contains_key(*k)).cloned().collect();
    let removed_nodes: Vec<String> = a.nodes.keys().filter(|k| !b.nodes.contains_key(*k)).cloned().collect();
    let mut changed_nodes: Vec<Value> = Vec::new();
    for (id, nb) in &b.nodes {
        if let Some(na) = a.nodes.get(id) {
            let va = serde_json::to_value(na).map_err(|e| e.to_string())?;
            let vb = serde_json::to_value(nb).map_err(|e| e.to_string())?;
            if va != vb {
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
    let key = |e: &Edge| (e.from.clone(), e.kind.clone(), e.to.clone());
    let ea: HashSet<_> = a.edges.iter().map(key).collect();
    let eb: HashSet<_> = b.edges.iter().map(key).collect();
    let added_edges: Vec<&Edge> = b.edges.iter().filter(|e| !ea.contains(&key(e))).collect();
    let removed_edges: Vec<&Edge> = a.edges.iter().filter(|e| !eb.contains(&key(e))).collect();
    let edge_json = |es: Vec<&Edge>| -> Vec<Value> {
        let mut v: Vec<Value> = es.iter().map(|e| serde_json::to_value(*e).unwrap()).collect();
        v.sort_by(|x, y| x.to_string().cmp(&y.to_string()));
        v
    };
    let doc = json!({
        "from": a.repo.id,
        "to": b.repo.id,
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

fn card(graph: &Graph, id: &str) -> Value {
    match graph.nodes.get(id) {
        Some(n) => json!({
            "id": id,
            "kind": n.kind,
            "label": n.label,
            "path": n.path,
            "signature": n.signature,
            "loc": n.loc,
            "package": n.package,
        }),
        None => json!({"id": id}),
    }
}

fn tier(kind: &str) -> u8 {
    match kind {
        "contains" => 2,
        "references" => 1,
        _ => 0,
    }
}

fn require(graph: &Graph, id: &str) -> Result<(), String> {
    if graph.nodes.contains_key(id) {
        Ok(())
    } else {
        Err(format!("unknown node: {id}"))
    }
}

fn node(graph: &Graph, id: &str) -> Result<Resp, String> {
    require(graph, id)?;
    let n = &graph.nodes[id];
    let mut v = serde_json::to_value(n).map_err(|e| e.to_string())?;
    v["children"] = json!(graph.contains_children(id));
    Ok(Resp::one(v))
}

fn deps(graph: &Graph, id: &str, dir: &str, types: &[String], depth: usize) -> Result<Resp, String> {
    require(graph, id)?;
    let mut seen_edges: BTreeMap<(String, String, String), (&Edge, String)> = BTreeMap::new();
    let mut nodes: HashSet<String> = HashSet::from([id.to_string()]);
    let mut frontier: Vec<(String, u8)> = vec![(id.to_string(), 0)];
    for _ in 0..depth.max(1) {
        let mut next: Vec<(String, u8)> = Vec::new();
        for (cur, _) in &frontier {
            for e in graph.edges_of(cur, dir, &types.to_vec()) {
                let other = if e.from == *cur { e.to.clone() } else { e.from.clone() };
                seen_edges.insert((e.from.clone(), e.kind.clone(), e.to.clone()), (e, other.clone()));
                if nodes.insert(other.clone()) {
                    next.push((other, tier(&e.kind)));
                }
            }
        }
        next.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
        frontier = next;
    }
    let edges: Vec<Value> = seen_edges
        .values()
        .map(|(e, other)| {
            let mut v = serde_json::to_value(*e).expect("edge serializes");
            v["id"] = json!(other);
            v["node"] = card(graph, other);
            v
        })
        .collect();
    let mut node_list: Vec<String> = nodes.into_iter().collect();
    node_list.sort();
    let doc = json!({
        "id": id,
        "direction": dir,
        "depth": depth,
        "edges": edges,
        "nodes": node_list,
    });
    Ok(Resp {
        items: edges,
        doc: Some(doc),
    })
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

fn search(graph: &Graph, term: &str, kind: Option<&str>, limit: usize) -> Result<Resp, String> {
    if term.trim().is_empty() {
        return Err("empty search term".to_string());
    }
    let t = term.to_lowercase();
    let mut hits: Vec<(i64, String, Value)> = Vec::new();
    for (id, n) in &graph.nodes {
        if let Some(k) = kind {
            if n.kind != k {
                continue;
            }
        }
        let label = n.label.clone().unwrap_or_default().to_lowercase();
        let s_id = fuzzy(&t, &id.to_lowercase());
        let s_label = fuzzy(&t, &label);
        if let Some(score) = [s_id, s_label].into_iter().flatten().max() {
            hits.push((
                -score,
                id.clone(),
                json!({"id": id, "kind": n.kind, "label": n.label, "score": score}),
            ));
        }
    }
    hits.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    hits.truncate(limit);
    let items: Vec<Value> = hits.into_iter().map(|h| h.2).collect();
    let doc = json!({"term": term, "count": items.len(), "results": items});
    Ok(Resp { doc: Some(doc), items })
}

fn impact(graph: &Graph, id: &str, types: &[String], direction: &str) -> Result<Resp, String> {
    require(graph, id)?;
    let types_v = types.to_vec();
    let mut adj: HashMap<String, Vec<String>> = HashMap::new();
    for e in &graph.edges {
        if !types_v.is_empty() && !types_v.iter().any(|t| t == &e.kind) {
            continue;
        }
        match direction {
            "out" => adj.entry(e.from.clone()).or_default().push(e.to.clone()),
            "both" => {
                adj.entry(e.from.clone()).or_default().push(e.to.clone());
                adj.entry(e.to.clone()).or_default().push(e.from.clone());
            }
            _ => adj.entry(e.to.clone()).or_default().push(e.from.clone()),
        }
    }
    for v in adj.values_mut() {
        v.sort();
        v.dedup();
    }
    let mut visited: HashSet<String> = HashSet::from([id.to_string()]);
    let mut rings: Vec<Vec<String>> = vec![vec![id.to_string()]];
    let mut frontier = vec![id.to_string()];
    while !frontier.is_empty() {
        let mut next = Vec::new();
        for cur in &frontier {
            if let Some(neighbors) = adj.get(cur) {
                for nb in neighbors {
                    if visited.insert(nb.clone()) {
                        next.push(nb.clone());
                    }
                }
            }
        }
        if !next.is_empty() {
            next.sort();
            rings.push(next.clone());
        }
        frontier = next;
    }
    let mut items = Vec::new();
    for (hop, ring) in rings.iter().enumerate() {
        for n in ring {
            let mut v = card(graph, n);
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

fn cycles(graph: &Graph, min: usize, file: bool) -> Result<Resp, String> {
    let cs = if file { &graph.cycles.file } else { &graph.cycles.package };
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

fn hotspots(graph: &Graph, top: usize) -> Result<Resp, String> {
    let mut hs: Vec<(u64, String, Value)> = Vec::new();
    for (id, n) in &graph.nodes {
        if let Some(cx) = n.complexity {
            let commits = n.churn.as_ref().map(|c| c.commits).unwrap_or(0);
            let score = cx * (1 + commits);
            hs.push((
                score,
                id.clone(),
                json!({
                    "id": id,
                    "kind": n.kind,
                    "score": score,
                    "complexity": cx,
                    "commits": commits,
                    "last_touch": n.churn.as_ref().and_then(|c| c.last_touch.clone()),
                }),
            ));
        }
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

fn trace(graph: &Graph, a: &str, b: &str, max_paths: usize, types: &[String]) -> Result<Resp, String> {
    require(graph, a)?;
    require(graph, b)?;
    let mut adj: HashMap<String, Vec<(String, String)>> = HashMap::new();
    for e in &graph.edges {
        if !types.is_empty() && !types.iter().any(|t| t == &e.kind) {
            continue;
        }
        adj.entry(e.from.clone())
            .or_default()
            .push((e.to.clone(), e.kind.clone()));
        adj.entry(e.to.clone())
            .or_default()
            .push((e.from.clone(), e.kind.clone()));
    }
    for v in adj.values_mut() {
        v.sort_by(|x, y| tier(&x.1).cmp(&tier(&y.1)).then_with(|| x.0.cmp(&y.0)));
    }
    let mut dist: HashMap<String, usize> = HashMap::from([(a.to_string(), 0)]);
    let mut preds: HashMap<String, Vec<(String, String)>> = HashMap::new();
    let mut queue = VecDeque::from([a.to_string()]);
    while let Some(cur) = queue.pop_front() {
        let d = dist[&cur];
        if let Some(neighbors) = adj.get(&cur) {
            for (nb, kind) in neighbors {
                if !dist.contains_key(nb) {
                    dist.insert(nb.clone(), d + 1);
                    preds.entry(nb.clone()).or_default().push((cur.clone(), kind.clone()));
                    queue.push_back(nb.clone());
                } else if dist[nb] == d + 1 {
                    preds.entry(nb.clone()).or_default().push((cur.clone(), kind.clone()));
                }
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

pub fn source(graph: &Graph, id: &str, sources: &std::path::Path) -> Result<Resp, String> {
    require(graph, id)?;
    let n = &graph.nodes[id];
    if !matches!(n.kind.as_str(), KIND_FILE | KIND_DOC | KIND_SYMBOL | KIND_TEST | KIND_MODULE) {
        return Ok(Resp { items: Vec::new(), doc: None });
    }
    let path = match &n.path {
        Some(p) => p.clone(),
        None => return Ok(Resp { items: Vec::new(), doc: None }),
    };
    let full = sources.join(&path);
    let text = std::fs::read_to_string(&full)
        .map_err(|e| format!("read source {}: {e} (run `carto index`, or pass --sources)", full.display()))?;
    let body = match n.span {
        Some((a, b)) => {
            let bytes = text.as_bytes();
            let lo = (a as usize).min(bytes.len());
            let hi = (b as usize).min(bytes.len()).max(lo);
            String::from_utf8_lossy(&bytes[lo..hi]).to_string()
        }
        None => text,
    };
    let v = json!({
        "id": id,
        "kind": n.kind,
        "path": path,
        "span": n.span,
        "loc": n.loc,
        "bytes": body.len(),
        "text": body,
    });
    Ok(Resp::one(v))
}

fn subgraph(graph: &Graph, id: &str, types: &[String]) -> Result<Resp, String> {
    require(graph, id)?;
    let mut adj: HashMap<String, Vec<String>> = HashMap::new();
    for e in &graph.edges {
        if !types.is_empty() && !types.iter().any(|t| t == &e.kind) {
            continue;
        }
        adj.entry(e.from.clone()).or_default().push(e.to.clone());
    }
    let mut reachable: HashSet<String> = HashSet::from([id.to_string()]);
    let mut queue = VecDeque::from([id.to_string()]);
    while let Some(cur) = queue.pop_front() {
        if let Some(neighbors) = adj.get(&cur) {
            for nb in neighbors {
                if reachable.insert(nb.clone()) {
                    queue.push_back(nb.clone());
                }
            }
        }
    }
    let parent = graph.contains_parent(id);
    let dead_weight: Vec<String> = match &parent {
        Some(p) => graph
            .contains_children(p)
            .into_iter()
            .filter(|c| *c != id && !reachable.contains(c))
            .collect(),
        None => Vec::new(),
    };
    let mut used: Vec<String> = reachable.iter().cloned().collect();
    used.sort();
    let items: Vec<Value> = used.iter().map(|u| card(graph, u)).collect();
    let doc = json!({"id": id, "used": used, "dead_weight": dead_weight});
    Ok(Resp {
        items,
        doc: Some(doc),
    })
}
