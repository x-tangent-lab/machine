//! Exploring a flat machine without running anything: every path that a run
//! can take, when the work of each state may end with each of its outcomes,
//! within the caps of visits.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::{At, EXHAUSTED, Flat, Position};

/// How many moves an exploration makes at most, over all its paths.
const MOVES: u64 = 1_000_000;
/// How long a path may be, in moves, before its exploration stops.
const LONGEST: usize = 2_000;

/// What exploring found.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct Exploration {
    /// The paths to each outcome that the machine can end with.
    pub ends: BTreeMap<String, Ending>,
    /// The states that no path reaches.
    pub unreached: Vec<String>,
    /// The routes that no path takes, each as a state and an outcome.
    pub untaken: Vec<(String, String)>,
    /// A route that no run can take, since the step refuses it: a cap that
    /// leads nowhere, for example. Each is a state and an outcome.
    pub refused: Vec<(String, String)>,
    /// Whether the exploration stopped before it had seen every path: after
    /// a million moves, or on a path of two thousand.
    pub cut_short: bool,
}

/// The paths to one outcome. A path is its moves: each state, then the
/// outcome that its work ended with, as in `build:ok`, and the end state
/// last.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct Ending {
    pub paths: u64,
    pub shortest: Vec<String>,
    pub longest: Vec<String>,
}

impl Flat {
    /// Explores every path of the machine. A path takes each outcome that
    /// the work of a state routes, but `exhausted`, which a cap takes.
    pub fn explore(&self) -> Exploration {
        let mut exploring = Exploring {
            flat: self,
            found: Exploration::default(),
            reached: BTreeSet::new(),
            taken: BTreeSet::new(),
            refused: BTreeSet::new(),
            moves: 0,
        };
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
        found.unreached = self
            .states
            .keys()
            .filter(|name| !reached.contains(name.as_str()))
            .cloned()
            .collect();
        for name in self.states.keys() {
            for (outcome, _) in self.edges(name) {
                if outcome != EXHAUSTED && !taken.contains(&(name.as_str(), outcome)) {
                    found.untaken.push((name.clone(), outcome.to_owned()));
                }
            }
        }
        found.refused = refused.into_iter().collect();
        found
    }
}

/// An exploration under way.
struct Exploring<'a> {
    flat: &'a Flat,
    found: Exploration,
    reached: BTreeSet<&'a str>,
    taken: BTreeSet<(&'a str, &'a str)>,
    refused: BTreeSet<(String, String)>,
    moves: u64,
}

impl<'a> Exploring<'a> {
    /// Takes every path on from a position, with the moves that led there.
    fn walk(&mut self, position: Position, path: &mut Vec<String>) {
        let flat = self.flat;
        let (name, _) = flat
            .states
            .get_key_value(&position.state)
            .expect("a state of the machine");
        self.reached.insert(name);
        if path.len() >= LONGEST {
            self.found.cut_short = true;
            return;
        }
        match flat.at(&position) {
            At::End(outcome) => {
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
            }
            At::Work { state, .. } => {
                for (outcome, _) in flat.edges(state) {
                    if outcome == EXHAUSTED {
                        continue;
                    }
                    self.moves += 1;
                    if self.moves > MOVES {
                        self.found.cut_short = true;
                        return;
                    }
                    self.taken.insert((state, outcome));
                    match flat.next(&position, outcome) {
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
    }
}
