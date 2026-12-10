//! Exploring a flat machine without running anything: every path that a run
//! can take, when the work or the wait of each state ends with each of the
//! outcomes that loading found for its arms, within the caps of visits. A
//! parallel state is one move, with each list of outcomes that its branches
//! can end with, and each branch is explored on its own.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::syntax::Head;
use crate::types::{FieldTy, Fields, Shape, Space, Ty};
use crate::value::{Expr, Pat, PatField, Reading};
use crate::{Branch, Does, Flat, Position, Rule, To, Val, WHOLE};

/// How many moves an exploration makes at most, over all its paths.
const MOVES: u64 = 1_000_000;
/// How long a path may be, in moves, before its exploration stops.
const LONGEST: usize = 2_000;
/// How many lists of outcomes a parallel state is tried with at most.
const JOINS: usize = 256;

/// What exploring found.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Exploration {
    /// The paths to each end of the machine, by its state.
    pub ends: BTreeMap<String, Ending>,
    /// The states that no path reaches, those of branches included.
    pub unreached: Vec<String>,
    /// The arms of work, waits and parallel states that no path takes, each
    /// as a state and how the arm is written.
    pub untaken: Vec<(String, String)>,
    /// The outcomes that no run can take, each as a state and the outcome.
    pub refused: Vec<(String, String)>,
    /// Whether the exploration stopped before it had seen every path: after
    /// a million moves, or on a path of two thousand.
    pub cut_short: bool,
}

/// The paths to one end. A path is its moves: each state, then the arm that
/// its outcome took, as in `look:@ok(pending, *)`, and the end last.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Ending {
    pub paths: u64,
    pub shortest: Vec<String>,
    pub longest: Vec<String>,
}

impl Flat {
    /// Explores every path of the machine.
    pub fn explore(&self) -> Exploration {
        self.explored().0
    }

    /// Explores the machine, and gives the outcomes it can end with too.
    fn explored(&self) -> (Exploration, Vec<Val>) {
        self.explored_with(BTreeMap::new())
    }

    fn explored_with(&self, initial_slots: BTreeMap<String, Val>) -> (Exploration, Vec<Val>) {
        let mut exploring = Exploring {
            flat: self,
            found: Exploration::default(),
            joins: BTreeMap::new(),
            reached: BTreeSet::new(),
            taken: BTreeSet::new(),
            refused: BTreeSet::new(),
            outcomes: Vec::new(),
            moves: 0,
        };
        for (name, step) in &self.states {
            match &step.does {
                Does::Parallel(branches) => {
                    let mut ends = Vec::new();
                    for (index, branch) in branches.iter().enumerate() {
                        let mut branch_slots = initial_slots.clone();
                        if let Some(dep) = &branch.after
                            && let Some(assigned) =
                                solve_ancestors(&branches[..=index], &ends, index)
                        {
                            let refs: Vec<Option<&Val>> =
                                assigned.iter().map(Option::as_ref).collect();
                            if let crate::DepTruth::True(bound) = dep.eval_kleene(&refs) {
                                for (k, v) in bound {
                                    branch_slots.insert(format!("@dag:{k}"), v);
                                }
                            }
                        }
                        let (found, outcomes) = branch.flat.explored_with(branch_slots);
                        exploring.found.unreached.extend(found.unreached);
                        exploring.found.untaken.extend(found.untaken);
                        exploring.refused.extend(found.refused);
                        exploring.found.cut_short |= found.cut_short;
                        ends.push(outcomes);
                    }
                    exploring
                        .joins
                        .insert(name, joins(self, name, branches, &ends));
                }
                Does::ForEach(for_each) => {
                    let mut body_slots = initial_slots.clone();
                    if expr_resolvable(&for_each.items, &initial_slots) {
                        let none = BTreeMap::new();
                        if let Val::List(elems) = for_each.items.eval(&crate::Scope {
                            slots: &initial_slots,
                            bound: &none,
                        }) && let Some(first) = elems.into_iter().next()
                        {
                            body_slots.insert(for_each.slot.clone(), first);
                        }
                    }
                    let (found, outcomes) = for_each.body.explored_with(body_slots);
                    exploring
                        .found
                        .unreached
                        .extend(found.unreached.into_iter().map(|s| format!("{name}/{s}")));
                    exploring.found.untaken.extend(
                        found
                            .untaken
                            .into_iter()
                            .map(|(s, arm)| (format!("{name}/{s}"), arm)),
                    );
                    exploring.refused.extend(
                        found
                            .refused
                            .into_iter()
                            .map(|(s, out)| (format!("{name}/{s}"), out)),
                    );
                    exploring.found.cut_short |= found.cut_short;
                    exploring.joins.insert(
                        name,
                        for_each_joins(self, name, for_each.sequential, &outcomes),
                    );
                }
                Does::Fold(fold) => {
                    let mut body_slots = initial_slots.clone();
                    let none = BTreeMap::new();
                    if expr_resolvable(&fold.items, &initial_slots)
                        && let Val::List(elems) = fold.items.eval(&crate::Scope {
                            slots: &initial_slots,
                            bound: &none,
                        })
                        && let Some(first) = elems.into_iter().next()
                    {
                        body_slots.insert(fold.slot.clone(), first);
                    }
                    let init_val = expr_resolvable(&fold.init, &initial_slots).then(|| {
                        let val = fold.init.eval(&crate::Scope {
                            slots: &initial_slots,
                            bound: &none,
                        });
                        body_slots.insert(fold.acc_slot.clone(), val.clone());
                        val
                    });
                    let (found, outcomes) = fold.body.explored_with(body_slots);
                    exploring
                        .found
                        .unreached
                        .extend(found.unreached.into_iter().map(|s| format!("{name}/{s}")));
                    exploring.found.untaken.extend(
                        found
                            .untaken
                            .into_iter()
                            .map(|(s, arm)| (format!("{name}/{s}"), arm)),
                    );
                    exploring.refused.extend(
                        found
                            .refused
                            .into_iter()
                            .map(|(s, out)| (format!("{name}/{s}"), out)),
                    );
                    exploring.found.cut_short |= found.cut_short;
                    exploring
                        .joins
                        .insert(name, fold_joins(self, name, init_val, &outcomes));
                }
                _ => {}
            }
        }
        match self.start_explore_with(initial_slots) {
            Ok(start) => exploring.walk(start, &mut Vec::new()),
            Err(refused) => {
                exploring.refused.insert((refused.state, refused.outcome));
            }
        }
        let Exploring {
            mut found,
            reached,
            taken,
            refused,
            outcomes,
            ..
        } = exploring;
        let unreached = self
            .states
            .keys()
            .filter(|name| !reached.contains(name.as_str()));
        found.unreached.extend(unreached.cloned());
        for (name, step) in &self.states {
            if !matches!(
                step.does,
                Does::Work(_)
                    | Does::Wait(_)
                    | Does::Match(_)
                    | Does::Open {}
                    | Does::Parallel(_)
                    | Does::ForEach(_)
                    | Does::Fold(_)
            ) {
                continue;
            }
            for arm in &step.arms {
                // A cap's arm is taken by entering, which no outcome does.
                let capped = arm.patterns.iter().all(|pattern| {
                    matches!(
                        pattern,
                        crate::Pat::Outcome {
                            head: crate::syntax::Head::Exhausted,
                            ..
                        }
                    )
                });
                if !capped && !taken.contains(&(name.clone(), arm.written.clone())) {
                    found.untaken.push((name.clone(), arm.written.clone()));
                }
            }
        }
        found.unreached.sort();
        found.untaken.sort();
        found.refused = refused.into_iter().collect();
        (found, outcomes)
    }

