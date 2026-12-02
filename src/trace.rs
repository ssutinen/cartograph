use crate::config::CartoConfig;
use crate::model::{check_format_version, CONF_CERTAIN, CONF_INFERRED};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};

pub const OBSERVED_FORMAT_VERSION: u32 = 1;

pub const EV_SPAN_BEGIN: &str = "span_begin";
pub const EV_SPAN_END: &str = "span_end";
pub const EV_CALL: &str = "call";
pub const EV_READ: &str = "read";
pub const EV_WRITE: &str = "write";
pub const EV_INSTANTIATE: &str = "instantiate";
pub const EV_ERROR: &str = "error";
pub const EV_EXECUTE: &str = "execute";
pub const EVENT_TYPES: [&str; 8] = [
    EV_SPAN_BEGIN,
    EV_SPAN_END,
    EV_CALL,
    EV_READ,
    EV_WRITE,
    EV_INSTANTIATE,
    EV_ERROR,
    EV_EXECUTE,
];

pub const RUNTIME_RUST_TEST: &str = "rust-test";
pub const RUNTIME_LLVM_COV: &str = "llvm-cov";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TraceEvent {
    pub t: i64,
    pub span: String,
    pub runtime: String,
    pub event: String,
    pub confidence: String,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub test_id: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub from: Option<String>,
    #[serde(default)]
    pub to: Option<String>,
    #[serde(default)]
    pub node: Option<String>,
    #[serde(default)]
    pub identity: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub count: Option<i64>,
}

pub fn validate_event(ev: &TraceEvent) -> Result<(), String> {
    if !EVENT_TYPES.contains(&ev.event.as_str()) {
        return Err(format!("unknown event type '{}'", ev.event));
    }
    match ev.confidence.as_str() {
        CONF_CERTAIN | CONF_INFERRED => {}
        other => return Err(format!("confidence must be 'certain' or 'inferred', got '{other}'")),
    }
    if ev.confidence == CONF_INFERRED && ev.reason.as_deref().map(str::trim).unwrap_or("").is_empty() {
        return Err("confidence 'inferred' requires a reason".to_string());
    }
    match ev.event.as_str() {
        EV_SPAN_END => match ev.status.as_deref() {
            Some("pass") | Some("fail") | Some("skip") => {}
            other => return Err(format!("span_end requires status pass|fail|skip, got {other:?}")),
        },
        EV_CALL => {
            if ev.from.is_none() || ev.to.is_none() {
                return Err("call requires from and to".to_string());
            }
        }
        EV_READ | EV_WRITE | EV_INSTANTIATE | EV_ERROR | EV_EXECUTE => {
            if ev.node.is_none() {
                return Err(format!("{} requires node", ev.event));
            }
        }
        _ => {}
    }
    if let Some(c) = ev.count {
        if c < 0 {
            return Err(format!("count must be >= 0, got {c}"));
        }
    }
    if ev.event == EV_ERROR && ev.message.is_none() {
        return Err("error requires message".to_string());
    }
    for (field, r) in refs_of(ev) {
        if !r.contains(':') {
            return Err(format!("{field} must be a node id ('kind:...'), got '{r}'"));
        }
    }
    Ok(())
}

pub fn refs_of(ev: &TraceEvent) -> Vec<(&'static str, &str)> {
    let mut out = Vec::new();
    if let Some(r) = &ev.test_id {
        out.push(("test_id", r.as_str()));
    }
    if let Some(r) = &ev.from {
        out.push(("from", r.as_str()));
    }
    if let Some(r) = &ev.to {
        out.push(("to", r.as_str()));
    }
    if let Some(r) = &ev.node {
        out.push(("node", r.as_str()));
    }
    out
}

fn redaction_hit(cfg: &CartoConfig, field: &str, value: &str) -> bool {
    if field == "reason" {
        return false;
    }
    if !value.contains('/') && !value.contains('?') {
        return false;
    }
    !cfg
        .trace
        .redaction_allowlist
        .iter()
        .any(|p| value.starts_with(p.as_str()))
}

pub fn trace_files(traces_dir: &Path) -> Result<Vec<PathBuf>, String> {
    if !traces_dir.exists() {
        return Ok(Vec::new());
    }
    let mut files: Vec<PathBuf> = std::fs::read_dir(traces_dir)
        .map_err(|e| format!("read {}: {e}", traces_dir.display()))?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().map(|x| x == "trace").unwrap_or(false))
        .collect();
    files.sort();
    Ok(files)
}

fn glob_match(pattern: &str, name: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let n: Vec<char> = name.chars().collect();
    fn go(p: &[char], n: &[char]) -> bool {
        if p.is_empty() {
            return n.is_empty();
        }
        match p[0] {
            '*' => (0..=n.len()).any(|i| go(&p[1..], &n[i..])),
            '?' => !n.is_empty() && go(&p[1..], &n[1..]),
            c => !n.is_empty() && n[0] == c && go(&p[1..], &n[1..]),
        }
    }
    go(&p, &n)
}

fn graph_node_ids(graph: &Path) -> Result<HashSet<String>, String> {
    if !graph.exists() {
        return Err(format!(
            "read {}: no such file (run `carto index` first)",
            graph.display()
        ));
    }
    let conn = Connection::open(graph).map_err(|e| format!("open {}: {e}", graph.display()))?;
    check_format_version(&conn)?;
    let mut stmt = conn
        .prepare("SELECT id FROM nodes")
        .map_err(|e| e.to_string())?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(0)).map_err(|e| e.to_string())?;
    let mut ids = HashSet::new();
    for r in rows {
        ids.insert(r.map_err(|e| e.to_string())?);
    }
    Ok(ids)
}

struct ParsedFile {
    events: Vec<(usize, TraceEvent)>,
    malformed: Vec<Value>,
    unresolved: Vec<Value>,
    redaction: Vec<Value>,
}

fn parse_file(path: &Path, node_ids: &HashSet<String>, cfg: &CartoConfig) -> Result<ParsedFile, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let mut out = ParsedFile {
        events: Vec::new(),
        malformed: Vec::new(),
        unresolved: Vec::new(),
        redaction: Vec::new(),
    };
    for (i, line) in text.lines().enumerate() {
        let line_no = i + 1;
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let ev: TraceEvent = match serde_json::from_str(line) {
            Ok(ev) => ev,
            Err(e) => {
                out.malformed.push(json!({"line": line_no, "error": format!("invalid json: {e}")}));
                continue;
            }
        };
        if let Err(e) = validate_event(&ev) {
            out.malformed
                .push(json!({"line": line_no, "event": ev.event, "error": e}));
            continue;
        }
        if !cfg.trace.runners.is_empty() && !cfg.trace.runners.iter().any(|r| r == &ev.runtime) {
            out.malformed.push(
                json!({"line": line_no, "event": ev.event, "error": format!("runtime '{}' is not enabled in [trace].runners", ev.runtime)}),
            );
            continue;
        }
        for (field, r) in refs_of(&ev) {
            if !node_ids.contains(r) {
                out.unresolved.push(
                    json!({"line": line_no, "event": ev.event, "field": field, "ref": r, "confidence": ev.confidence}),
                );
            }
        }
        for (field, value) in [
            ("message", ev.message.as_deref()),
            ("identity", ev.identity.as_deref()),
            ("reason", ev.reason.as_deref()),
        ] {
            if let Some(v) = value {
                if redaction_hit(cfg, field, v) {
                    out.redaction
                        .push(json!({"line": line_no, "event": ev.event, "field": field, "value": v}));
                }
            }
        }
        out.events.push((line_no, ev));
    }
    Ok(out)
}

