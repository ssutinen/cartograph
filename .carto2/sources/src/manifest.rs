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

pub struct Manifests {
    pub workspaces: Vec<Workspace>,
    pub packages: Vec<Package>,
}

struct RawPackage {
    name: String,
    dir: String,
    raw_deps: Vec<(String, Option<String>, bool)>,
    raw_dev: Vec<(String, Option<String>, bool)>,
    raw_build: Vec<(String, Option<String>, bool)>,
}

pub fn parse(root: &Path, manifest_paths: &[String]) -> Result<Manifests, String> {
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

    Ok(Manifests { workspaces, packages })
}

fn glob_match(pat: &str, name: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    let n: Vec<char> = name.chars().collect();
    fn rec(p: &[char], n: &[char]) -> bool {
        if p.is_empty() {
            return n.is_empty();
        }
        match p[0] {
            '*' => {
                for i in 0..=n.len() {
                    if rec(&p[1..], &n[i..]) {
                        return true;
                    }
                }
                false
            }
            '?' => !n.is_empty() && rec(&p[1..], &n[1..]),
            c => !n.is_empty() && n[0] == c && rec(&p[1..], &n[1..]),
        }
    }
    rec(&p, &n)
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
