# Using `machine`: Guide and Cookbook

This guide teaches how to model workflows in `machine`, pick the right construct, run machines from the CLI, embed the Rust library, and fix common static refusals. For the normative language and API reference see [spec.md](spec.md); for the formal mathematical semantics see [reference/model.md](reference/model.md); for the JSON wire format see [reference/ir.md](reference/ir.md).

---

## 1. Mental Model in Five Minutes

Four ideas explain almost everything in `machine`:

1. **Machines and states are functions.** A machine declares its inputs (values or other machines) and every outcome it can end with (`-> @ok | @fail(...)`). Each state inside it can take its own parameters (`fix(LINES): ...`), and transitions pass arguments to the next state (`-> fix(LINES)`) or end the machine (`^@ok`).
2. **Values are immutable.** A name is bound once and never mutated or shadowed. To carry updated state across loop iterations, pass the new value to a state parameter (or use a stateful `each ... with` fold).
3. **Control flow is pure and checked before any work runs.** Shell commands (`$`), argument lists (`[…]`), caller data (`{…}`), and external waits (`?`) are leaf effects. Every transition, type, pattern, DAG gate, and loop cap is statically verified before a single command executes.
4. **All static calls flatten into one finite graph.** Machines cannot recurse; instead, loops live inside states and must be bounded by visit caps (`state[3]:`). A compiled machine (`Flat`) and its current run state (`Position`) are self-contained versioned JSON (`schema_version = 1`).

---

## 2. Your First Machine

Here is a self-contained workflow that builds, runs tests with a 2-minute time limit, retries fixes up to 3 times, and reports a clean outcome:

```machine
build = ["cargo", "build", "--quiet"]

ci -> @ok | @fail(...)
  @fail as F                    -> ^F

  compile: build
    @ok                         -> test
  test[3] 2m: $ cargo test
    @ok                         -> ^@ok
    @fail(*, OUT, *)            -> autofix(OUT)
    @timeout                    -> ^@fail(timed-out)
    @exhausted                  -> ^@fail(too-many-retries)
  autofix(LOG): $ printf '%s\n' "$LOG" | ./scripts/autofix.sh
    @ok                         -> test
```

Notice what the checker enforces for you here:

- **Entry state:** execution starts at the first state (`compile`).
- **No shell where none is needed:** `["cargo", "build", "--quiet"]` runs directly without `/bin/sh`, while `$ cargo test` runs through `/bin/sh`.
- **Environment passing:** `autofix(LOG)` automatically exposes `LOG` as an environment variable `"$LOG"` to its command (no shell injection).
- **Shared arm:** `@fail as F -> ^F` above the first state catches any unhandled failure in `compile` or `autofix`, keeping state arms concise.
- **Local cap & timeout handling:** `[3]` adds `@exhausted` and `2m` adds `@timeout` to `test`'s outcomes. Neither may escape `ci` directly, so `test` translates them into `@fail(too-many-retries)` and `@fail(timed-out)`.

Create a small TOML config beside `ci.machine`:

```toml
# ci.toml
entry = "ci.machine"
start = "ci"
```

Then validate, inspect, visualize, and run it:

```console
$ machine check -c ci.toml
$ machine explore -c ci.toml
$ machine graph -c ci.toml | dot -Tsvg -o ci.svg
$ machine run -c ci.toml
```

---

## 3. Choosing the Right Construct

