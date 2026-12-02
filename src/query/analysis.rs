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

pub fn suggest(db: &Connection, sources: &Path, id: &str, limit: usize, include_ambiguous: bool) -> Result<Resp, String> {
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

    let dupe_pairs = dupes(db, sources, 8, 0.5, 200, None, None)?;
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

    let cov = crate::query::simple::coverage(db, id, include_ambiguous)?;
    let cov_count = cov.doc.as_ref().and_then(|d| d.get("count")).and_then(|c| c.as_u64()).unwrap_or(0);
    if cov_count == 0 && (kind == "symbol" || kind == "test") {
        suggestions.push(json!({"kind": "no-coverage", "detail": "no tests reach this symbol (even transitively)", "severity": 50}));
    }

    let semantic: Vec<String> = ["calls", "constructs", "reads", "generates", "selects"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let imp = crate::query::traverse::impact(db, id, &semantic, "in", include_ambiguous)?;
    let impact_set: Vec<String> = imp
        .doc
        .as_ref()
        .and_then(|d| d.get("set"))
        .and_then(|s| s.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
        .unwrap_or_default();
    let symbol_level: Vec<&String> = impact_set
        .iter()
        .filter(|i| i.starts_with("symbol:") || i.starts_with("test:"))
        .collect();
    let impact_size = symbol_level.len();
    if impact_size > 30 {
        suggestions.push(json!({"kind": "wide-blast-radius", "detail": format!("{impact_size} nodes impacted"), "severity": (impact_size / 5) as u64}));
    }

    suggestions.sort_by(|a, b| {
        b["severity"].as_u64().cmp(&a["severity"].as_u64())
            .then_with(|| a["kind"].as_str().cmp(&b["kind"].as_str()))
    });
    suggestions.truncate(limit);
    let items = if suggestions.is_empty() {
        vec![json!({"kind": "ok", "detail": "no risks found", "severity": 0})]
    } else {
        suggestions.clone()
    };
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

pub fn token_set(text: &str) -> BTreeSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|t| t.len() >= 2)
        .map(|t| t.to_lowercase())
        .filter(|t| !RUST_KEYWORDS.contains(&t.as_str()))
        .collect()
}

pub fn jaccard(a: &BTreeSet<String>, b: &BTreeSet<String>) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let inter = a.intersection(b).count() as f64;
    let union = (a.len() + b.len()) as f64 - inter;
    if union <= 0.0 {
        0.0
    } else {
        inter / union
    }
}

struct Body {
    id: String,
    path: String,
    loc: u64,
    text: String,
}

fn collect_bodies(db: &Connection, sources: &Path, min_loc: u64) -> Result<Vec<Body>, String> {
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
    let mut bodies: Vec<Body> = Vec::new();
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
        bodies.push(Body {
            id,
            path,
            loc,
            text: String::from_utf8_lossy(&bytes[lo..hi]).to_string(),
        });
    }
    Ok(bodies)
}

fn in_dir(path: &str, dir: &str) -> bool {
    let d = dir.trim_end_matches('/');
    path == d || path.starts_with(&format!("{d}/"))
}

fn between_ok(a: &str, b: &str, between: Option<&[String]>) -> bool {
    match between {
        None => true,
        Some(dirs) if dirs.len() == 2 => {
            (in_dir(a, &dirs[0]) && in_dir(b, &dirs[1])) || (in_dir(b, &dirs[0]) && in_dir(a, &dirs[1]))
        }
        _ => true,
    }
}

