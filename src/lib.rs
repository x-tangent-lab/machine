#![doc = include_str!("../README.md")]

mod check;
mod combine;
mod explore;
mod run;

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use crate::explore::{Ending, Exploration};
pub use crate::run::shell;

/// What a description holds: machines under their names, and the one to
/// start. A name can have slashes, as in `checks/lint`: a call of
/// `checks/*` takes every machine whose name starts with `checks/`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Description {
    /// The name of the machine to start.
    pub start: String,
    pub machines: BTreeMap<String, Machine>,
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

/// One state. It does one of three things: work, given as data that the
/// library does not read, which ends with an outcome; a call of another
/// machine, whose end is its outcome; or the end of its machine, with the
/// outcome that the machine ends with.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    pub work: Option<Value>,
    /// The name of a machine, or a group of them, as `checks/*`: each in
    /// the order of their names, until one ends with another outcome than
    /// `ok`. A group of none ends with `ok` at once.
    pub call: Option<String>,
    pub end: Option<String>,
    /// Where each outcome leads.
    #[serde(default)]
    pub on: BTreeMap<String, Route>,
    /// How many times one run may enter the state. Once it has, entering it
    /// again ends it with the outcome `exhausted` instead.
    pub visits: Option<u32>,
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

/// A machine with its calls copied in where they are made, the work of its
/// routes made into states of their own, and its shared routes given to each
/// state. It is what is checked, explored and run.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Flat {
    start: String,
    states: BTreeMap<String, Step>,
}

/// A state of a flat machine. A state of a called machine is named by its
/// place: the calling state, the last part of the machine's name, then its
/// own name, as in `verify/lint/run`. The work of a route is a state named
/// after the state it leaves and the outcome, as in `build/ok`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Step {
    Work {
        work: Value,
        on: BTreeMap<String, String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        visits: Option<u32>,
    },
    /// The end of the machine, with its outcome.
    End { end: String },
}

/// Where a run is: in a state, and how many times it entered each one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Position {
    pub state: String,
    pub visits: BTreeMap<String, u32>,
}

/// What there is to do at a position.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum At<'a> {
    /// The work of this state, which ends with an outcome.
    Work { state: &'a str, work: &'a Value },
    /// The machine has ended with this outcome.
    End(&'a str),
}

/// An outcome that leads nowhere from the state that ended with it.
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
            "the state `{state}` has no route for the outcome `{outcome}`"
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
        let position = Position {
            state: self.start.clone(),
            visits: BTreeMap::new(),
        };
        self.enter(position)
    }

    /// What there is to do at a position.
    pub fn at<'a>(&'a self, position: &Position) -> At<'a> {
        let (name, step) = self
            .states
            .get_key_value(&position.state)
            .expect("a state of the machine");
        match step {
            Step::Work { work, .. } => At::Work { state: name, work },
            Step::End { end } => At::End(end),
        }
    }

    /// Where the run goes once the work of its state has ended with this
    /// outcome. It changes nothing: the position it gives is a new one.
    pub fn next(&self, position: &Position, outcome: &str) -> Result<Position, Refused> {
        let to = self.route(&position.state, outcome)?;
        let next = Position {
            state: to.to_owned(),
            visits: position.visits.clone(),
        };
        self.enter(next)
    }

    /// Where an outcome leads from a state.
    fn route(&self, state: &str, outcome: &str) -> Result<&str, Refused> {
        let refused = || Refused {
            state: state.to_owned(),
            outcome: outcome.to_owned(),
        };
        match &self.states[state] {
            Step::Work { on, .. } => on.get(outcome).map(String::as_str).ok_or_else(refused),
            Step::End { .. } => Err(refused()),
        }
    }

    /// Enters the state of a position: once more, or, past its cap, not at
    /// all, by taking its `exhausted` route instead.
    fn enter(&self, mut position: Position) -> Result<Position, Refused> {
        // A cap that leads to itself would go round for ever: each state is
        // passed by at most once here.
        for _ in 0..=self.states.len() {
            let Step::Work { visits: cap, .. } = &self.states[&position.state] else {
                return Ok(position);
            };
            let entered = position.visits.get(&position.state).copied().unwrap_or(0);
            if cap.is_none_or(|cap| entered < cap) {
                position.visits.insert(position.state.clone(), entered + 1);
                return Ok(position);
            }
            position.state = self.route(&position.state, EXHAUSTED)?.to_owned();
        }
        Err(Refused {
            state: position.state,
            outcome: EXHAUSTED.to_owned(),
        })
    }

    /// Runs the machine to its end, with the work of each state done by
    /// `work`, which gives the outcome it ended with. Returns the outcome of
    /// the machine.
    pub fn run(&self, mut work: impl FnMut(&str, &Value) -> String) -> Result<String, Refused> {
        let mut position = self.start()?;
        loop {
            match self.at(&position) {
                At::End(outcome) => return Ok(outcome.to_owned()),
                At::Work { state, work: what } => {
                    let outcome = work(state, what);
                    position = self.next(&position, &outcome)?;
                }
            }
        }
    }
}
