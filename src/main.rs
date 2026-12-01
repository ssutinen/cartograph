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
    Export {
        #[arg(long, default_value = ".carto/graph.db")]
        graph: PathBuf,
        #[arg(long, default_value = "graph.json")]
        out: PathBuf,
    },
    Validate {
        #[arg(long, default_value = ".carto/graph.db")]
        graph: PathBuf,
        #[arg(long)]
        json: bool,
    },
    Html {
        #[arg(long, default_value = ".carto/graph.db")]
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
    verb: query::Verb,
    #[arg(long, default_value = ".carto/graph.db", global = true)]
    graph: PathBuf,
    #[arg(long, global = true)]
    json: bool,
    #[arg(long, global = true)]
    sources: Option<PathBuf>,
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

fn empty_result(context: &str) -> u8 {
    let _ = writeln!(
        io::stderr(),
        "{}",
        json!({"empty": true, "note": "no matching results", "query": context})
    );
    1
}

fn load_db(path: &PathBuf) -> Result<rusqlite::Connection, String> {
    if !path.exists() {
        return Err(format!("read {}: no such file (run `carto index` first)", path.display()));
    }
    let conn = rusqlite::Connection::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    carto::model::check_format_version(&conn)?;
    Ok(conn)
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
            let db = load_db(&args.graph)?;
            let sources = args.sources.clone().unwrap_or_else(|| {
                args.graph
                    .parent()
                    .map(|p| p.join("sources"))
                    .unwrap_or_else(|| PathBuf::from(".carto/sources"))
            });
            let resp = match &args.verb {
                query::Verb::Source { id } => query::source(&db, id, &sources)?,
                query::Verb::Grep { pattern, path, limit } => {
                    query::grep(&sources, pattern, path.as_deref(), *limit)?
                }
                query::Verb::Dupes { min_loc, threshold, limit } => {
                    query::dupes(&db, &sources, *min_loc, *threshold, *limit)?
                }
                query::Verb::Suggest { id, limit } => query::suggest(&db, &sources, id, *limit)?,
                query::Verb::Diff { a, b } => {
                    let da = load_db(a)?;
                    let db2 = load_db(b)?;
                    query::diff(&da, &db2)?
                }
                _ => query::execute(&db, &args.verb)?,
            };
            if resp.items.is_empty() {
                return Ok(empty_result(&format!("{:?}", args.verb)));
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
        Command::Validate { graph, json } => {
            let g = Graph::from_db(&graph)?;
            let (report, ok) = validate::run(&g);
            if json {
                print_line(&serde_json::to_string(&report).unwrap());
            } else {
                print_line(&serde_json::to_string_pretty(&report).unwrap());
            }
            Ok(if ok { 0 } else { 2 })
        }
        Command::Export { graph, out } => {
            let g = Graph::from_db(&graph)?;
            std::fs::write(&out, g.to_json()).map_err(|e| format!("write {}: {e}", out.display()))?;
            print_line(&json!({"ok": true, "graph": graph.to_string_lossy(), "out": out.to_string_lossy(), "nodes": g.nodes.len(), "edges": g.edges.len()}).to_string());
            Ok(0)
        }
        Command::Html { graph, out, sources } => {
            let report = carto::html::run(&graph, &out, sources.as_deref())?;
            print_line(&report.to_string());
            Ok(0)
        }
        Command::Version => {
            print_line(&json!({
                "name": "carto",
                "version": carto::version(),
                "commit": carto::build_commit(),
                "dirty": carto::build_dirty(),
            }).to_string());
            Ok(0)
        }
    }
}