    /// The arm that an outcome of a state takes, after its new names, as it
    /// is written.
    fn arm_taken(&self, state: &str, outcome: &Val) -> Option<String> {
        self.matched_arm(state, outcome)
            .map(|(_, arm, _)| arm.written.clone())
    }

    /// The index, rule, and post-rename outcome of the first arm that matches
    /// `outcome` at `state`.
    fn matched_arm(&self, state: &str, outcome: &Val) -> Option<(usize, &Rule, Val)> {
        let step = self.states.get(state)?;
        let mut outcome = outcome.clone();
        for rename in &step.renames {
            if let Some(bound) = rename
                .patterns
                .iter()
                .find_map(|pattern| pattern.matches(&outcome))
            {
                if let To::Rename(expr) = &rename.to {
                    let slots = BTreeMap::new();
                    let mut bound = bound;
                    bound.insert(crate::WHOLE.into(), outcome.clone());
                    outcome = expr.eval(&crate::Scope {
                        slots: &slots,
                        bound: &bound,
                    });
                }
                break;
            }
        }
        let (index, arm) = step.arms.iter().enumerate().find(|(_, arm)| {
            arm.patterns
                .iter()
                .any(|pattern| pattern.matches(&outcome).is_some())
        })?;
        Some((index, arm, outcome))
    }
}

/// How many candidate tuples the per-arm witness search checks at most.
const SEARCH_BUDGET: usize = 4_096;

/// Deduplication key for a parallel/fold join witness: the arm it takes, plus
/// the forwarded outcome when the arm passes a bound outcome through whole (as
/// `all`/`any` do with `^F`/`^W` or `with-cleanup`/`retry` do with `clean(R)`).
fn join_key(arm_index: usize, arm: &Rule, outcome: &Val) -> (usize, Option<String>) {
    let forwarded = match &arm.to {
        To::Feed {
            outcome: expr @ Expr::Bound(_),
            ..
        }
        | To::End {
            outcome: expr @ Expr::Bound(_),
            ..
        } => arm
            .patterns
            .iter()
            .find_map(|pattern| pattern.matches(outcome))
            .map(|mut bound| {
                bound.insert(crate::WHOLE.into(), outcome.clone());
                let slots = BTreeMap::new();
                expr.eval(&crate::Scope {
                    slots: &slots,
                    bound: &bound,
                })
                .to_string()
            }),
        To::Enter { binds, .. } if binds.iter().any(|(_, expr)| matches!(expr, Expr::Bound(_))) => {
            arm.patterns
                .iter()
                .find_map(|pattern| pattern.matches(outcome))
                .map(|mut bound| {
                    bound.insert(crate::WHOLE.into(), outcome.clone());
                    let slots = BTreeMap::new();
                    binds
                        .iter()
                        .filter(|(_, expr)| matches!(expr, Expr::Bound(_)))
                        .map(|(_, expr)| {
                            expr.eval(&crate::Scope {
                                slots: &slots,
                                bound: &bound,
                            })
                            .to_string()
                        })
                        .collect::<Vec<_>>()
                        .join(",")
                })
        }
        _ => None,
    };
    (arm_index, forwarded)
}

/// Applies DAG dependency gates in topological order: any branch whose `after`
/// gate evaluates to false becomes `@blocked`.
fn enforce_dag(branches: &[Branch], list: &mut [Val]) {
    let blocked = Val::outcome(Head::Blocked, Vec::new());
    for (index, branch) in branches.iter().enumerate() {
        let is_blocked = branch
            .after
            .as_ref()
            .is_some_and(|dep| !dep.eval_complete(list));
        if is_blocked {
            list[index] = blocked.clone();
        }
    }
}

/// Collects every transitive predecessor index of `target` in topological order,
/// returning `None` if any `after` gate references a non-predecessor or
/// out-of-bounds branch index (possible on corrupt deserialized `Flat` graphs).
fn transitive_ancestors(branches: &[Branch], target: usize) -> Option<Vec<usize>> {
    let mut visited = BTreeSet::new();
    let mut stack = Vec::new();
    if let Some(dep) = &branches.get(target)?.after {
        let mut direct = BTreeSet::new();
        dep.referenced_branches(&mut direct);
        for n in direct {
            if n >= target || n >= branches.len() {
                return None;
            }
            if visited.insert(n) {
                stack.push(n);
            }
        }
    }
    while let Some(dep_idx) = stack.pop() {
        if let Some(dep) = &branches[dep_idx].after {
            let mut next = BTreeSet::new();
            dep.referenced_branches(&mut next);
            for n in next {
                if n >= dep_idx || n >= branches.len() {
                    return None;
                }
                if visited.insert(n) {
                    stack.push(n);
                }
            }
        }
    }
    Some(visited.into_iter().collect())
}

