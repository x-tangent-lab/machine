//! Expanding: from the start machine of a program, the one flat machine
//! that it is once every call is copied in where it is made, with its names
//! resolved and its types known, and what is wrong said with its file and
//! line.
//!
//! This file holds entry expansion, call-cycle detection, type and value
//! resolution, templating, and shared expansion state. Call planning lives
//! in `plan`, and compiling plans and states into `Flat` lives in `compile`.

mod compile;
mod plan;

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use std::time::Duration;

use humantime_serde::re::humantime;
use serde_json::Value;

use crate::explore::samples;
use crate::load::{Diagnostic, Name, Program, Refusals};
use crate::syntax::{
    Argument, Body, Definition, Head, Limit, Literal, MachineDefinition, Parameter, Place, Rename,
    Step as Written, Term, TypeBody, TypeDefinition, TypeExpression, TypeField,
};
use crate::types::{FieldTy, Fields, RecordTy, Shape, Space, Ty, ty_fits};
use crate::value::{Data, Expr, Pat, Piece, Reading, Val};
use crate::{Asking, BranchDep, Does, Flat, Rule, Step, To, WHOLE, Work};

/// Names that a value cannot take, since commands find values in their
/// environment.
const SYSTEM: [&str; 11] = [
    "PATH", "HOME", "SHELL", "USER", "PWD", "IFS", "LANG", "TERM", "TMPDIR", "TZ", "CDPATH",
];

impl Program {
    /// The flat machine of a machine of the entry file, with the values the
    /// run gives its parameters: one that is not given keeps the machine
    /// checkable, and no run can do it. With no name, the entry's only
    /// machine.
    pub fn flatten(
        &self,
        start: Option<&str>,
        arguments: &BTreeMap<String, Val>,
    ) -> Result<Flat, Refusals> {
        let mut expanding = Expanding::new(self);
        let _ = expanding.cycles();
        if !expanding.wrong.is_empty() {
            return Err(Refusals(expanding.wrong.into_iter().collect()));
        }
        let flat = expanding.entry(start, arguments);
        expanding.unused();
        let wrong: Vec<Diagnostic> = expanding.wrong.into_iter().collect();
        match flat {
            Some(flat) if wrong.is_empty() => Ok(flat),
            _ => Err(Refusals(wrong)),
        }
    }
}

/// A value that a part sees: how a run finds it, its type, and the
/// parameter it comes from, which is then used.
#[derive(Clone, Debug)]
struct Known {
    expr: Expr,
    ty: Ty,
    origin: Option<Origin>,
}

/// A parameter, by its file, its owner and its name.
type Origin = (usize, String, String);

/// A machine of a file, by the file and the names down to it: the
/// machines it is written inside, then its own.
pub(crate) type Node = (usize, Vec<String>);

/// The machines that each machine calls, with the state that calls.
pub(crate) type Calls = BTreeMap<Node, Vec<(Node, String)>>;

/// What a machine parameter was given.
#[derive(Clone)]
enum Given<'p> {
    /// A machine, a call, or a list, written where `scope` is.
    Term {
        term: &'p Term,
        scope: Rc<Scope<'p>>,
    },
    /// A machine written in place, with its own parameters.
    Written {
        parameters: &'p [String],
        body: &'p Term,
        scope: Rc<Scope<'p>>,
    },
    /// Nothing: a machine of the entry that the run does not give.
    Open { ends: Space },
}

/// A machine parameter in sight, with what it was given and its type.
#[derive(Clone)]
struct Taken<'p> {
    given: Given<'p>,
    takes: Vec<Ty>,
    ends: Space,
    origin: Option<Origin>,
}

/// What a part sees: the file whose names it uses, its values, its machine
/// parameters, the machines written inside the machines around it, and any
/// outcome type parameters in scope.
#[derive(Clone)]
struct Scope<'p> {
    module: usize,
    /// Who sees, for messages: a state or a machine.
    owner: String,
    values: BTreeMap<String, Known>,
    machines: BTreeMap<String, Taken<'p>>,
    inner: BTreeMap<String, Inner<'p>>,
    /// Outcome type parameters in scope as their declared `Shape::Var`s.
    declared_type_params: BTreeMap<String, Space>,
    /// Concrete call-site instantiations of outcome type parameters.
    concrete_type_params: BTreeMap<String, Space>,
}

/// A machine written inside another, with what the machine around it sees.
#[derive(Clone)]
struct Inner<'p> {
    machine: &'p MachineDefinition,
    around: Rc<Scope<'p>>,
    /// Where the ends of the machines around it go, from the innermost.
    thens: Vec<Then>,
    headers: Vec<Level>,
}

/// A machine whose ends an arm can give: its name, its header, and the
/// prefix of its states, which keeps what its ends give.
#[derive(Clone, Debug)]
struct Level {
    owner: String,
    header: Space,
    key: String,
}

/// Where the outcome of something that runs goes.
#[derive(Clone, Debug)]
enum Then {
    /// To a state that holds where it goes on.
    Feed(String),
    /// To the end of the machine, at this state.
    End(String),
    /// On to what follows with `@ok`, and anything else where `rest` says.
    Next { ok: Box<To>, rest: Box<Then> },
}

impl Then {
    /// What follows an outcome.
    fn to(&self, outcome: Expr, ends: &mut BTreeSet<String>) -> To {
        match self {
            Then::Feed(state) => To::Feed {
                state: state.clone(),
                outcome,
            },
            Then::End(state) => {
                ends.insert(state.clone());
                To::End {
                    state: state.clone(),
                    outcome,
                }
            }
            Then::Next { rest, .. } => rest.to(outcome, ends),
        }
    }

    /// The arms of something whose outcome goes on as it is.
    fn arms(&self, ends: &mut BTreeSet<String>) -> Vec<Rule> {
        let whole = || Expr::Bound(WHOLE.into());
        let mut arms = Vec::new();
        if let Then::Next { ok, .. } = self {
            arms.push(Rule {
                early: false,
                patterns: vec![Pat::Outcome {
                    head: Head::Ok,
                    fields: None,
                    bind: None,
                }],
                written: "@ok".into(),
                to: (**ok).clone(),
            });
        }
        arms.push(Rule {
            early: false,
            patterns: vec![Pat::Anything { bind: None }],
            written: "*".into(),
            to: self.to(whole(), ends),
        });
        arms
    }
}

/// One branch of a parallel plan, with an optional resolved DAG dependency gate.
struct SideItem<'p> {
    plan: Plan<'p>,
    after: Option<BranchDep>,
    after_place: Place,
}

/// A dynamic `for` or `each` comprehension plan: runtime list expression,
/// slot key for each element, source loop variable name, whether elements
/// run sequentially, and planned body.
struct ForEachPlan<'p> {
    items: Expr,
    slot: String,
    item: String,
    sequential: bool,
    body: Box<Plan<'p>>,
    place: Place,
}

/// A stateful sequential fold plan (`body each ITEM in LIST with ACC = INIT`).
struct FoldPlan<'p> {
    items: Expr,
    slot: String,
    item: String,
    init: Expr,
    acc_slot: String,
    acc: String,
    init_ty: Ty,
    state_name: String,
    body: Box<Plan<'p>>,
    module: usize,
    place: Place,
}

