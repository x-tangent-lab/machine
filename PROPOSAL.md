# Proposals for extending `machine`

Status: **Draft proposal** — nothing in `lib/machine` is changed until approved.

Each proposal below is independent and can be adopted, adjusted, or declined on its own. Every proposal preserves `machine`'s core invariants: everything is known before a run, transitions and outcomes stay explicit, `check` remains decidable, `explore` stays exact, and `Flat` and `Position` remain plain serializable data.

---

## Summary

| # | Proposal | Kind | Solves |
| --- | --- | --- | --- |
| 1 | Static dependency graphs (DAGs) inside parallel execution | Language + `Flat` + runtime | Non-series-parallel workflows (e.g. shared build feeding parallel tests and an end-to-end step) without duplicating work |
| 2 | Disambiguate anonymous sibling states during flattening | Flattening (`expand`) | Collisions like `all(a & b), all(c & d)` (`all`) and `all((a, b) & (c, d))` (`run/^`) without synthetic wrapper machines |
| 3 | Concurrency limit on `Flat::run` | Runtime + CLI | Bounding parallel tasks (`-j` / `concurrency`) to avoid CPU/memory/lock contention |
| 4 | Tagged live output streaming & process-group cancellation | Runtime (`Running`) | Observing long parallel commands live without raw byte interleaving, and stopping child processes cleanly on `SIGINT`/`SIGTERM` or cancellation |
| 5 | Fix `$` trailing-whitespace round-trip & format AST directly | Parser + formatter + library API | Silent command corruption / `fmt` refusal on `$` lines ending in `\` + whitespace, and avoiding text-escaping round-trips for code generators |
| 6 | Built-in command timeouts & fail-fast cancellation | Language + runtime (optional) | Portable per-command timeouts mapped to `@timeout`, and cancelling unneeded branches once `any` or a fail-fast group has decided |

---

## 1. Static dependency graphs (DAGs) for parallel work

### Problem

Today `machine` expresses concurrency only through `a & b` (`Does::Parallel(Vec<Flat>)`), where branches run completely independently and join only at the end. Combined with sequences (`a, b`), this can represent only **series-parallel** (N-free) partial orders.

A common workflow shape cannot be represented without duplicating a step (running it twice):

```text
a ──► c
     ▲
