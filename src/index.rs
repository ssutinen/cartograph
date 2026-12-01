use crate::churn;
use crate::config::{self};
use crate::manifest::{self};
use crate::model::*;
use crate::rustparse::{self, ParsedFile};
use crate::walk;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

pub struct IndexOutcome {
    pub graph: Graph,
    pub graph_path: PathBuf,
    pub out_dir: PathBuf,
    pub seconds: f64,
}

pub fn run(root: &Path, config_path: Option<&Path>, out_dir: &Path) -> Result<IndexOutcome, String> {
    let root = root
        .canonicalize()
        .map_err(|e| format!("root {}: {e}", root.display()))?;
    let cfg = match config_path {
        Some(p) => config::load_path(p)?,
        None => config::load(&root)?,
    };
    let t0 = Instant::now();
    let git = churn::git_info(&root);
    let churn = churn::churn_map(&root);
    let disc = walk::discover(&root, &cfg)?;
    let manifests = manifest::parse(&root, &disc)?;

    let repo_name = cfg
        .repo
        .name
        .clone()
        .or_else(|| root.file_name().map(|s| s.to_string_lossy().to_string()))
        .unwrap_or_else(|| "repo".to_string());
    let repo_id = format!("repo:{repo_name}");
    let mut g = Graph::new(
        RepoInfo {
            id: repo_id.clone(),
            name: repo_name,
            root: ".".to_string(),
            head: git.head.clone(),
            dirty: git.dirty,
        },
        crate::version(),
    );
    let mut repo_node = Node::new(&repo_id, KIND_REPO);
    repo_node.label = Some(repo_id.clone());
    g.add_node(repo_node);

    let mut pkg_workspace: HashMap<String, String> = HashMap::new();
    for ws in &manifests.workspaces {
        let mut n = Node::new(&ws.id, KIND_WORKSPACE);
        n.label = Some(format!("cargo workspace {}", ws.dir));
        n.path = Some(ws.dir.clone());
        g.add_node(n);
        g.add_edge(&repo_id, &ws.id, EDGE_CONTAINS, CONF_CERTAIN, None);
        for m in &ws.members {
            pkg_workspace.insert(m.clone(), ws.id.clone());
        }
    }
    let mut pkg_dirs: Vec<(String, String)> = Vec::new();
    for p in &manifests.packages {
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
        g.add_node(n);
        let parent = pkg_workspace
            .get(&p.id)
            .cloned()
            .unwrap_or_else(|| repo_id.clone());
        g.add_edge(&parent, &p.id, EDGE_CONTAINS, CONF_CERTAIN, None);
        pkg_dirs.push((p.dir.clone(), p.id.clone()));
    }
    for gm in &manifests.go_modules {
        let mut n = Node::new(&gm.id, KIND_WORKSPACE);
        n.label = Some(format!("go module {}", gm.module));
        n.path = Some(gm.dir.clone());
        g.add_node(n);
        g.add_edge(&repo_id, &gm.id, EDGE_CONTAINS, CONF_CERTAIN, None);
    }
    for dir in &manifests.npm_workspace_dirs {
        let wid = format!("workspace:npm:{dir}");
        let mut n = Node::new(&wid, KIND_WORKSPACE);
        n.label = Some(format!("npm workspace {dir}"));
        n.path = Some(dir.clone());
        g.add_node(n);
        g.add_edge(&repo_id, &wid, EDGE_CONTAINS, CONF_CERTAIN, None);
    }
    let all_packages: Vec<&manifest::Package> = manifests
        .packages
        .iter()
        .chain(manifests.go_packages.iter())
        .chain(manifests.npm_packages.iter())
        .collect();
    for p in &all_packages {
        if p.id.starts_with("package:") && g.nodes.contains_key(&p.id) {
            continue;
        }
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
        g.add_node(n);
        let parent = if p.id.starts_with("package:") && manifests.go_packages.iter().any(|g2| g2.id == p.id) {
            manifests.go_modules.iter().find(|m| p.dir == m.dir || p.dir.starts_with(&format!("{}/", m.dir))).map(|m| m.id.clone()).unwrap_or_else(|| repo_id.clone())
        } else if manifests.npm_packages.iter().any(|n2| n2.id == p.id) {
            manifests.npm_workspace_dirs.iter().find(|d| p.dir == **d || p.dir.starts_with(&format!("{d}/"))).map(|d| format!("workspace:npm:{d}")).unwrap_or_else(|| repo_id.clone())
        } else {
            pkg_workspace.get(&p.id).cloned().unwrap_or_else(|| repo_id.clone())
        };
        g.add_edge(&parent, &p.id, EDGE_CONTAINS, CONF_CERTAIN, None);
        pkg_dirs.push((p.dir.clone(), p.id.clone()));
    }
    pkg_dirs.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));

    let mut file_pkg: HashMap<String, String> = HashMap::new();
    for f in disc.rust.iter().chain(disc.go.iter()).chain(disc.ts.iter()) {
        let pkg = pkg_dirs
            .iter()
            .find(|(dir, _)| *dir == "." || f.starts_with(&format!("{dir}/")))
            .map(|(_, id)| id.clone());
        file_pkg.insert(f.clone(), pkg.unwrap_or_default());
    }

    let mut parsed: BTreeMap<String, ParsedFile> = BTreeMap::new();
    for f in &disc.rust {
        let src = std::fs::read(root.join(f)).map_err(|e| format!("read {f}: {e}"))?;
        parsed.insert(f.clone(), rustparse::parse_file(f, &src));
    }
    let (parsed_lang, lang_of) = crate::lang::parse_all(&root, &disc.go, &disc.ts)?;
    let mut all_parsed: BTreeMap<String, ParsedFile> = parsed.clone();
    for (k, v) in &parsed_lang {
        all_parsed.insert(k.clone(), ParsedFile {
            path: v.path.clone(),
            loc: v.loc,
            span: v.span,
            complexity: v.complexity,
            symbols: v.symbols.clone(),
            modules: Vec::new(),
            uses: v.uses.clone(),
            calls: v.calls.clone(),
            structs: v.structs.clone(),
            field_refs: v.field_refs.clone(),
            results: v.results.clone(),
        });
    }

    let all_rust: HashSet<String> = disc.rust.iter().cloned().collect();
    let mut module_file: HashMap<(String, String), String> = HashMap::new();
    let mut file_modpath: HashMap<String, (String, String)> = HashMap::new();
    let mut mod_node_of_file: HashMap<String, String> = HashMap::new();
    let mut pkg_root_file: HashMap<String, String> = HashMap::new();
    let mut crate_to_pkg: HashMap<String, String> = HashMap::new();
    for p in &manifests.packages {
        crate_to_pkg.insert(p.name.clone(), p.id.clone());
        crate_to_pkg.insert(p.name.replace('-', "_"), p.id.clone());
        let files: Vec<String> = disc
            .rust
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
        for (f, pf) in &parsed {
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

    let churn_of = |f: &str| -> Option<Churn> {
        churn
            .get(f)
            .map(|(c, d)| Churn {
                commits: *c,
                last_touch: d.clone(),
            })
    };

    for f in &disc.rust {
        let pf = &parsed[f];
        let id = format!("file:{f}");
        let mut n = Node::new(&id, KIND_FILE);
        n.label = Some(f.clone());
        n.path = Some(f.clone());
        n.language = Some("rust".to_string());
        n.loc = Some(pf.loc);
        n.span = Some((pf.span.0 as u64, pf.span.1 as u64));
        n.complexity = Some(pf.complexity);
        n.churn = churn_of(f);
        let pkg = file_pkg.get(f).cloned().filter(|p| !p.is_empty());
        n.package = pkg.clone();
        g.add_node(n);
        let parent = mod_node_of_file
            .get(f)
            .cloned()
            .or_else(|| pkg.clone())
            .unwrap_or_else(|| repo_id.clone());
        g.add_edge(&parent, &id, EDGE_CONTAINS, CONF_CERTAIN, None);
    }

    crate::lang::add_file_nodes(&mut g, &parsed_lang, &lang_of, &file_pkg, &churn, &repo_id);

    for (f, pf) in &parsed {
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
            n.churn = churn_of(f);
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

    for d in &disc.docs {
        let id = format!("doc:{d}");
        let mut n = Node::new(&id, KIND_DOC);
        n.label = Some(d.clone());
        n.path = Some(d.clone());
        n.language = Some("markdown".to_string());
        n.churn = churn_of(d);
        g.add_node(n);
        g.add_edge(&repo_id, &id, EDGE_CONTAINS, CONF_CERTAIN, None);
    }

    for c in &cfg.contracts {
        let id = format!("contract:{}", c.name);
        let mut n = Node::new(&id, KIND_CONTRACT);
        n.label = Some(c.name.clone());
        n.path = c.path.clone();
        g.add_node(n);
        g.add_edge(&repo_id, &id, EDGE_CONTAINS, CONF_CERTAIN, None);
        if let Some(p) = &c.path {
            attach_contains(&mut g, &id, p);
        }
    }
    for d in &cfg.deployables {
        let id = format!("deployable:{}", d.name);
        let mut n = Node::new(&id, KIND_DEPLOYABLE);
        n.label = Some(d.name.clone());
        n.path = d.path.clone();
        g.add_node(n);
        g.add_edge(&repo_id, &id, EDGE_CONTAINS, CONF_CERTAIN, None);
        for h in &d.hosts {
            g.add_edge(&id, h, EDGE_HOSTS, CONF_CERTAIN, None);
        }
        if let Some(p) = &d.path {
            attach_contains(&mut g, &id, p);
        }
    }
    for gen in &cfg.generated {
        let id = format!("generated:{}", gen.path);
        let mut n = Node::new(&id, KIND_GENERATED);
        n.label = Some(gen.path.clone());
        n.path = Some(gen.path.clone());
        g.add_node(n);
        g.add_edge(&repo_id, &id, EDGE_CONTAINS, CONF_CERTAIN, None);
        let rid = format!("recipe:{}", gen.recipe);
        if !g.nodes.contains_key(&rid) {
            let mut rn = Node::new(&rid, KIND_RECIPE);
            rn.label = Some(gen.recipe.clone());
            g.add_node(rn);
            g.add_edge(&repo_id, &rid, EDGE_CONTAINS, CONF_CERTAIN, None);
        }
        g.add_edge(&id, &rid, EDGE_GENERATED_BY, CONF_CERTAIN, None);
        attach_contains(&mut g, &id, &gen.path);
    }
    crate::lang::add_config_edges(&mut g, &root, &cfg.contracts, &cfg.deployables, &cfg.generated, &disc.ts)?;

    let mut file_imports: HashMap<String, Vec<String>> = HashMap::new();
    let mut pkg_actual: HashMap<String, BTreeSet<String>> = HashMap::new();
    let mut file_externals: HashMap<String, BTreeSet<String>> = HashMap::new();
    let mut pkg_externals: HashMap<String, BTreeSet<String>> = HashMap::new();

    for (f, pf) in &parsed {
        let (pkg, fmp) = file_modpath
            .get(f)
            .cloned()
            .unwrap_or_else(|| (file_pkg.get(f).cloned().unwrap_or_default(), String::new()));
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
                if let Some(target) = resolve_path_in_pkg(&pkg, &full, &module_file, &pkg_root_file) {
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
                if let Some(target) = resolve_path_in_pkg(tp, &rest, &module_file, &pkg_root_file) {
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
                    resolve_path_in_pkg(&pkg, &segs, &module_file, &pkg_root_file)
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

    {
        let mut externals_lang: HashMap<String, BTreeSet<String>> = HashMap::new();
        let ts_set: HashSet<String> = disc.ts.iter().cloned().collect();
        crate::lang::resolve_uses(&mut g, &parsed_lang, &file_pkg, &manifests.go_modules, &ts_set, &mut file_imports, &mut pkg_actual, &mut externals_lang);
        for (pkg, exts) in externals_lang {
            if let Some(n) = g.nodes.get_mut(&pkg) {
                let mut cur: Vec<String> = n.extra.get("external_deps").and_then(|v| v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())).unwrap_or_default();
                cur.extend(exts);
                cur.sort();
                cur.dedup();
                n.extra.insert("external_deps".to_string(), json!(cur));
            }
        }
        crate::lang::emit_calls(&mut g, &parsed_lang, &all_parsed, &file_imports);
    }

    for (f, pf) in &parsed {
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
        for call in &pf.calls {
            let caller_symbol = format!("symbol:{f}::{}", call.caller);
            let caller_id = if g.nodes.contains_key(&caller_symbol) {
                caller_symbol
            } else {
                format!("test:{f}::{}", call.caller)
            };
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
                    let imports = file_imports.get(f).unwrap_or(&no_imports);
                    let mut cands: Vec<String> = Vec::new();
                    for tf in imports {
                        if let Some(tpf) = parsed.get(tf) {
                            for s2 in &tpf.symbols {
                                if s2.kind == "fn"
                                    && s2.name == call.callee
                                    && (!call.method || s2.in_impl)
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
                    for c in cands {
                        g.add_edge(
                            &caller_id,
                            &c,
                            EDGE_CALLS,
                            CONF_INFERRED,
                            Some("imported-name-match"),
                        );
                    }
                }
                1 if !call.method => {
                    g.add_edge(&caller_id, filtered[0], EDGE_CALLS, CONF_CERTAIN, None);
                }
                _ => {
                    let reason = if call.method {
                        "method-name-match"
                    } else {
                        "name-match-ambiguous"
                    };
                    for c in filtered {
                        g.add_edge(&caller_id, c, EDGE_CALLS, CONF_INFERRED, Some(reason));
                    }
                }
            }
        }
    }

    for (f, pf) in &parsed {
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

    let mut name_index: HashMap<String, Vec<String>> = HashMap::new();
    for (f, pf) in &parsed {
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
                    .push(id);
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
        for token in text.split(|c: char| !(c.is_alphanumeric() || c == '_')) {
            let t = token.to_lowercase();
            if t.len() >= 4 {
                if let Some(ids) = name_index.get(&t) {
                    by_name.extend(ids.iter().cloned());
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
        let mut drift = Vec::new();
        for d in &declared_pkgs {
            if !actual.contains(d) {
                drift.push(format!("declared-not-imported:{d}"));
            }
        }
        for a in &actual {
            if !declared_pkgs.contains(a) {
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
        .into_iter()
        .map(|(k, v)| (k, v.into_iter().collect()))
        .collect();
    for (f, ext) in &externals_by_file {
        if let Some(n) = g.nodes.get_mut(&format!("file:{f}")) {
            n.extra.insert("external_imports".to_string(), json!(ext));
        }
    }

    let pkg_ids: Vec<String> = manifests.packages.iter().chain(manifests.go_packages.iter()).chain(manifests.npm_packages.iter()).map(|p| p.id.clone()).collect();
    let pkg_adj = g.adjacency(EDGE_IMPORTS, &pkg_ids);
    g.cycles.package = tarjan_scc(&pkg_ids, &pkg_adj);
    let file_ids: Vec<String> = disc.rust.iter().chain(disc.go.iter()).chain(disc.ts.iter()).map(|f| format!("file:{f}")).collect();
    let file_adj = g.adjacency(EDGE_IMPORTS, &file_ids);
    g.cycles.file = tarjan_scc(&file_ids, &file_adj);

    g.finalize_edges();
    g.compute_summaries();

    std::fs::create_dir_all(out_dir).map_err(|e| format!("create {}: {e}", out_dir.display()))?;
    let graph_path = out_dir.join("graph.db");
    g.to_db(&graph_path).map_err(|e| format!("write graph: {e}"))?;
    let sources_dir = out_dir.join("sources");
    for f in disc.rust.iter().chain(disc.go.iter()).chain(disc.ts.iter()).chain(disc.docs.iter()) {
        let dest = sources_dir.join(f);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("create sources dir: {e}"))?;
        }
        std::fs::copy(root.join(f), &dest).map_err(|e| format!("copy {f}: {e}"))?;
    }

    Ok(IndexOutcome {
        seconds: t0.elapsed().as_secs_f64(),
        graph: g,
        graph_path,
        out_dir: out_dir.to_path_buf(),
    })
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
