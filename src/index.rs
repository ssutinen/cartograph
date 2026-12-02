use crate::churn::{self, GitInfo};
use crate::config::{self, CartoConfig};
use crate::manifest::{self, Manifests};
use crate::model::*;
use crate::rustparse::{self, ParsedFile};
use crate::walk::{self, Discovered};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

pub struct IndexOutcome {
    pub graph: Graph,
    pub graph_path: PathBuf,
    pub out_dir: PathBuf,
    pub seconds: f64,
}

struct Inputs {
    cfg: CartoConfig,
    git: GitInfo,
    churn: HashMap<String, (u64, Option<String>)>,
    cochange: Vec<(String, String, u64)>,
    disc: Discovered,
    manifests: Manifests,
    ts_aliases: Vec<crate::tsconfig::TsAlias>,
}

struct ParsedSources {
    rust: BTreeMap<String, ParsedFile>,
    lang: BTreeMap<String, ParsedFile>,
    lang_of: BTreeMap<String, String>,
    all: BTreeMap<String, ParsedFile>,
}

struct ModuleMaps {
    module_file: HashMap<(String, String), String>,
    file_modpath: HashMap<String, (String, String)>,
    mod_node_of_file: HashMap<String, String>,
    pkg_root_file: HashMap<String, String>,
    crate_to_pkg: HashMap<String, String>,
    mod_reexports: HashMap<(String, String), String>,
    val_reexports: HashMap<(String, String), (String, String)>,
    reexport_warnings: Vec<String>,
}

struct ImportMaps {
    file_imports: HashMap<String, Vec<String>>,
    pkg_actual: HashMap<String, BTreeSet<String>>,
    file_externals: HashMap<String, BTreeSet<String>>,
    pkg_externals: HashMap<String, BTreeSet<String>>,
}

pub fn run(root: &Path, config_path: Option<&Path>, out_dir: &Path) -> Result<IndexOutcome, String> {
    run_inner(root, config_path, out_dir, false)
}

pub fn run_changed(root: &Path, config_path: Option<&Path>, out_dir: &Path) -> Result<(IndexOutcome, Vec<String>), String> {
    let t0 = Instant::now();
    let root = root
        .canonicalize()
        .map_err(|e| format!("root {}: {e}", root.display()))?;
    let cfg = match config_path {
        Some(p) => config::load_path(p)?,
        None => config::load(&root)?,
    };
    let disc = walk::discover(&root, &cfg)?;
    let sources_dir = out_dir.join("sources");
    let mut changed: Vec<String> = Vec::new();
    for f in disc.rust.iter().chain(disc.go.iter()).chain(disc.ts.iter()).chain(disc.docs.iter()) {
        let cur = std::fs::read(root.join(f)).unwrap_or_default();
        let old = std::fs::read(sources_dir.join(f)).unwrap_or_default();
        if content_hash(&cur) != content_hash(&old) {
            changed.push(f.clone());
        }
    }
    let deleted: Vec<String> = std::fs::read_dir(&sources_dir)
        .map(|rd| {
            let mut v: Vec<String> = Vec::new();
            for e in rd.flatten() {
                collect_rel(&sources_dir, &e.path(), &mut v);
            }
            v
        })
        .unwrap_or_default()
        .into_iter()
        .filter(|f| {
            !disc.rust.contains(f)
                && !disc.go.contains(f)
                && !disc.ts.contains(f)
                && !disc.docs.contains(f)
        })
        .collect();
    changed.sort();
    let graph_path = out_dir.join("graph.db");
    let mut all_changed: Vec<String> = changed.clone();
    all_changed.extend(deleted.iter().cloned());
    all_changed.sort();
    if all_changed.is_empty() {
        let g = Graph::from_db(&graph_path)?;
        return Ok((
            IndexOutcome {
                seconds: t0.elapsed().as_secs_f64(),
                graph: g,
                graph_path,
                out_dir: out_dir.to_path_buf(),
            },
            changed,
        ));
    }
    let changed_set: HashSet<String> = all_changed.iter().cloned().collect();
    let old = Graph::from_db(&graph_path)?;
    let repo_id = old.repo.id.clone();
    let mut g = old.clone();
    let removed: HashSet<String> = g
        .nodes
        .values()
        .filter(|n| {
            n.path.as_ref().map(|p| changed_set.contains(p)).unwrap_or(false)
                || changed_set.iter().any(|f| {
                    n.id == format!("file:{f}")
                        || n.id.starts_with(&format!("symbol:{f}::"))
                        || n.id.starts_with(&format!("test:{f}::"))
                        || n.id.starts_with(&format!("module:{f}::"))
                        || n.id == format!("doc:{f}")
                })
        })
        .map(|n| n.id.clone())
        .collect();
    g.edges.retain(|e| !removed.contains(&e.from) && !removed.contains(&e.to));
    for id in &removed {
        g.nodes.remove(id);
    }

    let manifests = manifest::parse(&root, &disc)?;
    let ts_aliases = crate::tsconfig::collect_aliases(&root, &cfg);
    let cache_dir = out_dir.join("parse-cache");
    let sources = parse_sources(&root, &disc, Some(&cache_dir))?;
    let pkg_workspace = add_workspace_nodes(&mut g, &repo_id, &manifests);
    let mut pkg_dirs = add_cargo_package_nodes(&mut g, &repo_id, &manifests, &pkg_workspace);
    pkg_dirs.extend(add_lang_package_nodes(&mut g, &repo_id, &manifests, &pkg_workspace));
    pkg_dirs.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));
    let file_pkg = map_files_to_packages(&disc, &pkg_dirs);
    let modules = resolve_modules(&sources.rust, &file_pkg, &manifests, &disc.rust);
    let churn: HashMap<String, (u64, Option<String>)> = HashMap::new();
    let rust_changed: Vec<String> = disc.rust.iter().filter(|f| changed_set.contains(*f)).cloned().collect();
    let rust_changed_map: BTreeMap<String, ParsedFile> = rust_changed
        .iter()
        .filter_map(|f| sources.rust.get(f).map(|p| (f.clone(), p.clone())))
        .collect();
    let rust_changed_list: Vec<String> = rust_changed.clone();
    add_rust_file_nodes(
        &mut g,
        &rust_changed_list,
        &rust_changed_map,
        &file_pkg,
        &modules.mod_node_of_file,
        &churn,
        &repo_id,
    );
    crate::lang::add_file_nodes(&mut g, &sources.lang, &sources.lang_of, &file_pkg, &churn, &repo_id);
    add_rust_module_symbol_nodes(&mut g, &sources.rust, &file_pkg, &modules.mod_node_of_file, &churn);
    let docs_changed: Vec<String> = disc.docs.iter().filter(|f| changed_set.contains(*f)).cloned().collect();
    add_doc_nodes(&mut g, &root, &repo_id, &docs_changed, &churn);
    crate::lang::add_config_edges(&mut g, &root, &cfg.contracts, &cfg.deployables, &cfg.generated, &disc.ts)?;
    let mut imports = resolve_rust_imports(
        &mut g,
        &sources.rust,
        &modules.file_modpath,
        &file_pkg,
        &modules.crate_to_pkg,
        &modules.module_file,
        &modules.pkg_root_file,
    );
    let ws_fn_names: HashSet<String> = sources
        .all
        .values()
        .flat_map(|pf| pf.symbols.iter().filter(|s| s.kind == "fn").map(|s| s.name.clone()))
        .collect();
    let changed_names: HashSet<String> = changed_set
        .iter()
        .filter_map(|f| sources.all.get(f))
        .flat_map(|pf| pf.symbols.iter().map(|s| s.name.clone()))
        .collect();
    let only = Some(changed_set.clone());
    let mut unresolved = link_lang_edges(
        &mut g,
        &sources,
        &file_pkg,
        &mut imports,
        &ws_fn_names,
        &disc.ts,
        &manifests.go_modules,
        &ts_aliases,
    );
    let rust_file_imports = imports.file_imports.clone();
    for (f, c) in add_call_edges(
        &mut g,
        &sources.rust,
        &rust_file_imports,
        &file_pkg,
        &modules,
        &mut imports,
        &ws_fn_names,
        only.as_ref(),
        &changed_names,
    ) {
        let e = unresolved.entry(f).or_insert((0, 0));
        e.0 += c.0;
        e.1 += c.1;
    }
    add_test_edges(&mut g, &sources.rust);
    crate::lang::add_field_nodes_and_edges(&mut g, &sources.all, &file_pkg);
    add_binding_edges(&mut g, &sources.all, &cfg.bindings);
    add_doc_reference_edges(&mut g, &root, &disc, &sources.rust, &file_pkg)?;
    for (f, (u, x)) in &unresolved {
        if let Some(n) = g.nodes.get_mut(&format!("file:{f}")) {
            n.extra.insert("unresolved_sites".to_string(), json!(u));
            n.extra.insert("unresolved_external".to_string(), json!(x));
        }
    }
    g.finalize_edges();
    g.compute_summaries();
    update_db_incremental(&graph_path, &old, &g, &removed)?;
    for f in &changed {
        let dest = sources_dir.join(f);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("create sources dir: {e}"))?;
        }
        std::fs::copy(root.join(f), &dest).map_err(|e| format!("copy {f}: {e}"))?;
    }
    for f in &deleted {
        let _ = std::fs::remove_file(sources_dir.join(f));
    }
    Ok((
        IndexOutcome {
            seconds: t0.elapsed().as_secs_f64(),
            graph: g,
            graph_path,
            out_dir: out_dir.to_path_buf(),
        },
        changed,
    ))
}