| What you need | Write | Execution | Outcome shape | Early exit (`!`) |
| --- | --- | --- | --- | --- |
| Run steps in order, stopping on first non-`@ok` | `a, b, c` | Sequential | Non-`@ok` of earlier steps \| last step | Automatic on non-`@ok` |
| Run a fixed set of tasks side by side | `a & b` | Concurrent | Fixed list `[OutA, OutB]` | Yes |
| Fixed concurrent tasks with ordering, filters, or data handoff | `b(X) < a(@ok(X))` | Concurrent (Kleene 3-valued DAG) | Fixed list (adds `@blocked` when gate can fail) | Yes |
| Fan out over a runtime list in parallel | `job(X) for X in XS` | Concurrent | Variable list `[Out]` (`[]` if empty) | Yes |
| Iterate over a runtime list one by one, collecting outcomes | `job(X) each X in XS` | Sequential | Variable list `[Out]` (`[]` if empty) | Yes (skips remaining items) |
| Iterate over a runtime list threading state across items | `step(X, S) each X in XS with S = INIT` | Sequential | `@ok(T)` \| non-`@ok` of `step` | Automatic on non-`@ok` |
| Branch synchronously on a value, field, list, or bound outcome | `match EXPR` | Synchronous (no I/O) | Arm transitions | N/A |
| Standard workflow combinators | `use std: all, any, fail-fast, race, retry, fallback, with-cleanup` | Delegates | Polymorphic | Built into `fail-fast` / `race` |

**Rules of thumb:**

- Prefer **static `&` + `<` DAGs** whenever the task structure is known ahead of time — the compiler proves reachability, prunes contradictory/tautological diamonds, and verifies value-passing types statically.
- Use **`for`** when items come from a runtime list and are independent; use **`each`** when items must run strictly in order (e.g. rolling deployments) so a `!` early exit stops before touching later items; use **`each ... with`** when each item computes the next immutable state for the following item.
- Use **`match`** for pure routing instead of running a shell command just to inspect a parameter, record field, or list length.

---

## 4. Cookbook: Common Patterns

### 4.1 Modules, Imports, and Inner Machines

A `.machine` file is a module and a folder is a namespace. Split reusable steps and types into library files; keep helper machines that only make sense inside one workflow as **inner machines** (indented under their parent, where `^^` ends both inner and parent at once).

<!-- module-set: checks.machine, release.machine -->
```machine
# checks.machine
lint = ["cargo", "clippy", "--", "-D", "warnings"]
unit = ["cargo", "test", "--quiet"]
```

```machine
# release.machine
use checks: lint, unit
use std: all

release(TAG) -> @ok | @fail(...)
  @fail as F                    -> ^F

  verify: check-all
    @ok                         -> publish
  publish: ["git", "tag", "{{TAG}}"]
    @ok                         -> ^@ok

  check-all -> @ok
    run: all(lint & unit)
      @ok                       -> ^@ok
      @fail as F                -> ^^F
```

Notice `^^F` inside `check-all`: if either `lint` or `unit` fails, it ends both `check-all` and the enclosing `release` machine in one step — which is why `check-all`'s own header declares only `-> @ok`!

### 4.2 Typed Records and Parsing JSON in Arms

Commands always end with `@ok(STDOUT, STDERR)` where both fields are `Text`. Add a type annotation on an arm binding (`ART: Artifact`) to parse `STDOUT` as strict JSON right inside the pattern match.

```machine
type Artifact = (sha: Text, size: Number)

package -> @ok(Artifact) | @fail(...)
  build: $ ./scripts/build-json.sh
    @ok(ART: Artifact, *)       -> announce(ART)
    @ok(*, *)                   -> ^@fail(bad-json)
    @fail as F                  -> ^F
  announce(ART: Artifact): ["echo", "built {{ART.sha}} ({{ART.size}} bytes)"]
    @ok                         -> ^@ok(ART)
    @fail as F                  -> ^F
```

Two important details:

1. **Always keep a fallback `@ok(*, *)` arm** after `@ok(ART: Artifact, *)`: the command's stdout is `Text`, and invalid JSON fails the typed pattern rather than crashing.
2. **Value interpolation rules:**
   - In `["echo", "built {{ART.sha}}"]` (no shell), `{{…}}` interpolates directly into an argument string without shell parsing.
   - In `$ …` (shell command), prefer environment variables (`"$TAG"`); `{{!NAME}}` explicitly opts in to pasting text into shell code.
   - In `{…}` caller data or `? {…}` waits, a standalone `"{{ART}}"` emits native JSON (`{"sha": "...", "size": 123}`), while `"tag-{{TAG}}"` interpolates into a JSON string.

