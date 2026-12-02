use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

pub const FORMAT_VERSION: u32 = 2;

pub fn check_format_version(conn: &rusqlite::Connection) -> Result<u32, String> {
    let raw: String = conn
        .query_row("SELECT value FROM meta WHERE key='formatVersion'", [], |r| r.get(0))
        .map_err(|e| format!("read formatVersion: {e}"))?;
    let v: u32 = raw.parse().map_err(|e| format!("formatVersion: {e}"))?;
    if v > FORMAT_VERSION {
        return Err(format!(
            "graph formatVersion {v} is newer than this carto supports ({FORMAT_VERSION}); upgrade carto to read it"
        ));
    }
    Ok(v)
}
pub const GENERATOR_NAME: &str = "carto";

pub const KIND_REPO: &str = "repo";
pub const KIND_WORKSPACE: &str = "workspace";
pub const KIND_PACKAGE: &str = "package";
pub const KIND_MODULE: &str = "module";
pub const KIND_FILE: &str = "file";
pub const KIND_SYMBOL: &str = "symbol";
pub const KIND_DOC: &str = "doc";
pub const KIND_TEST: &str = "test";
pub const KIND_DEPLOYABLE: &str = "deployable";
pub const KIND_CONTRACT: &str = "contract";
pub const KIND_GENERATED: &str = "generated";
pub const KIND_RECIPE: &str = "recipe";

pub const EDGE_CONTAINS: &str = "contains";
pub const EDGE_IMPORTS: &str = "imports";
pub const EDGE_DEV_IMPORTS: &str = "dev_imports";
pub const EDGE_BUILD_IMPORTS: &str = "build_imports";
pub const EDGE_CALLS: &str = "calls";
pub const EDGE_TESTS: &str = "tests";
pub const EDGE_REFERENCES: &str = "references";
pub const EDGE_GENERATED_BY: &str = "generated_by";
pub const EDGE_HOSTS: &str = "hosts";
pub const EDGE_IMPLEMENTS: &str = "implements";
pub const EDGE_LOADS: &str = "loads";
pub const EDGE_CONSTRUCTS: &str = "constructs";
pub const EDGE_READS: &str = "reads";
pub const EDGE_GENERATES: &str = "generates";

