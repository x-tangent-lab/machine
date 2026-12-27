#![cfg_attr(feature = "run", doc = include_str!("../README.md"))]
#![cfg_attr(
    not(feature = "run"),
    doc = "Pure platform-independent core of `machine` (enable the `run` feature for filesystem loading and command execution)."
)]

mod check;
mod expand;
mod explore;
mod graph;
mod layout;
mod load;
mod parse;
mod print;
#[cfg(feature = "run")]
mod run;
pub mod syntax;
mod typecheck;
mod types;
mod value;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::time::Duration;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

pub use crate::explore::{Ending, Exploration};
pub use crate::layout::format;
pub use crate::load::{Diagnostic, Program, Refusals};
pub use crate::parse::{Error as ParseError, parse};
pub use crate::print::format_module;
#[cfg(feature = "run")]
pub use crate::run::{
    Cancel, Context, OutputHook, Ran, RunOptions, Running, ShellOptions, Stream, answer,
    answer_with,
};
pub use crate::value::{Bindings, Data, Expr, Pat, PatField, Piece, Reading, Scope, Val};

/// Version of the `machine` JSON IR (`Flat`, `Position`, `Saved`).
///
/// Top-level serialized `Flat`, `Position`, and `Saved` documents include
/// `"schema_version": 1` and strictly reject missing or unsupported versions
/// on deserialization.
pub const SCHEMA_VERSION: u32 = 1;

/// Zero-sized serde marker emitting `"schema_version": 1` and strictly
/// rejecting missing or unsupported schema versions on deserialization.
struct SchemaVersion;

impl Serialize for SchemaVersion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u32(SCHEMA_VERSION)
    }
}

impl<'de> Deserialize<'de> for SchemaVersion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<SchemaVersion, D::Error> {
        let version = u32::deserialize(deserializer)?;
        if version != SCHEMA_VERSION {
            return Err(D::Error::custom(format!(
                "unsupported schema_version {version}: this version of machine supports schema_version {SCHEMA_VERSION}"
            )));
        }
        Ok(SchemaVersion)
    }
}

/// Visit-count maps along a pending task's active position chain.
#[cfg(feature = "run")]
pub(crate) type VisitChain = Vec<BTreeMap<String, u32>>;

/// A machine with every call copied in where it is made: what is checked,
/// explored, drawn and run.
///
/// A state is named by its place: the state that makes a call, the name of
/// what it calls, the item it runs for if there is one, then the state of
/// the machine called, as in `coding/implement/check`. It is written and
/// read as data, so that a run can be kept and go on later, with the
/// machine it started with.
#[derive(Debug, Clone, PartialEq)]
pub struct Flat {
    /// The name of the machine that it is made from.
    machine: String,
    /// The item that it runs for, as a branch of a state with items.
    item: Option<String>,
    start: String,
    states: BTreeMap<String, Step>,
}

#[derive(Serialize, Deserialize)]
struct FlatWire {
    schema_version: SchemaVersion,
    machine: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    item: Option<String>,
    start: String,
    states: BTreeMap<String, Step>,
}

impl Serialize for Flat {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        FlatWire {
            schema_version: SchemaVersion,
            machine: self.machine.clone(),
            item: self.item.clone(),
            start: self.start.clone(),
            states: self.states.clone(),
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Flat {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Flat, D::Error> {
        let wire = FlatWire::deserialize(deserializer)?;
        Ok(Flat {
            machine: wire.machine,
            item: wire.item,
            start: wire.start,
            states: wire.states,
        })
    }
}

/// A state of a flat machine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Step {
    #[serde(flatten)]
    pub does: Does,
    /// New names for the outcomes it ends with, tried before its arms.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub renames: Vec<Rule>,
    /// Where each outcome leads: the first arm that matches.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub arms: Vec<Rule>,
    /// How many times one run of its machine may enter it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visits: Option<u32>,
    /// How long one run of its work may take at most, before ending `@timeout`.
    #[serde(
        default,
        with = "humantime_serde",
        skip_serializing_if = "Option::is_none"
    )]
    pub limit: Option<Duration>,
    /// The calls that copied it in, the outermost first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub within: Vec<Call>,
    /// The values that its work uses and that no run is given: no run can
    /// do it.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub missing: BTreeSet<String>,
    /// Outcomes that its work or wait can end with, one for each way its
    /// arms can go, which exploring takes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub samples: Vec<Val>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// An arm, or a new name: the patterns it takes, and what follows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Rule {
    #[serde(default, skip_serializing_if = "is_false")]
    pub early: bool,
    pub patterns: Vec<Pat>,
    /// How it is written, for what is drawn and explored.
    pub written: String,
    pub to: To,
}

/// What follows an arm, or a new name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum To {
    /// Enters a state, which first takes these values.
    Enter {
        state: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        binds: Vec<(String, Expr)>,
    },
    /// Goes on as if a state had ended with this outcome: a call takes the
    /// end of what it called so.
    Feed { state: String, outcome: Expr },
    /// Ends the machine, at this state, with this outcome.
    End { state: String, outcome: Expr },
    /// A new name: the outcome becomes this one.
    Rename(Expr),
}

/// A call that copied a machine in: the state that makes it, by its name in
/// the flat machine, the machine that it copied, and the item that it runs
/// it for, if the state has items.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Call {
    pub state: String,
    pub machine: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
}

/// A compiled dependency gate on a parallel branch: a single predecessor
/// branch matched against one or more outcome patterns (`when`, defaulting to
/// `@ok` when empty), a conjunction (`All`), or a disjunction (`Any`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum BranchDep {
    /// Satisfied when `branch` ends matching at least one pattern in `when`
    /// (or `@ok` when `when` is empty).
    On {
        branch: usize,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        when: Vec<Pat>,
    },
    /// Satisfied when every sub-dependency is satisfied; falsified as soon as
    /// any sub-dependency is falsified.
    All(Vec<BranchDep>),
    /// Satisfied as soon as any sub-dependency is satisfied; falsified only
    /// when every sub-dependency is falsified.
    Any(Vec<BranchDep>),
}

/// Kleene 3-valued evaluation of a [`BranchDep`] against partial branch outcomes.
#[derive(Debug, Clone)]
pub(crate) enum DepTruth {
    True(Bindings),
    False,
    Unknown,
}

impl BranchDep {
    /// The default `@ok` pattern used when `when` is empty.
    pub(crate) fn ok_pat() -> Pat {
        Pat::Outcome {
            head: syntax::Head::Ok,
            fields: None,
            bind: None,
        }
    }

    /// Visits every `(branch, when)` leaf referenced by this dependency.
    pub(crate) fn for_each_leaf(&self, f: &mut impl FnMut(usize, &[Pat])) {
        match self {
            BranchDep::On { branch, when } => f(*branch, when),
            BranchDep::All(items) | BranchDep::Any(items) => {
                for item in items {
                    item.for_each_leaf(f);
                }
            }
        }
    }