/// Finds a dependency-consistent assignment for all transitive ancestors of
/// `target` that satisfies `branches[target].after`, writing each ancestor's
/// chosen outcome into `assigned` (leaving non-ancestors `None`).
fn solve_ancestors(
    branches: &[Branch],
    ends: &[Vec<Val>],
    target: usize,
) -> Option<Vec<Option<Val>>> {
    let anc = transitive_ancestors(branches, target)?;
    let mut assigned: Vec<Option<Val>> = vec![None; branches.len()];
    if anc.is_empty() {
        return Some(assigned);
    }
    let blocked = Val::outcome(Head::Blocked, Vec::new());
    let mut budget = SEARCH_BUDGET;

    #[allow(clippy::too_many_arguments)]
    fn dfs(
        branches: &[Branch],
        ends: &[Vec<Val>],
        target: usize,
        anc: &[usize],
        k: usize,
        blocked: &Val,
        assigned: &mut [Option<Val>],
        budget: &mut usize,
    ) -> bool {
        if *budget == 0 {
            return false;
        }
        if k == anc.len() {
            *budget -= 1;
            let Some(dep) = &branches[target].after else {
                return true;
            };
            let refs: Vec<Option<&Val>> = assigned.iter().map(Option::as_ref).collect();
            return matches!(dep.eval_kleene(&refs), crate::DepTruth::True(_));
        }
        let branch = anc[k];
        let Some(outcomes) = ends.get(branch) else {
            return false;
        };
        let must_block = branches[branch].after.as_ref().is_some_and(|dep| {
            let refs: Vec<Option<&Val>> = assigned.iter().map(Option::as_ref).collect();
            matches!(dep.eval_kleene(&refs), crate::DepTruth::False)
        });
        if must_block {
            assigned[branch] = Some(blocked.clone());
            if dfs(
                branches,
                ends,
                target,
                anc,
                k + 1,
                blocked,
                assigned,
                budget,
            ) {
                return true;
            }
            assigned[branch] = None;
            return false;
        }
        for outcome in outcomes {
            assigned[branch] = Some(outcome.clone());
            if dfs(
                branches,
                ends,
                target,
                anc,
                k + 1,
                blocked,
                assigned,
                budget,
            ) {
                return true;
            }
            if *budget == 0 {
                break;
            }
        }
        assigned[branch] = None;
        false
    }

    if dfs(
        branches,
        ends,
        target,
        &anc,
        0,
        &blocked,
        &mut assigned,
        &mut budget,
    ) {
        Some(assigned)
    } else {
        None
    }
}

/// Sets every transitive ancestor of `target` in `list` to a consistent
/// assignment that lets `target` execute; returns `false` if none exists.
fn enable_ancestors(
    branches: &[Branch],
    ends: &[Vec<Val>],
    target: usize,
    list: &mut [Val],
) -> bool {
    let Some(assigned) = solve_ancestors(branches, ends, target) else {
        return false;
    };
    for (index, outcome) in assigned.into_iter().enumerate() {
        if let Some(outcome) = outcome {
            list[index] = outcome;
        }
    }
    true
}

/// One parallel-state join explored by `explore`: either a complete tuple of
/// all branch outcomes, or a partial tuple firing an early (`!`) arm.
#[derive(Clone)]
enum JoinMove {
    Complete(Val),
    Early(Vec<Option<Val>>),
}

fn early_join_key(
    arm_index: usize,
    arm: &Rule,
    bound: &crate::Bindings,
) -> (usize, Option<String>) {
    let forwarded = match &arm.to {
        To::Feed {
            outcome: expr @ Expr::Bound(_),
            ..
        }
        | To::End {
            outcome: expr @ Expr::Bound(_),
            ..
        } => {
            let slots = BTreeMap::new();
            Some(
                expr.eval(&crate::Scope {
                    slots: &slots,
                    bound,
                })
                .to_string(),
            )
        }
        _ => None,
    };
    (arm_index, forwarded)
}

