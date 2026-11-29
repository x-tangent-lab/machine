//! Exploring a flat machine without running anything: every path that a run
//! can take, when the work or the wait of each state ends with each of the
//! outcomes that loading found for its arms, within the caps of visits. A
//! parallel state is one move, with each list of outcomes that its branches
//! can end with, and each branch is explored on its own.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::{Does, Flat, Position, Val};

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
        let step = &self.states[state];
        let mut outcome = outcome.clone();
        for rename in &step.renames {
            if let Some(bound) = rename
                .patterns
                .iter()
                .find_map(|pattern| pattern.matches(&outcome))
            {
                if let crate::To::Rename(expr) = &rename.to {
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
        let arm = step.arms.iter().find(|arm| {
            arm.patterns
                .iter()
                .any(|pattern| pattern.matches(&outcome).is_some())
        })?;
        Some(arm.written.clone())
    }
}

/// The lists of outcomes a parallel state is tried with: each branch with
/// its first outcome, then each outcome of each branch in turn, the others
/// keeping their first; one list for each arm that such a list takes.
fn joins(flat: &Flat, state: &str, ends: &[Vec<Val>]) -> Vec<Val> {
    let Some(first) = ends
        .iter()
        .map(|outcomes| outcomes.first().cloned())
        .collect::<Option<Vec<Val>>>()
    else {
        return Vec::new();
    };
    let mut lists = vec![first.clone()];
    for (branch, outcomes) in ends.iter().enumerate() {
        for outcome in outcomes.iter().skip(1) {
            let mut list = first.clone();
            list[branch] = outcome.clone();
            lists.push(list);
        }
    }
    let mut taken = BTreeSet::new();
    let mut joins = Vec::new();
    for list in lists.into_iter().take(JOINS) {
        let list = Val::List(list);
        if let Some(arm) = flat.arm_taken(state, &list)
            && taken.insert(arm)
        {
            joins.push(list);
        }
    }
    joins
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