pub fn record(graph: &Path, traces_dir: &Path, cfg: &CartoConfig) -> Result<(Value, usize), String> {
    let node_ids = graph_node_ids(graph)?;
    let files = trace_files(traces_dir)?;
    let mut file_reports = Vec::new();
    let mut t_events = 0u64;
    let mut t_certain = 0u64;
    let mut t_inferred = 0u64;
    let mut t_malformed = 0u64;
    let mut t_unresolved = 0u64;
    let mut t_redaction = 0u64;
    for f in &files {
        let name = f.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let parsed = parse_file(f, &node_ids, cfg)?;
        let mut by_event: BTreeMap<String, usize> = BTreeMap::new();
        for (_, ev) in &parsed.events {
            *by_event.entry(ev.event.clone()).or_default() += 1;
            if ev.confidence == CONF_CERTAIN {
                t_certain += 1;
            } else {
                t_inferred += 1;
            }
        }
        t_events += parsed.events.len() as u64;
        t_malformed += parsed.malformed.len() as u64;
        t_unresolved += parsed.unresolved.len() as u64;
        t_redaction += parsed.redaction.len() as u64;
        file_reports.push(json!({
            "file": name,
            "events": parsed.events.len(),
            "byEvent": by_event,
            "malformed": parsed.malformed,
            "unresolved": parsed.unresolved,
            "redaction": parsed.redaction,
        }));
    }
    let totals = json!({
        "files": files.len(),
        "events": t_events,
        "certain": t_certain,
        "inferred": t_inferred,
        "malformed": t_malformed,
        "unresolved": t_unresolved,
        "redaction": t_redaction,
    });
    let findings = t_malformed + t_unresolved + t_redaction;
    let report = json!({
        "ok": true,
        "graph": graph.to_string_lossy(),
        "traces_dir": traces_dir.to_string_lossy(),
        "files": file_reports,
        "totals": totals,
        "findings": findings,
        "note": "evidence is scoped to the ingested sessions; unresolved ids are kept, not dropped",
    });
    Ok((report, findings as usize))
}

pub fn open_observed(path: &Path) -> Result<Connection, String> {
    if !path.exists() {
        return Err(format!(
            "read {}: no such file (run `carto trace merge` first)",
            path.display()
        ));
    }
    let conn = Connection::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let raw: Option<String> = conn
        .query_row("SELECT value FROM meta WHERE key='formatVersion'", [], |r| r.get(0))
        .optional()
        .map_err(|e| format!("read formatVersion: {e}"))?;
    match raw {
        Some(v) => {
            let n: u32 = v.parse().map_err(|e| format!("formatVersion: {e}"))?;
            if n > OBSERVED_FORMAT_VERSION {
                return Err(format!(
                    "observed.db formatVersion {n} is newer than this carto supports ({OBSERVED_FORMAT_VERSION}); upgrade carto to read it"
                ));
            }
        }
        None => return Err(format!("{}: not an observed.db (missing meta.formatVersion)", path.display())),
    }
    Ok(conn)
}

fn content_hash(bytes: &[u8]) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn head_sha(root: &Path) -> Option<String> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

fn create_observed_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS sessions(
           session_id TEXT PRIMARY KEY,
           file TEXT NOT NULL,
           runtime TEXT NOT NULL,
           sha TEXT,
           content_hash TEXT NOT NULL,
           spans INTEGER NOT NULL,
           events INTEGER NOT NULL,
           recorded_at INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS events(
           session_id TEXT NOT NULL,
           seq INTEGER NOT NULL,
           t INTEGER NOT NULL,
           span TEXT NOT NULL,
           runtime TEXT NOT NULL,
           event TEXT NOT NULL,
           confidence TEXT NOT NULL,
           reason TEXT,
           test_id TEXT,
           status TEXT,
           from_id TEXT,
           to_id TEXT,
           node_id TEXT,
           identity TEXT,
           message TEXT,
           count INTEGER,
           PRIMARY KEY(session_id, seq)
         );
         CREATE INDEX IF NOT EXISTS idx_events_span ON events(session_id, span);
         CREATE INDEX IF NOT EXISTS idx_events_node ON events(node_id);
         CREATE INDEX IF NOT EXISTS idx_events_from ON events(from_id);
         CREATE INDEX IF NOT EXISTS idx_events_to ON events(to_id);
         CREATE TABLE IF NOT EXISTS spans(
           session_id TEXT NOT NULL,
           span TEXT NOT NULL,
           test_id TEXT,
           status TEXT,
           duration_ms INTEGER,
           sha TEXT,
           PRIMARY KEY(session_id, span)
         );
         CREATE TABLE IF NOT EXISTS edge_stats(
           from_id TEXT NOT NULL,
           to_id TEXT NOT NULL,
           hits INTEGER NOT NULL,
           certain_hits INTEGER NOT NULL,
           inferred_hits INTEGER NOT NULL,
           sessions INTEGER NOT NULL,
           first_seen INTEGER NOT NULL,
           last_seen INTEGER NOT NULL,
           PRIMARY KEY(from_id, to_id)
         );
         CREATE TABLE IF NOT EXISTS node_stats(
           node_id TEXT PRIMARY KEY,
           hits INTEGER NOT NULL,
           executed INTEGER NOT NULL,
           sessions INTEGER NOT NULL,
           first_seen INTEGER NOT NULL,
           last_seen INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS unresolved(
           ref TEXT NOT NULL,
           event TEXT NOT NULL,
           confidence TEXT,
           count INTEGER NOT NULL,
           sessions INTEGER NOT NULL,
           PRIMARY KEY(ref, event)
         );",
    )
    .map_err(|e| format!("create observed schema: {e}"))
}

