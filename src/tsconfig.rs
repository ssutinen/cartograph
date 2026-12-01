use crate::config::CartoConfig;
use crate::walk;
use std::collections::HashSet;
use std::path::Path;

#[derive(Clone, Debug)]
pub struct TsAlias {
    pub prefix: String,
    pub suffix: String,
    pub target: String,
}

fn strip_jsonc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    let mut in_str = false;
    while let Some(c) = chars.next() {
        if in_str {
            out.push(c);
            if c == '\\' {
                if let Some(n) = chars.next() {
                    out.push(n);
                }
            } else if c == '"' {
                in_str = false;
            }
            continue;
        }
        match c {
            '"' => {
                in_str = true;
                out.push(c);
            }
            '/' if chars.peek() == Some(&'/') => {
                while let Some(n) = chars.next() {
                    if n == '\n' {
                        out.push(n);
                        break;
                    }
                }
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut prev = '\0';
                while let Some(n) = chars.next() {
                    if prev == '*' && n == '/' {
                        break;
                    }
                    prev = n;
                }
            }
            _ => out.push(c),
        }
    }
    out
}

fn add_paths_map(map: &serde_json::Value, base_dir: &str, out: &mut Vec<TsAlias>) {
    let Some(obj) = map.as_object() else { return };
    for (key, val) in obj {
        let t0 = match val {
            serde_json::Value::String(s) => s.clone(),
            serde_json::Value::Array(a) => match a.first() {
                Some(serde_json::Value::String(s)) => s.clone(),
                _ => continue,
            },
            _ => continue,
        };
        let target = crate::model::normalize_rel(&format!("{base_dir}/{t0}"));
        match key.split_once('*') {
            Some((p, s)) => out.push(TsAlias {
                prefix: p.to_string(),
                suffix: s.to_string(),
                target: target.clone(),
            }),
            None => out.push(TsAlias {
                prefix: key.clone(),
                suffix: String::new(),
                target,
            }),
        }
    }
}

pub fn collect_aliases(root: &Path, cfg: &CartoConfig) -> Vec<TsAlias> {
    let mut aliases = Vec::new();
    let walker = ignore::WalkBuilder::new(root).standard_filters(true).build();
    let mut files: Vec<String> = Vec::new();
    for entry in walker.flatten() {
        if !entry.file_type().map(|f| f.is_file()).unwrap_or(false) {
            continue;
        }
        let p = entry.into_path();
        let rel = crate::model::path_to_string(p.strip_prefix(root).unwrap_or(&p));
        if walk::is_ignored_pub(&rel, cfg) {
            continue;
        }
        files.push(rel);
    }
    for rel in &files {
        let fname = Path::new(rel).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let dir = Path::new(rel).parent().map(crate::model::path_to_string).unwrap_or_default();
        if fname == "tsconfig.json" || fname == "jsconfig.json" {
            if let Ok(text) = std::fs::read_to_string(root.join(rel)) {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&strip_jsonc(&text)) {
                    let co = &v["compilerOptions"];
                    let base = co["baseUrl"].as_str().unwrap_or(".");
                    let base_dir = crate::model::normalize_rel(&format!("{dir}/{base}"));
                    if let Some(paths) = co.get("paths") {
                        add_paths_map(paths, &base_dir, &mut aliases);
                    }
                }
            }
        } else if fname == "package.json" {
            if let Ok(text) = std::fs::read_to_string(root.join(rel)) {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
                    if let Some(imports) = v.get("imports") {
                        add_paths_map(imports, &dir, &mut aliases);
                    }
                }
            }
        } else if fname == "svelte.config.js" {
            let lib = crate::model::normalize_rel(&format!("{dir}/src/lib"));
            aliases.push(TsAlias { prefix: "#lib".to_string(), suffix: String::new(), target: lib.clone() });
            aliases.push(TsAlias { prefix: "#lib/".to_string(), suffix: String::new(), target: format!("{lib}/") });
        }
    }
    aliases
}

pub fn resolve_base_candidates(base: &str, ts_files: &HashSet<String>) -> Option<String> {
    let stem = base
        .trim_end_matches(".js")
        .trim_end_matches(".mjs")
        .trim_end_matches(".ts")
        .trim_end_matches(".tsx");
    let candidates = vec![
        format!("{base}.ts"),
        format!("{base}.svelte"),
        format!("{base}.js"),
        format!("{base}.tsx"),
        format!("{stem}.ts"),
        format!("{stem}.svelte"),
        format!("{base}/index.ts"),
        format!("{base}/index.svelte"),
        base.to_string(),
    ];
    for c in candidates {
        if ts_files.contains(&c) {
            return Some(c);
        }
    }
    None
}

pub fn apply_aliases(raw: &str, aliases: &[TsAlias], ts_files: &HashSet<String>) -> Option<String> {
    for a in aliases {
        if a.target.contains('*') {
            let (tp, ts) = a.target.split_once('*').unwrap();
            if raw.len() >= a.prefix.len() + a.suffix.len()
                && raw.starts_with(&a.prefix)
                && raw.ends_with(&a.suffix)
            {
                let mid = &raw[a.prefix.len()..raw.len() - a.suffix.len()];
                let base = crate::model::normalize_rel(&format!("{tp}{mid}{ts}"));
                if let Some(t) = resolve_base_candidates(&base, ts_files) {
                    return Some(t);
                }
            }
        } else if raw == a.prefix || (a.suffix.is_empty() && raw.starts_with(&format!("{}/", a.prefix))) {
            let base = if raw == a.prefix {
                a.target.clone()
            } else {
                crate::model::normalize_rel(&format!("{}/{}", a.target, &raw[a.prefix.len() + 1..]))
            };
            if let Some(t) = resolve_base_candidates(&base, ts_files) {
                return Some(t);
            }
        }
    }
    None
}

pub fn resolve_ts_specifier(
    from_file: &str,
    raw: &str,
    ts_files: &HashSet<String>,
    aliases: &[TsAlias],
) -> Option<String> {
    if raw.starts_with("./") || raw.starts_with("../") {
        crate::lang::resolve_ts_import(from_file, raw, ts_files)
    } else {
        apply_aliases(raw, aliases, ts_files)
    }
}
