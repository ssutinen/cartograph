use super::common::*;
use super::Resp;
use crate::model::*;
use rusqlite::{Connection, OptionalExtension};
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

pub fn open_observed_opt(path: &Path) -> Option<Connection> {
    crate::trace::open_observed(path).ok()
}

fn provenance(obs: &Connection) -> Value {
    let prov: Result<Value, String> = meta_json(obs, "provenance");
    match prov {
        Ok(p) => p,
        Err(_) => json!({"sessions": [], "session_count": 0, "head": Value::Null, "merged_at": Value::Null}),
    }
}

fn scope_note(prov: &Value) -> String {
    let n = prov.get("session_count").and_then(|v| v.as_u64()).unwrap_or(0);
    format!("evidence from {n} ingested session(s); 'never executed' means never executed in these sessions")
}

pub fn observed(graph: &Connection, obs: &Connection, id: &str) -> Result<Resp, String> {
    require(graph, id)?;
    let prov = provenance(obs);
    let node = node_doc(graph, id)?;
    let kind = node
        .as_ref()
        .and_then(|v| v.get("kind").and_then(|k| k.as_str()))
        .unwrap_or("")
        .to_string();
    let stats: Option<(i64, i64, i64, i64, i64)> = obs
        .query_row(
            "SELECT hits, executed, sessions, first_seen, last_seen FROM node_stats WHERE node_id=?1",
            rusqlite::params![id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let mut edges_out: Vec<Value> = Vec::new();
    let mut edges_in: Vec<Value> = Vec::new();
    {
        let mut stmt = obs
            .prepare("SELECT from_id, to_id, hits, certain_hits, inferred_hits, sessions, first_seen, last_seen FROM edge_stats WHERE from_id=?1 OR to_id=?1 ORDER BY hits DESC, from_id, to_id")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(rusqlite::params![id], |r| {
                Ok(json!({
                    "from": r.get::<_, String>(0)?,
                    "to": r.get::<_, String>(1)?,
                    "hits": r.get::<_, i64>(2)?,
                    "certain_hits": r.get::<_, i64>(3)?,
                    "inferred_hits": r.get::<_, i64>(4)?,
                    "sessions": r.get::<_, i64>(5)?,
                    "first_seen": r.get::<_, i64>(6)?,
                    "last_seen": r.get::<_, i64>(7)?,
                }))
            })
            .map_err(|e| e.to_string())?;
        for row in rows {
            let e = row.map_err(|e| e.to_string())?;
            if e["from"] == id {
                edges_out.push(e);
            } else {
                edges_in.push(e);
            }
        }
    }
    let mut spans: Vec<Value> = Vec::new();
    {
        let mut stmt = obs
            .prepare(
                "SELECT DISTINCT s.session_id, s.span, s.test_id, s.status, s.duration_ms, s.sha
                 FROM spans s JOIN events e ON e.session_id=s.session_id AND e.span=s.span
                 WHERE e.node_id=?1 OR e.from_id=?1 OR e.to_id=?1 OR e.test_id=?1
                 ORDER BY s.session_id, s.span",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(rusqlite::params![id], |r| {
                Ok(json!({
                    "session": r.get::<_, String>(0)?,
                    "span": r.get::<_, String>(1)?,
                    "test_id": r.get::<_, Option<String>>(2)?,
                    "status": r.get::<_, Option<String>>(3)?,
                    "duration_ms": r.get::<_, Option<i64>>(4)?,
                    "sha": r.get::<_, Option<String>>(5)?,
                }))
            })
            .map_err(|e| e.to_string())?;
        for row in rows {
            spans.push(row.map_err(|e| e.to_string())?);
        }
    }
    let doc = json!({
        "id": id,
        "kind": kind,
        "executed": stats.as_ref().map(|s| s.1 == 1).unwrap_or(false),
        "hits": stats.as_ref().map(|s| s.0).unwrap_or(0),
        "sessions": stats.as_ref().map(|s| s.2).unwrap_or(0),
        "first_seen": stats.as_ref().map(|s| s.3),
        "last_seen": stats.as_ref().map(|s| s.4),
        "edges_out": edges_out,
        "edges_in": edges_in,
        "spans": spans,
        "provenance": prov,
        "scope": scope_note(&prov),
    });
    Ok(Resp::one(doc))
}

fn graph_head(graph: &Connection) -> Option<String> {
    let repo: RepoInfo = meta_json(graph, "repo").ok()?;
    repo.head
}

fn live_head(graph: &Connection, graph_path: &Path) -> Option<String> {
    let repo: RepoInfo = meta_json(graph, "repo").ok()?;
    let root = if Path::new(&repo.root).is_absolute() {
        PathBuf::from(&repo.root)
    } else {
        graph_path
            .parent()
            .and_then(|p| p.parent())
            .map(|gp| gp.join(&repo.root))
            .unwrap_or_else(|| PathBuf::from(&repo.root))
    };
    crate::trace::head_sha(&root).or(repo.head)
}

fn test_reachable_symbols(graph: &Connection) -> Result<HashSet<String>, String> {
    let mut tests: Vec<String> = Vec::new();
    {
        let mut stmt = graph
            .prepare("SELECT id FROM nodes WHERE kind=?1")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(rusqlite::params![KIND_TEST], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        for r in rows {
            tests.push(r.map_err(|e| e.to_string())?);
        }
    }
    let mut reachable: HashSet<String> = tests.iter().cloned().collect();
    let mut frontier = tests;
    while !frontier.is_empty() {
        let mut next = Vec::new();
        for cur in &frontier {
            let mut stmt = graph
                .prepare("SELECT to_id FROM edges WHERE from_id=?1 AND type IN ('calls','tests')")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(rusqlite::params![cur], |r| r.get::<_, String>(0))
                .map_err(|e| e.to_string())?;
            for r in rows {
                let to = r.map_err(|e| e.to_string())?;
                if reachable.insert(to.clone()) {
                    next.push(to);
                }
            }
        }
        frontier = next;
    }
    let mut symbols = HashSet::new();
    let mut stmt = graph
        .prepare("SELECT id FROM nodes WHERE kind=?1")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(rusqlite::params![KIND_SYMBOL], |r| r.get::<_, String>(0))
        .map_err(|e| e.to_string())?;
    for r in rows {
        let id = r.map_err(|e| e.to_string())?;
        if reachable.contains(&id) {
            symbols.insert(id);
        }
    }
    Ok(symbols)
}

pub fn drift(graph: &Connection, graph_path: &Path, obs: &Connection, all: bool) -> Result<Resp, String> {
    let prov = provenance(obs);
    let head = live_head(graph, graph_path);
    let executed: HashSet<String> = {
        let mut stmt = obs
            .prepare("SELECT node_id FROM node_stats WHERE executed=1")
            .map_err(|e| e.to_string())?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0)).map_err(|e| e.to_string())?;
        rows.filter_map(|r| r.ok()).collect()
    };
    let candidates: BTreeSet<String> = if all {
        let mut stmt = graph
            .prepare("SELECT id FROM nodes WHERE kind IN ('symbol','test')")
            .map_err(|e| e.to_string())?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0)).map_err(|e| e.to_string())?;
        rows.filter_map(|r| r.ok()).collect()
    } else {
        test_reachable_symbols(graph)?.into_iter().collect()
    };
    let possible_not_observed: Vec<String> = candidates
        .into_iter()
        .filter(|id| !executed.contains(id))
        .collect();
    let mut observed_not_provable: Vec<Value> = Vec::new();
    {
        let mut stmt = obs
            .prepare("SELECT ref, event, confidence, count, sessions FROM unresolved ORDER BY count DESC, ref")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok(json!({
                    "ref": r.get::<_, String>(0)?,
                    "event": r.get::<_, String>(1)?,
                    "confidence": r.get::<_, Option<String>>(2)?,
                    "count": r.get::<_, i64>(3)?,
                    "sessions": r.get::<_, i64>(4)?,
                    "finding": "unresolved-id",
                    "note": "references a node static analysis did not derive; see `carto trace record --check`",
                }))
            })
            .map_err(|e| e.to_string())?;
        for row in rows {
            observed_not_provable.push(row.map_err(|e| e.to_string())?);
        }
    }
    {
        let mut stmt = obs
            .prepare("SELECT from_id, to_id, hits, sessions FROM edge_stats ORDER BY hits DESC, from_id, to_id")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for row in rows {
            let (from, to, hits, sessions) = row.map_err(|e| e.to_string())?;
            let graph_edge: Option<i64> = graph
                .query_row(
                    "SELECT COUNT(*) FROM edges WHERE from_id=?1 AND to_id=?2 AND type='calls'",
                    rusqlite::params![from, to],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| e.to_string())?;
            if graph_edge.unwrap_or(0) == 0 {
                observed_not_provable.push(json!({
                    "from": from,
                    "to": to,
                    "hits": hits,
                    "sessions": sessions,
                    "finding": "edge-not-in-graph",
                    "note": "call edge observed at runtime but not derived statically (dynamic dispatch, generated wiring)",
                }));
            }
        }
    }
    let observed_edges: HashSet<(String, String)> = {
        let mut stmt = obs
            .prepare("SELECT from_id, to_id FROM edge_stats")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| e.to_string())?;
        rows.filter_map(|r| r.ok()).collect()
    };
    let mut possible_not_observed_edges: Vec<Value> = Vec::new();
    let edge_level_note = if observed_edges.is_empty() {
        "no call-level evidence in these sessions; edge-level drift not computable (ingest execute/call events, e.g. via `trace adapt llvm-cov`)"
    } else {
        "graph calls edges never observed in the ingested sessions; a certain edge here is a strong signal the static claim is wrong, an inferred edge is weak"
    };
    {
        let mut stmt = graph
            .prepare("SELECT from_id, to_id, confidence, reason FROM edges WHERE type='calls' ORDER BY from_id, to_id")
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
            let (from, to, confidence, reason) = row.map_err(|e| e.to_string())?;
            if !observed_edges.contains(&(from.clone(), to.clone())) {
                possible_not_observed_edges.push(json!({
                    "from": from,
                    "to": to,
                    "confidence": confidence,
                    "reason": reason,
                }));
            }
        }
    }
    let mut stale_evidence: Vec<Value> = Vec::new();
    {
        let mut stmt = obs
            .prepare("SELECT session_id, file, sha FROM sessions ORDER BY session_id")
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
        for row in rows {
            let (session, file, sha) = row.map_err(|e| e.to_string())?;
            let stale = match (&head, &sha) {
                (Some(h), Some(s)) => h != s,
                _ => false,
            };
            if stale {
                stale_evidence.push(json!({
                    "session": session,
                    "file": file,
                    "sha": sha,
                    "head": head,
                    "label": "stale",
                }));
            }
        }
    }
    let doc = json!({
        "scope": {
            "sessions": prov.get("session_count").cloned().unwrap_or(json!(0)),
            "session_files": prov.get("sessions").and_then(|s| s.as_array().map(|a| a.iter().filter_map(|x| x.get("file").cloned()).collect::<Vec<_>>())).unwrap_or_default(),
            "shas": prov.get("sessions").and_then(|s| s.as_array().map(|a| a.iter().filter_map(|x| x.get("sha").cloned()).collect::<Vec<_>>())).unwrap_or_default(),
            "head": head,
            "graph_head": graph_head(graph),
            "merged_at": prov.get("merged_at").cloned().unwrap_or(Value::Null),
            "label": scope_note(&prov),
        },
        "possible_not_observed": {
            "label": if all { "all symbol/test nodes never executed in the ingested sessions" } else { "test-reachable symbols never executed in the ingested sessions (use --all for every symbol)" },
            "count": possible_not_observed.len(),
            "items": possible_not_observed,
        },
        "possible_not_observed_edges": {
            "label": edge_level_note,
            "count": possible_not_observed_edges.len(),
            "items": possible_not_observed_edges,
        },
        "observed_not_provable": {
            "label": "runtime events the static graph could not derive; each is a place where reality outran the graph",
            "count": observed_not_provable.len(),
            "items": observed_not_provable,
        },
        "stale_evidence": {
            "label": "sessions whose commit sha differs from current HEAD, labeled stale rather than mixed with fresh",
            "count": stale_evidence.len(),
            "items": stale_evidence,
        },
    });
    Ok(Resp::one(doc))
}