fn recompute_aggregates(conn: &Connection, node_ids: &HashSet<String>) -> Result<(), String> {
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    tx.execute_batch("DELETE FROM spans; DELETE FROM edge_stats; DELETE FROM node_stats; DELETE FROM unresolved;")
        .map_err(|e| e.to_string())?;
    let recorded: HashMap<String, i64> = {
        let mut stmt = tx
            .prepare("SELECT session_id, recorded_at FROM sessions")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
            .map_err(|e| e.to_string())?;
        let mut m = HashMap::new();
        for r in rows {
            let (s, t) = r.map_err(|e| e.to_string())?;
            m.insert(s, t);
        }
        m
    };
    let sha_of: HashMap<String, Option<String>> = {
        let mut stmt = tx
            .prepare("SELECT session_id, sha FROM sessions")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)))
            .map_err(|e| e.to_string())?;
        let mut m = HashMap::new();
        for r in rows {
            let (s, t) = r.map_err(|e| e.to_string())?;
            m.insert(s, t);
        }
        m
    };
    {
        let mut stmt = tx
            .prepare("SELECT session_id, seq, t, span, event, confidence, reason, test_id, status, from_id, to_id, node_id, count FROM events ORDER BY session_id, seq")
            .map_err(|e| e.to_string())?;
        #[derive(Default)]
        struct EdgeAgg {
            hits: i64,
            certain: i64,
            inferred: i64,
            sessions: HashSet<String>,
            first: i64,
            last: i64,
        }
        #[derive(Default)]
        struct NodeAgg {
            hits: i64,
            sessions: HashSet<String>,
            first: i64,
            last: i64,
        }
        #[derive(Default)]
        struct SpanAgg {
            begin_t: Option<i64>,
            test_id: Option<String>,
            status: Option<String>,
            end_t: Option<i64>,
        }
        let mut edges: HashMap<(String, String), EdgeAgg> = HashMap::new();
        let mut nodes: HashMap<String, NodeAgg> = HashMap::new();
        let mut spans: HashMap<(String, String), SpanAgg> = HashMap::new();
        let mut unresolved: HashMap<(String, String), (Option<String>, i64, HashSet<String>)> = HashMap::new();
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, Option<String>>(6)?,
                    r.get::<_, Option<String>>(7)?,
                    r.get::<_, Option<String>>(8)?,
                    r.get::<_, Option<String>>(9)?,
                    r.get::<_, Option<String>>(10)?,
                    r.get::<_, Option<String>>(11)?,
                    r.get::<_, Option<i64>>(12)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for r in rows {
            let (session, _seq, t, span, event, confidence, reason, test_id, status, from, to, node, count) =
                r.map_err(|e| e.to_string())?;
            let rec = recorded.get(&session).copied().unwrap_or(0);
            let hits = count.unwrap_or(1).max(1);
            let bump_node = |nodes: &mut HashMap<String, NodeAgg>, id: &str, resolved: bool, hits: i64| {
                if resolved {
                    let a = nodes.entry(id.to_string()).or_default();
                    a.hits += hits;
                    a.sessions.insert(session.clone());
                    a.first = if a.first == 0 { rec } else { a.first.min(rec) };
                    a.last = a.last.max(rec);
                }
            };
            match event.as_str() {
                EV_SPAN_BEGIN => {
                    let s = spans.entry((session.clone(), span.clone())).or_default();
                    s.begin_t = Some(t);
                    if test_id.is_some() {
                        s.test_id = test_id.clone();
                    }
                    if let Some(tid) = &test_id {
                        let resolved = node_ids.contains(tid);
                        bump_node(&mut nodes, tid, resolved, 1);
                        if !resolved {
                            let e = unresolved
                                .entry((tid.clone(), event.clone()))
                                .or_insert_with(|| (Some(confidence.clone()), 0, HashSet::new()));
                            e.1 += 1;
                            e.2.insert(session.clone());
                        }
                    }
                }
                EV_SPAN_END => {
                    let s = spans.entry((session.clone(), span.clone())).or_default();
                    s.status = status.clone();
                    s.end_t = Some(t);
                }
                EV_CALL => {
                    if let (Some(f), Some(to)) = (&from, &to) {
                        let rf = node_ids.contains(f);
                        let rt = node_ids.contains(to);
                        bump_node(&mut nodes, f, rf, 1);
                        bump_node(&mut nodes, to, rt, 1);
                        for (r, resolved) in [(f, rf), (to, rt)] {
                            if !resolved {
                                let e = unresolved
                                    .entry((r.clone(), event.clone()))
                                    .or_insert_with(|| (Some(confidence.clone()), 0, HashSet::new()));
                                e.1 += 1;
                                e.2.insert(session.clone());
                            }
                        }
                        if rf && rt {
                            let a = edges.entry((f.clone(), to.clone())).or_default();
                            a.hits += 1;
                            if confidence == CONF_CERTAIN {
                                a.certain += 1;
                            } else {
                                a.inferred += 1;
                            }
                            a.sessions.insert(session.clone());
                            a.first = if a.first == 0 { rec } else { a.first.min(rec) };
                            a.last = a.last.max(rec);
                        }
                    }
                }
                EV_READ | EV_WRITE | EV_INSTANTIATE | EV_ERROR | EV_EXECUTE => {
                    if let Some(n) = &node {
                        let resolved = node_ids.contains(n);
                        bump_node(&mut nodes, n, resolved, hits);
                        if !resolved {
                            let e = unresolved
                                .entry((n.clone(), event.clone()))
                                .or_insert_with(|| (Some(confidence.clone()), 0, HashSet::new()));
                            e.1 += hits;
                            e.2.insert(session.clone());
                        }
                    }
                    if event == EV_ERROR {
                        if let Some(tid) = &test_id {
                            let resolved = node_ids.contains(tid);
                            bump_node(&mut nodes, tid, resolved, 1);
                        }
                    }
                }
                _ => {}
            }
            let _ = reason;
        }
        {
            let mut ins = tx
                .prepare("INSERT INTO spans(session_id, span, test_id, status, duration_ms, sha) VALUES (?1,?2,?3,?4,?5,?6)")
                .map_err(|e| e.to_string())?;
            let mut keys: Vec<&(String, String)> = spans.keys().collect();
            keys.sort();
            for k in keys {
                let s = &spans[k];
                let duration = match (s.begin_t, s.end_t) {
                    (Some(b), Some(e)) if e > b => Some(e - b),
                    _ => None,
                };
                ins.execute(params![
                    k.0,
                    k.1,
                    s.test_id,
                    s.status,
                    duration,
                    sha_of.get(&k.0).cloned().flatten()
                ])
                .map_err(|e| e.to_string())?;
            }
        }
        {
            let mut ins = tx
                .prepare("INSERT INTO edge_stats(from_id, to_id, hits, certain_hits, inferred_hits, sessions, first_seen, last_seen) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)")
                .map_err(|e| e.to_string())?;
            let mut keys: Vec<&(String, String)> = edges.keys().collect();
            keys.sort();
            for k in keys {
                let a = &edges[k];
                ins.execute(params![
                    k.0,
                    k.1,
                    a.hits,
                    a.certain,
                    a.inferred,
                    a.sessions.len() as i64,
                    a.first,
                    a.last
                ])
                .map_err(|e| e.to_string())?;
            }
        }
        {
            let mut ins = tx
                .prepare("INSERT INTO node_stats(node_id, hits, executed, sessions, first_seen, last_seen) VALUES (?1,?2,1,?3,?4,?5)")
                .map_err(|e| e.to_string())?;
            let mut keys: Vec<&String> = nodes.keys().collect();
            keys.sort();
            for k in keys {
                let a = &nodes[k];
                ins.execute(params![k, a.hits, a.sessions.len() as i64, a.first, a.last])
                    .map_err(|e| e.to_string())?;
            }
        }
        {
            let mut ins = tx
                .prepare("INSERT INTO unresolved(ref, event, confidence, count, sessions) VALUES (?1,?2,?3,?4,?5)")
                .map_err(|e| e.to_string())?;
            let mut keys: Vec<&(String, String)> = unresolved.keys().collect();
            keys.sort();
            for k in keys {
                let (conf, count, sessions) = &unresolved[k];
                ins.execute(params![k.0, k.1, conf, count, sessions.len() as i64])
                    .map_err(|e| e.to_string())?;
            }
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(())
}

pub fn merge(
    graph: &Path,
    traces_dir: &Path,
    session_glob: Option<&str>,
    out: &Path,
    root: &Path,
) -> Result<Value, String> {
    let node_ids = graph_node_ids(graph)?;
    let files = trace_files(traces_dir)?;
    let selected: Vec<PathBuf> = match session_glob {
        Some(g) => files
            .into_iter()
            .filter(|f| f.file_name().map(|n| glob_match(g, &n.to_string_lossy())).unwrap_or(false))
            .collect(),
        None => files,
    };
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?;
    }
    let mut conn = Connection::open(out).map_err(|e| format!("open {}: {e}", out.display()))?;
    create_observed_schema(&conn)?;
    let is_new = conn
        .query_row("SELECT value FROM meta WHERE key='formatVersion'", [], |r| r.get::<_, String>(0))
        .optional()
        .map_err(|e| e.to_string())?
        .is_none();
    if is_new {
        conn.execute(
            "INSERT INTO meta(key, value) VALUES ('formatVersion', ?1)",
            params![OBSERVED_FORMAT_VERSION.to_string()],
        )
        .map_err(|e| e.to_string())?;
    }
    let sha = head_sha(root);
    let mut merged = Vec::new();
    let mut skipped = Vec::new();
    let mut malformed_total = Vec::new();
    let cfg = CartoConfig::default();
    for f in &selected {
        let name = f.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let bytes = std::fs::read(f).map_err(|e| format!("read {}: {e}", f.display()))?;
        let hash = content_hash(&bytes);
        let existing: Option<String> = conn
            .query_row(
                "SELECT content_hash FROM sessions WHERE session_id=?1",
                params![name],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        if existing.as_deref() == Some(hash.as_str()) {
            skipped.push(json!({"session": name, "reason": "unchanged since last merge"}));
            continue;
        }
        let parsed = parse_file(f, &node_ids, &cfg)?;
        for m in &parsed.malformed {
            malformed_total.push(json!({"file": name, "line": m["line"], "error": m["error"]}));
        }
        let recorded_at = std::fs::metadata(f)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or_else(now_ms);
        let runtime = parsed
            .events
            .first()
            .map(|(_, e)| e.runtime.clone())
            .unwrap_or_else(|| "unknown".to_string());
        let spans = parsed
            .events
            .iter()
            .filter(|(_, e)| e.event == EV_SPAN_BEGIN)
            .count();
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM events WHERE session_id=?1", params![name])
            .map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT OR REPLACE INTO sessions(session_id, file, runtime, sha, content_hash, spans, events, recorded_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
            params![
                name,
                name,
                runtime,
                sha,
                hash,
                spans as i64,
                parsed.events.len() as i64,
                recorded_at
            ],
        )
        .map_err(|e| e.to_string())?;
        {
            let mut ins = tx
                .prepare("INSERT INTO events(session_id, seq, t, span, runtime, event, confidence, reason, test_id, status, from_id, to_id, node_id, identity, message, count) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)")
                .map_err(|e| e.to_string())?;
            for (i, (_, ev)) in parsed.events.iter().enumerate() {
                ins.execute(params![
                    name,
                    i as i64,
                    ev.t,
                    ev.span,
                    ev.runtime,
                    ev.event,
                    ev.confidence,
                    ev.reason,
                    ev.test_id,
                    ev.status,
                    ev.from,
                    ev.to,
                    ev.node,
                    ev.identity,
                    ev.message,
                    ev.count
                ])
                .map_err(|e| e.to_string())?;
            }
        }
        tx.commit().map_err(|e| e.to_string())?;
        merged.push(json!({"session": name, "events": parsed.events.len()}));
    }
    recompute_aggregates(&conn, &node_ids)?;
    let sessions: Vec<Value> = {
        let mut stmt = conn
            .prepare("SELECT session_id, file, runtime, sha, spans, events, recorded_at FROM sessions ORDER BY session_id")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok(json!({
                    "session": r.get::<_, String>(0)?,
                    "file": r.get::<_, String>(1)?,
                    "runtime": r.get::<_, String>(2)?,
                    "sha": r.get::<_, Option<String>>(3)?,
                    "spans": r.get::<_, i64>(4)?,
                    "events": r.get::<_, i64>(5)?,
                    "recorded_at": r.get::<_, i64>(6)?,
                }))
            })
            .map_err(|e| e.to_string())?;
        let mut v = Vec::new();
        for r in rows {
            v.push(r.map_err(|e| e.to_string())?);
        }
        v
    };
    let events_total: i64 = conn
        .query_row("SELECT COUNT(*) FROM events", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    let unresolved_total: i64 = conn
        .query_row("SELECT COUNT(*) FROM unresolved", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    let merged_at = now_ms();
    let provenance = json!({
        "sessions": sessions,
        "session_count": sessions.len(),
        "head": sha,
        "merged_at": merged_at,
        "graph": graph.to_string_lossy(),
    });
    conn.execute(
        "INSERT OR REPLACE INTO meta(key, value) VALUES ('provenance', ?1)",
        params![serde_json::to_string(&provenance).map_err(|e| e.to_string())?],
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        "INSERT OR REPLACE INTO meta(key, value) VALUES ('merged_at', ?1)",
        params![merged_at.to_string()],
    )
    .map_err(|e| e.to_string())?;
    Ok(json!({
        "ok": true,
        "out": out.to_string_lossy(),
        "graph": graph.to_string_lossy(),
        "head": sha,
        "merged_at": merged_at,
        "merged": merged,
        "skipped": skipped,
        "malformed": malformed_total,
        "sessions": sessions.len(),
        "events": events_total,
        "unresolved": unresolved_total,
        "note": "observed.db is disposable evidence, regenerable from traces/ + graph.db; idempotent per session id",
    }))
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn parse_cutoff(s: &str) -> Result<i64, String> {
    if let Ok(secs) = s.parse::<i64>() {
        return Ok(secs);
    }
    let parts: Vec<&str> = s.split('-').collect();
    if parts.len() == 3 {
        let y: i64 = parts[0].parse().map_err(|_| format!("bad --before date '{s}' (want YYYY-MM-DD or unix seconds)"))?;
        let m: u32 = parts[1].parse().map_err(|_| format!("bad --before date '{s}'"))?;
        let d: u32 = parts[2].parse().map_err(|_| format!("bad --before date '{s}'"))?;
        if (1..=12).contains(&m) && (1..=31).contains(&d) {
            return Ok(days_from_civil(y, m, d) * 86400);
        }
    }
    Err(format!("bad --before date '{s}' (want YYYY-MM-DD or unix seconds)"))
}

pub fn forget(traces_dir: &Path, before: &str) -> Result<Value, String> {
    let cutoff = parse_cutoff(before)?;
    let files = trace_files(traces_dir)?;
    let mut deleted = Vec::new();
    let mut kept = 0usize;
    for f in files {
        let mtime = std::fs::metadata(&f)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        if mtime <= cutoff {
            let name = f.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            std::fs::remove_file(&f).map_err(|e| format!("remove {}: {e}", f.display()))?;
            deleted.push(name);
        } else {
            kept += 1;
        }
    }
    Ok(json!({
        "ok": true,
        "traces_dir": traces_dir.to_string_lossy(),
        "before": before,
        "deleted": deleted,
        "deleted_count": deleted.len(),
        "kept": kept,
        "note": "local hygiene only; everything is regenerable from the working tree",
    }))
}

fn longest_suffix_match(name: &[&str], id: &[String]) -> usize {
    let mut l = 0usize;
    while l < name.len()
        && l < id.len()
        && name[name.len() - 1 - l] == id[id.len() - 1 - l].as_str()
    {
        l += 1;
    }
    l
}

pub fn run_cargo_test(
    graph: &Path,
    root: &Path,
    args: &[String],
    out_dir: &Path,
) -> Result<Value, String> {
    let target_dir = root.join("target").join("carto-trace");
    std::fs::create_dir_all(&target_dir).map_err(|e| format!("create {}: {e}", target_dir.display()))?;
    let mut cmd = std::process::Command::new("cargo");
    cmd.arg("test").args(args).current_dir(root).env("CARGO_TARGET_DIR", &target_dir);
    let output = cmd.output().map_err(|e| format!("spawn cargo test: {e}"))?;
    let text = String::from_utf8_lossy(&output.stdout).to_string()
        + &String::from_utf8_lossy(&output.stderr);
    let tmp = std::env::temp_dir().join(format!("carto-run-{}.txt", std::process::id()));
    std::fs::write(&tmp, &text).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    let report = adapt_cargo_test(graph, Some(&tmp), out_dir)?;
    let _ = std::fs::remove_file(&tmp);
    let trace_path = report
        .get("out")
        .and_then(|v| v.as_str())
        .map(|s| std::path::PathBuf::from(s))
        .ok_or_else(|| "adapt produced no trace file".to_string())?;
    let executed_tests = add_execute_events(graph, &trace_path)?;
    let mut report = report;
    report["runner"] = json!(RUNTIME_RUST_TEST);
    report["executed_tests"] = json!(executed_tests);
    report["target_dir"] = json!(target_dir.to_string_lossy());
    report["disk_note"] = json!("build artifacts and profiles live in target/carto-trace/ (a subdirectory of the existing target/); delete that directory to reclaim disk; no sibling target directory is created");
    report["exit_code"] = json!(output.status.code().unwrap_or(-1));
    Ok(report)
}

fn add_execute_events(graph: &Path, trace_path: &Path) -> Result<usize, String> {
    let conn = Connection::open(graph).map_err(|e| format!("open {}: {e}", graph.display()))?;
    check_format_version(&conn)?;
    let text = std::fs::read_to_string(trace_path).map_err(|e| format!("read {}: {e}", trace_path.display()))?;
    let mut test_ids: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        if let Ok(v) = serde_json::from_str::<Value>(line) {
            if v["event"] == EV_SPAN_BEGIN {
                if let Some(t) = v["test_id"].as_str() {
                    let span = v["span"].as_str().unwrap_or(t).to_string();
                    if !test_ids.iter().any(|(_, t2)| t2 == t) {
                        test_ids.push((span, t.to_string()));
                    }
                }
            }
        }
    }
    let mut extra: Vec<TraceEvent> = Vec::new();
    for (span_name, tid) in &test_ids {
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut frontier = vec![tid.clone()];
        while let Some(cur) = frontier.pop() {
            let mut stmt = conn
                .prepare("SELECT to_id FROM edges WHERE type='calls' AND from_id=?1")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(rusqlite::params![cur], |r| r.get::<_, String>(0))
                .map_err(|e| e.to_string())?;
            for row in rows {
                let to = row.map_err(|e| e.to_string())?;
                if seen.insert(to.clone()) {
                    frontier.push(to.clone());
                    if to.starts_with("symbol:") {
                        extra.push(TraceEvent {
                            t: 0,
                            span: span_name.clone(),
                            runtime: RUNTIME_RUST_TEST.to_string(),
                            event: "execute".to_string(),
                            confidence: CONF_INFERRED.to_string(),
                            reason: Some("static-calls-from-test".to_string()),
                            parent: None,
                            test_id: Some(tid.clone()),
                            status: None,
                            from: Some(tid.clone()),
                            to: None,
                            node: Some(to),
                            identity: None,
                            message: None,
                            count: None,
                        });
                    }
                }
            }
        }
    }
    if !extra.is_empty() {
        let mut out = text.clone();
        if !out.ends_with('\n') {
            out.push('\n');
        }
        for ev in &extra {
            out.push_str(&serde_json::to_string(ev).map_err(|e| e.to_string())?);
            out.push('\n');
        }
        std::fs::write(trace_path, out).map_err(|e| format!("write {}: {e}", trace_path.display()))?;
    }
    Ok(test_ids.len())
}

pub fn adapt_cargo_test(graph: &Path, input: Option<&Path>, out_dir: &Path) -> Result<Value, String> {
    if !graph.exists() {
        return Err(format!(
            "read {}: no such file (run `carto index` first)",
            graph.display()
        ));
    }
    let conn = Connection::open(graph).map_err(|e| format!("open {}: {e}", graph.display()))?;
    check_format_version(&conn)?;
    let mut stmt = conn
        .prepare("SELECT id, path, package FROM nodes WHERE kind='test'")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?)))
        .map_err(|e| e.to_string())?;
    let mut test_rows: Vec<(String, String, Option<String>)> = Vec::new();
    for r in rows {
        test_rows.push(r.map_err(|e| e.to_string())?);
    }
    let test_ids: Vec<String> = test_rows.iter().map(|(id, _, _)| id.clone()).collect();
    let mut file_tests: HashMap<String, Vec<String>> = HashMap::new();
    let mut file_pkg: HashMap<String, String> = HashMap::new();
    for (id, path, pkg) in &test_rows {
        file_tests.entry(path.clone()).or_default().push(id.clone());
        if let Some(p) = pkg {
            file_pkg.insert(path.clone(), p.clone());
        }
    }
    let text = match input {
        Some(p) => std::fs::read_to_string(p).map_err(|e| format!("read {}: {e}", p.display()))?,
        None => {
            let mut buf = String::new();
            std::io::stdin()
                .read_to_string(&mut buf)
                .map_err(|e| format!("read stdin: {e}"))?;
            buf
        }
    };
    let mut events: Vec<TraceEvent> = Vec::new();
    let mut unresolved_names: Vec<String> = Vec::new();
    let mut current_files: Option<Vec<String>> = None;
    for line in text.lines() {
        let line = line.trim_end();
        if let Some(rest) = line.trim_start().strip_prefix("Running ") {
            if let Some(open) = rest.find('(') {
                let mut rel = rest[..open].trim().to_string();
                let target = rest[open + 1..].trim_end_matches(')');
                let stem = target.rsplit('/').next().unwrap_or(target);
                let stem = stem.rsplit_once('-').map(|(s, _)| s).unwrap_or(stem).to_string();
                rel = rel.strip_prefix("unittests ").unwrap_or(&rel).to_string();
                let mut cands: Vec<String> = file_tests
                    .keys()
                    .filter(|p| p.ends_with(&format!("/{rel}")))
                    .cloned()
                    .collect();
                if cands.len() > 1 {
                    let by_stem: Vec<String> = cands
                        .iter()
                        .filter(|p| p.rsplit('/').next().unwrap_or("").trim_end_matches(".rs") == stem)
                        .cloned()
                        .collect();
                    if !by_stem.is_empty() {
                        cands = by_stem;
                    }
                }
                if cands.len() > 1 {
                    let pkg_names: Vec<String> = file_pkg
                        .values()
                        .map(|p| p.trim_start_matches("package:").replace('-', "_"))
                        .collect();
                    let hit = pkg_names
                        .iter()
                        .filter(|pn| !pn.is_empty() && target.split('/').any(|seg| seg.starts_with(pn.as_str()) || seg.replace('-', "_").starts_with(pn.as_str())))
                        .max_by_key(|pn| pn.len())
                        .cloned();
                    if let Some(pn) = hit {
                        let pkg_name = pn.replace('_', "-");
                        let by_pkg: Vec<String> = cands
                            .iter()
                            .filter(|p| file_pkg.get(*p).map(|pk| pk.trim_start_matches("package:") == pkg_name).unwrap_or(false))
                            .cloned()
                            .collect();
                        if !by_pkg.is_empty() {
                            cands = by_pkg;
                        }
                    }
                }
                current_files = Some(cands);
            }
            continue;
        }
        let rest = match line.strip_prefix("test ") {
            Some(r) => r,
            None => continue,
        };
        let (name, status) = if let Some(n) = rest.strip_suffix(" ... ok") {
            (n, "pass")
        } else if let Some(n) = rest.strip_suffix(" ... FAILED") {
            (n, "fail")
        } else if let Some(n) = rest.strip_suffix(" ... ignored") {
            (n, "skip")
        } else {
            continue;
        };
        let name = name.trim();
        let name_segs: Vec<&str> = name.split("::").collect();
        let id_segs_of = |id: &String| -> Vec<String> {
            id.strip_prefix("test:")
                .unwrap_or(id)
                .split("::")
                .map(|s| {
                    let base = s.rsplit('/').next().unwrap_or(s);
                    base.strip_suffix(".rs").unwrap_or(base).to_string()
                })
                .collect()
        };
        let in_scope: Vec<&String> = match &current_files {
            Some(files) => test_ids
                .iter()
                .filter(|id| {
                    let path = id
                        .strip_prefix("test:")
                        .unwrap_or(id)
                        .split("::")
                        .next()
                        .unwrap_or("");
                    files.iter().any(|f| f == path)
                })
                .collect(),
            None => test_ids.iter().collect(),
        };
        let matches: Vec<&String> = in_scope
            .iter()
            .filter(|id| longest_suffix_match(&name_segs, &id_segs_of(id)) == name_segs.len())
            .map(|id| *id)
            .collect();
        let test_id = if matches.len() == 1 {
            Some(matches[0].clone())
        } else {
            unresolved_names.push(name.to_string());
            None
        };
        let span = name.to_string();
        events.push(TraceEvent {
            t: 0,
            span: span.clone(),
            runtime: RUNTIME_RUST_TEST.to_string(),
            event: EV_SPAN_BEGIN.to_string(),
            confidence: CONF_CERTAIN.to_string(),
            reason: None,
            parent: None,
            test_id: test_id.clone(),
            status: None,
            from: None,
            to: None,
            node: None,
            identity: None,
            message: None,
            count: None,
        });
        events.push(TraceEvent {
            t: 0,
            span,
            runtime: RUNTIME_RUST_TEST.to_string(),
            event: EV_SPAN_END.to_string(),
            confidence: CONF_CERTAIN.to_string(),
            reason: None,
            parent: None,
            test_id,
            status: Some(status.to_string()),
            from: None,
            to: None,
            node: None,
            identity: None,
            message: None,
            count: None,
        });
    }
    if events.is_empty() {
        return Ok(json!({
            "ok": true,
            "tests": 0,
            "out": Value::Null,
            "unresolved": [],
            "note": "no `test <name> ... ok|FAILED|ignored` lines found in runner output; nothing written",
        }));
    }
    std::fs::create_dir_all(out_dir).map_err(|e| format!("create {}: {e}", out_dir.display()))?;
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let file_name = format!("cargo-test-{secs}-{}.trace", std::process::id());
    let out_path = out_dir.join(&file_name);
    let mut text_out = String::new();
    for ev in &events {
        text_out.push_str(&serde_json::to_string(ev).map_err(|e| e.to_string())?);
        text_out.push('\n');
    }
    std::fs::write(&out_path, &text_out).map_err(|e| format!("write {}: {e}", out_path.display()))?;
    let resolved = events.iter().filter(|e| e.event == EV_SPAN_BEGIN && e.test_id.is_some()).count();
    Ok(json!({
        "ok": true,
        "runner": RUNTIME_RUST_TEST,
        "out": out_path.to_string_lossy(),
        "tests": events.len() / 2,
        "resolved": resolved,
        "unresolved": unresolved_names,
        "note": "spans are certain; call edges are only emitted by instrumented boundaries, not by this adapter",
    }))
}

