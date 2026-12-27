//! What a flat machine must be before it runs: every state can reach an
//! end, and no loop is left once every cap that bounds it is used up; and
//! so is each branch of a parallel state.
//!
//! A cap bounds a loop only when its machine keeps running all along the
//! loop: a loop that enters the call of that machine again starts its
//! counts from nothing.

use std::collections::{BTreeMap, BTreeSet};

use crate::load::Diagnostic;
use crate::syntax::Head;
use crate::{Does, Flat, To, Val};

/// A place of the run in the flat machine: entering a state, or a call
/// taking the outcome of what it called.
type Node<'a> = (&'a str, bool);

impl Flat {
    /// What is wrong with the machine, each with the state involved: none
    /// for a machine whose every run ends.
    pub fn check(&self) -> Vec<Diagnostic> {
        let mut wrong = Vec::new();
        if !self.states.contains_key(&self.start) {
            wrong.push(Diagnostic::at_state(
                &self.start,
                format!("start state `{}` does not exist", self.start),
            ));
        }
        for (name, step) in &self.states {
            if let Does::Call { start } = &step.does {
                let to = target(start);
                if !to.is_empty() && !self.states.contains_key(to) {
                    wrong.push(Diagnostic::at_state(
                        name,
                        format!("state `{name}` refers to unknown state `{to}`"),
                    ));
                }
            }
            for arm in &step.arms {
                let to = target(&arm.to);
                if !to.is_empty() && !self.states.contains_key(to) {
                    wrong.push(Diagnostic::at_state(
                        name,
                        format!("state `{name}` refers to unknown state `{to}`"),
                    ));
                }
            }
            let reachable = self.reach((name, false));
            let ends = reachable.iter().any(|(state, _)| {
                self.states
                    .get(*state)
                    .is_some_and(|step| matches!(step.does, Does::End {}))
            });
            if !ends {
                wrong.push(Diagnostic::at_state(
                    name,
                    format!("no run ends from the state `{name}`"),
                ));
            }
            if let Does::Parallel(branches) = &step.does {
                for (index, branch) in branches.iter().enumerate() {
                    if let Some(after) = &branch.after {
                        let mut bad = Vec::new();
                        after.check_indices(index, &mut bad);
                        for problem in bad {
                            wrong.push(Diagnostic::at_state(
                                name,
                                format!(
                                    "branch {index} of `{name}` has an invalid dependency on {problem}"
                                ),
                            ));
                        }
                    }
                    wrong.extend(branch.flat.check());
                }
            }
            if let Does::ForEach(for_each) = &step.does {
                wrong.extend(for_each.body.check());
            }
            if let Does::Fold(fold) = &step.does {
                wrong.extend(fold.body.check());
            }
        }
        // A cap bounds the loops through it that do not enter its call
        // again: it is cut away, its entries going where its `@exhausted`
        // arm leads, and the loops left are looked at again, until none is
        // left, or none can be cut.
        let mut cut: BTreeSet<&str> = BTreeSet::new();
        loop {
            let mut next: BTreeMap<Node, Vec<Node>> = BTreeMap::new();
            for name in self.states.keys().map(String::as_str) {
                for place in [(name, false), (name, true)] {
                    if !place.1 && cut.contains(name) {
                        continue;
                    }
                    let after = self.edges(place).into_iter();
                    let after = after.filter_map(|to| self.past(to, &cut).ok().flatten());
                    next.insert(place, after.collect());
                }
            }
            let circles = circles(&next);
            if circles.is_empty() {
                break;
            }
            let mut more = false;
            for circle in &circles {
                for (name, fed) in circle {
                    if *fed
                        || cut.contains(name)
                        || self
                            .states
                            .get(*name)
                            .is_none_or(|step| step.visits.is_none())
                    {
                        continue;
                    }
                    let enters_again = self
                        .reset(name)
                        .is_some_and(|call| circle.contains(&(call, false)));
                    if !enters_again {
                        if self.past((name, false), &cut).is_err() {
                            wrong.push(Diagnostic::at_state(
                                *name,
                                format!(
                                    "the cap of `{name}` leads round to capped states only, through their `@exhausted` arms"
                                ),
                            ));
                        }
                        cut.insert(name);
                        more = true;
                    }
                }
            }
            if !more {
                let state = circles[0].iter().next().map_or("", |(state, _)| state);
                wrong.push(Diagnostic::at_state(
                    state,
                    format!(
                        "a loop through `{state}` can go round for ever: it passes no cap of a machine that keeps running all along it"
                    ),
                ));
                break;
            }
        }
        wrong
    }

    /// The call whose entry starts the counts of a state again: the
    /// innermost call that copied it in.
    fn reset(&self, state: &str) -> Option<&str> {
        let calls = self.states.iter().filter(|(name, step)| {
            matches!(step.does, Does::Call { .. }) && state.starts_with(&format!("{name}/"))
        });
        calls
            .map(|(name, _)| name.as_str())
            .max_by_key(|name| name.len())
    }

