use crate::goparse;
use crate::model::*;
use crate::rustparse::{self, ParsedFile, Symbol};
use crate::tsparse;
use serde_json::json;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use tree_sitter::Node as TsNode;

pub fn text(node: TsNode, src: &[u8]) -> String {
    node.utf8_text(src).unwrap_or("").to_string()
}

pub fn qual(scope: &[String], name: &str) -> String {
    let mut parts = scope.to_vec();
    parts.push(name.to_string());
    parts.join("::")
}

pub fn signature_of(node: TsNode, src: &[u8], stop: &[char]) -> String {
    let raw = node.utf8_text(src).unwrap_or("");
    let cut = stop.iter().filter_map(|c| raw.find(*c)).min().unwrap_or(raw.len());
    let head = &raw[..cut];
    let collapsed: String = head.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed.chars().take(240).collect()
}

pub fn count_complexity(node: TsNode, src: &[u8], branch_kinds: &[&str], binary_kind: &str) -> u64 {
    let mut n = 0u64;
    if branch_kinds.contains(&node.kind()) {
        n += 1;
    } else if node.kind() == binary_kind {
        let t = node.utf8_text(src).unwrap_or("");
        if t.contains("&&") || t.contains("||") {
            n += 1;
        }
    }
    let mut c = node.walk();
    for ch in node.children(&mut c) {
        n += count_complexity(ch, src, branch_kinds, binary_kind);
    }
    n
}

pub fn add_symbol(
    symbols: &mut Vec<Symbol>,
    scope: &[String],
    src: &[u8],
    node: TsNode,
    kind: &str,
    name: String,
    in_impl: bool,
    is_test: bool,
    stop: &[char],
    branch_kinds: &[&str],
    binary_kind: &str,
) {
    let parent = scope.join("::");
    let is_pub = node
        .children(&mut node.walk())
        .any(|c| c.kind() == "visibility_modifier" && c.utf8_text(src).unwrap_or("").trim() == "pub");
    symbols.push(Symbol {
        span: (node.start_byte(), node.end_byte()),
        loc: (node.end_position().row - node.start_position().row + 1) as u64,
        complexity: 1 + count_complexity(node, src, branch_kinds, binary_kind),
        signature: signature_of(node, src, stop),
        qual: qual(scope, &name),
        name,
        kind: kind.to_string(),
        is_test,
        in_impl,
        parent,
        is_pub,
        in_cfg_test: false,
    });
}

pub fn parse_all(
    root: &Path,
    go: &[String],
    ts: &[String],
) -> Result<(BTreeMap<String, ParsedFile>, BTreeMap<String, String>), String> {
    parse_all_cached(root, go, ts, None)
}

