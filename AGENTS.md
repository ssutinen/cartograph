# AGENTS.md — working on cartograph itself

This repository is the source of `carto`, a tool that indexes a codebase into a
queryable graph. **The tool is available to explore this repo itself** — do not
read the whole tree by hand; index it and query it.

## Explore this repo with carto (self-hosting)

```sh
cargo build --release
./target/release/carto index --root . --out .carto   # writes .carto/graph.db + .carto/sources/
./target/release/carto validate --graph .carto/graph.db
./target/release/carto query deps <id> --in --type calls --graph .carto/graph.db
./target/release/carto query search <term> --graph .carto/graph.db
./target/release/carto query coverage <id> --graph .carto/graph.db
./target/release/carto query list --kind symbol --graph .carto/graph.db
```

Useful node IDs: `file:src/index.rs`, `symbol:src/index.rs::run`, `package:carto`,
`repo:cartograph`. Note this repo's own `.carto.toml` sets `languages = ["rust"]`,
so the self-hosted graph currently covers the Rust sources only. Full verb list:
`carto query --help` or the README's "Query verbs" section.

## Conventions

- Parser/indexer changes live in `src/rustparse.rs`, `src/goparse.rs`,
  `src/tsparse.rs`, `src/lang.rs`, `src/index.rs`; queries in `src/query/`.
- Every gap fix needs a fixture-based integration test under `tests/` (see
  `tests/resolver_recall.rs` for the pattern: temp dir, `git init` + commit,
  `index()`, then `query()` assertions).
- `cargo test` must pass. If indexer output changes intentionally, regenerate the
  golden snapshot with `CARTO_UPDATE_GOLDEN=1 cargo test golden_snapshot_matches`.
- `.carto/` is gitignored but holds a full copy of every indexed file under
  `.carto/sources/` — use `rg` or `git grep` (they skip it); plain `grep -r`
  from the repo root will match each file twice.
- Keep edges honest: cross-file inferred edges carry `confidence: "inferred"` and
  a `reason`; never launder inference as `certain`.