/// The lists of outcomes a parallel state is tried with: cheap structural
/// combinations first (all-first, single-branch deviations, and all-same-head
/// tuples, all respecting DAG dependencies), then arm-guided witness synthesis
/// for any arm still uncovered, plus early-exit partial tuples for `!` arms.
fn joins(flat: &Flat, state: &str, branches: &[Branch], ends: &[Vec<Val>]) -> Vec<JoinMove> {
    let Some(first) = ends
        .iter()
        .map(|outcomes| outcomes.first().cloned())
        .collect::<Option<Vec<Val>>>()
    else {
        return Vec::new();
    };
    let has_dag = branches.iter().any(|branch| branch.after.is_some());
    let mut base = first.clone();
    if has_dag {
        enforce_dag(branches, &mut base);
    }
    let mut candidates = vec![base];
    for (branch, outcomes) in ends.iter().enumerate() {
        for outcome in outcomes {
            let mut list = first.clone();
            if has_dag && !enable_ancestors(branches, ends, branch, &mut list) {
                continue;
            }
            list[branch] = outcome.clone();
            if has_dag {
                enforce_dag(branches, &mut list);
            }
            candidates.push(list);
        }
    }
    // All-same-head tuples immediately hit uniform multi-branch cases such as
    // every branch failing in `any(a & b & ...)`.
    let mut heads = Vec::new();
    for outcomes in ends {
        for outcome in outcomes {
            if let Val::Outcome { head, .. } = outcome
                && !heads.contains(head)
            {
                heads.push(head.clone());
            }
        }
    }
    for head in &heads {
        let mut list: Vec<Val> = ends
            .iter()
            .map(|outcomes| {
                outcomes
                    .iter()
                    .find(|outcome| matches!(outcome, Val::Outcome { head: h, .. } if h == head))
                    .unwrap_or(&outcomes[0])
                    .clone()
            })
            .collect();
        if has_dag {
            enforce_dag(branches, &mut list);
        }
        candidates.push(list);
    }

    let mut taken: BTreeSet<(usize, Option<String>)> = BTreeSet::new();
    let mut covered_arms: BTreeSet<usize> = BTreeSet::new();
    let mut joins = Vec::new();
    for list in candidates {
        if joins.len() >= JOINS {
            break;
        }
        let list = Val::List(list);
        if let Some((arm_index, arm, renamed)) = flat.matched_arm(state, &list) {
            covered_arms.insert(arm_index);
            if taken.insert(join_key(arm_index, arm, &renamed)) {
                joins.push(JoinMove::Complete(list));
            }
        }
    }

    // For any arm still uncovered, synthesize a witness tuple directly from its
    // patterns and the exclusions implied by earlier arms.
    let Some(step) = flat.states.get(state) else {
        return joins;
    };
    for (arm_index, arm) in step.arms.iter().enumerate() {
        if joins.len() >= JOINS {
            break;
        }
        if covered_arms.contains(&arm_index) {
            continue;
        }
        if let Some(witness) = find_arm_witness(flat, state, branches, ends, arm_index, arm) {
            let list = Val::List(witness);
            if let Some((matched, rule, renamed)) = flat.matched_arm(state, &list) {
                covered_arms.insert(matched);
                if taken.insert(join_key(matched, rule, &renamed)) {
                    joins.push(JoinMove::Complete(list));
                }
            }
        }
    }

    // For early (`!`) arms, any reachable branch can finish first and fire an
    // early arm regardless of what slower branches would have produced.
    if step.arms.iter().any(|arm| arm.early) {
        for (pivot, outcomes) in ends.iter().enumerate() {
            if joins.len() >= JOINS {
                break;
            }
            let Some(ancestor_ok) = solve_ancestors(branches, ends, pivot) else {
                continue;
            };
            for outcome in outcomes {
                if joins.len() >= JOINS {
                    break;
                }
                let mut partial = ancestor_ok.clone();
                partial[pivot] = Some(outcome.clone());
                if let Some((matched, rule, bound)) = flat.early_match_partial(state, &partial)
                    && taken.insert(early_join_key(matched, rule, &bound))
                {
                    joins.push(JoinMove::Early(partial));
                }
            }
        }
    }
    joins
}

/// Finite representative joins for a dynamic `for` or `each` state: empty list
/// `[]`, single-element lists `[o]`, two-element uniform and mixed lists
/// `[o1, o2]`, arm-guided witnesses at any larger positional arity required by
/// an arm, and partial early-exit tuples for `!` arms.
fn for_each_joins(
    flat: &Flat,
    state: &str,
    sequential: bool,
    elem_outcomes: &[Val],
) -> Vec<JoinMove> {
    let mut candidates: Vec<Vec<Val>> = vec![Vec::new()];
    for outcome in elem_outcomes {
        candidates.push(vec![outcome.clone()]);
    }
    for outcome in elem_outcomes {
        candidates.push(vec![outcome.clone(), outcome.clone()]);
    }
    for first in elem_outcomes {
        for second in elem_outcomes {
            if first != second {
                candidates.push(vec![first.clone(), second.clone()]);
            }
        }
    }

    let mut taken: BTreeSet<(usize, Option<String>)> = BTreeSet::new();
    let mut covered_arms: BTreeSet<usize> = BTreeSet::new();
    let mut joins = Vec::new();
    for list in candidates {
        if joins.len() >= JOINS {
            break;
        }
        let list = Val::List(list);
        if let Some((arm_index, arm, renamed)) = flat.matched_arm(state, &list) {
            covered_arms.insert(arm_index);
            if taken.insert(join_key(arm_index, arm, &renamed)) {
                joins.push(JoinMove::Complete(list));
            }
        }
    }

    // For any uncovered non-early arm that requires a longer positional list
    // pattern (e.g. `[@ok, @ok, @ok]`), synthesize a witness at that arity.
    let Some(step) = flat.states.get(state) else {
        return joins;
    };
    if !elem_outcomes.is_empty() {
        let dummy_flat = || Flat {
            machine: String::new(),
            item: None,
            start: String::new(),
            states: BTreeMap::new(),
        };
        for (arm_index, arm) in step.arms.iter().enumerate() {
            if joins.len() >= JOINS {
                break;
            }
            if arm.early || covered_arms.contains(&arm_index) {
                continue;
            }
            let mut arities: Vec<usize> = Vec::new();
            for pattern in &arm.patterns {
                if let Pat::List { fields, .. } = pattern {
                    let min_len = fields.iter().filter(|f| **f != PatField::Rest).count();
                    for len in [min_len, min_len.saturating_add(1)] {
                        if (1..=8).contains(&len) && !arities.contains(&len) {
                            arities.push(len);
                        }
                    }
                }
            }
            for len in arities {
                let branches: Vec<Branch> = (0..len)
                    .map(|_| Branch {
                        flat: dummy_flat(),
                        after: None,
                    })
                    .collect();
                let ends: Vec<Vec<Val>> = vec![elem_outcomes.to_vec(); len];
                if let Some(witness) =
                    find_arm_witness(flat, state, &branches, &ends, arm_index, arm)
                {
                    let list = Val::List(witness);
                    if let Some((matched, rule, renamed)) = flat.matched_arm(state, &list) {
                        covered_arms.insert(matched);
                        if taken.insert(join_key(matched, rule, &renamed)) {
                            joins.push(JoinMove::Complete(list));
                        }
                    }
                    break;
                }
            }
        }
    }

    // Early (`!`) arms: try partial tuples representing one (or two, when an
    // early arm inspects multiple finished elements) completed instances while
    // another instance is still running.
    if step.arms.iter().any(|arm| arm.early) {
        let mut partials: Vec<Vec<Option<Val>>> = Vec::new();
        for outcome in elem_outcomes {
            partials.push(vec![Some(outcome.clone()), None]);
            if !sequential {
                partials.push(vec![None, Some(outcome.clone())]);
            }
        }
        let multi_early = step.arms.iter().filter(|arm| arm.early).any(|arm| {
            arm.patterns.iter().any(|pattern| match pattern {
                Pat::List { fields, .. } => {
                    fields.iter().filter(|f| **f != PatField::Rest).count() > 1
                }
                _ => false,
            })
        });
        if multi_early {
            for first in elem_outcomes {
                for second in elem_outcomes {
                    partials.push(vec![Some(first.clone()), Some(second.clone()), None]);
                }
            }
        }
        for partial in partials {
            if joins.len() >= JOINS {
                break;
            }
            if let Some((matched, rule, bound)) = flat.early_match_partial(state, &partial)
                && taken.insert(early_join_key(matched, rule, &bound))
            {
                joins.push(JoinMove::Early(partial));
            }
        }
    }
    joins
}

