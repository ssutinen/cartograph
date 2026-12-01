use crate::lang::glob_match;
use crate::model::{normalize_rel, sorted_set};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

pub struct Package {
    pub id: String,
    pub name: String,
    pub dir: String,
    pub declared: Vec<String>,
    pub dev_declared: Vec<String>,
    pub build_declared: Vec<String>,
}

pub struct Workspace {
    pub id: String,
    pub dir: String,
    pub members: Vec<String>,
}

pub struct GoModule {
    pub id: String,
    pub dir: String,
    pub module: String,
    pub requires: Vec<String>,
}

pub struct Manifests {
    pub workspaces: Vec<Workspace>,
    pub packages: Vec<Package>,
    pub go_modules: Vec<GoModule>,
    pub go_packages: Vec<Package>,
    pub npm_packages: Vec<Package>,
    pub npm_workspace_dirs: Vec<String>,
}

struct RawPackage {
    name: String,
    dir: String,
    raw_deps: Vec<(String, Option<String>, bool)>,
    raw_dev: Vec<(String, Option<String>, bool)>,
    raw_build: Vec<(String, Option<String>, bool)>,
}

pub fn parse(root: &Path, disc: &crate::walk::Discovered) -> Result<Manifests, String> {
    let (packages, workspaces) = parse_cargo(root, disc)?;
    let (go_modules, go_packages) = parse_go(root, disc)?;
    let (npm_packages, npm_workspace_dirs) = parse_npm(root, disc, &packages, &go_packages)?;
    Ok(Manifests {
        workspaces,
        packages,
        go_modules,
        go_packages,
        npm_packages,
        npm_workspace_dirs,
    })
}

fn resolve_deps(
    raw: &[(String, Option<String>, bool)],
    rp_name: &str,
    dir_to_name: &BTreeMap<String, String>,
    ws_deps: &HashMap<String, Option<String>>,
) -> Vec<String> {
    let mut declared = Vec::new();
    for (name, path, workspace) in raw {
        let resolved = if let Some(p) = path {
            dir_to_name.get(p).cloned()
        } else if *workspace {
            ws_deps.get(name).cloned().flatten().and_then(|p| dir_to_name.get(&p).cloned())
        } else {
            None
        };
        match resolved {
            Some(dep_name) if dep_name != rp_name => declared.push(format!("package:{dep_name}")),
            _ => declared.push(format!("external:{name}")),
        }
    }
    sorted_set(&mut declared);
    declared
}

