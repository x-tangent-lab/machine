//! Combining: from the machines of a description, the one flat machine that
//! its start machine is once every call is copied in where it is made, and
//! the flat machine of each branch of a parallel state.
//!
//! It goes in two passes. The first copies each state under the name of its
//! place, and makes each state that only passes the run on, a call or the
//! end of a called machine, a jump to where the run goes, and each state
//! keeps the calls that copied it in. The second follows the jumps, so that
//! only work, waits, parallel states and ends are left.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::{Call, Description, Does, EXHAUSTED, Flat, Machine, Route, State, Step};

/// A state of the first pass.
enum Copied {
    Step(Step),
    /// A state that passes the run on to another one at once.
    Jump(String),
}

/// What the first pass makes.
#[derive(Default)]
struct Copies {
    states: BTreeMap<String, Copied>,
    /// The caps of calling states, which go to the state that each call
    /// starts in, with where their `exhausted` leads.
    caps: Vec<(String, u32, Option<String>)>,
    wrong: Vec<String>,
}

impl Copies {
    /// Keeps a state under its name, which no other state may have.
    fn keep(&mut self, name: String, copied: Copied) {
        if self.states.contains_key(&name) {
            self.wrong.push(format!("two states are named `{name}`"));
        }
        self.states.insert(name, copied);
    }
}

impl Description {
    /// Combines the machines into the one flat machine of the start machine.
    /// The errors say each thing that is wrong, with the names involved: a
    /// machine that is not there, a state that is not there, a call that
    /// calls itself again, an outcome of a called machine that its call
    /// does not route, and a state that does not do exactly one thing.
    pub fn flatten(&self) -> Result<Flat, Vec<String>> {
        self.build(&self.start, "", &mut Vec::new())
    }

    /// The flat machine of a machine, whose states are named under a
    /// prefix, and which the machines of `calling` call.
    fn build(
        &self,
        name: &str,
        prefix: &str,
        calling: &mut Vec<String>,
    ) -> Result<Flat, Vec<String>> {
        let mut copies = Copies::default();
        let start = self.copy(name, prefix, None, &[], calling, &mut copies);
        let Copies {
            states,
            caps,
            mut wrong,
        } = copies;
        if !wrong.is_empty() {
            return Err(wrong);
        }
        let start = start.unwrap_or_default();
        let resolve = |name: &str, wrong: &mut Vec<String>| -> Option<String> {
            let mut name = name.to_owned();
            for _ in 0..=states.len() {
                match states.get(&name) {
                    Some(Copied::Jump(to)) => name = to.clone(),
                    Some(Copied::Step(_)) => return Some(name),
                    None => {
                        wrong.push(format!("there is no state `{name}`"));
                        return None;
                    }
                }
            }
            wrong.push(format!(
                "the state `{name}` passes the run on in a circle, through calls and ends only"
            ));
            None
        };
        let mut flat = BTreeMap::new();
        for (name, copied) in &states {
            let Copied::Step(step) = copied else { continue };
            let on = step
                .on
                .iter()
                .filter_map(|(outcome, to)| Some((outcome.clone(), resolve(to, &mut wrong)?)));
            let step = Step {
                does: step.does.clone(),
                on: on.collect(),
                visits: step.visits,
                within: step.within.clone(),
            };
            flat.insert(name.clone(), step);
        }
        let start = resolve(&start, &mut wrong);
        for (called, cap, exhausted) in caps {
            let exhausted = exhausted.and_then(|to| resolve(&to, &mut wrong));
            let entry = resolve(&called, &mut wrong).and_then(|name| flat.get_mut(&name));
            let Some(step) = entry else { continue };
            // The cap of the call counts, with its route, unless the state
            // that the call starts in has a smaller one of its own.
            if step.visits.is_none_or(|visits| cap <= visits) {
                step.visits = Some(cap);
                if let Some(exhausted) = exhausted {
                    step.on.insert(EXHAUSTED.to_owned(), exhausted);
                }
            }
        }
        match (start, wrong.is_empty()) {
            (Some(start), true) => Ok(Flat {
                machine: name.to_owned(),
                start,
                states: flat,
            }),
            _ => Err(wrong),
        }
    }

