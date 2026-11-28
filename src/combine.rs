//! Combining: from the machines of a description, the one flat machine that
//! its start machine is once every call is copied in where it is made, and
//! the flat machine of each branch of a parallel state.
//!
//! It goes in two passes. The first copies each state under the name of its
//! place, and makes each state that only passes the run on, a call without
//! a cap or the end of a called machine, a jump to where the run goes, and
//! each state keeps the calls that copied it in. The second follows the
//! jumps, so that only work, waits, parallel states, capped calls, open
//! states and ends are left.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::values::Filling;
use crate::{Call, Description, Does, EXHAUSTED, Flat, Machine, Route, State, Step, Wait, routed};

/// A state of the first pass.
enum Copied {
    Step(Step),
    /// A state that passes the run on to another one at once.
    Jump(String),
}

/// What the copies of a machine are under: the calls that copy it in, and
/// the values that its states are given.
struct Under {
    within: Vec<Call>,
    values: BTreeMap<String, String>,
}

/// What the first pass makes.
#[derive(Default)]
struct Copies {
    states: BTreeMap<String, Copied>,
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
    /// does not route, a new name for an outcome that the machine does not
    /// end with, or that the state does not route, items on a state that
    /// runs no machine, and a state that does more than one thing. A state
    /// that does nothing stays open, and a value that nothing gives stays
    /// as it is written.
    pub fn flatten(&self) -> Result<Flat, Vec<String>> {
        self.build(&self.start, "", &self.values.0, &mut Vec::new())
    }

