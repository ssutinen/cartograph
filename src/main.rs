use carto::model::*;
use carto::{config, index, query, validate};
use clap::{Args, Parser, Subcommand};
use serde_json::json;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser)]
#[command(
    name = "carto",
    version,
    about = "Cartograph — index a codebase once into a queryable JSON graph (graph.json)"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    Init {
        #[arg(long, default_value = ".")]
        root: PathBuf,
        #[arg(long)]
        force: bool,
    },
    Index {
        #[arg(long, default_value = ".")]
        root: PathBuf,
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long, default_value = ".carto")]
        out: PathBuf,
    },
    Query(QueryArgs),
    Validate {
        #[arg(long, default_value = ".carto/graph.json")]
        graph: PathBuf,
    },
    Html {
        #[arg(long, default_value = ".carto/graph.json")]
        graph: PathBuf,
        #[arg(long, default_value = ".carto/dist/index.html")]
        out: PathBuf,
        #[arg(long)]
        sources: Option<PathBuf>,
    },
    Version,
}

#[derive(Args)]
struct QueryArgs {
    #[command(subcommand)]
    verb: Verb,
    #[arg(long, default_value = ".carto/graph.json", global = true)]
    graph: PathBuf,
    #[arg(long, global = true)]
    json: bool,
    #[arg(long, global = true)]
    sources: Option<PathBuf>,
}

#[derive(Subcommand)]
enum Verb {
    Node { id: String },
    Deps {
        id: String,
        #[arg(long = "in")]
        in_: bool,
        #[arg(long = "out")]
        out: bool,
        #[arg(long = "both")]
        both: bool,
        #[arg(long = "type", value_delimiter = ',')]
        types: Vec<String>,
        #[arg(long, default_value_t = 1)]
        depth: usize,
    },
    Search {
        term: String,
        #[arg(long)]
        kind: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    Impact {
        id: String,
        #[arg(long = "type", value_delimiter = ',')]
        types: Vec<String>,
        #[arg(long, default_value = "in")]
        direction: String,
    },
    Cycles {
        #[arg(long, default_value_t = 2)]
        min: usize,
        #[arg(long)]
        file: bool,
    },
    Hotspots {
        #[arg(long, default_value_t = 20)]
        top: usize,
    },
    Trace {
        a: String,
        b: String,
        #[arg(long, default_value_t = 10)]
        max_paths: usize,
        #[arg(long = "type", value_delimiter = ',')]
        types: Vec<String>,
    },
    Subgraph {
        id: String,
        #[arg(long = "type", value_delimiter = ',')]
        types: Vec<String>,
    },
    Source { id: String },
    Grep {
        pattern: String,
        #[arg(long)]
        path: Option<String>,
        #[arg(long, default_value_t = 100)]
        limit: usize,
    },
    List {
        #[arg(long)]
        kind: Option<String>,
        #[arg(long)]
        package: Option<String>,
        #[arg(long, default_value_t = 200)]
        limit: usize,
    },
    Stats,
    Diff { a: PathBuf, b: PathBuf },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(code) => ExitCode::from(code),
        Err(msg) => {
            let _ = writeln!(io::stderr(), "{}", json!({"error": msg}));
            ExitCode::from(2)
        }
    }
}

fn print_line(line: &str) {
    use std::io::Write;
    let mut out = io::stdout().lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

fn load_graph(path: &PathBuf) -> Result<Graph, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("read {}: {e} (run `carto index` first)", path.display()))?;
    Graph::from_json(&text)
}

