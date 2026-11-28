//! Exploring a flat machine without running anything: every path that a run
//! can take, when the work or the wait of each state may end with each of
//! its outcomes, within the caps of visits. A parallel state is one move,
//! with each outcome that its branches can join with, and each branch is
//! explored on its own.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::{At, Does, EXHAUSTED, Flat, OTHER, Position};

/// How many moves an exploration makes at most, over all its paths.
const MOVES: u64 = 1_000_000;
/// How long a path may be, in moves, before its exploration stops.
const LONGEST: usize = 2_000;

/// What exploring found.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct Exploration {
    /// The paths to each outcome that the machine can end with.
    pub ends: BTreeMap<String, Ending>,
    /// The states that no path reaches, those of branches included.
    pub unreached: Vec<String>,
    /// The routes that no path takes, each as a state and an outcome.
    pub untaken: Vec<(String, String)>,
    /// The routes that no run can take, since the step refuses them: a cap
    /// that leads nowhere, for example. Each is a state and an outcome.
    pub refused: Vec<(String, String)>,
    /// Whether the exploration stopped before it had seen every path: after
    /// a million moves, or on a path of two thousand.
    pub cut_short: bool,
}

/// The paths to one outcome. A path is its moves: each state, then the
/// outcome that it ended with, as in `build:ok`, and the end state last.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct Ending {
    pub paths: u64,
    pub shortest: Vec<String>,
    pub longest: Vec<String>,
}

impl Flat {
    /// Explores every path of the machine. A path takes each outcome that
    /// a state routes, but `exhausted`, which a cap takes.
    pub fn explore(&self) -> Exploration {
        let mut exploring = Exploring {
            flat: self,
            found: Exploration::default(),
            joins: BTreeMap::new(),
            reached: BTreeSet::new(),
            taken: BTreeSet::new(),
            refused: BTreeSet::new(),
            moves: 0,
        };
        // Each parallel state is explored once, with its branches.
        for (name, step) in &self.states {
            if let Does::Parallel(branches) = &step.does {
                let found: Vec<Exploration> = branches.iter().map(Flat::explore).collect();
                exploring.joins.insert(name, joins(&found));
                for found in found {
                    exploring.found.unreached.extend(found.unreached);
                    exploring.found.untaken.extend(found.untaken);
                    exploring.refused.extend(found.refused);
                    exploring.found.cut_short |= found.cut_short;
                }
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
            ..
        } = exploring;
        let unreached = self
            .states
            .keys()
            .filter(|name| !reached.contains(name.as_str()));
        found.unreached.extend(unreached.cloned());
        // A call goes on with `ok` whenever a run enters it.
        let calls = |name: &str| matches!(self.states[name].does, Does::Call {});
        for name in self.states.keys().filter(|name| !calls(name)) {
            for (outcome, _) in self.edges(name) {
                if outcome != EXHAUSTED && !taken.contains(&(name.as_str(), outcome)) {
                    found.untaken.push((name.clone(), outcome.to_owned()));
                }
            }
        }
        found.unreached.sort();
        found.untaken.sort();
        found.refused = refused.into_iter().collect();
        found
    }
}

/// The outcomes that branches can join with: `ok` when each can end with
/// it, and any other outcome of a branch whose branches before it can each
/// end with `ok`.
fn joins(branches: &[Exploration]) -> BTreeSet<String> {
    let mut outcomes = BTreeSet::new();
    let mut all_ok = true;
    for found in branches {
        if all_ok {
            let others = found.ends.keys().filter(|outcome| *outcome != "ok");
            outcomes.extend(others.cloned());
        }
        all_ok &= found.ends.contains_key("ok");
    }
    if all_ok {
        outcomes.insert("ok".to_owned());
    }
    outcomes
}

/// An exploration under way.
struct Exploring<'a> {
    flat: &'a Flat,
    found: Exploration,
    /// The outcomes that each parallel state can end with.
    joins: BTreeMap<&'a str, BTreeSet<String>>,
    reached: BTreeSet<&'a str>,
    taken: BTreeSet<(&'a str, &'a str)>,
    refused: BTreeSet<(String, String)>,
    moves: u64,
}

impl<'a> Exploring<'a> {
    /// Takes every path on from a position, with the moves that led there.
    fn walk(&mut self, position: Position, path: &mut Vec<String>) {
        let flat = self.flat;
        let (state, step) = flat
            .states
            .get_key_value(&position.state)
            .expect("a state of the machine");
        self.reached.insert(state);
        // And each state that the run passed on the way, as a call does.
        let entered = position.visits.keys();
        let entered = entered.filter_map(|name| flat.states.get_key_value(name));
        self.reached.extend(entered.map(|(name, _)| name.as_str()));
        if path.len() >= LONGEST {
            self.found.cut_short = true;
            return;
        }
        if let At::End(outcome) = flat.at(&position) {
            path.push(position.state.clone());
            let ending = self.found.ends.entry(outcome.to_owned()).or_default();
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
        // The outcomes, as the routes of the state name them: `other` for
        // those it does not route itself.
        let outcomes: Vec<&'a String> = match &step.does {
            Does::Parallel(_) => {
                let joins = self.joins[state.as_str()].iter();
                let routed = joins.filter_map(|outcome| {
                    let on = &step.on;
                    on.get_key_value(outcome)
                        .or_else(|| on.get_key_value(OTHER))
                });
                let routed: BTreeSet<&'a String> = routed.map(|(outcome, _)| outcome).collect();
                routed.into_iter().collect()
            }
            _ => step
                .on
                .keys()
                .filter(|outcome| *outcome != EXHAUSTED)
                .collect(),
        };
        for outcome in outcomes {
            self.moves += 1;
            if self.moves > MOVES {
                self.found.cut_short = true;
                return;
            }
            self.taken.insert((state, outcome));
            match flat.follow(&position, outcome) {
                Ok(next) => {
                    path.push(format!("{state}:{outcome}"));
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