    /// Where a run goes in place of entering this state, once the caps on
    /// the way that are cut are used up, through their `@exhausted` arms.
    /// `None` when a cap leads nowhere, and an error when the arms go round
    /// among cut caps.
    fn past<'a>(&'a self, node: Node<'a>, cut: &BTreeSet<&str>) -> Result<Option<Node<'a>>, ()> {
        let mut passed = node;
        for _ in 0..=self.states.len() {
            if passed.1 || !cut.contains(passed.0) {
                return Ok(Some(passed));
            }
            let Some(to) = self.exhausted(passed.0) else {
                return Ok(None);
            };
            passed = to;
        }
        Err(())
    }

    /// Where `@exhausted` leads from a state.
    fn exhausted(&self, state: &str) -> Option<Node<'_>> {
        let outcome = Val::outcome(Head::Exhausted, Vec::new());
        let arm = self.states.get(state)?.arms.iter().find(|arm| {
            arm.patterns
                .iter()
                .any(|pattern| pattern.matches(&outcome).is_some())
        })?;
        Some(node(&arm.to))
    }

    /// Where a run goes from a place: from entering a call, to what it
    /// starts; from anything else, by its arms.
    fn edges<'a>(&'a self, (state, fed): Node<'a>) -> Vec<Node<'a>> {
        let Some(step) = self.states.get(state) else {
            return Vec::new();
        };
        match &step.does {
            Does::Call { start } if !fed => vec![node(start)],
            Does::End {} => Vec::new(),
            _ => step.arms.iter().map(|arm| node(&arm.to)).collect(),
        }
    }

    /// The places that a run can reach from one, that one included.
    fn reach<'a>(&'a self, from: Node<'a>) -> BTreeSet<Node<'a>> {
        let mut reached = BTreeSet::from([from]);
        let mut next = vec![from];
        while let Some(place) = next.pop() {
            for to in self.edges(place) {
                if self.states.contains_key(to.0) && reached.insert(to) {
                    next.push(to);
                }
            }
        }
        reached
    }
}

/// The circles of these moves: each group of places that lie on one
/// together, with at least two places, or one that leads to itself.
fn circles<'a>(next: &BTreeMap<Node<'a>, Vec<Node<'a>>>) -> Vec<BTreeSet<Node<'a>>> {
    // Tarjan's strongly connected components.
    struct Search<'a, 'b> {
        next: &'b BTreeMap<Node<'a>, Vec<Node<'a>>>,
        index: BTreeMap<Node<'a>, usize>,
        low: BTreeMap<Node<'a>, usize>,
        stack: Vec<Node<'a>>,
        on: BTreeSet<Node<'a>>,
        count: usize,
        found: Vec<BTreeSet<Node<'a>>>,
    }
    fn visit<'a>(search: &mut Search<'a, '_>, place: Node<'a>) {
        search.index.insert(place, search.count);
        search.low.insert(place, search.count);
        search.count += 1;
        search.stack.push(place);
        search.on.insert(place);
        let after = search.next.get(&place).cloned().unwrap_or_default();
        for to in &after {
            if !search.next.contains_key(to) {
                continue;
            }
            if !search.index.contains_key(to) {
                visit(search, *to);
                let low = search.low[&place].min(search.low[to]);
                search.low.insert(place, low);
            } else if search.on.contains(to) {
                let low = search.low[&place].min(search.index[to]);
                search.low.insert(place, low);
            }
        }
        if search.low[&place] == search.index[&place] {
            let mut group = BTreeSet::new();
            while let Some(member) = search.stack.pop() {
                search.on.remove(&member);
                group.insert(member);
                if member == place {
                    break;
                }
            }
            if group.len() > 1 || after.contains(&place) {
                search.found.push(group);
            }
        }
    }
    let mut search = Search {
        next,
        index: BTreeMap::new(),
        low: BTreeMap::new(),
        stack: Vec::new(),
        on: BTreeSet::new(),
        count: 0,
        found: Vec::new(),
    };
    for place in next.keys() {
        if !search.index.contains_key(place) {
            visit(&mut search, *place);
        }
    }
    search.found
}

/// The place that what follows an arm leads to.
fn node(to: &To) -> Node<'_> {
    match to {
        To::Feed { state, .. } => (state, true),
        To::Enter { state, .. } | To::End { state, .. } => (state, false),
        To::Rename(_) => ("", false),
    }
}

/// The state that what follows an arm leads to.
pub(crate) fn target(to: &To) -> &str {
    match to {
        To::Enter { state, .. } | To::Feed { state, .. } | To::End { state, .. } => state,
        To::Rename(_) => "",
    }
}
