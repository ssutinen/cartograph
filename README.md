# cartograph

Cartograph indexes a codebase **once** into a queryable SQLite graph (`graph.db`), then serves that graph to humans (an interactive HTML bundle, v0.3) and to agents/scripts (`carto query`). `carto export` writes the canonical JSON form for review/diffs. The thesis: the codebase gets a DOM, and humans and agents both get to browse it.

Three layers, strictly one-directional: tree-sitter + manifest parsers → `graph.db` (SQLite store; `carto export` gives the JSON interchange form) → thin consumers (`carto html`, `carto query`). Everything below the store is replaceable without touching anything above it.

## Status

v0.7 — signal-quality pass on top of v0.6 (Rust + Go + TypeScript/Svelte indexing, manifests, churn, all query verbs, validate, the HTML bundle, and the local evidence layer `carto trace` + `query observed`/`drift`/`coverage --observed`): no more intra-crate Rust file-cycle artifacts in `cycles --file`, `trace` never routes through doc nodes, `coverage` reaches integration tests through macro-generated/unresolved crate entries (inferred `tests` edges with `reason: "crate-call-fallback"`), doc `references` skip common names and scope colocated docs to their package, `search --kind doc` matches doc titles, `plan` docs are ranked and capped, drift never flags dev-/build-declared deps, and `dupes --protocol` prints its groups/pairs in JSONL mode.

## Install / build

```sh
cargo build --release   # binary: target/release/carto
```

## Quickstart

```sh
carto init                          # write .carto.toml (languages, ignores, deployables, contracts, generated)
carto index                         # parse tree -> .carto/graph.db (+ .carto/sources/ text cache)
carto index --changed               # reindex only files changed since the last index (fast)
carto query search cap_abi          # JSONL answers on stdout, pipeable with jq
carto export --graph .carto/graph.db --out graph.json   # canonical JSON for diffs/review
carto query impact package:cap-abi --json
carto validate                      # graph invariants
carto html                          # write .carto/dist/index.html — single self-contained bundle
carto version

# then open the bundle (works over file:// and any static server, no external requests):
#   .carto/dist/index.html
```

`carto index` is deterministic: same tree + same HEAD → byte-identical `carto export` output (covered by a golden snapshot test on the exported JSON).

## Query verbs

```
carto query node <id>                                  # metadata + summary
carto query deps <id> [--in|--out|--both] [--type imports,calls] [--depth N] [--external] [--full] [--fields a,b,c]  # brief by default (id,type,confidence,reason,path); --full = full node cards; --external adds per-file external_imports
carto query search <term> [--kind symbol|file|package] [--limit N]   # label in original case + path
carto query impact <id> [--type ...] [--direction in|out|both] [--full] [--fields a,b,c]   # brief by default, like deps
carto query cycles [--min N] [--file]
carto query hotspots [--top N]                         # complexity x churn
carto query trace <a> <b> [--type imports,calls] [--max-paths N]
carto query subgraph <id> [--type ...]                  # used-subgraph + dead weight
carto query list [--kind K] [--package P] [--limit N]  # enumerate nodes
carto query coverage <id>                             # test nodes covering a symbol (tests edges, plus tests of transitive callers) or file
carto query suggest <id> [--limit N]                  # ranked refactor suggestions for a node: smells, dupes, cochange, coverage, blast radius
carto query smells [--min-complexity N] [--min-loc N] [--top N]   # long-method / god-file smell detection
carto query coupling [--top N]                         # fan-in/fan-out + instability per package/file (imports edges)
carto query cochange [--min N] [--top N]               # file pairs that commit together (from git history, stored at index time)
carto query dupes [--min-loc N] [--threshold F] [--limit N] [--protocol] [--between dirA dirB] [--by file]  # token-set similarity over the sources cache; --protocol groups units sharing external/ABI names (IDF-weighted Jaccard); --between/--by file work in both modes
carto plan [ids...] [--diff [rev]] [--root .] [--graph .carto/graph.db] [--json]   # change plan: tests to run, recipes to regenerate, docs to update, copies to fix, risk
carto query observed <id>                              # execution evidence for a node/edge from observed.db (hits, spans, provenance)
carto query drift [--all]                              # actual-vs-possible diff: possible_not_observed (+edges) / observed_not_provable / stale_evidence
carto query coverage <id> --observed                   # tests that demonstrably executed the node (falls back to static without evidence)
carto query stats                                      # one-glance graph overview
carto query diff <old.json> <new.json>                 # added/removed/changed nodes+edges
carto query source <id> [--sources DIR]                # text of a file/doc; byte-span slice for symbol/test/module
carto query grep <pattern> [--path PREFIX] [--limit N] # full-text over the sources cache: path:line:col + snippet (pattern is a literal substring, not a regex)
```

