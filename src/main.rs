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
    Trace(TraceArgs),
    Version,
}

#[derive(Args)]
struct TraceArgs {
    #[command(subcommand)]
    cmd: TraceCmd,
}

#[derive(Subcommand)]
enum TraceCmd {
    Record {
        #[arg(long, default_value = ".carto/graph.db")]
        graph: PathBuf,
        #[arg(long, default_value = ".carto/traces")]
        traces: PathBuf,
        #[arg(long, default_value = ".")]
        root: PathBuf,
        #[arg(long)]
        check: bool,
    },
    Merge {
        #[arg(long, default_value = ".carto/graph.db")]
        graph: PathBuf,
        #[arg(long, default_value = ".carto/traces")]
        traces: PathBuf,
        #[arg(long)]
        session: Option<String>,
        #[arg(long, default_value = ".carto/observed.db")]
        out: PathBuf,
        #[arg(long, default_value = ".")]
        root: PathBuf,
    },
    Forget {
        #[arg(long, default_value = ".carto/traces")]
        traces: PathBuf,
        #[arg(long)]
        before: String,
    },
    Adapt {
        runner: String,
        #[arg(long, default_value = ".carto/graph.db")]
        graph: PathBuf,
        #[arg(long)]
        input: Option<PathBuf>,
        #[arg(long, default_value = ".carto/traces")]
        out_dir: PathBuf,
        #[arg(long, default_value = ".")]
        root: PathBuf,
    },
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
    #[arg(long, global = true)]
    observed_db: Option<PathBuf>,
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

fn empty_result_reason(context: &str, reason: &str) -> u8 {
    let _ = writeln!(
        io::stderr(),
        "{}",
        json!({"empty": true, "reason": reason, "note": "no matching results", "query": context})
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
            let observed_db = args.observed_db.clone().unwrap_or_else(|| {
                args.graph
                    .parent()
                    .map(|p| p.join("observed.db"))
                    .unwrap_or_else(|| PathBuf::from(".carto/observed.db"))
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
                query::Verb::Observed { id } => match query::open_observed_opt(&observed_db) {
                    Some(obs) => query::observed(&db, &obs, id)?,
                    None => {
                        query::require(&db, id)?;
                        let doc = serde_json::json!({
                            "id": id,
                            "executed": false,
                            "hits": 0,
                            "edges_out": [],
                            "edges_in": [],
                            "spans": [],
                            "provenance": serde_json::Value::Null,
                            "note": "no observed.db present (run `carto trace merge` first); evidence layer is additive",
                        });
                        query::Resp::one(doc)
                    }
                },
                query::Verb::Drift { all } => match query::open_observed_opt(&observed_db) {
                    Some(obs) => query::drift(&db, &args.graph, &obs, *all)?,
                    None => query::Resp::one(serde_json::json!({
                        "scope": {"sessions": 0, "label": "no observed.db present (run `carto trace merge` first)"},
                        "possible_not_observed": {"count": 0, "items": []},
                        "possible_not_observed_edges": {"count": 0, "items": [], "label": "no-evidence"},
                        "observed_not_provable": {"count": 0, "items": []},
                        "stale_evidence": {"count": 0, "items": []},
                    })),
                },
                query::Verb::Coverage { id, observed } if *observed => {
                    query::coverage_observed(&db, query::open_observed_opt(&observed_db).as_ref(), id)?
                }
                _ => query::execute(&db, &args.verb)?,
            };
            if resp.items.is_empty() {
                let evidence_verb = matches!(
                    &args.verb,
                    query::Verb::Coverage {
                        observed: true,
                        ..
                    } | query::Verb::Observed { .. }
                        | query::Verb::Drift { .. }
                );
                let reason = match &args.verb {
                    query::Verb::Coverage { observed: true, .. } => {
                        if query::open_observed_opt(&observed_db).is_some() {
                            "zero-observed"
                        } else {
                            "no-evidence"
                        }
                    }
                    _ => "no-matching-results",
                };
                if evidence_verb {
                    if let Some(doc) = &resp.doc {
                        print_line(&serde_json::to_string(doc).unwrap());
                    }
                }
                return Ok(empty_result_reason(&format!("{:?}", args.verb), reason));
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
        Command::Trace(args) => match args.cmd {
            TraceCmd::Record {
                graph,
                traces,
                root,
                check,
            } => {
                let cfg = config::load(&root)?;
                let (report, findings) = carto::trace::record(&graph, &traces, &cfg)?;
                print_line(&report.to_string());
                Ok(if check && findings > 0 { 1 } else { 0 })
            }
            TraceCmd::Merge {
                graph,
                traces,
                session,
                out,
                root,
            } => {
                let report = carto::trace::merge(&graph, &traces, session.as_deref(), &out, &root)?;
                print_line(&report.to_string());
                Ok(0)
            }
            TraceCmd::Forget { traces, before } => {
                let report = carto::trace::forget(&traces, &before)?;
                print_line(&report.to_string());
                Ok(0)
            }
            TraceCmd::Adapt {
                runner,
                graph,
                input,
                out_dir,
                root,
            } => match runner.as_str() {
                "cargo-test" => {
                    let report = carto::trace::adapt_cargo_test(&graph, input.as_deref(), &out_dir)?;
                    print_line(&report.to_string());
                    Ok(0)
                }
                "llvm-cov" => {
                    let input = input.ok_or_else(|| "llvm-cov adapter needs --input <coverage.json>".to_string())?;
                    let report = carto::trace::adapt_llvm_cov(&graph, &input, &out_dir, &root)?;
                    print_line(&report.to_string());
                    Ok(0)
                }
                "go-test" => {
                    let input = input.ok_or_else(|| "go-test adapter needs --input <go-test-json.txt>".to_string())?;
                    let report = carto::trace::adapt_go_test(&graph, &input, &out_dir, &root)?;
                    print_line(&report.to_string());
                    Ok(0)
                }
                other => Err(format!("unknown runner adapter '{other}' (v1 ships cargo-test, llvm-cov, go-test)")),
            },
        },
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