pub fn parse_all_cached(
    root: &Path,
    go: &[String],
    ts: &[String],
    cache: Option<&Path>,
) -> Result<(BTreeMap<String, ParsedFile>, BTreeMap<String, String>), String> {
    let cached_parse = |cache: Option<&Path>, key: &str, src: &[u8], parse: &dyn Fn() -> ParsedFile| -> ParsedFile {
        let h = {
            use std::hash::{Hash, Hasher};
            let mut hh = std::collections::hash_map::DefaultHasher::new();
            src.hash(&mut hh);
            hh.finish()
        };
        if let Some(dir) = cache {
            let path = dir.join(format!("{}.json", {
                use std::hash::{Hash, Hasher};
                let mut hh = std::collections::hash_map::DefaultHasher::new();
                key.as_bytes().hash(&mut hh);
                hh.finish()
            }));
            if let Ok(text) = std::fs::read_to_string(&path) {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
                    if v["content_hash"].as_u64() == Some(h) && v["version"].as_u64() == Some(crate::index::PARSE_CACHE_VERSION) {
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
                serde_json::to_string(&serde_json::json!({"version": crate::index::PARSE_CACHE_VERSION, "content_hash": h, "parsed": pf})).unwrap_or_default(),
            );
            return pf;
        }
        parse()
    };
    let mut parsed: BTreeMap<String, ParsedFile> = BTreeMap::new();
    let mut lang_of: BTreeMap<String, String> = BTreeMap::new();
    let mut shared_results: HashMap<String, Vec<String>> = HashMap::new();
    for f in go {
        let src = std::fs::read(root.join(f)).map_err(|e| format!("read {f}: {e}"))?;
        let pf = cached_parse(cache, f, &src, &|| goparse::parse_go(f, &src));
        for (k, v) in pf.results.iter() {
            shared_results.insert(k.clone(), v.clone());
        }
        parsed.insert(f.clone(), pf);
        lang_of.insert(f.clone(), "go".to_string());
    }
    if !shared_results.is_empty() {
        let shared = std::sync::Arc::new(shared_results);
        for f in go {
            let src = std::fs::read(root.join(f)).map_err(|e| format!("read {f}: {e}"))?;
            parsed.insert(f.clone(), goparse::parse_go_shared(f, &src, &shared));
        }
    }
    for f in ts {
        let src = std::fs::read(root.join(f)).map_err(|e| format!("read {f}: {e}"))?;
        let (content, lang) = if f.ends_with(".svelte") {
            (tsparse::extract_svelte_scripts(&src), "svelte".to_string())
        } else {
            (src.clone(), "typescript".to_string())
        };
        let tsx = f.ends_with(".tsx") || f.ends_with(".svelte");
        let hash_src: &[u8] = if f.ends_with(".svelte") { &src } else { &content };
        let mut pf = cached_parse(cache, f, hash_src, &|| tsparse::parse_ts(f, &content, tsx));
        if f.ends_with(".svelte") {
            pf.calls.extend(tsparse::svelte_markup_calls(&src));
            pf.field_uses.extend(tsparse::svelte_markup_field_uses(&src));
        }
        parsed.insert(f.clone(), pf);
        lang_of.insert(f.clone(), lang);
    }
    Ok((parsed, lang_of))
}

pub fn add_file_nodes(
    g: &mut Graph,
    parsed: &BTreeMap<String, ParsedFile>,
    lang_of: &BTreeMap<String, String>,
    file_pkg: &HashMap<String, String>,
    churn: &HashMap<String, (u64, Option<String>)>,
    repo_id: &str,
) {
    for (f, pf) in parsed {
        let id = format!("file:{f}");
        let mut n = Node::new(&id, KIND_FILE);
        n.label = Some(f.clone());
        n.path = Some(f.clone());
        n.language = lang_of.get(f).cloned();
        n.loc = Some(pf.loc);
        n.span = Some((pf.span.0 as u64, pf.span.1 as u64));
        n.complexity = Some(pf.complexity);
        n.churn = churn.get(f).map(|(c, d)| Churn { commits: *c, last_touch: d.clone() });
        let pkg = file_pkg.get(f).cloned().filter(|p| !p.is_empty());
        n.package = pkg.clone();
        g.add_node(n);
        let parent = pkg.unwrap_or_else(|| repo_id.to_string());
        g.add_edge(&parent, &id, EDGE_CONTAINS, CONF_CERTAIN, None);
    }
    for (f, pf) in parsed {
        let file_id = format!("file:{f}");
        let pkg = file_pkg.get(f).cloned().filter(|p| !p.is_empty());
        for s in &pf.symbols {
let (sid, kind) = if s.is_test {
                (format!("test:{f}::{}", s.qual), KIND_TEST)
            } else {
                (format!("symbol:{f}::{}", s.qual), KIND_SYMBOL)
            };
            if g.nodes.contains_key(&sid) {
                continue;
            }
            let mut n = Node::new(&sid, kind);
            n.label = Some(s.name.clone());
            n.path = Some(f.clone());
            n.language = lang_of.get(f).cloned();
            n.loc = Some(s.loc);
            n.span = Some((s.span.0 as u64, s.span.1 as u64));
            n.signature = Some(s.signature.clone());
            n.symbol_kind = Some(s.kind.clone());
            n.complexity = Some(s.complexity);
            n.churn = churn.get(f).map(|(c, d)| Churn { commits: *c, last_touch: d.clone() });
            n.package = pkg.clone();
            g.add_node(n);
            let parent = if s.parent.is_empty() || !g.nodes.contains_key(&format!("symbol:{f}::{}", s.parent)) {
                file_id.clone()
            } else {
                format!("symbol:{f}::{}", s.parent)
            };
            g.add_edge(&parent, &sid, EDGE_CONTAINS, CONF_CERTAIN, None);
        }
    }
}

pub fn resolve_uses(
    g: &mut Graph,
    parsed: &BTreeMap<String, ParsedFile>,
    file_pkg: &HashMap<String, String>,
    go_modules: &[crate::manifest::GoModule],
    ts_files: &HashSet<String>,
    file_imports: &mut HashMap<String, Vec<String>>,
    pkg_actual: &mut HashMap<String, std::collections::BTreeSet<String>>,
    externals: &mut HashMap<String, std::collections::BTreeSet<String>>,
    aliases: &[crate::tsconfig::TsAlias],
) {
    for (f, pf) in parsed {
        let pkg = file_pkg.get(f).cloned().unwrap_or_default();
        for u in &pf.uses {
            let raw = &u.raw;
            let lang_is_go = f.ends_with(".go");
            if lang_is_go {
                let gm = go_modules
                    .iter()
                    .filter(|m| raw == &m.module || raw.starts_with(&format!("{}/", m.module)))
                    .max_by_key(|m| m.module.len());
                match gm {
                    Some(gm) => {
                        let sub = raw.strip_prefix(&gm.module).unwrap_or("").trim_start_matches('/');
                        let target_dir = if sub.is_empty() { gm.dir.clone() } else { normalize_rel(&format!("{}/{sub}", gm.dir)) };
                        let tid = if target_dir == gm.dir { format!("package:{}", gm.dir) } else { format!("package:{target_dir}") };
                        if tid != pkg && !pkg.is_empty() {
                            g.add_edge(&pkg, &tid, EDGE_IMPORTS, CONF_CERTAIN, None);
                            pkg_actual.entry(pkg.clone()).or_default().insert(tid.clone());
                        }
                        g.add_edge(&format!("file:{f}"), &tid, EDGE_IMPORTS, CONF_CERTAIN, None);
                        for tf in go_files_in_package(g, &tid) {
                            file_imports.entry(f.clone()).or_default().push(tf);
                        }
                    }
                    None => {
                        if !pkg.is_empty() {
                            externals.entry(pkg.clone()).or_default().insert(raw.clone());
                        }
                    }
                }
            } else {
                if let Some(target) = crate::tsconfig::resolve_ts_specifier(f, raw, ts_files, aliases) {
                    if target != *f {
                        g.add_edge(&format!("file:{f}"), &format!("file:{target}"), EDGE_IMPORTS, CONF_CERTAIN, None);
                        file_imports.entry(f.clone()).or_default().push(target);
                    }
                } else {
                    let root_seg = raw.split('/').next().unwrap_or("").to_string();
                    if !root_seg.is_empty() && !root_seg.starts_with('@') || raw.starts_with('@') {
                        if !pkg.is_empty() {
                            externals.entry(pkg.clone()).or_default().insert(root_seg.clone());
                        }
                    }
                }
            }
        }
    }
}

fn go_files_in_package(g: &Graph, pkg_id: &str) -> Vec<String> {
    g.nodes
        .values()
        .filter(|n| n.kind == KIND_FILE && n.package.as_deref() == Some(pkg_id) && n.path.as_deref().map(|p| p.ends_with(".go")).unwrap_or(false))
        .filter_map(|n| n.path.clone())
        .collect()
}

pub fn ts_import_binding_maps(
    parsed: &BTreeMap<String, ParsedFile>,
    ts_files: &HashSet<String>,
    aliases: &[crate::tsconfig::TsAlias],
) -> (HashMap<String, Vec<(String, String, String)>>, HashMap<String, Vec<(String, String)>>) {
    let mut names: HashMap<String, Vec<(String, String, String)>> = HashMap::new();
    let mut namespaces: HashMap<String, Vec<(String, String)>> = HashMap::new();
    for (f, pf) in parsed {
        for b in &pf.import_bindings {
            if let Some(target) = crate::tsconfig::resolve_ts_specifier(f, &b.source, ts_files, aliases) {
                if b.namespace {
                    namespaces.entry(f.clone()).or_default().push((b.local.clone(), target));
                } else {
                    let imported = b.imported.clone().unwrap_or_else(|| b.local.clone());
                    names.entry(f.clone()).or_default().push((b.local.clone(), imported, target));
                }
            }
        }
    }
    (names, namespaces)
}

pub struct TsFileExports {
    pub local: HashMap<String, String>,
    pub named_reexport: HashMap<String, (String, String)>,
    pub stars: Vec<String>,
    pub namespaces: HashMap<String, String>,
}

pub enum TsExportResolution {
    Found(String, String),
    Ambiguous(Vec<(String, String)>),
    NotFound,
}

pub fn ts_export_tables(
    parsed: &BTreeMap<String, ParsedFile>,
    ts_files: &HashSet<String>,
    aliases: &[crate::tsconfig::TsAlias],
) -> HashMap<String, TsFileExports> {
    let mut tables: HashMap<String, TsFileExports> = HashMap::new();
    for (f, pf) in parsed {
        let mut t = TsFileExports {
            local: HashMap::new(),
            named_reexport: HashMap::new(),
            stars: Vec::new(),
            namespaces: HashMap::new(),
        };
        for e in &pf.exports {
            if e.star {
                if let Some(src) = &e.source {
                    t.stars.push(src.clone());
                }
            } else if e.namespace {
                if let Some(src) = &e.source {
                    t.namespaces.insert(e.name.clone(), src.clone());
                }
            } else if let Some(src) = &e.source {
                let imported = e.imported.clone().unwrap_or_else(|| e.name.clone());
                t.named_reexport.insert(e.name.clone(), (src.clone(), imported));
            } else {
                let local = e.imported.clone().unwrap_or_else(|| e.name.clone());
                t.local.insert(e.name.clone(), local);
            }
        }
        tables.insert(f.clone(), t);
    }
    let _ = (ts_files, aliases);
    tables
}

pub fn resolve_ts_export(
    file: &str,
    name: &str,
    tables: &HashMap<String, TsFileExports>,
    parsed: &BTreeMap<String, ParsedFile>,
    ts_files: &HashSet<String>,
    aliases: &[crate::tsconfig::TsAlias],
) -> TsExportResolution {
    let mut visited: HashSet<(String, String)> = HashSet::new();
    resolve_ts_export_inner(file, name, tables, parsed, ts_files, aliases, &mut visited)
}

fn resolve_ts_export_inner(
    file: &str,
    name: &str,
    tables: &HashMap<String, TsFileExports>,
    parsed: &BTreeMap<String, ParsedFile>,
    ts_files: &HashSet<String>,
    aliases: &[crate::tsconfig::TsAlias],
    visited: &mut HashSet<(String, String)>,
) -> TsExportResolution {
    if !visited.insert((file.to_string(), name.to_string())) {
        return TsExportResolution::NotFound;
    }
    let result = resolve_ts_export_step(file, name, tables, parsed, ts_files, aliases, visited);
    visited.remove(&(file.to_string(), name.to_string()));
    result
}

fn resolve_ts_export_step(
    file: &str,
    name: &str,
    tables: &HashMap<String, TsFileExports>,
    parsed: &BTreeMap<String, ParsedFile>,
    ts_files: &HashSet<String>,
    aliases: &[crate::tsconfig::TsAlias],
    visited: &mut HashSet<(String, String)>,
) -> TsExportResolution {
    let ex = match tables.get(file) {
        Some(t) => t,
        None => return TsExportResolution::NotFound,
    };
    if let Some(local_name) = ex.local.get(name) {
        return TsExportResolution::Found(file.to_string(), local_name.clone());
    }
    if let Some(pf) = parsed.get(file) {
        if pf.symbols.iter().any(|s| s.name == name) {
            return TsExportResolution::Found(file.to_string(), name.to_string());
        }
    }
    if let Some((src_raw, imported)) = ex.named_reexport.get(name) {
        if let Some(tf) = crate::tsconfig::resolve_ts_specifier(file, src_raw, ts_files, aliases) {
            return resolve_ts_export_inner(&tf, imported, tables, parsed, ts_files, aliases, visited);
        }
        return TsExportResolution::NotFound;
    }
    let mut found: Vec<(String, String)> = Vec::new();
    for star_raw in &ex.stars {
        if name == "default" {
            continue;
        }
        if let Some(tf) = crate::tsconfig::resolve_ts_specifier(file, star_raw, ts_files, aliases) {
            match resolve_ts_export_inner(&tf, name, tables, parsed, ts_files, aliases, visited) {
                TsExportResolution::Found(f, n) => {
                    if !found.contains(&(f.clone(), n.clone())) {
                        found.push((f, n));
                    }
                }
                TsExportResolution::Ambiguous(v) => return TsExportResolution::Ambiguous(v),
                TsExportResolution::NotFound => {}
            }
        }
    }
    match found.len() {
        0 => TsExportResolution::NotFound,
        1 => TsExportResolution::Found(found[0].0.clone(), found[0].1.clone()),
        _ => TsExportResolution::Ambiguous(found),
    }
}

pub fn resolve_ts_import(from_file: &str, raw: &str, ts_files: &HashSet<String>) -> Option<String> {
    let dir = Path::new(from_file).parent().map(path_to_string).unwrap_or_default();
    let base = if dir.is_empty() { normalize_rel(raw) } else { normalize_rel(&format!("{dir}/{raw}")) };
    let stem = base.trim_end_matches(".js").trim_end_matches(".mjs").trim_end_matches(".ts").trim_end_matches(".tsx");
    let mut candidates = vec![format!("{base}.ts"), format!("{base}.svelte"), format!("{base}.js"), format!("{base}.tsx"), format!("{stem}.ts"), format!("{stem}.svelte"), format!("{base}/index.ts"), format!("{base}/index.svelte")];
    candidates.push(base.clone());
    for c in candidates {
        if ts_files.contains(&c) {
            return Some(c);
        }
    }
    None
}

fn normalize_go_type(ty: &str) -> String {
    let t = ty.trim().trim_start_matches('*').trim();
    t.rsplit('.').next().unwrap_or(t).to_string()
}

enum ReceiverTy {
    Local(String),
    External(String),
    Unknown,
}

fn resolve_receiver_type(
    call: &crate::rustparse::CallSite,
    structs: &HashMap<String, HashMap<String, String>>,
) -> ReceiverTy {
    if call.receiver.is_empty() || call.base_ty.is_empty() {
        return ReceiverTy::Unknown;
    }
    let parts: Vec<&str> = call.receiver.split('.').collect();
    let base_ty = normalize_go_type(&call.base_ty);
    match parts.len() {
        1 => {
            if call.base_ty.contains('.') {
                ReceiverTy::External(String::new())
            } else {
                ReceiverTy::Local(base_ty)
            }
        }
        2 => match structs.get(&base_ty).and_then(|fields| fields.get(parts[1])) {
            Some(t) if t.contains('.') => ReceiverTy::External(parts[1].to_string()),
            Some(t) => ReceiverTy::Local(normalize_go_type(t)),
            None => ReceiverTy::Unknown,
        },
        _ => ReceiverTy::Unknown,
    }
}

fn lookup_through_exports(
    tf: &str,
    name: &str,
    ts_exports: &HashMap<String, TsFileExports>,
    all_parsed: &BTreeMap<String, ParsedFile>,
    ts_files: &HashSet<String>,
    aliases: &[crate::tsconfig::TsAlias],
) -> Option<TsExportResolution> {
    if let Some(pf) = all_parsed.get(tf) {
        if pf.symbols.iter().any(|s| s.name == name) {
            return None;
        }
    }
    Some(resolve_ts_export(tf, name, ts_exports, all_parsed, ts_files, aliases))
}

pub fn emit_calls(
    g: &mut Graph,
    parsed: &BTreeMap<String, ParsedFile>,
    all_parsed: &BTreeMap<String, ParsedFile>,
    file_imports: &HashMap<String, Vec<String>>,
    file_pkg: &HashMap<String, String>,
    ws_fn_names: &HashSet<String>,
    ts_name_imports: &HashMap<String, Vec<(String, String, String)>>,
    ts_ns_imports: &HashMap<String, Vec<(String, String)>>,
    ts_exports: &HashMap<String, TsFileExports>,
    ts_files: &HashSet<String>,
    aliases: &[crate::tsconfig::TsAlias],
) -> HashMap<String, (u64, u64)> {
    let mut unresolved: HashMap<String, (u64, u64)> = HashMap::new();
    let mut go_pkg_fns: HashMap<String, HashMap<String, Vec<(String, bool)>>> = HashMap::new();
    for (f, pf) in parsed {
        if !f.ends_with(".go") {
            continue;
        }
        let pkg = file_pkg.get(f).cloned().unwrap_or_default();
        if pkg.is_empty() {
            continue;
        }
        for s in &pf.symbols {
            if s.kind == "fn" {
                let id = if s.is_test {
                    format!("test:{f}::{}", s.qual)
                } else {
                    format!("symbol:{f}::{}", s.qual)
                };
                go_pkg_fns
                    .entry(pkg.clone())
                    .or_default()
                    .entry(s.name.clone())
                    .or_default()
                    .push((id, s.is_test));
            }
        }
    }
    let mut type_methods: HashMap<String, HashMap<String, Vec<String>>> = HashMap::new();
    let mut structs: HashMap<String, HashMap<String, String>> = HashMap::new();
    let mut field_refs: HashMap<String, Vec<String>> = HashMap::new();
    for pf in all_parsed.values() {
        for (tn, fields) in &pf.structs {
            structs.entry(tn.clone()).or_default().extend(fields.clone());
        }
        for (k, names) in &pf.field_refs {
            let entry = field_refs.entry(k.clone()).or_default();
            for n in names {
                if !entry.contains(n) {
                    entry.push(n.clone());
                }
            }
        }
        for s in &pf.symbols {
            if s.kind == "fn" && s.in_impl {
                let parts: Vec<&str> = s.qual.split("::").collect();
                if parts.len() >= 2 {
                    type_methods
                        .entry(parts[parts.len() - 2].to_string())
                        .or_default()
                        .entry(s.name.clone())
                        .or_default()
                        .push(format!("symbol:{}::{}", pf.path, s.qual));
                }
            }
        }
    }
    for (f, pf) in parsed {
        let mut by_name: HashMap<String, Vec<(String, bool)>> = HashMap::new();
        for s in &pf.symbols {
            if s.kind == "fn" {
                let id = if s.is_test {
                    format!("test:{f}::{}", s.qual)
                } else {
                    format!("symbol:{f}::{}", s.qual)
                };
                by_name.entry(s.name.clone()).or_default().push((id, s.in_impl));
            }
        }
        for call in &pf.calls {
            if call.local_bound {
                continue;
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
            if !g.nodes.contains_key(&caller_id) {
                continue;
            }
            let mut added = 0usize;
            if call.method {
                match resolve_receiver_type(call, &structs) {
                    ReceiverTy::Local(rty) => {
                        if let Some(ids) = type_methods.get(&rty).and_then(|m| m.get(&call.callee)) {
                            for c in ids {
                                g.add_edge(&caller_id, c, EDGE_CALLS, CONF_INFERRED, Some("receiver-type-match"));
                                added += 1;
                            }
                        }
                        if added == 0 {
                            let e = unresolved.entry(f.clone()).or_insert((0, 0));
                            if !call.method && ws_fn_names.contains(&call.callee) {
                                e.0 += 1;
                            } else {
                                e.1 += 1;
                            }
                        }
                        continue;
                    }
                    ReceiverTy::External(field) => {
                        let owner = normalize_go_type(&call.base_ty);
                        if let Some(names) = field_refs.get(&format!("{}.{}", owner, field)) {
                            if let Some(by_method) = type_methods.get(&owner) {
                                for name in names {
                                    if let Some(ids) = by_method.get(name) {
                                        for c in ids {
                                            g.add_edge(&caller_id, c, EDGE_CALLS, CONF_INFERRED, Some("field-assignment-match"));
                                            added += 1;
                                        }
                                    }
                                }
                            }
                        }
                        if added == 0 {
                            let e = unresolved.entry(f.clone()).or_insert((0, 0));
                            if !call.method && ws_fn_names.contains(&call.callee) {
                                e.0 += 1;
                            } else {
                                e.1 += 1;
                            }
                        }
                        continue;
                    }
                    ReceiverTy::Unknown => {}
                }
            }
            let empty: Vec<(String, bool)> = Vec::new();
            let candidates = by_name.get(&call.callee).unwrap_or(&empty);
            let filtered: Vec<&String> = if call.method {
                candidates.iter().filter(|(_, m)| *m).map(|(id, _)| id).collect()
            } else {
                candidates.iter().map(|(id, _)| id).collect()
            };
            match filtered.len() {
                0 => {
                    if !call.method && f.ends_with(".go") {
                        let pkg = file_pkg.get(f).cloned().unwrap_or_default();
                        let is_test_file = f.ends_with("_test.go");
                        if let Some(byn) = go_pkg_fns.get(&pkg).and_then(|m| m.get(&call.callee)) {
                            let cands: Vec<&String> =
                                byn.iter().filter(|(_, t)| is_test_file || !t).map(|(id, _)| id).collect();
                            match cands.len() {
                                0 => {}
                                1 => {
                                    g.add_edge(&caller_id, cands[0], EDGE_CALLS, CONF_CERTAIN, None);
                                    added += 1;
                                }
                                _ => {
                                    for c in cands {
                                        g.add_edge(&caller_id, c, EDGE_CALLS, CONF_INFERRED, Some("package-name-match"));
                                        added += 1;
                                    }
                                }
                            }
                        }
                    }
                    if added == 0 {
                        let no_imports: Vec<String> = Vec::new();
                        let imports = file_imports.get(f).unwrap_or(&no_imports);
                        let empty_names: Vec<(String, String, String)> = Vec::new();
                        let empty_ns: Vec<(String, String)> = Vec::new();
                        let is_go = f.ends_with(".go");
                        let name_bindings = ts_name_imports.get(f).unwrap_or(&empty_names);
                        let ns_bindings = ts_ns_imports.get(f).unwrap_or(&empty_ns);
                        let mut cands: Vec<String> = Vec::new();
                        let mut certain = false;
                        let mut ambiguous = false;
                        for tf in imports {
                            let bound_name = if is_go {
                                call.callee.clone()
                            } else if call.method {
                                call.callee.clone()
                            } else {
                                name_bindings
                                    .iter()
                                    .find(|(l, _, t)| l == &call.callee && t == tf)
                                    .map(|(_, imp, _)| imp.clone())
                                    .unwrap_or_else(|| call.callee.clone())
                            };
                            let allowed = if is_go {
                                true
                            } else if call.method {
                                ns_bindings.iter().any(|(l, t)| l == &call.receiver && t == tf)
                            } else {
                                let ok = name_bindings.iter().any(|(l, _, t)| l == &call.callee && t == tf);
                                if ok {
                                    certain = true;
                                }
                                ok
                            };
                            if !allowed {
                                continue;
                            }
                            if let Some(tpf) = all_parsed.get(tf) {
                                for s2 in &tpf.symbols {
                                    if s2.kind == "fn" && s2.name == bound_name {
                                        let id = format!("symbol:{tf}::{}", s2.qual);
                                        if !cands.contains(&id) {
                                            cands.push(id);
                                        }
                                    }
                                }
                            }
                            if is_go {
                                continue;
                            }
                            if let Some(res) = lookup_through_exports(
                                tf,
                                &bound_name,
                                ts_exports,
                                all_parsed,
                                ts_files,
                                aliases,
                            ) {
                                match res {
                                    TsExportResolution::Found(f2, n2) => {
                                        if let Some(tpf) = all_parsed.get(&f2) {
                                            for s2 in &tpf.symbols {
                                                if s2.kind == "fn" && s2.name == n2 {
                                                    let id = format!("symbol:{f2}::{}", s2.qual);
                                                    if !cands.contains(&id) {
                                                        cands.push(id);
                                                    }
                                                }
                                            }
                                        }
                                        certain = true;
                                    }
                                    TsExportResolution::Ambiguous(v) => {
                                        ambiguous = true;
                                        for (f2, n2) in v {
                                            if let Some(tpf) = all_parsed.get(&f2) {
                                                for s2 in &tpf.symbols {
                                                    if s2.kind == "fn" && s2.name == n2 {
                                                        let id = format!("symbol:{f2}::{}", s2.qual);
                                                        if !cands.contains(&id) {
                                                            cands.push(id);
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    TsExportResolution::NotFound => {}
                                }
                            }
                        }
                        if cands.len() == 1 && certain && !call.method {
                            g.add_edge(&caller_id, &cands[0], EDGE_CALLS, CONF_CERTAIN, None);
                        } else {
                            let reason = if ambiguous { "ambiguous-reexport" } else { "imported-name-match" };
                            for c in &cands {
                                g.add_edge(&caller_id, c, EDGE_CALLS, CONF_INFERRED, Some(reason));
                            }
                        }
                        added += cands.len();
                    }
                }
                1 if !call.method => {
                    g.add_edge(&caller_id, filtered[0], EDGE_CALLS, CONF_CERTAIN, None);
                    added += 1;
                }
                _ => {
                    let reason = if call.method { "method-name-match" } else { "name-match-ambiguous" };
                    for c in filtered {
                        g.add_edge(&caller_id, c, EDGE_CALLS, CONF_INFERRED, Some(reason));
                        added += 1;
                    }
                }
            }
            if added == 0 {
                let e = unresolved.entry(f.clone()).or_insert((0, 0));
                if !call.method && ws_fn_names.contains(&call.callee) {
                    e.0 += 1;
                } else {
                    e.1 += 1;
                }
            }
        }
    }
    let mut fns_by_name: HashMap<String, Vec<String>> = HashMap::new();
    for (f, pf) in parsed {
        for s in &pf.symbols {
            if s.kind == "fn" && !s.is_test {
                fns_by_name
                    .entry(s.name.clone())
                    .or_default()
                    .push(format!("symbol:{f}::{}", s.qual));
            }
        }
    }
    for (f, pf) in parsed {
        for s in &pf.symbols {
            if !s.is_test {
                continue;
            }
            let base = s
                .name
                .strip_prefix("Test")
                .map(|x| x.to_string())
                .unwrap_or_else(|| s.name.clone());
            let mut targets: Vec<String> = fns_by_name.get(&base).cloned().unwrap_or_default();
            if targets.is_empty() {
                let base_lc = base.to_lowercase();
                let mut best: Option<(&String, &Vec<String>)> = None;
                for (name, ids) in &fns_by_name {
                    if name.len() >= 3 && base_lc.starts_with(&name.to_lowercase()) {
                        if best.map(|(n, _)| name.len() > n.len()).unwrap_or(true) {
                            best = Some((name, ids));
                        }
                    }
                }
                if let Some((_, ids)) = best {
                    targets.extend(ids.clone());
                }
            }
            for t in targets {
                g.add_edge(
                    &format!("test:{f}::{}", s.qual),
                    &t,
                    EDGE_TESTS,
                    CONF_INFERRED,
                    Some("name-match"),
                );
            }
        }
    }
    unresolved
}

pub fn glob_match(pat: &str, name: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    let n: Vec<char> = name.chars().collect();
    fn rec(p: &[char], n: &[char]) -> bool {
        if p.is_empty() {
            return n.is_empty();
        }
        match p[0] {
            '*' => (0..=n.len()).any(|i| rec(&p[1..], &n[i..])),
            '?' => !n.is_empty() && rec(&p[1..], &n[1..]),
            c => !n.is_empty() && n[0] == c && rec(&p[1..], &n[1..]),
        }
    }
    rec(&p, &n)
}

pub fn add_config_edges(
    g: &mut Graph,
    root: &Path,
    contracts: &[crate::config::ContractCfg],
    deployables: &[crate::config::DeployableCfg],
    generated: &[crate::config::GeneratedCfg],
    ts_files: &[String],
) -> Result<(), String> {
    for c in contracts {
        let cid = format!("contract:{}", c.name);
        for pat in &c.implemented_by {
            let pkg_ids: Vec<String> = g
                .nodes
                .values()
                .filter(|n| n.kind == KIND_PACKAGE)
                .map(|n| n.id.clone())
                .collect();
            for id in pkg_ids {
                let short = id.trim_start_matches("package:").trim_start_matches("npm:");
                if glob_match(pat, short) {
                    g.add_edge(&id, &cid, EDGE_IMPLEMENTS, CONF_CERTAIN, None);
                }
            }
        }
    }
    for d in deployables {
        let did = format!("deployable:{}", d.name);
        if let Some(p) = &d.path {
            let caps_file = root.join(p).join("capabilities.json");
            if caps_file.exists() {
                if let Ok(text) = std::fs::read_to_string(&caps_file) {
                    if let Ok(serde_json::Value::Array(items)) = serde_json::from_str::<serde_json::Value>(&text) {
                        for item in items.iter().filter_map(|i| i.as_str()) {
                            let target = format!("package:cap-{item}");
                            if g.nodes.contains_key(&target) {
                                g.add_edge(&did, &target, EDGE_HOSTS, CONF_CERTAIN, Some("capabilities.json"));
                            }
                        }
                    }
                }
            }
        }
    }
    for gen in generated {
        let gid = format!("generated:{}", gen.path);
        for alias in &gen.aliases {
            for f in ts_files {
                let text = std::fs::read_to_string(root.join(f)).unwrap_or_default();
                if text.contains(alias.as_str()) {
                    g.add_edge(&format!("file:{f}"), &gid, EDGE_LOADS, CONF_INFERRED, Some("path-mention"));
                }
            }
        }
    }
    let _ = json!({});
    Ok(())
}

pub fn rust_parse(path: &str, src: &[u8]) -> ParsedFile {
    rustparse::parse_file(path, src)
}

fn lang_family_of(path: &str) -> &'static str {
    if path.ends_with(".rs") {
        "rust"
    } else if path.ends_with(".go") {
        "go"
    } else {
        "ts"
    }
}

pub fn add_field_nodes_and_edges(
    g: &mut Graph,
    parsed: &BTreeMap<String, ParsedFile>,
    file_pkg: &HashMap<String, String>,
) {
    let mut field_index: HashMap<(String, String), Vec<String>> = HashMap::new();
    let mut type_files: HashMap<String, Vec<String>> = HashMap::new();
    for (f, pf) in parsed {
        for (tn, fields) in &pf.structs {
            type_files.entry(tn.clone()).or_default().push(f.clone());
            for (field, ty) in fields {
                let id = format!("symbol:{f}::{tn}::{field}");
                if !g.nodes.contains_key(&id) {
                    let mut n = Node::new(&id, KIND_SYMBOL);
                    n.label = Some(field.clone());
                    n.path = Some(f.clone());
                    n.symbol_kind = Some("field".to_string());
                    n.signature = Some(format!("{tn}::{field}: {ty}"));
                    n.package = file_pkg.get(f).cloned().filter(|p| !p.is_empty());
                    g.add_node(n);
                    let parent = if g.nodes.contains_key(&format!("symbol:{f}::{tn}")) {
                        format!("symbol:{f}::{tn}")
                    } else {
                        format!("file:{f}")
                    };
                    g.add_edge(&parent, &id, EDGE_CONTAINS, CONF_CERTAIN, None);
                }
                field_index
                    .entry((tn.clone(), field.clone()))
                    .or_default()
                    .push(f.clone());
            }
        }
    }
    let mut by_field: HashMap<String, Vec<(String, String)>> = HashMap::new();
    for ((tn, field), files) in &field_index {
        for f in files {
            by_field.entry(field.clone()).or_default().push((tn.clone(), f.clone()));
        }
    }
    let mut ambiguous_counts: HashMap<(String, String), u64> = HashMap::new();
    for (f, pf) in parsed {
        let fam = lang_family_of(f);
        for fu in &pf.field_uses {
            let caller_id = if fu.caller.is_empty() {
                format!("file:{f}")
            } else {
                let s = format!("symbol:{f}::{}", fu.caller);
                if g.nodes.contains_key(&s) { s } else { format!("test:{f}::{}", fu.caller) }
            };
            if !g.nodes.contains_key(&caller_id) {
                continue;
            }
            let mut targets: Vec<(String, String)> = Vec::new();
            if !fu.type_name.is_empty() {
                if let Some(files) = type_files.get(&fu.type_name) {
                    for tf in files {
                        if lang_family_of(tf) == fam
                            && field_index.contains_key(&(fu.type_name.clone(), fu.field.clone()))
                        {
                            targets.push((fu.type_name.clone(), tf.clone()));
                        }
                    }
                }
            } else if let Some(list) = by_field.get(&fu.field) {
                targets = list
                    .iter()
                    .filter(|(_, tf)| lang_family_of(tf) == fam)
                    .cloned()
                    .collect();
            }
            targets.sort();
            targets.dedup();
            let kind = if fu.write { EDGE_CONSTRUCTS } else { EDGE_READS };
            match targets.len() {
                0 => {}
                1 => {
                    let (tn, tf) = &targets[0];
                    let tid = format!("symbol:{tf}::{tn}::{}", fu.field);
                    if g.nodes.contains_key(&tid) {
                        if tf == f {
                            g.add_edge(&caller_id, &tid, kind, CONF_CERTAIN, None);
                        } else {
                            g.add_edge(&caller_id, &tid, kind, CONF_INFERRED, Some("field-type-match"));
                        }
                    }
                }
                _ => {
                    let counter = if fu.write { "ambiguous_writes" } else { "ambiguous_reads" };
                    for (tn, tf) in &targets {
                        let tid = format!("symbol:{tf}::{tn}::{}", fu.field);
                        if g.nodes.contains_key(&tid) {
                            *ambiguous_counts.entry((tid, counter.to_string())).or_insert(0) += 1;
                        }
                    }
                }
            }
        }
    }
    for ((tid, counter), count) in ambiguous_counts {
        if let Some(n) = g.nodes.get_mut(&tid) {
            n.extra.insert(counter, json!(count));
        }
    }
}


