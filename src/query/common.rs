use crate::model::{Edge, KIND_FILE};
use rusqlite::{Connection, OptionalExtension};
use serde_json::{json, Value};
use std::collections::HashMap;

pub(crate) fn get_meta(db: &Connection, key: &str) -> Result<String, String> {
    db.query_row("SELECT value FROM meta WHERE key=?1", rusqlite::params![key], |r| r.get(0))
        .map_err(|e| format!("meta {key}: {e}"))
}

pub(crate) fn meta_json<T: serde::de::DeserializeOwned>(db: &Connection, key: &str) -> Result<T, String> {
    serde_json::from_str(&get_meta(db, key)?).map_err(|e| format!("meta {key}: {e}"))
}

pub(crate) fn edge_rows_opts(
    db: &Connection,
    id: &str,
    dir: &str,
    types: &[String],
    include_ambiguous: bool,
) -> Result<Vec<Edge>, String> {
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
    if !include_ambiguous {
        sql.push_str(" AND (reason IS NULL OR reason NOT LIKE '%ambiguous%')");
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

pub(crate) fn node_doc(db: &Connection, id: &str) -> Result<Option<Value>, String> {
    let r = db
        .query_row("SELECT doc FROM nodes WHERE id=?1", rusqlite::params![id], |r| r.get::<_, String>(0))
        .optional()
        .map_err(|e| e.to_string())?;
    match r {
        Some(doc) => Ok(Some(serde_json::from_str(&doc).map_err(|e| format!("node doc: {e}"))?)),
        None => Ok(None),
    }
}

pub fn require(db: &Connection, id: &str) -> Result<(), String> {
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

pub(crate) fn levenshtein(a: &str, b: &str) -> usize {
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

pub(crate) fn fuzzy(term: &str, target: &str) -> Option<i64> {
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

pub(crate) fn unknown_node(db: &Connection, id: &str) -> String {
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
            (d, f.saturating_neg(), c)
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

pub(crate) fn card_from_doc(id: &str, doc: Option<&Value>) -> Value {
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

pub(crate) fn card(db: &Connection, cache: &mut HashMap<String, Value>, id: &str) -> Result<Value, String> {
    if let Some(v) = cache.get(id) {
        return Ok(v.clone());
    }
    let v = card_from_doc(id, node_doc(db, id)?.as_ref());
    cache.insert(id.to_string(), v.clone());
    Ok(v)
}

pub(crate) fn unresolved_sites(db: &Connection, ids: &[String]) -> Result<u64, String> {
    let mut total = 0u64;
    for id in ids {
        if let Some(doc) = node_doc(db, id)? {
            if doc.get("kind").and_then(|k| k.as_str()) == Some(KIND_FILE) {
                if let Some(n) = doc.get("unresolved_sites").and_then(|v| v.as_u64()) {
                    total += n;
                }
            }
        }
    }
    Ok(total)
}

pub(crate) fn unresolved_files(db: &Connection, ids: &[String]) -> Result<Vec<(String, u64)>, String> {
    let mut out = Vec::new();
    for id in ids {
        if let Some(doc) = node_doc(db, id)? {
            if doc.get("kind").and_then(|k| k.as_str()) == Some(KIND_FILE) {
                if let Some(n) = doc.get("unresolved_sites").and_then(|v| v.as_u64()) {
                    if n > 0 {
                        out.push((id.clone(), n));
                    }
                }
            }
        }
    }
    out.sort();
    Ok(out)
}

pub(crate) fn tier(kind: &str) -> u8 {
    match kind {
        "contains" => 2,
        "references" => 1,
        _ => 0,
    }
}