fn normalize_cov_path(filename: &str, root: &Path, file_paths: &HashSet<String>) -> Option<String> {
    let f = filename.replace('\\', "/");
    let rel = if f.starts_with('/') {
        let root_s = root.to_string_lossy().replace('\\', "/");
        f.strip_prefix(root_s.trim_end_matches('/'))
            .map(|s| s.trim_start_matches('/').to_string())
            .unwrap_or(f.clone())
    } else {
        f.clone()
    };
    if file_paths.contains(&rel) {
        return Some(rel);
    }
    file_paths
        .iter()
        .find(|p| f.ends_with(p.as_str()) || rel.ends_with(p.as_str()))
        .cloned()
}

fn map_function_to_symbol(name: &str, file: &str, symbol_ids: &HashSet<String>) -> Option<String> {
    let name_segs: Vec<&str> = name.split("::").filter(|s| !s.is_empty()).collect();
    if name_segs.is_empty() {
        return None;
    }
    let mut candidates: Vec<String> = Vec::new();
    for drop_crate in [false, true] {
        let segs: &[&str] = if drop_crate && name_segs.len() > 1 {
            &name_segs[1..]
        } else {
            &name_segs[..]
        };
        for k in (1..=segs.len()).rev() {
            let qual = segs[segs.len() - k..].join("::");
            candidates.push(format!("symbol:{file}::{qual}"));
        }
    }
    candidates
        .into_iter()
        .find(|id| symbol_ids.contains(id))
}

