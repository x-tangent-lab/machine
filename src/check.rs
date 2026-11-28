//! What a flat machine must be before it runs: every state can be reached,
//! and can reach an end, a capped state says where its cap leads, a wait
//! with a limit says where its timeout leads, every loop passes a cap that
//! leads out of it, and so is each branch of a parallel state.

use std::collections::{BTreeMap, BTreeSet};

use crate::{Does, EXHAUSTED, Flat, TIMEOUT};

impl Flat {
    /// What is wrong with the machine, each with the names involved: none
    /// for a machine whose every run ends.
    pub fn check(&self) -> Vec<String> {
        let mut wrong = Vec::new();
        let reached = reach(self, &self.start);
        for name in self
            .states
            .keys()
            .filter(|name| !reached.contains(name.as_str()))
        {
            wrong.push(format!("no run reaches the state `{name}`"));
        }
        for (name, step) in &self.states {
            let reachable = reach(self, name);
            let ends = reachable
                .iter()
                .any(|state| matches!(self.states[*state].does, Does::End(_)));
            if !ends {
                wrong.push(format!("no run ends from the state `{name}`"));
            }
            if step.visits.is_some() && !step.on.contains_key(EXHAUSTED) {
                wrong.push(format!(
                    "the state `{name}` has a cap and no route for `{EXHAUSTED}`"
                ));
            }
            match &step.does {
                Does::Wait(wait) if wait.limit.is_some() && !step.on.contains_key(TIMEOUT) => {
                    wrong.push(format!(
                        "the state `{name}` waits for a while and has no route for `{TIMEOUT}`"
                    ));
                }
                Does::Parallel(branches) => {
                    wrong.extend(branches.iter().flat_map(Flat::check));
                }
                _ => {}
            }
        }
        for group in loops(self) {
            // The loops of the group that pass no cap go round for ever.
            let uncapped: BTreeSet<&str> = group
                .iter()
                .copied()
                .filter(|state| self.states[*state].visits.is_none())
                .collect();
            if let Some(state) = circle(self, &uncapped) {
                wrong.push(format!(
                    "a loop through `{state}` passes no state with a cap of visits"
                ));
            }
            for state in group.iter().filter(|state| !uncapped.contains(*state)) {
                if let Some(to) = self.states[*state].on.get(EXHAUSTED)
                    && group.contains(to.as_str())
                {
                    wrong.push(format!(
                        "the cap of `{state}` leads back into its loop, through `{to}`"
                    ));
                }
            }
        }
        wrong
    }

    /// The routes out of a state: each outcome and where it leads.
    pub(crate) fn edges<'a>(&'a self, state: &str) -> impl Iterator<Item = (&'a str, &'a str)> {
        let on = &self.states[state].on;
        on.iter()
            .map(|(outcome, to)| (outcome.as_str(), to.as_str()))
    }
}

/// The states that a run can reach from a state, that one included.
fn reach<'a>(flat: &'a Flat, from: &'a str) -> BTreeSet<&'a str> {
    let mut reached = BTreeSet::from([from]);
    let mut next = vec![from];
    while let Some(state) = next.pop() {
        for (_, to) in flat.edges(state) {
            if reached.insert(to) {
                next.push(to);
            }
        }
    }
    reached
}

/// The groups of states that a run can go round in: each group holds the
/// states that can all reach each other, and has a loop.
fn loops(flat: &Flat) -> Vec<BTreeSet<&str>> {
    let reached: BTreeMap<&str, BTreeSet<&str>> = flat
        .states
        .keys()
        .map(|name| (name.as_str(), reach(flat, name)))
        .collect();
    let mut seen = BTreeSet::new();
    let mut groups = Vec::new();
    for (name, from) in &reached {
        if seen.contains(name) {
            continue;
        }
        let group: BTreeSet<&str> = from
            .iter()
            .copied()
            .filter(|other| reached[other].contains(name))
            .collect();
        seen.extend(group.iter().copied());
        let round = group.len() > 1 || flat.edges(name).any(|(_, to)| to == *name);
        if round {
            groups.push(group);
        }
    }
    groups
}

/// A state of a loop among these states alone, if there is one.
fn circle<'a>(flat: &'a Flat, among: &BTreeSet<&'a str>) -> Option<&'a str> {
    // States are taken away while one of them leads to none of the others:
    // what is left, if anything, is in loops.
    let mut left = among.clone();
    loop {
        let leaf = left
            .iter()
            .copied()
            .find(|state| !flat.edges(state).any(|(_, to)| left.contains(to)));
        match leaf {
            Some(leaf) => {
                left.remove(leaf);
            }
            None => return left.first().copied(),
        }
    }
}