    /// Collects all referenced predecessor branch indices (deduplicated, sorted).
    pub(crate) fn referenced_branches(&self, out: &mut BTreeSet<usize>) {
        self.for_each_leaf(&mut |branch, _| {
            out.insert(branch);
        });
    }

    /// Shifts every referenced branch index upward by `offset`.
    pub(crate) fn shift(&mut self, offset: usize) {
        match self {
            BranchDep::On { branch, .. } => *branch += offset,
            BranchDep::All(items) | BranchDep::Any(items) => {
                for item in items {
                    item.shift(offset);
                }
            }
        }
    }

    /// Validates structural invariants: non-empty `All`/`Any` groups and every
    /// predecessor index strictly `< index`.
    pub(crate) fn check_indices(&self, index: usize, bad: &mut Vec<String>) {
        match self {
            BranchDep::On { branch, .. } => {
                if *branch >= index {
                    bad.push(format!("branch {branch}"));
                }
            }
            BranchDep::All(items) | BranchDep::Any(items) => {
                if items.is_empty() {
                    bad.push("an empty dependency group".into());
                }
                for item in items {
                    item.check_indices(index, bad);
                }
            }
        }
    }

    /// Evaluates this dependency in Kleene 3-valued logic against partial
    /// branch outcomes (`None` = still running/pending).
    pub(crate) fn eval_kleene(&self, outcomes: &[Option<&Val>]) -> DepTruth {
        match self {
            BranchDep::On { branch, when } => {
                let Some(outcome) = outcomes.get(*branch).and_then(|o| *o) else {
                    return DepTruth::Unknown;
                };
                if when.is_empty() {
                    if let Some(bound) = Self::ok_pat().matches(outcome) {
                        DepTruth::True(bound)
                    } else {
                        DepTruth::False
                    }
                } else {
                    for pat in when {
                        if let Some(bound) = pat.matches(outcome) {
                            return DepTruth::True(bound);
                        }
                    }
                    DepTruth::False
                }
            }
            BranchDep::All(items) => {
                let mut merged = Bindings::new();
                let mut unknown = false;
                for item in items {
                    match item.eval_kleene(outcomes) {
                        DepTruth::False => return DepTruth::False,
                        DepTruth::Unknown => unknown = true,
                        DepTruth::True(bound) => {
                            if !unknown {
                                merged.extend(bound);
                            }
                        }
                    }
                }
                if unknown {
                    DepTruth::Unknown
                } else {
                    DepTruth::True(merged)
                }
            }
            BranchDep::Any(items) => {
                let mut unknown = false;
                for item in items {
                    match item.eval_kleene(outcomes) {
                        DepTruth::True(bound) => return DepTruth::True(bound),
                        DepTruth::Unknown => unknown = true,
                        DepTruth::False => {}
                    }
                }
                if unknown {
                    DepTruth::Unknown
                } else {
                    DepTruth::False
                }
            }
        }
    }

    /// Evaluates this dependency against complete predecessor outcomes.
    pub(crate) fn eval_complete(&self, values: &[Val]) -> bool {
        let refs: Vec<Option<&Val>> = values.iter().map(Some).collect();
        matches!(self.eval_kleene(&refs), DepTruth::True(_))
    }
}

/// One branch of a parallel state: its flat machine and an optional DAG
/// dependency gate over earlier branches in the same parallel state.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Branch {
    pub flat: Flat,
    pub after: Option<BranchDep>,
}

#[derive(Serialize, Deserialize)]
struct BranchWire {
    machine: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    item: Option<String>,
    start: String,
    states: BTreeMap<String, Step>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    after: Option<BranchDep>,
}