pub fn adapt_llvm_cov(
    graph: &Path,
    input: &Path,
    out_dir: &Path,
    root: &Path,
) -> Result<Value, String> {
    if !graph.exists() {
        return Err(format!(
            "read {}: no such file (run `carto index` first)",
            graph.display()
        ));
    }
    let conn = Connection::open(graph).map_err(|e| format!("open {}: {e}", graph.display()))?;
    check_format_version(&conn)?;
    let mut symbol_ids = HashSet::new();
    let mut file_paths = HashSet::new();
    {
        let mut stmt = conn
            .prepare("SELECT id, kind, path FROM nodes")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?)))
            .map_err(|e| e.to_string())?;
        for r in rows {
            let (id, kind, path) = r.map_err(|e| e.to_string())?;
            if kind == "symbol" {
                symbol_ids.insert(id);
            } else if kind == "file" {
                if let Some(p) = path {
                    file_paths.insert(p);
                }
            }
        }
    }
    let text = std::fs::read_to_string(input).map_err(|e| format!("read {}: {e}", input.display()))?;
    let cov: Value = serde_json::from_str(&text).map_err(|e| format!("parse {}: {e}", input.display()))?;
    let functions = cov
        .get("data")
        .and_then(|d| d.as_array())
        .and_then(|d| d.first())
        .and_then(|d| d.get("functions"))
        .and_then(|f| f.as_array())
        .ok_or_else(|| format!("{}: not an llvm-cov JSON export (missing data[0].functions)", input.display()))?;
    let mut events: Vec<TraceEvent> = Vec::new();
    let mut resolved: Vec<String> = Vec::new();
    let mut unresolved: Vec<String> = Vec::new();
    let span = "llvm-cov-run".to_string();
    let mk = |t: i64, event: &str, node: Option<String>, count: Option<i64>| TraceEvent {
        t,
        span: span.clone(),
        runtime: RUNTIME_LLVM_COV.to_string(),
        event: event.to_string(),
        confidence: CONF_CERTAIN.to_string(),
        reason: None,
        parent: None,
        test_id: None,
        status: None,
        from: None,
        to: None,
        node,
        identity: None,
        message: None,
        count,
    };
    events.push(mk(0, EV_SPAN_BEGIN, None, None));
    let mut covered = 0usize;
    for f in functions {
        let name = f.get("name").and_then(|n| n.as_str()).unwrap_or("");
        let count = f.get("count").and_then(|c| c.as_i64()).unwrap_or(0);
        if count <= 0 {
            continue;
        }
        let filename = f
            .get("filenames")
            .and_then(|x| x.as_array())
            .and_then(|a| a.first())
            .and_then(|x| x.as_str())
            .unwrap_or("");
        let Some(file) = normalize_cov_path(filename, root, &file_paths) else {
            unresolved.push(format!("{name} (unknown file {filename})"));
            continue;
        };
        covered += 1;
        match map_function_to_symbol(name, &file, &symbol_ids) {
            Some(id) => {
                resolved.push(id.clone());
                events.push(mk(0, EV_EXECUTE, Some(id), Some(count)));
            }
            None => {
                let segs: Vec<&str> = name.split("::").filter(|s| !s.is_empty()).collect();
                let qual = segs.last().copied().unwrap_or(name);
                let best_effort = format!("symbol:{file}::{qual}");
                unresolved.push(format!("{name} -> {best_effort}"));
                events.push(mk(0, EV_EXECUTE, Some(best_effort), Some(count)));
            }
        }
    }
    events.push(mk(0, EV_SPAN_END, None, None));
    let end = events.last_mut().unwrap();
    end.status = Some("pass".to_string());
    std::fs::create_dir_all(out_dir).map_err(|e| format!("create {}: {e}", out_dir.display()))?;
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let file_name = format!("llvm-cov-{secs}-{}.trace", std::process::id());
    let out_path = out_dir.join(&file_name);
    let mut text_out = String::new();
    for ev in &events {
        text_out.push_str(&serde_json::to_string(ev).map_err(|e| e.to_string())?);
        text_out.push('\n');
    }
    std::fs::write(&out_path, &text_out).map_err(|e| format!("write {}: {e}", out_path.display()))?;
    Ok(json!({
        "ok": true,
        "runner": RUNTIME_LLVM_COV,
        "out": out_path.to_string_lossy(),
        "functions_covered": covered,
        "resolved": resolved.len(),
        "resolved_ids": resolved,
        "unresolved": unresolved,
        "note": "execute events are certain (LLVM instrumentation); unresolved functions are kept as best-effort ids and surfaced by `record --check` / `drift`",
    }))
}

