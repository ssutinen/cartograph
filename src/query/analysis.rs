use super::common::{get_meta, node_doc};
use super::Resp;
use rusqlite::{Connection, OptionalExtension};
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap};
use std::path::Path;

const RUST_KEYWORDS: [&str; 25] = [
    "as", "break", "const", "continue", "crate", "else", "enum", "fn", "for", "if", "impl", "in",
    "let", "loop", "match", "mod", "mut", "pub", "ref", "return", "self", "struct", "use", "where",
    "while",
];

pub(crate) fn smells(
    db: &Connection,
    min_complexity: u64,
    min_loc: u64,
    top: usize,
) -> Result<Resp, String> {
    let mut stmt = db
        .prepare("SELECT id, kind, label, path, package, complexity, churn, doc FROM nodes WHERE kind IN ('symbol','test','file','module')")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, Option<i64>>(5)?,
                r.get::<_, Option<String>>(6)?,
                r.get::<_, String>(7)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    let mut found: Vec<(u64, String, Value)> = Vec::new();
    for row in rows {
        let (id, kind, label, path, package, complexity, churn, doc) = row.map_err(|e| e.to_string())?;
        let doc_v: Value = serde_json::from_str(&doc).map_err(|e| format!("node doc: {e}"))?;
        let loc = doc_v.get("loc").and_then(|l| l.as_u64()).unwrap_or(0);
        let cx = complexity.unwrap_or(0) as u64;
        let commits = churn
            .and_then(|c| serde_json::from_str::<Value>(&c).ok())
            .map(|cv| cv.get("commits").and_then(|x| x.as_u64()).unwrap_or(0))
            .unwrap_or(0);
        let smell = if kind == "file" || kind == "module" {
            if cx >= 100 || loc >= 600 {
                Some("god-file")
            } else {
                None
            }
        } else if cx >= min_complexity || loc >= min_loc {
            Some("long-method")
        } else {
            None
        };
        if let Some(s) = smell {
            let severity = cx + loc / 10 + commits * 10;
            found.push((
                severity,
                id.clone(),
                json!({
                    "id": id,
                    "kind": kind,
                    "label": label,
                    "path": path,
                    "package": package,
                    "smell": s,
                    "complexity": cx,
                    "loc": loc,
                    "commits": commits,
                }),
            ));
        }
    }
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    found.truncate(top);
    let items: Vec<Value> = found.into_iter().map(|f| f.2).collect();
    let doc = json!({
        "minComplexity": min_complexity,
        "minLoc": min_loc,
        "count": items.len(),
        "smells": items,
    });
    Ok(Resp {
        items: items.clone(),
        doc: Some(doc),
    })
}

pub(crate) fn coupling(db: &Connection, top: usize) -> Result<Resp, String> {
    let mut stmt = db
        .prepare("SELECT from_id, to_id FROM edges WHERE type='imports'")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(|e| e.to_string())?;
    let mut afferent: HashMap<String, usize> = HashMap::new();
    let mut efferent: HashMap<String, usize> = HashMap::new();
    for row in rows {
        let (from, to) = row.map_err(|e| e.to_string())?;
        *efferent.entry(from).or_insert(0) += 1;
        *afferent.entry(to).or_insert(0) += 1;
    }
    let mut ids: BTreeSet<String> = BTreeSet::new();
    ids.extend(afferent.keys().cloned());
    ids.extend(efferent.keys().cloned());
    let mut items: Vec<(usize, Value)> = Vec::new();
    for id in ids {
        let ca = *afferent.get(&id).unwrap_or(&0);
        let ce = *efferent.get(&id).unwrap_or(&0);
        let instability = if ca + ce == 0 {
            0.0
        } else {
            ce as f64 / (ca + ce) as f64
        };
        let kind = id.split(':').next().unwrap_or("");
        items.push((
            ca + ce,
            json!({
                "id": id,
                "level": kind,
                "fanIn": ca,
                "fanOut": ce,
                "instability": (instability * 1000.0).round() / 1000.0,
            }),
        ));
    }
    items.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1["id"].as_str().cmp(&b.1["id"].as_str())));
    items.truncate(top);
    let out: Vec<Value> = items.into_iter().map(|i| i.1).collect();
    let doc = json!({"top": top, "count": out.len(), "coupling": out});
    Ok(Resp {
        items: out.clone(),
        doc: Some(doc),
    })
}