Note: `.carto/sources/` keeps a copy of every indexed file as of the last `carto index`, so a plain `grep -r` from the repo root matches each file twice and can resurrect deleted files. Use `rg` or `git grep` instead — they skip `.carto` because it is gitignored.

TS import specifiers resolve beyond `./`/`../`: `compilerOptions.paths` (+`baseUrl`) from `tsconfig.json`/`jsconfig.json` (JSONC comments tolerated), `imports` from `package.json`, and the SvelteKit `#lib` → `src/lib` convention for packages containing `svelte.config.js`.

`deps` items are edges plus an `id` field naming the neighbor node reached and a `node` card
(`label`, `signature`, `loc`, `package`); `impact` and `subgraph` items carry the same card inline,
so one hop shows what a neighbor is. Traversal prefers semantic edges (`calls`, `imports`, `tests`,
`hosts`, …) over `references`/`contains` when no `--type` is given, so hop counts approximate
semantic distance. `query --sources` defaults to `<graph dir>/sources` (the text cache written
by `carto index`).

Drift semantics: `declared_deps` is `[dependencies]` only; `[dev-dependencies]` and
`[build-dependencies]` are stored separately (`dev_dependencies` / `build_dependencies`)
and never counted as drift. `calls` edges are certain within a file; cross-file calls
resolved through imports are inferred (`reason: "imported-name-match"`).

Staleness: at query time, files named in an answer are compared against `.carto/sources/`; changed ones are reported as `stale` (a field with `--json`, one stderr line otherwise). `carto index --changed` reindexes just those files and rebuilds their edges.

All output is JSON — one line per result (JSONL), or a single document with `--json`. Exit codes: `0` success, `1` empty result (an `{"empty": true, ...}` marker is printed to stderr), `2` error. Unknown node IDs fail with a `did you mean:` suggestion. Pipe JSONL to jq for lean fields, e.g. `carto query deps file:src/main.rs | jq -r '.id'`.

Node IDs are stable and human-readable: `file:crates/cap-abi/src/lib.rs`, `symbol:crates/cap-abi/src/lib.rs::parse_document`, `package:cap-abi`, `contract:cap-abi`, `deployable:server`, `generated:assemblies`, `doc:docs/architecture/bus.md`. Package IDs use the **manifest package name**, not `[repo] name` — this repo indexes as `package:carto`, not `package:cartograph`. Module IDs are `module:<path>::<name>`.

## The store (`graph.db`, SQLite)

Single versioned SQLite database (`meta.formatVersion = 2`; `carto` refuses graphs with a newer formatVersion than it supports): `nodes(id, kind, label, path, package, complexity, churn, drift, doc)` with `doc` holding the full node JSON, `edges(from_id, to_id, type, confidence, reason)` indexed on both endpoints and type, and `meta` holding repo/generator/cycles/summaries. The tool version is `carto version` / `Cargo.toml` and is stamped into every graph as `generator.version`. Queries run as indexed SQL; `carto export` reconstructs the byte-identical JSON document.

- **Nodes**: `repo`, `workspace` (cargo/go/npm), `package` (crate / go package / npm package), `module`, `file`, `symbol`, `test`, `doc`, plus config-declared `deployable`, `contract`, `generated`, `recipe`. The Rust parser also re-parses macro invocation bodies (`cfg_if!`/`cfg_rt!`-style token trees), so feature-gated `mod` declarations and items are indexed; their spans are offset back into the file.
- **Edges**: `contains`, `imports`, `calls`, `tests`, `references`, `hosts` (config + `capabilities.json`), `implements` (contract `implemented_by` globs), `loads` (generated `aliases` mentioned in sources), `generated_by`, plus field-level `constructs` (struct literal sets the field) / `reads` (field access) and `generates` (Rust type/field → generated binding type/field via `[[bindings]]`). Every edge carries `confidence: "certain" | "inferred"`; inferred edges always carry a `reason`. Inference is never laundered as fact.
- **Metadata**: language, LOC, byte span, signature, symbol kind, per-file churn (commits + last-touch from git log), cyclomatic complexity, declared vs. actual package deps with the delta flagged as `drift`, precomputed per-package summaries, and package/file cycle reports.
- `contains` is a forest rooted at the repo; packages ship pre-collapsed, and queries on a collapsed node answer at aggregate level.