pub fn add_binding_edges(
    g: &mut Graph,
    parsed: &BTreeMap<String, ParsedFile>,
    bindings: &[config::BindingCfg],
) {
    for b in bindings {
        if b.tool != "ts-rs" || b.out.is_empty() {
            continue;
        }
        let out = b.out.trim_end_matches('/');
        for (f, pf) in parsed {
            if !f.ends_with(".rs") {
                continue;
            }
            for (tn, sub) in &pf.ts_exports {
                let ts_file = format!("file:{out}/{}{}.ts", sub, tn);
                let src_id = format!("symbol:{f}::{tn}");
                if g.nodes.contains_key(&src_id) && g.nodes.contains_key(&ts_file) {
                    g.add_edge(&src_id, &ts_file, EDGE_GENERATES, CONF_CERTAIN, Some("ts-rs ts(export)"));
                }
                if let Some(fields) = pf.structs.get(tn) {
                    for field in fields.keys() {
                        let rust_field = format!("symbol:{f}::{tn}::{field}");
                        let ts_field = format!("symbol:{out}/{}{}.ts::{tn}::{field}", sub, tn);
                        if g.nodes.contains_key(&rust_field) && g.nodes.contains_key(&ts_field) {
                            g.add_edge(&rust_field, &ts_field, EDGE_GENERATES, CONF_CERTAIN, Some("ts-rs ts(export)"));
                        }
                    }
                }
            }
        }
    }
    for b in bindings {
        if b.tool != "go" || b.out.is_empty() {
            continue;
        }
        let out = b.out.trim_end_matches('/');
        let mut go_types: HashMap<String, String> = HashMap::new();
        for (id, _) in g.nodes.iter() {
            if let Some(rest) = id.strip_prefix(&format!("symbol:{out}::")) {
                if !rest.contains("::") {
                    go_types.insert(rest.to_string(), id.clone());
                }
            }
        }
        if go_types.is_empty() {
            continue;
        }
        for (f, pf) in parsed {
            if !f.ends_with(".rs") || f.contains("/tests/") {
                continue;
            }
            let cap_prefix = g
                .nodes
                .get(&format!("file:{f}"))
                .and_then(|n| n.package.clone())
                .and_then(|p| p.strip_prefix("package:cap-").map(|s| s.to_string()))
                .map(|s| {
                    let mut c = s.chars();
                    c.next().map(|f0| f0.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
                })
                .unwrap_or_default();
            for tn in pf.structs.keys() {
                let src_id = format!("symbol:{f}::{tn}");
                if !g.nodes.contains_key(&src_id) {
                    continue;
                }
                let mut candidates: Vec<(String, bool)> = vec![(tn.clone(), false)];
                if !cap_prefix.is_empty() {
                    candidates.push((format!("{cap_prefix}{tn}"), true));
                }
                for (go_name, prefixed) in candidates {
                    if let Some(go_id) = go_types.get(&go_name) {
                        let reason = if prefixed {
                            "go-schema-name-match (capability-prefixed)"
                        } else {
                            "go-schema-name-match"
                        };
                        g.add_edge(&src_id, go_id, EDGE_GENERATES, CONF_INFERRED, Some(reason));
                    }
                }
            }
        }
    }
}

fn collect_rel(base: &Path, p: &Path, out: &mut Vec<String>) {
    if p.is_dir() {
        if let Ok(rd) = std::fs::read_dir(p) {
            for e in rd.flatten() {
                collect_rel(base, &e.path(), out);
            }
        }
    } else if let Ok(rel) = p.strip_prefix(base) {
        out.push(rel.to_string_lossy().replace('\\', "/"));
    }
}

fn update_db_incremental(
    path: &Path,
    old: &Graph,
    new: &Graph,
    removed: &HashSet<String>,
) -> Result<(), String> {
    let mut conn = rusqlite::Connection::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    {
        let mut del_node = tx.prepare("DELETE FROM nodes WHERE id=?1").map_err(|e| e.to_string())?;
        let mut del_edge = tx
            .prepare("DELETE FROM edges WHERE from_id=?1 OR to_id=?1")
            .map_err(|e| e.to_string())?;
        for id in removed {
            del_node.execute(rusqlite::params![id]).map_err(|e| e.to_string())?;
            del_edge.execute(rusqlite::params![id]).map_err(|e| e.to_string())?;
        }
    }
    let old_nodes: HashSet<&String> = old.nodes.keys().collect();
    {
        let mut ins = tx
            .prepare("INSERT OR REPLACE INTO nodes(id, kind, label, path, package, complexity, churn, drift, doc) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)")
            .map_err(|e| e.to_string())?;
        for n in new.nodes.values() {
            let changed_node = !old_nodes.contains(&n.id)
                || old.nodes
                    .get(&n.id)
                    .map(|o| serde_json::to_string(o).unwrap_or_default() != serde_json::to_string(n).unwrap_or_default())
                    .unwrap_or(true);
            if changed_node {
                let churn = n.churn.as_ref().map(|c| serde_json::to_string(c).unwrap_or_default());
                let drift = n.drift.as_ref().map(|d| serde_json::to_string(d).unwrap_or_default());
                ins.execute(rusqlite::params![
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
        }
    }
    let old_edges: HashSet<(&String, &String, &String)> = old.edges.iter().map(|e| (&e.from, &e.kind, &e.to)).collect();
    let mut inserted: HashSet<(String, String, String, String, Option<String>)> = HashSet::new();
    {
        let mut ins = tx
            .prepare("INSERT INTO edges(from_id, to_id, type, confidence, reason) VALUES (?1,?2,?3,?4,?5)")
            .map_err(|e| e.to_string())?;
        for e in &new.edges {
            if removed.contains(&e.from) || removed.contains(&e.to) || !old_edges.contains(&(&e.from, &e.kind, &e.to)) {
                if !inserted.insert((e.from.clone(), e.to.clone(), e.kind.clone(), e.confidence.clone(), e.reason.clone())) {
                    continue;
                }
                ins.execute(rusqlite::params![e.from, e.to, e.kind, e.confidence, e.reason])
                    .map_err(|e| e.to_string())?;
            }
        }
    }
    tx.execute(
        "INSERT OR REPLACE INTO meta(key, value) VALUES ('summaries', ?1)",
        rusqlite::params![serde_json::to_string(&new.summaries).map_err(|e| e.to_string())?],
    )
    .map_err(|e| e.to_string())?;
    tx.execute(
        "INSERT OR REPLACE INTO meta(key, value) VALUES ('cycles', ?1)",
        rusqlite::params![serde_json::to_string(&new.cycles).map_err(|e| e.to_string())?],
    )
    .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(())
}

pub fn content_hash(bytes: &[u8]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut h);
    h.finish()
}

fn run_inner(root: &Path, config_path: Option<&Path>, out_dir: &Path, _changed_only: bool) -> Result<IndexOutcome, String> {
    let root = root
        .canonicalize()
        .map_err(|e| format!("root {}: {e}", root.display()))?;
    let t0 = Instant::now();
    let inputs = load_inputs(&root, config_path)?;

    let repo_name = repo_name(&root, &inputs.cfg);
    let repo_id = format!("repo:{repo_name}");
    let mut g = Graph::new(
        RepoInfo {
            id: repo_id.clone(),
            name: repo_name,
            root: ".".to_string(),
            head: inputs.git.head.clone(),
            dirty: inputs.git.dirty,
        },
        crate::version(),
    );
    let mut repo_node = Node::new(&repo_id, KIND_REPO);
    repo_node.label = Some(repo_id.clone());
    g.add_node(repo_node);

    let pkg_workspace = add_workspace_nodes(&mut g, &repo_id, &inputs.manifests);
    let mut pkg_dirs = add_cargo_package_nodes(&mut g, &repo_id, &inputs.manifests, &pkg_workspace);
    pkg_dirs.extend(add_lang_package_nodes(&mut g, &repo_id, &inputs.manifests, &pkg_workspace));
    pkg_dirs.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));

    let file_pkg = map_files_to_packages(&inputs.disc, &pkg_dirs);
    let cache_dir = out_dir.join("parse-cache");
    let sources = parse_sources(&root, &inputs.disc, Some(&cache_dir))?;
    let modules = resolve_modules(&sources.rust, &file_pkg, &inputs.manifests, &inputs.disc.rust);

    add_rust_file_nodes(
        &mut g,
        &inputs.disc.rust,
        &sources.rust,
        &file_pkg,
        &modules.mod_node_of_file,
        &inputs.churn,
        &repo_id,
    );
    crate::lang::add_file_nodes(&mut g, &sources.lang, &sources.lang_of, &file_pkg, &inputs.churn, &repo_id);
    add_rust_module_symbol_nodes(&mut g, &sources.rust, &file_pkg, &modules.mod_node_of_file, &inputs.churn);
    add_doc_nodes(&mut g, &root, &repo_id, &inputs.disc.docs, &inputs.churn);
    add_config_nodes(&mut g, &repo_id, &inputs.cfg);
    crate::lang::add_config_edges(&mut g, &root, &inputs.cfg.contracts, &inputs.cfg.deployables, &inputs.cfg.generated, &inputs.disc.ts)?;

    add_manifest_dep_edges(&mut g, &inputs.manifests);
    let mut imports = resolve_rust_imports(
        &mut g,
        &sources.rust,
        &modules.file_modpath,
        &file_pkg,
        &modules.crate_to_pkg,
        &modules.module_file,
        &modules.pkg_root_file,
    );
    let ws_fn_names: HashSet<String> = sources
        .all
        .values()
        .flat_map(|pf| pf.symbols.iter().filter(|s| s.kind == "fn").map(|s| s.name.clone()))
        .collect();
    let mut unresolved = link_lang_edges(
        &mut g,
        &sources,
        &file_pkg,
        &mut imports,
        &ws_fn_names,
        &inputs.disc.ts,
        &inputs.manifests.go_modules,
        &inputs.ts_aliases,
    );
    let rust_file_imports = imports.file_imports.clone();
    for (f, c) in add_call_edges(&mut g, &sources.rust, &rust_file_imports, &file_pkg, &modules, &mut imports, &ws_fn_names, None, &HashSet::new()) {
        let e = unresolved.entry(f).or_insert((0, 0));
        e.0 += c.0;
        e.1 += c.1;
    }
    add_test_edges(&mut g, &sources.rust);
    crate::lang::add_field_nodes_and_edges(&mut g, &sources.all, &file_pkg);
    add_binding_edges(&mut g, &sources.all, &inputs.cfg.bindings);
    add_doc_reference_edges(&mut g, &root, &inputs.disc, &sources.rust, &file_pkg)?;
    for (f, (u, x)) in &unresolved {
        if let Some(n) = g.nodes.get_mut(&format!("file:{f}")) {
            n.extra.insert("unresolved_sites".to_string(), json!(u));
            n.extra.insert("unresolved_external".to_string(), json!(x));
        }
    }
    if !modules.reexport_warnings.is_empty() {
        for w in &modules.reexport_warnings {
            eprintln!("carto: warning: {w}");
        }
        if let Some(n) = g.nodes.get_mut(&repo_id) {
            n.extra.insert("reexport_chain_warnings".to_string(), json!(modules.reexport_warnings));
        }
    }

    compute_package_drift(&mut g, &inputs.manifests, &imports.pkg_actual, &imports.pkg_externals, &imports.file_externals);
    compute_cycles(&mut g, &inputs.manifests, &inputs.disc);

    g.finalize_edges();
    g.compute_summaries();

    let abi_names: Vec<String> = sources.all.values().flat_map(|pf| pf.abi_names.clone()).collect();
    let (graph_path, out_dir) = write_outputs(&g, &root, out_dir, &inputs.disc, &inputs.cochange, !_changed_only, &abi_names)?;
    Ok(IndexOutcome {
        seconds: t0.elapsed().as_secs_f64(),
        graph: g,
        graph_path,
        out_dir,
    })
}

fn load_inputs(root: &Path, config_path: Option<&Path>) -> Result<Inputs, String> {
    let cfg = match config_path {
        Some(p) => config::load_path(p)?,
        None => config::load(root)?,
    };
    let git = churn::git_info(root);
    let churn = churn::churn_map(root);
    let cochange = churn::cochange_map(root);
    let disc = walk::discover(root, &cfg)?;
    let manifests = manifest::parse(root, &disc)?;
    let ts_aliases = crate::tsconfig::collect_aliases(root, &cfg);
    Ok(Inputs {
        cfg,
        git,
        churn,
        cochange,
        disc,
        manifests,
        ts_aliases,
    })
}

fn repo_name(root: &Path, cfg: &CartoConfig) -> String {
    cfg.repo
        .name
        .clone()
        .or_else(|| root.file_name().map(|s| s.to_string_lossy().to_string()))
        .unwrap_or_else(|| "repo".to_string())
}

fn add_workspace_nodes(g: &mut Graph, repo_id: &str, manifests: &Manifests) -> HashMap<String, String> {
    let mut pkg_workspace: HashMap<String, String> = HashMap::new();
    for ws in &manifests.workspaces {
        let mut n = Node::new(&ws.id, KIND_WORKSPACE);
        n.label = Some(format!("cargo workspace {}", ws.dir));
        n.path = Some(ws.dir.clone());
        g.add_node(n);
        g.add_edge(repo_id, &ws.id, EDGE_CONTAINS, CONF_CERTAIN, None);
        for m in &ws.members {
            pkg_workspace.insert(m.clone(), ws.id.clone());
        }
    }
    for gm in &manifests.go_modules {
        let mut n = Node::new(&gm.id, KIND_WORKSPACE);
        n.label = Some(format!("go module {}", gm.module));
        n.path = Some(gm.dir.clone());
        g.add_node(n);
        g.add_edge(repo_id, &gm.id, EDGE_CONTAINS, CONF_CERTAIN, None);
    }
    for dir in &manifests.npm_workspace_dirs {
        let wid = format!("workspace:npm:{dir}");
        let mut n = Node::new(&wid, KIND_WORKSPACE);
        n.label = Some(format!("npm workspace {dir}"));
        n.path = Some(dir.clone());
        g.add_node(n);
        g.add_edge(repo_id, &wid, EDGE_CONTAINS, CONF_CERTAIN, None);
    }
    pkg_workspace
}

fn package_node(p: &manifest::Package) -> Node {
    let mut n = Node::new(&p.id, KIND_PACKAGE);
    n.label = Some(p.name.clone());
    n.path = Some(p.dir.clone());
    n.declared_deps = Some(p.declared.clone());
    if !p.dev_declared.is_empty() {
        n.dev_dependencies = Some(p.dev_declared.clone());
    }
    if !p.build_declared.is_empty() {
        n.build_dependencies = Some(p.build_declared.clone());
    }
    n
}

fn add_cargo_package_nodes(
    g: &mut Graph,
    repo_id: &str,
    manifests: &Manifests,
    pkg_workspace: &HashMap<String, String>,
) -> Vec<(String, String)> {
    let mut pkg_dirs: Vec<(String, String)> = Vec::new();
    for p in &manifests.packages {
        g.add_node(package_node(p));
        let parent = pkg_workspace
            .get(&p.id)
            .cloned()
            .unwrap_or_else(|| repo_id.to_string());
        g.add_edge(&parent, &p.id, EDGE_CONTAINS, CONF_CERTAIN, None);
        pkg_dirs.push((p.dir.clone(), p.id.clone()));
    }
    pkg_dirs
}

fn add_lang_package_nodes(
    g: &mut Graph,
    repo_id: &str,
    manifests: &Manifests,
    pkg_workspace: &HashMap<String, String>,
) -> Vec<(String, String)> {
    let all_packages: Vec<&manifest::Package> = manifests
        .packages
        .iter()
        .chain(manifests.go_packages.iter())
        .chain(manifests.npm_packages.iter())
        .collect();
    let mut pkg_dirs: Vec<(String, String)> = Vec::new();
    for p in &all_packages {
        if p.id.starts_with("package:") && g.nodes.contains_key(&p.id) {
            continue;
        }
        g.add_node(package_node(p));
        let parent = if p.id.starts_with("package:") && manifests.go_packages.iter().any(|g2| g2.id == p.id) {
            manifests.go_modules.iter().find(|m| p.dir == m.dir || p.dir.starts_with(&format!("{}/", m.dir))).map(|m| m.id.clone()).unwrap_or_else(|| repo_id.to_string())
        } else if manifests.npm_packages.iter().any(|n2| n2.id == p.id) {
            manifests.npm_workspace_dirs.iter().find(|d| p.dir == **d || p.dir.starts_with(&format!("{d}/"))).map(|d| format!("workspace:npm:{d}")).unwrap_or_else(|| repo_id.to_string())
        } else {
            pkg_workspace.get(&p.id).cloned().unwrap_or_else(|| repo_id.to_string())
        };
        g.add_edge(&parent, &p.id, EDGE_CONTAINS, CONF_CERTAIN, None);
        pkg_dirs.push((p.dir.clone(), p.id.clone()));
    }
    pkg_dirs
}

fn map_files_to_packages(disc: &Discovered, pkg_dirs: &[(String, String)]) -> HashMap<String, String> {
    let mut file_pkg: HashMap<String, String> = HashMap::new();
    for f in disc.rust.iter().chain(disc.go.iter()).chain(disc.ts.iter()) {
        let pkg = pkg_dirs
            .iter()
            .find(|(dir, _)| *dir == "." || f.starts_with(&format!("{dir}/")))
            .map(|(_, id)| id.clone());
        file_pkg.insert(f.clone(), pkg.unwrap_or_default());
    }
    file_pkg
}

pub const PARSE_CACHE_VERSION: u64 = 8;

fn cached_parse(cache: Option<&Path>, key: &str, src: &[u8], parse: impl FnOnce() -> ParsedFile) -> ParsedFile {
    let h = content_hash(src);
    if let Some(dir) = cache {
        let path = dir.join(format!("{}.json", content_hash(key.as_bytes())));
        if let Ok(text) = std::fs::read_to_string(&path) {
            if let Ok(v) = serde_json::from_str::<Value>(&text) {
                if v["content_hash"].as_u64() == Some(h) && v["version"].as_u64() == Some(PARSE_CACHE_VERSION) {
                    if let Ok(pf) = serde_json::from_value::<ParsedFile>(v["parsed"].clone()) {
                        return pf;
                    }
                }
            }
        }
        let pf = parse();
        let _ = std::fs::create_dir_all(dir);
        let _ = std::fs::write(
            &path,
            serde_json::to_string(&json!({"version": PARSE_CACHE_VERSION, "content_hash": h, "parsed": pf})).unwrap_or_default(),
        );
        return pf;
    }
    parse()
}

fn parse_sources(root: &Path, disc: &Discovered, cache: Option<&Path>) -> Result<ParsedSources, String> {
    let mut rust: BTreeMap<String, ParsedFile> = BTreeMap::new();
    for f in &disc.rust {
        let src = std::fs::read(root.join(f)).map_err(|e| format!("read {f}: {e}"))?;
        rust.insert(
            f.clone(),
            cached_parse(cache, f, &src, || rustparse::parse_file(f, &src)),
        );
    }
    let (lang, lang_of) = crate::lang::parse_all_cached(root, &disc.go, &disc.ts, cache)?;
    let mut all: BTreeMap<String, ParsedFile> = rust.clone();
    for (k, v) in &lang {
        all.insert(k.clone(), ParsedFile {
            path: v.path.clone(),
            loc: v.loc,
            span: v.span,
            complexity: v.complexity,
            symbols: v.symbols.clone(),
            modules: Vec::new(),
            uses: v.uses.clone(),
            pub_uses: Vec::new(),
            calls: v.calls.clone(),
            path_refs: Vec::new(),
            structs: v.structs.clone(),
            field_refs: v.field_refs.clone(),
            field_uses: v.field_uses.clone(),
            ts_exports: v.ts_exports.clone(),
            abi_names: v.abi_names.clone(),
            results: v.results.clone(),
            import_bindings: v.import_bindings.clone(),
            exports: v.exports.clone(),
        });
    }
    Ok(ParsedSources {
        rust,
        lang,
        lang_of,
        all,
    })
}

fn resolve_modules(
    parsed: &BTreeMap<String, ParsedFile>,
    file_pkg: &HashMap<String, String>,
    manifests: &Manifests,
    rust_files: &[String],
) -> ModuleMaps {
    let all_rust: HashSet<String> = rust_files.iter().cloned().collect();
    let mut module_file: HashMap<(String, String), String> = HashMap::new();
    let mut file_modpath: HashMap<String, (String, String)> = HashMap::new();
    let mut mod_node_of_file: HashMap<String, String> = HashMap::new();
    let mut pkg_root_file: HashMap<String, String> = HashMap::new();
    let mut crate_to_pkg: HashMap<String, String> = HashMap::new();
    for p in &manifests.packages {
        crate_to_pkg.insert(p.name.clone(), p.id.clone());
        crate_to_pkg.insert(p.name.replace('-', "_"), p.id.clone());
        let files: Vec<String> = rust_files
            .iter()
            .filter(|f| file_pkg.get(*f).map(|x| x == &p.id).unwrap_or(false))
            .cloned()
            .collect();
        let root_file = files
            .iter()
            .find(|f| f.ends_with("/src/lib.rs") || *f == "src/lib.rs")
            .or_else(|| files.iter().find(|f| f.ends_with("/src/main.rs") || *f == "src/main.rs"))
            .or_else(|| files.iter().find(|f| f.ends_with("/lib.rs") || f.ends_with("/main.rs")))
            .cloned();
        if let Some(rf) = root_file {
            pkg_root_file.insert(p.id.clone(), rf.clone());
            file_modpath.insert(rf, (p.id.clone(), String::new()));
        }
    }
    let mut rounds = 0;
    loop {
        let mut changed = false;
        for (f, pf) in parsed {
            let (pkg, fmp) = match file_modpath.get(f) {
                Some(v) => v.clone(),
                None => {
                    let v = (file_pkg.get(f).cloned().unwrap_or_default(), String::new());
                    file_modpath.insert(f.clone(), v.clone());
                    changed = true;
                    v
                }
            };
            for m in &pf.modules {
                let child_mp = if fmp.is_empty() {
                    m.name.clone()
                } else {
                    format!("{fmp}::{}", m.name)
                };
                if m.inline {
                    module_file
                        .entry((pkg.clone(), child_mp))
                        .or_insert_with(|| f.clone());
                } else if let Some(target) = resolve_mod_file(f, &m.name, &all_rust, m.path_attr.as_deref()) {
                    module_file
                        .entry((pkg.clone(), child_mp.clone()))
                        .or_insert_with(|| target.clone());
                    mod_node_of_file
                        .entry(target.clone())
                        .or_insert_with(|| format!("module:{f}::{}", m.qual));
                    let entry = (pkg.clone(), child_mp);
                    if file_modpath.get(&target) != Some(&entry) {
                        file_modpath.insert(target.clone(), entry);
                        changed = true;
                    }
                }
            }
        }
        rounds += 1;
        if !changed || rounds >= 16 {
            break;
        }
    }
    let mut raw_reexports: HashMap<(String, String), Vec<String>> = HashMap::new();
    let mut glob_reexports: Vec<(String, String, String)> = Vec::new();
    for (f, pf) in parsed {
        let (pkg, fmp) = file_modpath
            .get(f)
            .cloned()
            .unwrap_or_else(|| (file_pkg.get(f).cloned().unwrap_or_default(), String::new()));
        if pkg.is_empty() {
            continue;
        }
        for u in &pf.pub_uses {
            let segs = &u.segments;
            let mut i = 0;
            let mut base: Vec<String> = Vec::new();
            while i < segs.len() && matches!(segs[i].as_str(), "crate" | "self" | "super") {
                match segs[i].as_str() {
                    "crate" => base = Vec::new(),
                    "self" => {
                        base = fmp.split("::").filter(|s| !s.is_empty()).map(|s| s.to_string()).collect();
                    }
                    _ => {
                        let mut b: Vec<String> =
                            fmp.split("::").filter(|s| !s.is_empty()).map(|s| s.to_string()).collect();
                        b.pop();
                        base = b;
                    }
                }
                i += 1;
            }
            if i < segs.len()
                && crate_to_pkg
                    .get(&segs[i])
                    .or_else(|| crate_to_pkg.get(&segs[i].replace('-', "_")))
                    .map(|tp| *tp != pkg)
                    .unwrap_or(false)
            {
                continue;
            }
            let mut absolute = base;
            absolute.extend(segs[i..].iter().cloned());
            if absolute.is_empty() {
                continue;
            }
            let key_prefix: String = fmp
                .split("::")
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("::");
            if u.wildcard {
                glob_reexports.push((pkg.clone(), key_prefix, absolute.join("::")));
                continue;
            }
            let exported = u.alias.clone().unwrap_or_else(|| absolute.last().unwrap().clone());
            let mut key_parts: Vec<String> =
                fmp.split("::").filter(|s| !s.is_empty()).map(|s| s.to_string()).collect();
            key_parts.push(exported);
            raw_reexports.insert((pkg.clone(), key_parts.join("::")), absolute);
        }
    }
    let mut mod_reexports: HashMap<(String, String), String> = HashMap::new();
    for ((pkg, key), target) in &raw_reexports {
        let joined = target.join("::");
        if module_file.contains_key(&(pkg.clone(), joined.clone())) {
            mod_reexports.insert((pkg.clone(), key.clone()), joined);
        }
    }
    let mut val_reexports: HashMap<(String, String), (String, String)> = HashMap::new();
    let mut reexport_warnings: Vec<String> = Vec::new();
    for ((pkg, key), target) in &raw_reexports {
        if mod_reexports.contains_key(&(pkg.clone(), key.clone())) {
            continue;
        }
        let (item, mod_part) = match target.split_last() {
            Some(x) => x,
            None => continue,
        };
        let resolved = resolve_mod_chain(pkg, mod_part, &module_file, &mod_reexports, &mut reexport_warnings);
        if let Some(mp) = resolved {
            if let Some(f) = module_file.get(&(pkg.clone(), mp)) {
                if let Some(pf) = parsed.get(f) {
                    let free = pf.symbols.iter().find(|s| s.kind == "fn" && !s.in_impl && s.name == *item);
                    let any = pf.symbols.iter().find(|s| s.kind == "fn" && s.name == *item);
                    if let Some(s) = free.or(any) {
                        val_reexports.insert((pkg.clone(), key.clone()), (f.clone(), s.qual.clone()));
                    }
                }
            }
        }
    }
    for _round in 0..16 {
        let mut changed = false;
        let globs = glob_reexports.clone();
        for (pkg, prefix, mp) in &globs {
            if let Some(f) = module_file.get(&(pkg.clone(), mp.clone())).cloned() {
                if let Some(pf) = parsed.get(&f) {
                    for s in &pf.symbols {
                        if s.kind == "fn" && s.is_pub {
                            let key = if prefix.is_empty() {
                                s.name.clone()
                            } else {
                                format!("{prefix}::{}", s.name)
                            };
                            if !val_reexports.contains_key(&(pkg.clone(), key.clone())) {
                                val_reexports.insert((pkg.clone(), key), (f.clone(), s.qual.clone()));
                                changed = true;
                            }
                        }
                    }
                    for m in &pf.modules {
                        if m.is_pub {
                            let key = if prefix.is_empty() {
                                m.name.clone()
                            } else {
                                format!("{prefix}::{}", m.name)
                            };
                            if !mod_reexports.contains_key(&(pkg.clone(), key.clone())) {
                                mod_reexports.insert((pkg.clone(), key), format!("{mp}::{}", m.name));
                                changed = true;
                            }
                        }
                    }
                }
            }
            let mp_prefix = format!("{mp}::");
            let chained_vals: Vec<((String, String), (String, String))> = val_reexports
                .iter()
                .filter(|((p, k), _)| *p == *pkg && k.starts_with(&mp_prefix))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            for ((p, k), v) in chained_vals {
                let new_key = if prefix.is_empty() {
                    k[mp_prefix.len()..].to_string()
                } else {
                    format!("{prefix}::{}", &k[mp_prefix.len()..])
                };
                if !val_reexports.contains_key(&(p.clone(), new_key.clone())) {
                    val_reexports.insert((p, new_key), v);
                    changed = true;
                }
            }
            let chained_mods: Vec<((String, String), String)> = mod_reexports
                .iter()
                .filter(|((p, k), _)| *p == *pkg && k.starts_with(&mp_prefix))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            for ((p, k), v) in chained_mods {
                let new_key = if prefix.is_empty() {
                    k[mp_prefix.len()..].to_string()
                } else {
                    format!("{prefix}::{}", &k[mp_prefix.len()..])
                };
                if !mod_reexports.contains_key(&(p.clone(), new_key.clone())) {
                    mod_reexports.insert((p, new_key), v);
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    ModuleMaps {
        module_file,
        file_modpath,
        mod_node_of_file,
        pkg_root_file,
        crate_to_pkg,
        mod_reexports,
        val_reexports,
        reexport_warnings,
    }
}

fn resolve_mod_chain(
    pkg: &str,
    path: &[String],
    module_file: &HashMap<(String, String), String>,
    mod_reexports: &HashMap<(String, String), String>,
    warnings: &mut Vec<String>,
) -> Option<String> {
    let mut cur = path.join("::");
    let mut seen: HashSet<String> = HashSet::new();
    for _ in 0..16 {
        if !seen.insert(cur.clone()) {
            warnings.push(format!("{pkg}::{cur}: re-export module chain cycle"));
            return None;
        }
        if module_file.contains_key(&(pkg.to_string(), cur.clone())) {
            return Some(cur);
        }
        let segs: Vec<&str> = cur.split("::").collect();
        let mut jumped = false;
        for i in (1..segs.len()).rev() {
            let key = segs[..i].join("::");
            if let Some(t) = mod_reexports.get(&(pkg.to_string(), key)) {
                cur = if i < segs.len() {
                    format!("{}::{}", t, segs[i..].join("::"))
                } else {
                    t.clone()
                };
                jumped = true;
                break;
            }
        }
        if !jumped {
            return None;
        }
    }
    warnings.push(format!("{pkg}::{}: re-export module chain exceeded 16 passes", path.join("::")));
    None
}

fn churn_of(churn: &HashMap<String, (u64, Option<String>)>, f: &str) -> Option<Churn> {
    churn
        .get(f)
        .map(|(c, d)| Churn {
            commits: *c,
            last_touch: d.clone(),
        })
}

fn add_rust_file_nodes(
    g: &mut Graph,
    rust_files: &[String],
    parsed: &BTreeMap<String, ParsedFile>,
    file_pkg: &HashMap<String, String>,
    mod_node_of_file: &HashMap<String, String>,
    churn: &HashMap<String, (u64, Option<String>)>,
    repo_id: &str,
) {
    for f in rust_files {
        let pf = &parsed[f];
        let id = format!("file:{f}");
        let mut n = Node::new(&id, KIND_FILE);
        n.label = Some(f.clone());
        n.path = Some(f.clone());
        n.language = Some("rust".to_string());
        n.loc = Some(pf.loc);
        n.span = Some((pf.span.0 as u64, pf.span.1 as u64));
        n.complexity = Some(pf.complexity);
        n.churn = churn_of(churn, f);
        let pkg = file_pkg.get(f).cloned().filter(|p| !p.is_empty());
        n.package = pkg.clone();
        g.add_node(n);
        let parent = mod_node_of_file
            .get(f)
            .cloned()
            .or_else(|| pkg.clone())
            .unwrap_or_else(|| repo_id.to_string());
        g.add_edge(&parent, &id, EDGE_CONTAINS, CONF_CERTAIN, None);
    }
}

fn add_rust_module_symbol_nodes(
    g: &mut Graph,
    parsed: &BTreeMap<String, ParsedFile>,
    file_pkg: &HashMap<String, String>,
    mod_node_of_file: &HashMap<String, String>,
    churn: &HashMap<String, (u64, Option<String>)>,
) {
    let all_rust: HashSet<String> = parsed.keys().cloned().collect();
    for (f, pf) in parsed {
        let file_id = format!("file:{f}");
        let pkg = file_pkg.get(f).cloned().filter(|p| !p.is_empty());
        for m in &pf.modules {
            let mid = format!("module:{f}::{}", m.qual);
            let mut n = Node::new(&mid, KIND_MODULE);
            n.label = Some(m.qual.clone());
            n.path = Some(f.clone());
            n.language = Some("rust".to_string());
            n.loc = Some(m.loc);
            n.span = Some((m.span.0 as u64, m.span.1 as u64));
            n.package = pkg.clone();
            g.add_node(n);
            let parent = match m.qual.rfind("::") {
                Some(i) => format!("module:{f}::{}", &m.qual[..i]),
                None => file_id.clone(),
            };
            g.add_edge(&parent, &mid, EDGE_CONTAINS, CONF_CERTAIN, None);
            if !m.inline {
                if let Some(target) = resolve_mod_file(f, &m.name, &all_rust, m.path_attr.as_deref()) {
                    let target_id = format!("file:{target}");
                    if mod_node_of_file.get(&target).map(|x| x.as_str()) == Some(mid.as_str()) {
                        g.add_edge(&mid, &target_id, EDGE_CONTAINS, CONF_CERTAIN, None);
                    } else {
                        g.add_edge(&mid, &target_id, EDGE_REFERENCES, CONF_INFERRED, Some("shared-module"));
                    }
                }
            }
        }
        for s in &pf.symbols {
            let (id, kind) = if s.is_test {
                (format!("test:{f}::{}", s.qual), KIND_TEST)
            } else {
                (format!("symbol:{f}::{}", s.qual), KIND_SYMBOL)
            };
            if g.nodes.contains_key(&id) {
                continue;
            }
            let mut n = Node::new(&id, kind);
            n.label = Some(s.name.clone());
            n.path = Some(f.clone());
            n.language = Some("rust".to_string());
            n.loc = Some(s.loc);
            n.span = Some((s.span.0 as u64, s.span.1 as u64));
            n.signature = Some(s.signature.clone());
            n.symbol_kind = Some(s.kind.clone());
            n.complexity = Some(s.complexity);
            n.churn = churn_of(churn, f);
            n.package = pkg.clone();
            g.add_node(n);
            let parent = if s.parent.is_empty() {
                file_id.clone()
            } else if g.nodes.contains_key(&format!("module:{f}::{}", s.parent)) {
                format!("module:{f}::{}", s.parent)
            } else if g.nodes.contains_key(&format!("symbol:{f}::{}", s.parent)) {
                format!("symbol:{f}::{}", s.parent)
            } else {
                file_id.clone()
            };
            g.add_edge(&parent, &id, EDGE_CONTAINS, CONF_CERTAIN, None);
        }
    }
}

fn add_doc_nodes(
    g: &mut Graph,
    root: &Path,
    repo_id: &str,
    docs: &[String],
    churn: &HashMap<String, (u64, Option<String>)>,
) {
    for d in docs {
        let id = format!("doc:{d}");
        let mut n = Node::new(&id, KIND_DOC);
        n.label = Some(d.clone());
        n.path = Some(d.clone());
        n.language = Some("markdown".to_string());
        n.churn = churn_of(churn, d);
        if let Ok(text) = std::fs::read_to_string(root.join(d)) {
            if let Some(title) = text.lines().find(|l| l.starts_with("# ")) {
                n.extra.insert(
                    "title".to_string(),
                    json!(title.trim_start_matches('#').trim()),
                );
            }
        }
        g.add_node(n);
        g.add_edge(repo_id, &id, EDGE_CONTAINS, CONF_CERTAIN, None);
    }
}

fn add_config_nodes(g: &mut Graph, repo_id: &str, cfg: &CartoConfig) {
    for c in &cfg.contracts {
        let id = format!("contract:{}", c.name);
        let mut n = Node::new(&id, KIND_CONTRACT);
        n.label = Some(c.name.clone());
        n.path = c.path.clone();
        g.add_node(n);
        g.add_edge(repo_id, &id, EDGE_CONTAINS, CONF_CERTAIN, None);
        if let Some(p) = &c.path {
            attach_contains(g, &id, p);
        }
    }
    for d in &cfg.deployables {
        let id = format!("deployable:{}", d.name);
        let mut n = Node::new(&id, KIND_DEPLOYABLE);
        n.label = Some(d.name.clone());
        n.path = d.path.clone();
        g.add_node(n);
        g.add_edge(repo_id, &id, EDGE_CONTAINS, CONF_CERTAIN, None);
        for h in &d.hosts {
            g.add_edge(&id, h, EDGE_HOSTS, CONF_CERTAIN, None);
        }
        if let Some(p) = &d.path {
            attach_contains(g, &id, p);
        }
    }
    for gen in &cfg.generated {
        let id = format!("generated:{}", gen.path);
        let mut n = Node::new(&id, KIND_GENERATED);
        n.label = Some(gen.path.clone());
        n.path = Some(gen.path.clone());
        g.add_node(n);
        g.add_edge(repo_id, &id, EDGE_CONTAINS, CONF_CERTAIN, None);
        let rid = format!("recipe:{}", gen.recipe);
        if !g.nodes.contains_key(&rid) {
            let mut rn = Node::new(&rid, KIND_RECIPE);
            rn.label = Some(gen.recipe.clone());
            g.add_node(rn);
            g.add_edge(repo_id, &rid, EDGE_CONTAINS, CONF_CERTAIN, None);
        }
        g.add_edge(&id, &rid, EDGE_GENERATED_BY, CONF_CERTAIN, None);
        attach_contains(g, &id, &gen.path);
    }
}

fn resolve_rust_imports(
    g: &mut Graph,
    parsed: &BTreeMap<String, ParsedFile>,
    file_modpath: &HashMap<String, (String, String)>,
    file_pkg: &HashMap<String, String>,
    crate_to_pkg: &HashMap<String, String>,
    module_file: &HashMap<(String, String), String>,
    pkg_root_file: &HashMap<String, String>,
) -> ImportMaps {
    let mut file_imports: HashMap<String, Vec<String>> = HashMap::new();
    let mut pkg_actual: HashMap<String, BTreeSet<String>> = HashMap::new();
    let mut file_externals: HashMap<String, BTreeSet<String>> = HashMap::new();
    let mut pkg_externals: HashMap<String, BTreeSet<String>> = HashMap::new();

    for (f, pf) in parsed {
        let (pkg, fmp) = file_modpath
            .get(f)
            .cloned()
            .unwrap_or_else(|| (file_pkg.get(f).cloned().unwrap_or_default(), String::new()));
        for pr in &pf.path_refs {
            if let Some(first) = pr.first() {
                if let Some(tp) = crate_to_pkg
                    .get(first)
                    .or_else(|| crate_to_pkg.get(&first.replace('-', "_")))
                {
                    if *tp != pkg && !pkg.is_empty() {
                        pkg_actual.entry(pkg.clone()).or_default().insert(tp.clone());
                    }
                }
            }
        }
        for u in &pf.uses {
            let mut segs = u.segments.clone();
            if segs.last().map(|s| s == "self").unwrap_or(false) {
                segs.pop();
            }
            if segs.is_empty() {
                continue;
            }
            let root_seg = segs[0].clone();
            let rest = segs[1..].to_vec();
            let base_mp = match root_seg.as_str() {
                "crate" => String::new(),
                "self" => fmp.clone(),
                "super" => parent_mod(&fmp),
                _ => String::new(),
            };
            if root_seg == "crate" || root_seg == "self" || root_seg == "super" {
                if pkg.is_empty() {
                    continue;
                }
                let full: Vec<String> = if base_mp.is_empty() {
                    rest.clone()
                } else {
                    let mut v: Vec<String> = base_mp.split("::").map(|s| s.to_string()).collect();
                    v.extend(rest.iter().cloned());
                    v
                };
                if let Some(target) = resolve_path_in_pkg(&pkg, &full, module_file, pkg_root_file) {
                    if target != *f {
                        g.add_edge(
                            &format!("file:{f}"),
                            &format!("file:{target}"),
                            EDGE_IMPORTS,
                            CONF_CERTAIN,
                            None,
                        );
                        file_imports.entry(f.clone()).or_default().push(target);
                    }
                }
            } else if let Some(tp) = crate_to_pkg.get(&root_seg).or_else(|| {
                crate_to_pkg.get(&root_seg.replace('-', "_"))
            }) {
                if *tp != pkg && !pkg.is_empty() {
                    g.add_edge(&pkg, tp, EDGE_IMPORTS, CONF_CERTAIN, None);
                    pkg_actual.entry(pkg.clone()).or_default().insert(tp.clone());
                }
                if let Some(target) = resolve_path_in_pkg(tp, &rest, module_file, pkg_root_file) {
                    if target != *f {
                        g.add_edge(
                            &format!("file:{f}"),
                            &format!("file:{target}"),
                            EDGE_IMPORTS,
                            CONF_CERTAIN,
                            None,
                        );
                        file_imports.entry(f.clone()).or_default().push(target);
                    }
                }
            } else if !pkg.is_empty()
                && module_file.contains_key(&(pkg.clone(), root_seg.clone()))
            {
                if let Some(target) =
                    resolve_path_in_pkg(&pkg, &segs, module_file, pkg_root_file)
                {
                    if target != *f {
                        g.add_edge(
                            &format!("file:{f}"),
                            &format!("file:{target}"),
                            EDGE_IMPORTS,
                            CONF_CERTAIN,
                            None,
                        );
                        file_imports.entry(f.clone()).or_default().push(target);
                    }
                }
            } else if pf.symbols.iter().any(|s| s.name == root_seg) {
                continue;
            } else {
                file_externals
                    .entry(f.clone())
                    .or_default()
                    .insert(root_seg.clone());
                if !pkg.is_empty() {
                    pkg_externals
                        .entry(pkg.clone())
                        .or_default()
                        .insert(root_seg.clone());
                }
            }
        }
    }

    ImportMaps {
        file_imports,
        pkg_actual,
        file_externals,
        pkg_externals,
    }
}

fn link_lang_edges(
    g: &mut Graph,
    sources: &ParsedSources,
    file_pkg: &HashMap<String, String>,
    imports: &mut ImportMaps,
    ws_fn_names: &HashSet<String>,
    ts: &[String],
    go_modules: &[manifest::GoModule],
    ts_aliases: &[crate::tsconfig::TsAlias],
) -> HashMap<String, (u64, u64)> {
    let mut externals_lang: HashMap<String, BTreeSet<String>> = HashMap::new();
    let ts_set: HashSet<String> = ts.iter().cloned().collect();
    crate::lang::resolve_uses(
        g,
        &sources.lang,
        file_pkg,
        go_modules,
        &ts_set,
        &mut imports.file_imports,
        &mut imports.pkg_actual,
        &mut externals_lang,
        ts_aliases,
    );
    for (pkg, exts) in externals_lang {
        if let Some(n) = g.nodes.get_mut(&pkg) {
            let mut cur: Vec<String> = n.extra.get("external_deps").and_then(|v| v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())).unwrap_or_default();
            cur.extend(exts);
            cur.sort();
            cur.dedup();
            n.extra.insert("external_deps".to_string(), json!(cur));
        }
    }
    let (ts_name_imports, ts_ns_imports) =
        crate::lang::ts_import_binding_maps(&sources.lang, &ts_set, ts_aliases);
    let ts_exports = crate::lang::ts_export_tables(&sources.lang, &ts_set, ts_aliases);
    crate::lang::emit_calls(
        g,
        &sources.lang,
        &sources.all,
        &imports.file_imports,
        file_pkg,
        ws_fn_names,
        &ts_name_imports,
        &ts_ns_imports,
        &ts_exports,
        &ts_set,
        ts_aliases,
    )
}

fn add_manifest_dep_edges(g: &mut Graph, manifests: &Manifests) {
    let all: Vec<&manifest::Package> = manifests
        .packages
        .iter()
        .chain(manifests.go_packages.iter())
        .chain(manifests.npm_packages.iter())
        .collect();
    for p in all {
        for (deps, kind) in [
            (&p.declared, EDGE_IMPORTS),
            (&p.dev_declared, EDGE_DEV_IMPORTS),
            (&p.build_declared, EDGE_BUILD_IMPORTS),
        ] {
            for d in deps {
                if d.starts_with("package:") && *d != p.id && g.nodes.contains_key(d) {
                    g.add_edge(&p.id, d, kind, CONF_CERTAIN, None);
                }
            }
        }
    }
}

fn resolve_call_path(
    path: &[String],
    own_pkg: &str,
    fmp: &str,
    crate_to_pkg: &HashMap<String, String>,
) -> Option<(String, Vec<String>)> {
    let first = path.first()?;
    if let Some(tp) = crate_to_pkg
        .get(first)
        .or_else(|| crate_to_pkg.get(&first.replace('-', "_")))
    {
        return Some((tp.clone(), path[1..].to_vec()));
    }
    if own_pkg.is_empty() {
        return None;
    }
    let mut base: Vec<String> = fmp
        .split("::")
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect();
    let mut rest: Vec<String> = path.to_vec();
    loop {
        match rest.first().map(|s| s.as_str()) {
            Some("crate") => {
                base = Vec::new();
                rest.remove(0);
            }
            Some("self") => {
                rest.remove(0);
            }
            Some("super") => {
                base.pop();
                rest.remove(0);
            }
            _ => break,
        }
    }
    if rest.is_empty() {
        return None;
    }
    Some((own_pkg.to_string(), rest))
}

fn resolve_crate_item(
    pkg: &str,
    rest: &[String],
    parsed: &BTreeMap<String, ParsedFile>,
    module_file: &HashMap<(String, String), String>,
    pkg_root_file: &HashMap<String, String>,
    mod_reexports: &HashMap<(String, String), String>,
    val_reexports: &HashMap<(String, String), (String, String)>,
) -> Option<(String, String)> {
    let first = rest.first()?;
    if rest.len() == 1 {
        if let Some(t) = val_reexports.get(&(pkg.to_string(), first.clone())) {
            return Some(t.clone());
        }
        if let Some(rf) = pkg_root_file.get(pkg) {
            if let Some(pf) = parsed.get(rf) {
                let free = pf.symbols.iter().find(|s| s.kind == "fn" && !s.in_impl && s.name == *first);
                let any = pf.symbols.iter().find(|s| s.kind == "fn" && s.name == *first);
                if let Some(s) = free.or(any) {
                    return Some((rf.clone(), s.qual.clone()));
                }
            }
        }
        return None;
    }
    for i in (1..rest.len()).rev() {
        let prefix = rest[..i].join("::");
        let mod_path = if module_file.contains_key(&(pkg.to_string(), prefix.clone())) {
            Some(prefix.clone())
        } else {
            mod_reexports.get(&(pkg.to_string(), prefix.clone())).cloned()
        };
        let mp = match mod_path {
            Some(m) => m,
            None => continue,
        };
        let f = match module_file.get(&(pkg.to_string(), mp.clone())) {
            Some(f) => f.clone(),
            None => continue,
        };
        if i + 1 != rest.len() {
            return None;
        }
        let item = &rest[i];
        if let Some(pf) = parsed.get(&f) {
            let free = pf.symbols.iter().find(|s| s.kind == "fn" && !s.in_impl && s.name == *item);
            let any = pf.symbols.iter().find(|s| s.kind == "fn" && s.name == *item);
            if let Some(s) = free.or(any) {
                return Some((f.clone(), s.qual.clone()));
            }
        }
        if let Some(t) = val_reexports.get(&(pkg.to_string(), format!("{mp}::{item}"))) {
            return Some(t.clone());
        }
        if let Some(t) = val_reexports.get(&(pkg.to_string(), format!("{prefix}::{item}"))) {
            return Some(t.clone());
        }
        return None;
    }
    None
}

fn rust_cross_file_target_ok(
    tf: &str,
    f: &str,
    qual: &str,
    parsed: &BTreeMap<String, ParsedFile>,
    file_pkg: &HashMap<String, String>,
    own_pkg: &str,
) -> bool {
    if tf == f {
        return true;
    }
    let Some(pf) = parsed.get(tf) else {
        return true;
    };
    let Some(s) = pf.symbols.iter().find(|s| s.qual == qual) else {
        return true;
    };
    if s.is_test || s.in_cfg_test {
        return false;
    }
    if tf.ends_with(".rs") && !own_pkg.is_empty() && !s.is_pub {
        let tp = file_pkg.get(tf).cloned().unwrap_or_default();
        if !tp.is_empty() && tp != own_pkg {
            return false;
        }
    }
    true
}

fn is_workspace_path(path: &[String], crate_to_pkg: &HashMap<String, String>) -> bool {
    let first = match path.first() {
        Some(f) => f,
        None => return false,
    };
    if path.len() < 2 {
        return false;
    }
    matches!(first.as_str(), "crate" | "self" | "super")
        || crate_to_pkg.contains_key(first.as_str())
        || crate_to_pkg.contains_key(first.replace('-', "_").as_str())
}

fn add_call_edges(
    g: &mut Graph,
    parsed: &BTreeMap<String, ParsedFile>,
    file_imports: &HashMap<String, Vec<String>>,
    file_pkg: &HashMap<String, String>,
    modules: &ModuleMaps,
    imports: &mut ImportMaps,
    ws_fn_names: &HashSet<String>,
    only: Option<&HashSet<String>>,
    changed_names: &HashSet<String>,
) -> HashMap<String, (u64, u64)> {
    let mut unresolved: HashMap<String, (u64, u64)> = HashMap::new();
    let mut test_crate_fallback: HashSet<(String, String)> = HashSet::new();
    for (f, pf) in parsed {
        let own_pkg = file_pkg.get(f).cloned().unwrap_or_default();
        let fmp = modules
            .file_modpath
            .get(f)
            .map(|v| v.1.clone())
            .unwrap_or_default();
        let mut by_name: HashMap<String, Vec<(String, bool)>> = HashMap::new();
        for s in &pf.symbols {
            if s.kind == "fn" {
                let id = if s.is_test {
                    format!("test:{f}::{}", s.qual)
                } else {
                    format!("symbol:{f}::{}", s.qual)
                };
                by_name
                    .entry(s.name.clone())
                    .or_default()
                    .push((id, s.in_impl));
            }
        }
        let mut use_bindings: Vec<(String, String, Vec<String>)> = Vec::new();
        for u in &pf.uses {
            if u.wildcard {
                continue;
            }
            let local = u
                .alias
                .clone()
                .or_else(|| u.segments.last().cloned())
                .unwrap_or_default();
            if local.is_empty() {
                continue;
            }
            if let Some((tp, rest)) = resolve_call_path(&u.segments, &own_pkg, &fmp, &modules.crate_to_pkg) {
                if !rest.is_empty() {
                    use_bindings.push((local, tp, rest));
                }
            }
        }
        for call in &pf.calls {
            if call.local_bound {
                continue;
            }
            if let Some(only) = only {
                if !only.contains(f) && !changed_names.contains(&call.callee) {
                    continue;
                }
            }
            let caller_id = if call.caller.is_empty() {
                format!("file:{f}")
            } else {
                let caller_symbol = format!("symbol:{f}::{}", call.caller);
                if g.nodes.contains_key(&caller_symbol) {
                    caller_symbol
                } else {
                    format!("test:{f}::{}", call.caller)
                }
            };
            let mut added = 0usize;
            if !call.method && call.path.len() >= 2 {
                if let Some((tp, rest)) = resolve_call_path(&call.path, &own_pkg, &fmp, &modules.crate_to_pkg) {
                    if tp != own_pkg && !own_pkg.is_empty() {
                        imports
                            .pkg_actual
                            .entry(own_pkg.clone())
                            .or_default()
                            .insert(tp.clone());
                    }
                    if let Some((tf, qual)) = resolve_crate_item(
                        &tp,
                        &rest,
                        parsed,
                        &modules.module_file,
                        &modules.pkg_root_file,
                        &modules.mod_reexports,
                        &modules.val_reexports,
                    ) {
                        if !rust_cross_file_target_ok(&tf, f, &qual, parsed, file_pkg, &own_pkg) {
                            added += 1;
                            continue;
                        }
                        let is_test = parsed
                            .get(&tf)
                            .and_then(|tpf| tpf.symbols.iter().find(|s| s.qual == qual))
                            .map(|s| s.is_test)
                            .unwrap_or(false);
                        let tid = if is_test {
                            format!("test:{tf}::{qual}")
                        } else {
                            format!("symbol:{tf}::{qual}")
                        };
                        if g.nodes.contains_key(&tid) {
                            match &call.reason {
                                Some(r) => g.add_edge(&caller_id, &tid, EDGE_CALLS, CONF_INFERRED, Some(r)),
                                None => g.add_edge(&caller_id, &tid, EDGE_CALLS, CONF_CERTAIN, None),
                            }
                            added += 1;
                        }
                    }
                }
            }
            if added == 0 && !call.method {
                let mut resolved: Vec<String> = Vec::new();
                for (local, tp, rest) in &use_bindings {
                    if local != &call.callee {
                        continue;
                    }
                    if let Some((tf, qual)) = resolve_crate_item(
                        tp,
                        rest,
                        parsed,
                        &modules.module_file,
                        &modules.pkg_root_file,
                        &modules.mod_reexports,
                        &modules.val_reexports,
                    ) {
                        if !rust_cross_file_target_ok(&tf, f, &qual, parsed, file_pkg, &own_pkg) {
                            continue;
                        }
                        let is_test = parsed
                            .get(&tf)
                            .and_then(|tpf| tpf.symbols.iter().find(|s| s.qual == qual))
                            .map(|s| s.is_test)
                            .unwrap_or(false);
                        let tid = if is_test {
                            format!("test:{tf}::{qual}")
                        } else {
                            format!("symbol:{tf}::{qual}")
                        };
                        if g.nodes.contains_key(&tid) && !resolved.contains(&tid) {
                            if *tp != own_pkg && !own_pkg.is_empty() {
                                imports
                                    .pkg_actual
                                    .entry(own_pkg.clone())
                                    .or_default()
                                    .insert(tp.clone());
                            }
                            resolved.push(tid);
                        }
                    }
                }
                match resolved.len() {
                    0 => {}
                    1 => match &call.reason {
                        Some(r) => g.add_edge(&caller_id, &resolved[0], EDGE_CALLS, CONF_INFERRED, Some(r)),
                        None => g.add_edge(&caller_id, &resolved[0], EDGE_CALLS, CONF_CERTAIN, None),
                    },
                    _ => {
                        for t in &resolved {
                            g.add_edge(&caller_id, t, EDGE_CALLS, CONF_INFERRED, Some("use-name-match"));
                        }
                    }
                }
                added += resolved.len();
            }
            if added == 0 {
                let empty: Vec<(String, bool)> = Vec::new();
                let candidates = by_name.get(&call.callee).unwrap_or(&empty);
                let filtered: Vec<&String> = if call.method {
                    candidates.iter().filter(|(_, m)| *m).map(|(id, _)| id).collect()
                } else {
                    candidates.iter().map(|(id, _)| id).collect()
                };
                match filtered.len() {
                    0 => {
                        let no_imports: Vec<String> = Vec::new();
                        let imported = file_imports.get(f).unwrap_or(&no_imports);
                        let mut cands: Vec<String> = Vec::new();
                        for tf in imported {
                            if let Some(tpf) = parsed.get(tf) {
                                for s2 in &tpf.symbols {
                                    if s2.kind == "fn"
                                        && s2.name == call.callee
                                        && (!call.method || s2.in_impl)
                                        && rust_cross_file_target_ok(tf, f, &s2.qual, parsed, file_pkg, &own_pkg)
                                    {
                                        let id = if s2.is_test {
                                            format!("test:{tf}::{}", s2.qual)
                                        } else {
                                            format!("symbol:{tf}::{}", s2.qual)
                                        };
                                        if !cands.contains(&id) {
                                            cands.push(id);
                                        }
                                    }
                                }
                            }
                        }
                        for c in &cands {
                            g.add_edge(
                                &caller_id,
                                c,
                                EDGE_CALLS,
                                CONF_INFERRED,
                                Some("imported-name-match"),
                            );
                        }
                        added += cands.len();
                    }
                    1 if !call.method => {
                        match &call.reason {
                            Some(r) => g.add_edge(&caller_id, filtered[0], EDGE_CALLS, CONF_INFERRED, Some(r)),
                            None => g.add_edge(&caller_id, filtered[0], EDGE_CALLS, CONF_CERTAIN, None),
                        }
                        added += 1;
                    }
                    _ => {
                        let reason = if call.method {
                            "method-name-match"
                        } else {
                            "name-match-ambiguous"
                        };
                        for c in filtered {
                            g.add_edge(&caller_id, c, EDGE_CALLS, CONF_INFERRED, Some(reason));
                            added += 1;
                        }
                    }
                }
            }
            if added == 0 {
                if caller_id.starts_with("test:") && !call.method && call.path.len() >= 2 {
                    if let Some((tp, _)) =
                        resolve_call_path(&call.path, &own_pkg, &fmp, &modules.crate_to_pkg)
                    {
                        if let Some(rf) = modules.pkg_root_file.get(&tp) {
                            let tid = format!("file:{rf}");
                            if g.nodes.contains_key(&tid)
                                && test_crate_fallback.insert((caller_id.clone(), tid.clone()))
                            {
                                g.add_edge(
                                    &caller_id,
                                    &tid,
                                    EDGE_TESTS,
                                    CONF_INFERRED,
                                    Some("crate-call-fallback"),
                                );
                            }
                        }
                    }
                }
                let entry = unresolved.entry(f.clone()).or_insert((0, 0));
                if is_workspace_path(&call.path, &modules.crate_to_pkg)
                    || (!call.method && ws_fn_names.contains(&call.callee))
                {
                    entry.0 += 1;
                } else {
                    entry.1 += 1;
                }
            }
        }
    }
    unresolved
}

fn add_test_edges(g: &mut Graph, parsed: &BTreeMap<String, ParsedFile>) {
    for (f, pf) in parsed {
        for s in &pf.symbols {
            if !s.is_test {
                continue;
            }
            let base = s
                .name
                .strip_prefix("test_")
                .map(|x| x.to_string())
                .or_else(|| s.name.strip_suffix("_test").map(|x| x.to_string()))
                .unwrap_or_else(|| s.name.clone());
            for s2 in &pf.symbols {
                if s2.kind == "fn" && !s2.is_test && s2.name == base {
                    g.add_edge(
                        &format!("test:{f}::{}", s.qual),
                        &format!("symbol:{f}::{}", s2.qual),
                        EDGE_TESTS,
                        CONF_INFERRED,
                        Some("name-match"),
                    );
                }
            }
        }
    }
}

fn add_doc_reference_edges(
    g: &mut Graph,
    root: &Path,
    disc: &Discovered,
    parsed: &BTreeMap<String, ParsedFile>,
    file_pkg: &HashMap<String, String>,
) -> Result<(), String> {
    let mut name_index: HashMap<String, Vec<String>> = HashMap::new();
    let mut name_files: HashMap<String, HashSet<String>> = HashMap::new();
    let file_of_id = |id: &str| -> String {
        let no_prefix = id.splitn(2, ':').nth(1).unwrap_or("");
        no_prefix.split("::").next().unwrap_or("").to_string()
    };
    for (f, pf) in parsed {
        for s in &pf.symbols {
            if s.name.len() >= 4 {
                let id = if s.is_test {
                    format!("test:{f}::{}", s.qual)
                } else {
                    format!("symbol:{f}::{}", s.qual)
                };
                name_index
                    .entry(s.name.to_lowercase())
                    .or_default()
                    .push(id.clone());
                name_files
                    .entry(s.name.to_lowercase())
                    .or_default()
                    .insert(file_of_id(&id));
            }
        }
    }
    for f in &disc.rust {
        let stem = Path::new(f)
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        if stem.len() >= 4 {
            name_index
                .entry(stem.to_lowercase())
                .or_default()
                .push(format!("file:{f}"));
        }
    }
    for d in &disc.docs {
        let text = std::fs::read_to_string(root.join(d)).map_err(|e| format!("read {d}: {e}"))?;
        let lower = text.to_lowercase();
        let mut by_name: BTreeSet<String> = BTreeSet::new();
        let mut by_path: BTreeSet<String> = BTreeSet::new();
        let doc_dir = Path::new(d)
            .parent()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();
        let mut scope: Option<HashSet<String>> = None;
        if !doc_dir.is_empty() {
            let prefix = format!("{doc_dir}/");
            let mut pkgs: HashSet<String> = HashSet::new();
            for f in disc.rust.iter().chain(disc.go.iter()).chain(disc.ts.iter()) {
                if f.starts_with(&prefix) {
                    if let Some(p) = file_pkg.get(f) {
                        if !p.is_empty() {
                            pkgs.insert(p.clone());
                        }
                    }
                }
            }
            if pkgs.len() == 1 {
                let pkg = pkgs.iter().next().unwrap();
                scope = Some(
                    disc.rust
                        .iter()
                        .chain(disc.go.iter())
                        .chain(disc.ts.iter())
                        .filter(|f| file_pkg.get(*f).map(|p| p == pkg).unwrap_or(false))
                        .map(|f| f.clone())
                        .collect(),
                );
            }
        }
        for token in text.split(|c: char| !(c.is_alphanumeric() || c == '_')) {
            let t = token.to_lowercase();
            if t.len() >= 4 {
                let common = name_files.get(&t).map(|s| s.len()).unwrap_or(0);
                if common > 5 {
                    continue;
                }
                if let Some(ids) = name_index.get(&t) {
                    for id in ids {
                        let f = file_of_id(id);
                        if let Some(s) = &scope {
                            if !s.contains(&f) {
                                continue;
                            }
                        }
                        by_name.insert(id.clone());
                    }
                }
            }
        }
        for f in &disc.rust {
            if lower.contains(&f.to_lowercase()) {
                by_path.insert(format!("file:{f}"));
            }
        }
        for t in by_name {
            g.add_edge(&format!("doc:{d}"), &t, EDGE_REFERENCES, CONF_INFERRED, Some("name-match"));
        }
        for t in by_path {
            g.add_edge(&format!("doc:{d}"), &t, EDGE_REFERENCES, CONF_INFERRED, Some("path-mention"));
        }
    }
    Ok(())
}

fn compute_package_drift(
    g: &mut Graph,
    manifests: &Manifests,
    pkg_actual: &HashMap<String, BTreeSet<String>>,
    pkg_externals: &HashMap<String, BTreeSet<String>>,
    file_externals: &HashMap<String, BTreeSet<String>>,
) {
    for p in manifests.packages.iter().chain(manifests.go_packages.iter()).chain(manifests.npm_packages.iter()) {
        let actual: Vec<String> = pkg_actual
            .get(&p.id)
            .map(|s| s.iter().cloned().collect())
            .unwrap_or_default();
        let declared_pkgs: Vec<String> = p
            .declared
            .iter()
            .filter(|d| d.starts_with("package:"))
            .cloned()
            .collect();
        let dev_or_build: Vec<String> = p
            .dev_declared
            .iter()
            .chain(p.build_declared.iter())
            .filter(|d| d.starts_with("package:"))
            .cloned()
            .collect();
        let mut drift = Vec::new();
        for d in &declared_pkgs {
            if !actual.contains(d) {
                drift.push(format!("declared-not-imported:{d}"));
            }
        }
        for a in &actual {
            if !declared_pkgs.contains(a) && !dev_or_build.contains(a) {
                drift.push(format!("undeclared:{a}"));
            }
        }
        if let Some(n) = g.nodes.get_mut(&p.id) {
            n.actual_deps = Some(actual);
            if !drift.is_empty() {
                n.drift = Some(drift);
            }
            if let Some(ext) = pkg_externals.get(&p.id) {
                let v: Vec<&String> = ext.iter().collect();
                n.extra.insert("external_deps".to_string(), json!(v));
            }
        }
    }
    let externals_by_file: HashMap<String, Vec<String>> = file_externals
        .iter()
        .map(|(k, v)| (k.clone(), v.iter().cloned().collect()))
        .collect();
    for (f, ext) in &externals_by_file {
        if let Some(n) = g.nodes.get_mut(&format!("file:{f}")) {
            n.extra.insert("external_imports".to_string(), json!(ext));
        }
    }
}

fn compute_cycles(g: &mut Graph, manifests: &Manifests, disc: &Discovered) {
    let pkg_ids: Vec<String> = manifests.packages.iter().chain(manifests.go_packages.iter()).chain(manifests.npm_packages.iter()).map(|p| p.id.clone()).collect();
    let pkg_adj = g.adjacency(EDGE_IMPORTS, &pkg_ids);
    g.cycles.package = tarjan_scc(&pkg_ids, &pkg_adj);
    let file_ids: Vec<String> = disc.rust.iter().chain(disc.go.iter()).chain(disc.ts.iter()).map(|f| format!("file:{f}")).collect();
    let file_set: HashSet<&String> = file_ids.iter().collect();
    let pkg_of = |id: &str| -> String {
        g.nodes
            .get(id)
            .and_then(|n| n.package.clone())
            .unwrap_or_default()
    };
    let mut file_adj: HashMap<String, Vec<String>> = HashMap::new();
    for e in &g.edges {
        if e.kind != EDGE_IMPORTS || !file_set.contains(&e.from) || !file_set.contains(&e.to) {
            continue;
        }
        let from_rust = disc.rust.iter().any(|f| e.from == format!("file:{f}"));
        let to_rust = disc.rust.iter().any(|f| e.to == format!("file:{f}"));
        if from_rust && to_rust {
            let fp = pkg_of(&e.from);
            if !fp.is_empty() && fp == pkg_of(&e.to) {
                continue;
            }
        }
        file_adj.entry(e.from.clone()).or_default().push(e.to.clone());
    }
    for v in file_adj.values_mut() {
        v.sort();
        v.dedup();
    }
    g.cycles.file = tarjan_scc(&file_ids, &file_adj);
}

fn write_outputs(
    g: &Graph,
    root: &Path,
    out_dir: &Path,
    disc: &Discovered,
    cochange: &[(String, String, u64)],
    vacuum: bool,
    abi_names: &[String],
) -> Result<(PathBuf, PathBuf), String> {
    std::fs::create_dir_all(out_dir).map_err(|e| format!("create {}: {e}", out_dir.display()))?;
    let graph_path = out_dir.join("graph.db");
    g.to_db_opts(&graph_path, vacuum).map_err(|e| format!("write graph: {e}"))?;
    {
        let conn = rusqlite::Connection::open(&graph_path).map_err(|e| format!("open {}: {e}", graph_path.display()))?;
        let pairs: Vec<Value> = cochange
            .iter()
            .map(|(a, b, c)| json!({"a": a, "b": b, "commits": c}))
            .collect();
        conn.execute(
            "INSERT OR REPLACE INTO meta(key, value) VALUES ('cochange', ?1)",
            rusqlite::params![serde_json::to_string(&pairs).map_err(|e| e.to_string())?],
        )
        .map_err(|e| format!("write cochange meta: {e}"))?;
        conn.execute(
            "INSERT OR REPLACE INTO meta(key, value) VALUES ('abi_names', ?1)",
            rusqlite::params![serde_json::to_string(abi_names).map_err(|e| e.to_string())?],
        )
        .map_err(|e| format!("write abi_names meta: {e}"))?;

    }
    let sources_dir = out_dir.join("sources");
    for f in disc.rust.iter().chain(disc.go.iter()).chain(disc.ts.iter()).chain(disc.docs.iter()) {
        let dest = sources_dir.join(f);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("create sources dir: {e}"))?;
        }
        std::fs::copy(root.join(f), &dest).map_err(|e| format!("copy {f}: {e}"))?;
    }
    Ok((graph_path, out_dir.to_path_buf()))
}

fn resolve_mod_file(file: &str, name: &str, all: &HashSet<String>, path_attr: Option<&str>) -> Option<String> {
    let p = Path::new(file);
    let dir = p.parent().map(path_to_string).unwrap_or_default();
    let stem = p
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let parent_name = p
        .parent()
        .and_then(|d| d.file_name())
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let is_crate_root = matches!(stem.as_str(), "lib" | "main" | "mod")
        || matches!(parent_name.as_str(), "bin" | "tests" | "benches" | "examples");
    let base = if is_crate_root {
        dir.clone()
    } else if dir.is_empty() {
        stem.clone()
    } else {
        format!("{dir}/{stem}")
    };
    if let Some(pa) = path_attr {
        let rel = normalize_rel(&format!("{base}/{pa}"));
        if all.contains(&rel) {
            return Some(rel);
        }
    }
    for cand in [format!("{base}/{name}.rs"), format!("{base}/{name}/mod.rs")] {
        let rel = normalize_rel(&cand);
        if all.contains(&rel) {
            return Some(rel);
        }
    }
    None
}

fn resolve_path_in_pkg(
    pkg: &str,
    rest: &[String],
    module_file: &HashMap<(String, String), String>,
    pkg_root_file: &HashMap<String, String>,
) -> Option<String> {
    for i in (0..=rest.len()).rev() {
        let key = rest[..i].join("::");
        if let Some(f) = module_file.get(&(pkg.to_string(), key)) {
            return Some(f.clone());
        }
    }
    pkg_root_file.get(pkg).cloned()
}

fn parent_mod(mp: &str) -> String {
    match mp.rfind("::") {
        Some(i) => mp[..i].to_string(),
        None => String::new(),
    }
}

fn attach_contains(g: &mut Graph, parent_id: &str, prefix: &str) {
    let prefix = prefix.trim_end_matches('/');
    let mut to_attach: Vec<String> = Vec::new();
    for n in g.nodes.values() {
        if let Some(p) = &n.path {
            if (p == prefix || p.starts_with(&format!("{prefix}/")))
                && g.contains_parent(&n.id).is_none()
            {
                to_attach.push(n.id.clone());
            }
        }
    }
    for id in to_attach {
        g.add_edge(parent_id, &id, EDGE_CONTAINS, CONF_CERTAIN, None);
    }
}