/// Whether `expr` can be evaluated to a concrete value using only `slots`.
fn expr_resolvable(expr: &Expr, slots: &BTreeMap<String, Val>) -> bool {
    match expr {
        Expr::Known(_) => true,
        Expr::Slot(key) => slots.contains_key(key),
        Expr::Bound(_) | Expr::Missing(_) => false,
        Expr::Field(record, _) => expr_resolvable(record, slots),
        Expr::Text(pieces) => pieces.iter().all(|piece| match piece {
            crate::value::Piece::Text(_) => true,
            crate::value::Piece::Fill(inner) => expr_resolvable(inner, slots),
        }),
        Expr::Record { fields, .. } => fields
            .iter()
            .all(|(_, inner)| expr_resolvable(inner, slots)),
        Expr::Outcome { values, .. } => values.iter().all(|inner| expr_resolvable(inner, slots)),
    }
}

/// Representative outcomes a `Fold` state can end with: `@ok(init)` (for an
/// empty list when `init` is concrete) plus every outcome that the fold body
/// can end with, deduplicated by arm and forwarded outcome.
fn fold_joins(
    flat: &Flat,
    state: &str,
    init_val: Option<Val>,
    body_outcomes: &[Val],
) -> Vec<JoinMove> {
    let mut candidates: Vec<Val> = Vec::new();
    if let Some(val) = init_val {
        candidates.push(Val::outcome(Head::Ok, vec![val]));
    }
    candidates.extend(body_outcomes.iter().cloned());
    let mut taken: BTreeSet<(usize, Option<String>)> = BTreeSet::new();
    let mut joins = Vec::new();
    for outcome in candidates {
        if joins.len() >= JOINS {
            break;
        }
        if let Some((arm_index, arm, renamed)) = flat.matched_arm(state, &outcome)
            && taken.insert(join_key(arm_index, arm, &renamed))
        {
            joins.push(JoinMove::Complete(outcome));
        }
    }
    joins
}

/// Searches for a dependency-consistent branch-outcome tuple that reaches
/// `target_arm` at `state`.
fn find_arm_witness(
    flat: &Flat,
    state: &str,
    branches: &[Branch],
    ends: &[Vec<Val>],
    target_arm: usize,
    arm: &Rule,
) -> Option<Vec<Val>> {
    let blocked = Val::outcome(Head::Blocked, Vec::new());
    let eff_ends: Vec<Vec<Val>> = ends
        .iter()
        .enumerate()
        .map(|(index, outcomes)| {
            let mut list = outcomes.clone();
            if branches[index].after.is_some() && !list.contains(&blocked) {
                list.push(blocked.clone());
            }
            list
        })
        .collect();
    let step = flat.states.get(state)?;
    let no_renames = step.renames.is_empty();
    let mut forbidden_fields: Vec<&PatField> = Vec::new();
    if no_renames {
        for earlier in &step.arms[..target_arm] {
            for pattern in &earlier.patterns {
                if let Pat::List { fields, .. } = pattern
                    && let [PatField::Rest, found, PatField::Rest] = fields.as_slice()
                {
                    forbidden_fields.push(found);
                }
            }
        }
    }
    let allowed = |val: &Val| -> bool {
        !forbidden_fields
            .iter()
            .any(|field| field_matches(field, val))
    };

    for pattern in &arm.patterns {
        if no_renames && matches!(pattern, Pat::Outcome { .. } | Pat::Kind { .. }) {
            continue;
        }
        let mut budget = SEARCH_BUDGET;
        if no_renames && let Pat::List { fields, .. } = pattern {
            if let [PatField::Rest, found, PatField::Rest] = fields.as_slice() {
                for pivot in 0..eff_ends.len() {
                    let matching: Vec<&Val> = eff_ends[pivot]
                        .iter()
                        .filter(|val| allowed(val) && field_matches(found, val))
                        .collect();
                    if matching.is_empty() {
                        continue;
                    }
                    let mut domains: Vec<Vec<&Val>> = eff_ends
                        .iter()
                        .map(|outcomes| outcomes.iter().filter(|val| allowed(val)).collect())
                        .collect();
                    domains[pivot] = matching;
                    if let Some(found) =
                        search_witness(flat, state, branches, target_arm, &domains, &mut budget)
                    {
                        return Some(found);
                    }
                }
                continue;
            }
            let Some(aligned) = crate::types::align(fields, eff_ends.len()) else {
                continue;
            };
            let mut domains: Vec<Vec<&Val>> = eff_ends
                .iter()
                .map(|outcomes| outcomes.iter().filter(|val| allowed(val)).collect())
                .collect();
            for (field, at) in fields.iter().zip(&aligned) {
                if let Some(branch) = *at {
                    domains[branch].retain(|val| field_matches(field, val));
                }
            }
            if let Some(found) =
                search_witness(flat, state, branches, target_arm, &domains, &mut budget)
            {
                return Some(found);
            }
            continue;
        }
        let domains: Vec<Vec<&Val>> = eff_ends
            .iter()
            .map(|outcomes| outcomes.iter().filter(|val| allowed(val)).collect())
            .collect();
        if let Some(found) =
            search_witness(flat, state, branches, target_arm, &domains, &mut budget)
        {
            return Some(found);
        }
    }
    None
}