### 4.3 Static DAG Pipelines (Filtered, Disjunctive, and Value-Passing Edges)

Inside a `&` parallel list, `<` declares dependencies on earlier branches (giving explicit `label: expr` names whenever a machine is called more than once or needs a clear handle):

- `deploy < build` waits for `build` to end with `@ok`.
- `deploy(IMG) < build(@ok(IMG))` waits for `@ok(IMG)` and binds `IMG` into `deploy`'s scope.
- `notify < (test(@fail) | deploy(@fail))` fires as soon as *either* predecessor fails (Kleene 3-valued `|` short-circuits without waiting for the other branch).

```machine
build -> @ok(Text) | @fail(Text)
  run: $ ./scripts/build-image.sh
    @ok(IMG, *)                 -> ^@ok(IMG)
    @fail(*, *, ERR)            -> ^@fail(ERR)

test(IMG) -> @ok | @fail(Text)
  run: ["test", "-n", "{{IMG}}"]
    @ok                         -> ^@ok
    @fail(*, *, ERR)            -> ^@fail(ERR)

deploy(IMG) -> @ok | @fail(Text)
  run: ["./scripts/deploy.sh", "{{IMG}}"]
    @ok                         -> ^@ok
    @fail(*, *, ERR)            -> ^@fail(ERR)

alert(MSG) -> @ok
  run: ["./scripts/alert.sh", "{{MSG}}"]
    @ok                         -> ^@ok
    @fail                       -> ^@ok

pipeline -> @ok(Text) | @fail(...)
  run: build
      & test(IMG) < build(@ok(IMG))
      & deploy(IMG) < (build(@ok(IMG)), test)
      & alert(ERR) < (test(@fail(ERR)) | deploy(@fail(ERR)))
    [@ok(IMG), @ok, @ok, @blocked] -> ^@ok(IMG)
    [..., @fail as F, ...]         -> ^F
```

Notice how precise the checker is here:

- In `alert(ERR) < (test(@fail(ERR)) | deploy(@fail(ERR)))`, both sides of `|` bind the same name `ERR` with the same type `Text`.
- When `build`, `test`, and `deploy` all succeed, the DAG checker knows `alert`'s gate is false, so `alert`'s slot is `@blocked` and `[@ok(IMG), @ok, @ok, @blocked]` matches cleanly.

### 4.4 Dynamic Iteration: `for`, `each`, and Stateful `each ... with` Folds

When the list of targets is only known at runtime, choose between three list constructs:

```machine
use std: fail-fast

deploy-one(REGION) -> @ok(Text) | @fail(Text)
  run: ["./scripts/deploy.sh", "{{REGION}}"]
    @ok(ID, *)                  -> ^@ok(ID)
    @fail(*, *, ERR)            -> ^@fail(ERR)

# 1. Parallel fan-out: deploys to every region at once, cancelling on first failure.
deploy-parallel(REGIONS: [Text]) -> @ok([@ok(Text)]) | @fail(Text)
  run: fail-fast(deploy-one(R) for R in REGIONS)
    @ok(IDS)                    -> ^@ok(IDS)
    @fail as F                  -> ^F

# 2. Rolling sequential rollout: deploys one region at a time; if region 0 fails,
#    later regions are never started.
deploy-rolling(REGIONS: [Text]) -> @ok([@ok(Text)]) | @fail(Text)
  run: fail-fast(deploy-one(R) each R in REGIONS)
    @ok(IDS)                    -> ^@ok(IDS)
    @fail as F                  -> ^F

# 3. Stateful sequential fold: threads an immutable accumulator across every item.
apply-patch(PATCH, STATE) -> @ok(Text) | @fail(Text)
  run: ["./scripts/apply.sh", "{{PATCH}}", "{{STATE}}"]
    @ok(NEXT, *)                -> ^@ok(NEXT)
    @fail(*, *, ERR)            -> ^@fail(ERR)

apply-all(PATCHES: [Text], BASE) -> @ok(Text) | @fail(Text)
  run: apply-patch(P, CUR) each P in PATCHES with CUR = BASE
    @ok(FINAL)                  -> ^@ok(FINAL)
    @fail as F                  -> ^F
```