fn aggregate_by_file(pairs: Vec<(f64, Value)>) -> Vec<(f64, Value)> {
    let mut by_file: HashMap<(String, String), (f64, u64)> = HashMap::new();
    for (sim, p) in pairs {
        let a = p["a"].as_str().unwrap_or_default().to_string();
        let b = p["b"].as_str().unwrap_or_default().to_string();
        let pa = p["pathA"].as_str().unwrap_or(&a).to_string();
        let pb = p["pathB"].as_str().unwrap_or(&b).to_string();
        let key = if pa <= pb { (pa.clone(), pb.clone()) } else { (pb.clone(), pa.clone()) };
        let e = by_file.entry(key).or_insert((0.0, 0));
        e.0 = e.0.max(sim);
        e.1 += 1;
    }
    let mut out: Vec<(f64, Value)> = by_file
        .into_iter()
        .map(|((a, b), (sim, count))| {
            (
                sim,
                json!({"a": a, "b": b, "similarity": (sim * 1000.0).round() / 1000.0, "pairs": count}),
            )
        })
        .collect();
    out.sort_by(|x, y| {
        y.0.partial_cmp(&x.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| x.1["a"].as_str().cmp(&y.1["a"].as_str()))
    });
    out
}

pub fn dupes(
    db: &Connection,
    sources: &Path,
    min_loc: u64,
    threshold: f64,
    limit: usize,
    between: Option<&[String]>,
    by: Option<&str>,
) -> Result<Resp, String> {
    let bodies = collect_bodies(db, sources, min_loc)?;
    let toks: Vec<(String, String, u64, BTreeSet<String>)> = bodies
        .iter()
        .map(|b| (b.id.clone(), b.path.clone(), b.loc, token_set(&b.text)))
        .collect();
    let mut pairs: Vec<(f64, Value)> = Vec::new();
    for i in 0..toks.len() {
        for j in i + 1..toks.len() {
            let (ida, pa, loca, ta) = &toks[i];
            let (idb, pb, locb, tb) = &toks[j];
            if ta.is_empty() || tb.is_empty() {
                continue;
            }
            if !between_ok(pa, pb, between) {
                continue;
            }
            let smaller = ta.len().min(tb.len()) as f64;
            let larger = ta.len().max(tb.len()) as f64;
            if smaller / larger < threshold {
                continue;
            }
            let sim = jaccard(ta, tb);
            if sim > 0.0 && sim >= threshold {
                pairs.push((
                    sim,
                    json!({"a": ida, "b": idb, "pathA": pa, "pathB": pb, "similarity": (sim * 1000.0).round() / 1000.0, "locA": loca, "locB": locb}),
                ));
            }
        }
    }
    pairs.sort_by(|x, y| {
        y.0.partial_cmp(&x.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| x.1["a"].as_str().cmp(&y.1["a"].as_str()))
    });
    pairs.truncate(limit * 10);
    if by == Some("file") {
        pairs = aggregate_by_file(pairs);
    }
    pairs.truncate(limit);
    let items: Vec<Value> = pairs.into_iter().map(|p| p.1).collect();
    let doc = json!({
        "minLoc": min_loc,
        "threshold": threshold,
        "scanned": toks.len(),
        "byFile": by == Some("file"),
        "count": items.len(),
        "pairs": items,
    });
    Ok(Resp {
        items: items.clone(),
        doc: Some(doc),
    })
}

fn ident_before(b: &[u8], dot: usize) -> Option<String> {
    let mut j = dot;
    while j > 0 && (b[j - 1].is_ascii_alphanumeric() || b[j - 1] == b'_' || b[j - 1] == b'#') {
        j -= 1;
    }
    if j == dot {
        return None;
    }
    Some(String::from_utf8_lossy(&b[j..dot]).to_string())
}

const PLATFORM_RECEIVERS: [&str; 4] = ["WebAssembly", "crypto", "WebSocket", "fetch"];

