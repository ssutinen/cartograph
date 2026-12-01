use std::collections::HashMap;
use std::path::Path;
use std::process::Command;

pub struct GitInfo {
    pub head: Option<String>,
    pub dirty: bool,
}

fn run_git(root: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .map_err(|e| format!("spawn git: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

pub fn git_info(root: &Path) -> GitInfo {
    let head = run_git(root, &["rev-parse", "HEAD"])
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let dirty = run_git(root, &["status", "--porcelain"])
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);
    GitInfo { head, dirty }
}

pub fn churn_map(root: &Path) -> HashMap<String, (u64, Option<String>)> {
    let mut map: HashMap<String, (u64, Option<String>)> = HashMap::new();
    let out = match run_git(
        root,
        &["log", "--no-renames", "--format=%x1f%H%x1f%aI", "--name-only"],
    ) {
        Ok(o) => o,
        Err(_) => return map,
    };
    let mut current_date: Option<String> = None;
    for line in out.lines() {
        if let Some(rest) = line.strip_prefix('\u{1f}') {
            let date = rest
                .split('\u{1f}')
                .nth(1)
                .map(|d| d.chars().take(10).collect::<String>());
            current_date = date;
        } else if !line.is_empty() && current_date.is_some() {
            let entry = map.entry(line.to_string()).or_insert((0, None));
            entry.0 += 1;
            if entry.1.is_none() {
                entry.1 = current_date.clone();
            }
        }
    }
    map
}

pub fn cochange_map(root: &Path) -> Vec<(String, String, u64)> {
    let mut counts: HashMap<(String, String), u64> = HashMap::new();
    let out = match run_git(root, &["log", "--no-renames", "--format=%x1e", "--name-only"]) {
        Ok(o) => o,
        Err(_) => return Vec::new(),
    };
    let mut files: Vec<String> = Vec::new();
    let mut tally = |files: &mut Vec<String>| {
        for i in 0..files.len() {
            for j in i + 1..files.len() {
                let pair = if files[i] <= files[j] {
                    (files[i].clone(), files[j].clone())
                } else {
                    (files[j].clone(), files[i].clone())
                };
                *counts.entry(pair).or_insert(0) += 1;
            }
        }
        files.clear();
    };
    for line in out.lines() {
        if line.starts_with('\u{1e}') {
            tally(&mut files);
        } else if !line.is_empty() {
            files.push(line.to_string());
        }
    }
    tally(&mut files);
    let mut v: Vec<(String, String, u64)> = counts
        .into_iter()
        .map(|((a, b), c)| (a, b, c))
        .collect();
    v.sort_by(|x, y| y.2.cmp(&x.2).then_with(|| x.0.cmp(&y.0)).then_with(|| x.1.cmp(&y.1)));
    v
}
