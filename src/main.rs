use carto::model::*;
use carto::{config, index, query, validate};
use clap::{Args, Parser, Subcommand};
use serde_json::{json, Value};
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
        #[arg(long)]
        changed: bool,
    },
    Query(QueryArgs),
    Plan {
        ids: Vec<String>,
        #[arg(long, num_args = 0..=1, default_missing_value = "")]
        diff: Option<String>,
        #[arg(long, default_value = ".")]
        root: PathBuf,
        #[arg(long, default_value = ".carto/graph.db")]
        graph: PathBuf,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        include_ambiguous: bool,
    },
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
    Run {
        runner: String,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
        #[arg(long, default_value = ".carto/graph.db")]
        graph: PathBuf,
        #[arg(long, default_value = ".")]
        root: PathBuf,
        #[arg(long, default_value = ".carto/traces")]
        out_dir: PathBuf,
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

fn stale_paths(db: &rusqlite::Connection, resp: &query::Resp, root: &PathBuf, sources: &PathBuf) -> Vec<String> {
    let mut paths: Vec<String> = Vec::new();
    let mut push_path = |p: Option<String>, paths: &mut Vec<String>| {
        if let Some(p) = p {
            if !paths.contains(&p) {
                paths.push(p);
            }
        }
    };
    for item in &resp.items {
        if let Some(p) = item.get("path").and_then(|v| v.as_str()) {
            push_path(Some(p.to_string()), &mut paths);
        } else if let Some(p) = item.get("node").and_then(|n| n.get("path")).and_then(|v| v.as_str()) {
            push_path(Some(p.to_string()), &mut paths);
        } else if let Some(id) = item.get("id").and_then(|v| v.as_str()) {
            if let Ok(Some(p)) = db.query_row(
                "SELECT path FROM nodes WHERE id=?1",
                rusqlite::params![id],
                |r| r.get::<_, Option<String>>(0),
            ) {
                push_path(Some(p), &mut paths);
            }
        }
    }
    if let Some(doc) = &resp.doc {
        for key in ["nodes", "set", "tests", "items"] {
            if let Some(arr) = doc.get(key).and_then(|v| v.as_array()) {
                for v in arr {
                    if let Some(id) = v.as_str() {
                        if let Ok(Some(p)) = db.query_row(
                            "SELECT path FROM nodes WHERE id=?1",
                            rusqlite::params![id],
                            |r| r.get::<_, Option<String>>(0),
                        ) {
                            push_path(Some(p), &mut paths);
                        }
                    }
                }
            }
        }
    }
    paths
        .into_iter()
        .filter(|p| {
            let cur = std::fs::read(root.join(p)).unwrap_or_default();
            let old = std::fs::read(sources.join(p)).unwrap_or_default();
            if old.is_empty() && cur.is_empty() {
                return false;
            }
            let h = |b: &[u8]| {
                use std::hash::{Hash, Hasher};
                let mut hh = std::collections::hash_map::DefaultHasher::new();
                b.hash(&mut hh);
                hh.finish()
            };
            h(&cur) != h(&old)
        })
        .collect()
}

fn brief_line(item: &Value, fields: &[String]) -> String {
    const DEFAULT_FIELDS: [&str; 5] = ["id", "type", "confidence", "reason", "path"];
    let fields: Vec<&str> = if fields.is_empty() {
        DEFAULT_FIELDS.to_vec()
    } else {
        fields.iter().map(|s| s.as_str()).collect()
    };
    let mut obj = serde_json::Map::new();
    for f in fields {
        let v = match f {
            "path" => item
                .get("path")
                .cloned()
                .or_else(|| item.get("node").and_then(|n| n.get("path")).cloned()),
            "type" => item
                .get("type")
                .cloned()
                .or_else(|| item.get("kind").cloned()),
            _ => item.get(f).cloned(),
        };
        if let Some(v) = v {
            if !v.is_null() {
                obj.insert(f.to_string(), v);
            }
        }
    }
    serde_json::Value::Object(obj).to_string()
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
        Command::Index { root, config, out, changed } => {
            let (outcome, changed_files) = if changed {
                index::run_changed(&root, config.as_deref(), &out)?
            } else {
                (index::run(&root, config.as_deref(), &out)?, Vec::new())
            };
            let g = &outcome.graph;
            let count = |kind: &str| g.nodes.values().filter(|n| n.kind == kind).count();
            print_line(&json!({
                    "ok": true,
                    "graph": outcome.graph_path.to_string_lossy(),
                    "out": outcome.out_dir.to_string_lossy(),
                    "repo": g.repo.id,
                    "version": carto::version(),
                    "commit": carto::build_commit(),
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
                    "changed": changed_files,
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
                query::Verb::Source { id, head } => query::source(&db, id, &sources, *head)?,
                query::Verb::Grep { pattern, path, limit } => {
                    query::grep(&sources, pattern, path.as_deref(), *limit)?
                }
                query::Verb::Dupes { min_loc, threshold, limit, protocol, between, by } => {
                    if *protocol {
                        let thr = if *threshold == 0.8 { 0.4 } else { *threshold };
                        query::dupes_protocol(&db, &sources, *min_loc, thr, *limit, between.as_deref(), by.as_deref())?
                    } else {
                        query::dupes(&db, &sources, *min_loc, *threshold, *limit, between.as_deref(), by.as_deref())?
                    }
                }
                query::Verb::Suggest { id, limit, include_ambiguous } => {
                    query::suggest(&db, &sources, id, *limit, *include_ambiguous)?
                }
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
                query::Verb::Coverage { id, observed, include_ambiguous } if *observed => {
                    let _ = include_ambiguous;
                    query::coverage_observed(&db, query::open_observed_opt(&observed_db).as_ref(), id)?
                }
                _ => query::execute(&db, &args.verb)?,
            };
            let repo_root = args
                .graph
                .parent()
                .and_then(|p| p.parent())
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| PathBuf::from("."));
            let stale = stale_paths(&db, &resp, &repo_root, &sources);
            let mut resp = resp;
            if !stale.is_empty() {
                if args.json {
                    if let Some(doc) = resp.doc.as_mut() {
                        if let Some(obj) = doc.as_object_mut() {
                            obj.insert("stale".to_string(), json!(stale));
                        }
                    }
                } else {
                    let _ = writeln!(io::stderr(), "{}", json!({"stale": stale}));
                }
            }
            if resp.items.is_empty() {
                if matches!(&args.verb, query::Verb::Suggest { .. }) {
                    if args.json {
                        if let Some(doc) = &resp.doc {
                            print_line(&serde_json::to_string_pretty(doc).unwrap());
                        }
                    }
                    return Ok(0);
                }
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
                        let _ = writeln!(io::stderr(), "{}", json!({"empty": true, "reason": reason, "note": "no matching results", "query": format!("{:?}", args.verb)}));
                        return Ok(1);
                    }
                }
                return Ok(empty_result_reason(&format!("{:?}", args.verb), reason));
            }
            if args.json {
                let doc = resp.doc.unwrap_or_else(|| json!(resp.items));
                print_line(&serde_json::to_string_pretty(&doc).unwrap());
            } else {
                for item in &resp.items {
                    let line = match &args.verb {
                        query::Verb::Deps { full, fields, .. } | query::Verb::Impact { full, fields, .. } if !*full => {
                            brief_line(item, fields)
                        }
                        query::Verb::List { full, .. } if !*full => item["id"].as_str().unwrap_or_default().to_string(),
                        query::Verb::Search { full, .. } if !*full => serde_json::to_string(&json!({
                            "id": item["id"], "score": item["score"],
                        }))
                        .unwrap(),
                        query::Verb::Hotspots { .. } => serde_json::to_string(&json!({
                            "id": item["id"], "score": item["score"],
                        }))
                        .unwrap(),
                        query::Verb::Smells { .. } => serde_json::to_string(&json!({
                            "id": item["id"], "smell": item["smell"], "loc": item["loc"], "complexity": item["complexity"],
                        }))
                        .unwrap(),
                        query::Verb::Dupes { .. } => {
                            let mut brief = serde_json::Map::new();
                            for k in ["a", "b", "similarity", "jaccard", "shared", "members"] {
                                if let Some(v) = item.get(k) {
                                    if !v.is_null() {
                                        brief.insert(k.to_string(), v.clone());
                                    }
                                }
                            }
                            serde_json::to_string(&Value::Object(brief)).unwrap()
                        }
                        _ => serde_json::to_string(item).unwrap(),
                    };
                    print_line(&line);
                }
            }
            Ok(0)
        }
        Command::Plan { ids, diff, root, graph, json, include_ambiguous } => {
            let db = load_db(&graph)?;
            let sources = graph.parent().map(|p| p.join("sources")).unwrap_or_else(|| PathBuf::from(".carto/sources"));
            let observed_db = graph.parent().map(|p| p.join("observed.db")).unwrap_or_else(|| PathBuf::from(".carto/observed.db"));
            let cfg = config::load(&root)?;
            let doc = carto::plan::run(
                &db,
                &sources,
                if observed_db.exists() { Some(observed_db.as_path()) } else { None },
                &root,
                &cfg,
                &carto::plan::PlanArgs {
                    ids: ids.clone(),
                    diff: diff.clone(),
                    include_ambiguous,
                },
            )?;
            if json {
                print_line(&serde_json::to_string_pretty(&doc).unwrap());
            } else {
                for line in serde_json::to_string(&doc).unwrap().lines() {
                    print_line(line);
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
            TraceCmd::Run { runner, args, graph, root, out_dir } => match runner.as_str() {
                "cargo-test" => {
                    let report = carto::trace::run_cargo_test(&graph, &root, &args, &out_dir)?;
                    print_line(&report.to_string());
                    Ok(0)
                }
                other => Err(format!("trace run: unsupported runner {other} (supported: cargo-test)")),
            },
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