fn parse_cargo(root: &Path, disc: &crate::walk::Discovered) -> Result<(Vec<Package>, Vec<Workspace>), String> {
    let manifest_paths = &disc.manifests;
    let mut raw_pkgs: Vec<RawPackage> = Vec::new();
    let mut raw_ws: Vec<(String, Vec<String>)> = Vec::new();
    let mut ws_deps: HashMap<String, Option<String>> = HashMap::new();

    for rel in manifest_paths {
        let text = std::fs::read_to_string(root.join(rel))
            .map_err(|e| format!("read {}: {e}", rel))?;
        let v: toml::Value =
            toml::from_str(&text).map_err(|e| format!("parse {rel}: {e}"))?;
        let dir = normalize_rel(Path::new(rel).parent().map(crate::model::path_to_string).unwrap_or_else(|| ".".to_string()).as_str());
        if let Some(ws) = v.get("workspace") {
            if let Some(deps) = ws.get("dependencies") {
                if let Some(table) = deps.as_table() {
                    for (name, spec) in table {
                        let path = spec.get("path").and_then(|p| p.as_str()).map(|p| {
                            normalize_rel(&format!("{dir}/{p}"))
                        });
                        ws_deps.insert(name.clone(), path);
                    }
                }
            }
            let mut members = Vec::new();
            if let Some(m) = ws.get("members").and_then(|m| m.as_array()) {
                for member in m.iter().filter_map(|x| x.as_str()) {
                    for expanded in expand_glob(root, &dir, member) {
                        if manifest_paths.iter().any(|mp| mp == &format!("{expanded}/Cargo.toml")) {
                            members.push(expanded);
                        }
                    }
                }
            }
            raw_ws.push((dir.clone(), members));
        }
        if let Some(pkg) = v.get("package") {
            let name = pkg
                .get("name")
                .and_then(|n| n.as_str())
                .ok_or_else(|| format!("{rel}: [package] without name"))?
                .to_string();
            let mut raw_deps = Vec::new();
            let mut raw_dev = Vec::new();
            let mut raw_build = Vec::new();
            for section in ["dependencies", "dev-dependencies", "build-dependencies"] {
                let sink = match section {
                    "dev-dependencies" => &mut raw_dev,
                    "build-dependencies" => &mut raw_build,
                    _ => &mut raw_deps,
                };
                if let Some(deps) = v.get(section).and_then(|d| d.as_table()) {
                    for (name, spec) in deps {
                        let (path, workspace) = match spec {
                            toml::Value::String(_) => (None, false),
                            toml::Value::Table(t) => (
                                t.get("path").and_then(|p| p.as_str()).map(|p| {
                                    normalize_rel(&format!("{dir}/{p}"))
                                }),
                                t.get("workspace").and_then(|w| w.as_bool()).unwrap_or(false),
                            ),
                            _ => (None, false),
                        };
                        sink.push((name.clone(), path, workspace));
                    }
                }
            }
            raw_pkgs.push(RawPackage {
                name,
                dir: dir.clone(),
                raw_deps,
                raw_dev,
                raw_build,
            });
        }
    }

    let dir_to_name: BTreeMap<String, String> = raw_pkgs
        .iter()
        .map(|p| (p.dir.clone(), p.name.clone()))
        .collect();

    let mut packages = Vec::new();
    for rp in &raw_pkgs {
        let declared = resolve_deps(&rp.raw_deps, &rp.name, &dir_to_name, &ws_deps);
        let dev_declared = resolve_deps(&rp.raw_dev, &rp.name, &dir_to_name, &ws_deps);
        let build_declared = resolve_deps(&rp.raw_build, &rp.name, &dir_to_name, &ws_deps);
        packages.push(Package {
            id: format!("package:{}", rp.name),
            name: rp.name.clone(),
            dir: rp.dir.clone(),
            declared,
            dev_declared,
            build_declared,
        });
    }

    let mut workspaces = Vec::new();

    for (dir, member_dirs) in &raw_ws {
        let members: Vec<String> = member_dirs
            .iter()
            .filter_map(|d| dir_to_name.get(d).map(|n| format!("package:{n}")))
            .collect();
        let mut members = members;
        sorted_set(&mut members);
        let id = if dir == "." {
            "workspace:cargo:.".to_string()
        } else {
            format!("workspace:cargo:{dir}")
        };
        workspaces.push(Workspace {
            id,
            dir: dir.clone(),
            members,
        });
    }
    workspaces.sort_by(|a, b| a.id.cmp(&b.id));
    packages.sort_by(|a, b| a.id.cmp(&b.id));

    Ok((packages, workspaces))
}

fn parse_go(root: &Path, disc: &crate::walk::Discovered) -> Result<(Vec<GoModule>, Vec<Package>), String> {
    let mut go_modules: Vec<GoModule> = Vec::new();
    let mut go_packages: Vec<Package> = Vec::new();
    let mut go_pkg_dirs: BTreeMap<String, String> = BTreeMap::new();
    let go_module_covers = |gm_dir: &str, fdir: &str| -> bool {
        if gm_dir == "." || gm_dir.is_empty() {
            true
        } else {
            fdir == gm_dir || fdir.starts_with(&format!("{gm_dir}/"))
        }
    };
    for gm in &disc.go_mods {
        let text = std::fs::read_to_string(root.join(gm)).map_err(|e| format!("read {gm}: {e}"))?;
        let module = text
            .lines()
            .find_map(|l| l.trim().strip_prefix("module "))
            .map(|m| m.trim().to_string())
            .unwrap_or_default();
        let mut requires = Vec::new();
        let mut in_req = false;
        for line in text.lines() {
            let t = line.trim();
            if t.starts_with("require (") { in_req = true; continue; }
            if in_req && t == ")" { in_req = false; continue; }
            if in_req || t.starts_with("require ") {
                let spec = t.trim_start_matches("require ").trim();
                if let Some(path) = spec.split_whitespace().next() {
                    if !path.starts_with("//") {
                        requires.push(path.to_string());
                    }
                }
            }
        }
        let dir = normalize_rel(Path::new(gm).parent().map(crate::model::path_to_string).unwrap_or_else(|| ".".to_string()).as_str());
        let id = format!("workspace:go:{dir}");
        go_modules.push(GoModule { id, dir: dir.clone(), module: module.clone(), requires });
        for f in &disc.go {
            let fdir = normalize_rel(Path::new(f).parent().map(crate::model::path_to_string).unwrap_or_else(|| ".".to_string()).as_str());
            if go_module_covers(dir.as_str(), fdir.as_str()) {
                let pkg_id = if fdir == dir || fdir == "." { format!("package:{dir}") } else { format!("package:{fdir}") };
                go_pkg_dirs.entry(pkg_id).or_insert(fdir);
            }
        }
    }
    for (pkg_id, fdir) in &go_pkg_dirs {
        let gm = go_modules
            .iter()
            .filter(|m| go_module_covers(&m.dir, fdir))
            .max_by_key(|m| m.dir.len())
            .or_else(|| go_modules.first());
        let mut declared = Vec::new();
        if let Some(gm) = gm {
            for req in &gm.requires {
                if let Some(sub) = req.strip_prefix(&format!("{}/", gm.module)) {
                    let target_dir = if sub.is_empty() { gm.dir.clone() } else { normalize_rel(&format!("{}/{sub}", gm.dir)) };
                    let tid = if target_dir == gm.dir { format!("package:{}", gm.dir) } else { format!("package:{target_dir}") };
                    declared.push(tid);
                } else {
                    declared.push(format!("external:{req}"));
                }
            }
        }
        sorted_set(&mut declared);
        go_packages.push(Package {
            id: pkg_id.clone(),
            name: pkg_id.clone(),
            dir: fdir.clone(),
            declared,
            dev_declared: Vec::new(),
            build_declared: Vec::new(),
        });
    }
    go_packages.sort_by(|a, b| a.id.cmp(&b.id));

    Ok((go_modules, go_packages))
}

