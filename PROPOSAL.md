# Proposals for extending `machine`

Status: **Draft proposal** — nothing in `machine` is changed until approved.

Each proposal below is independent and can be adopted, adjusted, or declined on its own. Every proposal preserves `machine`'s core invariants: everything is known before a run, transitions and outcomes stay explicit, `check` remains decidable, `explore` stays exact, and `Flat` and `Position` remain plain serializable data.

*(Previously proposed `$` trailing-whitespace refusal and `format_module` shipped in Phase 1.)*

---

## Summary

| # | Proposal | Phase | Kind | Solves |
| --- | --- | --- | --- | --- |
| 1 | Disambiguate anonymous sibling states and allow optional labels | Phase 2 | Flattening (`expand`) + syntax | Collisions like `all(a & b), all(c & d)` and `all((a, b) & (c, d))` (`run/^`) without synthetic wrapper machines |
| 2 | Static dependency graphs (DAGs) unified into `Does::Parallel` | Phase 2 | Language + `Flat` + runtime | Non-series-parallel workflows without duplicating steps or adding a second parallel runtime model |
| 3 | Unified runner options: work-only concurrency limit, tagged live output, process-group cleanup, and embedding config | Phase 2 | Runtime + CLI | Bounding parallel work without deadlocking waits, clean `SIGINT`/`SIGTERM` and `answer` timeout cleanup, live streaming hooks, and per-run `dir`/`env` |
| 4 | Small generality improvements (library checks, typed JSON in `Data`, negative numbers, list/record CLI args) | Phase 2 | Compiler + CLI | Checking standalone `.machine` libraries, structured JSON payloads in `Work::Data`, negative literals, and parity between TOML args and library `Val` |
| 5 | Optional: step timeouts and pure short-circuit cancellation | Phase 2 (optional) | Language + `Flat` + runtime | Portable per-step timeouts mapped to `@timeout`, and deterministic early-exit cancellation driven by `Flat::at` |
| 6 | Pure platform-independent core (`wasm32`-ready) & versioned JSON IR spec | Phase 3 | Crate structure + spec | Embedding `machine`'s compiler, checker, explorer, and pure stepper on any platform (including WASM) and executing verified `Flat` IR from other languages |

---

## 1. Disambiguate anonymous sibling states & optional labels

### Problem

Today `src/expand/` refuses valid series-parallel compositions because unnamed sibling states collide:
- `all(a & b), all(c & d)` fails with `two states would be named 'all'` (both calls derive their state name from `all`).
- `all((a, b) & (c, d))` fails with `two states would be named 'run/^'` (both inline sequences share `run/^`).
- Calling the same machine twice with different arguments in one sequence or parallel list (`build(A) & build(B)`) collides on `build`.

### Proposed change