/// Bounded backtracking search over per-branch outcome domains for a
/// dependency-consistent tuple that takes `target_arm`.
fn search_witness(
    flat: &Flat,
    state: &str,
    branches: &[Branch],
    target_arm: usize,
    domains: &[Vec<&Val>],
    budget: &mut usize,
) -> Option<Vec<Val>> {
    if domains.iter().any(Vec::is_empty) {
        return None;
    }
    fn dfs(
        flat: &Flat,
        state: &str,
        branches: &[Branch],
        target_arm: usize,
        domains: &[Vec<&Val>],
        current: &mut Vec<Val>,
        budget: &mut usize,
    ) -> Option<Vec<Val>> {
        if *budget == 0 {
            return None;
        }
        let branch = current.len();
        if branch == domains.len() {
            *budget -= 1;
            let list = Val::List(current.clone());
            if let Some((index, _, _)) = flat.matched_arm(state, &list)
                && index == target_arm
            {
                return Some(current.clone());
            }
            return None;
        }
        let must_block = branches[branch]
            .after
            .as_ref()
            .is_some_and(|dep| !dep.eval_complete(current));
        for value in &domains[branch] {
            let is_blocked = matches!(
                value,
                Val::Outcome {
                    head: Head::Blocked,
                    ..
                }
            );
            if must_block != is_blocked {
                continue;
            }
            current.push((*value).clone());
            if let Some(found) = dfs(flat, state, branches, target_arm, domains, current, budget) {
                return Some(found);
            }
            current.pop();
            if *budget == 0 {
                return None;
            }
        }
        None
    }
    let mut current = Vec::with_capacity(domains.len());
    dfs(
        flat,
        state,
        branches,
        target_arm,
        domains,
        &mut current,
        budget,
    )
}

fn field_matches(field: &PatField, value: &Val) -> bool {
    match field {
        PatField::Literal(literal) => literal == value,
        PatField::Any | PatField::Rest => true,
        PatField::Bind { reading: None, .. } => true,
        PatField::Bind {
            reading: Some(reading),
            ..
        } => reading.read(value).is_some(),
        PatField::Pattern(pattern) => pattern.matches(value).is_some(),
    }
}

/// Outcomes of a space, one for each way the arms can go: values made of
/// the literals the arms name, and of others, which the arms are tried
/// with as a run tries them.
pub(crate) fn samples(space: &Space, renames: &[Rule], arms: &[Rule]) -> Vec<Val> {
    let mut texts = vec![String::from("x")];
    let mut numbers = vec![1i64];
    let mut named_heads: Vec<String> = Vec::new();
    let mut record_samples: Vec<Val> = Vec::new();
    let mut max_list_len: usize = 2;
    for rule in renames.iter().chain(arms) {
        for pattern in &rule.patterns {
            literals(
                pattern,
                &mut texts,
                &mut numbers,
                &mut named_heads,
                &mut record_samples,
                &mut max_list_len,
            );
        }
    }
    // And a number and a text that no arm names.
    let fresh = numbers.iter().max().map_or(1, |most| most + 1);
    numbers.push(fresh);
    let mut other = String::from("other");
    while texts.contains(&other) {
        other.push('-');
    }
    texts.push(other);
    let mut candidates = Vec::new();
    for shape in &space.0 {
        candidates.extend(shape_samples(
            shape,
            &texts,
            &numbers,
            &named_heads,
            &record_samples,
            max_list_len,
        ));
    }
    // One for each arm, and each head that reaches it, so that what a caller
    // matches on the outcome passed on is there too.
    let mut taken: BTreeSet<(usize, Head)> = BTreeSet::new();
    let mut samples = Vec::new();
    for candidate in candidates {
        let mut renamed = candidate.clone();
        for rule in renames {
            if let Some(mut bound) = rule
                .patterns
                .iter()
                .find_map(|pattern| pattern.matches(&candidate))
            {
                if let To::Rename(expr) = &rule.to {
                    bound.insert(WHOLE.into(), candidate.clone());
                    let slots = BTreeMap::new();
                    renamed = expr.eval(&crate::value::Scope {
                        slots: &slots,
                        bound: &bound,
                    });
                }
                break;
            }
        }
        let arm = arms.iter().position(|rule| {
            rule.patterns
                .iter()
                .any(|pattern| pattern.matches(&renamed).is_some())
        });
        let head = match &renamed {
            Val::Outcome { head, .. } => head.clone(),
            _ => Head::Named(String::new()),
        };
        if let Some(arm) = arm
            && taken.insert((arm, head))
        {
            samples.push((arm, candidate));
        }
    }
    // In the order of the arms, the first first.
    samples.sort_by_key(|(arm, _)| *arm);
    samples.into_iter().map(|(_, sample)| sample).collect()
}

fn literals(
    pattern: &Pat,
    texts: &mut Vec<String>,
    numbers: &mut Vec<i64>,
    named_heads: &mut Vec<String>,
    record_samples: &mut Vec<Val>,
    max_list_len: &mut usize,
) {
    match pattern {
        Pat::Outcome {
            head: Head::Named(name),
            ..
        } if !named_heads.contains(name) => {
            named_heads.push(name.clone());
        }
        Pat::Literal {
            value: Val::Text(text),
            ..
        } if !texts.contains(text) => {
            texts.push(text.clone());
        }
        Pat::Literal {
            value: Val::Number(number),
            ..
        } if !numbers.contains(number) => {
            numbers.push(*number);
        }
        Pat::Bind {
            reading: Some(reading),
            ..
        } => {
            let sample = reading_sample(reading);
            if !texts.contains(&sample) {
                texts.push(sample);
            }
            let val = reading_val(reading);
            if matches!(val, Val::Record { .. }) && !record_samples.contains(&val) {
                record_samples.push(val);
            }
        }
        Pat::List { fields, .. } => {
            let fixed = fields.iter().filter(|f| **f != PatField::Rest).count();
            *max_list_len = (*max_list_len).max(fixed.min(6));
        }
        _ => {}
    }
    let fields = match pattern {
        Pat::Outcome { fields, .. } => fields.as_deref().unwrap_or_default(),
        Pat::List { fields, .. } => fields.as_slice(),
        _ => &[],
    };
    for field in fields {
        match field {
            PatField::Literal(Val::Text(text)) if !texts.contains(text) => texts.push(text.clone()),
            PatField::Literal(Val::Number(number)) if !numbers.contains(number) => {
                numbers.push(*number)
            }
            PatField::Bind {
                reading: Some(reading),
                ..
            } => {
                let sample = reading_sample(reading);
                if !texts.contains(&sample) {
                    texts.push(sample);
                }
                let val = reading_val(reading);
                if matches!(val, Val::Record { .. }) && !record_samples.contains(&val) {
                    record_samples.push(val);
                }
            }
            PatField::Pattern(pattern) => literals(
                pattern,
                texts,
                numbers,
                named_heads,
                record_samples,
                max_list_len,
            ),
            _ => {}
        }
    }
}