Empty lists are always safe: `for` and `each` return `[]`, while `each ... with CUR = BASE` returns `@ok(BASE)`. Because a fold returns `@ok(T) | Rest` rather than a list of outcomes, it composes directly inside sequences and DAGs without needing `all`.

### 4.5 Pure Synchronous Branching with `match`

`match EXPR` evaluates a parameter, record field, list, or bound outcome synchronously without running external work. String literals in `match` arms must be quoted (`"prod"`, `"staging"`).

```machine
type Request = (env: Text, targets: [Text])

deploy-target(ENV, TARGET) -> @ok | @fail(...)
  run: ["./scripts/deploy.sh", "{{ENV}}", "{{TARGET}}"]
    @ok                         -> ^@ok
    @fail as F                  -> ^F

route(REQ: Request) -> @ok | @fail(...)
  @fail as F                    -> ^F

  check-targets: match REQ.targets
    []                          -> ^@fail(no-targets)
    [ONLY]                      -> check-env(ONLY)
    [FIRST, ...]                -> check-env(FIRST)
  check-env(TARGET): match REQ.env
    "prod"                      -> deploy-target("prod", TARGET)
    "staging"                   -> deploy-target("staging", TARGET)
    *                           -> ^@fail(unknown-env)
  deploy-target(ENV, TARGET): deploy-target(ENV, TARGET)
    @ok                         -> ^@ok
```

Notice `check-targets`: `[]`, `[ONLY]`, and `[FIRST, ...]` cover every possible list length (`0`, `1`, `2+`), so no catch-all `*` arm is required. In `check-env`, `Text` is infinite, so `*` is required (and duplicate `"prod"` arms are refused).

### 4.6 Standard Library Combinators and Outcome Renaming

`use std: ...` ships with every program:

- `all(jobs)` — wait for every branch; `@ok([Ok])` if all succeed, else the first `@fail` in declaration order.
- `any(jobs)` — wait for every branch; first `@ok` in declaration order, else `@fail([Err])`.
- `fail-fast(jobs)` — like `all`, but cancels remaining branches immediately via `!` on the first `@fail`.
- `race(jobs)` — like `any`, but cancels remaining branches immediately via `!` on the first `@ok`.
- `retry(job, RETRIES = 2)` — run `job` once plus up to `RETRIES` retries on `@fail`.
- `fallback(first, second)` — run `second` only if `first` ends with `@fail`.
- `with-cleanup(body, cleanup)` — always run `cleanup` after `body` and return `body`'s exact outcome.

You can also rename outcomes right at a call site (`@fail(1, ...) -> @ok`):

```machine
use std: fallback, retry, with-cleanup

primary = $ ./scripts/fetch-primary.sh
mirror = $ ./scripts/fetch-mirror.sh
cleanup = ["rm", "-rf", ".tmp"]

fetch -> @ok(Text, Text) | @fail(...)
  run: with-cleanup(fallback(retry(primary, RETRIES = 2), mirror), cleanup)
    @ok(OUT, ERR)               -> ^@ok(OUT, ERR)
    @fail as F                  -> ^F
```

### 4.7 External Waits, Timeouts, and Pause/Resume

A `?` state pauses the machine for an external answer (with an optional duration limit) and ends with `@ok(Text) | @fail | @timeout`:

```machine
deploy-with-approval(TAG) -> @ok | rejected | @fail(...)
  approve: ? "Approve deploy of {{TAG}}?" 24h
    @ok(yes)                    -> ship
    @ok(no)                     -> ^rejected
    @ok(*)                      -> ^@fail(unexpected-answer)
    @timeout                    -> ^@fail(approval-expired)
    @fail                       -> ^@fail(approver-error)
  ship: ["./scripts/deploy.sh", "{{TAG}}"]
    @ok                         -> ^@ok
    @fail as F                  -> ^F
```

When running unattended (e.g. a CI job or webhook worker), pass `save=run.json`:

```console
$ machine run -c deploy.toml --arg.TAG=v2.0.3 save=run.json
# Exits with code 75 (EX_TEMPFAIL) once only unanswered waits remain.

# Later, feed the answer and resume:
$ printf 'approve yes\n' | machine resume run.json
```

If an external system (like a ticket tracker or chat bot) handles approvals, configure `answer = "./scripts/poll-approval.sh"`: `machine` invokes it with `MACHINE_STATE`, `MACHINE_ABOUT`, `MACHINE_LIMIT`, and `MACHINE_ANSWERS`; printing a line answers immediately, while printing nothing leaves the wait pending (saving and exiting 75 when `save` is set).

---

## 5. Running from the CLI

Every CLI option can live in one or more TOML/JSON config files (`-c`) and be overridden on the command line (`--flag` or `key=value`):

```toml
# flow.toml
entry = "release.machine"
start = "release"
library = ["lib"]
dir = "."
logs = "logs"
concurrency = 4
prefix = ["time", "-p"]

[arg]
TAG = "v2.0.3"

[env]
RUST_BACKTRACE = "1"
```

Common commands:

```console
# Canonical formatting (check in CI without modifying files)
$ machine fmt --check .

# Static verification (exit 0 when clean; --json for structured diagnostics)
$ machine check -c flow.toml
$ machine check -c flow.toml --json

# Symbolic path exploration (path counts, shortest/longest traces, untaken arms)
$ machine explore -c flow.toml

# Export compiled JSON IR (schema_version = 1) or Graphviz DOT
$ machine flatten -c flow.toml > flow.flat.json
$ machine graph -c flow.toml | dot -Tsvg -o flow.svg

# Run with overrides and durable pause/resume
$ machine run -c flow.toml --arg.TAG=v2.0.4 concurrency=2 save=run.json
$ machine resume run.json
```

Exit codes: `0` on success, `1` on validation/runtime error (or `fmt --check` mismatch), `2` on CLI usage error, `75` when saved for later resume, and `128 + signal` after checkpointing on `SIGINT`/`SIGTERM` when `save` is configured.

---

## 6. Embedding the Rust Library

`machine` offers three Cargo feature tiers:

```toml
# Pure platform-independent core (zero OS/thread/shell deps; compiles on wasm32)
machine = { version = "2", default-features = false }

# Core + filesystem module loader + multi-threaded runner + shell execution
machine = { version = "2", default-features = false, features = ["run"] }

# Everything above + the `machine` CLI binary (default)
machine = "2"
```

### Pure Step-by-Step Core (Custom Runners, Services, WASM)

Use `{…}` data steps (`Work::Data`) when your Rust program — rather than `/bin/sh` — executes each state's work. The kernel never mutates state or touches the OS:

```rust,ignore
use std::collections::BTreeMap;
use machine::{At, Doing, Program, Val, parse};

let entry = parse(source)?;
let program = Program::of(entry, &BTreeMap::new())?;
assert!(program.check_all(&BTreeMap::new()).is_empty());

let flat = program.flatten(Some("flow"), &args)?;
assert!(flat.check().is_empty());
flat.check_runnable()?;

let mut pos = flat.start()?;
loop {
    match flat.at(&pos) {
        At::End(_state, outcome) => break outcome.clone(),
        At::Pending(tasks) => {
            // Execute any pending task (concurrently if desired) and feed back its Val outcome.
            let task = &tasks[0];
            let outcome = match &task.doing {
                Doing::Data(json) => run_my_effect(json),
                Doing::Wait { about, .. } => poll_my_wait(about),
                _ => Val::fail(),
            };
            pos = flat.next(&pos, &task.state, &outcome)?;
        }
    }
}
```

Both `Flat` and `Position` implement `serde::Serialize` and `serde::Deserialize` (`schema_version = 1`), so you can persist `pos` to a database or queue between steps and resume in another process.

### Multi-Threaded Runner (`features = ["run"]`)

