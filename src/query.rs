use crate::model::*;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

pub enum Verb {
    Node { id: String },
    Deps { id: String, dir: String, types: Vec<String>, depth: usize },
    Search { term: String, kind: Option<String>, limit: usize },
    Impact { id: String, types: Vec<String>, direction: String },
    Cycles { min: usize, file: bool },
    Hotspots { top: usize },
    Trace { a: String, b: String, max_paths: usize },
    Subgraph { id: String },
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
        Verb::Trace { a, b, max_paths } => trace(graph, a, b, *max_paths),
        Verb::Subgraph { id } => subgraph(graph, id),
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
    let mut seen_edges: BTreeMap<(String, String, String), &Edge> = BTreeMap::new();
    let mut nodes: HashSet<String> = HashSet::from([id.to_string()]);
    let mut frontier = vec![id.to_string()];
    for _ in 0..depth.max(1) {
        let mut next = Vec::new();
        for cur in &frontier {
            for e in graph.edges_of(cur, dir, &types.to_vec()) {
                seen_edges.insert((e.from.clone(), e.kind.clone(), e.to.clone()), e);
                let other = if e.from == *cur { e.to.clone() } else { e.from.clone() };
                if nodes.insert(other.clone()) {
                    next.push(other);
                }
            }
        }
        frontier = next;
    }
    let edges: Vec<Value> = seen_edges
        .values()
        .map(|e| serde_json::to_value(*e).expect("edge serializes"))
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
            let kind = graph.nodes.get(n).map(|x| x.kind.clone()).unwrap_or_default();
            items.push(json!({"id": n, "kind": kind, "hop": hop}));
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

fn trace(graph: &Graph, a: &str, b: &str, max_paths: usize) -> Result<Resp, String> {
    require(graph, a)?;
    require(graph, b)?;
    let mut adj: HashMap<String, Vec<(String, String)>> = HashMap::new();
    for e in &graph.edges {
        adj.entry(e.from.clone())
            .or_default()
            .push((e.to.clone(), e.kind.clone()));
        adj.entry(e.to.clone())
            .or_default()
            .push((e.from.clone(), e.kind.clone()));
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

fn subgraph(graph: &Graph, id: &str) -> Result<Resp, String> {
    require(graph, id)?;
    let mut adj: HashMap<String, Vec<String>> = HashMap::new();
    for e in &graph.edges {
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
    let items: Vec<Value> = used
        .iter()
        .map(|u| {
            let kind = graph.nodes.get(u).map(|n| n.kind.clone()).unwrap_or_default();
            json!({"id": u, "kind": kind})
        })
        .collect();
    let doc = json!({"id": id, "used": used, "dead_weight": dead_weight});
    Ok(Resp {
        items,
        doc: Some(doc),
    })
}