## Trace / evidence layer (local-only, v0.5)

The graph is the map of what *can* happen; traces are the journal of what *did*. Runners emit append-only JSONL events into `.carto/traces/`, and `carto trace` folds them into `.carto/observed.db` — a disposable evidence store that references graph node IDs and never modifies `graph.db`. With no trace data present, everything behaves exactly as before.

```
carto trace adapt cargo-test [--input FILE]           # translate `cargo test` output into .carto/traces/*.trace (spans certain)
carto trace adapt llvm-cov --input coverage.json       # translate `cargo llvm-cov --json` function coverage into execute events (certain)
carto trace adapt go-test --input go-test.json --root .  # translate `go test -json` into span events (certain; package→dir via go.mod, Elapsed→duration)
carto trace record [--check]                           # validate schema, resolve IDs against graph.db, report findings (--check exits 1 on findings; advisory only)
carto trace merge [--session GLOB] [--out .carto/observed.db]   # fold sessions into observed.db (idempotent per session, always rebuildable)
carto trace run cargo-test -- <cargo test args>        # run tests, fold output through the cargo-test adapter, append execute events (build/profiles kept under target/carto-trace/)
carto trace forget --before YYYY-MM-DD                 # prune old local trace files (hygiene, not policy)
carto query observed <id> [--observed-db PATH]         # hits, edges, spans, provenance for a node
carto query drift [--all] [--observed-db PATH]         # possible_not_observed / observed_not_provable / stale_evidence, always with session scope + sha
```

Event schema: one JSON object per line (`t`, `span`, `runtime`, `event`, `confidence`, optional `reason`/`test_id`/`status`/`from`/`to`/`node`/`identity`/`message`/`count`); events `span_begin`, `span_end`, `call`, `read`, `write`, `instantiate`, `error`, `execute` (function-level execution evidence, `node` + optional `count`). llvm-cov functions that ran but are not in the graph are kept as best-effort IDs and surface in `drift`'s `observed_not_provable`. Empty evidence results are machine-readable: `{"empty": true, "reason": "no-evidence"}` (no observed.db; static fallback) vs `"zero-observed"` (evidence exists, zero covering tests in these sessions). `from`/`to`/`node` are Cartograph node IDs — unresolvable IDs are kept and surfaced by `record --check`, never dropped. `confidence: "inferred"` requires a `reason`. Events never carry user data; free-text fields are checked against the `[trace]` redaction allowlist in `.carto.toml` (default strict). Evidence is always labeled with its session scope and commit sha: "never executed" means "never executed in these N sessions."

## Configuration (`.carto.toml`)

Repo-specific node kinds stay out of the core:

```toml
languages = ["rust", "go", "typescript"]   # top-level keys; empty = all supported
ignore = ["target", "web/pkg"]

[repo]
name = "wasm-transit"

[[contracts]]
name = "cap-abi"
path = "crates/cap-abi"
implemented_by = ["cap-*"]      # package-name globs -> implements edges

[[deployables]]
name = "server"
path = "server"
hosts = ["contract:cap-abi"]

[[generated]]
path = "assemblies"
recipe = "just:caps"
aliases = ["caps/"]             # source mentions of these strings -> loads edges
# fast_recipe/fast_when = a cheaper recipe when only these paths changed (used by `carto plan`)
# fast_recipe = "just:caps-fast"
# fast_when = ["crates/cap-abi/*", "crates/cap-*/*"]

# Generated bindings bridged to their source (ts-rs, or any generator): types/fields
# deriving the tool get `generates` edges to the files under `out`; `recipe` reruns the generator.
# [[bindings]]
# tool = "ts-rs"
# out = "web/src/types"
# recipe = "just:types"

# A generated Go client (e.g. gen-manifest's typed ops client): Rust types whose
# schema names reach the client get `generates` edges into `out` (a file or a dir).
# [[bindings]]
# tool = "go"
# out = "server/ops/ops.go"
# recipe = "just:caps"

# Local trace evidence (v0.5). Empty runners = no adapters configured; the tool stays silent.
# [trace]
# runners = ["rust-test"]
# redaction_allowlist = ["caps/"]   # free-text event fields must match an allowlisted prefix (default strict)
```