    /// Copies the machine of this name under a prefix, and returns the name
    /// that its start state has there. `exits` are where its ends lead, for
    /// a called machine, by their outcome, and `within` the calls that copy
    /// it in.
    fn copy(
        &self,
        name: &str,
        prefix: &str,
        exits: Option<&BTreeMap<String, String>>,
        within: &[Call],
        calling: &mut Vec<String>,
        copies: &mut Copies,
    ) -> Option<String> {
        let Some(machine) = self.machines.get(name) else {
            copies.wrong.push(format!("there is no machine `{name}`"));
            return None;
        };
        if calling.iter().any(|called| called == name) {
            let path = calling.join("` calls `");
            copies
                .wrong
                .push(format!("`{path}` calls `{name}`, which calls itself again"));
            return None;
        }
        calling.push(name.to_owned());
        let place = Place {
            name,
            machine,
            prefix,
            within,
        };
        for (state, written) in &machine.states {
            let copied = self.copy_state(&place, state, written, exits, calling, copies);
            if let Some(copied) = copied {
                copies.keep(format!("{prefix}{state}"), copied);
            }
        }
        calling.pop();
        if !machine.states.contains_key(&machine.start) {
            let start = &machine.start;
            copies.wrong.push(format!(
                "the machine `{name}` starts in `{start}`, which it does not have"
            ));
        }
        Some(format!("{prefix}{}", machine.start))
    }

    /// Copies one state, and the work of its routes.
    fn copy_state(
        &self,
        place: &Place,
        state: &str,
        written: &State,
        exits: Option<&BTreeMap<String, String>>,
        calling: &mut Vec<String>,
        copies: &mut Copies,
    ) -> Option<Copied> {
        let Place {
            name,
            machine,
            prefix,
            within,
        } = place;
        let here = format!("{prefix}{state}");
        // Its own routes, then those of its machine that it does not have.
        let mut routes: BTreeMap<String, String> = BTreeMap::new();
        for (outcome, route) in written.on.iter().chain(&machine.on) {
            if routes.contains_key(outcome) {
                continue;
            }
            let shared = !written.on.contains_key(outcome);
            let to = place.route(&here, outcome, route, shared, copies)?;
            routes.insert(outcome.clone(), to);
        }
        let doing = [
            written.work.is_some(),
            written.wait.is_some(),
            written.call.is_some(),
            written.parallel.is_some(),
            written.end.is_some(),
        ];
        if doing.iter().filter(|does| **does).count() != 1 {
            copies.wrong.push(format!(
                "the state `{here}` of `{name}` must have one of `work`, `wait`, `call`, `parallel` and `end`"
            ));
            return None;
        }
        if written.visits == Some(0) {
            copies.wrong.push(format!(
                "the state `{here}` may be entered `0` times, which is never"
            ));
        }
        let step = |does| {
            Some(Copied::Step(Step {
                does,
                on: routes.clone(),
                visits: written.visits,
                within: within.to_vec(),
            }))
        };
        if let Some(work) = &written.work {
            return step(Does::Work(work.clone()));
        }
        if let Some(wait) = &written.wait {
            return step(Does::Wait(wait.clone()));
        }
        if let Some(outcome) = &written.end {
            let Some(exits) = exits else {
                let end = Step {
                    does: Does::End(outcome.clone()),
                    on: BTreeMap::new(),
                    visits: None,
                    within: within.to_vec(),
                };
                return Some(Copied::Step(end));
            };
            if let Some(to) = exits.get(outcome) {
                return Some(Copied::Jump(to.clone()));
            }
            // The prefix is the calling state, then the last part of this
            // machine's name.
            let place = prefix.trim_end_matches('/').rsplit_once('/');
            let caller = place.map_or("", |(caller, _)| caller);
            copies.wrong.push(format!(
                "the outcome `{outcome}` of `{name}` has no route from `{caller}`, which calls it"
            ));
            return None;
        }
        if let Some(parallel) = &written.parallel {
            let does = self.parallel(&here, parallel, &routes, calling, copies)?;
            return step(does);
        }
        let called = written.call.as_deref().unwrap_or_default();
        let names = self.named(&here, called, copies)?;
        // Each machine of a group goes on to the next one when it ends with
        // `ok`: they are copied from the last, whose `ok` is that of the
        // call, so that each knows where the next one starts.
        let Some(mut ok) = routes.get("ok").cloned() else {
            copies.wrong.push(format!(
                "the state `{here}` calls `{called}`, and has no route for `ok`"
            ));
            return None;
        };
        for called in names.iter().rev() {
            let mut exits = routes.clone();
            exits.insert("ok".to_owned(), ok);
            let mut inner = within.to_vec();
            inner.push(Call {
                state: here.clone(),
                machine: called.to_string(),
            });
            // A call that cannot be copied has said why.
            ok = self.copy(
                called,
                &under(&here, called),
                Some(&exits),
                &inner,
                calling,
                copies,
            )?;
        }
        if let Some(cap) = written.visits {
            let exhausted = routes.get(EXHAUSTED).cloned();
            copies.caps.push((here.clone(), cap, exhausted));
        }
        Some(Copied::Jump(ok))
    }