fn protocol_names(body: &str, abi: &std::collections::HashSet<String>) -> BTreeSet<String> {
    let b = body.as_bytes();
    let mut out = BTreeSet::new();
    let mut aliases: BTreeSet<String> = BTreeSet::new();
    let low = body.to_lowercase();
    for cap in ["const ", "let ", "var "] {
        let mut from = 0usize;
        while let Some(off) = low[from..].find(cap) {
            let start = from + off + cap.len();
            let mut j = start;
            while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_') {
                j += 1;
            }
            let name = &body[start..j];
            if let Some(eq_off) = low[j..].find('=') {
                let eq = j + eq_off;
                let init_end = low[eq..].find(';').map(|e| eq + e).unwrap_or(b.len().min(eq + 200));
                let init = &low[eq + 1..init_end];
                if init.contains(".exports") || init.contains("webassembly") || init.contains("crypto.") {
                    aliases.insert(name.to_string());
                }
            }
            from = if j > start {
                j
            } else {
                (start + body[start..].chars().next().map_or(1, |c| c.len_utf8())).min(b.len())
            };
        }
    }
    let mut i = 0usize;
    while i < b.len() {
        if b[i] == b'.' && i + 1 < b.len() && (b[i + 1].is_ascii_alphabetic() || b[i + 1] == b'_') {
            let mut j = i + 1;
            while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_') {
                j += 1;
            }
            if i == 0 || b[i - 1] != b'.' {
                let name = &body[i + 1..j];
                let recv = ident_before(b, i).unwrap_or_default();
                let recv_root = recv.trim_start_matches("this.").trim_start_matches('#');
                let platform = PLATFORM_RECEIVERS.contains(&recv_root);
                let abi_member = abi.contains(name);
                let abi_recv = matches!(recv_root, "exports" | "memory" | "importObject" | "imports" | "wasmExports" | "wasm") || aliases.contains(recv_root) || recv.starts_with('#');
                if platform || abi_member || (abi_recv && abi_member) {
                    out.insert(name.to_string());
                }
            }
            i = j;
            continue;
        }
        i += 1;
    }
    out
}

