#![doc = include_str!("../README.md")]

mod check;
mod combine;
mod explore;
mod graph;
mod parse;
mod run;
pub mod syntax;
mod values;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::time::Duration;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

pub use crate::explore::{Ending, Exploration};
pub use crate::parse::{Error as ParseError, parse};
pub use crate::run::{Ran, Stopped, answer, shell};

/// What a description holds: machines under their names, and the one to
/// start.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Description {
    /// The name of the machine to start.
    pub start: String,
    pub machines: BTreeMap<String, Machine>,
    /// The values that every state is given, unless a state that runs it
    /// gives another.
    #[serde(default)]
    pub values: Values,
}

/// Values under their names, which `{{NAME}}` stands for in the text of
/// work, and of what a wait is about. A value is written as text, a number
/// or a boolean, and stands as it is written. A name that no value gives
/// stays as it is written, and keeps its state from running.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Values(pub BTreeMap<String, String>);

impl<'de> Deserialize<'de> for Values {
    fn deserialize<D: Deserializer<'de>>(data: D) -> Result<Values, D::Error> {
        let written = BTreeMap::<String, Value>::deserialize(data)?;
        let each = written.into_iter().map(|(name, value)| match value {
            Value::String(text) => Ok((name, text)),
            Value::Number(_) | Value::Bool(_) => Ok((name, value.to_string())),
            _ => Err(D::Error::custom(format!(
                "the value `{name}` is not text, a number or a boolean"
            ))),
        });
        each.collect::<Result<_, _>>().map(Values)
    }
}

/// One machine: its states, the one it starts in, and the routes that its
/// states share.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Machine {
    pub start: String,
    pub states: BTreeMap<String, State>,
    /// Where an outcome leads from every state of this machine that does
    /// not route it itself. They reach no state of a machine it calls.
    #[serde(default)]
    pub on: BTreeMap<String, Route>,
}

/// One state, as it is written. It does one thing:
///
/// - `work`, given as data that the library does not read, which ends with
///   an outcome;
/// - a `wait` for an outcome that comes from outside;
/// - a `call` of machines, one after the other, whose end is its outcome;
/// - machines run side by side, `parallel`, joined once they have all
///   ended;
/// - the `end` of its machine, with the outcome the machine ends with.
///
/// Or it does nothing yet: it is open, for another description to fill,
/// with any of these. Its routes say which outcomes it takes.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    pub work: Option<Value>,
    pub wait: Option<Wait>,
    /// Machines that run one after the other, in their order, until one
    /// ends with another outcome than `ok`. None ends with `ok` at once.
    pub call: Option<Vec<String>>,
    /// Machines that run side by side. The state ends once they all have:
    /// with `ok` when they all ended with `ok`, and otherwise with the
    /// first other outcome, in their order.
    pub parallel: Option<Vec<String>>,
    pub end: Option<String>,
    /// New names for outcomes of the machines that the state calls or runs
    /// side by side, by machine: the state routes the new name of each in
    /// place of its own.
    #[serde(default)]
    pub rename: BTreeMap<String, BTreeMap<String, String>>,
    /// Values for what the state does, its routes' work and the machines
    /// it runs, over those that it is given.
    #[serde(default)]
    pub values: Values,
    /// Items, each with values over those of the state: the state runs its
    /// machines once for each, in the order of their names, one after the
    /// other for a call and side by side for machines in parallel. None
    /// runs nothing, and passes with `ok`.
    pub each: Option<BTreeMap<String, Values>>,
    /// Where each outcome leads.
    #[serde(default)]
    pub on: BTreeMap<String, Route>,
    /// How many times one run of its machine may enter the state. Once it
    /// has, entering it again ends it with the outcome `exhausted` instead.
    pub visits: Option<u32>,
}

/// A wait for an outcome that comes from outside: what it waits for, as
/// data that the library does not read, and how long it waits at most,
/// after which it ends with `timeout`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Wait {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub about: Option<Value>,
    #[serde(
        default,
        with = "humantime_serde",
        skip_serializing_if = "Option::is_none"
    )]
    pub limit: Option<Duration>,
}

/// Where an outcome leads: a state of the same machine, with work to do on
/// the way. That work moves on to the state when it ends with `ok`, and its
/// other outcomes go where the machine's shared routes take them.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(from = "Written")]
pub struct Route {
    pub to: String,
    pub work: Option<Value>,
}

/// A route as it is written: the name of a state alone, or a table.
#[derive(Deserialize)]
#[serde(untagged)]
enum Written {
    To(String),
    Full(Full),
}

/// A route written as a table.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Full {
    to: String,
    work: Option<Value>,
}

