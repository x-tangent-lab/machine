//! What a flat machine must be before it runs: every state can reach an
//! end, a capped state says where its cap leads, a wait
//! with a limit says where its timeout leads, no loop is left once every
//! cap is used up, and so is each branch of a parallel state.

use std::collections::{BTreeMap, BTreeSet};

use crate::{Does, EXHAUSTED, Flat, TIMEOUT, routed};

impl Flat {
    /// What is wrong with the machine, each with the names involved: none
    /// for a machine whose every run ends. A state that no run reaches is
    /// not wrong: a machine that fills an open state may end with only some
    /// of the outcomes that it routes. Exploring tells those states.
    pub fn check(&self) -> Vec<String> {
        let mut wrong = Vec::new();
        for (name, step) in &self.states {
            let reachable = reach(self, name);
            let ends = reachable
                .iter()
                .any(|state| matches!(self.states[*state].does, Does::End(_)));
            if !ends {
                wrong.push(format!("no run ends from the state `{name}`"));
            }
            if step.visits.is_some() && routed(&step.on, EXHAUSTED).is_none() {
                wrong.push(format!(
                    "the state `{name}` has a cap and no route for `{EXHAUSTED}`"
                ));
            }
            match &step.does {
                Does::Wait(wait) if wait.limit.is_some() && routed(&step.on, TIMEOUT).is_none() => {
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
        // Once the cap of a state is used up, a run passes it by through
        // its `exhausted` route: a loop that is left once every cap is used
        // up goes round for ever.
        let mut next: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for name in self.states.keys().map(String::as_str) {
            let step = &self.states[name];
            if step.visits.is_some() {
                if self.past(name).is_err() {
                    wrong.push(format!(
                        "the cap of `{name}` leads round to capped states only, through their `exhausted` routes"
                    ));
                }
                continue;
            }
            let after = self
                .edges(name)
                .filter_map(|(_, to)| self.past(to).ok().flatten());
            next.insert(name, after.collect());
        }
        if let Some(state) = circle(&next) {
            wrong.push(format!(
                "a loop through `{state}` can go round for ever: it passes no cap that leads out of it"
            ));
        }
        wrong
    }

    /// The state that a run enters in place of this one once every cap on
    /// the way is used up, through their `exhausted` routes: the first on
    /// the way without a cap. `None` when a cap on the way has no
    /// `exhausted` route, which is said apart, and an error when the routes
    /// go round among capped states.
    fn past<'a>(&'a self, state: &'a str) -> Result<Option<&'a str>, ()> {
        let mut passed = state;
        for _ in 0..=self.states.len() {
            let step = &self.states[passed];
            if step.visits.is_none() {
                return Ok(Some(passed));
            }
            let Some(to) = routed(&step.on, EXHAUSTED) else {
                return Ok(None);
            };
            passed = to;
        }
        Err(())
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

/// A state of a loop of these moves, if there is one.
fn circle<'a>(next: &BTreeMap<&'a str, Vec<&'a str>>) -> Option<&'a str> {
    // States are taken away while one of them leads to none of the others:
    // what is left, if anything, leads into a loop, which following the
    // moves from it finds.
    let mut left: BTreeSet<&str> = next.keys().copied().collect();
    while let Some(leaf) = left
        .iter()
        .copied()
        .find(|state| !next[state].iter().any(|to| left.contains(to)))
    {
        left.remove(leaf);
    }
    let mut state = left.first().copied()?;
    let mut passed = BTreeSet::new();
    while passed.insert(state) {
        state = next[state].iter().copied().find(|to| left.contains(to))?;
    }
    Some(state)
}
