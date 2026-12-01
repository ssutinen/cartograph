use crate::model::*;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

pub fn run(graph: &Graph) -> (Value, bool) {
    let mut checks: Vec<Value> = Vec::new();

    let dangling: Vec<String> = graph
        .edges
        .iter()
        .filter(|e| !graph.nodes.contains_key(&e.from) || !graph.nodes.contains_key(&e.to))
        .map(|e| format!("{} -{}-> {}", e.from, e.kind, e.to))
        .collect();
    checks.push(check(
        "edge-endpoints-resolve",
        dangling.is_empty(),
        &dangling,
    ));

    let contains: Vec<&Edge> = graph
        .edges
        .iter()
        .filter(|e| e.kind == EDGE_CONTAINS)
        .collect();
    let mut parent: HashMap<String, String> = HashMap::new();
    let mut multi_parent: Vec<String> = Vec::new();
    for e in &contains {
        if parent.insert(e.to.clone(), e.from.clone()).is_some() {
            multi_parent.push(e.to.clone());
        }
    }
    let mut cyclic: Vec<String> = Vec::new();
    for id in graph.nodes.keys() {
        let mut seen: HashSet<String> = HashSet::new();
        let mut cur = id.clone();
        let mut ok = false;
        loop {
            if !seen.insert(cur.clone()) {
                cyclic.push(id.clone());
                break;
            }
            match parent.get(&cur) {
                Some(p) => {
                    if graph.nodes.get(p).map(|n| n.kind == KIND_REPO).unwrap_or(false) {
                        ok = true;
                        break;
                    }
                    cur = p.clone();
                }
                None => {
                    if graph.nodes.get(&cur).map(|n| n.kind == KIND_REPO).unwrap_or(false) {
                        ok = true;
                    }
                    break;
                }
            }
        }
        if !ok && !cyclic.contains(id) {
            cyclic.push(id.clone());
        }
    }
    checks.push(check(
        "contains-is-forest-rooted-at-repo",
        multi_parent.is_empty() && cyclic.is_empty(),
        &multi_parent.iter().chain(cyclic.iter()).cloned().collect::<Vec<_>>(),
    ));

    let missing_gen: Vec<String> = graph
        .nodes
        .values()
        .filter(|n| n.kind == KIND_GENERATED)
        .filter(|n| {
            !graph
                .edges
                .iter()
                .any(|e| e.from == n.id && e.kind == EDGE_GENERATED_BY)
        })
        .map(|n| n.id.clone())
        .collect();
    checks.push(check("generated-has-generated-by", missing_gen.is_empty(), &missing_gen));

    let mut bad_deps: Vec<String> = Vec::new();
    for n in graph.nodes.values() {
        if n.kind != KIND_PACKAGE {
            continue;
        }
        if let Some(deps) = &n.declared_deps {
            for d in deps {
                if let Some(pid) = d.strip_prefix("package:") {
                    if !graph.nodes.contains_key(&format!("package:{pid}")) {
                        bad_deps.push(format!("{} declares missing {d}", n.id));
                    }
                } else if !d.starts_with("external:") {
                    bad_deps.push(format!("{} declares malformed dep {d}", n.id));
                }
            }
        }
    }
    checks.push(check(
        "declared-deps-resolve-or-external",
        bad_deps.is_empty(),
        &bad_deps,
    ));

    let unexplained: Vec<String> = graph
        .edges
        .iter()
        .filter(|e| e.confidence == CONF_INFERRED && e.reason.is_none())
        .map(|e| format!("{} -{}-> {}", e.from, e.kind, e.to))
        .collect();
    checks.push(check(
        "inferred-edges-carry-reason",
        unexplained.is_empty(),
        &unexplained,
    ));

    let pkg_ids: Vec<String> = graph
        .nodes
        .values()
        .filter(|n| n.kind == KIND_PACKAGE)
        .map(|n| n.id.clone())
        .collect();
    let recomputed_pkg = tarjan_scc(&pkg_ids, &graph.adjacency(EDGE_IMPORTS, &pkg_ids));
    let file_ids: Vec<String> = graph
        .nodes
        .values()
        .filter(|n| n.kind == KIND_FILE)
        .map(|n| n.id.clone())
        .collect();
    let recomputed_file = tarjan_scc(&file_ids, &graph.adjacency(EDGE_IMPORTS, &file_ids));
    let cycles_ok = recomputed_pkg == graph.cycles.package && recomputed_file == graph.cycles.file;
    checks.push(check(
        "cycle-reports-present-and-reproducible",
        cycles_ok,
        &[],
    ));

    let ok = checks.iter().all(|c| c["ok"].as_bool().unwrap_or(false));
    let report = json!({
        "ok": ok,
        "graph": graph.repo.id,
        "nodes": graph.nodes.len(),
        "edges": graph.edges.len(),
        "checks": checks,
    });
    (report, ok)
}

fn check(name: &str, ok: bool, details: &[String]) -> Value {
    json!({
        "name": name,
        "ok": ok,
        "violations": details,
    })
}