pub const CONF_CERTAIN: &str = "certain";
pub const CONF_INFERRED: &str = "inferred";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Graph {
    pub format_version: u32,
    pub generator: Generator,
    pub repo: RepoInfo,
    #[serde(default)]
    pub nodes: BTreeMap<String, Node>,
    #[serde(default)]
    pub edges: Vec<Edge>,
    #[serde(default)]
    pub cycles: CycleReport,
    #[serde(default)]
    pub summaries: BTreeMap<String, PackageSummary>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Generator {
    pub name: String,
    pub version: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RepoInfo {
    pub id: String,
    pub name: String,
    pub root: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    pub dirty: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CycleReport {
    #[serde(default)]
    pub package: Vec<Vec<String>>,
    #[serde(default)]
    pub file: Vec<Vec<String>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Node {
    pub id: String,
    #[serde(rename = "kind")]
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub loc: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub span: Option<(u64, u64)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub symbol_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub churn: Option<Churn>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub complexity: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub declared_deps: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dev_dependencies: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub build_dependencies: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actual_deps: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub drift: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<NodeSummary>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl Node {
    pub fn new(id: &str, kind: &str) -> Self {
        Node {
            id: id.to_string(),
            kind: kind.to_string(),
            label: None,
            path: None,
            language: None,
            loc: None,
            span: None,
            signature: None,
            symbol_kind: None,
            churn: None,
            complexity: None,
            package: None,
            declared_deps: None,
            dev_dependencies: None,
            build_dependencies: None,
            actual_deps: None,
            drift: None,
            summary: None,
            extra: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Churn {
    pub commits: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_touch: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NodeSummary {
    pub children: usize,
    pub fan_in: usize,
    pub fan_out: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PackageSummary {
    pub node_count: usize,
    pub edge_count: usize,
    pub fan_in: Vec<(String, usize)>,
    pub fan_out: Vec<(String, usize)>,
    pub churn_commits: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_touch: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Edge {
    pub from: String,
    pub to: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub confidence: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl Graph {
    pub fn new(repo: RepoInfo, version: &str) -> Self {
        Graph {
            format_version: FORMAT_VERSION,
            generator: Generator {
                name: GENERATOR_NAME.to_string(),
                version: version.to_string(),
            },
            repo,
            nodes: BTreeMap::new(),
            edges: Vec::new(),
            cycles: CycleReport::default(),
            summaries: BTreeMap::new(),
        }
    }

    pub fn add_node(&mut self, node: Node) {
        self.nodes.insert(node.id.clone(), node);
    }

    pub fn add_edge(&mut self, from: &str, to: &str, kind: &str, confidence: &str, reason: Option<&str>) {
        if from == to && kind != EDGE_CALLS {
            return;
        }
        self.edges.push(Edge {
            from: from.to_string(),
            to: to.to_string(),
            kind: kind.to_string(),
            confidence: confidence.to_string(),
            reason: reason.map(|s| s.to_string()),
        });
    }

    pub fn finalize_edges(&mut self) {
        self.edges
            .sort_by(|a, b| (&a.from, &a.kind, &a.to).cmp(&(&b.from, &b.kind, &b.to)));
        self.edges.dedup();
    }

    pub fn contains_parent(&self, id: &str) -> Option<String> {
        self.edges
            .iter()
            .find(|e| e.kind == EDGE_CONTAINS && e.to == id)
            .map(|e| e.from.clone())
    }

    pub fn contains_children(&self, id: &str) -> Vec<String> {
        self.edges
            .iter()
            .filter(|e| e.kind == EDGE_CONTAINS && e.from == id)
            .map(|e| e.to.clone())
            .collect()
    }

    pub fn edges_of(&self, id: &str, dir: &str, types: &[String]) -> Vec<&Edge> {
        self.edges
            .iter()
            .filter(|e| {
                (types.is_empty() || types.iter().any(|t| t == &e.kind))
                    && match dir {
                        "in" => e.to == id,
                        "out" => e.from == id,
                        _ => e.from == id || e.to == id,
                    }
            })
            .collect()
    }

    pub fn fan(&self, id: &str, dir: &str) -> usize {
        self.edges
            .iter()
            .filter(|e| match dir {
                "in" => e.to == id,
                _ => e.from == id,
            })
            .count()
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("graph serializes")
    }

    pub fn from_json(text: &str) -> Result<Self, String> {
        serde_json::from_str(text).map_err(|e| format!("invalid graph json: {e}"))
    }

    pub fn to_db(&self, path: &std::path::Path) -> Result<(), String> {
        self.to_db_opts(path, true)
    }

    pub fn to_db_opts(&self, path: &std::path::Path, vacuum: bool) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?;
        }
        let _ = std::fs::remove_file(path);
        let mut conn = rusqlite::Connection::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
        conn.execute_batch(
            "PRAGMA page_size=4096;
             PRAGMA journal_mode=DELETE;
             CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE nodes(
               id TEXT PRIMARY KEY,
               kind TEXT NOT NULL,
               label TEXT,
               path TEXT,
               package TEXT,
               complexity INTEGER,
               churn TEXT,
               drift TEXT,
               doc TEXT NOT NULL
             );
             CREATE INDEX idx_nodes_kind ON nodes(kind);
             CREATE INDEX idx_nodes_package ON nodes(package);
             CREATE TABLE edges(
               from_id TEXT NOT NULL,
               to_id TEXT NOT NULL,
               type TEXT NOT NULL,
               confidence TEXT NOT NULL,
               reason TEXT
             );
             CREATE INDEX idx_edges_from ON edges(from_id, type);
             CREATE INDEX idx_edges_to ON edges(to_id, type);
             CREATE INDEX idx_edges_type ON edges(type);",
        )
        .map_err(|e| format!("create schema: {e}"))?;
        {
            let tx = conn.transaction().map_err(|e| e.to_string())?;
            let mut ins_meta = tx.prepare("INSERT INTO meta(key, value) VALUES (?1, ?2)").map_err(|e| e.to_string())?;
            ins_meta
                .execute(rusqlite::params!["formatVersion", self.format_version.to_string()])
                .map_err(|e| e.to_string())?;
            ins_meta
                .execute(rusqlite::params!["generator", serde_json::to_string(&self.generator).map_err(|e| e.to_string())?])
                .map_err(|e| e.to_string())?;
            ins_meta
                .execute(rusqlite::params!["repo", serde_json::to_string(&self.repo).map_err(|e| e.to_string())?])
                .map_err(|e| e.to_string())?;
            ins_meta
                .execute(rusqlite::params!["cycles", serde_json::to_string(&self.cycles).map_err(|e| e.to_string())?])
                .map_err(|e| e.to_string())?;
            ins_meta
                .execute(rusqlite::params!["summaries", serde_json::to_string(&self.summaries).map_err(|e| e.to_string())?])
                .map_err(|e| e.to_string())?;
            drop(ins_meta);
            let mut ins_node = tx
                .prepare("INSERT INTO nodes(id, kind, label, path, package, complexity, churn, drift, doc) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)")
                .map_err(|e| e.to_string())?;
            for n in self.nodes.values() {
                let churn = n.churn.as_ref().map(|c| serde_json::to_string(c).unwrap_or_default());
                let drift = n.drift.as_ref().map(|d| serde_json::to_string(d).unwrap_or_default());
                ins_node
                    .execute(rusqlite::params![
                        n.id,
                        n.kind,
                        n.label,
                        n.path,
                        n.package,
                        n.complexity.map(|c| c as i64),
                        churn,
                        drift,
                        serde_json::to_string(n).map_err(|e| e.to_string())?,
                    ])
                    .map_err(|e| e.to_string())?;
            }
            drop(ins_node);
            let mut ins_edge = tx
                .prepare("INSERT INTO edges(from_id, to_id, type, confidence, reason) VALUES (?1,?2,?3,?4,?5)")
                .map_err(|e| e.to_string())?;
            for e in &self.edges {
                ins_edge
                    .execute(rusqlite::params![e.from, e.to, e.kind, e.confidence, e.reason])
                    .map_err(|e| e.to_string())?;
            }
            drop(ins_edge);
            tx.commit().map_err(|e| e.to_string())?;
        }
        if vacuum {
            conn.execute_batch("VACUUM;").map_err(|e| format!("vacuum: {e}"))?;
        }
        Ok(())
    }

    pub fn from_db(path: &std::path::Path) -> Result<Self, String> {
        let conn = rusqlite::Connection::open(path).map_err(|e| format!("open {}: {e} (run `carto index` first)", path.display()))?;
        let get_meta = |key: &str| -> Result<String, String> {
            conn.query_row("SELECT value FROM meta WHERE key=?1", rusqlite::params![key], |r| r.get(0))
                .map_err(|e| format!("meta {key}: {e}"))
        };
        let format_version = check_format_version(&conn)?;
        let generator: Generator = serde_json::from_str(&get_meta("generator")?).map_err(|e| e.to_string())?;
        let repo: RepoInfo = serde_json::from_str(&get_meta("repo")?).map_err(|e| e.to_string())?;
        let cycles: CycleReport = serde_json::from_str(&get_meta("cycles")?).map_err(|e| e.to_string())?;
        let summaries: BTreeMap<String, PackageSummary> = serde_json::from_str(&get_meta("summaries")?).map_err(|e| e.to_string())?;
        let mut nodes = BTreeMap::new();
        {
            let mut stmt = conn
                .prepare("SELECT doc FROM nodes ORDER BY id")
                .map_err(|e| e.to_string())?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0)).map_err(|e| e.to_string())?;
            for row in rows {
                let doc = row.map_err(|e| e.to_string())?;
                let n: Node = serde_json::from_str(&doc).map_err(|e| format!("node doc: {e}"))?;
                nodes.insert(n.id.clone(), n);
            }
        }
        let mut edges = Vec::new();
        {
            let mut stmt = conn
                .prepare("SELECT from_id, to_id, type, confidence, reason FROM edges ORDER BY from_id, type, to_id")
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
            for row in rows {
                let (from, to, kind, confidence, reason) = row.map_err(|e| e.to_string())?;
                edges.push(Edge { from, to, kind, confidence, reason });
            }
        }
        Ok(Graph { format_version, generator, repo, nodes, edges, cycles, summaries })
    }

    pub fn adjacency(&self, kind: &str, ids: &[String]) -> HashMap<String, Vec<String>> {
        let set: HashSet<&String> = ids.iter().collect();
        let mut adj: HashMap<String, Vec<String>> = HashMap::new();
        for e in &self.edges {
            if e.kind == kind && set.contains(&e.from) && set.contains(&e.to) {
                adj.entry(e.from.clone()).or_default().push(e.to.clone());
            }
        }
        for v in adj.values_mut() {
            v.sort();
            v.dedup();
        }
        adj
    }

    pub fn compute_summaries(&mut self) {
        let mut members: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for n in self.nodes.values() {
            if let Some(p) = &n.package {
                members.entry(p.clone()).or_default().push(n.id.clone());
            }
        }
        let mut children: HashMap<&str, usize> = HashMap::new();
        let mut fan_in: HashMap<&str, usize> = HashMap::new();
        let mut fan_out: HashMap<&str, usize> = HashMap::new();
        for e in &self.edges {
            if e.kind == EDGE_CONTAINS {
                *children.entry(e.from.as_str()).or_default() += 1;
            }
            *fan_in.entry(e.to.as_str()).or_default() += 1;
            *fan_out.entry(e.from.as_str()).or_default() += 1;
        }
        for n in self.nodes.values_mut() {
            n.summary = Some(NodeSummary {
                children: children.get(n.id.as_str()).copied().unwrap_or(0),
                fan_in: fan_in.get(n.id.as_str()).copied().unwrap_or(0),
                fan_out: fan_out.get(n.id.as_str()).copied().unwrap_or(0),
            });
        }
        for (pkg, mem) in &members {
            let mem_set: HashSet<&String> = mem.iter().collect();
            let mut edge_count = 0usize;
            let mut fan_in: BTreeMap<String, usize> = BTreeMap::new();
            let mut fan_out: BTreeMap<String, usize> = BTreeMap::new();
            for e in &self.edges {
                let in_from = mem_set.contains(&e.from);
                let in_to = mem_set.contains(&e.to);
                if in_from && in_to {
                    edge_count += 1;
                }
                if in_to {
                    *fan_in.entry(e.to.clone()).or_default() += 1;
                }
                if in_from {
                    *fan_out.entry(e.from.clone()).or_default() += 1;
                }
            }
            let top = |m: BTreeMap<String, usize>| -> Vec<(String, usize)> {
                let mut v: Vec<(String, usize)> = m.into_iter().collect();
                v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
                v.truncate(10);
                v
            };
            let mut churn_commits = 0u64;
            let mut last_touch: Option<String> = None;
            for id in mem {
                if let Some(n) = self.nodes.get(id) {
                    if let Some(c) = &n.churn {
                        churn_commits += c.commits;
                        if c.last_touch > last_touch {
                            last_touch = c.last_touch.clone();
                        }
                    }
                }
            }
            self.summaries.insert(
                pkg.clone(),
                PackageSummary {
                    node_count: mem.len(),
                    edge_count,
                    fan_in: top(fan_in),
                    fan_out: top(fan_out),
                    churn_commits,
                    last_touch,
                },
            );
        }
    }
}

pub fn tarjan_scc(ids: &[String], adj: &HashMap<String, Vec<String>>) -> Vec<Vec<String>> {
    struct T {
        index: HashMap<String, u64>,
        low: HashMap<String, u64>,
        on_stack: HashSet<String>,
        stack: Vec<String>,
        counter: u64,
        sccs: Vec<Vec<String>>,
    }
    impl T {
        fn visit(&mut self, v: &str, adj: &HashMap<String, Vec<String>>) {
            self.index.insert(v.to_string(), self.counter);
            self.low.insert(v.to_string(), self.counter);
            self.counter += 1;
            self.stack.push(v.to_string());
            self.on_stack.insert(v.to_string());
            if let Some(neighbors) = adj.get(v) {
                for w in neighbors {
                    if !self.index.contains_key(w) {
                        self.visit(w, adj);
                        let wl = self.low[w];
                        let vl = self.low[v];
                        self.low.insert(v.to_string(), vl.min(wl));
                    } else if self.on_stack.contains(w) {
                        let wi = self.index[w];
                        let vl = self.low[v];
                        self.low.insert(v.to_string(), vl.min(wi));
                    }
                }
            }
            if self.low[v] == self.index[v] {
                let mut scc = Vec::new();
                loop {
                    let w = self.stack.pop().expect("stack non-empty");
                    self.on_stack.remove(&w);
                    scc.push(w.clone());
                    if w == v {
                        break;
                    }
                }
                scc.sort();
                let self_loop = adj
                    .get(v)
                    .map(|ns| ns.contains(&v.to_string()))
                    .unwrap_or(false);
                if scc.len() > 1 || self_loop {
                    self.sccs.push(scc);
                }
            }
        }
    }
    let mut t = T {
        index: HashMap::new(),
        low: HashMap::new(),
        on_stack: HashSet::new(),
        stack: Vec::new(),
        counter: 0,
        sccs: Vec::new(),
    };
    for id in ids {
        if !t.index.contains_key(id) {
            t.visit(id, adj);
        }
    }
    t.sccs.sort();
    t.sccs
}

pub fn normalize_rel(path: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for comp in path.split('/') {
        match comp {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    if out.is_empty() {
        ".".to_string()
    } else {
        out.join("/")
    }
}

pub fn path_to_string(p: &std::path::Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

pub fn sorted_set(v: &mut Vec<String>) {
    v.sort();
    v.dedup();
}

pub fn bset(v: Vec<String>) -> BTreeSet<String> {
    v.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_version_guard_rejects_newer_graphs() {
        let dir = std::env::temp_dir().join(format!("carto-fmtver-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("g.db");
        let g = Graph::new(
            RepoInfo {
                id: "repo:t".to_string(),
                name: "t".to_string(),
                root: ".".to_string(),
                head: None,
                dirty: false,
            },
            "test",
        );
        assert_eq!(g.format_version, FORMAT_VERSION);
        g.to_db(&path).unwrap();
        let conn = rusqlite::Connection::open(&path).unwrap();
        assert_eq!(check_format_version(&conn).unwrap(), FORMAT_VERSION);
        conn.execute("UPDATE meta SET value='99' WHERE key='formatVersion'", []).unwrap();
        let err = check_format_version(&conn).unwrap_err();
        assert!(err.contains("newer than this carto supports"), "guard message: {err}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