    /// The machines that a name stands for: itself, or those of a group, in
    /// the order of their names. `None` when the machine it names is not
    /// there, which is said.
    fn named<'a>(
        &'a self,
        here: &str,
        called: &str,
        copies: &mut Copies,
    ) -> Option<Vec<&'a String>> {
        if let Some(group) = called.strip_suffix("/*") {
            let group = format!("{group}/");
            let under = self.machines.keys().filter(|each| each.starts_with(&group));
            return Some(under.collect());
        }
        match self.machines.get_key_value(called) {
            Some((name, _)) => Some(vec![name]),
            None => {
                copies.wrong.push(format!(
                    "the state `{here}` calls `{called}`, which is not there"
                ));
                None
            }
        }
    }

    /// The branches of a parallel state: the flat machine of each machine it
    /// names, in their order. Each outcome that a branch can end with, and
    /// `ok`, must have a route.
    fn parallel(
        &self,
        here: &str,
        parallel: &[String],
        routes: &BTreeMap<String, String>,
        calling: &mut Vec<String>,
        copies: &mut Copies,
    ) -> Option<Does> {
        let mut names = Vec::new();
        for called in parallel {
            names.extend(self.named(here, called, copies)?);
        }
        let mut branches = Vec::new();
        let mut outcomes = vec!["ok".to_owned()];
        let mut built = true;
        for called in names {
            match self.build(called, &under(here, called), calling) {
                Ok(branch) => {
                    let ends = branch.states.values().filter_map(|step| match &step.does {
                        Does::End(outcome) => Some(outcome.clone()),
                        _ => None,
                    });
                    outcomes.extend(ends);
                    branches.push(branch);
                }
                Err(wrong) => {
                    copies.wrong.extend(wrong);
                    built = false;
                }
            }
        }
        outcomes.sort();
        outcomes.dedup();
        for outcome in outcomes
            .iter()
            .filter(|outcome| !routes.contains_key(*outcome))
        {
            copies.wrong.push(format!(
                "the state `{here}` runs a machine that can end with `{outcome}`, and has no route for it"
            ));
        }
        built.then_some(Does::Parallel(branches))
    }
}

/// The prefix of the states of a machine that a state calls or runs: the
/// state, then the last part of the machine's name.
pub(crate) fn under(here: &str, called: &str) -> String {
    let leaf = called.rsplit('/').next().unwrap_or(called);
    format!("{here}/{leaf}/")
}

/// The machine that a state is copied from, the prefix of its copies, and
/// the calls that copy it in.
struct Place<'a> {
    name: &'a str,
    machine: &'a Machine,
    prefix: &'a str,
    within: &'a [Call],
}

impl Place<'_> {
    /// The copied name of where a route leads: its state, or, for a route
    /// with work, a state of that work, which goes on to the route's state
    /// with `ok`, and elsewhere as the machine's shared routes say.
    fn route(
        &self,
        here: &str,
        outcome: &str,
        route: &Route,
        shared: bool,
        copies: &mut Copies,
    ) -> Option<String> {
        let Place {
            name,
            machine,
            prefix,
            ..
        } = self;
        if !machine.states.contains_key(&route.to) {
            let to = &route.to;
            copies.wrong.push(format!(
                "the outcome `{outcome}` of `{here}` leads to `{to}`, which `{name}` does not have"
            ));
            return None;
        }
        let to = format!("{prefix}{}", route.to);
        let Some(work) = &route.work else {
            return Some(to);
        };
        if shared {
            copies.wrong.push(format!(
                "the shared route of `{outcome}` in `{name}` has work, which only the route of a state may have"
            ));
            return None;
        }
        let hidden = format!("{here}/{outcome}");
        copies.keep(hidden.clone(), Copied::Step(self.work(to, work)));
        Some(hidden)
    }

    /// The state of the work of a route: `ok` goes to the route's state, and
    /// the rest as the machine's shared routes say.
    fn work(&self, to: String, work: &Value) -> Step {
        let shared = self.machine.on.iter();
        let mut on: BTreeMap<String, String> = shared
            .map(|(outcome, route)| (outcome.clone(), format!("{}{}", self.prefix, route.to)))
            .collect();
        on.insert("ok".to_owned(), to);
        Step {
            does: Does::Work(work.clone()),
            on,
            visits: None,
            within: self.within.to_vec(),
        }
    }
}
