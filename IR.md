# machine JSON IR (`schema_version = 2`)

This document specifies the versioned JSON wire formats produced and consumed by `machine`: compiled flat machines (`Flat`), execution positions (`Position`), pending tasks (`Task` / `Doing`), values (`Val`), exploration reports (`Exploration`), saved CLI runs (`Saved`), and CLI NDJSON event lines. It also specifies the deterministic stepping semantics so any runtime in any language can execute a verified `Flat` JSON document.

## Versioning

- Top-level `Flat`, `Position`, and `Saved` JSON objects carry `"schema_version": 2` (exposed as `machine::SCHEMA_VERSION`).
- Deserialization strictly requires `"schema_version": 2`. Missing or unsupported versions are rejected with an error.
- Nested sub-machines (`Branch` inside `parallel`, `body` inside `for-each` and `fold`) and nested branch positions (`active` inside `branches`) inherit the enclosing document's version and omit `schema_version`.
- Durations (`limit`) are serialized as human-readable duration strings via `humantime` (e.g. `"500ms"`, `"10m"`, `"1h30m"`). Timestamps (`since`, `until`) are RFC 3339 strings.
- Unless noted otherwise, enums use Serde's default externally tagged representation with `kebab-case` variant names, and empty collections or `None` fields are omitted on serialization and default to empty/`None` on deserialization.

---

## Values (`Val`)

Every runtime value serializes as JSON:

| Variant | JSON form | Example |
| --- | --- | --- |
| `Text` | JSON string | `"hello"` |
| `Number` | signed 64-bit JSON integer | `-3`, `42` |
| `List` | JSON array of `Val` | `["ci", "release"]` |
| `Record` | `{"record": "<Type>", "fields": { "<name>": <Val>, … }}` | `{"record":"Pr","fields":{"number":42,"url":"https://..."}}` |
| `Outcome` | `{"kind": "<Head>", "values": [ <Val>, … ]}` | `{"kind":"@fail","values":[1,"",""]}` |

`<Head>` is a JSON string: one of the five standard kinds (`"@ok"`, `"@fail"`, `"@exhausted"`, `"@timeout"`, `"@blocked"`) or a non-empty machine-defined name not starting with `"@"` (e.g. `"handed-over"`).

In `Work::Data` and `Wait.about` native JSON slots (`Data::Value`), records render as plain JSON objects of their fields (`{"number": 42, "url": "..."}`) rather than `{"record": …, "fields": …}` wrappers, matching `Reading::Record`.

---

## Flat Machine (`Flat`)

```json
{
  "schema_version": 2,
  "machine": "flow",
  "item": "optional-item",
  "start": "write",
  "states": {
    "<state-name>": { /* Step */ }
  }
}
```

| Field | Type | Notes |
| --- | --- | --- |
| `schema_version` | integer | Required on root `Flat`; must equal `2`. |
| `machine` | string | Source machine or branch label name. |
| `item` | string | Optional; present on item-expanded branch machines. |
| `start` | string | Entry state key in `states`. |
| `states` | object | Map from state name to `Step`. |

### `Step`

Each `Step` flattens its `Does` variant directly into the object alongside optional metadata:

| Field | Type | Notes |
| --- | --- | --- |
| *(flattened `Does`)* | object entry | Exactly one of `work`, `wait`, `parallel`, `for-each`, `fold`, `call`, `match`, `end`, `open`. |
| `renames` | array of `Rule` | Optional; applied before `arms`. |
| `arms` | array of `Rule` | Optional; tried in order. |
| `visits` | u32 | Optional; maximum entries per call before `@exhausted`. |
| `limit` | duration string | Optional; maximum duration for one run of `work` before `@timeout`. |
| `within` | array of `Call` | Optional; enclosing calls, outermost first. |
| `missing` | array of string | Optional; runtime values required by this state that were not provided at flatten time. |
| `samples` | array of `Val` | Optional; representative outcomes used by `explore`. |

### `Does`

| Key | Value | Meaning |
| --- | --- | --- |
| `"work"` | `Work` | Command line, argument list, or caller-interpreted JSON data. |
| `"wait"` | `Asking` | External wait with `about: Data`, optional `limit` duration string, and optional `answers: [string]`. |
| `"parallel"` | array of `Branch` | Sub-machines running side by side with optional static DAG dependency gates (`after: BranchDep`). |
| `"for-each"` | `ForEach` | Dynamic fan-out (`for`, `sequential: false`) or sequential iteration (`each`, `sequential: true`) running `body` once per element of runtime list `items`. |
| `"fold"` | `Fold` | Stateful sequential fold (`each ... with`) threading an accumulator from `init` across `items` through `body`. |
| `"call"` | `{"start": To}` | Enters a copied-in call, resetting visit counts for states under `<state>/`. |
| `"match"` | `Expr` | Evaluates `Expr` synchronously on entry and dispatches directly against `arms`. |
| `"end"` | `{}` | Terminal state of the machine. |
| `"open"` | `{}` | Unbound machine parameter; checkable and explorable, never runnable. |

