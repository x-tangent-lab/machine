# Changelog

All notable changes to `machine` are documented in this file.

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