/// A typed runtime value matching `reading`.
fn reading_val(reading: &Reading) -> Val {
    match reading {
        Reading::Text | Reading::Any => Val::Text("x".into()),
        Reading::Number => Val::Number(1),
        Reading::List(each) => Val::List(vec![reading_val(each)]),
        Reading::Record { ty, fields } => Val::Record {
            ty: ty.clone(),
            fields: fields
                .iter()
                .map(|(name, reading)| (name.clone(), reading_val(reading)))
                .collect(),
        },
    }
}

/// Text that a reading reads: JSON of its type.
fn reading_sample(reading: &Reading) -> String {
    fn json(reading: &Reading) -> Value {
        match reading {
            Reading::Text => Value::String("x".into()),
            Reading::Number => Value::Number(1.into()),
            Reading::List(each) => Value::Array(vec![json(each)]),
            Reading::Record { fields, .. } => Value::Object(
                fields
                    .iter()
                    .map(|(name, reading)| (name.clone(), json(reading)))
                    .collect(),
            ),
            Reading::Any => Value::String("x".into()),
        }
    }
    json(reading).to_string()
}

/// Values of a shape, made of these texts and numbers.
fn shape_samples(
    shape: &Shape,
    texts: &[String],
    numbers: &[i64],
    named_heads: &[String],
    record_samples: &[Val],
    max_list_len: usize,
) -> Vec<Val> {
    match shape {
        Shape::Outcome { head, fields } => {
            let types = match fields {
                Fields::Exact(types) => types.clone(),
                Fields::Any => vec![FieldTy::Ty(Ty::Text)],
            };
            let mut values: Vec<Vec<Val>> = vec![Vec::new()];
            for ty in &types {
                let each: Vec<Val> = match ty {
                    FieldTy::Literal(value) => vec![value.clone()],
                    FieldTy::Ty(Ty::Number) => {
                        numbers.iter().map(|number| Val::Number(*number)).collect()
                    }
                    FieldTy::Ty(Ty::Out(space)) => space
                        .0
                        .iter()
                        .flat_map(|shape| {
                            shape_samples(
                                shape,
                                texts,
                                numbers,
                                named_heads,
                                record_samples,
                                max_list_len,
                            )
                        })
                        .take(4)
                        .collect(),
                    FieldTy::Ty(_) => texts.iter().map(|text| Val::Text(text.clone())).collect(),
                };
                let mut more = Vec::new();
                for value in &values {
                    for one in &each {
                        let mut value = value.clone();
                        value.push(one.clone());
                        more.push(value);
                        if more.len() > 256 {
                            break;
                        }
                    }
                }
                values = more;
            }
            let mut samples: Vec<Val> = values
                .into_iter()
                .map(|values| Val::Outcome {
                    head: head.clone(),
                    values,
                })
                .collect();
            if matches!(fields, Fields::Any) {
                samples.push(Val::Outcome {
                    head: head.clone(),
                    values: Vec::new(),
                });
            }
            samples
        }
        Shape::Value { ty, .. } => match ty {
            Ty::Text => texts.iter().map(|text| Val::Text(text.clone())).collect(),
            Ty::Number => numbers.iter().map(|number| Val::Number(*number)).collect(),
            Ty::Record(record) => {
                let mut matching: Vec<Val> = record_samples
                    .iter()
                    .filter(|val| matches!(val, Val::Record { ty, .. } if ty == &record.name))
                    .cloned()
                    .collect();
                if matching.is_empty() {
                    matching.push(Val::Record {
                        ty: record.name.clone(),
                        fields: BTreeMap::new(),
                    });
                }
                matching
            }
            Ty::List(each) => shape_samples(
                &Space::list_of(Space::from_ty(each)),
                texts,
                numbers,
                named_heads,
                record_samples,
                max_list_len,
            ),
            Ty::Out(space) => space
                .0
                .iter()
                .flat_map(|inner| {
                    shape_samples(
                        inner,
                        texts,
                        numbers,
                        named_heads,
                        record_samples,
                        max_list_len,
                    )
                })
                .collect(),
            Ty::Any => {
                let mut out: Vec<Val> = texts.iter().map(|text| Val::Text(text.clone())).collect();
                out.extend(numbers.iter().map(|number| Val::Number(*number)));
                out.extend(shape_samples(
                    &Shape::Anything,
                    texts,
                    numbers,
                    named_heads,
                    record_samples,
                    max_list_len,
                ));
                out
            }
        },
        Shape::Anything => {
            let mut samples = Vec::new();
            let mut heads = vec![Head::Ok, Head::Fail];
            for name in named_heads {
                heads.push(Head::Named(name.clone()));
            }
            for head in heads {
                samples.push(Val::Outcome {
                    head: head.clone(),
                    values: Vec::new(),
                });
                for text in texts {
                    samples.push(Val::Outcome {
                        head: head.clone(),
                        values: vec![Val::Text(text.clone())],
                    });
                    for other in texts {
                        samples.push(Val::Outcome {
                            head: head.clone(),
                            values: vec![Val::Text(text.clone()), Val::Text(other.clone())],
                        });
                    }
                }
            }
            samples.push(Val::Outcome {
                head: Head::Named("other".into()),
                values: Vec::new(),
            });
            samples
        }
        Shape::Var { bound, .. } => bound
            .0
            .iter()
            .flat_map(|inner| {
                shape_samples(
                    inner,
                    texts,
                    numbers,
                    named_heads,
                    record_samples,
                    max_list_len,
                )
            })
            .collect(),
        Shape::ListOf { each, min, max } => {
            let mut samples = Vec::new();
            if *min == 0 {
                samples.push(Val::List(Vec::new()));
            }
            let elems: Vec<Val> = each
                .0
                .iter()
                .flat_map(|inner| {
                    shape_samples(
                        inner,
                        texts,
                        numbers,
                        named_heads,
                        record_samples,
                        max_list_len,
                    )
                })
                .take(8)
                .collect();
            if elems.is_empty() {
                return samples;
            }
            let upper = max.unwrap_or(max_list_len.max(2)).min(6);
            for len in (*min).max(1)..=upper {
                for elem in &elems {
                    samples.push(Val::List(vec![elem.clone(); len]));
                    if len >= 2 {
                        let mut mixed = vec![elems[0].clone(); len];
                        mixed[0] = elem.clone();
                        samples.push(Val::List(mixed));
                        let mut tail = vec![elems[0].clone(); len];
                        tail[len - 1] = elem.clone();
                        samples.push(Val::List(tail));
                    }
                    if samples.len() > 256 {
                        return samples;
                    }
                }
            }
            samples
        }
        Shape::List { elements, .. } => {
            let mut rows: Vec<Vec<Val>> = vec![Vec::new()];
            for element in elements {
                let choices: Vec<Val> = element
                    .0
                    .iter()
                    .flat_map(|inner| {
                        shape_samples(
                            inner,
                            texts,
                            numbers,
                            named_heads,
                            record_samples,
                            max_list_len,
                        )
                    })
                    .take(4)
                    .collect();
                let mut next = Vec::new();
                for row in &rows {
                    for choice in &choices {
                        let mut row = row.clone();
                        row.push(choice.clone());
                        next.push(row);
                        if next.len() > 64 {
                            break;
                        }
                    }
                }
                rows = next;
            }
            rows.into_iter().map(Val::List).collect()
        }
    }
}

