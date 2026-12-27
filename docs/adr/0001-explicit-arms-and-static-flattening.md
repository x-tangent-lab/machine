# ADR 0001: Explicit Arms, Acyclic Calls, and Cap-Bounded Flattening

Scope: Explains why every outcome requires an explicit arm, why machine calls cannot recurse, and why static calls flatten into one finite `Flat` state graph checked by per-call visit caps.

## Status

Accepted

## Context

Workflow definitions written in YAML, TOML, or general-purpose scripting languages hide failure handling behind implicit fallthrough, unchecked retries, and dynamic recursion. Bugs surface only mid-run after external side effects have already occurred, and neither exhaustive reachability analysis nor static termination checks are possible.

## Decision

1. **Every outcome requires an explicit arm:** nothing advances automatically on `@ok`, and no failure propagates silently. Shared arms before the first state reduce repetition without hiding transitions.
2. **Acyclic call graph flattened to `Flat`:** static calls (`m(...)`) cannot form cycles; flattening inlines every static call into qualified state names (`verify/todo/look`) while modular checking (`Program::check`) validates each reachable machine once in post-order.
3. **Call-scoped visit caps bound every loop:** cyclic state transitions are accepted only when every cycle passes a capped state (`state[N]:`) whose enclosing machine stays active across the entire loop, and `@exhausted` / `@timeout` must be handled locally rather than escaping a machine with states.
4. **Immutable state and lexical parameters:** values are bound once and never mutated or shadowed; loops pass updated state explicitly through state parameters or stateful `each ... with` folds.

## Alternatives Considered

- **Implicit `@ok` fallthrough to the next state:** rejected because reordering states silently changes control flow and hides missing arms.
- **Unbounded recursion or general runtime graph construction:** rejected because it breaks finite flattening, static termination guarantees, and bounded path exploration.

## Consequences

- Every unhandled outcome, unreachable arm, dead state, and unbounded loop is refused with file and line diagnostics before any command runs.
- `Flat::explore` and `Flat::graph` operate directly on a self-contained finite graph with zero runtime call stack.
- Legitimate dynamic iteration over runtime lists uses dedicated statically checked constructs (`for`, `each`, and `each ... with`) rather than dynamic graph building.

## Reversal Threshold

Revisit only if a core use case requires unbounded recursive workflow invocation that cannot be expressed with capped loops, `for`/`each`, or `each ... with` folds and justifies giving up finite flattening and static termination checking.