1. When compiling a sequence or parallel list, detect sibling prefix collisions and deterministically suffix only colliding unnamed entries (e.g. `all-1`, `all-2` or `run/1/^`, `run/2/^`) while leaving non-colliding state names unchanged. Disambiguation is applied at the **prefix** level so `Does::Call`'s `state.starts_with("{call}/")` cap-reset invariant stays intact.
2. Allow optional explicit labels (`label: expr`) on sequence/parallel items for human-readable state names in logs, DOT graphs, and `explore` (shared directly with Proposal 2's DAG node names).

---

## 2. Static dependency graphs (DAGs) unified into `Does::Parallel`

### Problem

Today `a & b` (`Does::Parallel(Vec<Flat>)`) expresses only independent branches joining at the end. Combined with sequences `(a, b)`, this represents only **series-parallel** (N-free) partial orders, so common shapes like:

```text
api-build ──► api-tests
    │
    ▼
end-to-end ◄── web-build ──► web-tests
```

cannot be expressed without duplicating a build or adding artificial serialization.

### Proposed model

Generalize `Does::Parallel` directly (rather than adding a separate `Does::Graph` variant) so a parallel step holds a statically acyclic list of named nodes, each with:
- a local name (unique within the parallel step),
- a `Flat` sub-machine to run,
- a static list of predecessor node indices (`after: Vec<usize>`, empty by default and omitted in JSON when empty).

Plain `a & b` is the special case where every `after` list is empty — one representation across `Flat`, `Position`, `check`, `explore`, and `graph`.

**Scope & execution semantics:**
- Control-flow dependencies only (like `,` sequences; explicit data flow stays in states and arms).
- Nodes are declared in (or outcomes emitted in) **topological order** so every predecessor appears before any dependent in the outcome list.
- Nodes with empty `after` start immediately in parallel; a node starts as soon as every predecessor in `after` has ended with `@ok(...)`.
- If any predecessor ends with a non-`@ok` outcome, all transitive dependents never start and record a blocked outcome. Because predecessors precede dependents in topological order, `std: all` (`[..., @fail as F, ...]`) always selects the root failure before any blocked dependent.
- **Open decision for the owner on blocked outcomes:** decide where `@blocked` sits in the outcome hierarchy (`@fail` vs. `@` vs. distinct non-failure kind, whether it may escape a machine, and how it behaves when a predecessor ends with a custom non-`@fail` outcome such as `handed-over`).

**Syntax (unambiguous grouping for multiple predecessors):**
Avoid using `&` as both node separator and dependency separator (`a < b & c` is ambiguous). Use `< dep` for one predecessor and `< (dep1, dep2)` for multiple:

```machine
check = all(
  api-build
  & web-build
  & api-tests < api-build
  & web-tests < web-build
  & end-to-end < (api-build, web-build)
)
```

Optional labels (`a: build(TARGET = api)`) name nodes whose step is not a bare machine call.

**Impact across `machine`:**
- **`Flat` & `Position`:** Each parallel node has serializable state (`Pending`, `Running(Position)`, `Ended(Val)`, `Blocked`). `at(&position)` returns tasks for `Running` nodes; `next()` advances one node, unlocks newly ready nodes, marks newly blocked nodes, and emits the outcome list when all nodes settle. `save`/`resume` work unchanged.
- **`check`:** Rejects cycles among `after` edges at load time and checks each node's `Flat` independently. Termination remains guaranteed.
- **`explore`:** Explores each node's `Flat` independently and applies arm-guided witness synthesis respecting dependency-blocking constraints.
- **`graph` (DOT):** Draws directed dependency edges between node boxes inside the parallel cluster.

---

## 3. Unified runner options: concurrency limit, live streaming, process-group cleanup, and embedding config

### Problem

1. **Unbounded threads:** `Flat::run` spawns an OS thread for every ready task simultaneously, which can saturate CPU/RAM or contend on tool locks on large parallel matrices.
2. **Interleaved live output:** `Running { show: true, .. }` writes raw chunks from concurrent commands directly to `stderr`, interleaving mid-line with no state attribution.
3. **Orphaned child processes:** `SIGINT`/`SIGTERM` on `machine` (and `answer()` timing out via `Child::kill()`) terminates `/bin/sh` without killing grandchild processes, and there is no library cancellation hook.
4. **Process-global working directory & environment:** `Running::shell` inherits process `cwd` and environment, making it awkward to run multiple machines concurrently in different workspaces inside one Rust process.
5. **Private pre-run validation:** `Flat::unrunnable()` is currently private, preventing async/custom step-by-step drivers from validating before stepping.

### Proposed change

Design one small, coherent runtime surface rather than piling up `run_with` / `shell_with` variants:

- **Keep `Running` pure serializable data** (preserving `Saved` JSON cleanly), and add optional:
  - `dir: Option<PathBuf>` (working directory for commands and hooks),
  - `env: BTreeMap<String, String>` (base environment overrides for a run).
- **Add `RunOptions` (passed to a single runner entry point; `Flat::run` delegates with defaults):**
  - `concurrency: Option<usize>` — bounds **work** tasks (`Command`, `Arguments`, `Data`) **only**; `Doing::Wait` tasks are never queued behind the concurrency limit so parallel waits can never starve work or deadlock at `concurrency = 1`.
  - Cancellation signal (e.g. `Arc<AtomicBool>` or cancellation token) wired to `SIGINT`/`SIGTERM` in `src/main.rs`.
  - Optional event / per-state line-buffered output hooks `(state, stream, line)` (flushing partial lines on EOF) so library callers and the CLI can format, shorten, or route live output cleanly without raw interleaving.
- **Unix process-group management:** Spawn commands in `Running::shell` and `answer()` in their own process group (`process_group(0)`), track active PGIDs, and on cancellation or `answer()` timeout send `SIGTERM`, wait a short grace period, then `SIGKILL` the entire process group.
- **Expose `Flat::unrunnable()`** (or `Flat::check_runnable() -> Result<(), Stopped>`) so async/custom callers driving `Flat::start`/`at`/`next` directly get the same pre-run validation as `Flat::run`.
- **CLI:** Add optional `concurrency` key to the `clic` chain (`concurrency = 4`), and clarify `answer` behavior on `resume` for already-asked waits.

---

## 4. Small generality improvements

Low-complexity additions that widen the use cases `machine` covers without changing its core model:

- **Check standalone library modules:** Allow checking every machine defined in a `.machine` file with its parameters treated as open (reusing the open-parameter machinery already in `src/expand/`), so shared libraries can be validated in CI without a dummy entry wrapper.
- **Typed JSON values in `Work::Data` and `Wait`:** Just as argument lists splat a standalone `"{{LIST}}"` into elements, allow embedding non-string typed values (`Number`, lists, records) as native JSON values inside `Work::Data` objects instead of forcing stringification.
- **Negative number literals:** Allow optional unary `-` on integer literals in `src/parse.rs` (`Val::Number` is already `i64`).
- **List and record CLI arguments:** Parse TOML arrays and tables under `arg.*` in `src/main.rs` into `Val::List` and records instead of stringifying them, matching what `Program::flatten` already accepts in Rust.

---

## 5. Optional: step timeouts & pure short-circuit cancellation

Lower priority, building on Proposal 3's process-group management:

- **Per-step timeout:** Because `$` takes the rest of its line literally, a duration cannot sit at the end of `$ ...`. Placing an optional duration on the state header (alongside caps) applies uniformly to `Command`, `Arguments`, and `Data` (passed in `Doing`, just like `Wait.limit`), kills process groups cleanly on Unix, and maps directly to `@timeout` in the type system instead of exit code `124`.
- **Pure short-circuit cancellation:** `std: all` and `any` are explicitly defined to return the first failure/success in *declaration order*; killing slower branches under `all`/`any` would make outcomes race-dependent. If early-exit cancellation is desired, model it explicitly as a short-circuit join where `Flat::next` immediately transitions out of the parallel state once decided, and have `Flat::run` cancel any in-flight task whose state disappears from `Flat::at(&position)`. That keeps `Flat`, `Position`, `check`, and `explore` pure and deterministic.

---

## 6. Phase 3: pure platform-independent core & versioned JSON IR

To make `machine` usable as a portable, host-agnostic state-machine standard beyond Unix shell workflows:

- **Feature-gate OS execution from the pure core:**
  - Core crate (default-free or `core` with only `serde`, `serde_json`, `humantime-serde`): `parse`, `load`/`Program::of`, `flatten`, `check`, `explore`, `graph`, `format`, `format_module`, and `Flat::start`/`at`/`next`. Zero Unix/shell/thread dependencies — compiles cleanly on Linux, macOS, Windows, and `wasm32`.
  - `shell` (or `run`) feature: `Flat::run`, `Running::shell`, `answer`, and Unix process-group management.
  - `command` feature: the `machine` CLI binary.
- **Versioned JSON IR specification (`Flat`, `Position`, `Val`, event lines):**
  - Document and version (`schema_version`) the compiled `Flat` and `Position` JSON schemas as a stable, language-neutral IR, backed by a golden conformance suite (`.machine` → `Flat` / `check` / `explore` / `fmt` / step traces) so runtimes in other languages or WASM playgrounds can verify compliance.

---

## Suggested order

1. **Proposal 1** (sibling disambiguation & labels) — small, unlocks Proposal 2 cleanly.
2. **Proposal 2** (static DAGs unified into `Does::Parallel`) — highest-leverage language/model extension.
3. **Proposal 3** (unified runner options, work-only concurrency, streaming, PGID cleanup, `dir`/`env`).
4. **Proposal 4** (standalone module checks, typed `Data` JSON, negative numbers, CLI list/record args).
5. **Proposal 5** (step timeouts & pure short-circuit cancellation) — only if needed after Proposal 3.
6. **Proposal 6** (pure core / `wasm32` split & versioned JSON IR spec) — Phase 3 release prep.
