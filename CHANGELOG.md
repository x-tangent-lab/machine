# Changelog

Notable changes to `machine` across its language, pure core library, JSON IR, runtime, and CLI.

This project follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and [Semantic Versioning 2.0.0](https://semver.org/).

## [Unreleased]

## [0.1.0] - 2026-12-27

Initial public pre-release.

### Added
- **Language & static type system:** modular `.machine` files with relative/rooted imports, nominal record types, named outcome types, lists, `Text`, signed 64-bit `Number`, upper-bounded outcome polymorphism, built-in `std` combinators (`all`, `any`, `fail-fast`, `race`, `retry`, `fallback`, `with-cleanup`), exhaustive pattern matching with JSON readings, lexical inner machines (`^`/`^^`), visit caps (`state[CAP]:`), per-step work/wait time limits, and modular linear-time static checking (`Program::check`, `Program::check_all`).
- **Structured concurrency, loops & matching:** static `&` DAGs with outcome-filtered, disjunctive (`|`), and value-passing `<` edges evaluated in Kleene 3-valued logic with exact diamond pruning, `!` early-exit arms, dynamic parallel `for` fan-out, sequential `each` iteration, stateful `each ... with` folds, and pure synchronous `match` states.
- **Pure core, JSON IR & analysis:** three-tier Cargo features (`--no-default-features` `wasm32`-ready core, `run`, and `command`), strictly versioned JSON IR (`SCHEMA_VERSION = 1`) for `Flat`, `Position`, and `Saved` with panic-free untrusted deserialization checks, finite path exploration (`Flat::explore`), Graphviz DOT rendering (`Flat::graph`), canonical formatting (`format`, `format_module`), and a language-neutral golden conformance suite (`conformance/`).
- **Runtime & `machine` CLI:** multi-threaded execution (`Flat::run`, `Flat::run_with`) with work-only `concurrency`, cooperative `Cancel`, Unix process-group cleanup on timeouts/cancellation/early-exit, line-buffered output streaming, `dir`/`env`/`prefix`/`before`/`after`/`logs`, `save`/`resume` checkpointing with `SIGINT`/`SIGTERM` handling and file locking, and `machine` CLI (`check [--json]`, `explore`, `flatten`, `graph`, `run`, `resume`, `fmt [--check]`) powered by `x-tangent-lab-clic`.
- **Documentation & release hygiene:** dual `MIT OR Apache-2.0` licensing, specification, guide, formal mathematical model, JSON IR reference, ADRs (`docs/`), architecture diagram, agent-readable bundles (`llms.txt`, `llms-full.txt`), adversarial fuzzing/stress tests, and `deny.toml` policy.