impl From<Written> for Route {
    fn from(written: Written) -> Route {
        match written {
            Written::To(to) => Route { to, work: None },
            Written::Full(Full { to, work }) => Route { to, work },
        }
    }
}

/// The outcome that a state takes when it is entered once more than it may.
pub const EXHAUSTED: &str = "exhausted";
/// The outcome of a wait that has waited as long as it may.
pub const TIMEOUT: &str = "timeout";
/// The outcome whose route a state takes for any outcome that it does not
/// route: an answer, or a label, that is none of those it expects.
pub const OTHER: &str = "other";

/// Some data as text: a string as it is, anything else as JSON.
pub(crate) fn text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        value => value.to_string(),
    }
}

/// Where an outcome leads among the routes of a state: its own route, or
/// else the route for `other`.
pub(crate) fn routed<'a>(on: &'a BTreeMap<String, String>, outcome: &str) -> Option<&'a String> {
    on.get(outcome).or_else(|| on.get(OTHER))
}

/// A machine with its calls copied in where they are made, the work of its
/// routes made into states of their own, and its shared routes given to each
/// state. It is what is checked, explored, drawn and run.
///
/// A state of a called machine, or of a machine that runs in parallel, is
/// named by its place: the state that calls it, the last part of the
/// machine's name, the item it runs for if there is one, then its own name,
/// as in `verify/lint/run`. The work of a route is a state named after the
/// state it leaves and the outcome, as in `build/ok`. Names are so unique
/// across branches too. Its work and waits have their values filled in.
///
/// It is written and read as data, so that a run can be kept and go on
/// later, with the machine it started with.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Flat {
    /// The name of the machine that it is made from.
    machine: String,
    /// The item that it runs for, as a branch of a state with items.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    item: Option<String>,
    start: String,
    states: BTreeMap<String, Step>,
}

/// A state of a flat machine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Step {
    #[serde(flatten)]
    pub does: Does,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub on: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visits: Option<u32>,
    /// The calls that copied the state in, the outermost first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub within: Vec<Call>,
    /// The names that the text of its work, or of what it waits for, uses
    /// and that no value gives, which stay as they are written: no run can
    /// do it.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub missing: BTreeSet<String>,
}

/// A call that copied a machine in: the state that makes it, by its name in
/// the flat machine, the machine that it copied, and the item that it runs
/// it for, if the state has items.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Call {
    pub state: String,
    pub machine: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
}

/// What a state of a flat machine does.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Does {
    Work(Value),
    Wait(Wait),
    /// The flat machines that run side by side, in their order.
    Parallel(Vec<Flat>),
    /// The end of the machine, with its outcome.
    End(String),
    /// Nothing yet: the state is open. It may end with any outcome that it
    /// routes, but no run can do it.
    Open {},
    /// A call with a cap, which counts the entries of the call: a run that
    /// enters it goes on at once with `ok`, to where the call starts, and
    /// never stays in it.
    Call {},
}

/// Where a run is: in a state, how many times it entered each state of its
/// machine, and, in a parallel state, where each of its branches is. It is
/// written and read as data, so that a run can go on later from it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Position {
    pub state: String,
    pub visits: BTreeMap<String, u32>,
    pub branches: Vec<Position>,
}

/// What there is to do at a position.
#[derive(Debug, Clone, PartialEq)]
pub enum At<'a> {
    /// What the run waits for: the work or the wait of each state it is in,
    /// one for each branch that has not ended. Each ends with an outcome,
    /// in any order.
    Pending(Vec<Task<'a>>),
    /// The machine has ended with this outcome.
    End(&'a str),
}

/// The work or the wait of one state that a run is in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Task<'a> {
    pub state: &'a str,
    pub does: &'a Does,
}

/// An outcome that leads nowhere from the state that ended with it, or the
/// outcome of a state that the run is not in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub state: String,
    pub outcome: String,
}

impl fmt::Display for Refused {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        let Refused { state, outcome } = self;
        write!(
            formatter,
            "the run cannot take the outcome `{outcome}` of the state `{state}`"
        )
    }
}

impl std::error::Error for Refused {}

impl Flat {
    /// The state that the machine starts in.
    pub fn start_state(&self) -> &str {
        &self.start
    }

    /// Its states, by their names.
    pub fn states(&self) -> &BTreeMap<String, Step> {
        &self.states
    }

    /// Where a run starts: the start state, entered once.
    pub fn start(&self) -> Result<Position, Refused> {
        self.enter(&self.start, BTreeMap::new())
    }