pub fn dupes_protocol(
    db: &Connection,
    sources: &Path,
    min_loc: u64,
    threshold: f64,
    limit: usize,
    between: Option<&[String]>,
    by: Option<&str>,
) -> Result<Resp, String> {
    let abi: std::collections::HashSet<String> = {
        let raw: Option<String> = db
            .query_row("SELECT value FROM meta WHERE key='abi_names'", [], |r| r.get(0))
            .optional()
            .map_err(|e| e.to_string())?;
        match raw {
            Some(t) => serde_json::from_str::<Vec<String>>(&t).map_err(|e| format!("meta abi_names: {e}"))?.into_iter().collect(),
            None => std::collections::HashSet::new(),
        }
    };
    let bodies = collect_bodies(db, sources, min_loc)?;
    let by_file = by == Some("file");
    let mut units: Vec<(String, String, BTreeSet<String>)> = Vec::new();
    if by_file {
        let mut per_file: HashMap<String, BTreeSet<String>> = HashMap::new();
        for b in &bodies {
            per_file.entry(b.path.clone()).or_default().extend(protocol_names(&b.text, &abi));
        }
        for (path, names) in per_file {
            units.push((format!("file:{path}"), path, names));
        }
    } else {
        for b in &bodies {
            units.push((b.id.clone(), b.path.clone(), protocol_names(&b.text, &abi)));
        }
    }
    let n_files = {
        let mut fs: std::collections::HashSet<&String> = std::collections::HashSet::new();
        for (_, p, _) in &units {
            fs.insert(p);
        }
        fs.len().max(1)
    };
    let mut df: HashMap<String, usize> = HashMap::new();
    {
        let mut per_file: HashMap<String, BTreeSet<String>> = HashMap::new();
        for (_, p, names) in &units {
            per_file.entry(p.clone()).or_default().extend(names.iter().cloned());
        }
        for (_, names) in &per_file {
            for name in names {
                *df.entry(name.clone()).or_insert(0) += 1;
            }
        }
    }
    let max_df = ((n_files as f64) * 0.5).ceil() as usize;
    let abi_boost = 3.0;
    let idf = |nm: &str| -> f64 {
        let base = ((n_files as f64) / (df.get(nm).copied().unwrap_or(1).max(1) as f64)).ln().max(0.0);
        if abi.contains(nm) { base * abi_boost } else { base }
    };
    let mut filtered: Vec<(String, String, BTreeSet<String>)> = Vec::new();
    for (id, path, names) in units {
        let keep: BTreeSet<String> = names
            .into_iter()
            .filter(|nm| df.get(nm).copied().unwrap_or(0) <= max_df)
            .collect();
        if !keep.is_empty() {
            filtered.push((id, path, keep));
        }
    }
    let mut pairs: Vec<(f64, Value)> = Vec::new();
    for i in 0..filtered.len() {
        for j in i + 1..filtered.len() {
            let (ida, pa, ta) = &filtered[i];
            let (idb, pb, tb) = &filtered[j];
            if !between_ok(pa, pb, between) {
                continue;
            }
            let inter_w: f64 = ta.intersection(tb).map(|x| idf(x)).sum();
            let union_w: f64 = ta.iter().chain(tb.iter()).map(|x| idf(x)).sum();
            if union_w <= 0.0 {
                continue;
            }
            let sim = inter_w / union_w;
            if sim >= threshold {
                pairs.push((
                    sim,
                    json!({"a": ida, "b": idb, "pathA": pa, "pathB": pb, "jaccard": (sim * 1000.0).round() / 1000.0, "shared": ta.intersection(tb).cloned().collect::<Vec<_>>()}),
                ));
            }
        }
    }
    pairs.sort_by(|x, y| {
        y.0.partial_cmp(&x.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| x.1["a"].as_str().cmp(&y.1["a"].as_str()))
    });
    if let Some(dirs) = between {
        if dirs.len() == 2 {
            let items: Vec<Value> = pairs.iter().take(limit).map(|p| p.1.clone()).collect();
            let doc = json!({
                "mode": "protocol",
                "between": dirs,
                "threshold": threshold,
                "scanned": filtered.len(),
                "count": items.len(),
                "pairs": items,
            });
            return Ok(Resp { items: items.clone(), doc: Some(doc) });
        }
    }
    let mut adj: HashMap<String, Vec<(String, f64)>> = HashMap::new();
    for (sim, p) in &pairs {
        let a = p["a"].as_str().unwrap_or_default().to_string();
        let b = p["b"].as_str().unwrap_or_default().to_string();
        adj.entry(a.clone()).or_default().push((b.clone(), *sim));
        adj.entry(b).or_default().push((a, *sim));
    }
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut groups: Vec<Value> = Vec::new();
    let mut all: Vec<&String> = adj.keys().collect();
    all.sort();
    for start in all {
        if seen.contains(start) {
            continue;
        }
        let mut comp: Vec<String> = Vec::new();
        let mut stack = vec![start.clone()];
        while let Some(cur) = stack.pop() {
            if seen.contains(&cur) {
                continue;
            }
            seen.insert(cur.clone());
            comp.push(cur.clone());
            if let Some(nb) = adj.get(&cur) {
                for (n, _) in nb {
                    if !seen.contains(n) {
                        stack.push(n.clone());
                    }
                }
            }
        }
        if comp.len() < 2 {
            continue;
        }
        comp.sort();
        let sims: Vec<f64> = pairs
            .iter()
            .filter(|(_, p)| {
                let a = p["a"].as_str().unwrap_or_default();
                let b = p["b"].as_str().unwrap_or_default();
                comp.iter().any(|c| c == a) && comp.iter().any(|c| c == b)
            })
            .map(|(s, _)| *s)
            .collect();
        let mean = if sims.is_empty() { 0.0 } else { sims.iter().sum::<f64>() / sims.len() as f64 };
        let paths: Vec<String> = comp
            .iter()
            .map(|c| filtered.iter().find(|(id, _, _)| id == c).map(|(_, p, _)| p.clone()).unwrap_or_default())
            .collect();
        groups.push(json!({
            "members": comp,
            "paths": paths,
            "size": comp.len(),
            "meanJaccard": (mean * 1000.0).round() / 1000.0,
        }));
    }
    groups.sort_by(|a, b| b["size"].as_u64().cmp(&a["size"].as_u64()).then_with(|| a["paths"][0].as_str().cmp(&b["paths"][0].as_str())));
    groups.truncate(limit);
    let items = groups.clone();
    let doc = json!({
        "mode": "protocol",
        "byFile": by_file,
        "threshold": threshold,
        "scanned": filtered.len(),
        "count": items.len(),
        "groups": items,
    });
    Ok(Resp { items, doc: Some(doc) })
}
