use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const CONFIG_FILE: &str = ".carto.toml";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CartoConfig {
    #[serde(default)]
    pub repo: RepoCfg,
    #[serde(default)]
    pub languages: Vec<String>,
    #[serde(default)]
    pub ignore: Vec<String>,
    #[serde(default)]
    pub deployables: Vec<DeployableCfg>,
    #[serde(default)]
    pub contracts: Vec<ContractCfg>,
    #[serde(default)]
    pub generated: Vec<GeneratedCfg>,
    #[serde(default)]
    pub bindings: Vec<BindingCfg>,
    #[serde(default)]
    pub trace: TraceCfg,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TraceCfg {
    #[serde(default)]
    pub runners: Vec<String>,
    #[serde(default)]
    pub redaction_allowlist: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RepoCfg {
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeployableCfg {
    pub name: String,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub hosts: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContractCfg {
    pub name: String,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub implemented_by: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BindingCfg {
    pub tool: String,
    #[serde(default)]
    pub out: String,
    #[serde(default)]
    pub recipe: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeneratedCfg {
    pub path: String,
    pub recipe: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub fast_recipe: Option<String>,
    #[serde(default)]
    pub fast_when: Vec<String>,
}

pub fn supports(cfg: &CartoConfig, language: &str) -> bool {
    cfg.languages.is_empty() || cfg.languages.iter().any(|l| l == language)
}

pub fn load(root: &Path) -> Result<CartoConfig, String> {
    let p = root.join(CONFIG_FILE);
    if !p.exists() {
        return Ok(CartoConfig::default());
    }
    let text = std::fs::read_to_string(&p).map_err(|e| format!("read {}: {e}", p.display()))?;
    parse(&text, &p)
}

pub fn load_path(p: &Path) -> Result<CartoConfig, String> {
    let text = std::fs::read_to_string(p).map_err(|e| format!("read {}: {e}", p.display()))?;
    parse(&text, p)
}

fn parse(text: &str, p: &Path) -> Result<CartoConfig, String> {
    toml::from_str(text).map_err(|e| format!("parse {}: {e}", p.display()))
}

pub fn init(root: &Path, force: bool) -> Result<PathBuf, String> {
    let p = root.join(CONFIG_FILE);
    if p.exists() && !force {
        return Err(format!("{} already exists (use --force to overwrite)", p.display()));
    }
    let name = root
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "repo".to_string());
    let languages = crate::walk::detect_languages(root);
    let text = default_config_text(&name, &languages);
    std::fs::write(&p, text).map_err(|e| format!("write {}: {e}", p.display()))?;
    Ok(p)
}

pub fn default_config_text(name: &str, languages: &[String]) -> String {
    let langs = if languages.is_empty() {
        "[\"rust\"]".to_string()
    } else {
        let inner: Vec<String> = languages.iter().map(|l| format!("\"{l}\"")).collect();
        format!("[{}]", inner.join(", "))
    };
    format!(
        "# Cartograph config. See the spec: node kinds declared here keep the core generic.
[repo]
name = \"{name}\"

# Languages to index (v0.1: rust only; go/ts land in v0.2). Empty = all supported.
languages = {langs}

# Extra path prefixes to skip (in addition to .gitignore, hidden files, target/, node_modules/).
ignore = [\"dist\", \"coverage\"]

# Independently shippable units. `hosts` names contract node ids this unit hosts.
# [[deployables]]
# name = \"server\"
# path = \"server\"
# hosts = [\"contract:cap-abi\"]

# Interfaces other units attach to.
# [[contracts]]
# name = \"cap-abi\"
# path = \"crates/cap-abi\"

# Build output tracked in-tree, with the recipe that regenerates it.
# [[generated]]
# path = \"assemblies\"
# recipe = \"just:caps\"
# fast_recipe = \"just:caps-fast\"          # cheaper recipe for `carto plan` when only fast_when paths changed
# fast_when = [\"crates/cap-abi/*\", \"crates/cap-*/*\"]

# Generated bindings bridged to their source (ts-rs or any generator):
# types deriving the tool get `generates` edges into `out`; `recipe` reruns the generator.
# [[bindings]]
# tool = \"ts-rs\"
# out = \"web/src/types\"
# recipe = \"just:types\"

# A generated Go client: Rust types whose schema names reach it get
# `generates` edges into `out` (file or dir; force-indexed even when gitignored).
# [[bindings]]
# tool = \"go\"
# out = \"server/ops/ops.go\"
# recipe = \"just:caps\"
"
    )
}