### `Branch` and `BranchDep`

Each element of `"parallel"` holds the body of a `Flat` (without `schema_version`) plus an optional `BranchDep` gate (`after`, omitted when `None`):

```json
{
  "machine": "summary",
  "start": "run/summary",
  "states": { ... },
  "after": {
    "all": [
      { "on": { "branch": 0, "when": [ { "outcome": { "head": "@ok" } }, { "outcome": { "head": "skipped" } } ] } },
      { "on": { "branch": 1 } }
    ]
  }
}
```

| `BranchDep` variant | JSON form | Meaning |
| --- | --- | --- |
| `On` | `{"on": {"branch": <usize>, "when": [Pat, …]}}` | Satisfied when branch `branch` ends matching at least one pattern in `when` (`when` is omitted when empty, meaning default `@ok`). |
| `All` | `{"all": [BranchDep, …]}` | Conjunction (`,`): satisfied when every child is `True`; falsified as soon as any child is `False`. |
| `Any` | `{"any": [BranchDep, …]}` | Disjunction (`\|`): satisfied as soon as any child is `True`; falsified only when every child is `False`. |

Every referenced `branch` index satisfies `branch < branch_index` (topological source order), and `All`/`Any` groups are non-empty.

### `ForEach`

`"for-each"` holds the runtime list expression, the slot key bound per element, an optional `sequential` flag (omitted when `false`), and the body flat machine (without `schema_version`):

```json
{
  "items": { "slot": "fan:TARGETS" },
  "slot": "@for:T",
  "sequential": true,
  "body": {
    "machine": "work",
    "item": "T",
    "start": "work",
    "states": { ... }
  }
}
```

### `Fold`

`"fold"` holds the runtime list expression, the per-element slot key, the initial accumulator expression, the accumulator slot key, and the body flat machine (without `schema_version`):

```json
{
  "items": { "slot": "run:FILES" },
  "slot": "@for:F",
  "init": { "known": 0 },
  "acc_slot": "@acc:CUR",
  "body": {
    "machine": "apply",
    "item": "F",
    "start": "apply",
    "states": { ... }
  }
}
```

### `Work`

| Variant | JSON form |
| --- | --- |
| `Command` | `{"command": {"line": [Piece, …], "environment": [[name, Expr], …]}}` |
| `Arguments` | `{"arguments": {"arguments": [[Piece, …], …], "environment": [[name, Expr], …]}}` |
| `Data` | `{"data": Data}` |

Empty `environment` arrays are omitted.

### `Call`

`{"state": "<call-state>", "machine": "<callee-name>", "item": "<optional-item>"}`

### `Rule` and `To`

```json
{
  "early": true,
  "patterns": [ /* Pat */ ],
  "written": "![..., @fail as F, ...]",
  "to": { /* To */ }
}
```

`early` is omitted when `false`.

| `To` variant | JSON form |
| --- | --- |
| `Enter` | `{"enter": {"state": "<name>", "binds": [[slot_key, Expr], …]}}` (`binds` omitted when empty) |
| `Feed` | `{"feed": {"state": "<name>", "outcome": Expr}}` |
| `End` | `{"end": {"state": "<name>", "outcome": Expr}}` |
| `Rename` | `{"rename": Expr}` |

### `Pat`, `PatField`, and `Reading`

| `Pat` variant | JSON form |
| --- | --- |
| `Outcome` | `{"outcome": {"head": "<Head>", "fields": [PatField, …], "bind": "<NAME>"}}` (`fields`, `bind` optional) |
| `Kind` | `{"kind": {"bind": "<NAME>"}}` (`bind` optional) |
| `Anything` | `{"anything": {"bind": "<NAME>"}}` (`bind` optional) |
| `List` | `{"list": {"fields": [PatField, …], "bind": "<NAME>"}}` (`bind` optional) |
| `Literal` | `{"literal": {"value": Val, "bind": "<NAME>"}}` (`bind` optional) |
| `Bind` | `{"bind": {"name": "<NAME>", "reading": Reading}}` (`reading` optional) |

