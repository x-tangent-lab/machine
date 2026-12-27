# ADR 0003: Pure `wasm32`-Ready Core and Strictly Versioned JSON IR

Scope: Explains the three-tier Cargo feature split and why `Flat`, `Position`, and `Saved` exchange strictly versioned `SCHEMA_VERSION = 1` JSON validated by a language-neutral conformance suite.

## Status

Accepted

## Context

State machines checked by `machine` need to run in heterogeneous hosts: a standalone CLI executing shell commands, embedded Rust services dispatching custom JSON work to APIs or databases, browser/Wasm tools checking and stepping machines client-side, and non-Rust runtimes executing precompiled graphs. Coupling the compiler or state stepper to `std::fs`, threads, or `/bin/sh` blocks Wasm and custom executors, while unversioned JSON silently misinterprets incompatible wire payloads.

## Decision

1. **Three additive Cargo feature tiers:**
   - `--no-default-features`: pure platform-independent core (`parse`, `syntax`, `Program::of`, `Program::check`, `flatten`, `Flat`, `check`, `explore`, `graph`, `start`/`at`/`next`, `format`, `format_module`, `Val`) with zero OS/filesystem/thread/shell dependencies, verified on `wasm32-unknown-unknown`.
   - `run`: adds filesystem loading (`Program::load`), multi-threaded execution (`Flat::run`, `Flat::run_with`), and shell work/wait runners (`Running`, `answer`).
   - `command` (default, implies `run`): adds the `machine` CLI binary powered by `clic`.
2. **Strict `SCHEMA_VERSION = 1` wire framing:** top-level `Flat`, `Position`, and `Saved` JSON objects serialize `"schema_version": 1` and reject missing or mismatched versions on deserialization. Nested sub-machines and branch positions inherit the enclosing document version.
3. **Panic-free untrusted IR validation:** `Flat::check`, `Flat::validate_position`, and internal move guards (`MOVES = 100_000`) refuse structurally corrupted or cyclic externally deserialized JSON without panicking.
4. **Language-neutral golden conformance suite:** `conformance/` specifies format, static check, stepping (with exact `Flat` JSON and `Position` round-trips), and exploration vectors runnable by any implementation.

## Alternatives Considered

- **Single monolithic crate always requiring `std::process` and `clic`:** rejected because Wasm and embedded library callers would pay unnecessary dependencies and lose cross-platform portability.
- **Unversioned or lenient JSON deserialization:** rejected because silent defaults on mismatched IR versions corrupt paused workflow runs during upgrades.

## Consequences

- Any service can persist `Flat` and `Position` as JSON between steps, resume across processes or machines, and validate corrupted snapshots safely.
- Every future breaking IR change increments `SCHEMA_VERSION` cleanly and is enforced at deserialization time.
- Pure-core CI checks guarantee `wasm32-unknown-unknown` compatibility never regresses.

## Reversal Threshold

Revisit only if the pure core needs to be split into a separate published crate (`machine-core`) for independent semver cadence from the CLI binary.