pub const RUNTIME_GO_TEST: &str = "go-test";

fn go_module_map(root: &Path) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    fn walk(dir: &Path, root: &Path, out: &mut Vec<(String, String)>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        let root_s = root.to_string_lossy().replace('\\', "/");
        for e in entries.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            if p.is_dir() {
                if name.starts_with('.') || name == "target" || name == "node_modules" {
                    continue;
                }
                walk(&p, root, out);
            } else if name == "go.mod" {
                if let Ok(text) = std::fs::read_to_string(&p) {
                    for line in text.lines() {
                        if let Some(m) = line.trim().strip_prefix("module ") {
                            let m = m.trim().trim_matches('"').to_string();
                            let d = p.parent().map(|d| d.to_string_lossy().replace('\\', "/")).unwrap_or_default();
                            let d = d.strip_prefix(root_s.trim_end_matches('/')).map(|s| s.trim_start_matches('/').to_string()).unwrap_or(d);
                            out.push((m, d));
                            break;
                        }
                    }
                }
            }
        }
    }
    walk(root, root, &mut out);
    out.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
    out
}

fn go_package_to_dir(pkg: &str, modules: &[(String, String)]) -> Option<String> {
    for (m, d) in modules {
        if pkg == m.as_str() {
            return Some(if d.is_empty() { ".".to_string() } else { d.clone() });
        }
        if let Some(rest) = pkg.strip_prefix(&format!("{m}/")) {
            return Some(if d.is_empty() { rest.to_string() } else { format!("{d}/{rest}") });
        }
    }
    None
}