/// An exploration under way.
struct Exploring<'a> {
    flat: &'a Flat,
    found: Exploration,
    /// The lists of outcomes (complete or early) that each parallel state is
    /// tried with.
    joins: BTreeMap<&'a str, Vec<JoinMove>>,
    reached: BTreeSet<String>,
    taken: BTreeSet<(String, String)>,
    refused: BTreeSet<(String, String)>,
    /// The outcomes the machine can end with, each once.
    outcomes: Vec<Val>,
    moves: u64,
}

impl Exploring<'_> {
    /// Takes every path on from a position, with the moves that led there.
    fn walk(&mut self, position: Position, path: &mut Vec<String>) {
        let flat = self.flat;
        self.reached.insert(position.state.clone());
        self.reached.extend(position.visits.keys().cloned());
        if path.len() >= LONGEST {
            self.found.cut_short = true;
            return;
        }
        if let Some(outcome) = &position.ended {
            if !self.outcomes.contains(outcome) {
                self.outcomes.push(outcome.clone());
            }
            path.push(position.state.clone());
            let ending = self.found.ends.entry(position.state.clone()).or_default();
            ending.paths += 1;
            if ending.shortest.is_empty() || path.len() < ending.shortest.len() {
                ending.shortest = path.clone();
            }
            if path.len() > ending.longest.len() {
                ending.longest = path.clone();
            }
            path.pop();
            return;
        }
        let state = position.state.clone();
        let Some(step) = flat.states.get(&state) else {
            self.refused.insert((state, "unknown state".into()));
            return;
        };
        if matches!(
            step.does,
            Does::Parallel(_) | Does::ForEach(_) | Does::Fold(_)
        ) {
            let tries = self.joins.get(state.as_str()).cloned().unwrap_or_default();
            for item in tries {
                self.moves += 1;
                if self.moves > MOVES {
                    self.found.cut_short = true;
                    return;
                }
                let mut moves = 0;
                let (arm_written, next) = match item {
                    JoinMove::Complete(outcome) => {
                        let Some(arm) = flat.arm_taken(&state, &outcome) else {
                            self.refused.insert((state.clone(), outcome.to_string()));
                            continue;
                        };
                        let mut pos = position.clone();
                        pos.branches.clear();
                        let next = flat.feed_explore(pos, &state, outcome, &mut moves);
                        (arm, next)
                    }
                    JoinMove::Early(partial) => {
                        let Some((_, rule, bound)) = flat.early_match_partial(&state, &partial)
                        else {
                            continue;
                        };
                        let arm = rule.written.clone();
                        let to = rule.to.clone();
                        let mut pos = position.clone();
                        pos.branches.clear();
                        let next = flat.follow_explore(pos, &to, &bound, &mut moves);
                        (arm, next)
                    }
                };
                self.taken.insert((state.clone(), arm_written.clone()));
                match next {
                    Ok(next) => {
                        path.push(format!("{state}:{arm_written}"));
                        self.walk(next, path);
                        path.pop();
                    }
                    Err(refused) => {
                        self.refused.insert((refused.state, refused.outcome));
                    }
                }
            }
            return;
        }
        for outcome in step.samples.clone() {
            self.moves += 1;
            if self.moves > MOVES {
                self.found.cut_short = true;
                return;
            }
            let Some(arm) = flat.arm_taken(&state, &outcome) else {
                self.refused.insert((state.clone(), outcome.to_string()));
                continue;
            };
            self.taken.insert((state.clone(), arm.clone()));
            let mut moves = 0;
            match flat.feed_explore(position.clone(), &state, outcome.clone(), &mut moves) {
                Ok(next) => {
                    path.push(format!("{state}:{arm}"));
                    self.walk(next, path);
                    path.pop();
                }
                Err(refused) => {
                    self.refused.insert((refused.state, refused.outcome));
                }
            }
        }
    }
}