pub(crate) fn cochange(db: &Connection, min: u64, top: usize) -> Result<Resp, String> {
    let raw: Option<String> = db
        .query_row("SELECT value FROM meta WHERE key='cochange'", [], |r| r.get(0))
        .optional()
        .map_err(|e| e.to_string())?;
    let mut pairs: Vec<(u64, Value)> = Vec::new();
    if let Some(raw) = raw {
        let arr: Vec<Value> =
            serde_json::from_str(&raw).map_err(|e| format!("meta cochange: {e}"))?;
        for p in arr {
            let a = p.get("a").and_then(|x| x.as_str()).unwrap_or_default().to_string();
            let b = p.get("b").and_then(|x| x.as_str()).unwrap_or_default().to_string();
            let c = p.get("commits").and_then(|x| x.as_u64()).unwrap_or(0);
            if c >= min {
                pairs.push((c, json!({"a": a, "b": b, "commits": c})));
            }
        }
    }
    pairs.sort_by(|x, y| y.0.cmp(&x.0).then_with(|| x.1["a"].as_str().cmp(&y.1["a"].as_str())));
    pairs.truncate(top);
    let items: Vec<Value> = pairs.into_iter().map(|p| p.1).collect();
    let doc = json!({"min": min, "count": items.len(), "pairs": items});
    Ok(Resp {
        items: items.clone(),
        doc: Some(doc),
    })
}

pub fn suggest(db: &Connection, sources: &Path, id: &str, limit: usize) -> Result<Resp, String> {
    super::common::require(db, id)?;
    let mut suggestions: Vec<Value> = Vec::new();

    let doc_v = node_doc(db, id)?.expect("node exists");
    let kind = doc_v.get("kind").and_then(|k| k.as_str()).unwrap_or_default().to_string();
    let loc = doc_v.get("loc").and_then(|l| l.as_u64()).unwrap_or(0);
    let cx = doc_v.get("complexity").and_then(|c| c.as_u64()).unwrap_or(0);
    let path = doc_v.get("path").and_then(|p| p.as_str()).unwrap_or_default().to_string();
    if (kind == "symbol" || kind == "test") && (cx >= 20 || loc >= 120) {
        suggestions.push(json!({"kind": "long-method", "detail": format!("cx={cx} loc={loc}"), "severity": cx + loc / 10}));
    }
    if (kind == "file" || kind == "module") && (cx >= 100 || loc >= 600) {
        suggestions.push(json!({"kind": "god-file", "detail": format!("cx={cx} loc={loc}"), "severity": cx + loc / 10}));
    }

    let dupe_pairs = dupes(db, sources, 8, 0.5, 200)?;
    let mut dupe_hits: Vec<Value> = Vec::new();
    for p in dupe_pairs.items {
        let a = p["a"].as_str().unwrap_or_default();
        let b = p["b"].as_str().unwrap_or_default();
        if a == id || b == id {
            let other = if a == id { b } else { a };
            let sim = p["similarity"].as_f64().unwrap_or(0.0);
            suggestions.push(json!({"kind": "duplicate", "with": other, "similarity": sim, "severity": (sim * 100.0) as u64}));
            dupe_hits.push(json!({"with": other, "similarity": sim}));
        }
    }

    if let Ok(raw) = get_meta(db, "cochange") {
        if let Ok(arr) = serde_json::from_str::<Vec<Value>>(&raw) {
            let mut partners: Vec<Value> = Vec::new();
            for p in arr {
                let a = p.get("a").and_then(|x| x.as_str()).unwrap_or_default();
                let b = p.get("b").and_then(|x| x.as_str()).unwrap_or_default();
                let c = p.get("commits").and_then(|x| x.as_u64()).unwrap_or(0);
                if (a == path || b == path) && c >= 2 {
                    let other = if a == path { b } else { a };
                    partners.push(json!({"with": other, "commits": c}));
                }
            }
            partners.sort_by(|x, y| y["commits"].as_u64().cmp(&x["commits"].as_u64()));
            for p in partners.iter().take(5) {
                suggestions.push(json!({"kind": "cochange", "with": p["with"], "commits": p["commits"], "severity": p["commits"].as_u64().unwrap_or(0) * 5}));
            }
        }
    }

    let cov = crate::query::simple::coverage(db, id)?;
    let cov_count = cov.doc.as_ref().and_then(|d| d.get("count")).and_then(|c| c.as_u64()).unwrap_or(0);
    if cov_count == 0 && (kind == "symbol" || kind == "test") {
        suggestions.push(json!({"kind": "no-coverage", "detail": "no tests reach this symbol (even transitively)", "severity": 50}));
    }

    let imp = crate::query::traverse::impact(db, id, &[], "both")?;
    let impact_size = imp.doc.as_ref().and_then(|d| d.get("set")).and_then(|s| s.as_array()).map(|a| a.len()).unwrap_or(0);
    if impact_size > 30 {
        suggestions.push(json!({"kind": "wide-blast-radius", "detail": format!("{impact_size} nodes impacted"), "severity": (impact_size / 5) as u64}));
    }

    suggestions.sort_by(|a, b| {
        b["severity"].as_u64().cmp(&a["severity"].as_u64())
            .then_with(|| a["kind"].as_str().cmp(&b["kind"].as_str()))
    });
    suggestions.truncate(limit);
    let items = suggestions.clone();
    let doc = json!({
        "id": id,
        "kind": kind,
        "complexity": cx,
        "loc": loc,
        "coverageTests": cov_count,
        "impactSet": impact_size,
        "count": items.len(),
        "suggestions": items,
    });
    Ok(Resp { items, doc: Some(doc) })
}