impl Serialize for Branch {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        BranchWire {
            machine: self.flat.machine.clone(),
            item: self.flat.item.clone(),
            start: self.flat.start.clone(),
            states: self.flat.states.clone(),
            after: self.after.clone(),
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Branch {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Branch, D::Error> {
        let wire = BranchWire::deserialize(deserializer)?;
        Ok(Branch {
            flat: Flat {
                machine: wire.machine,
                item: wire.item,
                start: wire.start,
                states: wire.states,
            },
            after: wire.after,
        })
    }
}

/// Dynamic parallel fan-out: evaluates `items` at runtime to a list, binds
/// each element into `slot`, and runs `body` once per element side by side.
/// Dynamic fan-out or sequential iteration: evaluates `items` at runtime to a
/// list, binds each element into `slot`, and runs `body` once per element
/// (side by side when `sequential` is `false`, or one at a time in list order
/// when `sequential` is `true`).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ForEach {
    pub items: Expr,
    pub slot: String,
    pub sequential: bool,
    pub body: Flat,
}

#[derive(Serialize, Deserialize)]
struct FlatBody {
    machine: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    item: Option<String>,
    start: String,
    states: BTreeMap<String, Step>,
}

#[derive(Serialize, Deserialize)]
struct ForEachWire {
    items: Expr,
    slot: String,
    #[serde(default, skip_serializing_if = "is_false")]
    sequential: bool,
    body: FlatBody,
}

impl Serialize for ForEach {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        ForEachWire {
            items: self.items.clone(),
            slot: self.slot.clone(),
            sequential: self.sequential,
            body: FlatBody {
                machine: self.body.machine.clone(),
                item: self.body.item.clone(),
                start: self.body.start.clone(),
                states: self.body.states.clone(),
            },
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ForEach {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<ForEach, D::Error> {
        let wire = ForEachWire::deserialize(deserializer)?;
        Ok(ForEach {
            items: wire.items,
            slot: wire.slot,
            sequential: wire.sequential,
            body: Flat {
                machine: wire.body.machine,
                item: wire.body.item,
                start: wire.body.start,
                states: wire.body.states,
            },
        })
    }
}

/// Stateful sequential fold: evaluates `items` to a list and `init` to the
/// initial accumulator, then runs `body` once per element in list order,
/// binding each element to `slot` and the current accumulator to `acc_slot`.
/// `@ok(NEXT)` advances the accumulator; any non-`@ok` outcome ends the fold
/// immediately with that outcome; completing all elements (or an empty list)
/// ends with `@ok(ACC)`.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Fold {
    pub items: Expr,
    pub slot: String,
    pub init: Expr,
    pub acc_slot: String,
    pub body: Flat,
}

#[derive(Serialize, Deserialize)]
struct FoldWire {
    items: Expr,
    slot: String,
    init: Expr,
    acc_slot: String,
    body: FlatBody,
}

impl Serialize for Fold {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        FoldWire {
            items: self.items.clone(),
            slot: self.slot.clone(),
            init: self.init.clone(),
            acc_slot: self.acc_slot.clone(),
            body: FlatBody {
                machine: self.body.machine.clone(),
                item: self.body.item.clone(),
                start: self.body.start.clone(),
                states: self.body.states.clone(),
            },
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Fold {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Fold, D::Error> {
        let wire = FoldWire::deserialize(deserializer)?;
        Ok(Fold {
            items: wire.items,
            slot: wire.slot,
            init: wire.init,
            acc_slot: wire.acc_slot,
            body: Flat {
                machine: wire.body.machine,
                item: wire.body.item,
                start: wire.body.start,
                states: wire.body.states,
            },
        })
    }
}

/// The phase of one branch inside a parallel state.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum BranchState {
    /// Waiting for predecessors in `after` to end with `@ok`.
    Pending,
    /// Running at this position (or ended once `ended` is `Some`).
    Active(Position),
    /// Skipped with `@blocked` because a predecessor did not end with `@ok`.
    Blocked,
}

#[derive(Serialize, Deserialize)]
struct PositionBody {
    state: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    visits: BTreeMap<String, u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    branches: Vec<BranchState>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    slots: BTreeMap<String, Val>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ended: Option<Val>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum BranchStateWire {
    Pending,
    Active(PositionBody),
    Blocked,
}

impl Serialize for BranchState {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            BranchState::Pending => BranchStateWire::Pending,
            BranchState::Active(position) => BranchStateWire::Active(PositionBody {
                state: position.state.clone(),
                visits: position.visits.clone(),
                branches: position.branches.clone(),
                slots: position.slots.clone(),
                ended: position.ended.clone(),
            }),
            BranchState::Blocked => BranchStateWire::Blocked,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for BranchState {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<BranchState, D::Error> {
        Ok(match BranchStateWire::deserialize(deserializer)? {
            BranchStateWire::Pending => BranchState::Pending,
            BranchStateWire::Active(body) => BranchState::Active(Position {
                state: body.state,
                visits: body.visits,
                branches: body.branches,
                slots: body.slots,
                ended: body.ended,
            }),
            BranchStateWire::Blocked => BranchState::Blocked,
        })
    }
}

impl BranchState {
    /// The outcome of this branch once it has ended or been blocked.
    pub fn outcome(&self) -> Option<Val> {
        match self {
            BranchState::Pending => None,
            BranchState::Active(position) => position.ended.clone(),
            BranchState::Blocked => Some(Val::outcome(syntax::Head::Blocked, Vec::new())),
        }
    }
}

/// What a state of a flat machine does.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum Does {
    Work(Work),
    Wait(Asking),
    /// The flat machines that run side by side, in their order, with optional
    /// static dependencies on earlier branches. The state ends with the list
    /// of their outcomes once every branch has ended or been blocked.
    Parallel(Vec<Branch>),
    /// Dynamic fan-out or sequential iteration: runs one flat machine once per
    /// element of a runtime list, side by side (`sequential = false`) or in
    /// order (`sequential = true`), ending with the list of their outcomes in
    /// element order (or `[]` when the list is empty).
    ForEach(Box<ForEach>),
    /// Stateful sequential fold: runs one flat machine once per element of a
    /// runtime list in order while threading an accumulator value (`@ok(NEXT)`
    /// advances the accumulator; any non-`@ok` outcome stops early).
    Fold(Box<Fold>),
    /// A call, a sequence or `()`: it starts this, and takes the outcome
    /// that the end of what it started gives it.
    Call {
        start: To,
    },
    /// Pure synchronous value or outcome matching: evaluates the expression
    /// on entry and dispatches directly against the state's arms.
    Match(Expr),
    /// An end of the machine.
    End {},
    /// Nothing yet: a machine that the run was not given. It may end with
    /// any of its outcomes, and no run can do it.
    Open {},
}

/// Work: a command line, an argument list, or data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum Work {
    /// A command line for the shell, with the values it pastes, and those it
    /// finds in its environment.
    Command {
        line: Vec<Piece>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        environment: Vec<(String, Expr)>,
    },
    /// An argument list, run with no shell.
    Arguments {
        arguments: Vec<Vec<Piece>>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        environment: Vec<(String, Expr)>,
    },
    /// Data, for the program that runs the machine.
    Data(Data),
}

/// A wait: what it is about, how long it waits at most, and the answers its
/// arms name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Asking {
    pub about: Data,
    #[serde(
        default,
        with = "humantime_serde",
        skip_serializing_if = "Option::is_none"
    )]
    pub limit: Option<Duration>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub answers: Vec<String>,
}

/// Work or a wait with its values filled in, as it is to be done.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum Doing {
    Command {
        line: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        environment: Vec<(String, String)>,
    },
    Arguments {
        arguments: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        environment: Vec<(String, String)>,
    },
    Data(Value),
    Wait {
        about: Value,
        #[serde(
            default,
            with = "humantime_serde",
            skip_serializing_if = "Option::is_none"
        )]
        limit: Option<Duration>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        answers: Vec<String>,
    },
}

/// Where a run is: in a state, how many times it entered each state of its
/// calls, the values it was given, where each branch of a parallel state
/// is, and the outcome it ended with, once it has. It is written and read
/// as data, so that a run can go on later from it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Position {
    pub state: String,
    pub visits: BTreeMap<String, u32>,
    pub branches: Vec<BranchState>,
    pub slots: BTreeMap<String, Val>,
    pub ended: Option<Val>,
}

#[derive(Serialize, Deserialize)]
struct PositionWire {
    schema_version: SchemaVersion,
    state: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    visits: BTreeMap<String, u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    branches: Vec<BranchState>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    slots: BTreeMap<String, Val>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ended: Option<Val>,
}

impl Serialize for Position {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        PositionWire {
            schema_version: SchemaVersion,
            state: self.state.clone(),
            visits: self.visits.clone(),
            branches: self.branches.clone(),
            slots: self.slots.clone(),
            ended: self.ended.clone(),
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Position {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Position, D::Error> {
        let wire = PositionWire::deserialize(deserializer)?;
        Ok(Position {
            state: wire.state,
            visits: wire.visits,
            branches: wire.branches,
            slots: wire.slots,
            ended: wire.ended,
        })
    }
}

/// What there is to do at a position.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum At<'a> {
    /// What the run waits for: the work or the wait of each state it is in,
    /// one for each branch that has not ended, filled in. Each ends with an
    /// outcome, in any order.
    Pending(Vec<Task>),
    /// The machine has ended, at this state, with this outcome.
    End(&'a str, &'a Val),
}

/// The work or the wait of one state that a run is in: the state, what it
/// does, filled in, how many times one call of its machine has entered it
/// (this time included), and its time limit if any.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Task {
    pub state: String,
    pub doing: Doing,
    pub entry: u32,
    #[serde(
        default,
        with = "humantime_serde",
        skip_serializing_if = "Option::is_none"
    )]
    pub limit: Option<Duration>,
}