| `PatField` variant | JSON form |
| --- | --- |
| `Literal` | `{"literal": Val}` |
| `Bind` | `{"bind": {"name": "<NAME>", "reading": Reading}}` (`reading` optional) |
| `Any` | `"any"` |
| `Rest` | `"rest"` |
| `Pattern` | `{"pattern": Pat}` |

| `Reading` variant | JSON form |
| --- | --- |
| `Text` / `Number` / `Any` | `"text"` / `"number"` / `"any"` |
| `List` | `{"list": Reading}` |
| `Record` | `{"record": {"ty": "<Type>", "fields": [[name, Reading], …]}}` |

### `Expr`, `Piece`, and `Data`

| `Expr` variant | JSON form |
| --- | --- |
| `Known` | `{"known": Val}` |
| `Slot` | `{"slot": "<state:NAME>"}` |
| `Bound` | `{"bound": "<NAME>"}` (special `"^"` refers to the whole matched outcome) |
| `Missing` | `{"missing": "<NAME>"}` |
| `Field` | `{"field": [Expr, "<field>"]}` |
| `Text` | `{"text": [Piece, …]}` |
| `Record` | `{"record": {"ty": "<Type>", "fields": [[name, Expr], …]}}` |
| `Outcome` | `{"outcome": {"head": "<Head>", "values": [Expr, …]}}` |

| `Piece` variant | JSON form |
| --- | --- |
| `Text` | `{"text": "<literal>"}` |
| `Fill` | `{"fill": Expr}` |

| `Data` variant | JSON form |
| --- | --- |
| `Text` | `{"text": [Piece, …]}` |
| `Value` | `{"value": Expr}` |
| `Other` | `{"other": <JSON value>}` |
| `List` | `{"list": [Data, …]}` |
| `Object` | `{"object": [[key, Data], …]}` |

---

## Position (`Position`)

```json
{
  "schema_version": 2,
  "state": "run",
  "visits": { "run": 1 },
  "branches": [
    { "active": { "state": "run/a", "visits": { "run/a": 1 } } },
    "pending",
    "blocked"
  ],
  "slots": { "fix:LINES": "TODO: fix me" },
  "ended": { "kind": "@ok", "values": [] }
}
```

| Field | Type | Notes |
| --- | --- | --- |
| `schema_version` | integer | Required on root `Position`; must equal `2`. Omitted inside `branches[*].active`. |
| `state` | string | Current state name in the enclosing `Flat`. |
| `visits` | object | Optional; map from state name to visit count (`u32`). |
| `branches` | array of `BranchState` | Optional; `"pending"`, `"blocked"`, or `{"active": <PositionBody>}`. |
| `slots` | object | Optional; map from `<state:NAME>` to `Val`. |
| `ended` | `Val` | Optional; present once this machine has ended. |

---

## Pending Tasks (`Task` and `Doing`)

Each task returned by `Flat::at(&position)` serializes as:

```json
{
  "state": "verify/todo/look",
  "doing": { "command": { "line": "grep TODO note.txt" } },
  "entry": 1,
  "limit": "30s"
}
```

| `Doing` variant | JSON form |
| --- | --- |
| `Command` | `{"command": {"line": "<shell>", "environment": [[k, v], …]}}` |
| `Arguments` | `{"arguments": {"arguments": ["prog", …], "environment": [[k, v], …]}}` |
| `Data` | `{"data": <JSON value>}` |
| `Wait` | `{"wait": {"about": <JSON value>, "limit": "<dur>", "answers": ["yes", …]}}` |

Empty `environment`, empty `answers`, and `None` `limit` are omitted.

---

## Exploration (`Exploration` and `Ending`)

```json
{
  "ends": {
    "^@ok": { "paths": 1, "shortest": ["run:@ok", "^@ok"], "longest": ["run:@ok", "^@ok"] }
  },
  "unreached": [],
  "untaken": [],
  "refused": [],
  "cut_short": false
}
```

`untaken` and `refused` hold `[state, arm_or_outcome]` string pairs.

---

## Diagnostics (`Diagnostic` and `ParseError`)

Structured diagnostics returned by `Program::load`, `Program::of`, `Program::flatten`, `Program::check_all`, and `Flat::check` serialize as:

```json
{
  "file": "entry.machine",
  "line": 5,
  "message": "look can end with @fail(...), which no arm takes"
}
```

| Field | Type | Notes |
| --- | --- | --- |
| `file` | string | Optional; source file path for load/flatten diagnostics. |
| `line` | integer | Optional; 1-indexed source line number when known. |
| `state` | string | Optional; flat state name for `Flat::check` diagnostics. |
| `message` | string | Human-readable description of the problem. |

`ParseError` serializes as `{"line": <usize>, "message": "<string>"}`.

---

