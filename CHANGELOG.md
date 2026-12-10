# Changelog

All notable changes to `machine` are documented in this file.

## 2.0.3 — 2026-12-10

### Fixes
- Hardened `Flat::explore` (`src/explore.rs`) to guard out-of-bounds and non-predecessor `BranchDep` indices on corrupted externally deserialized `Flat` JSON documents instead of panicking.
- Normalized comment break positions immediately following a `&` join token in `Layout::new` (`src/layout.rs`) so formatting comments placed between `&` and a bracketed branch is idempotent on the first pass.

### Testing, Benchmarks & CI
- Migrated CI to declarative selective execution (`ci.cimple`) with feature matrices, `wasm32`, `rustdoc`, and `musl` verification.
- Added adversarial/property/resource-accounting stress tests (`tests/stress.rs`) and release throughput, scaling, and latency benchmarks (`tests/bench.rs`), and isolated test scratch directories by process ID for parallel CI execution.

## 2.0.2 — 2026-12-10

### Performance
- Eliminated `O(N^3)` / `O(N^4)` blowup when planning and checking large parallel DAGs with `<` dependencies (`src/types.rs`, `src/expand/plan.rs`):
  - Introduced incremental `DagState` (shared by `Space::dag_list_checked` and `Term::Side` planning) to avoid recomputing `0..pos` prefixes on every dependent branch.
  - Tracked compact per-branch transitive ancestor bitsets to skip trial pruning completely when a branch's dependency is `BranchDep::On` or has pairwise-disjoint leaf ancestor cones.
  - Restricted diamond satisfiability checks to copy-on-write sparse overrides over the branch's ancestor cone with an `O(1)` short-circuit when the branch's own constraint narrows no predecessors, and eliminated unnecessary `Scope` and `Vec` clones.

## 2.0.1 — 2026-12-10

### Fixes
- Fixed infinite recursion and stack overflow in `format` and `format_module` (`src/layout.rs`) when any `&`-prefixed parallel branch exceeds `WIDTH` (100 columns) or contains an interior comment break; `Layout::lay` now guards empty ranges and splits only on strictly interior `&` positions `(range.start + 1..range.end)`.
- Updated `machine flatten` CLI help text to report `schema_version = 2`.

## 2.0.0 — 2026-12-10

Major language and IR release (`SCHEMA_VERSION = 2`) closing the remaining statically checkable flow gaps: outcome-filtered, disjunctive, and value-passing DAG edges; sequential dynamic iteration and stateful folds; and pure synchronous value and bound-outcome matching.

### Breaking Changes (`SCHEMA_VERSION = 2`)
- Bumped `SCHEMA_VERSION` from `1` to `2` across `Flat`, `Position`, and `Saved` JSON wire formats (`IR.md`). Documents with `"schema_version": 1` are rejected on deserialization.
- Replaced `Branch.after: Vec<usize>` with `Branch.after: Option<BranchDep>` (`On { branch, when }`, `All(Vec<BranchDep>)`, `Any(Vec<BranchDep>)`).
- Extended `ForEach` with optional `sequential: bool` (omitted when `false`), added `Does::Fold(Box<Fold>)` and `Does::Match(Expr)`, and added `Pat::Literal` and `Pat::Bind`.

### Language & Type System
- **Outcome-filtered and disjunctive DAG edges:** `< dep(P1 | P2)` gates a branch on non-list outcome patterns (defaulting to `@ok`), `< (a, b)` requires all sub-dependencies, and `< (a | b)` starts as soon as any sub-dependency matches in Kleene 3-valued logic. Static type-checking prunes impossible/tautological diamonds and refuses unreachable or redundant edge patterns.
- **Value-passing DAG edges:** Patterns inside `< dep(...)` may bind payloads (including typed JSON readings `PR: Pr` and `as NAME`) into the dependent branch's scope as `@dag:<NAME>` slots, with full type inference, shared-binding unification across `|` / `OR`, duplicate-binding detection across `,` / `AND`, and unused/shadowing refusals.
- **Sequential dynamic iteration (`each`) and stateful fold (`each ... with`):** `body each ITEM in LIST` runs elements strictly one after another, checking `!` early-exit arms (including `std: fail-fast` and `std: race`) after each element before launching later elements. `body each ITEM in LIST with ACC = INIT` threads a statically typed accumulator via `@ok(NEXT)`, stops early on any non-`@ok`, ends with `@ok(INIT)` on empty lists, has static type `@ok(T) | Rest`, and composes directly inside sequences, DAGs, `retry`, and `with-cleanup`.
- **Pure synchronous value and bound-outcome matching (`match EXPR`):** Matches `Text`, `Number`, `[T]`, records/fields, template strings, and bound outcomes synchronously inside `Flat::enter` without creating a pending task. Includes full exhaustiveness and reachability checking, duplicate literal detection, exact list-length coverage (`[]`, `[ONLY]`, `[FIRST, ...]`), typed JSON readings (`PR: Pr`), and visit-cap enforcement on cycles.

