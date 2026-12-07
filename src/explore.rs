//! Exploring a flat machine without running anything: every path that a run
//! can take, when the work or the wait of each state ends with each of the
//! outcomes that loading found for its arms, within the caps of visits. A
//! parallel state is one move, with each list of outcomes that its branches
//! can end with, and each branch is explored on its own.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::value::{Expr, Pat, PatField};
use crate::{Does, Flat, Position, Rule, To, Val};

/// How many moves an exploration makes at most, over all its paths.
const MOVES: u64 = 1_000_000;
/// How long a path may be, in moves, before its exploration stops.
const LONGEST: usize = 2_000;
/// How many lists of outcomes a parallel state is tried with at most.
const JOINS: usize = 256;

/// What exploring found.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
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
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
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
            if let Does::Parallel(branches) = &step.does {
                let mut ends = Vec::new();
                for branch in branches {
                    let (found, outcomes) = branch.explored();
                    exploring.found.unreached.extend(found.unreached);
                    exploring.found.untaken.extend(found.untaken);
                    exploring.refused.extend(found.refused);
                    exploring.found.cut_short |= found.cut_short;
                    ends.push(outcomes);
                }
                exploring.joins.insert(name, joins(self, name, &ends));
            }
        }
        match self.start() {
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
                Does::Work(_) | Does::Wait(_) | Does::Open {} | Does::Parallel(_)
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
        let step = &self.states[state];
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

/// Deduplication key for a parallel join witness: the arm it takes, plus the
/// forwarded outcome when the arm passes a bound outcome through whole (as
/// `all` and `any` do with `^F` and `^W`).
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
        _ => None,
    };
    (arm_index, forwarded)
}

/// The lists of outcomes a parallel state is tried with: cheap structural
/// combinations first (all-first, single-branch deviations, and all-same-head
/// tuples), then arm-guided witness synthesis for any arm still uncovered.
fn joins(flat: &Flat, state: &str, ends: &[Vec<Val>]) -> Vec<Val> {
    let Some(first) = ends
        .iter()
        .map(|outcomes| outcomes.first().cloned())
        .collect::<Option<Vec<Val>>>()
    else {
        return Vec::new();
    };
    let mut candidates = vec![first.clone()];
    for (branch, outcomes) in ends.iter().enumerate() {
        for outcome in outcomes.iter().skip(1) {
            let mut list = first.clone();
            list[branch] = outcome.clone();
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
        let list: Vec<Val> = ends
            .iter()
            .map(|outcomes| {
                outcomes
                    .iter()
                    .find(|outcome| matches!(outcome, Val::Outcome { head: h, .. } if h == head))
                    .unwrap_or(&outcomes[0])
                    .clone()
            })
            .collect();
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
                joins.push(list);
            }
        }
    }

    // For any arm still uncovered, synthesize a witness tuple directly from its
    // patterns and the exclusions implied by earlier arms.
    let step = &flat.states[state];
    for (arm_index, arm) in step.arms.iter().enumerate() {
        if joins.len() >= JOINS {
            break;
        }
        if covered_arms.contains(&arm_index) {
            continue;
        }
        if let Some(witness) = find_arm_witness(flat, state, ends, arm_index, arm) {
            let list = Val::List(witness);
            if let Some((matched, rule, renamed)) = flat.matched_arm(state, &list) {
                covered_arms.insert(matched);
                if taken.insert(join_key(matched, rule, &renamed)) {
                    joins.push(list);
                }
            }
        }
    }
    joins
}

/// Searches for a branch-outcome tuple that reaches `target_arm` at `state`.
fn find_arm_witness(
    flat: &Flat,
    state: &str,
    ends: &[Vec<Val>],
    target_arm: usize,
    arm: &Rule,
) -> Option<Vec<Val>> {
    let step = &flat.states[state];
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
                for pivot in 0..ends.len() {
                    let matching: Vec<&Val> = ends[pivot]
                        .iter()
                        .filter(|val| allowed(val) && field_matches(found, val))
                        .collect();
                    if matching.is_empty() {
                        continue;
                    }
                    let mut domains: Vec<Vec<&Val>> = ends
                        .iter()
                        .map(|outcomes| outcomes.iter().filter(|val| allowed(val)).collect())
                        .collect();
                    domains[pivot] = matching;
                    if let Some(found) =
                        search_witness(flat, state, target_arm, &domains, &mut budget)
                    {
                        return Some(found);
                    }
                }
                continue;
            }
            let Some(aligned) = crate::types::align(fields, ends.len()) else {
                continue;
            };
            let mut domains: Vec<Vec<&Val>> = ends
                .iter()
                .map(|outcomes| outcomes.iter().filter(|val| allowed(val)).collect())
                .collect();
            for (field, at) in fields.iter().zip(&aligned) {
                if let Some(branch) = *at {
                    domains[branch].retain(|val| field_matches(field, val));
                }
            }
            if let Some(found) = search_witness(flat, state, target_arm, &domains, &mut budget) {
                return Some(found);
            }
            continue;
        }
        let domains: Vec<Vec<&Val>> = ends
            .iter()
            .map(|outcomes| outcomes.iter().filter(|val| allowed(val)).collect())
            .collect();
        if let Some(found) = search_witness(flat, state, target_arm, &domains, &mut budget) {
            return Some(found);
        }
    }
    None
}

/// Bounded backtracking search over per-branch outcome domains for a tuple that
/// takes `target_arm`.
fn search_witness(
    flat: &Flat,
    state: &str,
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
        for value in &domains[branch] {
            current.push((*value).clone());
            if let Some(found) = dfs(flat, state, target_arm, domains, current, budget) {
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
    dfs(flat, state, target_arm, domains, &mut current, budget)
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

/// An exploration under way.
struct Exploring<'a> {
    flat: &'a Flat,
    found: Exploration,
    /// The lists of outcomes that each parallel state is tried with.
    joins: BTreeMap<&'a str, Vec<Val>>,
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
        let step = &flat.states[&state];
        let tries: Vec<Val> = match &step.does {
            Does::Parallel(_) => self.joins.get(state.as_str()).cloned().unwrap_or_default(),
            _ => step.samples.clone(),
        };
        for outcome in tries {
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
            let next = match &step.does {
                Does::Parallel(_) => {
                    let mut position = position.clone();
                    position.branches.clear();
                    flat.feed(position, &state, outcome.clone(), &mut moves)
                }
                _ => flat.feed(position.clone(), &state, outcome.clone(), &mut moves),
            };
            match next {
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
