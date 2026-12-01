mod common;
mod io;
mod simple;
mod traverse;

pub use io::{diff, grep, source};

use rusqlite::Connection;
use serde_json::Value;

#[derive(Debug)]
pub enum Verb {
    Node { id: String },
    Deps { id: String, dir: String, types: Vec<String>, depth: usize, external: bool },
    Search { term: String, kind: Option<String>, limit: usize },
    Impact { id: String, types: Vec<String>, direction: String },
    Cycles { min: usize, file: bool },
    Hotspots { top: usize },
    Trace { a: String, b: String, max_paths: usize, types: Vec<String> },
    Subgraph { id: String, types: Vec<String> },
    List { kind: Option<String>, package: Option<String>, limit: usize },
    Coverage { id: String },
    Stats,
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
        Verb::Deps { id, dir, types, depth, external } => traverse::deps(db, id, dir, types, *depth, *external),
        Verb::Search { term, kind, limit } => simple::search(db, term, kind.as_deref(), *limit),
        Verb::Impact { id, types, direction } => traverse::impact(db, id, types, direction),
        Verb::Cycles { min, file } => simple::cycles(db, *min, *file),
        Verb::Hotspots { top } => simple::hotspots(db, *top),
        Verb::Trace { a, b, max_paths, types } => traverse::trace(db, a, b, *max_paths, types),
        Verb::Subgraph { id, types } => traverse::subgraph(db, id, types),
        Verb::List { kind, package, limit } => simple::list(db, kind.as_deref(), package.as_deref(), *limit),
        Verb::Coverage { id } => simple::coverage(db, id),
        Verb::Stats => simple::stats(db),
    }
}
