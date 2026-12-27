# Mathematical Model and Operational Semantics of `machine`

This document defines the formal mathematical model of `machine`: its value and type domains, outcome-space lattice, pattern algebra, Kleene 3-valued static DAG semantics, call-scoped cap termination checking, small-step operational semantics, and symbolic exploration. For surface syntax, CLI, and library API rules see [spec.md](../spec.md); for the `schema_version = 1` JSON wire format see [ir.md](ir.md); for practical modeling patterns and tutorials see [guide.md](../guide.md).

---

## 1. Abstract Machine Overview

A compiled `machine` program (`Flat`) is a **finite-control, call-free transition system with immutable data, structured concurrency, and explicit external effects**:

$$M = (Q,\; q_0,\; \Delta,\; \text{cap},\; \text{limit},\; \mathcal{R},\; \mathcal{A})$$

where:

- $Q$ is a finite set of state names (qualified by call path, e.g. `verify/todo/look`) and $q_0 \in Q$ is the start state.
- $\Delta(q)$ is the step kind of state $q$: external `Work`, external `Wait`, static concurrent DAG `Parallel`, dynamic `ForEach` (parallel `for` or sequential `each`), stateful sequential `Fold` (`each ... with`), call entry `Call`, synchronous `Match`, terminal `End`, or unprovided parameter `Open`.
- $\text{cap}(q) \in \mathbb{N} \cup \{\bot\}$ is the per-call visit limit (`visits`) of state $q$; $\text{limit}(q) \in \mathbb{R}_{>0} \cup \{\bot\}$ is its wall-clock time limit.
- $\mathcal{R}(q)$ is an ordered list of outcome-renaming rules (`renames`) applied to the outcome of what $q$ runs.
- $\mathcal{A}(q)$ is an ordered list of transition arms (`arms`), partitioned into optional leading early-exit (`!`) arms followed by normal arms.

Unlike a classical finite-state automaton:

1. **States carry immutable environments and visit counters**, not mutable global variables. Every runtime value (`Val`) and execution snapshot (`Position`) is immutable; advancing a run is a pure function `next(Position, state, outcome) -> Result<Position, Refused>`.
2. **All static calls are acyclic and inlined** into $Q$ during flattening (`Flat`), while nested concurrent/looping steps (`Parallel`, `ForEach`, `Fold`) embed smaller checked `Flat` sub-machines inductively.
3. **External effects are completely separated from control flow.** The pure core never executes commands, spawns threads, or reads clocks; it exposes pending `Task`s via `at(Position)` and consumes completed `Val` outcomes via `next(...)`.

---

## 2. Value and Type Domains

### 2.1 Runtime Values ($\mathcal{V}$)

Runtime values (`Val`) form the inductive set $\mathcal{V}$:

$$\begin{aligned}
v \in \mathcal{V} \;\;::=\;\;& \text{Text}(s) \quad (s \in \Sigma^*) \\
\mid\;& \text{Number}(n) \quad (n \in [-2^{63},\, 2^{63}-1]) \\
\mid\;& \text{List}([v_0, \dots, v_{k-1}]) \quad (k \ge 0) \\
\mid\;& \text{Record}(R,\; \{f_1 \mapsto v_1, \dots, f_m \mapsto v_m\}) \\
\mid\;& \text{Outcome}(h,\; [v_0, \dots, v_{k-1}])
\end{aligned}$$

### 2.2 Outcome Heads ($\mathcal{H}$) and Kind Hierarchy

The set of outcome heads is the disjoint union of five standard kinds and user-defined names:

$$\mathcal{H} = \{\text{@ok},\; \text{@fail},\; \text{@exhausted},\; \text{@timeout},\; \text{@blocked}\} \;\sqcup\; \mathcal{N}$$

where $\mathcal{N} = \{s \in \Sigma^+ \mid s \text{ does not start with } \texttt{@}\}$.

Head matching defines a partial order $\preceq_{\mathcal{H}}$ (`under`):

$$h_1 \preceq_{\mathcal{H}} h_2 \iff h_1 = h_2 \;\lor\; \big(h_2 = \text{@fail} \land h_1 \in \{\text{@exhausted},\; \text{@timeout},\; \text{@blocked}\}\big)$$

In patterns, two wildcards sit above $\mathcal{H}$:

- `@` (`Pat::Kind`) matches any `Outcome(h, _)` with $h \notin \mathcal{N}$ (every standard kind, never a user-defined name).
- `*` (`Pat::Anything`) matches every value in $\mathcal{V}$.

```text
                *   (any value or outcome)
               / \
              @   named outcomes (e.g. handed-over), primitives, lists, records
             / \
          @ok   @fail
               /  |  \
      @exhausted @timeout @blocked
```

### 2.3 Value Types ($\mathcal{T}$)

Value types (`Ty`) are:

$$T \in \mathcal{T} \;\;::=\;\; \text{Text} \;\mid\; \text{Number} \;\mid\; [T] \;\mid\; \text{Record}(\text{id}, R) \;\mid\; \text{Out}(S) \;\mid\; \text{Any}$$

where `Any` (printed `...`) stands for an untyped runtime value (such as a field extracted through `...` or untyped `Data`), and `Out(S)` is the type of a bound outcome (or list of outcomes) belonging to outcome space $S$.

**Nominal record identity.** During compilation, every record definition carries a canonical pair $\text{id} = (\text{module\_idx}, \text{def\_idx})$. Two record types match iff their canonical IDs are equal when both are resolved, or their names are equal when comparing against an external unindexed `Val::Record`.

**Value-type compatibility** ($\sqsubseteq_{\mathcal{T}}$, `ty_fits`) is the smallest relation satisfying:

- $\text{Any} \sqsubseteq_{\mathcal{T}} T$ and $T \sqsubseteq_{\mathcal{T}} \text{Any}$ for all $T \in \mathcal{T}$ (gradual top/bottom for dynamic values);
- $[T_1] \sqsubseteq_{\mathcal{T}} [T_2] \iff T_1 \sqsubseteq_{\mathcal{T}} T_2$;
- $\text{Out}(S_1) \sqsubseteq_{\mathcal{T}} \text{Out}(S_2) \iff S_1 \sqsubseteq S_2$ (Section 3.2);
- $\text{Record}(\text{id}_1, R_1) \sqsubseteq_{\mathcal{T}} \text{Record}(\text{id}_2, R_2) \iff \text{matches}((\text{id}_1, R_1), (\text{id}_2, R_2))$;
- $\text{Text} \sqsubseteq_{\mathcal{T}} \text{Text}$ and $\text{Number} \sqsubseteq_{\mathcal{T}} \text{Number}$.

**Alternative unification** ($\sqcup_{\mathcal{T}}$, `unify_ty`) combines the types bound to the same name across `|` pattern alternatives or `|` DAG branches:

- $\text{Any} \sqcup_{\mathcal{T}} T = T \sqcup_{\mathcal{T}} \text{Any} = \text{Any}$;
- $\text{Out}(S_1) \sqcup_{\mathcal{T}} \text{Out}(S_2) = \text{Out}(S_1 \cup S_2)$;
- $[T_1] \sqcup_{\mathcal{T}} [T_2] = [T_1 \sqcup_{\mathcal{T}} T_2]$ when defined;
- matching `Record`s unify to the resolved one; identical scalar types unify to themselves; all other pairs are incompatible (refused statically).

---

## 3. Outcome-Space Lattice and Polymorphism

### 3.1 Shapes and Spaces

The static analyzer tracks abstract sets of values/outcomes as a **space** $S \in \mathcal{S}$, represented as a deduplicated finite disjunction of **shapes** $\sigma \in \text{Shape}$:

$$\begin{aligned}
\sigma \;\;::=\;\;& \text{Outcome}(h,\; F) && F ::= \text{Exact}([f_1, \dots, f_k]) \mid \text{Any}, \quad f_i ::= T \mid \text{Lit}(v) \\
\mid\;& \text{List}([S_0, \dots, S_{n-1}],\; \vec{d}) && \text{fixed-arity tuple with optional DAG gates } \vec{d} \\
\mid\;& \text{ListOf}(S_{\text{each}},\; \text{min},\; \text{max}) && \text{homogeneous list, } \text{min} \in \mathbb{N},\; \text{max} \in \mathbb{N} \cup \{\infty\} \\
\mid\;& \text{Value}(T,\; E) && \text{non-outcome value of type } T \text{ excluding literals } E \subseteq_{\text{fin}} \mathcal{V} \\
\mid\;& \text{Var}(\alpha,\; B) && \text{outcome type variable } \alpha \text{ bounded by space } B \\
\mid\;& \text{Anything} && \top \text{ (written } \texttt{*}\text{)}
\end{aligned}$$

The empty space $\bot = \emptyset$ denotes no reachable values. Built-in step spaces are:

- Shell command (`$`) and argument list (`[…]`): $\text{@ok}(\text{Text}, \text{Text}) \mid \text{@fail}(\text{Number}, \text{Text}, \text{Text})$.
- External wait (`?`): $\text{@ok}(\text{Text}) \mid \text{@fail} \mid \text{@timeout}$.
- Caller data (`{…}`): `*` (`Anything`).
- Synchronous `match EXPR` of type $T$: $\text{from\_ty}(T)$, mapping `Out(S)` $\mapsto S$, `[T']` $\mapsto \text{ListOf}(\text{from\_ty}(T'), 0, \infty)$, `Any` $\mapsto *$, and scalars/records $\mapsto \text{Value}(T, \emptyset)$.
- Dynamic `for` / `each`: $\text{ListOf}(S_{\text{body}}, 0, \infty)$.
- Stateful fold `each ... with ACC = INIT` (where $\text{INIT} : T_{\text{acc}}$): requires at least one `@ok` shape in $S_{\text{body}}$, requires every `@ok` shape in $S_{\text{body}}$ to fit $\text{@ok}(T_{\text{acc}})$, refuses `Anything` (since `@ok` arity would be unknown), and produces $\text{@ok}(T_{\text{acc}}) \mid (S_{\text{body}} \setminus \text{@ok})$.
- Sequence $e_1, \dots, e_k$: $\big(\bigcup_{i=1}^{k-1} (S_i \setminus \text{@ok})\big) \cup S_k$.

### 3.2 Space Subtyping ($\sqsubseteq$, `Space::fits`)

Space inclusion is universal over left-hand shapes and existential over right-hand shapes:

$$S_1 \sqsubseteq S_2 \iff \forall \sigma_1 \in S_1,\; \sigma_1 \sqsubseteq S_2$$

The shape rules $\sigma_1 \sqsubseteq \sigma_2$ are:

1. **Top:** $\sigma \sqsubseteq \text{Anything}$ for every non-`Value` shape $\sigma$. (`Value` shapes exist only inside `match` states and never fit declared outcome headers.)
2. **Outcomes:** $\text{Outcome}(h_1, F_1) \sqsubseteq \text{Outcome}(h_2, F_2)$ iff:
   - $h_1 = h_2 \;\lor\; (h_1 = \text{@blocked} \land h_2 = \text{@fail})$, and
   - either $F_2 = \text{Any}$, or $F_1 = \text{Exact}([f_1, \dots, f_k])$ and $F_2 = \text{Exact}([g_1, \dots, g_k])$ with each field fitting pointwise ($\text{Lit}(v) \sqsubseteq \text{Lit}(w) \iff v = w$; $\text{Lit}(v) \sqsubseteq T \iff \text{ty}(v) \sqsubseteq_{\mathcal{T}} T$; $\text{Any} \sqsubseteq g$; $T \not\sqsubseteq \text{Lit}(w)$; $T_1 \sqsubseteq T_2 \iff T_1 \sqsubseteq_{\mathcal{T}} T_2$).
   - **Run-outcome confinement:** Notice that `@exhausted` and `@timeout` are *deliberately excluded* from fitting `@fail` in `shape_fits` and are additionally rejected by `holds_run_outcomes`: they represent internal machine-execution limits and must be handled or translated before leaving their machine. By contrast, `@blocked` is a DAG outcome and *does* fit `@fail`.
3. **Fixed lists:** $\text{List}(\vec{S}_1, \_) \sqsubseteq \text{List}(\vec{S}_2, \_)$ iff $|\vec{S}_1| = |\vec{S}_2|$ and $\forall i,\, S_{1,i} \sqsubseteq S_{2,i}$.
4. **Fixed list into variable list:** $\text{List}([S_0, \dots, S_{n-1}], \_) \sqsubseteq \text{ListOf}(E, \text{min}, \text{max})$ iff $\text{min} \le n \le \text{max}$ and $\forall i,\, S_i \sqsubseteq E$.
5. **Variable lists:** $\text{ListOf}(E_1, \text{min}_1, \text{max}_1) \sqsubseteq \text{ListOf}(E_2, \text{min}_2, \text{max}_2)$ iff $\text{min}_1 \ge \text{min}_2$, $\text{max}_1 \le \text{max}_2$ (with $a \le \infty$ always and $\infty \not\le b$), and $E_1 \sqsubseteq E_2$.
6. **Type variables:** $\text{Var}(\alpha, B) \sqsubseteq S_2$ iff either $\exists \text{Var}(\alpha, B') \in S_2$ with $B \sqsubseteq B'$, or $\text{Anything} \in S_2$, or $B \sqsubseteq S_2$.

### 3.3 Polymorphic Inference and Refined Substitution

Machines may declare bounded outcome type parameters $\langle \alpha_1 : B_1, \dots, \alpha_r : B_r \rangle$ (with default bound `*`), as in `std.machine`'s `all`, `any`, `fail-fast`, `race`, `retry`, `fallback`, and `with-cleanup`.

When matching an actual argument space $S_{\text{act}}$ against a polymorphic parameter space $S_{\text{exp}}$, `infer_space` builds a substitution $\theta : \alpha \mapsto S$ shape-by-shape in three strict priority tiers:

1. **Concrete coverage:** if $\sigma \in S_{\text{act}}$ already fits the variable-free shapes of $S_{\text{exp}}$, leave $\theta$ unchanged.
2. **Structural decomposition:** if $\sigma$ matches a structural wrapper (`List`, `ListOf`, or `Outcome` with compatible head) containing type variables in $S_{\text{exp}}$, recurse into its components.
3. **Direct variable capture:** bind $\sigma$ into $\theta(\alpha)$ for the first $\text{Var}(\alpha, B) \in S_{\text{exp}}$ such that $\{\sigma\} \sqsubseteq B$, **preferring a bounded variable ($* \notin B$) over an unbounded one ($* \in B$)**. This ensures e.g. `fallback<Ok: @ok(...), Rest>` routes `@ok(...)` shapes to `Ok` and remaining shapes to `Rest`.

When instantiating a refined variable $\text{Var}(\alpha, B)$ under $\theta$, substitution filters $\theta(\alpha)$ through the substituted refinement bound $\theta(B)$:

$$\theta\big(\text{Var}(\alpha, B)\big) = \begin{cases} \theta(\alpha) & \text{if } * \in \theta(B) \\ \{\tau \in \theta(\alpha) \mid \tau \sqsubseteq \theta(B)\} \cup (\theta(B) \text{ if } * \in \theta(\alpha)) & \text{otherwise} \end{cases}$$

Thus matching `@ok as W` against a variable `Out` refines `W`'s type to `Var(Out, @ok(...))`, and instantiating `Out` with `@ok(Text) | @fail(Number)` yields exactly `@ok(Text)`.

---

## 4. Pattern Algebra and Exhaustiveness Checking

### 4.1 Runtime Pattern Semantics

A compiled pattern $p \in \text{Pat}$ evaluates against a value $v \in \mathcal{V}$ to $\llbracket p \rrbracket(v) \in \text{Option}(\text{Bindings})$:

- `Anything` (`*`): always matches; optionally binds whole $v$ (`as X`).
- `Kind` (`@`): matches `Outcome(h, _)` iff $h \notin \mathcal{N}$.
- `Outcome(h_p, fields)`: matches `Outcome(h_v, vals)` iff $h_v \preceq_{\mathcal{H}} h_p$ and `fields` (if present) aligns with `vals`.
- `List(fields)`: matches `List(elems)` iff `fields` aligns with `elems`.
- `Literal(w)`: matches iff $v = w$.
- `Bind(X, reading)`: always matches if `reading = None`; if `reading = Some(R)`, matches iff `R.read(v)` succeeds (coercing `Val::Text` by strict JSON parsing when $R \neq \text{Text}$, or checking structural type/record compatibility otherwise).

**Field alignment (`align`).** A pattern field sequence with at most one `...` (`Rest`) aligns against $k$ values iff $\text{prefix} + \text{suffix} \le k$ (or equality when no `...` is present). As a special list form, `[..., q, ...]` scans elements **left-to-right** and matches the *first* element matching $q$.

**Partial matching (`matches_partial`).** For early (`!`) arms on concurrent or sequential-list states, the branch tuple has type $(\mathcal{V} \cup \{\bot\})^n$ where $\bot$ denotes an unfinished branch. `matches_partial` succeeds only on `Pat::List` with no whole-list `as` binding: `...` skips $\bot$ slots, while every concrete pattern slot requires a finished value $\neq \bot$.

### 4.2 Compile-Time Space Operators

Let $\gamma(S) \subseteq \mathcal{V}$ denote the concrete set of runtime values represented by space $S$, and $\gamma(p) = \{v \in \mathcal{V} \mid \llbracket p \rrbracket(v) \neq \text{None}\}$. The static checker uses four operators over typed patterns $(p, \Gamma_p)$:

| Operator | Code | Soundness Specification |
| --- | --- | --- |
| **Possibility** | `may_typed(S, p)` | $\gamma(S) \cap \gamma(p) \neq \emptyset \implies \text{may}(S, p) = \text{true}$ |
| **Intersection** | `meet_typed(S, p)` | $\gamma(S) \cap \gamma(p) \subseteq \gamma(S \sqcap p)$ |
| **Subtraction** | `minus_typed(S, p)` | $\gamma(S) \setminus \gamma(p) \subseteq \gamma(S \setminus p)$ |
| **Early subtraction** | `minus_early_typed(S, p)` | Sound remainder over partial tuples for subsequent `!` arms |

**Precision vs. intentional conservatism in subtraction (`minus`):**

- **Exact cases:**
  - `*` and untyped `Bind` subtract any shape completely ($\to \emptyset$).
  - `@` subtracts every standard-kind `Outcome`.
  - Bare head `Outcome(h, None)` subtracts any `Outcome(h', _)` with $h' \preceq_{\mathcal{H}} h$.
  - Exact-arity `Outcome` and `List` patterns decompose multi-field remainders row-by-row (`decompose`): one residual row per field not completely covered by the pattern.
  - `[..., q, ...]` on `List([S_0, …, S_{n-1}], d)` subtracts $q$ from every $S_i$ (the unmatched case is "no element matched $q$"), yields $\emptyset$ if any $S_i \setminus q = \emptyset$, and re-prunes the residual tuple against DAG gates $\vec{d}$.
  - `[..., q, ...]` on `ListOf(E, min, max)` yields `ListOf(E \ q, min, max)`, or `ListOf(E, 0, 0)` (the empty list `[]`) when $E \setminus q = \emptyset$ and $\text{min} = 0$.
  - Fixed-length and `...`-tailed list patterns on `ListOf(E, min, max)` split the length interval $[\text{min}, \text{max}]$ exactly (e.g. matching `[]` then `[X]` then `[A, B, ...]` reduces $[0, \infty]$ to $\emptyset$).
  - Literal patterns `Literal(w)` on `Value(T, E)` add $w$ to the excluded set $E' = E \cup \{w\}$. Thus matching `"prod"` twice in `match ENV` makes the second arm unreachable (`may` checks $w \notin E$), while `Value(Text, E')` remains non-empty so a fallback arm is still required because `Text` and `Number` are infinite domains.
- **Conservative cases (never unsound):**
  - `Anything` (`*`) is only subtracted by `*` or untyped `Bind`.
  - `Outcome` with `Fields::Any` (`...`) is only subtracted when the pattern has no fields or only `...`.
  - A JSON-reading typed binding `X: T` on `Text` or `Any` does *not* subtract `Text`/`Any`, because runtime text might not parse as valid JSON of type $T$.

**Why early (`!`) arms need a distinct remainder (`minus_early`):**
An early arm runs on a *partial* tuple where non-matching branches may still be running ($\bot$). Subtracting a multi-branch positional pattern or applying whole-tuple DAG pruning could eliminate a scenario that still fires a subsequent `!` arm before other branches finish. Therefore `minus_early` only subtracts `[..., q, ...]` element-wise and single-concrete-slot patterns without DAG pruning.

### 4.3 Arm-Sequence Verification Invariant

For a state $q$ whose step produces space $S_{\text{step}}$, define its initial space:

$$S_0 = S_{\text{step}} \;\cup\; \big(\{\text{@exhausted}\} \text{ if } \text{cap}(q) \neq \bot\big) \;\cup\; \big(\{\text{@timeout}\} \text{ if } \text{limit}(q) \neq \bot \land q \text{ is Work}\big)$$

(A `Wait` step's base space already includes `@timeout`.) Let $a_1, \dots, a_m$ be the state's arms followed by the machine's shared arms, with early (`!`) arms appearing first. Starting from $(L_0, E_0) = (S_0, S_0)$:

1. **Reachability:** For each arm $a_i$ with pattern alternatives $P_i$, let $A_{i-1} = E_{i-1}$ if $a_i$ is early, else $L_{i-1}$. The checker requires $\exists p \in P_i,\; \text{may}(A_{i-1}, p)$. (Dead arms are refused.)
2. **Binding consistency:** Every alternative in $P_i$ must bind the exact same set of variable names, with pairwise unifiable types under $\sqcup_{\mathcal{T}}$.
3. **Update:**
   $$L_i = \text{fold}(L_{i-1},\; \setminus,\; P_i), \qquad E_i = \begin{cases} \text{fold}(E_{i-1},\; \setminus_!,\; P_i) & \text{if } a_i \text{ is early} \\ E_{i-1} & \text{otherwise} \end{cases}$$
4. **Exhaustiveness:** After the last arm, the checker requires $L_m = \emptyset$.
5. **Header soundness:** Let $S_{\text{prod}}$ be the union of spaces produced by all reachable `^` ending arms of a machine with declared header space $S_{\text{decl}}$. The checker requires:
   - $S_{\text{prod}} \sqsubseteq S_{\text{decl}}$ (no undeclared end);
   - every declared shape in $S_{\text{decl}}$ is matched by $S_{\text{prod}}$ (no dead declared outcome);
   - $\neg\text{holds\_run\_outcomes}(S_{\text{prod}})$ (`@exhausted` and `@timeout` never escape their machine).

---

## 5. Static DAG Semantics in Kleene 3-Valued Logic

### 5.1 Topological Grammar

In a `Parallel` state with branches $b_0, \dots, b_{n-1}$, each branch $b_j$ may carry a dependency gate `after` $\in \text{Option}(\text{BranchDep})$:

$$d \in \text{BranchDep} \;\;::=\;\; \text{On}(i, W) \quad (0 \le i < j) \;\;\mid\;\; \text{All}(d_1, \dots, d_k) \;\; (k \ge 1) \;\;\mid\;\; \text{Any}(d_1, \dots, d_k) \;\; (k \ge 1)$$

where $W = [p_1, \dots, p_r]$ defaults to $[\text{@ok}]$ when empty. Because every reference satisfies $i < j$ (enforced both during parsing/planning and by `Flat::check`), **DAG acyclicity holds by construction**.

### 5.2 Kleene Strong 3-Valued Evaluation ($K_3$)

Given partial branch outcomes $\vec{o} \in (\mathcal{V} \cup \{\bot\})^n$ where $\bot$ marks `Pending` or unfinished `Active` branches, `eval_kleene` evaluates $d$ into $\text{DepTruth} = \{\mathbf{T}(\beta),\; \mathbf{F},\; \mathbf{U}\}$:

- **Leaf $\text{On}(i, W)$:**
  $$\llbracket \text{On}(i, W) \rrbracket(\vec{o}) = \begin{cases} \mathbf{U} & \text{if } o_i = \bot \\ \mathbf{T}(\beta) & \text{if } o_i \in \mathcal{V} \text{ and first matching } p \in W \text{ yields } \beta \\ \mathbf{F} & \text{if } o_i \in \mathcal{V} \text{ and no } p \in W \text{ matches } o_i \end{cases}$$

- **Conjunction $\text{All}$ and Disjunction $\text{Any}$** follow Kleene's strong 3-valued truth tables:

| $\land_{K_3}$ (`All`) | $\mathbf{T}$ | $\mathbf{U}$ | $\mathbf{F}$ |
| --- | --- | --- | --- |
| **$\mathbf{T}$** | $\mathbf{T}$ | $\mathbf{U}$ | $\mathbf{F}$ |
| **$\mathbf{U}$** | $\mathbf{U}$ | $\mathbf{U}$ | $\mathbf{F}$ |
| **$\mathbf{F}$** | $\mathbf{F}$ | $\mathbf{F}$ | $\mathbf{F}$ |

| $\lor_{K_3}$ (`Any`) | $\mathbf{T}$ | $\mathbf{U}$ | $\mathbf{F}$ |
| --- | --- | --- | --- |
| **$\mathbf{T}$** | $\mathbf{T}$ | $\mathbf{T}$ | $\mathbf{T}$ |
| **$\mathbf{U}$** | $\mathbf{T}$ | $\mathbf{U}$ | $\mathbf{U}$ |
| **$\mathbf{F}$** | $\mathbf{T}$ | $\mathbf{U}$ | $\mathbf{F}$ |

In particular:

- `All` short-circuits to $\mathbf{F}$ as soon as *any* operand is $\mathbf{F}$ (even while siblings are $\mathbf{U}$), blocking downstream branches immediately. When all operands are $\mathbf{T}(\beta_r)$, it returns $\mathbf{T}(\bigcup_r \beta_r)$.
- `Any` short-circuits to $\mathbf{T}(\beta)$ on the first operand (left-to-right) that evaluates to $\mathbf{T}(\beta)$, starting a downstream branch as soon as one alternative succeeds without waiting for unfinished alternatives. It evaluates to $\mathbf{F}$ only when every operand is $\mathbf{F}$.

**Lemma (Monotonicity and One-Pass Topological Closure).** Under the information order $\mathbf{U} \sqsubset \mathbf{T}, \mathbf{F}$, both $\land_{K_3}$ and $\lor_{K_3}$ are monotonic. As branches progress strictly from $\bot$ to a final outcome $v \in \mathcal{V}$ (either from completing or from becoming `@blocked`), once a gate evaluates to $\mathbf{T}(\beta)$ or $\mathbf{F}$ it never changes. Moreover, because every gate at index $j$ reads only indices $i < j$, a single forward sweep `settle_branches` over $j = 0, \dots, n-1$ computes the exact least fixed point of ready (`Active`) and `Blocked` branches.

### 5.3 Value-Passing Edge Safety

Patterns in `On(i, W)` may bind values extracted from predecessor $i$'s outcome into branch $j$'s scope (stored at runtime in slots `@dag:<name>`):

1. Every pattern in $W$ must bind the same names with unifiable types, inferred from predecessor $i$'s effective space $S'_i$.
2. Across `All(d_1, …, d_k)`, bound name sets must be pairwise disjoint; across `Any(d_1, …, d_k)`, every disjunct must bind the exact same set of names with pairwise unifiable types under $\sqcup_{\mathcal{T}}$.
3. Bound names may not shadow any name already visible in the enclosing scope and must be used by branch $j$.
4. Value binding is refused on a predecessor name that expands to multiple branches (e.g. a branch parameter carrying several side-by-side machines).

### 5.4 Static DAG Pruning and Diamond Satisfiability

For each branch $j$ with raw space $S_j$ and gate $d_j$, its **effective space** $S'_j$ in topological order is:

$$S'_j = \begin{cases} \{\text{@blocked}\} & \text{if } \neg\text{can\_run}(j) \quad (\text{refused statically as unreachable}) \\ S_j \cup \{\text{@blocked}\} & \text{if } \text{can\_run}(j) \land \text{can\_block}(j) \\ S_j & \text{if } \text{can\_run}(j) \land \neg\text{can\_block}(j) \end{cases}$$

Local gate predicates are:

$$\begin{aligned}
\text{local\_run}(\text{On}(i, W)) &= \exists p \in W,\; \text{may}(S'_i, p) &
\text{local\_block}(\text{On}(i, W)) &= (S'_i \setminus W) \neq \emptyset \\
\text{local\_run}(\text{All}(\vec{d})) &= \bigwedge_r \text{local\_run}(d_r) &
\text{local\_block}(\text{All}(\vec{d})) &= \bigvee_r \text{local\_block}(d_r) \\
\text{local\_run}(\text{Any}(\vec{d})) &= \bigvee_r \text{local\_run}(d_r) &
\text{local\_block}(\text{Any}(\vec{d})) &= \bigwedge_r \text{local\_block}(d_r)
\end{aligned}$$

**Tree vs. Diamond DAGs (`DagState`).** For every branch $j$, `DagState` maintains its inclusive transitive ancestor bitset:

$$\text{anc}(j) = \{j\} \cup \bigcup_{i \in \text{leaves}(d_j)} \text{anc}(i)$$

- **Tree case (no shared ancestors):** If the leaf ancestor bitsets of $d_j$ are pairwise disjoint, predecessors vary independently, so $(\text{can\_run}(j), \text{can\_block}(j)) = (\text{local\_run}(d_j), \text{local\_block}(d_j))$ is exact in $O(|d_j|)$ time.
- **Diamond case (shared ancestor detected):** If two leaves of $d_j$ share a transitive ancestor ($\exists u \neq v,\, \text{anc}(u) \cap \text{anc}(v) \neq \emptyset$), predecessor outcomes are correlated — e.g.:
  - *Contradictory diamond:* `a < x(@ok)`, `b < x(@fail)`, `c < (a, b)` has $\text{local\_run}(c) = \text{true}$ yet $c$ can never run.
  - *Tautological diamond:* `d < (a | b)` has $\text{local\_block}(d) = \text{true}$ locally yet $d$ can never block, so `@blocked` must *not* pollute $d$'s effective space.

In the diamond case, `dag_trial_satisfiable` (and `prune_dag_row` during arm checking) runs a copy-on-write forward/backward constraint-propagation fixed point restricted to $\text{anc}(j)$:

1. **Seed:** Enforce $d_j$ true (for `can_run`) or false (for `can_block`) on a sparse override map over $S'$.
2. **Backward pass (reverse topological over $\text{anc}(j)$):** For each $i$ with gate $d_i$:
   - if $\neg\text{may}(R_i, \text{@blocked})$, enforce $d_i$ true (for `On`, narrow predecessor by $\sqcap W$; for `All`, enforce all; for `Any`, unit-propagate when only one disjunct can run);
   - if $R_i \setminus \text{@blocked} = \emptyset$, enforce $d_i$ false (for `On`, narrow predecessor by $\setminus W$; for `Any`, enforce all; for `All`, unit-propagate when only one conjunct can block).
3. **Forward pass (topological over $\text{anc}(j)$):** For each $i$ with gate $d_i$:
   - if $\neg\text{local\_run}(d_i, R)$, narrow $R_i$ to $R_i \sqcap \text{@blocked}$;
   - if $\neg\text{local\_block}(d_i, R)$, narrow $R_i$ to $R_i \setminus \text{@blocked}$.
4. **Termination & unsatisfiability:** Abort with `false` if any space becomes $\emptyset$; repeat until no slot changes. Because every $R_i$ is a finite set of shapes and every update strictly reduces it, propagation terminates finitely.

**Left-to-right first-match refinement (`first_match_space`).** When matching `[..., q, ...]` on a DAG tuple, `@blocked` at index $j$ is removed from index $j$'s candidate first-match space if every falsifying path of $d_j$ guarantees that some predecessor $i < j$ already matched $q$ (so index $j$ can never be the *first* matching element with `@blocked`).

---

## 6. Call-Graph Acyclicity and Cap-Bounded Termination

Termination of every checked machine is enforced in two stages:

### 6.1 Acyclic Call and Type Graphs (`Program::check` / `flatten`)

1. Type definitions must be non-recursive (no cycle in record-field or named-outcome references).
2. The static call graph across modules and inner machines must be a DAG: no machine may transitively call itself.
3. Because the call graph is acyclic, every static call inlines to a finite `Flat` graph (and `Program::check` verifies every reachable top-level machine modularly in post-order, callees before callers, in $O(\text{program size})$ without exponential inlining).

### 6.2 Two-Place Control Graph (`Flat::check`)

Each state $q \in Q$ induces two control places $V = Q \times \{\text{enter}, \text{feed}\}$ (`Node = (&str, bool)`), separating entering a `Call` state from delivering the returned outcome of what it called back to its arms:

$$E(q, \text{enter}) = \begin{cases} \{\text{node}(\text{start})\} & \text{if } \Delta(q) = \text{Call}\{\text{start}\} \\ \emptyset & \text{if } \Delta(q) = \text{End} \\ \{\text{node}(a.\text{to}) \mid a \in \mathcal{A}(q)\} & \text{otherwise} \end{cases}, \qquad E(q, \text{feed}) = \{\text{node}(a.\text{to}) \mid a \in \mathcal{A}(q)\}$$

where $\text{node}(\text{Enter}\{s\}) = \text{node}(\text{End}\{s\}) = (s, \text{enter})$ and $\text{node}(\text{Feed}\{s\}) = (s, \text{feed})$.

`Flat::check` verifies three structural properties recursively over `Flat` and every nested `Parallel`, `ForEach`, and `Fold` sub-machine:

1. **Graph integrity:** $q_0 \in Q$, every `Call` start and arm target is in $Q$, and every `BranchDep` has non-empty groups and strictly earlier indices $i < j$.
2. **End reachability (no black holes):** For every $q \in Q$, there exists a directed path in $(V, E)$ from $(q, \text{enter})$ to some $(q_e, \text{enter})$ with $\Delta(q_e) = \text{End}$.
3. **Call-scoped cap termination (no unbounded loops):**

For any state $q \in Q$, let $\text{reset}(q)$ be the longest (innermost) state name $c \in Q$ with $\Delta(c) = \text{Call}\{\dots\}$ such that $q$ starts with `"c/"`, or $\bot$ if $q$ is top-level. At runtime, entering $(c, \text{enter})$ resets `visits` for every state under `"c/"`.

> **Call-Scope Rule:** A cap $\text{cap}(q) = k$ bounds a strongly connected component (SCC) $C \subseteq V$ **if and only if** $(q, \text{enter}) \in C$ and $(\text{reset}(q), \text{enter}) \notin C$.

If $(\text{reset}(q), \text{enter}) \in C$, the loop exits and re-enters $q$'s enclosing call on every cycle, resetting $q$'s counter to $0$ so $q$'s cap cannot bound the loop.

**Iterative Cap-Cutting Algorithm:**

1. Initialize cut set $K \leftarrow \emptyset$.
2. Define $\text{past}(u, K)$ by repeatedly replacing $(q, \text{enter})$ for $q \in K$ with the target of $q$'s first arm matching `@exhausted` (taking at most $|Q|$ hops; a cycle among cut `@exhausted` arms is refused immediately).
3. Form the redirected graph $G_K$ on $V \setminus \{(q, \text{enter}) \mid q \in K\}$ with edges $u \to \text{past}(v, K)$ for $(u, v) \in E$.
4. Compute all non-trivial Tarjan SCCs (`circles`) of $G_K$ (size $> 1$ or self-loop).
5. If no non-trivial SCC exists, **accept**.
6. Otherwise, add to $K$ every state $q \notin K$ with $\text{cap}(q) \neq \bot$ appearing as $(q, \text{enter}) \in C$ in some SCC $C$ with $(\text{reset}(q), \text{enter}) \notin C$.
7. If $K$ grew, repeat from Step 2; otherwise **refuse** (an unbounded cycle remains).

**Theorem (Termination Soundness).** Let $M$ be a `Flat` accepted by `Flat::check`. Assuming every external `Work` and `Wait` task eventually yields an outcome (or times out) and every runtime `Val::List` is finite, every execution of $M$ reaches an `End` state in finitely many transitions.

*Proof sketch.* Proceed by structural induction on sub-machine nesting (`Parallel`, `ForEach`, `Fold` bodies are strictly smaller checked `Flat` machines; `ForEach`/`Fold` iterate over finite lists). Within a single `Flat`, the iterative cutting sequence $K_0 = \emptyset \subset K_1 \subset \dots \subset K_r$ partitions capped loop-breaking states by wave $w(q) \in \{1, \dots, r\}$, leaving $G_{K_r}$ a finite DAG. Every state $q \in K_w$ has its `reset(q)` outside the SCCs remaining at wave $w$, so `reset(q)` can only be entered along edges belonging to strictly later waves $> w$ or the final DAG. Ordering configurations lexicographically by (1) remaining topological depth in $G_{K_r}$, (2) remaining cap budget $\sum_{q \in K_r} (\text{cap}(q) - \text{visits}[q])$, down through wave $1$, gives a strictly decreasing measure in a well-founded order $(\mathbb{N}^{r+1}, <_{\text{lex}})$ along every state transition. $\blacksquare$

---

## 7. Small-Step Operational Semantics

### 7.1 Configurations (`Position`)

A runtime configuration is an immutable tuple:

$$P = (q,\; \nu,\; \vec{b},\; \sigma,\; e)$$

where $q \in Q$ is the current state, $\nu : Q \rightharpoonup \mathbb{N}$ records per-state visit counts, $\vec{b} \in \text{BranchState}^*$ stores sub-machine states (`Pending`, `Active(P')`, or `Blocked`), $\sigma : \text{Slot} \rightharpoonup \mathcal{V}$ is the immutable value environment, and $e \in \text{Option}(\mathcal{V})$ is the final outcome once ended.

### 7.2 Public Pure Interface

- `start()` $= \text{enter}\big((q_0, \emptyset, [], \emptyset, \text{None}),\; q_0\big)$.
- `at(P)`: returns `End(q, v)` if $e = \text{Some}(v)$; otherwise `Pending(tasks(P))`, recursively collecting every active leaf `Work` or `Wait` filled against its local $\sigma$ (with `ForEach`/`Fold` task state names prefixed by `<q>/<idx>/`).
- `next(P, s, v)`: validates $P$ against $M$, then delegates to $\text{advance}(P, s, v)$ without mutating $P$.

### 7.3 State Entry (`enter`)

Entering state $q$ from configuration $P$:

1. **Cap check:** If $\text{cap}(q) = k$ and $\nu(q) \ge k$, dispatch `@exhausted` directly via `arms_only` (bypassing `renames`, which apply only to outcomes of what $q$ calls).
2. **Visit increment:** Unless $\Delta(q) = \text{End}$, set $\nu'(q) = \nu(q) + 1$.
3. **Step dispatch:**
   - **$\text{Call}\{\text{start}\}$:** Erase all keys in $\nu'$ starting with `"q/"`, then follow `start`.
   - **$\text{Match}(\text{expr})$:** Evaluate $v = \llbracket \text{expr} \rrbracket_{\sigma}$ synchronously and immediately call $\text{feed}(P', q, v)$.
   - **$\text{Parallel}([B_0, \dots, B_{n-1}])$:** Set $\vec{b} = [\text{Pending}^n]$, run topological $K_3$ closure (`settle_branches`, injecting `@dag:<name>` slots for `DepTruth::True` bindings and starting ready sub-machines), then:
     - if all $n$ branches have outcomes $\vec{v}$, call $\text{feed}(P', q, \text{List}(\vec{v}))$;
     - else if an early (`!`) arm matches the partial vector $\vec{o}$ via `matches_partial`, clear $\vec{b}$ and `follow` that arm;
     - else suspend at $P'$.
   - **$\text{ForEach}\{\text{items}, \text{slot}, \text{sequential}, \text{body}\}$:** Evaluate $\llbracket \text{items} \rrbracket_{\sigma} = \text{List}([x_0, \dots, x_{m-1}])$.
     - If $m = 0$: immediately call $\text{feed}(P', q, \text{List}([]))$.
     - If `sequential = false` (`for`): start all $m$ copies of `body` concurrently with $\sigma[\text{slot} \mapsto x_i]$, then check join or early (`!`) arms.
     - If `sequential = true` (`each`): set $\vec{b} = [\text{Pending}^m]$ and run `settle_sequential_for_each`, starting index $0$ (and later index $i+1$ only after index $i$ finishes and no early `!` arm fires).
   - **$\text{Fold}\{\text{items}, \text{slot}, \text{init}, \text{acc\_slot}, \text{body}\}$:** Evaluate $\llbracket \text{items} \rrbracket_{\sigma} = \text{List}([x_0, \dots, x_{m-1}])$ and $a_0 = \llbracket \text{init} \rrbracket_{\sigma}$.
     - If $m = 0$: immediately call $\text{feed}(P', q, \text{@ok}(a_0))$.
     - Otherwise run `settle_fold` sequentially for $i = 0, \dots, m-1$, running `body` with $\sigma[\text{slot} \mapsto x_i,\, \text{acc\_slot} \mapsto a_i]$:
       - on `@ok(a_{i+1})`: continue to $i+1$, or emit `@ok(a_m)` when $i+1 = m$;
       - on any other outcome $u$: clear $\vec{b}$ and immediately `feed(P', q, u)`.
   - **$\text{Work}$ / $\text{Wait}$ / $\text{End}$ / $\text{Open}$:** Return $P'$.

### 7.4 Outcome Delivery (`feed` and `follow`)

When state $q$ yields outcome $v$:

1. **Renames:** Find the first rule in $\mathcal{R}(q)$ matching $v$; if one matches with bindings $\beta$, replace $v \leftarrow \llbracket e_{\text{ren}} \rrbracket_{\sigma, \beta[\texttt{\^} \mapsto v]}$ and stop (at most one rename applies).
2. **Arms:** Find the first arm in $\mathcal{A}(q)$ with a pattern matching $v$, yielding bindings $\beta$; set $\beta' = \beta[\texttt{\^} \mapsto v]$ and execute `follow`:
   - `To::Enter { state, binds }`: evaluate every expression in `binds` **simultaneously** against the pre-update $\sigma$ and $\beta'$, extend $\sigma$ with the results, and call `enter(state)`.
   - `To::Feed { state, outcome }`: evaluate $v' = \llbracket \text{outcome} \rrbracket_{\sigma, \beta'}$ and call `feed(state, v')`.
   - `To::End { state, outcome }`: evaluate $v' = \llbracket \text{outcome} \rrbracket_{\sigma, \beta'}$ and return with $q \leftarrow \text{state},\; e \leftarrow \text{Some}(v')$.
3. **Internal-move guard:** Every `follow` and internal sequential step increments a counter bounded by `MOVES = 100_000`, refusing corrupted/unchecked cyclic IR safely instead of looping forever.

### 7.5 Determinism, Confluence, and Immutability

- **Kernel determinism:** `start`, `at`, and `next` are completely deterministic pure functions.
- **Confluence of concurrent completions:**
  - In a `Parallel` or `for` state with **no early (`!`) arms** and **no disjunctive (`|`) value-passing DAG gates**, any permutation of branch completions reaches the exact same joined `Val::List` (ordered by branch index $0, \dots, n-1$).
  - When **early (`!`) arms** are present (e.g. `fail-fast`, `race`), the winning outcome depends on which matching branch finishes first.
  - When a **disjunctive (`|`) DAG gate** carries value bindings, Kleene `Any` binds from the left-most satisfied disjunct at the moment of evaluation (whichever predecessor completes first unlocks the branch).
- **Immutability and checkpointing:** No runtime state exists outside `Position`. Values never mutate; a state parameter re-entered around a loop creates a new `Position` with that parameter's slot updated, while static scoping forbids shadowing any outer name. Every `Position` serializes to self-contained JSON (`schema_version = 1`), so pause/resume requires no runtime call stack.

---

## 8. Symbolic Path Exploration (`Flat::explore`)

`Flat::explore` performs bounded symbolic execution of a `Flat` without running any external work or wait:

1. **Sample synthesis:** During flattening, the compiler attaches representative `samples: Vec<Val>` to each `Work`, `Wait`, `Match`, and `Open` state covering its reachable arms.
2. **Compositional sub-machine summaries:** Each `Parallel` branch, `ForEach` body, and `Fold` body is explored once on its own to collect its reachable end outcomes (for value-passing DAG branches, `solve_ancestors` solves a dependency-consistent predecessor assignment within `SEARCH_BUDGET = 4_096` to populate `@dag:*` sample slots).
3. **Abstract join synthesis:** A concurrent or looping state is stepped as a single abstract move using synthesized join tuples (`joins`, `for_each_joins`, `fold_joins`):
   - cheap structural combinations first (all-first, single-branch deviations, same-head tuples, all normalized through `enforce_dag`);
   - arm-guided witness search for any still-uncovered arm (budget `SEARCH_BUDGET = 4_096` candidates);
   - partial tuples for early (`!`) arms;
   - deduplicated by `(arm_index, forwarded_outcome)` and capped at `JOINS = 256` per state.
4. **Bounded DFS walk:** Walks from `start` through real `enter`/`feed`/`follow` transitions (honoring visit caps and visit resets), recording per-end path counts, shortest/longest move traces, unreached states, untaken arms, and any refused outcomes. Stops and sets `cut_short = true` upon hitting `MOVES = 1_000_000` total moves or path length `LONGEST = 2_000`.

### What `explore` Does and Does Not Guarantee

- **Static soundness does not depend on `explore`.** Type safety, exhaustiveness, dead-arm refusal, DAG reachability, and termination are proven statically by `Program::check` and `Flat::check`.
- **`explore` is a bounded diagnostic and witness generator.** It reveals concrete path lengths, counts over representative sample outcomes, states/arms unreachable under concrete caps or cross-state value flow, and structural errors in hand-edited or deserialized `Flat` JSON. Because it abstracts infinite domains with finite samples and applies `JOINS`/`MOVES`/`LONGEST` caps, an untaken arm or `cut_short = true` indicates what the bounded witness search observed rather than a formal refutation.

---

## 9. Summary of Guarantees and Boundaries

| Property | Enforced By | Exact Boundary / Assumption |
| --- | --- | --- |
| **Type & binding safety** | `Program::check` / `flatten` | `Data` (`{…}`) and `...` fields carry gradual type `Any`; JSON `Reading` validates at runtime. |
| **Arm exhaustiveness & reachability** | Space lattice (`may`, `minus`, `minus_early`) | Infinite value domains (`Text`, `Number`) require a catch-all arm in `match`; subtraction is sound (conservative where infinite). |
| **No escaping run outcomes** | Header check (`holds_run_outcomes`) | `@exhausted` and `@timeout` must be handled inside their defining machine; `@blocked` fits `@fail`. |
| **DAG acyclicity & satisfiability** | Topological `<` + `DagState` ($K_3$ + diamond propagation) | Branch indices strictly increase; diamond propagation is exact over finite abstract shapes. |
| **Termination & end reachability** | Acyclic call graph + `Flat::check` (Tarjan SCC cap cutting) | Assumes external `Work`/`Wait` steps eventually return (or time out) and runtime `Val::List` inputs are finite. |
| **Pure deterministic stepping** | `Flat::start`, `at`, `next` | Concurrent runners choose completion order when `!` early arms or `|` DAG gates race. |
| **Versioned wire safety** | `SCHEMA_VERSION = 1` + `validate_position` | Deserialization rejects missing/mismatched `schema_version`; `MOVES` guards unchecked IR. |