fn run(cli: Cli) -> Result<u8, String> {
    match cli.command {
        Command::Init { root, force } => {
            let p = config::init(&root, force)?;
            print_line(&json!({"ok": true, "config": p.to_string_lossy()}).to_string());
            Ok(0)
        }
        Command::Index { root, config, out } => {
            let outcome = index::run(&root, config.as_deref(), &out)?;
            let g = &outcome.graph;
            let count = |kind: &str| g.nodes.values().filter(|n| n.kind == kind).count();
            print_line(&json!({
                    "ok": true,
                    "graph": outcome.graph_path.to_string_lossy(),
                    "out": outcome.out_dir.to_string_lossy(),
                    "repo": g.repo.id,
                    "head": g.repo.head,
                    "dirty": g.repo.dirty,
                    "nodes": g.nodes.len(),
                    "edges": g.edges.len(),
                    "workspaces": count(KIND_WORKSPACE),
                    "packages": count(KIND_PACKAGE),
                    "files": count(KIND_FILE),
                    "symbols": count(KIND_SYMBOL),
                    "tests": count(KIND_TEST),
                    "docs": count(KIND_DOC),
                    "seconds": (outcome.seconds * 1000.0).round() / 1000.0,
                }).to_string());
            Ok(0)
        }
        Command::Query(args) => {
            let g = load_graph(&args.graph)?;
            let verb = match args.verb {
                Verb::Node { id } => query::Verb::Node { id },
                Verb::Deps { id, in_, out, both, types, depth } => {
                    let dir = if both || (!in_ && !out) {
                        "both"
                    } else if in_ {
                        "in"
                    } else {
                        "out"
                    };
                    query::Verb::Deps { id, dir: dir.to_string(), types, depth }
                }
                Verb::Search { term, kind, limit } => {
                    query::Verb::Search { term, kind, limit }
                }
                Verb::Impact { id, types, direction } => {
                    query::Verb::Impact { id, types, direction }
                }
                Verb::Cycles { min, file } => query::Verb::Cycles { min, file },
                Verb::Hotspots { top } => query::Verb::Hotspots { top },
                Verb::Trace { a, b, max_paths, types } => query::Verb::Trace { a, b, max_paths, types },
                Verb::Subgraph { id, types } => query::Verb::Subgraph { id, types },
                Verb::Source { id } => {
                    let sources = args.sources.clone().unwrap_or_else(|| {
                        args.graph
                            .parent()
                            .map(|p| p.join("sources"))
                            .unwrap_or_else(|| PathBuf::from(".carto/sources"))
                    });
                    let resp = query::source(&g, &id, &sources)?;
                    if resp.items.is_empty() {
                        return Ok(1);
                    }
                    if args.json {
                        let doc = resp.doc.unwrap_or_else(|| json!(resp.items));
                        print_line(&serde_json::to_string_pretty(&doc).unwrap());
                    } else {
                        for item in &resp.items {
                            print_line(&serde_json::to_string(item).unwrap());
                        }
                    }
                    return Ok(0);
                }
                Verb::Grep { pattern, path, limit } => {
                    let sources = args.sources.clone().unwrap_or_else(|| {
                        args.graph
                            .parent()
                            .map(|p| p.join("sources"))
                            .unwrap_or_else(|| PathBuf::from(".carto/sources"))
                    });
                    let resp = query::grep(&sources, &pattern, path.as_deref(), limit)?;
                    if resp.items.is_empty() {
                        return Ok(1);
                    }
                    if args.json {
                        let doc = resp.doc.unwrap_or_else(|| json!(resp.items));
                        print_line(&serde_json::to_string_pretty(&doc).unwrap());
                    } else {
                        for item in &resp.items {
                            print_line(&serde_json::to_string(item).unwrap());
                        }
                    }
                    return Ok(0);
                }
                Verb::List { kind, package, limit } => query::Verb::List { kind, package, limit },
                Verb::Stats => query::Verb::Stats,
                Verb::Diff { .. } => {
                    let a = match &args.verb { Verb::Diff { a, .. } => a.clone(), _ => unreachable!() };
                    let b = match &args.verb { Verb::Diff { b, .. } => b.clone(), _ => unreachable!() };
                    let ga = load_graph(&a)?;
                    let gb = load_graph(&b)?;
                    let resp = query::diff(&ga, &gb)?;
                    if args.json {
                        print_line(&serde_json::to_string_pretty(&resp.doc.unwrap()).unwrap());
                    } else {
                        for item in &resp.items {
                            print_line(&serde_json::to_string(item).unwrap());
                        }
                    }
                    return Ok(0);
                }
            };
            let resp = query::execute(&g, &verb)?;
            if resp.items.is_empty() {
                return Ok(1);
            }
            if args.json {
                let doc = resp.doc.unwrap_or_else(|| json!(resp.items));
                print_line(&serde_json::to_string_pretty(&doc).unwrap());
            } else {
                for item in &resp.items {
                    print_line(&serde_json::to_string(item).unwrap());
                }
            }
            Ok(0)
        }
        Command::Validate { graph } => {
            let g = load_graph(&graph)?;
            let (report, ok) = validate::run(&g);
            print_line(&serde_json::to_string_pretty(&report).unwrap());
            Ok(if ok { 0 } else { 2 })
        }
        Command::Html { graph, out, sources } => {
            let report = carto::html::run(&graph, &out, sources.as_deref())?;
            print_line(&report.to_string());
            Ok(0)
        }
        Command::Version => {
            print_line(&json!({"name": "carto", "version": carto::version()}).to_string());
            Ok(0)
        }
    }
}