    /// What there is to do at a position.
    pub fn at<'a>(&'a self, position: &Position) -> At<'a> {
        match &self.states[&position.state].does {
            Does::End(outcome) => At::End(outcome),
            _ => At::Pending(self.tasks(position)),
        }
    }

    /// The tasks of a position.
    fn tasks<'a>(&'a self, position: &Position) -> Vec<Task<'a>> {
        let (state, step) = self
            .states
            .get_key_value(&position.state)
            .expect("a state of the machine");
        match &step.does {
            Does::End(_) => Vec::new(),
            Does::Parallel(branches) => {
                let each = branches.iter().zip(&position.branches);
                each.flat_map(|(branch, position)| branch.tasks(position))
                    .collect()
            }
            does => vec![Task { state, does }],
        }
    }

    /// Where the run goes once the work or the wait of a state that the run
    /// is in has ended with this outcome. It changes nothing: the position
    /// it gives is a new one.
    pub fn next(
        &self,
        position: &Position,
        state: &str,
        outcome: &str,
    ) -> Result<Position, Refused> {
        let refused = || Refused {
            state: state.to_owned(),
            outcome: outcome.to_owned(),
        };
        self.advance(position, state, outcome)?.ok_or_else(refused)
    }

    /// The position once a state of this position, or of one of its
    /// branches, has ended with an outcome. `None` when the run is not in
    /// that state.
    fn advance(
        &self,
        position: &Position,
        state: &str,
        outcome: &str,
    ) -> Result<Option<Position>, Refused> {
        match &self.states[&position.state].does {
            Does::End(_) => Ok(None),
            Does::Parallel(branches) => {
                for (index, branch) in branches.iter().enumerate() {
                    let moved = branch.advance(&position.branches[index], state, outcome)?;
                    let Some(moved) = moved else { continue };
                    let mut position = position.clone();
                    position.branches[index] = moved;
                    return match self.joined(&position) {
                        Some(outcome) => self.follow(&position, &outcome).map(Some),
                        None => Ok(Some(position)),
                    };
                }
                Ok(None)
            }
            _ if position.state == state => self.follow(position, outcome).map(Some),
            _ => Ok(None),
        }
    }

    /// The outcome of a parallel state whose branches have all ended: `ok`
    /// when they all ended with it, and the first other one otherwise.
    fn joined(&self, position: &Position) -> Option<String> {
        let Does::Parallel(branches) = &self.states[&position.state].does else {
            return None;
        };
        let mut outcomes = Vec::new();
        for (branch, position) in branches.iter().zip(&position.branches) {
            match branch.at(position) {
                At::End(outcome) => outcomes.push(outcome),
                At::Pending(_) => return None,
            }
        }
        let other = outcomes.into_iter().find(|outcome| *outcome != "ok");
        Some(other.unwrap_or("ok").to_owned())
    }

    /// The position once the state of a position has ended with an outcome:
    /// where its route leads, entered.
    pub(crate) fn follow(&self, position: &Position, outcome: &str) -> Result<Position, Refused> {
        let to = self.route(&position.state, outcome)?;
        self.enter(to, position.visits.clone())
    }

    /// Where an outcome leads from a state.
    fn route(&self, state: &str, outcome: &str) -> Result<&str, Refused> {
        let refused = || Refused {
            state: state.to_owned(),
            outcome: outcome.to_owned(),
        };
        let on = &self.states[state].on;
        routed(on, outcome).map(String::as_str).ok_or_else(refused)
    }

    /// Enters a state: once more, or, past its cap, not at all, by taking
    /// its `exhausted` route instead. A call goes on at once with `ok`. A
    /// parallel state starts its branches, each counting its own visits,
    /// and ends at once if they all have.
    fn enter(&self, state: &str, mut visits: BTreeMap<String, u32>) -> Result<Position, Refused> {
        let mut state = state.to_owned();
        // A cap that leads to itself would go round for ever: each state is
        // passed by at most once here.
        for _ in 0..=self.states.len() {
            let step = &self.states[&state];
            let ends = matches!(step.does, Does::End(_));
            let entered = visits.get(&state).copied().unwrap_or(0);
            if ends || step.visits.is_none_or(|cap| entered < cap) {
                if !ends {
                    visits.insert(state.clone(), entered + 1);
                }
                if matches!(step.does, Does::Call {}) {
                    state = self.route(&state, "ok")?.to_owned();
                    continue;
                }
                let branches = match &step.does {
                    Does::Parallel(branches) => {
                        branches.iter().map(Flat::start).collect::<Result<_, _>>()?
                    }
                    _ => Vec::new(),
                };
                let position = Position {
                    state,
                    visits,
                    branches,
                };
                return match self.joined(&position) {
                    Some(outcome) => self.follow(&position, &outcome),
                    None => Ok(position),
                };
            }
            state = self.route(&state, EXHAUSTED)?.to_owned();
        }
        Err(Refused {
            state,
            outcome: EXHAUSTED.to_owned(),
        })
    }
}