impl Task {
    /// Creates a pending task for `state` doing `doing` (first entry, no time limit).
    pub fn new(state: impl Into<String>, doing: Doing) -> Task {
        Task {
            state: state.into(),
            doing,
            entry: 1,
            limit: None,
        }
    }

    /// Sets the entry count for this task.
    pub fn entry(mut self, entry: u32) -> Task {
        self.entry = entry;
        self
    }

    /// Sets the time limit for this task.
    pub fn limit(mut self, limit: Duration) -> Task {
        self.limit = Some(limit);
        self
    }
}

/// An outcome that leads nowhere from the state that ended with it, or the
/// outcome of a state that the run is not in.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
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

/// Why a whole run stopped before its end, or why a flat machine cannot run.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Stopped {
    /// An outcome that the run could not take.
    Refused(Refused),
    /// A machine that the run was not given, which no run can do.
    Open(String),
    /// A state whose work uses a value that the run was not given.
    Missing { state: String, value: String },
    /// The run was cancelled before reaching an end, at its last consistent
    /// position.
    Cancelled(Box<Position>),
}

impl From<Refused> for Stopped {
    fn from(refused: Refused) -> Stopped {
        Stopped::Refused(refused)
    }
}

impl fmt::Display for Stopped {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Stopped::Refused(refused) => refused.fmt(formatter),
            Stopped::Open(state) => write!(
                formatter,
                "the state `{state}` is a machine that the run was not given"
            ),
            Stopped::Missing { state, value } => write!(
                formatter,
                "the state `{state}` uses `{value}`, which the run does not give"
            ),
            Stopped::Cancelled(_) => write!(formatter, "the run was cancelled"),
        }
    }
}

impl std::error::Error for Stopped {}

/// How many moves one step of a run may make at most, through calls and
/// ends, before it is refused as a circle: no machine that `check` passed
/// comes near.
const MOVES: usize = 100_000;

impl Flat {
    /// The name of the machine that this flat machine was built from.
    pub fn machine(&self) -> &str {
        &self.machine
    }

    /// The item that this flat machine runs for, when it is a branch of a
    /// state with items.
    pub fn item(&self) -> Option<&str> {
        self.item.as_deref()
    }

    /// The state that the machine starts in.
    pub fn start_state(&self) -> &str {
        &self.start
    }

    /// Its states, by their names.
    pub fn states(&self) -> &BTreeMap<String, Step> {
        &self.states
    }

    /// Checks that every state (and parallel branch) of this flat machine can
    /// be run: no state is open (missing a machine argument) or misses a value.
    pub fn check_runnable(&self) -> Result<(), Stopped> {
        match self.unrunnable() {
            Some(stopped) => Err(stopped),
            None => Ok(()),
        }
    }

    /// Why no run can do the machine: its first state, or that of one of
    /// its branches, that is a machine the run was not given, or that
    /// misses a value.
    fn unrunnable(&self) -> Option<Stopped> {
        self.states.iter().find_map(|(name, step)| {
            if let Some(value) = step.missing.first() {
                let state = name.clone();
                let value = value.clone();
                return Some(Stopped::Missing { state, value });
            }
            match &step.does {
                Does::Open {} => Some(Stopped::Open(name.clone())),
                Does::Parallel(branches) => {
                    branches.iter().find_map(|branch| branch.flat.unrunnable())
                }
                Does::ForEach(for_each) => for_each.body.unrunnable(),
                Does::Fold(fold) => fold.body.unrunnable(),
                _ => None,
            }
        })
    }

    /// What keeps the machine from running with shell commands as its work,
    /// with the names involved: work that is data, which a program that uses
    /// the library does.
    pub fn shell_check(&self) -> Vec<String> {
        let mut wrong = Vec::new();
        for (name, step) in &self.states {
            match &step.does {
                Does::Work(Work::Data(_)) => wrong.push(format!(
                    "{name} is data, which machine run does not do: a program that uses the library does"
                )),
                Does::Parallel(branches) => wrong.extend(
                    branches
                        .iter()
                        .flat_map(|branch| branch.flat.shell_check()),
                ),
                Does::ForEach(for_each) => wrong.extend(for_each.body.shell_check()),
                Does::Fold(fold) => wrong.extend(fold.body.shell_check()),
                _ => {}
            }
        }
        wrong
    }

    /// Where a run starts: the start state, entered once.
    pub fn start(&self) -> Result<Position, Refused> {
        self.start_with(BTreeMap::new(), false)
    }

    /// Where exploration starts: like [`Flat::start`], but leaves dynamic
    /// `for` states paused so `explore` can drive them with abstract joins.
    pub(crate) fn start_explore_with(
        &self,
        slots: BTreeMap<String, Val>,
    ) -> Result<Position, Refused> {
        self.start_with(slots, true)
    }

    /// Where a run starts with the values that it is given already: those a
    /// parallel state hands its branches.
    fn start_with(
        &self,
        slots: BTreeMap<String, Val>,
        exploring: bool,
    ) -> Result<Position, Refused> {
        let position = Position {
            state: self.start.clone(),
            visits: BTreeMap::new(),
            branches: Vec::new(),
            slots,
            ended: None,
        };
        let mut moves = 0;
        self.enter(position, &self.start.clone(), &mut moves, exploring)
    }

    /// What there is to do at a position.
    pub fn at<'a>(&'a self, position: &'a Position) -> At<'a> {
        match &position.ended {
            Some(outcome) => At::End(&position.state, outcome),
            None => At::Pending(self.tasks(position)),
        }
    }