b ───┼──► d
```

For example: `end-to-end` needs `api-build` and `web-build`, while `api-tests` needs only `api-build` and should run in parallel with `web-build` and `end-to-end`. Because branches under `&` cannot wait for a node in another branch, callers must either refuse the graph or add artificial serialization (`end-to-end` waiting on `api-tests` and `web-tests`).

### Proposed model

Add a static **DAG step** (either as a generalization of `Does::Parallel` or a sibling variant `Does::Graph`) holding a fixed, statically acyclic list of named nodes, where each node has:
- a local name (unique within the graph step),
- a `Flat` sub-machine to run,
- a static list of predecessor node indices (`after: Vec<usize>`).

**Execution semantics:**
- Nodes with no predecessors start immediately in parallel (identical to `Does::Parallel` when all `after` lists are empty).
- A node starts as soon as **every** predecessor in its `after` list has ended with `@ok(...)`.
- If any predecessor ends with a non-`@ok` outcome (e.g. `@fail`, `@exhausted`, `@timeout`, or a custom outcome), every node that depends on it (directly or transitively) never starts and records a blocked outcome.
- Once every node has either ended or been marked blocked, the step ends with the list of node outcomes in declaration order — matching how `&` ends with a list of outcomes, so `std: all` and standard list patterns work on it directly.

**How blocked nodes fit the type system (two options for the owner):**
- **Option A — Built-in `@blocked` outcome (or standard outcome name `blocked`):** A node with predecessors has effective outcome type `<its outcomes> | blocked` (omitting `blocked` when all predecessors can only end with `@ok`). If a predecessor failed, that predecessor's `@fail(...)` is already in the list, so `std: all` (`[..., @fail as F, ...]`) still reports the root failure; custom arms can inspect which nodes were `blocked`.
- **Option B — Explicit dependency trigger:** Keep the `@ok` trigger as default, or allow matching which predecessor outcomes unlock a node later without breaking the base model. (Option A is simpler and sufficient for the common case.)

**Impact across `machine`:**
- **`Flat` & `Position`:** Each node in `Position` has one of four serializable states (`Pending`, `Running(Position)`, `Ended(Val)`, `Blocked`). `at(&position)` returns tasks for all `Running` nodes; `next(&position, state, outcome)` advances one node, unlocks newly ready nodes, marks newly blocked nodes, and emits the outcome list when all nodes settle. `save` and `resume` keep working unchanged.
- **`check`:** Rejects cycles among `after` edges at load time, and checks each node's `Flat` sub-machine independently. Since the graph is finite and acyclic and every node terminates, the graph step is guaranteed to terminate.
- **`explore`:** Explores each node's `Flat` independently and derives the reachable outcome combinations respecting dependency blocking (with the existing cap on explored combinations).
- **`graph` (DOT):** Draws each node in its dashed box inside the parallel cluster, with directed dependency edges between node boxes.

### Syntax options (owner's call)

Two ways to write a DAG step in `.machine` files, respecting the existing symbol-based style:

- **Option 1 — Dependency operator inside `&` (minimal grammar addition):**
  Allow optional `name:` labels and `< dep1 & dep2` (or `<-`) on elements of a parallel list:
  ```machine
  check = all(
    api-build
    & web-build
    & api-tests < api-build
    & web-tests < web-build
    & end-to-end < api-build & web-build
  )
  ```
  When a node simply calls a machine with no arguments, the machine's name is its node name; otherwise an explicit label (`a: build(TARGET = api)`) names it. Plain `a & b` is the special case with no `<` edges.

- **Option 2 — Indented graph block on a state:**
  Keep `&` strictly for independent branches and introduce an explicit multi-line graph step under a state (e.g. `run: graph` or `{ ... }`), with one node per line.

Option 1 keeps `all(...)`, list outcomes, and single-step machines uniform with the smallest grammar change.

---

## 2. Disambiguate anonymous sibling states in `expand`

### Problem

Today `expand.rs` refuses valid series-parallel compositions because unnamed intermediate states collide:
- `all(a & b), all(c & d)` fails with `two states would be named 'all'` (both calls derive their state name from the callee `all`).
- `all((a, b) & (c, d))` fails with `two states would be named 'run/^'` (both inline sequences share the end state name `run/^`).
- Even `p1 = a, b; p2 = c, d; all(p1 & p2)` fails with `two states would be named 'run/^'`, forcing callers to wrap every sequence in a boilerplate single-state machine (`p1 -> @ok(...) | @fail(...)` / `run: a, b` / `@ as END -> ^END`).

### Proposed change

1. When flattening a sequence or parallel list, detect sibling prefix collisions and disambiguate colliding unnamed entries deterministically by position (e.g. `all-1`, `all-2` or `run/1/^`, `run/2/^`) while leaving non-colliding names completely unchanged (preserving backwards compatibility for all existing state names, logs, and tests).
2. Optionally allow explicit labels on anonymous sequence/parallel items (covered by Option 1 of Proposal 1) when readable state names are wanted.

---

## 3. Concurrency limit on `Flat::run`

### Problem

`Flat::run` (`src/run.rs`) spawns an OS thread for every ready task simultaneously with no bound. Large parallel states or item matrices can saturate CPU/RAM or contend on shared tool locks.

### Proposed change

- Add a concurrency setting (e.g. `max_parallel: Option<usize>`, where `None` means unlimited — preserving current behavior):
  - Library: `Flat::run_with` or a `RunOptions` struct passed to a runner method (keeping `Flat::run` unchanged or delegating to it).
  - Command: an optional `concurrency` (or `jobs`) key in the `clic` chain (`concurrency = 4`).
- Implementation is local to the dispatch loop in `src/run.rs`: maintain a ready queue of `fresh` tasks and spawn new threads only while `running < limit`, dispatching queued tasks as running tasks complete.
- No change to the language, `Flat`, `Position`, `check`, `explore`, or `save`/`resume`.

---

## 4. Tagged live streaming output & clean process-group cancellation

### Problem

1. **Unprefixed, interleaved live output:** With `Running { show: true, .. }`, `finished()` writes raw byte chunks from all parallel commands directly to `stderr` (`src/run.rs:421-423`). Lines from concurrent steps interleave mid-line with no indication of which state produced them. Callers that want readable output must set `show = false` and wait until a command finishes, making long-running steps appear hung.
2. **Orphaned child processes on stop:** Sending `SIGINT` or `SIGTERM` to a `machine` process alone terminates `machine` while leaving its spawned `/bin/sh` child processes running in the background. There is also no library hook to cancel an in-flight `Flat::run`.

### Proposed change

1. **Per-state output streaming hook:**
   - Add an optional output callback on `Running` (or a `shell_with` method) receiving `(stream: OutputStream, chunk_or_line: &str)` (or line-buffered per-state streaming with an optional `show_prefix: bool` mode on `Running` that prefixes complete lines with `[<state>] ` while holding the stderr lock).
   - Keep full stdout/stderr capture into `@ok(output, errors)` / `@fail(status, output, errors)` unchanged.
2. **Process-group management & cancellation:**
   - On Unix, spawn each command in its own process group (`process_group(0)` via `CommandExt`) and track active child PGIDs while a run is active.
   - Support an explicit cancellation signal (e.g. `Arc<AtomicBool>` or channel passed to the runner, wired to `SIGINT`/`SIGTERM` in `src/main.rs`): when triggered, send `SIGTERM` to every active child process group, wait briefly for graceful exit, then send `SIGKILL`, and return a clean stopped/cancelled error instead of leaving orphans.

---

## 5. Fix `$` trailing-whitespace round-trip & support formatting an AST directly

### Problem

1. **Command corruption / layout refusal bug (`src/parse.rs` & `src/layout.rs`):**
   - `parse::logical` (`src/parse.rs:239`) calls `text.trim_end()`, and `parse::tokens` (`src/parse.rs:361`) calls `text[at + 1..].trim()` on `$ ...` commands.
   - `layout` strips trailing spaces on every line.
   - Consequently, a `$` command containing a trailing escaped space (e.g. `$ printf "%s|" a\ `):
     - Silently loses the trailing space when run alone (executing `printf "%s|" a\` instead of `printf "%s|" a\ `).
     - Fails `machine::format` with `the layout would make this file mean something else: it is left as it is` when followed by another line, because stripping the trailing space turns `\ ` into a trailing `\` line continuation on re-parse!
2. **No AST-to-text formatting:**
   - `machine` already exposes `machine::syntax` and `Program::of` so programs can build machines in code without string escaping, yet `machine::format` only accepts `&str`. Programs that want both programmatic construction and human-readable `.machine` output must still synthesize and escape source text by hand.

### Proposed change

1. **Fix trailing-whitespace handling on `$`:**
   - Either preserve trailing whitespace inside `$` command lines during parsing and formatting (escaping or refusing only truly ambiguous cases), **or** have `parse` reject a `$` line whose trailing `\` precedes only whitespace and document that commands requiring exact leading/trailing whitespace must use the `["/bin/sh", "-c", "..."]` argument-list form. (Preserving exact text after `$ ` or clearly rejecting at parse time prevents silent command corruption.)
2. **Add `format_module(&syntax::Module) -> String` (or `Display` on `syntax::Module`):**
   - Lets library callers construct `syntax::Module` directly (zero string-escaping bugs for `{{`, `\`, quotes, or newlines) and still print canonical formatted `.machine` text on demand.

---

## 6. Optional: built-in command timeouts & fail-fast cancellation

Lower priority, building naturally on Proposal 4's process-group management:

- **Per-command timeout:** Waits already accept a duration (`? "..." 1h`) and produce `@timeout`. Allowing an optional duration on a command step (e.g. `$ cargo test` with a timeout, or on the state header alongside caps) would give portable timeouts (macOS lacks GNU `timeout` by default), kill the entire process group cleanly, and surface `@timeout` directly in the type system instead of relying on exit code `124`.
- **Fail-fast / cancel-on-match for parallel & DAG states:** Today `any(a & b)` waits for *all* branches to finish before returning the first `@ok`. Allowing a parallel/DAG state (or `any`) to cancel still-running branches once its outcome is determined (or once any branch fails, in a fail-fast mode) avoids wasting compute on doomed runs.

---

## Suggested order

1. **Proposal 5** (bug fix + `format_module`) — small, low risk, immediate correctness win.
2. **Proposal 2** (anonymous sibling disambiguation) — small, isolated to `expand.rs`.
3. **Proposal 1** (static DAGs) — highest-leverage language/model extension.
4. **Proposals 3 & 4** (concurrency limit, tagged streaming, process-group cleanup) — runtime polish needed for production workloads.
5. **Proposal 6** (command timeouts & fail-fast) — only if needed after Proposal 4.
