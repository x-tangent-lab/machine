//! What a flat machine must be before it runs: every state can be reached,
//! and can reach an end, a capped state says where its cap leads, and every
//! loop passes a cap that leads out of it.

use std::collections::{BTreeMap, BTreeSet};

use crate::{EXHAUSTED, Flat, Step};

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
            let ends = reach(self, name)
                .iter()
                .any(|state| matches!(self.states[*state], Step::End { .. }));
            if !ends {
                wrong.push(format!("no run ends from the state `{name}`"));
            }
            if let Step::Work {
                visits: Some(_),
                on,
                ..
            } = step
                && !on.contains_key(EXHAUSTED)
            {
                wrong.push(format!(
                    "the state `{name}` has a cap and no route for `{EXHAUSTED}`"
                ));
            }
        }
        for group in loops(self) {
            let capped: Vec<&str> = group
                .iter()
                .copied()
                .filter(|state| self.cap(state).is_some())
                .collect();
            // The loops of the group that pass no cap go round for ever.
            let uncapped: BTreeSet<&str> = group
                .iter()
                .copied()
                .filter(|state| self.cap(state).is_none())
                .collect();
            if let Some(state) = circle(self, &uncapped) {
                wrong.push(format!(
                    "a loop through `{state}` passes no state with a cap of visits"
                ));
            }
            for state in capped {
                let out = self.edges(state).find(|(outcome, _)| *outcome == EXHAUSTED);
                if let Some((_, to)) = out
                    && group.contains(to)
                {
                    wrong.push(format!(
                        "the cap of `{state}` leads back into its loop, through `{to}`"
                    ));
                }
            }
        }
        wrong
    }

    /// The cap of visits of a state.
    fn cap(&self, state: &str) -> Option<u32> {
        match &self.states[state] {
            Step::Work { visits, .. } => *visits,
            Step::End { .. } => None,
        }
    }

    /// The routes out of a state: each outcome and where it leads.
    pub(crate) fn edges<'a>(&'a self, state: &str) -> impl Iterator<Item = (&'a str, &'a str)> {
        let on = match &self.states[state] {
            Step::Work { on, .. } => Some(on),
            Step::End { .. } => None,
        };
        on.into_iter()
            .flatten()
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