fn map_go_test_to_id(pkg: &str, test: &str, test_ids: &[String], modules: &[(String, String)]) -> Option<String> {
    let base = test.split('/').next().unwrap_or(test);
    let dir = go_package_to_dir(pkg, modules);
    let mut matches: Vec<&String> = test_ids
        .iter()
        .filter(|id| {
            let rest = id.strip_prefix("test:").unwrap_or(id);
            let (file, qual) = match rest.split_once("::") {
                Some((f, q)) => (f, q),
                None => return false,
            };
            let dir_ok = match &dir {
                Some(d) => d == "." || file == *d || file.starts_with(&format!("{d}/")),
                None => true,
            };
            dir_ok && (qual == base || qual.split('/').next() == Some(base))
        })
        .collect();
    if matches.len() == 1 {
        return Some(matches.remove(0).clone());
    }
    if matches.is_empty() && dir.is_some() {
        let mut global: Vec<&String> = test_ids
            .iter()
            .filter(|id| id.strip_prefix("test:").and_then(|r| r.split_once("::")).map(|(_, q)| q == base || q.split('/').next() == Some(base)).unwrap_or(false))
            .collect();
        if global.len() == 1 {
            return Some(global.remove(0).clone());
        }
    }
    None
}

pub fn adapt_go_test(graph: &Path, input: &Path, out_dir: &Path, root: &Path) -> Result<Value, String> {
    if !graph.exists() {
        return Err(format!(
            "read {}: no such file (run `carto index` first)",
            graph.display()
        ));
    }
    let conn = Connection::open(graph).map_err(|e| format!("open {}: {e}", graph.display()))?;
    check_format_version(&conn)?;
    let mut stmt = conn
        .prepare("SELECT id FROM nodes WHERE kind='test'")
        .map_err(|e| e.to_string())?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(0)).map_err(|e| e.to_string())?;
    let test_ids: Vec<String> = rows.filter_map(|r| r.ok()).collect();
    let modules = go_module_map(root);
    let text = std::fs::read_to_string(input).map_err(|e| format!("read {}: {e}", input.display()))?;
    struct SpanRec {
        pkg: String,
        test: String,
        end_ms: Option<i64>,
        status: Option<String>,
    }
    let mut spans: Vec<SpanRec> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        let action = v.get("Action").and_then(|a| a.as_str()).unwrap_or("");
        let pkg = v.get("Package").and_then(|p| p.as_str()).unwrap_or("").to_string();
        let test = v.get("Test").and_then(|t| t.as_str()).unwrap_or("").to_string();
        if test.is_empty() {
            continue;
        }
        match action {
            "run" | "pause" | "cont" => {
                if action == "run" && !spans.iter().any(|s| s.pkg == pkg && s.test == test) {
                    spans.push(SpanRec { pkg, test, end_ms: None, status: None });
                }
            }
            "pass" | "fail" | "skip" => {
                let elapsed_ms = v.get("Elapsed").and_then(|e| e.as_f64()).map(|e| (e * 1000.0).round() as i64);
                if let Some(s) = spans.iter_mut().find(|s| s.pkg == pkg && s.test == test) {
                    s.end_ms = elapsed_ms;
                    s.status = Some(match action { "pass" => "pass", "fail" => "fail", _ => "skip" }.to_string());
                } else {
                    spans.push(SpanRec { pkg, test, end_ms: elapsed_ms, status: Some(match action { "pass" => "pass", "fail" => "fail", _ => "skip" }.to_string()) });
                }
            }
            _ => {}
        }
    }
    if spans.is_empty() {
        return Ok(json!({
            "ok": true,
            "runner": RUNTIME_GO_TEST,
            "tests": 0,
            "out": Value::Null,
            "unresolved": [],
            "note": "no test events (Action run/pass/fail/skip with Test) found in `go test -json` output; nothing written",
        }));
    }
    let mut events: Vec<TraceEvent> = Vec::new();
    let mut resolved = 0usize;
    let mut unresolved: Vec<String> = Vec::new();
    for s in &spans {
        let test_id = map_go_test_to_id(&s.pkg, &s.test, &test_ids, &modules);
        if test_id.is_none() {
            unresolved.push(format!("{}::{} ({})", s.pkg, s.test, go_package_to_dir(&s.pkg, &modules).unwrap_or_else(|| "?".to_string())));
        } else {
            resolved += 1;
        }
        let span = format!("{}::{}", s.pkg, s.test);
        let mk = |t: i64, event: &str, status: Option<&str>| TraceEvent {
            t,
            span: span.clone(),
            runtime: RUNTIME_GO_TEST.to_string(),
            event: event.to_string(),
            confidence: CONF_CERTAIN.to_string(),
            reason: None,
            parent: None,
            test_id: test_id.clone(),
            status: status.map(|s| s.to_string()),
            from: None,
            to: None,
            node: None,
            identity: None,
            message: None,
            count: None,
        };
        events.push(mk(0, EV_SPAN_BEGIN, None));
        events.push(mk(s.end_ms.unwrap_or(0), EV_SPAN_END, s.status.as_deref()));
    }
    std::fs::create_dir_all(out_dir).map_err(|e| format!("create {}: {e}", out_dir.display()))?;
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let file_name = format!("go-test-{secs}-{}.trace", std::process::id());
    let out_path = out_dir.join(&file_name);
    let mut text_out = String::new();
    for ev in &events {
        text_out.push_str(&serde_json::to_string(ev).map_err(|e| e.to_string())?);
        text_out.push('\n');
    }
    std::fs::write(&out_path, &text_out).map_err(|e| format!("write {}: {e}", out_path.display()))?;
    Ok(json!({
        "ok": true,
        "runner": RUNTIME_GO_TEST,
        "out": out_path.to_string_lossy(),
        "tests": spans.len(),
        "resolved": resolved,
        "unresolved": unresolved,
        "note": "spans are certain; host-boundary (wazero) call edges need runtime hooks and are not emitted by this adapter",
    }))
}