fn parse_npm(
    root: &Path,
    disc: &crate::walk::Discovered,
    cargo_packages: &[Package],
    go_packages: &[Package],
) -> Result<(Vec<Package>, Vec<String>), String> {
    let mut npm_packages: Vec<Package> = Vec::new();
    let mut npm_workspace_dirs: Vec<String> = Vec::new();
    for pj in &disc.npm {
        let text = std::fs::read_to_string(root.join(pj)).map_err(|e| format!("read {pj}: {e}"))?;
        let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| format!("parse {pj}: {e}"))?;
        let dir = normalize_rel(Path::new(pj).parent().map(crate::model::path_to_string).unwrap_or_else(|| ".".to_string()).as_str());
        let name = v.get("name").and_then(|n| n.as_str()).unwrap_or(&dir).to_string();
        let mut declared = Vec::new();
        for section in ["dependencies", "devDependencies"] {
            if let Some(deps) = v.get(section).and_then(|d| d.as_object()) {
                for (k, _) in deps {
                    declared.push(format!("external:{k}"));
                }
            }
        }
        sorted_set(&mut declared);
        let mut id = format!("package:{name}");
        if cargo_packages.iter().any(|p| p.id == id) || go_packages.iter().any(|p| p.id == id) {
            id = format!("package:npm:{name}");
        }
        npm_packages.push(Package {
            id,
            name,
            dir: dir.clone(),
            declared,
            dev_declared: Vec::new(),
            build_declared: Vec::new(),
        });
        if v.get("workspaces").is_some() {
            npm_workspace_dirs.push(dir);
        }
    }
    npm_packages.sort_by(|a, b| a.id.cmp(&b.id));

    Ok((npm_packages, npm_workspace_dirs))
}

fn expand_glob(root: &Path, base_dir: &str, pattern: &str) -> Vec<String> {
    let mut results: Vec<String> = vec![base_dir.to_string()];
    for comp in pattern.split('/') {
        let mut next = Vec::new();
        for cur in &results {
            if comp.contains('*') || comp.contains('?') {
                let dir = if cur == "." { root.to_path_buf() } else { root.join(cur) };
                if let Ok(rd) = std::fs::read_dir(&dir) {
                    for e in rd.flatten() {
                        let name = e.file_name().to_string_lossy().to_string();
                        if glob_match(comp, &name) {
                            next.push(if cur == "." { name } else { format!("{cur}/{name}") });
                        }
                    }
                }
            } else if comp.is_empty() || comp == "." {
                next.push(cur.clone());
            } else {
                next.push(if cur == "." { comp.to_string() } else { format!("{cur}/{comp}") });
            }
        }
        results = next;
    }
    results.into_iter().map(|r| normalize_rel(&r)).collect()
}