pub fn coverage_observed(
    graph: &Connection,
    obs: Option<&Connection>,
    id: &str,
) -> Result<Resp, String> {
    require(graph, id)?;
    let Some(obs) = obs else {
        let mut resp = super::simple::coverage(graph, id, false)?;
        if let Some(doc) = resp.doc.as_mut() {
            doc["observed"] = json!(false);
            doc["fallback"] = json!("no observed.db present; static coverage only (run `carto trace merge` first)");
        }
        return Ok(resp);
    };
    let prov = provenance(obs);
    let mut test_ids: BTreeSet<String> = BTreeSet::new();
    {
        let mut stmt = obs
            .prepare(
                "SELECT DISTINCT s.test_id FROM spans s
                 JOIN events e ON e.session_id=s.session_id AND e.span=s.span
                 WHERE s.test_id IS NOT NULL AND (e.node_id=?1 OR e.from_id=?1 OR e.to_id=?1 OR e.test_id=?1)",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(rusqlite::params![id], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        for r in rows {
            let t = r.map_err(|e| e.to_string())?;
            let exists: Option<String> = graph
                .query_row("SELECT id FROM nodes WHERE id=?1", rusqlite::params![t], |r| r.get(0))
                .optional()
                .map_err(|e| e.to_string())?;
            if exists.is_some() {
                test_ids.insert(t);
            }
        }
    }
    let stats: Option<(i64, i64, i64)> = obs
        .query_row(
            "SELECT hits, executed, sessions FROM node_stats WHERE node_id=?1",
            rusqlite::params![id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let mut cache: HashMap<String, Value> = HashMap::new();
    let items: Vec<Value> = test_ids
        .iter()
        .map(|t| card(graph, &mut cache, t))
        .collect::<Result<Vec<_>, String>>()?;
    let list: Vec<String> = test_ids.into_iter().collect();
    let doc = json!({
        "id": id,
        "observed": true,
        "executed": stats.as_ref().map(|s| s.1 == 1).unwrap_or(false),
        "executed_hits": stats.as_ref().map(|s| s.0).unwrap_or(0),
        "executed_sessions": stats.as_ref().map(|s| s.2).unwrap_or(0),
        "attribution": if list.is_empty() && stats.map(|s| s.1 == 1).unwrap_or(false) {
            "session-level (execute events carry no per-test attribution)"
        } else {
            "span-level (per-test)"
        },
        "count": list.len(),
        "tests": list,
        "provenance": prov,
        "scope": scope_note(&prov),
    });
    Ok(Resp { items, doc: Some(doc) })
}
