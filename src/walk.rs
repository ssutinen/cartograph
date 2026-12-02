use crate::config::{self, CartoConfig};
use std::collections::BTreeMap;
use std::path::Path;

pub struct Discovered {
    pub rust: Vec<String>,
    pub go: Vec<String>,
    pub ts: Vec<String>,
    pub docs: Vec<String>,
    pub manifests: Vec<String>,
    pub go_mods: Vec<String>,
    pub npm: Vec<String>,
    pub skipped: BTreeMap<String, u64>,
}

const HARD_SKIP_COMPONENTS: [&str; 4] = [".git", "target", "node_modules", ".carto"];

pub fn is_ignored_pub(rel: &str, cfg: &CartoConfig) -> bool {
    is_ignored(rel, cfg)
}

fn is_ignored(rel: &str, cfg: &CartoConfig) -> bool {
    for comp in rel.split('/') {
        if HARD_SKIP_COMPONENTS.contains(&comp) {
            return true;
        }
    }
    for ig in &cfg.ignore {
        let ig = ig.trim_end_matches('/');
        if rel == ig || rel.starts_with(&format!("{ig}/")) {
            return true;
        }
    }
    false
}

pub fn discover(root: &Path, cfg: &CartoConfig) -> Result<Discovered, String> {
    let mut d = Discovered {
        rust: Vec::new(),
        go: Vec::new(),
        ts: Vec::new(),
        docs: Vec::new(),
        manifests: Vec::new(),
        go_mods: Vec::new(),
        npm: Vec::new(),
        skipped: BTreeMap::new(),
    };
    let walker = ignore::WalkBuilder::new(root).standard_filters(true).build();
    let mut paths: Vec<String> = Vec::new();
    for b in &cfg.bindings {
        if b.out.is_empty() {
            continue;
        }
        let dir = root.join(&b.out);
        if !dir.is_dir() {
            if dir.is_file() {
                paths.push(b.out.clone());
            }
            continue;
        }
        let w2 = ignore::WalkBuilder::new(&dir).standard_filters(false).build();
        for entry in w2 {
            let entry = match entry {
                Ok(e) => e,
                Err(_) => continue,
            };
            if entry.file_type().map(|f| f.is_file()).unwrap_or(false) {
                let p = entry.into_path();
                if let Ok(rel) = p.strip_prefix(root) {
                    paths.push(crate::model::path_to_string(rel));
                }
            }
        }
    }
    for entry in walker {
        let entry = entry.map_err(|e| format!("walk {}: {e}", root.display()))?;
        let ft = match entry.file_type() {
            Some(ft) => ft,
            None => continue,
        };
        if !ft.is_file() {
            continue;
        }
        let p = entry.into_path();
        let rel = crate::model::path_to_string(p.strip_prefix(root).unwrap_or(&p));
        paths.push(rel);
    }
    paths.sort();
    paths.dedup();
    for rel in paths {
        if is_ignored(&rel, cfg) {
            continue;
        }
        let path = Path::new(&rel);
        let ext = path.extension().map(|e| e.to_string_lossy().to_string());
        let fname = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        match ext.as_deref() {
            Some("rs") if config::supports(cfg, "rust") => d.rust.push(rel),
            Some("go") if config::supports(cfg, "go") => d.go.push(rel),
            Some("ts") | Some("tsx") | Some("js") | Some("mjs") | Some("svelte")
                if config::supports(cfg, "typescript") =>
            {
                d.ts.push(rel)
            }
            Some("md") => d.docs.push(rel),
            _ if fname == "Cargo.toml" => d.manifests.push(rel),
            _ if fname == "go.mod" => d.go_mods.push(rel),
            _ if fname == "package.json" => d.npm.push(rel),
            other => {
                let key = other.unwrap_or("(none)").to_string();
                *d.skipped.entry(key).or_default() += 1;
            }
        }
    }
    Ok(d)
}

pub fn detect_languages(root: &Path) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let walker = ignore::WalkBuilder::new(root).standard_filters(true).build();
    for entry in walker.flatten() {
        let ft = match entry.file_type() {
            Some(ft) => ft,
            None => continue,
        };
        if !ft.is_file() {
            continue;
        }
        let p = entry.path();
        let name = p.file_name().map(|n| n.to_string_lossy().to_string());
        let ext = p.extension().map(|e| e.to_string_lossy().to_string());
        let lang = match (ext.as_deref(), name.as_deref()) {
            (Some("rs"), _) | (_, Some("Cargo.toml")) => Some("rust"),
            (Some("go"), _) | (_, Some("go.mod")) => Some("go"),
            (Some("ts"), _) | (Some("tsx"), _) | (Some("svelte"), _) | (_, Some("package.json")) => {
                Some("typescript")
            }
            _ => None,
        };
        if let Some(l) = lang {
            if !found.iter().any(|f| f == l) {
                found.push(l.to_string());
            }
        }
    }
    let order = ["rust", "go", "typescript"];
    found.sort_by_key(|l| order.iter().position(|o| o == l).unwrap_or(99));
    found
}