## CLI Wire Formats

### NDJSON Event Lines (`machine run` / `machine resume`)

Printed one JSON object per line on stdout:

| Event | JSON line |
| --- | --- |
| Work started | `{"start": "<state>"}` |
| Wait started | `{"wait": "<state>", "about": <JSON value>}` |
| State finished | `{"state": "<state>", "outcome": "<printed Val>"}` |
| Run finished | `{"ended": "<printed Val>"}` |

### `machine explore` NDJSON Lines

One line per end: `{"end": "<state>", "paths": <u64>, "shortest": […], "longest": […]}`; followed by non-empty diagnostic lines `{"unreached": […]}`, `{"untaken": ["<state>:<arm>", …]}`, `{"refused": ["<state>:<outcome>", …]}`, and `"cut-short"` if truncated.

### Saved Run File (`Saved`, `save=<path>`)

```json
{
  "schema_version": 2,
  "machine": { /* Flat (with schema_version: 2) */ },
  "answer": null,
  "running": {
    "show": true,
    "logs": null,
    "prefix": [],
    "before": null,
    "after": null,
    "dir": null,
    "env": {}
  },
  "concurrency": 4,
  "run": {
    "waiting": {
      "position": { /* Position (with schema_version: 2) */ },
      "waits": {
        "<state>": { "since": "2026-12-06T22:00:00Z", "until": "2026-12-06T23:00:00Z" }
      }
    }
  }
}
```

When finished, `"run"` is `{"ended": {"state": "<end-state>", "outcome": <Val>}}`. Optional `concurrency` is omitted when unbounded; optional `until` is omitted for waits without a limit.

---

## Deterministic Stepping Semantics

Any conformant runtime executing a `Flat` IR validates structural integrity (`flat.start` exists in `flat.states`, every `To::Enter`/`Feed`/`End` target exists in `flat.states`, every `Branch.after` index is strictly less than its branch index, and nested `Parallel` branches / `ForEach` / `Fold` bodies satisfy the same invariants; `Position` references existing states and matching parallel branch counts) and implements three pure operations:

1. **`start(flat) -> Position`:** Initialize `state = flat.start`, empty `visits`/`branches`/`slots`, `ended = None`, then `enter(pos, flat.start)`.
2. **`enter(pos, state)`:**
   - If `step.visits` is `Some(cap)` and `pos.visits[state] >= cap`: do not increment visits or run renames; dispatch `@exhausted` directly against `step.arms`.
   - Otherwise, if `step.does` is not `End`: increment `pos.visits[state]` by 1.
   - `Call { start }`: delete every key in `pos.visits` starting with `"{state}/"`, then `follow(pos, start, {})`.
   - `Match(expr)`: evaluate `expr` against `pos.slots` and call `feed(pos, state, value)`.
   - `Parallel(branches)`: set `pos.branches = [Pending; branches.len()]`, run `settle_branches`, then:
     - if every branch has an outcome (`Active` with `ended != None`, or `Blocked` → `@blocked`), `feed(pos, state, Val::List(outcomes))`;
     - else test leading `early: true` arms in order against the partial tuple `Vec<Option<Val>>` (`None` for `Pending` or active-not-ended); if one matches, clear `pos.branches` and `follow(pos, arm.to, bound)`;
     - else pause at `pos`.
   - `ForEach { items, slot, sequential, body }`: evaluate `items` against `pos.slots`; refuse if not `Val::List(elements)`. If `elements` is empty, clear `pos.branches` and `feed(pos, state, Val::List([]))`. When `sequential` is `false`, start `body` once per element with `pos.slots` cloned plus `slot -> element` into `pos.branches = [Active(started), …]`, then `feed` if all ended, else test leading `early: true` arms against the partial tuple, else pause at `pos`. When `sequential` is `true`, initialize `pos.branches = [Pending; elements.len()]` and run `settle_sequential_for_each`: in a loop (bounded by `MOVES`), if every branch has ended clear `pos.branches` and `feed(pos, state, Val::List(outcomes))`; else test leading `early: true` arms against the partial tuple and if matched clear `pos.branches` and `follow`; else if any `Active` branch is unfinished pause at `pos`; else start the first `Pending` index `i` with `slot -> elements[i]` into `pos.branches[i] = Active(started)` and repeat.
   - `Fold { items, slot, init, acc_slot, body }`: evaluate `items` (refusing if not `Val::List(elements)`) and `init` (`init_val`) against `pos.slots`. If `elements` is empty, clear `pos.branches` and `feed(pos, state, Val::Outcome(@ok, [init_val]))`. Otherwise initialize `pos.branches = [Pending; elements.len()]` and run `settle_fold`: in a loop (bounded by `MOVES`), inspect the last `Active` branch (if any): if unfinished pause at `pos`; if ended with `@ok(next_acc)` (exact 1 value), either clear `pos.branches` and `feed(pos, state, Val::Outcome(@ok, [next_acc]))` when it was the last element, or advance to `idx + 1` with `acc = next_acc`; if ended with any other outcome, clear `pos.branches` and `feed(pos, state, outcome)`. When no branch is active yet, start index `0` with `acc = init_val`. Starting index `i` clones `pos.slots`, inserts `slot -> elements[i]` and `acc_slot -> acc`, starts `body`, stores `pos.branches[i] = Active(started)`, and repeats.
   - `Work` / `Wait` / `Open` / `End`: pause at `pos`.