### Exploration, Graphing & Conformance
- Updated `Flat::explore` with backtracking ancestor solving for DAG diamonds, seeded DAG/fold/for-each slots, sequential early prefixes, `To::Enter` forwarded-outcome deduplication (`with-cleanup` / `retry`), custom named-head synthesis for `Shape::Anything`, and sample generation for `Does::Match` values and lists.
- Updated `Flat::graph` with labeled filtered/OR DAG edges, `each` and `each ... with` clusters, and diamond nodes for `match` states.
- Added language-neutral golden conformance vectors under `conformance/` for filtered/OR DAGs, value-passing DAGs, sequential `each` and stateful folds, and pure value/outcome `match`.

## 1.0.0 — 2026-12-08

First stable release of the `machine` language, pure core library, versioned JSON IR (`schema_version = 1`), golden conformance suite, and `machine` CLI.

### Language & Type System
- Module system (`use`) with relative/rooted paths, selective/aliased imports, and built-in `std` module.
- Nominal record types (`type Pr = (...)`), named outcome types, lists (`[T]`), `Text`, and signed 64-bit `Number`.
- Upper-bounded outcome polymorphism (`<Out>`, `<Ok: @ok(...), Err: @fail(...)>`) with structural inference and polymorphic standard library combinators (`all`, `any`, `fail-fast`, `race`, `retry`, `fallback`, `with-cleanup`).
- Exhaustive, reachability-checked pattern matching over outcomes, kinds (`@ok`, `@fail`, `@exhausted`, `@timeout`, `@blocked`), wildcards, `...` rest patterns, typed JSON readings, `as` whole-value bindings, `|` alternatives, shared arms, and `!` early-exit arms on parallel states.
- Lexical inner machines with multi-level exits (`^`, `^^`, `^^^`), state parameters, visit caps (`state[CAP]:`), per-step work/wait time limits (`state LIMIT:` / `? "…" LIMIT`), compile-time items (`BOT = a & b`), static parallel DAGs (`a & b < a`), explicit labels (`label: expr`) with sibling auto-disambiguation, and dynamic parallel fan-out (`term for ITEM in LIST`).
- Modular static checking (`Program::check`, `Program::check_all`) separated from flattening, checking each reachable machine once in post-order in O(program size) with termination and cap verification.

### Core Library & JSON IR (`SCHEMA_VERSION = 1`)
- Three-tier Cargo features: pure `wasm32`-ready core (`--no-default-features`), runtime/shell execution (`run`), and CLI binary (`command`, default).
- Strictly versioned `Flat`, `Position`, and `Saved` JSON wire formats (`schema_version = 1`, specified in `IR.md`), with language-neutral golden conformance vectors under `conformance/`.
- Panic-free validation of externally deserialized `Flat` graphs (`Flat::check`) and `Position` values (`Flat::validate_position`), plus `#[non_exhaustive]` public enums and options/output structs with builders and `Debug` impls.
- Finite path exploration (`Flat::explore`) with arm-guided witness synthesis and abstract joins for static parallel/DAG and dynamic `for-each` states, Graphviz DOT rendering (`Flat::graph`), and canonical formatting (`format`, `format_module`).

### Runtime & CLI (`machine`)
- Multi-threaded execution (`Flat::run`, `Flat::run_with`) with work-only `concurrency` throttling, cooperative `Cancel` handles, Unix process-group isolation and termination on timeouts/cancellation/early-exit, line-buffered `on_output` streaming, `dir`/`env`/`prefix`/`before`/`after`/`logs` configuration, and `save`/`resume` with file locking.
- CLI powered by `clic v2.0.0` (`check [--json]`, `explore`, `flatten`, `graph`, `run`, `resume`, `fmt [--check]`) with TOML/JSON config files, POSIX/bare overrides, `--unset`, shell completions, and automatic `SIGINT`/`SIGTERM` checkpointing into `save`.
