# `machine` Conformance Suite

Language-neutral golden test vectors for verifying compliance with [docs/spec.md](../docs/spec.md) and [docs/reference/ir.md](../docs/reference/ir.md) (`schema_version = 1`). Any compiler, formatter, checker, explorer, or standalone `Flat` IR runtime in any language can execute these vectors.

## Suites

### `format/vectors.json`

Array of formatting vectors:
- Valid vector: `{"name", "input", "expected"}` — formatting `input` must produce `expected`, formatting `expected` must be idempotent, and parsing `input` and `expected` must yield equal ASTs.
- Invalid vector: `{"name", "input", "error_line"}` — parsing/formatting `input` must fail at `error_line` (1-indexed).

### `check/vectors.json`

Array of compilation and static-checking vectors:
- Fields: `name`, `source`, optional `modules` (`{"path.machine": "..."}`), optional `start` (when omitted, checks every top-level machine and type via `check_all`), optional `args` (`{"NAME": <Val JSON>}`), `ok` (`true` or `false`), and optional `contains` (required substring in refusal/check diagnostics when `ok` is `false`).

### `step/*.json`

One JSON document per semantic domain (`caps_and_calls`, `dag_and_blocked`, `early_exit`, `data_and_records`):
- Compilers verify that flattening `source` (with `modules`, `start`, `args`) equals `flat` (`schema_version = 1`).
- Standalone IR runtimes load `flat` directly and execute each trace in `traces`:
  - `start(flat)` must produce `initial_pending` (`Task[]`) or `initial_end` (`{"state", "outcome"}`).
  - Each step feeds `(state, outcome)` to `next(flat, pos, state, outcome)` and asserts `expect_pending` (`Task[]`), `expect_end` (`{"state", "outcome"}`), or `expect_refused: true`.
  - Serializing and deserializing `Position` at every step must preserve `schema_version = 1` and yield an equal position.

### `explore/vectors.json`

Array of exploration vectors:
- Fields: `name`, `source`, optional `modules`, `start`, optional `args`, and `expected` (`Exploration` JSON as specified in [docs/reference/ir.md](../docs/reference/ir.md)).