With `run` enabled, use `Program::load(entry, &roots)` and `flat.run_with(work_fn, wait_fn, RunOptions { concurrency: Some(4), cancel: Some(cancel), .. })` — or pass `Running::default()` to run `$` / `[…]` commands with Unix process-group cleanup on timeout, cancellation, or `!` early exit. See [spec.md](spec.md) for the full API signature list.

---

## 7. Troubleshooting Static Refusals

Because `machine` proves exhaustiveness, reachability, and termination ahead of time, most bugs surface immediately during `machine check`. Here are the most common refusals and how to fix them.

### Missing fallback after a JSON-typed binding

<!-- refuse: which no arm takes -->
```machine
type Info = (name: Text)

bad -> @ok(Info) | @fail(...)
  parse: $ ./scripts/info.sh
    @ok(INFO: Info, *)          -> ^@ok(INFO)
    @fail as F                  -> ^F
```

**Why:** `$` returns `Text`, and malformed stdout might not parse as `Info`.
**Fix:** Add `@ok(*, *) -> ^@fail(bad-json)` after the typed arm.

### Unreachable arm (shadowed or duplicate literal)

<!-- refuse: can never match -->
```machine
bad(ENV) -> @ok
  pick: match ENV
    "prod"                      -> ^@ok
    "prod"                      -> ^@ok
    *                           -> ^@ok
```

**Why:** The second `"prod"` arm was already subtracted from `Text`'s excluded-literal set by the first `"prod"` arm. (The same refusal fires when a specific failure arm like `@fail(1, ...)` is placed after a broad `@fail` arm.)
**Fix:** Remove the duplicate or put more specific arms before broader ones.

### `@exhausted` or `@timeout` escaping a machine

<!-- refuse: route it by name -->
```machine
bad -> @ok | @fail(...)
  work[3]: $ ./scripts/flaky.sh
    @ok                         -> ^@ok
    @fail as F                  -> ^F
```

**Why:** `@fail` matches `@exhausted`, so `@fail as F -> ^F` would let `@exhausted` escape `bad`. Run limits belong to the machine that declared them.
**Fix:** Handle `@exhausted` (and `@timeout`) explicitly before `@fail`, e.g. `@exhausted -> ^@fail(retries-exhausted)`.

### Unbounded loop (missing cap or cap inside a re-entered call)

<!-- refuse: can go round for ever -->
```machine
inner -> @ok | @fail(...)
  step[2]: $ ./scripts/try.sh
    @ok                         -> ^@ok
    @exhausted                  -> ^@fail(inner-exhausted)
    @fail                       -> step

outer -> @ok | @fail(...)
  run: inner
    @ok                         -> ^@ok
    @fail                       -> run
```

**Why:** `inner`'s `[2]` cap resets every time `outer` re-enters `run`, so `outer`'s loop `run -> run` has no cap that stays alive along the cycle.
**Fix:** Put the cap on `run` in `outer` (`run[3]: inner` with an `@exhausted` arm).

### Shadowing an immutable value

<!-- refuse: values never change -->
```machine
bad(X) -> @ok
  step: $ echo "$X"
    @ok(X, *)                   -> ^@ok
    @fail                       -> ^@ok
```

**Why:** Values in `machine` are immutable and cannot be shadowed in inner scopes, arms, `for`/`each` loops, or `<` DAG bindings.
**Fix:** Pick a distinct name (e.g. `@ok(OUT, *)`).

### Contradictory DAG diamond

<!-- refuse: can never start -->
```machine
decide -> @ok | @fail
  run: $ ./scripts/decide.sh
    @ok                         -> ^@ok
    @fail                       -> ^@fail

left = ()
right = ()
join = ()

bad -> @ok
  run: decide & left < decide(@ok) & right < decide(@fail) & join < (left, right)
    *                           -> ^@ok
```

**Why:** `left` runs only when `decide` ends `@ok`, and `right` runs only when `decide` ends `@fail`, so `join < (left, right)` can never have both predecessors succeed at once.
**Fix:** Use disjunction `join < (left | right)` if you want `join` to run after whichever branch executed.