    /// The flat machine of a machine, whose states are named under a
    /// prefix and given these values, and which the machines of `calling`
    /// call.
    fn build(
        &self,
        name: &str,
        prefix: &str,
        values: &BTreeMap<String, String>,
        calling: &mut Vec<String>,
    ) -> Result<Flat, Vec<String>> {
        let mut copies = Copies::default();
        let under = Under {
            within: Vec::new(),
            values: values.clone(),
        };
        let start = self.copy(name, prefix, None, &under, calling, &mut copies);
        let Copies { states, mut wrong } = copies;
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
                missing: step.missing.clone(),
            };
            flat.insert(name.clone(), step);
        }
        let start = resolve(&start, &mut wrong);
        match (start, wrong.is_empty()) {
            (Some(start), true) => Ok(Flat {
                machine: name.to_owned(),
                item: None,
                start,
                states: flat,
            }),
            _ => Err(wrong),
        }
    }

    /// Copies the machine of this name under a prefix, and returns the name
    /// that its start state has there. `exits` are where its ends lead, for
    /// a called machine, by their outcome.
    fn copy(
        &self,
        name: &str,
        prefix: &str,
        exits: Option<&BTreeMap<String, String>>,
        under: &Under,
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
            under,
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
            under,
        } = place;
        let here = format!("{prefix}{state}");
        // The values that it is given, and its own over them.
        let mut values = under.values.clone();
        values.extend(written.values.0.clone());
        let mut filling = Filling::new(values);
        let given = Filling::new(filling.values.clone());
        // Its own routes, then those of its machine that it does not have.
        let mut routes: BTreeMap<String, String> = BTreeMap::new();
        for (outcome, route) in written.on.iter().chain(&machine.on) {
            if routes.contains_key(outcome) {
                continue;
            }
            let shared = !written.on.contains_key(outcome);
            let to = place.route(&here, outcome, route, shared, &given, copies)?;
            routes.insert(outcome.clone(), to);
        }
        let work = written.work.as_ref().map(|work| filling.fill(work));
        let wait = written.wait.as_ref().map(|wait| Wait {
            about: wait.about.as_ref().map(|about| filling.fill(about)),
            limit: wait.limit,
        });

        let doing = [
            written.work.is_some(),
            written.wait.is_some(),
            written.call.is_some(),
            written.parallel.is_some(),
            written.end.is_some(),
        ];
        let does = doing.iter().filter(|does| **does).count();
        if does > 1 {
            copies.wrong.push(format!(
                "the state `{here}` of `{name}` has more than one of `work`, `wait`, `call`, `parallel` and `end`"
            ));
            return None;
        }
        let runs = written.call.iter().chain(&written.parallel).flatten();
        let runs: Vec<&String> = runs.collect();
        for machine in written
            .rename
            .keys()
            .filter(|machine| !runs.contains(machine))
        {
            copies.wrong.push(format!(
                "the state `{here}` renames outcomes of `{machine}`, which it does not run"
            ));
        }
        let runs_machines = written.call.is_some() || written.parallel.is_some();
        if written.each.is_some() && does == 1 && !runs_machines {
            copies
                .wrong
                .push(format!("the state `{here}` has items, and runs no machine"));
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
                within: under.within.clone(),
                missing: filling.missing.clone(),
            }))
        };
        if does == 0 {
            return step(Does::Open {});
        }
        if let Some(work) = work {
            return step(Does::Work(work));
        }
        if let Some(wait) = wait {
            return step(Does::Wait(wait));
        }
        if let Some(outcome) = &written.end {
            let Some(exits) = exits else {
                let end = Step {
                    does: Does::End(outcome.clone()),
                    on: BTreeMap::new(),
                    visits: None,
                    within: under.within.clone(),
                    missing: BTreeSet::new(),
                };
                return Some(Copied::Step(end));
            };
            if let Some(to) = routed(exits, outcome) {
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
        if written.parallel.is_some() {
            let values = &filling.values;
            let does = self.parallel(&here, written, values, &routes, calling, copies)?;
            return step(does);
        }
        let called = written.call.as_deref().unwrap_or_default();
        let items = items(written, &filling.values).into_iter();
        let runs = items.flat_map(|(item, values)| {
            let each = called.iter();
            each.map(move |machine| (machine, item.clone(), values.clone()))
        });
        let runs: Vec<_> = runs.collect();
        // Each machine goes on to the next one when it ends with `ok`: they
        // are copied from the last, whose `ok` is that of the call, so that
        // each knows where the next one starts.
        let Some(mut ok) = routed(&routes, "ok").cloned() else {
            copies.wrong.push(format!(
                "the state `{here}` has a call, and no route for `ok`"
            ));
            return None;
        };
        for (machine, item, values) in runs.iter().rev() {
            let machine: &String = machine;
            let mut exits = routes.clone();
            exits.insert("ok".to_owned(), ok);
            let rename = written.rename.get(machine);
            self.fits(&here, machine, rename, &exits, copies)?;
            // A renamed outcome takes the route of its new name.
            let before = exits.clone();
            for (outcome, renamed) in rename.into_iter().flatten() {
                let to = routed(&before, renamed).expect("a new name that the state routes");
                exits.insert(outcome.clone(), to.clone());
            }
            let mut within = under.within.clone();
            within.push(Call {
                state: here.clone(),
                machine: machine.clone(),
                item: item.clone(),
            });
            let inner = Under {
                within,
                values: values.clone(),
            };
            // A call that cannot be copied has said why.
            ok = self.copy(
                machine,
                &placed(&here, machine, item.as_deref()),
                Some(&exits),
                &inner,
                calling,
                copies,
            )?;
        }
        match written.visits {
            // A call with a cap stays a state of its own, which counts the
            // entries of the call and goes on at once to where it starts.
            Some(cap) if !runs.is_empty() => {
                let mut on = BTreeMap::from([("ok".to_owned(), ok)]);
                if let Some(exhausted) = routed(&routes, EXHAUSTED) {
                    on.insert(EXHAUSTED.to_owned(), exhausted.clone());
                }
                Some(Copied::Step(Step {
                    does: Does::Call {},
                    on,
                    visits: Some(cap),
                    within: under.within.clone(),
                    missing: BTreeSet::new(),
                }))
            }
            _ => Some(Copied::Jump(ok)),
        }
    }

    /// Whether a state can call a machine, or run it side by side: the
    /// machine is there, and each outcome that it renames is one that it
    /// ends with, renamed to one that the state routes. What does not fit
    /// is said.
    fn fits(
        &self,
        here: &str,
        name: &str,
        rename: Option<&BTreeMap<String, String>>,
        routes: &BTreeMap<String, String>,
        copies: &mut Copies,
    ) -> Option<()> {
        let Some(machine) = self.machines.get(name) else {
            copies.wrong.push(format!(
                "the state `{here}` calls `{name}`, which is not there"
            ));
            return None;
        };
        let mut fits = true;
        for (outcome, renamed) in rename.into_iter().flatten() {
            let ends = machine
                .states
                .values()
                .any(|state| state.end.as_ref() == Some(outcome));
            if !ends {
                copies.wrong.push(format!(
                    "the state `{here}` renames `{outcome}`, which `{name}` does not end with"
                ));
                fits = false;
            } else if routed(routes, renamed).is_none() {
                copies.wrong.push(format!(
                    "the state `{here}` renames `{outcome}` of `{name}` to `{renamed}`, which it does not route"
                ));
                fits = false;
            }
        }
        fits.then_some(())
    }

    /// The branches of a parallel state: the flat machine of each machine it
    /// names, in their order, for each of its items, with its outcomes
    /// renamed and its values. Each outcome that a branch can end with, and
    /// `ok`, must have a route.
    fn parallel(
        &self,
        here: &str,
        written: &State,
        values: &BTreeMap<String, String>,
        routes: &BTreeMap<String, String>,
        calling: &mut Vec<String>,
        copies: &mut Copies,
    ) -> Option<Does> {
        let mut branches = Vec::new();
        let mut outcomes = vec!["ok".to_owned()];
        let mut built = true;
        let parallel = written.parallel.as_deref().unwrap_or_default();
        let items = items(written, values).into_iter();
        let runs = items.flat_map(|(item, values)| {
            let each = parallel.iter();
            each.map(move |machine| (machine, item.clone(), values.clone()))
        });
        for (machine, item, values) in runs {
            let rename = written.rename.get(machine);
            if self.fits(here, machine, rename, routes, copies).is_none() {
                built = false;
                continue;
            }
            let prefix = placed(here, machine, item.as_deref());
            match self.build(machine, &prefix, &values, calling) {
                Ok(mut branch) => {
                    branch.item = item;
                    for step in branch.states.values_mut() {
                        if let Does::End(outcome) = &mut step.does {
                            if let Some(renamed) = rename.and_then(|rename| rename.get(outcome)) {
                                *outcome = renamed.clone();
                            }
                            outcomes.push(outcome.clone());
                        }
                    }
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
            .filter(|outcome| routed(routes, outcome).is_none())
        {
            copies.wrong.push(format!(
                "the state `{here}` runs a machine that can end with `{outcome}`, and has no route for it"
            ));
        }
        built.then_some(Does::Parallel(branches))
    }
}

/// The runs of the machines of a state: once with its values, or once for
/// each of its items, in the order of their names, with the item's values
/// over them.
fn items(
    written: &State,
    values: &BTreeMap<String, String>,
) -> Vec<(Option<String>, BTreeMap<String, String>)> {
    let Some(each) = &written.each else {
        return vec![(None, values.clone())];
    };
    let each = each.iter().map(|(item, own)| {
        let mut values = values.clone();
        values.extend(own.0.clone());
        (Some(item.clone()), values)
    });
    each.collect()
}

/// The prefix of the states of a machine that a state calls or runs: the
/// state, the last part of the machine's name, then the item it runs for.
pub(crate) fn placed(here: &str, called: &str, item: Option<&str>) -> String {
    let leaf = called.rsplit('/').next().unwrap_or(called);
    match item {
        Some(item) => format!("{here}/{leaf}/{item}/"),
        None => format!("{here}/{leaf}/"),
    }
}

/// The machine that a state is copied from, the prefix of its copies, and
/// what they are under.
struct Place<'a> {
    name: &'a str,
    machine: &'a Machine,
    prefix: &'a str,
    under: &'a Under,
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
        given: &Filling,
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
        let mut filling = Filling::new(given.values.clone());
        let work = filling.fill(work);
        let step = self.work(to, work, filling.missing);
        copies.keep(hidden.clone(), Copied::Step(step));
        Some(hidden)
    }

    /// The state of the work of a route: `ok` goes to the route's state, and
    /// the rest as the machine's shared routes say.
    fn work(&self, to: String, work: Value, missing: BTreeSet<String>) -> Step {
        let shared = self.machine.on.iter();
        let mut on: BTreeMap<String, String> = shared
            .map(|(outcome, route)| (outcome.clone(), format!("{}{}", self.prefix, route.to)))
            .collect();
        on.insert("ok".to_owned(), to);
        Step {
            does: Does::Work(work),
            on,
            visits: None,
            within: self.under.within.clone(),
            missing,
        }
    }
}