    /// Validates that `position` (and any active nested branch positions)
    /// matches this flat machine's states and branch layout.
    pub fn validate_position(&self, position: &Position) -> Result<(), Refused> {
        let Some(step) = self.states.get(&position.state) else {
            return Err(Refused {
                state: position.state.clone(),
                outcome: "unknown state".into(),
            });
        };
        if position.ended.is_some() {
            return Ok(());
        }
        match &step.does {
            Does::Parallel(branches) => {
                if position.branches.len() != branches.len() {
                    return Err(Refused {
                        state: position.state.clone(),
                        outcome: format!(
                            "expected {} parallel branches, found {}",
                            branches.len(),
                            position.branches.len()
                        ),
                    });
                }
                for (branch, state) in branches.iter().zip(&position.branches) {
                    if let BranchState::Active(branch_pos) = state {
                        branch.flat.validate_position(branch_pos)?;
                    }
                }
            }
            Does::ForEach(for_each) => {
                for state in &position.branches {
                    if let BranchState::Active(branch_pos) = state {
                        for_each.body.validate_position(branch_pos)?;
                    }
                }
            }
            Does::Fold(fold) => {
                for state in &position.branches {
                    if let BranchState::Active(branch_pos) = state {
                        fold.body.validate_position(branch_pos)?;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// The tasks of a position, filled in with its values.
    fn tasks(&self, position: &Position) -> Vec<Task> {
        if position.ended.is_some() {
            return Vec::new();
        }
        let Some((state, step)) = self.states.get_key_value(&position.state) else {
            return Vec::new();
        };
        match &step.does {
            Does::Parallel(branches) => branches
                .iter()
                .zip(&position.branches)
                .flat_map(|(branch, state)| match state {
                    BranchState::Active(position) => branch.flat.tasks(position),
                    BranchState::Pending | BranchState::Blocked => Vec::new(),
                })
                .collect(),
            Does::ForEach(for_each) => position
                .branches
                .iter()
                .enumerate()
                .flat_map(|(index, branch_state)| match branch_state {
                    BranchState::Active(branch_position) => {
                        let prefix = format!("{state}/{index}/");
                        for_each
                            .body
                            .tasks(branch_position)
                            .into_iter()
                            .map(move |mut task| {
                                task.state = format!("{prefix}{}", task.state);
                                task
                            })
                            .collect()
                    }
                    BranchState::Pending | BranchState::Blocked => Vec::new(),
                })
                .collect(),
            Does::Fold(fold) => position
                .branches
                .iter()
                .enumerate()
                .flat_map(|(index, branch_state)| match branch_state {
                    BranchState::Active(branch_position) => {
                        let prefix = format!("{state}/{index}/");
                        fold.body
                            .tasks(branch_position)
                            .into_iter()
                            .map(move |mut task| {
                                task.state = format!("{prefix}{}", task.state);
                                task
                            })
                            .collect()
                    }
                    BranchState::Pending | BranchState::Blocked => Vec::new(),
                })
                .collect(),
            Does::Work(work) => vec![Task {
                state: state.clone(),
                doing: work.filled(&position.slots),
                entry: position.visits.get(state).copied().unwrap_or(1),
                limit: step.limit,
            }],
            Does::Wait(asking) => vec![Task {
                state: state.clone(),
                doing: asking.filled(&position.slots),
                entry: position.visits.get(state).copied().unwrap_or(1),
                limit: asking.limit,
            }],
            Does::Call { .. } | Does::Match(_) | Does::End {} | Does::Open {} => Vec::new(),
        }
    }

    /// Per-task instance keys for every pending task at `position`, recording
    /// the visit maps along its active position chain so re-entering a parallel
    /// state after an early exit produces a distinct key for the same state name.
    #[cfg(feature = "run")]
    pub(crate) fn task_keys(&self, position: &Position) -> BTreeMap<String, VisitChain> {
        let mut keys = BTreeMap::new();
        self.collect_task_keys(position, "", &mut Vec::new(), &mut keys);
        keys
    }

    #[cfg(feature = "run")]
    fn collect_task_keys(
        &self,
        position: &Position,
        prefix: &str,
        chain: &mut VisitChain,
        keys: &mut BTreeMap<String, VisitChain>,
    ) {
        if position.ended.is_some() {
            return;
        }
        let Some(step) = self.states.get(&position.state) else {
            return;
        };
        chain.push(position.visits.clone());
        match &step.does {
            Does::Parallel(branches) => {
                for (branch, state) in branches.iter().zip(&position.branches) {
                    if let BranchState::Active(branch_position) = state {
                        branch
                            .flat
                            .collect_task_keys(branch_position, prefix, chain, keys);
                    }
                }
            }
            Does::ForEach(for_each) => {
                for (index, state) in position.branches.iter().enumerate() {
                    if let BranchState::Active(branch_position) = state {
                        let branch_prefix = format!("{prefix}{}/{index}/", position.state);
                        for_each.body.collect_task_keys(
                            branch_position,
                            &branch_prefix,
                            chain,
                            keys,
                        );
                    }
                }
            }
            Does::Fold(fold) => {
                for (index, state) in position.branches.iter().enumerate() {
                    if let BranchState::Active(branch_position) = state {
                        let branch_prefix = format!("{prefix}{}/{index}/", position.state);
                        fold.body
                            .collect_task_keys(branch_position, &branch_prefix, chain, keys);
                    }
                }
            }
            Does::Work(_) | Does::Wait(_) => {
                keys.insert(format!("{prefix}{}", position.state), chain.clone());
            }
            Does::Call { .. } | Does::Match(_) | Does::End {} | Does::Open {} => {}
        }
        chain.pop();
    }

    /// Where the run goes once the work or the wait of a state that the run
    /// is in has ended with this outcome. It changes nothing: the position
    /// it gives is a new one.
    pub fn next(
        &self,
        position: &Position,
        state: &str,
        outcome: &Val,
    ) -> Result<Position, Refused> {
        self.validate_position(position)?;
        let refused = || Refused {
            state: state.to_owned(),
            outcome: outcome.to_string(),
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
        outcome: &Val,
    ) -> Result<Option<Position>, Refused> {
        if position.ended.is_some() {
            return Ok(None);
        }
        let Some(step) = self.states.get(&position.state) else {
            return Ok(None);
        };
        let mut moves = 0;
        match &step.does {
            Does::Parallel(branches) => {
                if position.branches.len() != branches.len() {
                    return Ok(None);
                }
                for (index, branch) in branches.iter().enumerate() {
                    let BranchState::Active(branch_position) = &position.branches[index] else {
                        continue;
                    };
                    let moved = branch.flat.advance(branch_position, state, outcome)?;
                    let Some(moved) = moved else { continue };
                    let mut position = position.clone();
                    position.branches[index] = BranchState::Active(moved);
                    Self::settle_branches(branches, &mut position, false)?;
                    let here = position.state.clone();
                    return match self.joined(&position) {
                        Some(list) => self
                            .feed(position, &here, list, &mut moves, false)
                            .map(Some),
                        None => {
                            let partial: Vec<Option<Val>> =
                                position.branches.iter().map(BranchState::outcome).collect();
                            if let Some((_, arm, bound)) = self.early_match_partial(&here, &partial)
                            {
                                let to = arm.to.clone();
                                position.state = here;
                                position.branches.clear();
                                self.follow(position, &to, &bound, &mut moves, false)
                                    .map(Some)
                            } else {
                                Ok(Some(position))
                            }
                        }
                    };
                }
                Ok(None)
            }
            Does::ForEach(for_each) => {
                let Some(rest) = state
                    .strip_prefix(&position.state)
                    .and_then(|rest| rest.strip_prefix('/'))
                else {
                    return Ok(None);
                };
                let Some((index_str, inner_state)) = rest.split_once('/') else {
                    return Ok(None);
                };
                let Ok(index) = index_str.parse::<usize>() else {
                    return Ok(None);
                };
                let Some(BranchState::Active(branch_position)) = position.branches.get(index)
                else {
                    return Ok(None);
                };
                let Some(moved) = for_each
                    .body
                    .advance(branch_position, inner_state, outcome)?
                else {
                    return Ok(None);
                };
                let mut position = position.clone();
                position.branches[index] = BranchState::Active(moved);
                let here = position.state.clone();
                if for_each.sequential {
                    let none = Bindings::new();
                    let list = for_each.items.eval(&Scope {
                        slots: &position.slots,
                        bound: &none,
                    });
                    let Val::List(elements) = list else {
                        return Err(Refused {
                            state: here,
                            outcome: list.to_string(),
                        });
                    };
                    return self
                        .settle_sequential_for_each(
                            for_each, &elements, position, &here, &mut moves,
                        )
                        .map(Some);
                }
                match self.joined(&position) {
                    Some(list) => self
                        .feed(position, &here, list, &mut moves, false)
                        .map(Some),
                    None => {
                        let partial: Vec<Option<Val>> =
                            position.branches.iter().map(BranchState::outcome).collect();
                        if let Some((_, arm, bound)) = self.early_match_partial(&here, &partial) {
                            let to = arm.to.clone();
                            position.state = here;
                            position.branches.clear();
                            self.follow(position, &to, &bound, &mut moves, false)
                                .map(Some)
                        } else {
                            Ok(Some(position))
                        }
                    }
                }
            }
            Does::Fold(fold) => {
                let Some(rest) = state
                    .strip_prefix(&position.state)
                    .and_then(|rest| rest.strip_prefix('/'))
                else {
                    return Ok(None);
                };
                let Some((index_str, inner_state)) = rest.split_once('/') else {
                    return Ok(None);
                };
                let Ok(index) = index_str.parse::<usize>() else {
                    return Ok(None);
                };
                let Some(BranchState::Active(branch_position)) = position.branches.get(index)
                else {
                    return Ok(None);
                };
                let Some(moved) = fold.body.advance(branch_position, inner_state, outcome)? else {
                    return Ok(None);
                };
                let mut position = position.clone();
                position.branches[index] = BranchState::Active(moved);
                let here = position.state.clone();
                let none = Bindings::new();
                let list = fold.items.eval(&Scope {
                    slots: &position.slots,
                    bound: &none,
                });
                let Val::List(elements) = list else {
                    return Err(Refused {
                        state: here,
                        outcome: list.to_string(),
                    });
                };
                let init_val = fold.init.eval(&Scope {
                    slots: &position.slots,
                    bound: &none,
                });
                self.settle_fold(fold, &elements, init_val, position, &here, &mut moves)
                    .map(Some)
            }
            Does::Work(_) | Does::Wait(_) if position.state == state => self
                .feed(position.clone(), state, outcome.clone(), &mut moves, false)
                .map(Some),
            _ => Ok(None),
        }
    }

    /// The outcome of a parallel or dynamic `for` state whose branches have
    /// all ended or been blocked: the list of their outcomes, in their order.
    fn joined(&self, position: &Position) -> Option<Val> {
        let count = match &self.states.get(&position.state)?.does {
            Does::Parallel(branches) => branches.len(),
            Does::ForEach(_) => position.branches.len(),
            _ => return None,
        };
        if position.branches.len() != count {
            return None;
        }
        let mut outcomes = Vec::with_capacity(count);
        for state in &position.branches {
            outcomes.push(state.outcome()?);
        }
        Some(Val::List(outcomes))
    }

    /// Checks whether any early (`!`) arm of `state` matches a partial list of
    /// branch outcomes, returning its index, rule, and matched bindings.
    pub(crate) fn early_match_partial<'a>(
        &'a self,
        state: &str,
        partial: &[Option<Val>],
    ) -> Option<(usize, &'a Rule, Bindings)> {
        let step = self.states.get(state)?;
        for (index, arm) in step.arms.iter().enumerate() {
            if !arm.early {
                break;
            }
            if let Some(bound) = arm
                .patterns
                .iter()
                .find_map(|pattern| pattern.matches_partial(partial))
            {
                return Some((index, arm, bound));
            }
        }
        None
    }

    /// Computes the closure of pending DAG branches in topological order:
    /// evaluates each pending branch's `after` gate in Kleene 3-valued logic,
    /// starting branches whose gate is `True` and marking `Blocked` any branch
    /// whose gate is `False`.
    fn settle_branches(
        branches: &[Branch],
        position: &mut Position,
        exploring: bool,
    ) -> Result<(), Refused> {
        for (index, branch) in branches.iter().enumerate() {
            if !matches!(position.branches[index], BranchState::Pending) {
                continue;
            }
            let truth = match &branch.after {
                None => DepTruth::True(Bindings::new()),
                Some(dep) => {
                    let owned: Vec<Option<Val>> =
                        position.branches.iter().map(BranchState::outcome).collect();
                    let outcomes: Vec<Option<&Val>> = owned.iter().map(Option::as_ref).collect();
                    dep.eval_kleene(&outcomes)
                }
            };
            match truth {
                DepTruth::False => {
                    position.branches[index] = BranchState::Blocked;
                }
                DepTruth::True(bound) => {
                    let mut slots = position.slots.clone();
                    for (name, val) in bound {
                        slots.insert(format!("@dag:{name}"), val);
                    }
                    let started = branch.flat.start_with(slots, exploring)?;
                    position.branches[index] = BranchState::Active(started);
                }
                DepTruth::Unknown => {}
            }
        }
        Ok(())
    }

    /// Exploration entry point for `feed`: pauses upon entering dynamic `for`
    /// states instead of evaluating concrete runtime lists.
    pub(crate) fn feed_explore(
        &self,
        position: Position,
        state: &str,
        outcome: Val,
        moves: &mut usize,
    ) -> Result<Position, Refused> {
        self.feed(position, state, outcome, moves, true)
    }

    /// Exploration entry point for `follow`: pauses upon entering dynamic `for`
    /// states instead of evaluating concrete runtime lists.
    pub(crate) fn follow_explore(
        &self,
        position: Position,
        to: &To,
        bound: &Bindings,
        moves: &mut usize,
    ) -> Result<Position, Refused> {
        self.follow(position, to, bound, moves, true)
    }

    /// The position once a state has ended with an outcome: its new names
    /// first, then the first arm that matches, followed.
    fn feed(
        &self,
        mut position: Position,
        state: &str,
        mut outcome: Val,
        moves: &mut usize,
        exploring: bool,
    ) -> Result<Position, Refused> {
        let refused = |outcome: &Val| Refused {
            state: state.to_owned(),
            outcome: outcome.to_string(),
        };
        let Some(step) = self.states.get(state) else {
            return Err(refused(&outcome));
        };
        for rename in &step.renames {
            if let Some(bound) = first_match(&rename.patterns, &outcome) {
                if let To::Rename(renamed) = &rename.to {
                    outcome = renamed.eval(&Scope {
                        slots: &position.slots,
                        bound: &with_whole(bound, &outcome),
                    });
                }
                break;
            }
        }
        for arm in &step.arms {
            if let Some(bound) = first_match(&arm.patterns, &outcome) {
                let bound = with_whole(bound, &outcome);
                position.state = state.to_owned();
                return self.follow(position, &arm.to, &bound, moves, exploring);
            }
        }
        Err(refused(&outcome))
    }

    /// Follows what an arm leads to, with the values it took.
    fn follow(
        &self,
        mut position: Position,
        to: &To,
        bound: &Bindings,
        moves: &mut usize,
        exploring: bool,
    ) -> Result<Position, Refused> {
        *moves += 1;
        if *moves > MOVES {
            return Err(Refused {
                state: position.state,
                outcome: "a circle of calls and ends".into(),
            });
        }
        let scope = |position: &Position| -> BTreeMap<String, Val> { position.slots.clone() };
        match to {
            To::Enter { state, binds } => {
                let slots = scope(&position);
                let given: Vec<(String, Val)> = binds
                    .iter()
                    .map(|(slot, expr)| {
                        let value = expr.eval(&Scope {
                            slots: &slots,
                            bound,
                        });
                        (slot.clone(), value)
                    })
                    .collect();
                position.slots.extend(given);
                self.enter(position, state, moves, exploring)
            }
            To::Feed { state, outcome } => {
                let value = outcome.eval(&Scope {
                    slots: &position.slots,
                    bound,
                });
                self.feed(position, state, value, moves, exploring)
            }
            To::End { state, outcome } => {
                let value = outcome.eval(&Scope {
                    slots: &position.slots,
                    bound,
                });
                position.state = state.clone();
                position.ended = Some(value);
                Ok(position)
            }
            To::Rename(_) => unreachable!("a new name is no arm"),
        }
    }

    /// Enters a state: once more, or, past its cap, not at all, by taking
    /// its arm for `@exhausted` instead. A call starts what it calls, with
    /// the counts of its states from nothing. A parallel or dynamic `for`
    /// state starts its branches, and ends at once if they all have.
    fn enter(
        &self,
        mut position: Position,
        state: &str,
        moves: &mut usize,
        exploring: bool,
    ) -> Result<Position, Refused> {
        let Some(step) = self.states.get(state) else {
            return Err(Refused {
                state: state.to_owned(),
                outcome: "unknown state".into(),
            });
        };
        position.state = state.to_owned();
        let entered = position.visits.get(state).copied().unwrap_or(0);
        if step.visits.is_some_and(|cap| entered >= cap) {
            let exhausted = Val::outcome(syntax::Head::Exhausted, Vec::new());
            return self.arms_only(position, state, exhausted, moves, exploring);
        }
        if !matches!(step.does, Does::End {}) {
            position.visits.insert(state.to_owned(), entered + 1);
        }
        match &step.does {
            Does::Call { start } => {
                let inside = format!("{state}/");
                position.visits.retain(|name, _| !name.starts_with(&inside));
                self.follow(position, start, &Bindings::new(), moves, exploring)
            }
            Does::Match(expr) => {
                if exploring {
                    return Ok(position);
                }
                let none = Bindings::new();
                let value = expr.eval(&Scope {
                    slots: &position.slots,
                    bound: &none,
                });
                self.feed(position, state, value, moves, false)
            }
            Does::Parallel(branches) => {
                position.branches = vec![BranchState::Pending; branches.len()];
                Self::settle_branches(branches, &mut position, exploring)?;
                match self.joined(&position) {
                    Some(list) => self.feed(position, state, list, moves, exploring),
                    None => {
                        let partial: Vec<Option<Val>> =
                            position.branches.iter().map(BranchState::outcome).collect();
                        if let Some((_, arm, bound)) = self.early_match_partial(state, &partial) {
                            let to = arm.to.clone();
                            position.state = state.to_owned();
                            position.branches.clear();
                            self.follow(position, &to, &bound, moves, exploring)
                        } else {
                            Ok(position)
                        }
                    }
                }
            }
            Does::ForEach(for_each) => {
                if exploring {
                    position.branches.clear();
                    return Ok(position);
                }
                let none = Bindings::new();
                let list = for_each.items.eval(&Scope {
                    slots: &position.slots,
                    bound: &none,
                });
                let Val::List(elements) = list else {
                    return Err(Refused {
                        state: state.to_owned(),
                        outcome: list.to_string(),
                    });
                };
                if elements.is_empty() {
                    position.branches.clear();
                    return self.feed(position, state, Val::List(Vec::new()), moves, false);
                }
                if for_each.sequential {
                    position.branches = vec![BranchState::Pending; elements.len()];
                    return self
                        .settle_sequential_for_each(for_each, &elements, position, state, moves);
                }
                let mut branches = Vec::with_capacity(elements.len());
                for element in elements {
                    let mut branch_slots = position.slots.clone();
                    branch_slots.insert(for_each.slot.clone(), element);
                    let started = for_each.body.start_with(branch_slots, false)?;
                    branches.push(BranchState::Active(started));
                }
                position.branches = branches;
                match self.joined(&position) {
                    Some(list) => self.feed(position, state, list, moves, false),
                    None => {
                        let partial: Vec<Option<Val>> =
                            position.branches.iter().map(BranchState::outcome).collect();
                        if let Some((_, arm, bound)) = self.early_match_partial(state, &partial) {
                            let to = arm.to.clone();
                            position.state = state.to_owned();
                            position.branches.clear();
                            self.follow(position, &to, &bound, moves, false)
                        } else {
                            Ok(position)
                        }
                    }
                }
            }
            Does::Fold(fold) => {
                if exploring {
                    position.branches.clear();
                    return Ok(position);
                }
                let none = Bindings::new();
                let list = fold.items.eval(&Scope {
                    slots: &position.slots,
                    bound: &none,
                });
                let Val::List(elements) = list else {
                    return Err(Refused {
                        state: state.to_owned(),
                        outcome: list.to_string(),
                    });
                };
                let init_val = fold.init.eval(&Scope {
                    slots: &position.slots,
                    bound: &none,
                });
                if elements.is_empty() {
                    position.branches.clear();
                    return self.feed(
                        position,
                        state,
                        Val::outcome(syntax::Head::Ok, vec![init_val]),
                        moves,
                        false,
                    );
                }
                position.branches = vec![BranchState::Pending; elements.len()];
                self.settle_fold(fold, &elements, init_val, position, state, moves)
            }
            Does::Work(_) | Does::Wait(_) | Does::Open {} | Does::End {} => Ok(position),
        }
    }

    /// Advances a sequential `ForEach` one element at a time: checks early
    /// (`!`) arms after each finished element, joins when all elements finish,
    /// or starts the next `Pending` element.
    fn settle_sequential_for_each(
        &self,
        for_each: &ForEach,
        elements: &[Val],
        mut position: Position,
        state: &str,
        moves: &mut usize,
    ) -> Result<Position, Refused> {
        loop {
            if let Some(list) = self.joined(&position) {
                position.branches.clear();
                return self.feed(position, state, list, moves, false);
            }
            let partial: Vec<Option<Val>> =
                position.branches.iter().map(BranchState::outcome).collect();
            if let Some((_, arm, bound)) = self.early_match_partial(state, &partial) {
                let to = arm.to.clone();
                position.state = state.to_owned();
                position.branches.clear();
                return self.follow(position, &to, &bound, moves, false);
            }
            if position
                .branches
                .iter()
                .any(|b| matches!(b, BranchState::Active(p) if p.ended.is_none()))
            {
                return Ok(position);
            }
            let Some(next_idx) = position
                .branches
                .iter()
                .position(|b| matches!(b, BranchState::Pending))
            else {
                return Ok(position);
            };
            *moves += 1;
            if *moves > MOVES {
                return Err(Refused {
                    state: state.to_owned(),
                    outcome: "too many internal moves".into(),
                });
            }
            let Some(element) = elements.get(next_idx).cloned() else {
                return Err(Refused {
                    state: state.to_owned(),
                    outcome: "list length changed during sequential iteration".into(),
                });
            };
            let mut branch_slots = position.slots.clone();
            branch_slots.insert(for_each.slot.clone(), element);
            let started = for_each.body.start_with(branch_slots, false)?;
            position.branches[next_idx] = BranchState::Active(started);
        }
    }

    /// Advances a stateful `Fold` one element at a time: `@ok(NEXT)` advances
    /// the accumulator into the next element, any other outcome ends the fold
    /// immediately with that outcome, and completing the last element ends
    /// with `@ok(FINAL)`.
    fn settle_fold(
        &self,
        fold: &Fold,
        elements: &[Val],
        init_val: Val,
        mut position: Position,
        state: &str,
        moves: &mut usize,
    ) -> Result<Position, Refused> {
        loop {
            let last_active =
                position
                    .branches
                    .iter()
                    .enumerate()
                    .rev()
                    .find_map(|(i, b)| match b {
                        BranchState::Active(p) => Some((i, p)),
                        _ => None,
                    });
            let (next_idx, acc) = match last_active {
                None => (0, init_val.clone()),
                Some((_, p)) if p.ended.is_none() => return Ok(position),
                Some((idx, p)) => {
                    let outcome = p.ended.clone().unwrap_or_else(Val::fail);
                    match outcome {
                        Val::Outcome {
                            head: syntax::Head::Ok,
                            mut values,
                        } if values.len() == 1 => {
                            let next_acc = values.pop().unwrap_or_else(Val::ok);
                            if idx + 1 >= position.branches.len() {
                                position.branches.clear();
                                return self.feed(
                                    position,
                                    state,
                                    Val::outcome(syntax::Head::Ok, vec![next_acc]),
                                    moves,
                                    false,
                                );
                            }
                            (idx + 1, next_acc)
                        }
                        other => {
                            position.branches.clear();
                            return self.feed(position, state, other, moves, false);
                        }
                    }
                }
            };
            *moves += 1;
            if *moves > MOVES {
                return Err(Refused {
                    state: state.to_owned(),
                    outcome: "too many internal moves".into(),
                });
            }
            let Some(element) = elements.get(next_idx).cloned() else {
                return Err(Refused {
                    state: state.to_owned(),
                    outcome: "list length changed during fold".into(),
                });
            };
            let mut branch_slots = position.slots.clone();
            branch_slots.insert(fold.slot.clone(), element);
            branch_slots.insert(fold.acc_slot.clone(), acc);
            let started = fold.body.start_with(branch_slots, false)?;
            position.branches[next_idx] = BranchState::Active(started);
        }
    }

    /// Takes an outcome of the state itself, as `@exhausted`, by its arms
    /// alone: new names are for what it calls.
    fn arms_only(
        &self,
        mut position: Position,
        state: &str,
        outcome: Val,
        moves: &mut usize,
        exploring: bool,
    ) -> Result<Position, Refused> {
        let Some(step) = self.states.get(state) else {
            return Err(Refused {
                state: state.to_owned(),
                outcome: outcome.to_string(),
            });
        };
        for arm in &step.arms {
            if let Some(bound) = first_match(&arm.patterns, &outcome) {
                let bound = with_whole(bound, &outcome);
                position.state = state.to_owned();
                return self.follow(position, &arm.to, &bound, moves, exploring);
            }
        }
        Err(Refused {
            state: state.to_owned(),
            outcome: outcome.to_string(),
        })
    }
}

/// What the first of these alternatives that matches takes.
fn first_match(patterns: &[Pat], outcome: &Val) -> Option<Bindings> {
    patterns.iter().find_map(|pattern| pattern.matches(outcome))
}

/// The values a pattern took, and the whole outcome, which a bare `^`
/// ends with.
fn with_whole(mut bound: Bindings, outcome: &Val) -> Bindings {
    bound.insert(WHOLE.to_owned(), outcome.clone());
    bound
}

/// The name under which an arm keeps the whole outcome it took.
pub(crate) const WHOLE: &str = "^";

impl Work {
    /// The work with the values of a run filled in.
    fn filled(&self, slots: &BTreeMap<String, Val>) -> Doing {
        let none = Bindings::new();
        let scope = Scope {
            slots,
            bound: &none,
        };
        let environment = |environment: &[(String, Expr)]| -> Vec<(String, String)> {
            environment
                .iter()
                .map(|(name, expr)| (name.clone(), expr.eval(&scope).text()))
                .collect()
        };
        match self {
            Work::Command {
                line,
                environment: given,
            } => Doing::Command {
                line: value::fill(line, &scope),
                environment: environment(given),
            },
            Work::Arguments {
                arguments,
                environment: given,
            } => {
                let mut filled = Vec::new();
                for argument in arguments {
                    // An element that is one list alone gives one argument
                    // for each of its elements.
                    if let [Piece::Fill(expr)] = argument.as_slice()
                        && let Val::List(list) = expr.eval(&scope)
                    {
                        filled.extend(list.iter().map(Val::text));
                        continue;
                    }
                    filled.push(value::fill(argument, &scope));
                }
                Doing::Arguments {
                    arguments: filled,
                    environment: environment(given),
                }
            }
            Work::Data(data) => Doing::Data(data.fill(&scope)),
        }
    }
}

impl Asking {
    fn filled(&self, slots: &BTreeMap<String, Val>) -> Doing {
        let none = Bindings::new();
        Doing::Wait {
            about: self.about.fill(&Scope {
                slots,
                bound: &none,
            }),
            limit: self.limit,
            answers: self.answers.clone(),
        }
    }
}
