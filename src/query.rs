mod analysis;
mod common;
mod evidence;
mod io;
mod simple;
mod traverse;

pub use analysis::{dupes, dupes_protocol, jaccard, suggest, token_set};
pub use common::require;
pub use evidence::{coverage_observed, drift, observed, open_observed_opt};
pub use io::{diff, grep, source};

use clap::Subcommand;
use rusqlite::Connection;
use serde_json::Value;
use std::path::PathBuf;

#[derive(Debug, Subcommand)]
pub enum Verb {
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
        #[arg(long)]
        external: bool,
        #[arg(long)]
        full: bool,
        #[arg(long, value_delimiter = ',')]
        fields: Vec<String>,
        #[arg(long)]
        include_ambiguous: bool,
    },
    Search {
        term: String,
        #[arg(long)]
        kind: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: usize,
        #[arg(long)]
        full: bool,
    },
    Impact {
        id: String,
        #[arg(long = "type", value_delimiter = ',')]
        types: Vec<String>,
        #[arg(long, default_value = "in")]
        direction: String,
        #[arg(long)]
        full: bool,
        #[arg(long, value_delimiter = ',')]
        fields: Vec<String>,
        #[arg(long)]
        include_ambiguous: bool,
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
        #[arg(long)]
        include_ambiguous: bool,
    },
    Subgraph {
        id: String,
        #[arg(long = "type", value_delimiter = ',')]
        types: Vec<String>,
        #[arg(long)]
        include_ambiguous: bool,
    },
    Source {
        id: String,
        #[arg(long)]
        head: Option<usize>,
    },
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
        #[arg(long)]
        full: bool,
    },
    Coverage {
        id: String,
        #[arg(long)]
        observed: bool,
        #[arg(long)]
        include_ambiguous: bool,
    },
    Observed { id: String },
    Drift {
        #[arg(long)]
        all: bool,
    },
    Smells {
        #[arg(long, default_value_t = 20)]
        min_complexity: u64,
        #[arg(long, default_value_t = 120)]
        min_loc: u64,
        #[arg(long, default_value_t = 50)]
        top: usize,
    },
    Coupling {
        #[arg(long, default_value_t = 50)]
        top: usize,
    },
    Cochange {
        #[arg(long, default_value_t = 2)]
        min: u64,
        #[arg(long, default_value_t = 50)]
        top: usize,
    },
    Dupes {
        #[arg(long, default_value_t = 8)]
        min_loc: u64,
        #[arg(long, default_value_t = 0.8)]
        threshold: f64,
        #[arg(long, default_value_t = 50)]
        limit: usize,
        #[arg(long)]
        protocol: bool,
        #[arg(long, num_args = 2)]
        between: Option<Vec<String>>,
        #[arg(long = "by")]
        by: Option<String>,
    },
    Suggest {
        id: String,
        #[arg(long, default_value_t = 20)]
        limit: usize,
        #[arg(long)]
        include_ambiguous: bool,
    },
    Stats,
    Overview,
    Diff { a: PathBuf, b: PathBuf },
}

pub struct Resp {
    pub items: Vec<Value>,
    pub doc: Option<Value>,
}

impl Resp {
    pub fn one(v: Value) -> Resp {
        Resp {
            doc: Some(v.clone()),
            items: vec![v],
        }
    }
}

pub fn execute(db: &Connection, verb: &Verb) -> Result<Resp, String> {
    match verb {
        Verb::Node { id } => simple::node(db, id),
        Verb::Deps { id, in_, out, both, types, depth, external, include_ambiguous, .. } => {
            let dir = if *both || (!in_ && !out) {
                "both"
            } else if *in_ {
                "in"
            } else {
                "out"
            };
            traverse::deps(db, id, dir, types, *depth, *external, *include_ambiguous)
        }
        Verb::Search { term, kind, limit, .. } => simple::search(db, term, kind.as_deref(), *limit),
        Verb::Impact { id, types, direction, include_ambiguous, .. } => {
            traverse::impact(db, id, types, direction, *include_ambiguous)
        }
        Verb::Cycles { min, file } => simple::cycles(db, *min, *file),
        Verb::Hotspots { top } => simple::hotspots(db, *top),
        Verb::Trace { a, b, max_paths, types, include_ambiguous } => {
            traverse::trace(db, a, b, *max_paths, types, *include_ambiguous)
        }
        Verb::Subgraph { id, types, include_ambiguous } => traverse::subgraph(db, id, types, *include_ambiguous),
        Verb::List { kind, package, limit, .. } => simple::list(db, kind.as_deref(), package.as_deref(), *limit),
        Verb::Coverage { id, observed, include_ambiguous } => {
            if *observed {
                Err("coverage --observed needs the observed db; handled by the CLI layer".to_string())
            } else {
                simple::coverage(db, id, *include_ambiguous)
            }
        }
        Verb::Observed { .. } | Verb::Drift { .. } => {
            Err("verb needs the observed db; handled by the CLI layer".to_string())
        }
        Verb::Smells { min_complexity, min_loc, top } => analysis::smells(db, *min_complexity, *min_loc, *top),
        Verb::Coupling { top } => analysis::coupling(db, *top),
        Verb::Cochange { min, top } => analysis::cochange(db, *min, *top),
        Verb::Stats => simple::stats(db),
        Verb::Overview => simple::overview(db),
        Verb::Source { .. } | Verb::Grep { .. } | Verb::Dupes { .. } | Verb::Suggest { .. } | Verb::Diff { .. } => {
            Err("verb needs the sources dir or two graphs; handled by the CLI layer".to_string())
        }
    }
}