fn token_set(text: &str) -> BTreeSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|t| t.len() >= 2)
        .map(|t| t.to_lowercase())
        .filter(|t| !RUST_KEYWORDS.contains(&t.as_str()))
        .collect()
}

pub fn dupes(
    db: &Connection,
    sources: &Path,
    min_loc: u64,
    threshold: f64,
    limit: usize,
) -> Result<Resp, String> {
    let mut stmt = db
        .prepare("SELECT id, path, doc FROM nodes WHERE kind IN ('symbol','test')")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    let mut bodies: Vec<(String, u64, BTreeSet<String>)> = Vec::new();
    for row in rows {
        let (id, path, doc) = row.map_err(|e| e.to_string())?;
        let doc_v: Value = serde_json::from_str(&doc).map_err(|e| format!("node doc: {e}"))?;
        let loc = doc_v.get("loc").and_then(|l| l.as_u64()).unwrap_or(0);
        if loc < min_loc {
            continue;
        }
        let span = match doc_v.get("span").and_then(|s| s.as_array()) {
            Some(a) if a.len() == 2 => (
                a[0].as_u64().unwrap_or(0) as usize,
                a[1].as_u64().unwrap_or(0) as usize,
            ),
            _ => continue,
        };
        let path = match path {
            Some(p) => p,
            None => continue,
        };
        let text = match std::fs::read_to_string(sources.join(&path)) {
            Ok(t) => t,
            Err(_) => continue,
        };
        let bytes = text.as_bytes();
        let lo = span.0.min(bytes.len());
        let hi = span.1.min(bytes.len()).max(lo);
        let body = String::from_utf8_lossy(&bytes[lo..hi]);
        bodies.push((id, loc, token_set(&body)));
    }
    let mut pairs: Vec<(f64, Value)> = Vec::new();
    for i in 0..bodies.len() {
        for j in i + 1..bodies.len() {
            let (ida, loca, ta) = &bodies[i];
            let (idb, locb, tb) = &bodies[j];
            if ta.is_empty() || tb.is_empty() {
                continue;
            }
            let smaller = ta.len().min(tb.len()) as f64;
            let larger = ta.len().max(tb.len()) as f64;
            if smaller / larger < threshold {
                continue;
            }
            let inter = ta.intersection(tb).count() as f64;
            let union = (ta.len() + tb.len()) as f64 - inter;
            if union <= 0.0 {
                continue;
            }
            let sim = inter / union;
            if sim >= threshold {
                pairs.push((
                    sim,
                    json!({"a": ida, "b": idb, "similarity": (sim * 1000.0).round() / 1000.0, "locA": loca, "locB": locb}),
                ));
            }
        }
    }
    pairs.sort_by(|x, y| {
        y.0.partial_cmp(&x.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| x.1["a"].as_str().cmp(&y.1["a"].as_str()))
    });
    pairs.truncate(limit);
    let items: Vec<Value> = pairs.into_iter().map(|p| p.1).collect();
    let doc = json!({
        "minLoc": min_loc,
        "threshold": threshold,
        "scanned": bodies.len(),
        "count": items.len(),
        "pairs": items,
    });
    Ok(Resp {
        items: items.clone(),
        doc: Some(doc),
    })
}