3. **`settle_branches(branches, pos)`:** In index order `0..branches.len()`, for each `Pending` branch evaluate `branch.after` (defaulting to `True({})` when `None`) in Kleene 3-valued logic over `pos.branches.map(outcome)`:
   - `On { branch, when }`: `Unknown` if `branch` has no outcome yet; `True(bound)` for the first pattern in `when` (or `@ok` when `when` is empty) that matches its outcome (evaluating typed `Reading`s); else `False`.
   - `All(items)`: `False` if any child is `False`; else `True(merged_bindings)` if every child is `True`; else `Unknown`.
   - `Any(items)`: `True(bound)` for the first child in order that is `True`; else `False` if every child is `False`; else `Unknown`.
   - If the gate evaluates to `False`, set `pos.branches[i] = Blocked`. If it evaluates to `True(bound)`, start `branch.flat` with a clone of `pos.slots` extended by `"@dag:{name}" -> val` for each `(name, val)` in `bound` and set `pos.branches[i] = Active(started)`. If `Unknown`, remain `Pending`.
4. **`at(flat, pos)`:** If `pos.ended` is `Some(v)`, return `End(pos.state, v)`. Otherwise return `Pending(tasks)` collecting `Work`/`Wait` tasks (recursing into `Active` branches of `Parallel`, and into `Active` branches `i` of `ForEach` and `Fold` while prefixing each inner task's `state` with `"{pos.state}/{i}/"`), filling `Piece`/`Data`/`environment` from `pos.slots` (in `Work::Arguments`, a single-piece `Piece::Fill` evaluating to `Val::List` expands into one argument per element).
5. **`next(flat, pos, state, outcome)`:**
   - If `pos.ended` is `Some(_)`, refuse.
   - If `pos.state` is `Work`/`Wait` and `pos.state == state`, run `feed(pos, state, outcome)`.
   - If `pos.state` is `Parallel(branches)`, find the `Active` branch containing `state`, advance it recursively, run `settle_branches`, then either `feed` if all branches have outcomes or check leading `early: true` arms against the partial tuple; if an early arm matches, clear `pos.branches` and `follow`.
   - If `pos.state` is `ForEach { sequential, body, .. }`, match `state` as `"{pos.state}/{i}/{inner}"`, advance `pos.branches[i]` with `body.advance(branch_pos, inner, outcome)`, then run `settle_sequential_for_each` when `sequential` is `true`, or else either `feed` if every branch has ended or check leading `early: true` arms against the partial tuple (clearing `pos.branches` and following on an early match).
   - If `pos.state` is `Fold { body, .. }`, match `state` as `"{pos.state}/{i}/{inner}"`, advance `pos.branches[i]` with `body.advance(branch_pos, inner, outcome)`, and run `settle_fold`.
   - **`feed(pos, state, outcome)`:** Apply the first matching rule in `step.renames` (if any), then the first matching rule in `step.arms` (binding `"^"` to `outcome`), and `follow` its `To` target (`Enter` evaluates `binds` into `pos.slots` then calls `enter`; `Feed` evaluates `outcome` then calls `feed`; `End` evaluates `outcome` and sets `pos.state` and `pos.ended`). Refuse if no arm matches or if a single step exceeds 100,000 internal moves.
   - **Kind hierarchy in `Pat::Outcome`:** `@fail` matches `@fail`, `@exhausted`, `@timeout`, and `@blocked`; all other heads match exact equality. `Pat::Kind` (`@`) matches any non-`Named` head.
   - **Partial matching for `early: true` arms:** Only `Pat::List` with `bind: None` matches partial tuples. `[Rest, found, Rest]` scans left-to-right skipping `None` slots and returns the first matching finished slot. Positional patterns align fields against `branches.len()`, skipping `Rest` and requiring `Some(val)` at every non-`Rest` slot.
