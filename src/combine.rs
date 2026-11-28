//! Combining: from the machines of a description, the one flat machine that
//! its start machine is once every call is copied in where it is made.
//!
//! It goes in two passes. The first copies each state under the name of its
//! place, and makes each state that only passes the run on, a call or the
//! end of a called machine, a jump to where the run goes. The second follows
//! the jumps, so that only work and ends are left.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::{Description, EXHAUSTED, Flat, Machine, Route, State, Step};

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

impl Description {
    /// Combines the machines into the one flat machine of the start machine.
    /// The errors say each thing that is wrong, with the names involved: a
    /// machine that is not there, a state that is not there, a call that
    /// calls itself again, an outcome of a called machine that its call
    /// does not route, and a state that does not do exactly one thing.
    pub fn flatten(&self) -> Result<Flat, Vec<String>> {
        let mut copies = Copies::default();
        let mut calling = Vec::new();
        let start = self.copy(&self.start, "", None, &mut calling, &mut copies);
        let Copies {
            states,
            caps,
            mut wrong,
        } = copies;
        let start = start.unwrap_or_default();
        if !wrong.is_empty() {
            return Err(wrong);
        }
        let mut flat = BTreeMap::new();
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
        for (name, copied) in &states {
            let Copied::Step(step) = copied else { continue };
            let step = match step {
                Step::Work { work, on, visits } => {
                    let on = on.iter().filter_map(|(outcome, to)| {
                        Some((outcome.clone(), resolve(to, &mut wrong)?))
                    });
                    Step::Work {
                        work: work.clone(),
                        on: on.collect(),
                        visits: *visits,
                    }
                }
                Step::End { end } => Step::End { end: end.clone() },
            };
            flat.insert(name.clone(), step);
        }
        let start = resolve(&start, &mut wrong);
        for (called, cap, exhausted) in caps {
            let exhausted = exhausted.and_then(|to| resolve(&to, &mut wrong));
            let entry = resolve(&called, &mut wrong).and_then(|name| flat.get_mut(&name));
            let Some(Step::Work { visits, on, .. }) = entry else {
                continue;
            };
            // The cap of the call counts, with its route, unless the state
            // that the call starts in has a smaller one of its own.
            if visits.is_none_or(|visits| cap <= visits) {
                *visits = Some(cap);
                if let Some(exhausted) = exhausted {
                    on.insert(EXHAUSTED.to_owned(), exhausted);
                }
            }
        }
        match (start, wrong.is_empty()) {
            (Some(start), true) => Ok(Flat {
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
        for (state, written) in &machine.states {
            let here = format!("{prefix}{state}");
            let copied = self.copy_state(
                name, machine, prefix, state, written, exits, calling, copies,
            );
            if let Some(copied) = copied {
                copies.states.insert(here, copied);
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
    #[allow(clippy::too_many_arguments)]
    fn copy_state(
        &self,
        name: &str,
        machine: &Machine,
        prefix: &str,
        state: &str,
        written: &State,
        exits: Option<&BTreeMap<String, String>>,
        calling: &mut Vec<String>,
        copies: &mut Copies,
    ) -> Option<Copied> {
        let here = format!("{prefix}{state}");
        // Its own routes, then those of its machine that it does not have.
        let mut routes: BTreeMap<String, String> = BTreeMap::new();
        for (outcome, route) in written.on.iter().chain(&machine.on) {
            if routes.contains_key(outcome) {
                continue;
            }
            let shared = !written.on.contains_key(outcome);
            let to = self.route(name, machine, prefix, &here, outcome, route, shared, copies)?;
            routes.insert(outcome.clone(), to);
        }
        let doing = [
            written.work.is_some(),
            written.call.is_some(),
            written.end.is_some(),
        ];
        if doing.iter().filter(|does| **does).count() != 1 {
            let wrong =
                format!("the state `{here}` of `{name}` must have one of `work`, `call` and `end`");
            copies.wrong.push(wrong);
            return None;
        }
        if written.visits == Some(0) {
            copies.wrong.push(format!(
                "the state `{here}` may be entered `0` times, which is never"
            ));
        }
        if let Some(work) = &written.work {
            let step = Step::Work {
                work: work.clone(),
                on: routes,
                visits: written.visits,
            };
            return Some(Copied::Step(step));
        }
        if let Some(outcome) = &written.end {
            return match exits {
                None => Some(Copied::Step(Step::End {
                    end: outcome.clone(),
                })),
                Some(exits) => match exits.get(outcome) {
                    Some(to) => Some(Copied::Jump(to.clone())),
                    None => {
                        // The prefix is the calling state, then the
                        // last part of this machine's name.
                        let place = prefix.trim_end_matches('/').rsplit_once('/');
                        let caller = place.map_or("", |(caller, _)| caller);
                        let wrong = format!(
                            "the outcome `{outcome}` of `{name}` has no route from `{caller}`, which calls it"
                        );
                        copies.wrong.push(wrong);
                        None
                    }
                },
            };
        }
        let called = written.call.as_deref().unwrap_or_default();
        let group = called.strip_suffix("/*").map(|group| format!("{group}/"));
        let names: Vec<&String> = match &group {
            Some(group) => self
                .machines
                .keys()
                .filter(|each| each.starts_with(group.as_str()))
                .collect(),
            None => self
                .machines
                .keys()
                .filter(|each| *each == called)
                .collect(),
        };
        if names.is_empty() && group.is_none() {
            copies.wrong.push(format!(
                "the state `{here}` calls `{called}`, which is not there"
            ));
            return None;
        }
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
            let leaf = called.rsplit('/').next().unwrap_or(called);
            let mut exits = routes.clone();
            exits.insert("ok".to_owned(), ok);
            // A call that cannot be copied has said why.
            ok = self.copy(
                called,
                &format!("{here}/{leaf}/"),
                Some(&exits),
                calling,
                copies,
            )?;
        }
        if let Some(cap) = written.visits {
            copies
                .caps
                .push((here.clone(), cap, routes.get(EXHAUSTED).cloned()));
        }
        Some(Copied::Jump(ok))
    }

    /// The copied name of where a route leads: its state, or, for a route
    /// with work, a state of that work, which goes on to the route's state
    /// with `ok`, and elsewhere as the machine's shared routes say.
    #[allow(clippy::too_many_arguments)]
    fn route(
        &self,
        name: &str,
        machine: &Machine,
        prefix: &str,
        here: &str,
        outcome: &str,
        route: &Route,
        shared: bool,
        copies: &mut Copies,
    ) -> Option<String> {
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
            let wrong = format!(
                "the shared route of `{outcome}` in `{name}` has work, which only the route of a state may have"
            );
            copies.wrong.push(wrong);
            return None;
        }
        let on = route_work_routes(machine, prefix, to, work);
        let hidden = format!("{here}/{outcome}");
        copies.states.insert(hidden.clone(), Copied::Step(on));
        Some(hidden)
    }
}

/// The state of the work of a route: `ok` goes to the route's state, and the
/// rest as the machine's shared routes say.
fn route_work_routes(machine: &Machine, prefix: &str, to: String, work: &Value) -> Step {
    let mut on: BTreeMap<String, String> = machine
        .on
        .iter()
        .map(|(outcome, route)| (outcome.clone(), format!("{prefix}{}", route.to)))
        .collect();
    on.insert("ok".to_owned(), to);
    Step::Work {
        work: work.clone(),
        on,
        visits: None,
    }
}