/// What a term runs, once parameters, machines written in place and
/// machines of one step are seen through.
enum Plan<'p> {
    Unit,
    One(Box<Run<'p>>),
    /// A plan under a named segment: an explicit `label: expr` or a one-step
    /// machine wrapping another step.
    Named {
        name: String,
        item: Option<String>,
        explicit: bool,
        place: Place,
        plan: Box<Plan<'p>>,
    },
    Side(Vec<SideItem<'p>>),
    ForEach(ForEachPlan<'p>),
    Fold(FoldPlan<'p>),
    Sequence(Vec<Plan<'p>>),
}

/// One call, planned: what it calls, with what, under which name.
struct Run<'p> {
    callee: Callee<'p>,
    /// The values and machines of the callee's parameters.
    scope: Scope<'p>,
    renames: Vec<&'p Rename>,
    name: String,
    item: Option<String>,
    /// The file and line of the call, for messages.
    module: usize,
    place: Place,
}

enum Callee<'p> {
    Machine {
        module: usize,
        machine: &'p MachineDefinition,
        /// For a machine written inside another: where its ends go past it.
        around: Option<(Vec<Then>, Vec<Level>)>,
    },
    Open {
        ends: Space,
    },
}

/// An expansion (or modular type-check) under way.
pub(crate) struct Expanding<'p> {
    program: &'p Program,
    /// Whether checking modularly (one machine at a time against callee
    /// signatures) instead of flattening call trees into concrete `Flat` states.
    pub(super) modular: bool,
    /// Cached outcome spaces of non-higher-order machines checked modularly.
    pub(super) modular_spaces: BTreeMap<(usize, String), Space>,
    /// Whether `cycles()` detected at least one recursive call cycle.
    has_cycle: bool,
    wrong: BTreeSet<Diagnostic>,
    /// The states of each flat machine under way: the innermost last.
    flats: Vec<BTreeMap<String, Step>>,
    /// Where types are being read, for messages.
    here: Place,
    /// What each machine called concretely ends with, by the prefix of its states.
    produced: BTreeMap<String, Space>,
    /// What each machine called can end with under its parameters' declared types.
    declared_produced: BTreeMap<String, Space>,
    /// Named types already checked for self-references, and those that cycle.
    checked_types: BTreeSet<(usize, usize)>,
    cyclic_types: BTreeSet<(usize, usize)>,
    /// The parameters given, and those used.
    origins: BTreeMap<Origin, Place>,
    used: BTreeSet<Origin>,
}

impl<'p> Expanding<'p> {
    fn new(program: &'p Program) -> Expanding<'p> {
        Expanding {
            program,
            modular: false,
            modular_spaces: BTreeMap::new(),
            has_cycle: false,
            wrong: BTreeSet::new(),
            flats: vec![BTreeMap::new()],
            here: Place::default(),
            produced: BTreeMap::new(),
            declared_produced: BTreeMap::new(),
            checked_types: BTreeSet::new(),
            cyclic_types: BTreeSet::new(),
            origins: BTreeMap::new(),
            used: BTreeSet::new(),
        }
    }

    pub(crate) fn new_modular(program: &'p Program) -> Expanding<'p> {
        let mut checker = Expanding::new(program);
        checker.modular = true;
        checker
    }

    pub(crate) fn set_place(&mut self, place: Place) {
        self.here = place;
    }

    pub(crate) fn has_wrong(&self) -> bool {
        !self.wrong.is_empty()
    }

    pub(crate) fn has_call_cycle(&self) -> bool {
        self.has_cycle
    }

    pub(crate) fn take_wrong(&mut self) -> BTreeSet<Diagnostic> {
        std::mem::take(&mut self.wrong)
    }

    pub(crate) fn cache_modular_space(&mut self, module: usize, name: String, space: Space) {
        self.modular_spaces.insert((module, name), space);
    }

    fn file(&self, module: usize) -> &str {
        &self.program.modules[module].file
    }

    fn refuse(&mut self, module: usize, place: Place, message: impl Into<String>) {
        let file = self.file(module).to_owned();
        self.wrong.insert(Diagnostic::at(file, place.line, message));
    }

    fn states(&mut self) -> &mut BTreeMap<String, Step> {
        self.flats.last_mut().expect("a flat machine under way")
    }

    fn keep(&mut self, name: &str, step: Step, module: usize, place: Place) {
        if self.states().contains_key(name) {
            self.refuse(module, place, format!("two states would be named `{name}`"));
        }
        self.states().insert(name.to_owned(), step);
    }

    /// Says each parameter that nothing uses.
    fn unused(&mut self) {
        let unused: Vec<(Origin, Place)> = self
            .origins
            .iter()
            .filter(|(origin, _)| !self.used.contains(*origin))
            .map(|(origin, place)| (origin.clone(), *place))
            .collect();
        for ((module, owner, name), place) in unused {
            self.refuse(module, place, format!("{name} of {owner} is never used"));
        }
    }

    // Machines that run themselves.

    /// Says each machine that runs itself, through the calls that its text
    /// makes: a machine given as a parameter is the text of its caller.
    /// Returns the call graph so modular checking can walk reachable machines
    /// in post-order without rebuilding it.
    pub(crate) fn cycles(&mut self) -> Calls {
        let mut edges: Calls = BTreeMap::new();
        let mut places: BTreeMap<Node, Place> = BTreeMap::new();
        fn walk<'q>(
            program: &'q Program,
            module: usize,
            path: Vec<String>,
            machine: &'q MachineDefinition,
            inner: &BTreeMap<String, Vec<String>>,
            edges: &mut Calls,
            places: &mut BTreeMap<Node, Place>,
        ) {
            let node = (module, path.clone());
            places.insert(node.clone(), machine.place);
            let parameters: BTreeSet<&str> =
                machine.parameters.iter().map(parameter_name).collect();
            let mut inner = inner.clone();
            if let Body::States(states) = &machine.body {
                for each in &states.inner {
                    let mut named = path.clone();
                    named.push(each.name.clone());
                    inner.insert(each.name.clone(), named);
                }
            }
            let mut called = Vec::new();
            let mut terms: Vec<(&Term, String)> = Vec::new();
            for parameter in &machine.parameters {
                if let Parameter::Machine {
                    default: Some(default),
                    ..
                } = parameter
                {
                    terms.push((default, String::new()));
                }
            }
            match &machine.body {
                Body::Step(Written::Run(term)) => terms.push((term, String::new())),
                Body::Step(_) => {}
                Body::States(states) => {
                    for state in &states.states {
                        if let Written::Run(term) = &state.step {
                            terms.push((term, state.name.clone()));
                        }
                    }
                }
            }
            while let Some((term, via)) = terms.pop() {
                match term {
                    Term::Side(each) | Term::Sequence(each) => {
                        terms.extend(each.iter().map(|term| (term, via.clone())));
                    }
                    Term::Labeled { term, .. } | Term::After { term, .. } => {
                        terms.push((term, via.clone()));
                    }
                    Term::ForEach { body, .. } | Term::Each { body, .. } => {
                        terms.push((body, via.clone()));
                    }
                    Term::Name {
                        module: module_name,
                        name,
                        arguments,
                        ..
                    } => {
                        let target = match module_name {
                            Some(module_name) => match program.modules[module]
                                .names
                                .get(module_name)
                            {
                                Some(Name::Module(theirs)) => Some((*theirs, vec![name.clone()])),
                                _ => None,
                            },
                            None if parameters.contains(name.as_str()) => None,
                            None => match inner.get(name) {
                                Some(path) => Some((module, path.clone())),
                                None => match program.modules[module].names.get(name) {
                                    Some(Name::Definition(theirs, at)) => {
                                        match &program.modules[*theirs].syntax.definitions[*at] {
                                            Definition::Machine(machine) => {
                                                Some((*theirs, vec![machine.name.clone()]))
                                            }
                                            Definition::Type(_) => None,
                                        }
                                    }
                                    _ => None,
                                },
                            },
                        };
                        if let Some(target) = target {
                            called.push((target, via.clone()));
                        }
                        for argument in arguments.iter().flatten() {
                            match argument {
                                Argument::Given(term) | Argument::Named { given: term, .. } => {
                                    terms.push((term, via.clone()));
                                }
                                Argument::Written { body, .. } => terms.push((body, via.clone())),
                                Argument::Rename(_) => {}
                            }
                        }
                    }
                    _ => {}
                }
            }
            edges.insert(node, called);
            if let Body::States(states) = &machine.body {
                for each in &states.inner {
                    let mut named = path.clone();
                    named.push(each.name.clone());
                    walk(program, module, named, each, &inner, edges, places);
                }
            }
        }
        for (module, loaded) in self.program.modules.iter().enumerate() {
            for definition in &loaded.syntax.definitions {
                if let Definition::Machine(machine) = definition {
                    walk(
                        self.program,
                        module,
                        vec![machine.name.clone()],
                        machine,
                        &BTreeMap::new(),
                        &mut edges,
                        &mut places,
                    );
                }
            }
        }
        // A depth-first search, which says each circle once, from its first
        // machine.
        let mut done: BTreeSet<Node> = BTreeSet::new();
        let nodes: Vec<Node> = edges.keys().cloned().collect();
        for start in nodes {
            let mut stack: Vec<(Node, String)> = Vec::new();
            let mut on: BTreeSet<Node> = BTreeSet::new();
            self.search(
                &start,
                String::new(),
                &edges,
                &places,
                &mut stack,
                &mut on,
                &mut done,
            );
        }
        edges
    }

    #[allow(clippy::too_many_arguments)]
    fn search(
        &mut self,
        node: &Node,
        via: String,
        edges: &Calls,
        places: &BTreeMap<Node, Place>,
        stack: &mut Vec<(Node, String)>,
        on: &mut BTreeSet<Node>,
        done: &mut BTreeSet<Node>,
    ) {
        if on.contains(node) {
            let from = stack
                .iter()
                .position(|(each, _)| each == node)
                .expect("a node on the way");
            let mut said: Vec<String> = Vec::new();
            for (index, (each, _)) in stack[from..].iter().enumerate() {
                said.push(each.1.last().cloned().unwrap_or_default());
                let next_via = stack
                    .get(from + index + 1)
                    .map_or(via.clone(), |(_, via)| via.clone());
                if !next_via.is_empty() {
                    said.push(next_via);
                }
            }
            let name = node.1.last().cloned().unwrap_or_default();
            said.push(name.clone());
            let place = places.get(node).copied().unwrap_or_default();
            self.has_cycle = true;
            self.refuse(
                node.0,
                place,
                format!("{name} runs itself: {}", said.join(", ")),
            );
            return;
        }
        if done.contains(node) {
            return;
        }
        on.insert(node.clone());
        stack.push((node.clone(), via));
        for (next, via) in edges.get(node).into_iter().flatten() {
            self.search(next, via.clone(), edges, places, stack, on, done);
        }
        stack.pop();
        on.remove(node);
        done.insert(node.clone());
    }

    // The entry.

    fn entry(&mut self, start: Option<&str>, arguments: &BTreeMap<String, Val>) -> Option<Flat> {
        let entry = self.program.entry;
        let module = &self.program.modules[entry];
        let machines: Vec<&'p MachineDefinition> = module
            .syntax
            .definitions
            .iter()
            .filter_map(|definition| match definition {
                Definition::Machine(machine) => Some(machine),
                Definition::Type(_) => None,
            })
            .collect();
        let file = module.file.clone();
        let machine = match start {
            Some(name) => machines
                .iter()
                .copied()
                .find(|machine| machine.name == name),
            None if machines.len() == 1 => Some(machines[0]),
            None => {
                self.wrong.insert(Diagnostic::in_file(
                    file,
                    "holds several machines, and nothing says which to start",
                ));
                return None;
            }
        };
        let Some(machine) = machine else {
            self.wrong.insert(Diagnostic::plain(format!(
                "no machine {} in {file}",
                start.unwrap_or_default()
            )));
            return None;
        };
        self.compile_entry(entry, machine, arguments, true).0
    }

    /// Checks one top-level machine modularly without inlining external
    /// callees, returning its modular stub `Flat` (for intra-machine
    /// termination/cap checking) and its computed outcome space.
    pub(crate) fn check_machine(
        &mut self,
        module: usize,
        machine: &'p MachineDefinition,
        arguments: &BTreeMap<String, Val>,
        is_entry_start: bool,
    ) -> (Option<Flat>, Space) {
        self.flats = vec![BTreeMap::new()];
        self.origins.clear();
        self.used.clear();
        self.produced.clear();
        self.declared_produced.clear();
        let (flat, space) = self.compile_entry(module, machine, arguments, is_entry_start);
        self.unused();
        (flat, space)
    }

    fn compile_entry(
        &mut self,
        entry: usize,
        machine: &'p MachineDefinition,
        arguments: &BTreeMap<String, Val>,
        is_entry_start: bool,
    ) -> (Option<Flat>, Space) {
        let declared_type_params = self.declared_type_params(entry, machine, None);
        let mut scope = Scope {
            module: entry,
            owner: machine.name.clone(),
            values: BTreeMap::new(),
            machines: BTreeMap::new(),
            inner: BTreeMap::new(),
            declared_type_params,
            concrete_type_params: BTreeMap::new(),
        };
        for parameter in &machine.parameters {
            match parameter {
                Parameter::Value {
                    name,
                    ty,
                    default,
                    place,
                } => {
                    self.here = *place;
                    self.value_name(entry, *place, name);
                    let ty = match ty {
                        Some(ty) => self.value_type(ty, entry, &scope.declared_type_params),
                        None => Ty::Text,
                    };
                    let origin = (entry, machine.name.clone(), name.clone());
                    self.origins.insert(origin.clone(), *place);
                    let expr = match arguments.get(name) {
                        Some(value) => match self.given_as(value, &ty) {
                            Some(value) => Expr::Known(value),
                            None => {
                                self.refuse(
                                    entry,
                                    *place,
                                    format!("{name} is a {ty}, and the run gives {value}"),
                                );
                                Expr::Missing(name.clone())
                            }
                        },
                        None => match default {
                            Some(default) => {
                                let empty = scope.clone();
                                self.value(default, &empty, *place)
                                    .map_or(Expr::Missing(name.clone()), |known| known.expr)
                            }
                            None => Expr::Missing(name.clone()),
                        },
                    };
                    scope.values.insert(
                        name.clone(),
                        Known {
                            expr,
                            ty,
                            origin: Some(origin),
                        },
                    );
                }
                Parameter::Machine {
                    name,
                    takes,
                    ends,
                    default,
                    place,
                } => {
                    self.here = *place;
                    let takes: Vec<Ty> = takes
                        .iter()
                        .map(|ty| self.value_type(ty, entry, &scope.declared_type_params))
                        .collect();
                    let ends = self.space(ends, entry, &scope.declared_type_params);
                    let origin = (entry, machine.name.clone(), name.clone());
                    self.origins.insert(origin.clone(), *place);
                    let given = match default {
                        Some(default) => Given::Term {
                            term: default,
                            scope: Rc::new(scope.clone()),
                        },
                        None => Given::Open { ends: ends.clone() },
                    };
                    scope.machines.insert(
                        name.clone(),
                        Taken {
                            given,
                            takes,
                            ends,
                            origin: Some(origin),
                        },
                    );
                }
            }
        }
        let mut ends = BTreeSet::new();
        let (start, outcome_space) = match &machine.body {
            Body::States(_) => {
                let header = match &machine.ends {
                    Some(ends) => self.space(ends, entry, &scope.declared_type_params),
                    None => {
                        self.refuse(
                            entry,
                            machine.place,
                            format!(
                                "`{}` has states, and its header says no outcomes",
                                machine.name
                            ),
                        );
                        Space::default()
                    }
                };
                let start = self.machine_states(
                    entry,
                    machine,
                    scope,
                    "",
                    vec![Then::End(String::new())],
                    vec![Level {
                        owner: machine.name.clone(),
                        header: header.clone(),
                        key: String::new(),
                    }],
                    &[],
                    &mut ends,
                );
                (start, header)
            }
            Body::Step(Written::Run(term)) => {
                let plan = self.plan(term, &scope, entry, machine.place);
                let then = Then::End("^".into());
                match plan {
                    Plan::One(run)
                        if !self.modular
                            && run.renames.is_empty()
                            && matches!(&run.callee, Callee::Machine { machine, .. } if matches!(machine.body, Body::States(_))) =>
                    {
                        let Callee::Machine {
                            module,
                            machine: called,
                            ..
                        } = run.callee
                        else {
                            unreachable!("a machine with states")
                        };
                        let header = match &called.ends {
                            Some(ends) => self.space(ends, module, &run.scope.declared_type_params),
                            None => Space::default(),
                        };
                        let start = self.machine_states(
                            module,
                            called,
                            run.scope,
                            "",
                            vec![Then::End(String::new())],
                            vec![Level {
                                owner: run.name.clone(),
                                header: header.clone(),
                                key: String::new(),
                            }],
                            &[],
                            &mut ends,
                        );
                        (start, header)
                    }
                    Plan::Side(_) => {
                        let (does, space) = self.parallel(plan, "", entry, machine.place);
                        let mut step = plain(does);
                        if self.modular && !is_entry_start {
                            step.arms = then.arms(&mut ends);
                        }
                        self.keep(&machine.name, step, entry, machine.place);
                        (Some(machine.name.clone()), space)
                    }
                    Plan::ForEach(fe) => {
                        let (does, space) = self.for_each(fe, entry, machine.place);
                        if let Some(header) = &machine.ends {
                            let header = self.space(header, entry, &scope.declared_type_params);
                            if let Some(outside) = space.outside(&header).first() {
                                self.refuse(
                                    entry,
                                    machine.place,
                                    format!(
                                        "{} can end with {outside}, which its header does not list",
                                        machine.name
                                    ),
                                );
                            }
                        }
                        let mut step = plain(does);
                        step.arms = then.arms(&mut ends);
                        self.keep(&machine.name, step, entry, machine.place);
                        (Some(machine.name.clone()), space)
                    }
                    Plan::Fold(fold) => {
                        let (does, space) = self.fold(fold, entry, machine.place);
                        if let Some(header) = &machine.ends {
                            let header = self.space(header, entry, &scope.declared_type_params);
                            if let Some(outside) = space.outside(&header).first() {
                                self.refuse(
                                    entry,
                                    machine.place,
                                    format!(
                                        "{} can end with {outside}, which its header does not list",
                                        machine.name
                                    ),
                                );
                            }
                        }
                        let mut step = plain(does);
                        step.arms = then.arms(&mut ends);
                        self.keep(&machine.name, step, entry, machine.place);
                        let space = match &machine.ends {
                            Some(header) => self.space(header, entry, &scope.declared_type_params),
                            None => space,
                        };
                        (Some(machine.name.clone()), space)
                    }
                    plan => {
                        let (to, space) =
                            self.compile(plan, "", &then, &[], entry, machine.place, &mut ends);
                        if let Some(header) = &machine.ends {
                            let header = self.space(header, entry, &scope.declared_type_params);
                            if let Some(outside) = space.outside(&header).first() {
                                self.refuse(
                                    entry,
                                    machine.place,
                                    format!(
                                        "{} can end with {outside}, which its header does not list",
                                        machine.name
                                    ),
                                );
                            }
                        }
                        let start = self.started(to, &machine.name, entry, machine.place);
                        let space = match &machine.ends {
                            Some(header) => self.space(header, entry, &scope.declared_type_params),
                            None => space,
                        };
                        (start, space)
                    }
                }
            }
            Body::Step(written) => {
                let then = Then::End("^".into());
                let (does, space, missing_limit) =
                    self.work(written, &scope, &machine.name, entry, machine.place);
                if let Some(header) = &machine.ends {
                    let header = self.space(header, entry, &scope.declared_type_params);
                    if let Some(outside) = space.outside(&header).first() {
                        self.refuse(
                            entry,
                            machine.place,
                            format!(
                                "{} can end with {outside}, which its header does not list",
                                machine.name
                            ),
                        );
                    }
                }
                let arms = then.arms(&mut ends);
                let mut step = plain(does);
                if let Some(name) = missing_limit {
                    step.missing.insert(name);
                }
                step.arms = arms;
                if !self.modular {
                    step.samples = samples(&space, &[], &step.arms);
                }
                self.keep(&machine.name, step, entry, machine.place);
                let space = match &machine.ends {
                    Some(header) => self.space(header, entry, &scope.declared_type_params),
                    None => space,
                };
                (Some(machine.name.clone()), space)
            }
        };
        for end in ends {
            self.keep(&end, plain(Does::End {}), entry, machine.place);
        }
        let Some(start) = start else {
            return (None, outcome_space);
        };
        let states = self.flats.pop().expect("the flat machine of the entry");
        (
            Some(Flat {
                machine: machine.name.clone(),
                item: None,
                start,
                states,
            }),
            outcome_space,
        )
    }

    /// The name of the state where a run starts, for what a term starts.
    fn started(&mut self, to: To, name: &str, module: usize, place: Place) -> Option<String> {
        match to {
            To::Enter { state, binds } if binds.is_empty() => Some(state),
            to => {
                let step = plain(Does::Call { start: to });
                self.keep(name, step, module, place);
                Some(name.to_owned())
            }
        }
    }

    // Types.

    fn type_definition(
        &self,
        name: &str,
        module: usize,
    ) -> Option<(usize, usize, &'p TypeDefinition)> {
        match self.program.modules[module].names.get(name)? {
            Name::Definition(theirs, at) => {
                match &self.program.modules[*theirs].syntax.definitions[*at] {
                    Definition::Type(ty) => Some((*theirs, *at, ty)),
                    Definition::Machine(_) => None,
                }
            }
            Name::Module(_) => None,
        }
    }

    /// Checks that a named type does not refer to itself through any chain of
    /// record fields or outcome aliases. Returns whether it is cyclic.
    pub(crate) fn check_type_cycle(&mut self, module: usize, index: usize) -> bool {
        if self.checked_types.contains(&(module, index)) {
            return self.cyclic_types.contains(&(module, index));
        }
        fn walk(
            expanding: &mut Expanding,
            module: usize,
            index: usize,
            visiting: &mut BTreeSet<(usize, usize)>,
        ) -> bool {
            let key = (module, index);
            if expanding.checked_types.contains(&key) {
                return expanding.cyclic_types.contains(&key);
            }
            let Definition::Type(def) =
                &expanding.program.modules[module].syntax.definitions[index]
            else {
                return false;
            };
            if !visiting.insert(key) {
                expanding.cyclic_types.insert(key);
                expanding.refuse(
                    module,
                    def.place,
                    format!("`{}` refers to itself", def.name),
                );
                return true;
            }
            let mut refs = Vec::new();
            match &def.body {
                TypeBody::Record(fields) => {
                    for field in fields {
                        collect_type_refs(&field.ty, &mut refs);
                    }
                }
                TypeBody::Outcomes(outcomes) => collect_type_refs(outcomes, &mut refs),
            }
            let mut cyclic = false;
            for name in refs {
                if let Some((theirs, at, _)) = expanding.type_definition(&name, module)
                    && walk(expanding, theirs, at, visiting)
                {
                    cyclic = true;
                }
            }
            visiting.remove(&key);
            expanding.checked_types.insert(key);
            if cyclic {
                expanding.cyclic_types.insert(key);
            }
            cyclic
        }
        let mut visiting = BTreeSet::new();
        walk(self, module, index, &mut visiting)
    }

    /// Resolves the outcome type parameters declared on `machine`, inheriting
    /// any from `around` (for inner machines).
    fn declared_type_params(
        &mut self,
        module: usize,
        machine: &MachineDefinition,
        around: Option<&Scope<'p>>,
    ) -> BTreeMap<String, Space> {
        let mut params = around
            .map(|scope| scope.declared_type_params.clone())
            .unwrap_or_default();
        if machine.type_parameters.is_empty() {
            return params;
        }
        let empty = BTreeMap::new();
        for tp in &machine.type_parameters {
            self.here = tp.place;
            if tp.name == "Text" || tp.name == "Number" {
                self.refuse(
                    module,
                    tp.place,
                    format!("`{}` is a built-in type, not a type parameter", tp.name),
                );
                continue;
            }
            if self.type_definition(&tp.name, module).is_some() {
                self.refuse(
                    module,
                    tp.place,
                    format!("`{}` is already a type in this file", tp.name),
                );
                continue;
            }
            if params.contains_key(&tp.name) {
                self.refuse(
                    module,
                    tp.place,
                    format!("`{}` is already a type parameter in sight", tp.name),
                );
                continue;
            }
            let bound = match &tp.bound {
                Some(expr) => self.space(expr, module, &empty),
                None => Space::anything(),
            };
            if !machine_uses_type_param(machine, &tp.name) {
                self.refuse(
                    module,
                    tp.place,
                    format!("{} of {} is never used", tp.name, machine.name),
                );
            }
            params.insert(
                tp.name.clone(),
                Space::of(vec![Space::var(&tp.name, bound)]),
            );
        }
        params
    }

    fn is_outcome_type(
        &self,
        ty: &TypeExpression,
        module: usize,
        type_params: &BTreeMap<String, Space>,
    ) -> bool {
        match ty {
            TypeExpression::Text | TypeExpression::Number => false,
            TypeExpression::Outcome { .. } | TypeExpression::Union(_) => true,
            TypeExpression::Named(name) => {
                type_params.contains_key(name)
                    || matches!(
                        self.type_definition(name, module),
                        Some((_, _, def)) if matches!(def.body, TypeBody::Outcomes(_))
                    )
            }
            TypeExpression::List(each) => {
                each.len() != 1 || self.is_outcome_type(&each[0], module, type_params)
            }
        }
    }

    pub(crate) fn value_type(
        &mut self,
        ty: &TypeExpression,
        module: usize,
        type_params: &BTreeMap<String, Space>,
    ) -> Ty {
        match ty {
            TypeExpression::Text => Ty::Text,
            TypeExpression::Number => Ty::Number,
            TypeExpression::Named(name) => {
                if let Some(space) = type_params.get(name) {
                    return Ty::Out(space.clone());
                }
                match self.type_definition(name, module) {
                    Some((theirs, at, def)) => match &def.body {
                        TypeBody::Record(_) => {
                            self.check_type_cycle(theirs, at);
                            Ty::Record(RecordTy::defined(theirs, at, def.name.clone()))
                        }
                        TypeBody::Outcomes(outcomes) => {
                            if self.check_type_cycle(theirs, at) {
                                Ty::Any
                            } else {
                                Ty::Out(self.space(outcomes, theirs, &BTreeMap::new()))
                            }
                        }
                    },
                    None => {
                        self.refuse(module, self.here, format!("no type `{name}`"));
                        Ty::Any
                    }
                }
            }
            TypeExpression::List(each)
                if each.len() == 1 && !self.is_outcome_type(&each[0], module, type_params) =>
            {
                Ty::List(Box::new(self.value_type(&each[0], module, type_params)))
            }
            other => Ty::Out(self.space(other, module, type_params)),
        }
    }

    /// The outcomes that a type says.
    pub(crate) fn space(
        &mut self,
        ty: &TypeExpression,
        module: usize,
        type_params: &BTreeMap<String, Space>,
    ) -> Space {
        let mut space = Space::default();
        match ty {
            TypeExpression::Union(each) => {
                for ty in each {
                    space.extend(self.space(ty, module, type_params));
                }
            }
            TypeExpression::Outcome { head, fields } => {
                let fields = match fields {
                    None => Fields::Exact(Vec::new()),
                    Some(fields) if fields.contains(&TypeField::Rest) => Fields::Any,
                    Some(fields) => Fields::Exact(
                        fields
                            .iter()
                            .map(|field| match field {
                                TypeField::Type(ty) => {
                                    FieldTy::Ty(self.value_type(ty, module, type_params))
                                }
                                TypeField::Literal(literal) => {
                                    FieldTy::Literal(literal_value(literal))
                                }
                                TypeField::Rest => unreachable!("a rest is handled above"),
                            })
                            .collect(),
                    ),
                };
                space.add(Shape::Outcome {
                    head: head.clone(),
                    fields,
                });
            }
            TypeExpression::List(each) => {
                let each: Vec<Space> = each
                    .iter()
                    .map(|ty| self.space(ty, module, type_params))
                    .collect();
                if each.len() == 1 {
                    space.add(Space::list_of(each.into_iter().next().expect("one")));
                } else {
                    space.add(Shape::List {
                        elements: each,
                        after: Vec::new(),
                    });
                }
            }
            TypeExpression::Named(name) => {
                if let Some(bound_var) = type_params.get(name) {
                    space.extend(bound_var.clone());
                    return space;
                }
                match self.type_definition(name, module) {
                    Some((theirs, at, def)) => match &def.body {
                        TypeBody::Outcomes(outcomes) => {
                            if !self.check_type_cycle(theirs, at) {
                                space.extend(self.space(outcomes, theirs, &BTreeMap::new()));
                            }
                        }
                        TypeBody::Record(_) => {
                            self.refuse(
                                module,
                                self.here,
                                format!("`{name}` is no type of outcomes"),
                            );
                        }
                    },
                    None => {
                        self.refuse(
                            module,
                            self.here,
                            format!("`{name}` is no type of outcomes"),
                        );
                    }
                }
            }
            TypeExpression::Text | TypeExpression::Number => {
                self.refuse(
                    module,
                    self.here,
                    "a value's type stands where outcomes are expected",
                );
            }
        }
        space
    }

    /// How a run reads a value as this type.
    fn reading(&mut self, ty: &Ty) -> Reading {
        match ty {
            Ty::Text => Reading::Text,
            Ty::Number => Reading::Number,
            Ty::List(each) => Reading::List(Box::new(self.reading(each))),
            Ty::Record(record) => {
                let Some((theirs, at)) = record.id else {
                    return Reading::Record {
                        ty: record.name.clone(),
                        fields: Vec::new(),
                    };
                };
                if self.check_type_cycle(theirs, at) {
                    return Reading::Any;
                }
                let fields = self.record_fields_by_id(theirs, at);
                let read = fields
                    .into_iter()
                    .map(|(name, field_ty)| (name, self.reading(&field_ty)))
                    .collect();
                Reading::Record {
                    ty: record.name.clone(),
                    fields: read,
                }
            }
            Ty::Out(_) | Ty::Any => Reading::Any,
        }
    }

    /// The fields of a resolved record type, by its canonical `(module, index)`.
    fn record_fields_by_id(&mut self, module: usize, index: usize) -> Vec<(String, Ty)> {
        let Definition::Type(def) = &self.program.modules[module].syntax.definitions[index] else {
            return Vec::new();
        };
        let TypeBody::Record(fields) = &def.body else {
            return Vec::new();
        };
        if self.check_type_cycle(module, index) {
            return Vec::new();
        }
        fields
            .iter()
            .map(|field| {
                (
                    field.name.clone(),
                    self.value_type(&field.ty, module, &BTreeMap::new()),
                )
            })
            .collect()
    }

    /// The fields of a record type, resolved directly from its canonical identity.
    fn record_fields_of(&mut self, record: &RecordTy, module: usize) -> Vec<(String, Ty)> {
        match record.id {
            Some((theirs, at)) => self.record_fields_by_id(theirs, at),
            None => self
                .record_fields(&record.name, module)
                .map(|(_, fields)| fields)
                .unwrap_or_default(),
        }
    }

    /// The identity and fields of a record type named in `module`.
    fn record_fields(
        &mut self,
        name: &str,
        module: usize,
    ) -> Option<(RecordTy, Vec<(String, Ty)>)> {
        let (theirs, at, def) = self.type_definition(name, module)?;
        if !matches!(def.body, TypeBody::Record(_)) {
            return None;
        }
        let fields = self.record_fields_by_id(theirs, at);
        Some((RecordTy::defined(theirs, at, def.name.clone()), fields))
    }

    // Values.

    /// Checks that a value's name is not one the system uses.
    fn value_name(&mut self, module: usize, place: Place, name: &str) {
        if SYSTEM.contains(&name) || name.starts_with("LC_") || name.starts_with("MACHINE_") {
            self.refuse(
                module,
                place,
                format!("{name} is a name the system uses: values cannot take it"),
            );
        }
    }

    /// A value that a part sees, by its name, which is then used.
    fn seen(&mut self, scope: &Scope, name: &str) -> Option<Known> {
        let known = scope.values.get(name)?.clone();
        if let Some(origin) = &known.origin {
            self.used.insert(origin.clone());
        }
        Some(known)
    }

    /// The value of a term, where a value is expected.
    fn value(&mut self, term: &Term, scope: &Scope, place: Place) -> Option<Known> {
        let module = scope.module;
        match term {
            Term::Text(text) => {
                let pieces = self.template(text, scope, place, false)?;
                Some(Known {
                    expr: Expr::Text(pieces).folded(),
                    ty: Ty::Text,
                    origin: None,
                })
            }
            Term::Number(number) => Some(Known {
                expr: Expr::Known(Val::Number(*number)),
                ty: Ty::Number,
                origin: None,
            }),
            Term::Name {
                module: None,
                name,
                arguments: None,
                ..
            } => Some(Known {
                expr: Expr::Known(Val::Text(name.clone())),
                ty: Ty::Text,
                origin: None,
            }),
            Term::Value { name, field, place } => {
                let Some(known) = self.seen(scope, name) else {
                    self.refuse(
                        module,
                        *place,
                        format!("{name} is no value that {} sees", scope.owner),
                    );
                    return None;
                };
                let Some(field) = field else {
                    return Some(known);
                };
                let Ty::Record(record) = &known.ty else {
                    self.refuse(
                        module,
                        *place,
                        format!("{name} is no record: it has no field {field}"),
                    );
                    return None;
                };
                let fields = self.record_fields_of(record, module);
                let Some((_, ty)) = fields.iter().find(|(name, _)| name == field) else {
                    let names: Vec<&str> = fields.iter().map(|(name, _)| name.as_str()).collect();
                    self.refuse(
                        module,
                        *place,
                        format!(
                            "{record} has no field `{field}`: it has {}",
                            names.join(" and ")
                        ),
                    );
                    return None;
                };
                Some(Known {
                    expr: Expr::Field(Box::new(known.expr), field.clone()).folded(),
                    ty: ty.clone(),
                    origin: None,
                })
            }
            Term::Record {
                ty,
                arguments,
                place,
            } => {
                let Some((record, fields)) = self.record_fields(ty, module) else {
                    self.refuse(module, *place, format!("no type `{ty}`"));
                    return None;
                };
                let mut given: BTreeMap<String, Expr> = BTreeMap::new();
                let mut position = 0;
                for argument in arguments {
                    let (field, term) = match argument {
                        Argument::Given(term) => {
                            let Some((field, _)) = fields.get(position) else {
                                self.refuse(
                                    module,
                                    *place,
                                    format!("{ty} has {} fields", fields.len()),
                                );
                                return None;
                            };
                            position += 1;
                            (field.clone(), term)
                        }
                        Argument::Named { name, given } => (name.clone(), given),
                        _ => {
                            self.refuse(module, *place, format!("a record takes values: {ty}(…)"));
                            return None;
                        }
                    };
                    let Some((_, field_ty)) = fields.iter().find(|(name, _)| *name == field) else {
                        self.refuse(module, *place, format!("{ty} has no field `{field}`"));
                        return None;
                    };
                    let field_ty = field_ty.clone();
                    let known = self.value(term, scope, *place)?;
                    if !ty_fits(&known.ty, &field_ty) {
                        self.refuse(
                            module,
                            *place,
                            format!(
                                "{field} of {ty} is a {field_ty}, and this is a {}",
                                known.ty
                            ),
                        );
                    }
                    given.insert(field, known.expr);
                }
                for (field, _) in &fields {
                    if !given.contains_key(field) {
                        self.refuse(module, *place, format!("{ty} needs {field}"));
                    }
                }
                Some(Known {
                    expr: Expr::Record {
                        ty: record.name.clone(),
                        fields: fields
                            .iter()
                            .filter_map(|(field, _)| {
                                Some((field.clone(), given.get(field)?.clone()))
                            })
                            .collect(),
                    }
                    .folded(),
                    ty: Ty::Record(record),
                    origin: None,
                })
            }
            Term::Item { name, .. } => {
                self.refuse(
                    module,
                    place,
                    format!("the item {name} stands where one value is expected"),
                );
                None
            }
            _ => {
                self.refuse(module, place, "a value is expected here");
                None
            }
        }
    }

    /// Text with `{{NAME}}` in it, as pieces: in a command line, `{{!NAME}}`
    /// pastes a value, and `{{NAME}}` alone is refused.
    fn template(
        &mut self,
        text: &str,
        scope: &Scope,
        place: Place,
        command: bool,
    ) -> Option<Vec<Piece>> {
        let module = scope.module;
        let mut pieces = Vec::new();
        let mut plain = String::new();
        let mut rest = text;
        let mut fine = true;
        while let Some(at) = rest.find("{{") {
            plain.push_str(&rest[..at]);
            let after = &rest[at + 2..];
            if let Some(more) = after.strip_prefix("{{") {
                plain.push_str("{{");
                rest = more;
                continue;
            }
            let pasted = after.starts_with('!');
            let named = if pasted { &after[1..] } else { after };
            let end = named
                .find(|one: char| !(one.is_ascii_alphanumeric() || one == '_' || one == '.'))
                .unwrap_or(named.len());
            let written = &named[..end];
            let is_value = written
                .chars()
                .next()
                .is_some_and(|first| first.is_ascii_uppercase())
                && !written
                    .split('.')
                    .next()
                    .unwrap_or_default()
                    .chars()
                    .any(|one| one.is_ascii_lowercase());
            if !is_value || !named[end..].starts_with("}}") {
                plain.push_str("{{");
                rest = after;
                continue;
            }
            let (name, field) = match written.split_once('.') {
                Some((name, field)) => (name, Some(field.to_owned())),
                None => (written, None),
            };
            if command && !pasted {
                self.refuse(
                    module,
                    place,
                    format!("{{{{{written}}}}} in a command line: use \"${name}\", or {{{{!{name}}}}} to paste it as shell code"),
                );
                fine = false;
            } else if pasted && !command {
                self.refuse(
                    module,
                    place,
                    format!("{{{{!{written}}}}} pastes into a command line only"),
                );
                fine = false;
            } else {
                let term = Term::Value {
                    name: name.to_owned(),
                    field,
                    place,
                };
                match self.value(&term, scope, place) {
                    Some(known) => {
                        if matches!(known.ty, Ty::Record(_) | Ty::Out(_)) {
                            let example = match &known.ty {
                                Ty::Record(record) => self
                                    .record_fields_of(record, module)
                                    .first()
                                    .map(|(field, _)| format!(", as {{{{{name}.{field}}}}}"))
                                    .unwrap_or_default(),
                                _ => String::new(),
                            };
                            self.refuse(
                                module,
                                place,
                                format!("{{{{{written}}}}} is a record: name a field{example}"),
                            );
                            fine = false;
                        }
                        if !plain.is_empty() {
                            pieces.push(Piece::Text(std::mem::take(&mut plain)));
                        }
                        pieces.push(Piece::Fill(known.expr));
                    }
                    None => fine = false,
                }
            }
            rest = &named[end + 2..];
        }
        plain.push_str(rest);
        if !plain.is_empty() {
            pieces.push(Piece::Text(plain));
        }
        fine.then_some(pieces)
    }

    fn data(&mut self, data: &Value, scope: &Scope, place: Place) -> Option<Data> {
        Some(match data {
            Value::String(text) => {
                if let Some((name, field)) = standalone_fill(text) {
                    let term = Term::Value { name, field, place };
                    let known = self.value(&term, scope, place)?;
                    Data::Value(known.expr)
                } else {
                    Data::Text(self.template(text, scope, place, false)?)
                }
            }
            Value::Array(list) => Data::List(
                list.iter()
                    .map(|data| self.data(data, scope, place))
                    .collect::<Option<_>>()?,
            ),
            Value::Object(object) => Data::Object(
                object
                    .iter()
                    .map(|(key, data)| Some((key.clone(), self.data(data, scope, place)?)))
                    .collect::<Option<_>>()?,
            ),
            other => Data::Other(other.clone()),
        })
    }

    /// A value the run gives a parameter of the entry, validated and converted
    /// to its declared type (including lists and records read from JSON).
    fn given_as(&mut self, value: &Val, ty: &Ty) -> Option<Val> {
        match (ty, value) {
            (Ty::Number, Val::Number(_)) | (Ty::Text, Val::Text(_)) => Some(value.clone()),
            (Ty::Number, Val::Text(text)) => text.trim().parse().ok().map(Val::Number),
            (Ty::Text, Val::Number(number)) => Some(Val::Text(number.to_string())),
            (Ty::Any, value) => Some(value.clone()),
            (ty, value) => self.reading(ty).read(value),
        }
    }

    /// The environment of a command: the text, numbers and lists a state
    /// sees.
    fn environment(&mut self, scope: &Scope) -> Vec<(String, Expr)> {
        let names: Vec<String> = scope.values.keys().cloned().collect();
        let mut environment = Vec::new();
        for name in names {
            let known = &scope.values[&name];
            if matches!(known.ty, Ty::Record(_) | Ty::Out(_)) {
                continue;
            }
            environment.push((name.clone(), known.expr.clone()));
        }
        environment
    }

    /// Marks each value that the text of a command line reads from its
    /// environment as used.
    fn environment_used(&mut self, line: &str, scope: &Scope, place: Place) {
        let mut records = Vec::new();
        for (name, known) in &scope.values {
            if !reads_env_var(line, name) {
                continue;
            }
            if let Some(origin) = &known.origin {
                self.used.insert(origin.clone());
            }
            if let Ty::Record(record) = &known.ty {
                records.push((name.clone(), record.clone()));
            }
        }
        for (name, record) in records {
            let fields = self.record_fields_of(&record, scope.module);
            let fields: Vec<String> = fields
                .iter()
                .map(|(field, _)| format!("{name}.{field}"))
                .collect();
            self.refuse(
                scope.module,
                place,
                format!(
                    "{name} is a record: give its fields, as {}",
                    fields.join(" or ")
                ),
            );
        }
    }

    // Work.

    /// Resolves a literal or parameter-driven time limit, returning
    /// `(resolved_duration, optional_missing_param_name)`.
    fn resolve_limit(
        &mut self,
        limit: &Limit,
        scope: &Scope,
        module: usize,
        place: Place,
    ) -> (Option<Duration>, Option<String>) {
        match limit {
            Limit::Duration(duration) => {
                if duration.is_zero() {
                    self.refuse(module, place, "a time limit must be greater than zero");
                    (None, None)
                } else {
                    (Some(*duration), None)
                }
            }
            Limit::Value(value) => match self.seen(scope, value) {
                Some(Known {
                    expr: Expr::Known(Val::Text(text)),
                    ..
                }) => match humantime::parse_duration(text.trim()) {
                    Ok(duration) if !duration.is_zero() => (Some(duration), None),
                    Ok(_) => {
                        self.refuse(
                            module,
                            place,
                            format!("{value}: a time limit must be greater than zero"),
                        );
                        (None, None)
                    }
                    Err(_) => {
                        self.refuse(
                            module,
                            place,
                            format!("{value}: `{text}` is not a length of time"),
                        );
                        (None, None)
                    }
                },
                Some(Known {
                    expr: Expr::Missing(missing_name),
                    ty: Ty::Text | Ty::Any,
                    ..
                }) => (None, Some(missing_name)),
                Some(Known {
                    expr: Expr::Slot(_),
                    ..
                })
                | None => {
                    self.refuse(
                        module,
                        place,
                        format!(
                            "{value}: a time limit takes a parameter of its machine, known when the file loads"
                        ),
                    );
                    (None, None)
                }
                Some(_) => {
                    self.refuse(
                        module,
                        place,
                        format!("{value}: a time limit is a length of time, as \"10m\""),
                    );
                    (None, None)
                }
            },
        }
    }

    /// The work of a state, or of a machine of one step, what it ends with,
    /// and any missing parameter named as its wait limit.
    fn work(
        &mut self,
        step: &'p Written,
        scope: &Scope<'p>,
        name: &str,
        module: usize,
        place: Place,
    ) -> (Does, Space, Option<String>) {
        let empty = || {
            Does::Work(Work::Arguments {
                arguments: Vec::new(),
                environment: Vec::new(),
            })
        };
        match step {
            Written::Command(line) => {
                self.environment_used(line, scope, place);
                let pieces = self.template(line, scope, place, true).unwrap_or_default();
                let environment = self.environment(scope);
                (
                    Does::Work(Work::Command {
                        line: pieces,
                        environment,
                    }),
                    Space::command(),
                    None,
                )
            }
            Written::Arguments(arguments) => {
                let mut each = Vec::new();
                for argument in arguments {
                    each.push(
                        self.template(argument, scope, place, false)
                            .unwrap_or_default(),
                    );
                }
                let environment = self.environment(scope);
                (
                    Does::Work(Work::Arguments {
                        arguments: each,
                        environment,
                    }),
                    Space::command(),
                    None,
                )
            }
            Written::Data(data) => {
                let data = self
                    .data(data, scope, place)
                    .unwrap_or(Data::Other(Value::Null));
                (
                    Does::Work(Work::Data(data)),
                    Space::of(vec![Shape::Anything]),
                    None,
                )
            }
            Written::Wait { about, limit } => {
                let about = self
                    .data(about, scope, place)
                    .unwrap_or(Data::Other(Value::Null));
                let (limit, missing_limit) = match limit {
                    Some(limit) => self.resolve_limit(limit, scope, module, place),
                    None => (None, None),
                };
                (
                    Does::Wait(Asking {
                        about,
                        limit,
                        answers: Vec::new(),
                    }),
                    Space::wait(),
                    missing_limit,
                )
            }
            Written::Run(_) => {
                self.refuse(module, place, format!("`{name}` runs no work"));
                (empty(), Space::default(), None)
            }
            Written::Match(_) => {
                self.refuse(
                    module,
                    place,
                    format!("`{name}` uses `match`, which needs arms in a state"),
                );
                (empty(), Space::default(), None)
            }
        }
    }
}

/// A step that does this, and nothing else yet.
fn plain(does: Does) -> Step {
    let missing = missing(&does);
    Step {
        does,
        renames: Vec::new(),
        arms: Vec::new(),
        visits: None,
        limit: None,
        within: Vec::new(),
        missing,
        samples: Vec::new(),
    }
}

/// Whether shell text reads a value from its environment, as `$NAME` or
/// `${NAME}`.
fn reads_env_var(text: &str, name: &str) -> bool {
    let plain = format!("${name}");
    let braced = format!("${{{name}}}");
    text.match_indices(&plain).any(|(at, _)| {
        let after = text[at + plain.len()..].chars().next();
        !after.is_some_and(|one| one.is_ascii_alphanumeric() || one == '_')
    }) || text.contains(&braced)
}

/// The names that a step's work uses and that no run is given.
fn missing(does: &Does) -> BTreeSet<String> {
    let mut missing = BTreeSet::new();
    match does {
        Does::Work(Work::Command { line, environment }) => {
            for piece in line {
                if let Piece::Fill(expr) = piece {
                    expr.missing(&mut missing);
                }
            }
            // A value that the line reads from its environment.
            for (name, expr) in environment {
                let used = line.iter().any(|piece| match piece {
                    Piece::Text(text) => reads_env_var(text, name),
                    Piece::Fill(_) => false,
                });
                if used {
                    expr.missing(&mut missing);
                }
            }
        }
        Does::Work(Work::Arguments { arguments, .. }) => {
            for piece in arguments.iter().flatten() {
                if let Piece::Fill(expr) = piece {
                    expr.missing(&mut missing);
                }
            }
        }
        Does::Work(Work::Data(data)) => data.missing(&mut missing),
        Does::Wait(asking) => asking.about.missing(&mut missing),
        Does::ForEach(for_each) => for_each.items.missing(&mut missing),
        Does::Fold(fold) => {
            fold.items.missing(&mut missing);
            fold.init.missing(&mut missing);
        }
        Does::Match(expr) => expr.missing(&mut missing),
        _ => {}
    }
    missing
}

fn parameter_name(parameter: &Parameter) -> &str {
    match parameter {
        Parameter::Value { name, .. } | Parameter::Machine { name, .. } => name,
    }
}

fn has_machine_params(machine: &MachineDefinition) -> bool {
    machine
        .parameters
        .iter()
        .any(|parameter| matches!(parameter, Parameter::Machine { .. }))
}

fn collect_type_refs(ty: &TypeExpression, into: &mut Vec<String>) {
    match ty {
        TypeExpression::Named(name) => into.push(name.clone()),
        TypeExpression::List(each) | TypeExpression::Union(each) => {
            for item in each {
                collect_type_refs(item, into);
            }
        }
        TypeExpression::Outcome {
            fields: Some(fields),
            ..
        } => {
            for field in fields {
                if let TypeField::Type(ty) = field {
                    collect_type_refs(ty, into);
                }
            }
        }
        TypeExpression::Text
        | TypeExpression::Number
        | TypeExpression::Outcome { fields: None, .. } => {}
    }
}

fn machine_uses_type_param(machine: &MachineDefinition, name: &str) -> bool {
    let mut refs = Vec::new();
    for parameter in &machine.parameters {
        match parameter {
            Parameter::Value { ty: Some(ty), .. } => collect_type_refs(ty, &mut refs),
            Parameter::Value { ty: None, .. } => {}
            Parameter::Machine { takes, ends, .. } => {
                for ty in takes {
                    collect_type_refs(ty, &mut refs);
                }
                collect_type_refs(ends, &mut refs);
            }
        }
    }
    if let Some(ends) = &machine.ends {
        collect_type_refs(ends, &mut refs);
    }
    if let Body::States(body) = &machine.body {
        for state in &body.states {
            for parameter in &state.parameters {
                if let Parameter::Value { ty: Some(ty), .. } = parameter {
                    collect_type_refs(ty, &mut refs);
                }
            }
        }
        for inner in &body.inner {
            if machine_uses_type_param(inner, name) {
                return true;
            }
        }
    }
    refs.iter().any(|r| r == name)
}

fn literal_value(literal: &Literal) -> Val {
    match literal {
        Literal::Word(word) => Val::Text(word.clone()),
        Literal::Number(number) => Val::Number(*number),
        Literal::Text(text) => Val::Text(text.clone()),
    }
}

/// Extracts `(NAME, field)` when `text` is solely `"{{NAME}}"` or
/// `"{{NAME.field}}"` (not escaped `{{{{…}}}}` and with no surrounding text).
fn standalone_fill(text: &str) -> Option<(String, Option<String>)> {
    let inner = text.strip_prefix("{{")?.strip_suffix("}}")?;
    if inner.is_empty()
        || inner.starts_with('{')
        || !inner
            .chars()
            .all(|one| one.is_ascii_alphanumeric() || one == '_' || one == '.')
    {
        return None;
    }
    let first = inner.chars().next()?;
    let head = inner.split('.').next().unwrap_or_default();
    if !first.is_ascii_uppercase() || head.chars().any(|one| one.is_ascii_lowercase()) {
        return None;
    }
    match inner.split_once('.') {
        Some((name, field)) => Some((name.to_owned(), Some(field.to_owned()))),
        None => Some((inner.to_owned(), None)),
    }
}

/// A type, with its article, for messages.
fn a_ty(ty: &Ty) -> String {
    match ty {
        Ty::Text => "text".into(),
        ty => format!("a {ty}"),
    }
}
