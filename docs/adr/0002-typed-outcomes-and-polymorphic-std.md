# ADR 0002: Typed Outcomes and Polymorphic `std` Combinators

Scope: Explains why outcomes are typed values with a fixed kind hierarchy and why standard combinators (`all`, `any`, `fail-fast`, `race`, `retry`, `fallback`, `with-cleanup`) live in `std.machine` using upper-bounded outcome polymorphism.

## Status

Accepted

## Context

Workflow runners typically hardcode combinators such as parallel join, race, retry, fallback, and cleanup as special compiler AST nodes or runtime primitives. Each hardcoded combinator duplicates type-checking rules, diverges from user-defined machines, and forces callers to lose precise payload types through erased catch-all failures.

## Decision

1. **Outcomes are first-class typed values:** every machine header declares the exact union of outcomes it can end with (`@ok(...)`, `@fail(...)`, `@exhausted`, `@timeout`, `@blocked`, or machine-defined names). Commands produce `@ok(Text, Text) | @fail(Number, Text, Text)`.
2. **Single kind hierarchy:** `*` matches any value, `@` matches any standard kind, `@fail` subsumes `@exhausted`, `@timeout`, and `@blocked`, and custom names match only themselves or `*`.
3. **Upper-bounded outcome polymorphism:** machines declare outcome type parameters (`<Ok: @ok(...), Err: @fail(...)>`, `<Out>`) inferred structurally at call sites and checked against declared bounds.
4. **Standard library in `.machine` source:** `crates/machine/src/std.machine` defines `all`, `any`, `fail-fast`, `race`, `retry`, `fallback`, and `with-cleanup` purely in the language itself, with zero compiler intrinsics.

## Alternatives Considered

- **Built-in keyword combinators in the parser and flattener:** rejected because it bloats the language grammar, duplicates checking logic, and prevents users from writing equally precise custom combinators.
- **Untyped outcome unions in `std`:** rejected because wrapping a call in `retry(...)` or `with-cleanup(...)` would erase exact `@ok(...)` / `@fail(...)` payload types for callers.

## Consequences

- Combinators preserve exact caller outcome types through arbitrary nesting (`with-cleanup(retry(fail-fast(...)), cleanup)`).
- User-defined higher-order machines get the exact same type inference and exhaustiveness guarantees as `std`.
- `std.machine` acts as a continuous smoke test of the type system and formatter.

## Reversal Threshold

Revisit only if a new combinator requires runtime semantics that cannot be lowered through existing `Step` forms and outcome polymorphism.
