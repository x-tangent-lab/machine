# ADR 0004: Kleene 3-Valued DAG Gates and Process-Group Early-Exit Cancellation

Scope: Explains why static `&` DAG dependencies evaluate in Kleene 3-valued logic with static diamond pruning and why `!` early-exit arms and time limits isolate shell commands in Unix process groups.

## Status

Accepted

## Context

Parallel workflow stages frequently need conditional fan-in (`deploy` runs after `build(@ok(IMG))`, `alert` runs on `build(@fail) | test(@fail)`), typed payload passing between branches, and prompt cancellation when an early-exit arm (`std: fail-fast` or `std: race`) or a step time limit fires. Naive boolean evaluation blocks OR-gates until every predecessor finishes, while naive `Child::kill` leaves grandchild processes running in the background after cancellation or timeout.

## Decision

1. **Topological `&` / `<` DAGs with Kleene 3-valued gates:** predecessors must appear earlier in the `&` list (enforcing acyclicity by construction). Gates (`dep`, `dep(P1 | P2)`, `(d1, d2)`, `(d1 | d2)`) evaluate over `{True, False, Unknown}` as branches complete: a branch starts as soon as its gate becomes `True` (receiving matched `@dag:<NAME>` bindings) and becomes `@blocked` immediately when its gate becomes `False`.
2. **Exact static diamond checking (`DagState`):** compile-time planning tracks transitive ancestor cones and prunes impossible combinations (`[@ok, @blocked]`, contradictory diamonds) so unreachable arms and unsatisfiable gates are refused before execution without exponential blowup on disjoint branches.
3. **`!` early-exit arms on parallel and sequential `each` states:** leading `!` arms match partial completion snapshots (`...` skips unfinished branches) and exit the state immediately on match.
4. **Unix process-group isolation (`setpgid` / `killpg`):** every shell command or argument list launched by `Running` or `answer` runs in its own process group so timeouts, `Cancel`, `SIGINT`/`SIGTERM`, and `!` early-exit cancellation terminate the entire process tree cleanly.

## Alternatives Considered

- **Wait for all predecessors before evaluating `|` gates:** rejected because an `alert < (a(@fail) | b(@fail))` branch should fire as soon as either branch fails, not wait on a slow sibling.
- **Kill only the direct child PID on timeout or cancellation:** rejected because `/bin/sh -c` pipelines spawn child subshells and tools that leak as orphan processes.

## Consequences

- Conditional fan-in, value-passing DAGs, and failure alerts stay statically verified for exhaustiveness, reachability, and satisfiability.
- `fail-fast`, `race`, work timeouts, and `Ctrl-C` checkpointing clean up whole command trees with zero leaked child processes.
- Shell command execution (`run` / `command`) targets Unix process-group semantics, while the pure core remains completely OS-independent.

## Reversal Threshold

Revisit process-group isolation only when adding native Windows job-object support for the `run` feature.