## Pilot: CTRAN-Sutinen/wasm-transit

### Generated bindings (`[[bindings]]`)

Two tools, one edge type: `generates` (Rust type → generated binding).

- **`tool = "ts-rs"`** — types marked `#[derive(TsRpc...)]`/`ts(export)` link to the
  TS file ts-rs writes at `{out}/{module}{Type}.ts` (and field-level
  `symbol:...::{Type}::{field}` nodes when both sides exist). These edges are
  `certain`: the `ts(export)` marker is an explicit derivation.
- **`tool = "go"`** — for schema-generated Go clients (e.g. wasm-transit's
  `gen-manifest --ops`, which writes `server/ops/ops.go` from each capability's
  `ops.schema.json`). Rust types in non-test sources link to the Go type of the
  same name in `out`, or `{Capability}{Type}` when the generator
  capability-prefixes colliding names (the prefix comes from the Rust package:
  `cap-authz` → `Authz`). These edges are `inferred` with
  `reason: "go-schema-name-match"` — the match is a naming convention, not a
  marker, so a same-named Rust type that did not feed the schema also links.
  Test files are skipped.

`out` may be a directory (ts-rs) or a single file (the Go client). Either way the
  path is force-included in indexing even when it is gitignored (generated
  output usually is) — without a `[[bindings]]` entry, a gitignored generated
  client is invisible to the graph.

`recipe` is what makes `carto plan` answer: when a Rust source changes, the
  plan's `regenerate` section names the recipe
  (`"a Rust source changed; regenerate bindings via <tool> into <out>"`).

Walk the bridge either way:

```
carto query deps symbol:server/ops/ops.go::MigrationNote --in --type generates
# -> symbol:crates/cap-migrate/src/lib.rs::MigrationNote, ...
carto query impact symbol:crates/cap-migrate/src/lib.rs::MigrationNote --out
# the Go client is in the blast radius of the Rust type
```

### v0.1 numbers on the pilot (316 Rust files, 48 crates, release build, laptop-class sandbox):

- `carto index`: ~6 s (budget: < 30 s for a 400-file repo), byte-identical across runs
- `carto query impact ...`: ~60 ms (budget: < 300 ms)
- `carto validate`: all invariants pass; package graph is acyclic, 13 file-level import cycles reported honestly
- drift visible as data, e.g. `package:cap-network` declares `fixtures` and `transit-date` but does not import them

## Development

```sh
cargo test          # fixture-repo integration tests: determinism, golden snapshot, all verbs, validate, exit codes
```

Self-host check: `cargo run --release -- index --root . --out .carto && cargo run --release -- validate --graph .carto/graph.db` indexes this repo and validates its own graph.

## Roadmap

| Version | Scope | Status |
|---|---|---|
| v0.1 | CLI skeleton, tree-sitter Rust, graph store, query verbs, validate | merged |
| v0.2 | Go + TS/Svelte parsers, manifest parsers, churn metrics, wasm-transit fully | **this** |
| v0.3 | HTML bundle: Explore mode, three panels, semantic zoom, deep links | shipped (canvas grid + tree + search + Deps/Metrics/Source tabs + deep links); semantic zoom/Sugiyama next |
| v0.4 | Impact mode, saved views, subgraph/dead-weight UI | **this** (in the bundle: impact rings + dimming, saved views in localStorage, subgraph highlight + dead-weight list) |
| v0.5 | Local evidence layer: trace event schema, `carto trace record/merge/forget` + cargo-test adapter, `observed.db`, `query observed`/`drift`/`coverage --observed` | shipped |
| v0.6 | Change planner: trustworthy call edges, brief `deps`/`impact`, staleness + `index --changed`, field `constructs`/`reads`, `[[bindings]]` `generates`, `dupes --protocol`, `carto plan`, `trace run cargo-test`, semantic-only blast radius | shipped |
| v0.7 | Signal-quality pass: honest file cycles (no intra-crate artifacts), doc-free traces, coverage of macro-generated crate entries, precise doc references + title search, ranked/capped plan docs, dev-deps excluded from drift, fixed `dupes --protocol` JSONL, `[[bindings]]` Go client support (schema-name `generates` edges, gitignored-out force-include) | **this** |
| v1.0 | Packaging (brew/crates.io/npm), docs, fixture repo | |
| v2 | History mode, diff-based impact, MCP server over the query core | |
| v3 | Incremental indexing, Mermaid/dot export, agent-facing AGENTS.md generation | |
