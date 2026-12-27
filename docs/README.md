# machine Documentation

Index of the specification, guide, formal model, JSON IR reference, and architecture decision records for `machine`.

## Reading Path

- **Start here:** [`README.md`](../README.md) — overview, installation, quick start, Cargo feature tiers, and CLI commands.
- **User guide & cookbook:** [`guide.md`](guide.md) — mental model, construct picker, DAGs, dynamic loops, folds, waits, `save`/`resume`, and library embedding.
- **Normative specification:** [`spec.md`](spec.md) — complete language, type system, pattern matching, caps, standard library, formatter, library API, and CLI specification.

## Reference Manuals

| Document | Scope |
|---|---|
| [`reference/model.md`](reference/model.md) | Formal mathematical model: value/type domains, outcome lattice, pattern algebra, Kleene 3-valued DAG semantics, cap-bounded termination, small-step operational semantics, and symbolic exploration. |
| [`reference/ir.md`](reference/ir.md) | Versioned JSON IR (`schema_version = 1`) for `Flat`, `Position`, `Task`/`Doing`, `Val`, `Exploration`, `Diagnostic`, `Saved`, CLI NDJSON events, and stepping rules. |
| [`../conformance/README.md`](../conformance/README.md) | Language-neutral golden conformance vectors (`format/`, `check/`, `step/`, `explore/`) for independent compilers and runtimes. |

## Architecture Decision Records

| ADR | Decision |
|---|---|
| [`adr/0001-explicit-arms-and-static-flattening.md`](adr/0001-explicit-arms-and-static-flattening.md) | Require explicit arms for every outcome, forbid recursion, and flatten static calls into one cap-bounded finite graph. |
| [`adr/0002-typed-outcomes-and-polymorphic-std.md`](adr/0002-typed-outcomes-and-polymorphic-std.md) | Model outcomes as typed values with bounded outcome polymorphism so `std` combinators are written in `.machine`. |
| [`adr/0003-pure-core-and-versioned-json-ir.md`](adr/0003-pure-core-and-versioned-json-ir.md) | Isolate a `wasm32`-ready pure core behind feature tiers and version all serialized IR documents strictly (`SCHEMA_VERSION = 1`). |
| [`adr/0004-kleene-dag-gates-and-early-exit-cancellation.md`](adr/0004-kleene-dag-gates-and-early-exit-cancellation.md) | Evaluate static DAG gates in Kleene 3-valued logic and back `!` early-exit arms with Unix process-group cancellation. |

## Code, Agent Bundles & Policies

- **Rust crate:** [`crates/machine/src/lib.rs`](../crates/machine/src/lib.rs), [`crates/machine/src/std.machine`](../crates/machine/src/std.machine)
- **Complete example fixture:** [`crates/machine/tests/factory/`](../crates/machine/tests/factory/)
- **Agent bundles:** [`llms.txt`](../llms.txt), [`llms-full.txt`](../llms-full.txt)
- **Policies:** [`CHANGELOG.md`](../CHANGELOG.md), [`CONTRIBUTING.md`](../CONTRIBUTING.md), [`GOVERNANCE.md`](../GOVERNANCE.md), [`SECURITY.md`](../SECURITY.md)
