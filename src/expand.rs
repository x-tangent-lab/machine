//! Expanding: from the start machine of a program, the one flat machine
//! that it is once every call is copied in where it is made, with its names
//! resolved and its types known, and what is wrong said with its file and
//! line.
//!
//! A call is planned first: what it calls, once its parameters, the
//! machines written in place and the machines of one step are seen
//! through, with its items. Then it is compiled: a state that holds where
//! its outcome goes, and the states of what it calls, under its name.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use serde_json::Value;

use crate::load::{Name, Program, Refusals};
use crate::syntax::{
    Argument, Body, Cap, Definition, Ending, Head, Literal, MachineDefinition, Parameter, Pattern,
    PatternField, Place, Rename, StateDefinition, Step as Written, Target, Term, TypeBody,
    TypeDefinition, TypeExpression, TypeField,
};
use crate::types::{
    FieldTy, Fields, RecordTy, Shape, Space, Ty, TypedPat, ty_fits, unify_ty, value_ty,
};
use crate::value::{Data, Expr, Pat, PatField, Piece, Reading, Val, head_name};
use crate::{Asking, Call, Does, Flat, Rule, Step, To, WHOLE, Work};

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
        expanding.cycles();
        if !expanding.wrong.is_empty() {
            return Err(Refusals(expanding.wrong.into_iter().collect()));
        }
        let flat = expanding.entry(start, arguments);
        expanding.unused();
        let wrong: Vec<String> = expanding.wrong.into_iter().collect();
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
type Node = (usize, Vec<String>);

/// The machines that each machine calls, with the state that calls.
type Calls = BTreeMap<Node, Vec<(Node, String)>>;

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
/// parameters, and the machines written inside the machines around it.
#[derive(Clone)]
struct Scope<'p> {
    module: usize,
    /// Who sees, for messages: a state or a machine.
    owner: String,
    values: BTreeMap<String, Known>,
    machines: BTreeMap<String, Taken<'p>>,
    inner: BTreeMap<String, Inner<'p>>,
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
            patterns: vec![Pat::Anything { bind: None }],
            written: "*".into(),
            to: self.to(whole(), ends),
        });
        arms
    }
}

/// What a term runs, once parameters, machines written in place and
/// machines of one step are seen through.
enum Plan<'p> {
    Unit,
    One(Box<Run<'p>>),
    Side(Vec<Plan<'p>>),
    Sequence(Vec<Plan<'p>>),
}

/// One call, planned: what it calls, with what, under which name.
struct Run<'p> {
    callee: Callee<'p>,
    /// The values and machines of the callee's parameters.
    scope: Scope<'p>,
    renames: Vec<&'p Rename>,
    /// The prefix of its names, then its own name, as `check/all-checks/`
    /// and `all`.
    prefix: String,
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

/// An expansion under way.
struct Expanding<'p> {
    program: &'p Program,
    wrong: BTreeSet<String>,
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

    fn file(&self, module: usize) -> &str {
        &self.program.modules[module].file
    }

    fn refuse(&mut self, module: usize, place: Place, message: impl Into<String>) {
        let file = self.file(module).to_owned();
        self.wrong
            .insert(format!("{file}:{}: {}", place.line, message.into()));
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
    fn cycles(&mut self) {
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
                self.wrong.insert(format!(
                    "{file}: holds several machines, and nothing says which to start"
                ));
                return None;
            }
        };
        let Some(machine) = machine else {
            self.wrong.insert(format!(
                "no machine {} in {file}",
                start.unwrap_or_default()
            ));
            return None;
        };
        let mut scope = Scope {
            module: entry,
            owner: machine.name.clone(),
            values: BTreeMap::new(),
            machines: BTreeMap::new(),
            inner: BTreeMap::new(),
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
                        Some(ty) => self.value_type(ty, entry),
                        None => Ty::Text,
                    };
                    let origin = (entry, machine.name.clone(), name.clone());
                    self.origins.insert(origin.clone(), *place);
                    let expr = match arguments.get(name) {
                        Some(value) => match given_as(value, &ty) {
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
                    let takes: Vec<Ty> =
                        takes.iter().map(|ty| self.value_type(ty, entry)).collect();
                    let ends = self.space(ends, entry);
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
        let start = match &machine.body {
            Body::States(_) => {
                let header = match &machine.ends {
                    Some(ends) => self.space(ends, entry),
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
                self.machine_states(
                    entry,
                    machine,
                    scope,
                    "",
                    vec![Then::End(String::new())],
                    vec![Level {
                        owner: machine.name.clone(),
                        header,
                        key: String::new(),
                    }],
                    &[],
                    &mut ends,
                )
            }
            Body::Step(Written::Run(term)) => {
                let plan = self.plan(term, &scope, "", entry, machine.place);
                let then = Then::End("^".into());
                match plan {
                    Plan::One(run)
                        if run.renames.is_empty()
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
                            Some(ends) => self.space(ends, module),
                            None => Space::default(),
                        };
                        self.machine_states(
                            module,
                            called,
                            run.scope,
                            "",
                            vec![Then::End(String::new())],
                            vec![Level {
                                owner: run.name.clone(),
                                header,
                                key: String::new(),
                            }],
                            &[],
                            &mut ends,
                        )
                    }
                    Plan::Side(_) => {
                        let (does, _) = self.parallel(plan, "", entry, machine.place);
                        let step = plain(does);
                        self.keep(&machine.name, step, entry, machine.place);
                        Some(machine.name.clone())
                    }
                    plan => {
                        let (to, _) =
                            self.compile(plan, &then, &[], entry, machine.place, &mut ends);
                        self.started(to, &machine.name, entry, machine.place)
                    }
                }
            }
            Body::Step(written) => {
                let then = Then::End("^".into());
                let (does, space) = self.work(written, &scope, &machine.name, entry, machine.place);
                let arms = then.arms(&mut ends);
                let mut step = plain(does);
                step.arms = arms;
                step.samples = samples(&space, &[], &step.arms);
                self.keep(&machine.name, step, entry, machine.place);
                Some(machine.name.clone())
            }
        };
        for end in ends {
            self.keep(&end, plain(Does::End {}), entry, machine.place);
        }
        let start = start?;
        let states = self.flats.pop().expect("the flat machine of the entry");
        Some(Flat {
            machine: machine.name.clone(),
            item: None,
            start,
            states,
        })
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
    fn check_type_cycle(&mut self, module: usize, index: usize) -> bool {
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

    fn value_type(&mut self, ty: &TypeExpression, module: usize) -> Ty {
        match ty {
            TypeExpression::Text => Ty::Text,
            TypeExpression::Number => Ty::Number,
            TypeExpression::Named(name) => match self.type_definition(name, module) {
                Some((theirs, at, def)) => match &def.body {
                    TypeBody::Record(_) => {
                        self.check_type_cycle(theirs, at);
                        Ty::Record(RecordTy::defined(theirs, at, def.name.clone()))
                    }
                    TypeBody::Outcomes(outcomes) => {
                        if self.check_type_cycle(theirs, at) {
                            Ty::Any
                        } else {
                            Ty::Out(self.space(outcomes, theirs))
                        }
                    }
                },
                None => {
                    self.refuse(module, self.here, format!("no type `{name}`"));
                    Ty::Any
                }
            },
            TypeExpression::List(each) if each.len() == 1 && is_value_type(&each[0]) => {
                Ty::List(Box::new(self.value_type(&each[0], module)))
            }
            other => Ty::Out(self.space(other, module)),
        }
    }

    /// The outcomes that a type says.
    fn space(&mut self, ty: &TypeExpression, module: usize) -> Space {
        let mut space = Space::default();
        match ty {
            TypeExpression::Union(each) => {
                for ty in each {
                    space.extend(self.space(ty, module));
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
                                TypeField::Type(ty) => FieldTy::Ty(self.value_type(ty, module)),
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
                let each: Vec<Space> = each.iter().map(|ty| self.space(ty, module)).collect();
                if each.len() == 1 {
                    space.add(Shape::ListOf(Box::new(
                        each.into_iter().next().expect("one"),
                    )));
                } else {
                    space.add(Shape::List(each));
                }
            }
            TypeExpression::Named(name) => match self.type_definition(name, module) {
                Some((theirs, at, def)) => match &def.body {
                    TypeBody::Outcomes(outcomes) => {
                        if !self.check_type_cycle(theirs, at) {
                            space.extend(self.space(outcomes, theirs));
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
            },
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
            .map(|field| (field.name.clone(), self.value_type(&field.ty, module)))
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
            Value::String(text) => Data::Text(self.template(text, scope, place, false)?),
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

    /// The work of a state, or of a machine of one step, and what it ends
    /// with.
    fn work(
        &mut self,
        step: &'p Written,
        scope: &Scope<'p>,
        name: &str,
        module: usize,
        place: Place,
    ) -> (Does, Space) {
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
                )
            }
            Written::Data(data) => {
                let data = self
                    .data(data, scope, place)
                    .unwrap_or(Data::Other(Value::Null));
                (
                    Does::Work(Work::Data(data)),
                    Space::of(vec![Shape::Anything]),
                )
            }
            Written::Wait { about, limit } => {
                let about = self
                    .data(about, scope, place)
                    .unwrap_or(Data::Other(Value::Null));
                (
                    Does::Wait(Asking {
                        about,
                        limit: *limit,
                        answers: Vec::new(),
                    }),
                    Space::wait(),
                )
            }
            Written::Run(_) => {
                self.refuse(module, place, format!("`{name}` runs no work"));
                (empty(), Space::default())
            }
        }
    }

    // Plans.

    /// Resolves the machine a name calls, where a scope is.
    fn resolve(
        &mut self,
        scope: &Scope<'p>,
        module_name: Option<&str>,
        name: &str,
        place: Place,
    ) -> Option<Resolved<'p>> {
        let module = scope.module;
        if let Some(module_name) = module_name {
            let Some(Name::Module(theirs)) =
                self.program.modules[module].names.get(module_name).copied()
            else {
                self.refuse(
                    module,
                    place,
                    format!("{module_name} is no module that this file imports"),
                );
                return None;
            };
            return match self.definition(theirs, name) {
                Some(machine) => Some(Resolved::Machine(theirs, machine)),
                None => {
                    let file = self.file(theirs).to_owned();
                    self.refuse(module, place, format!("{file} has no machine `{name}`"));
                    None
                }
            };
        }
        if let Some(taken) = scope.machines.get(name) {
            let taken = taken.clone();
            if let Some(origin) = &taken.origin {
                self.used.insert(origin.clone());
            }
            return Some(Resolved::Parameter(taken));
        }
        if let Some(inner) = scope.inner.get(name) {
            return Some(Resolved::Inner(inner.clone()));
        }
        match self.program.modules[module].names.get(name).copied() {
            Some(Name::Definition(theirs, at)) => {
                match &self.program.modules[theirs].syntax.definitions[at] {
                    Definition::Machine(machine) => Some(Resolved::Machine(theirs, machine)),
                    Definition::Type(_) => {
                        self.refuse(module, place, format!("`{name}` is a type, not a machine"));
                        None
                    }
                }
            }
            Some(Name::Module(_)) => {
                self.refuse(
                    module,
                    place,
                    format!("`{name}` is a module: name one of its machines, as {name}.…"),
                );
                None
            }
            None => {
                self.refuse(module, place, format!("no machine `{name}`"));
                None
            }
        }
    }

    fn definition(&self, module: usize, name: &str) -> Option<&'p MachineDefinition> {
        self.program.modules[module]
            .syntax
            .definitions
            .iter()
            .find_map(|definition| match definition {
                Definition::Machine(machine) if machine.name == name => Some(machine),
                _ => None,
            })
    }

    /// Plans what a term runs, where a scope is, with its names under a
    /// prefix.
    fn plan(
        &mut self,
        term: &'p Term,
        scope: &Scope<'p>,
        prefix: &str,
        module: usize,
        place: Place,
    ) -> Plan<'p> {
        match term {
            Term::Unit => Plan::Unit,
            Term::Side(each) => {
                let mut plans = Vec::new();
                for term in each {
                    match self.plan(term, scope, prefix, module, place) {
                        Plan::Side(inner) => plans.extend(inner),
                        plan => plans.push(plan),
                    }
                }
                Plan::Side(plans)
            }
            Term::Sequence(each) => {
                let mut plans = Vec::new();
                for term in each {
                    match self.plan(term, scope, prefix, module, place) {
                        Plan::Sequence(inner) => plans.extend(inner),
                        plan => plans.push(plan),
                    }
                }
                Plan::Sequence(plans)
            }
            Term::Name {
                module: module_name,
                name,
                arguments,
                place,
            } => {
                let arguments: &'p [Argument] = arguments.as_deref().unwrap_or(&[]);
                self.plan_call(
                    scope,
                    module_name.as_deref(),
                    name,
                    arguments,
                    prefix,
                    *place,
                )
            }
            other => {
                let shown = match other {
                    Term::Text(_) => "text",
                    Term::Number(_) => "a number",
                    Term::Value { .. } => "a value",
                    Term::Item { .. } => "an item",
                    _ => "a record",
                };
                self.refuse(
                    module,
                    place,
                    format!("{shown} stands where a machine is expected"),
                );
                Plan::Unit
            }
        }
    }

    /// Plans a call, by the name of what it calls.
    fn plan_call(
        &mut self,
        scope: &Scope<'p>,
        module_name: Option<&str>,
        name: &str,
        arguments: &'p [Argument],
        prefix: &str,
        place: Place,
    ) -> Plan<'p> {
        let module = scope.module;
        let Some(resolved) = self.resolve(scope, module_name, name, place) else {
            return Plan::Unit;
        };
        match resolved {
            Resolved::Parameter(taken) => {
                match &taken.given {
                    Given::Open { ends } => {
                        let callee_scope = Scope {
                            module,
                            owner: name.to_owned(),
                            values: BTreeMap::new(),
                            machines: BTreeMap::new(),
                            inner: BTreeMap::new(),
                        };
                        let renames = arguments
                            .iter()
                            .filter_map(|argument| match argument {
                                Argument::Rename(rename) => Some(rename),
                                _ => None,
                            })
                            .collect();
                        Plan::One(Box::new(Run {
                            callee: Callee::Open { ends: ends.clone() },
                            scope: callee_scope,
                            renames,
                            prefix: prefix.to_owned(),
                            name: name.to_owned(),
                            item: None,
                            module,
                            place,
                        }))
                    }
                    Given::Term {
                        term,
                        scope: theirs,
                    } => {
                        let values =
                            self.positional_values(arguments, scope, &taken.takes, name, place);
                        match term {
                            Term::Name {
                                module: their_module,
                                name: their_name,
                                arguments: their_arguments,
                                place: their_place,
                            } if their_arguments.is_none() && !values.is_empty() => {
                                // A machine given by its name takes the values
                                // the parameter is given.
                                let theirs = (**theirs).clone();
                                self.plan_given(
                                    &theirs,
                                    their_module.as_deref(),
                                    their_name,
                                    values,
                                    prefix,
                                    *their_place,
                                )
                            }
                            term => {
                                if !values.is_empty() {
                                    self.refuse(module, place, format!("{name} is given values, and what it stands for takes none"));
                                }
                                let theirs = (**theirs).clone();
                                self.plan(term, &theirs, prefix, theirs.module, place)
                            }
                        }
                    }
                    Given::Written {
                        parameters,
                        body,
                        scope: theirs,
                    } => {
                        let values =
                            self.positional_values(arguments, scope, &taken.takes, name, place);
                        let mut inside = (**theirs).clone();
                        if parameters.len() != values.len() {
                            self.refuse(
                                module,
                                place,
                                format!(
                                    "{name} takes {} values: this machine takes {}",
                                    values.len(),
                                    parameters.len()
                                ),
                            );
                        }
                        for (parameter, known) in parameters.iter().zip(values) {
                            if inside.values.contains_key(parameter) {
                                self.refuse(
                                    module,
                                    place,
                                    format!(
                                        "{parameter} is already a value that this machine sees"
                                    ),
                                );
                            }
                            inside.values.insert(
                                parameter.clone(),
                                Known {
                                    origin: None,
                                    ..known
                                },
                            );
                        }
                        self.plan(body, &inside, prefix, inside.module, place)
                    }
                }
            }
            Resolved::Inner(inner) => {
                let around = Some((inner.thens.clone(), inner.headers.clone()));
                self.plan_machine(
                    scope,
                    module,
                    inner.machine,
                    name,
                    Some(inner.around),
                    around,
                    arguments,
                    prefix,
                    place,
                )
            }
            Resolved::Machine(theirs, machine) => self.plan_machine(
                scope, theirs, machine, name, None, None, arguments, prefix, place,
            ),
        }
    }

    /// The values a machine parameter is given by position, checked against
    /// the types the parameter names.
    fn positional_values(
        &mut self,
        arguments: &'p [Argument],
        scope: &Scope<'p>,
        takes: &[Ty],
        name: &str,
        place: Place,
    ) -> Vec<Known> {
        let module = scope.module;
        let mut values = Vec::new();
        for argument in arguments {
            match argument {
                Argument::Given(term) => {
                    if let Some(known) = self.value(term, scope, place) {
                        values.push(known);
                    }
                }
                _ => self.refuse(
                    module,
                    place,
                    format!("{name} takes values by position only"),
                ),
            }
        }
        if values.len() != takes.len() {
            self.refuse(
                module,
                place,
                format!(
                    "{name} takes {} values, and is given {}",
                    takes.len(),
                    values.len()
                ),
            );
        }
        for (known, ty) in values.iter().zip(takes) {
            if !ty_fits(&known.ty, ty) {
                self.refuse(
                    module,
                    place,
                    format!("{name} takes a {ty}, and is given {}", a_ty(&known.ty)),
                );
            }
        }
        values
    }

    /// Plans a machine given by its name, with the values it is given.
    fn plan_given(
        &mut self,
        scope: &Scope<'p>,
        module_name: Option<&str>,
        name: &str,
        values: Vec<Known>,
        prefix: &str,
        place: Place,
    ) -> Plan<'p> {
        let module = scope.module;
        let Some(resolved) = self.resolve(scope, module_name, name, place) else {
            return Plan::Unit;
        };
        let (theirs, machine, around) = match resolved {
            Resolved::Machine(theirs, machine) => (theirs, machine, None),
            Resolved::Inner(inner) => (module, inner.machine, Some(inner.around)),
            Resolved::Parameter(_) => {
                self.refuse(
                    module,
                    place,
                    format!("{name} is a parameter, given to a parameter"),
                );
                return Plan::Unit;
            }
        };
        let mut callee = self.callee_scope(theirs, machine, around);
        let mut values = values.into_iter();
        for parameter in &machine.parameters {
            match parameter {
                Parameter::Value {
                    name: parameter,
                    ty,
                    default,
                    place,
                } => {
                    let ty = match ty {
                        Some(ty) => self.value_type(ty, theirs),
                        None => Ty::Text,
                    };
                    let known = match values.next() {
                        Some(known) => {
                            if !ty_fits(&known.ty, &ty) {
                                self.refuse(
                                    module,
                                    *place,
                                    format!(
                                        "{parameter} of {} is a {ty}, and is given {}",
                                        machine.name,
                                        a_ty(&known.ty)
                                    ),
                                );
                            }
                            known.expr
                        }
                        None => match default {
                            Some(default) => {
                                let empty = callee.clone();
                                self.value(default, &empty, *place)
                                    .map_or(Expr::Missing(parameter.clone()), |known| known.expr)
                            }
                            None => {
                                self.refuse(
                                    module,
                                    *place,
                                    format!("{} needs {parameter}", machine.name),
                                );
                                Expr::Missing(parameter.clone())
                            }
                        },
                    };
                    let origin = (theirs, machine.name.clone(), parameter.clone());
                    self.origins.insert(origin.clone(), *place);
                    callee.values.insert(
                        parameter.clone(),
                        Known {
                            expr: known,
                            ty,
                            origin: Some(origin),
                        },
                    );
                }
                Parameter::Machine {
                    name: parameter,
                    takes,
                    ends,
                    default: Some(default),
                    place,
                } => {
                    self.here = *place;
                    let takes: Vec<Ty> =
                        takes.iter().map(|ty| self.value_type(ty, theirs)).collect();
                    let ends = self.space(ends, theirs);
                    let origin = (theirs, machine.name.clone(), parameter.clone());
                    self.origins.insert(origin.clone(), *place);
                    let taken = Given::Term {
                        term: default,
                        scope: Rc::new(callee.clone()),
                    };
                    self.fits(&taken, &takes, &ends, parameter, theirs, *place);
                    callee.machines.insert(
                        parameter.clone(),
                        Taken {
                            given: taken,
                            takes,
                            ends,
                            origin: Some(origin),
                        },
                    );
                }
                Parameter::Machine {
                    name: parameter,
                    place,
                    ..
                } => {
                    self.refuse(
                        theirs,
                        *place,
                        format!(
                            "{parameter} of {} is a machine, which a parameter does not give",
                            machine.name
                        ),
                    );
                }
            }
        }
        self.plan_body(
            callee,
            theirs,
            machine,
            name,
            None,
            Vec::new(),
            prefix,
            None,
            module,
            place,
        )
    }

    /// The scope of a machine called: its file, and what the machine around
    /// it sees for one written inside another.
    fn callee_scope(
        &self,
        module: usize,
        machine: &'p MachineDefinition,
        around: Option<Rc<Scope<'p>>>,
    ) -> Scope<'p> {
        match around {
            Some(around) => Scope {
                owner: machine.name.clone(),
                ..(*around).clone()
            },
            None => Scope {
                module,
                owner: machine.name.clone(),
                values: BTreeMap::new(),
                machines: BTreeMap::new(),
                inner: BTreeMap::new(),
            },
        }
    }

    /// Plans a call of a machine of a file, with its arguments.
    #[allow(clippy::too_many_arguments)]
    fn plan_machine(
        &mut self,
        caller: &Scope<'p>,
        module: usize,
        machine: &'p MachineDefinition,
        called: &str,
        around_scope: Option<Rc<Scope<'p>>>,
        around: Option<(Vec<Then>, Vec<Level>)>,
        arguments: &'p [Argument],
        prefix: &str,
        place: Place,
    ) -> Plan<'p> {
        let mut callee = self.callee_scope(module, machine, around_scope);
        let Some((items, renames)) =
            self.arguments(caller, &mut callee, module, machine, arguments, place)
        else {
            return Plan::Unit;
        };
        if items.is_empty() {
            return self.plan_body(
                callee,
                module,
                machine,
                called,
                around,
                renames,
                prefix,
                None,
                caller.module,
                place,
            );
        }
        // One run for each combination of items, the first argument
        // changing slowest.
        let side = items.iter().all(|(_, _, side)| *side);
        let sequence = items.iter().all(|(_, _, side)| !*side);
        if !side && !sequence {
            self.refuse(
                caller.module,
                place,
                "items side by side and items one after the other, in one call",
            );
        }
        let mut combinations: Vec<Vec<(String, String, Val)>> = vec![Vec::new()];
        for (parameter, each, _) in &items {
            let mut more = Vec::new();
            for combination in &combinations {
                for (item, value) in each {
                    let mut combination = combination.clone();
                    combination.push((parameter.clone(), item.clone(), value.clone()));
                    more.push(combination);
                }
            }
            combinations = more;
        }
        let mut plans = Vec::new();
        for combination in combinations {
            let mut scope = callee.clone();
            let mut item = Vec::new();
            for (parameter, name, value) in combination {
                item.push(name);
                if let Some(known) = scope.values.get_mut(&parameter) {
                    known.expr = Expr::Known(value);
                }
            }
            plans.push(self.plan_body(
                scope,
                module,
                machine,
                called,
                around.clone(),
                renames.clone(),
                prefix,
                Some(item.join("/")),
                caller.module,
                place,
            ));
        }
        if side {
            Plan::Side(plans)
        } else {
            Plan::Sequence(plans)
        }
    }

    /// Plans the body of a machine called, whose parameters are given.
    #[allow(clippy::too_many_arguments)]
    fn plan_body(
        &mut self,
        callee: Scope<'p>,
        module: usize,
        machine: &'p MachineDefinition,
        called: &str,
        around: Option<(Vec<Then>, Vec<Level>)>,
        renames: Vec<&'p Rename>,
        prefix: &str,
        item: Option<String>,
        caller: usize,
        place: Place,
    ) -> Plan<'p> {
        if let Body::Step(Written::Run(term)) = &machine.body {
            // A machine of one step that runs machines adds its name.
            let named = match &item {
                Some(item) => format!("{prefix}{called}/{item}/"),
                None => format!("{prefix}{called}/"),
            };
            let plan = self.plan(term, &callee, &named, module, machine.place);
            if !renames.is_empty() {
                self.refuse(caller, place, format!("new names for {}, a machine of one step that runs machines: give them where it calls", machine.name));
            }
            return plan;
        }
        Plan::One(Box::new(Run {
            callee: Callee::Machine {
                module,
                machine,
                around,
            },
            scope: callee,
            renames,
            prefix: prefix.to_owned(),
            name: called.to_owned(),
            item,
            module: caller,
            place,
        }))
    }

    /// Gives a machine called its arguments, with Python's rules: by
    /// position, then by name, defaults for the rest. Returns its items and
    /// its new names.
    #[allow(clippy::type_complexity)]
    fn arguments(
        &mut self,
        caller: &Scope<'p>,
        callee: &mut Scope<'p>,
        module: usize,
        machine: &'p MachineDefinition,
        arguments: &'p [Argument],
        place: Place,
    ) -> Option<(Vec<(String, Vec<(String, Val)>, bool)>, Vec<&'p Rename>)> {
        let here = caller.module;
        let mut given: BTreeMap<String, &'p Argument> = BTreeMap::new();
        let mut renames = Vec::new();
        let mut position = 0;
        let mut named = false;
        for argument in arguments {
            match argument {
                Argument::Given(_) => {
                    if named {
                        self.refuse(here, place, "a positional argument after a named one");
                        return None;
                    }
                    let Some(parameter) = machine.parameters.get(position) else {
                        self.refuse(
                            here,
                            place,
                            format!(
                                "{} takes {} arguments",
                                machine.name,
                                machine.parameters.len()
                            ),
                        );
                        return None;
                    };
                    position += 1;
                    given.insert(parameter_name(parameter).to_owned(), argument);
                }
                Argument::Named { name, .. } | Argument::Written { name, .. } => {
                    named = true;
                    if !machine
                        .parameters
                        .iter()
                        .any(|parameter| parameter_name(parameter) == name)
                    {
                        self.refuse(
                            here,
                            place,
                            format!("{} has no parameter {name}", machine.name),
                        );
                        return None;
                    }
                    if given.insert(name.clone(), argument).is_some() {
                        self.refuse(
                            here,
                            place,
                            format!("{name} of {} is given twice", machine.name),
                        );
                        return None;
                    }
                }
                Argument::Rename(rename) => renames.push(rename),
            }
        }
        let mut items = Vec::new();
        for parameter in &machine.parameters {
            match parameter {
                Parameter::Value {
                    name,
                    ty,
                    default,
                    place: defined,
                } => {
                    self.here = *defined;
                    self.value_name(module, *defined, name);
                    let ty = match ty {
                        Some(ty) => self.value_type(ty, module),
                        None => Ty::Text,
                    };
                    let origin = (module, machine.name.clone(), name.clone());
                    self.origins.insert(origin.clone(), *defined);
                    let expr = match given.get(name) {
                        Some(Argument::Given(term) | Argument::Named { given: term, .. }) => {
                            if let Some(each) = items_of(term) {
                                let side = matches!(term, Term::Side(_));
                                let mut names = BTreeSet::new();
                                for (item, _) in &each {
                                    if !names.insert(item.clone()) {
                                        self.refuse(
                                            here,
                                            place,
                                            format!("two items {item} in {name}"),
                                        );
                                    }
                                }
                                let values = each
                                    .into_iter()
                                    .map(|(item, text)| (item, Val::Text(text)))
                                    .collect();
                                items.push((name.clone(), values, side));
                                Expr::Missing(name.clone())
                            } else {
                                let known = self.value(term, caller, place)?;
                                if !ty_fits(&known.ty, &ty) {
                                    let shown = shown_term(term);
                                    self.refuse(
                                        here,
                                        place,
                                        format!(
                                            "{name} of {} is {}, and {shown} is {}",
                                            machine.name,
                                            a_ty(&ty),
                                            a_ty(&known.ty)
                                        ),
                                    );
                                }
                                known.expr
                            }
                        }
                        Some(_) => {
                            self.refuse(
                                here,
                                place,
                                format!(
                                    "{name} of {} is a value, and is given a machine",
                                    machine.name
                                ),
                            );
                            return None;
                        }
                        None => match default {
                            Some(default) => {
                                let scope = callee.clone();
                                self.value(default, &scope, *defined)?.expr
                            }
                            None => {
                                self.refuse(
                                    here,
                                    place,
                                    format!(
                                        "{} needs {name}, which this call does not give",
                                        machine.name
                                    ),
                                );
                                return None;
                            }
                        },
                    };
                    if callee.values.contains_key(name) {
                        self.refuse(
                            module,
                            *defined,
                            format!("{name} is already a value that {} sees", machine.name),
                        );
                    }
                    callee.values.insert(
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
                    place: defined,
                } => {
                    self.here = *defined;
                    let takes: Vec<Ty> =
                        takes.iter().map(|ty| self.value_type(ty, module)).collect();
                    let ends = self.space(ends, module);
                    let origin = (module, machine.name.clone(), name.clone());
                    self.origins.insert(origin.clone(), *defined);
                    let taken = match given.get(name) {
                        Some(Argument::Given(term) | Argument::Named { given: term, .. }) => {
                            Given::Term {
                                term,
                                scope: Rc::new(caller.clone()),
                            }
                        }
                        Some(Argument::Written {
                            parameters, body, ..
                        }) => Given::Written {
                            parameters,
                            body,
                            scope: Rc::new(caller.clone()),
                        },
                        Some(Argument::Rename(_)) => unreachable!("a new name is no argument"),
                        None => match default {
                            Some(default) => Given::Term {
                                term: default,
                                scope: Rc::new(callee.clone()),
                            },
                            None => {
                                self.refuse(
                                    here,
                                    place,
                                    format!(
                                        "{} needs {name}, which this call does not give",
                                        machine.name
                                    ),
                                );
                                return None;
                            }
                        },
                    };
                    self.fits(&taken, &takes, &ends, name, here, place);
                    callee.machines.insert(
                        name.clone(),
                        Taken {
                            given: taken,
                            takes,
                            ends,
                            origin: Some(origin),
                        },
                    );
                }
            }
        }
        Some((items, renames))
    }

    /// Checks that a machine given fits the parameter it is given for.
    fn fits(
        &mut self,
        given: &Given<'p>,
        takes: &[Ty],
        ends: &Space,
        name: &str,
        module: usize,
        place: Place,
    ) {
        let (space, shown) = match given {
            Given::Term { term, scope } => {
                let scope = (**scope).clone();
                let values: Vec<Known> = takes
                    .iter()
                    .map(|ty| Known {
                        expr: Expr::Missing("?".into()),
                        ty: ty.clone(),
                        origin: None,
                    })
                    .collect();
                let plan = match term {
                    Term::Name {
                        module: their_module,
                        name: their_name,
                        arguments: None,
                        place,
                    } if !values.is_empty() => self.plan_given(
                        &scope,
                        their_module.as_deref(),
                        their_name,
                        values,
                        "?/",
                        *place,
                    ),
                    term => self.plan(term, &scope, "?/", scope.module, place),
                };
                (self.plan_space(&plan), shown_term(term))
            }
            Given::Written {
                parameters,
                body,
                scope,
            } => {
                if parameters.len() != takes.len() {
                    let types: Vec<String> = takes.iter().map(Ty::to_string).collect();
                    self.refuse(
                        module,
                        place,
                        format!(
                            "{name} takes ({}): this machine takes {} values",
                            types.join(", "),
                            parameters.len()
                        ),
                    );
                }
                let mut inside = (**scope).clone();
                for (parameter, ty) in parameters.iter().zip(takes) {
                    inside.values.insert(
                        parameter.clone(),
                        Known {
                            expr: Expr::Missing(parameter.clone()),
                            ty: ty.clone(),
                            origin: None,
                        },
                    );
                }
                let plan = self.plan(body, &inside, "?/", inside.module, place);
                (self.plan_space(&plan), name.to_owned())
            }
            Given::Open { .. } => return,
        };
        if let Some(outside) = space.outside(ends).first() {
            self.refuse(
                module,
                place,
                format!("{shown} can end with {outside}, which {name} does not take"),
            );
        }
    }

    /// The outcomes that a plan can end with.
    fn plan_space(&mut self, plan: &Plan<'p>) -> Space {
        match plan {
            Plan::Unit => Space::ok(),
            Plan::One(run) => {
                let space = match &run.callee {
                    Callee::Machine {
                        module, machine, ..
                    } if has_machine_params(machine)
                        && matches!(&machine.body, Body::States(body) if body.inner.is_empty()) =>
                    {
                        self.specialize_space(*module, machine, &run.scope)
                            .unwrap_or_else(|| self.callee_space(run))
                    }
                    _ => self.callee_space(run),
                };
                self.renames(&run.renames, &space, run.module, run.place, &run.name)
                    .1
            }
            Plan::Side(plans) => Space::of(vec![Shape::List(
                plans.iter().map(|plan| self.plan_space(plan)).collect(),
            )]),
            Plan::Sequence(plans) => {
                let mut space = Space::default();
                for (index, plan) in plans.iter().enumerate() {
                    let each = self.plan_space(plan);
                    if index + 1 == plans.len() {
                        space.extend(each);
                    } else {
                        let ok = Pat::Outcome {
                            head: Head::Ok,
                            fields: None,
                            bind: None,
                        };
                        space.extend(each.minus(&ok));
                    }
                }
                space
            }
        }
    }

    /// Computes the specialized outcome space of a higher-order machine with
    /// states for a specific call's scope, without emitting states or altering
    /// usage tracking.
    fn specialize_space(
        &mut self,
        module: usize,
        machine: &'p MachineDefinition,
        scope: &Scope<'p>,
    ) -> Option<Space> {
        let Body::States(body) = &machine.body else {
            return None;
        };
        let saved_used = self.used.clone();
        let saved_origins = self.origins.clone();
        let saved_wrong = self.wrong.clone();
        let mut produced = Space::default();
        for state in &body.states {
            let mut seen = scope.clone();
            seen.owner = state.name.clone();
            for parameter in &state.parameters {
                if let Parameter::Value { name, ty, .. } = parameter {
                    let ty = match ty {
                        Some(ty) => self.value_type(ty, module),
                        None => Ty::Text,
                    };
                    seen.values.insert(
                        name.clone(),
                        Known {
                            expr: Expr::Missing(name.clone()),
                            ty,
                            origin: None,
                        },
                    );
                }
            }
            let mut left = match &state.step {
                Written::Run(term) => {
                    let plan = self.plan(term, &seen, "?/", module, state.place);
                    self.plan_space(&plan)
                }
                Written::Command(_) | Written::Arguments(_) => Space::command(),
                Written::Wait { .. } => Space::wait(),
                Written::Data(_) => Space::of(vec![Shape::Anything]),
            };
            if state.cap.is_some() {
                left.add(Space::outcome(Head::Exhausted, Vec::new()));
            }
            for arm in state.arms.iter().chain(&body.shared) {
                self.here = arm.place;
                let compiled: Vec<(Pat, BTreeMap<String, Ty>)> = arm
                    .patterns
                    .iter()
                    .map(|pattern| {
                        let mut names = BTreeSet::new();
                        let mut typed = BTreeMap::new();
                        let pat = self.pattern(pattern, module, &mut names, &mut typed);
                        (pat, typed)
                    })
                    .collect();
                let reachable = compiled
                    .iter()
                    .any(|(pat, typed)| left.may_typed(&TypedPat { pat, types: typed }));
                if !reachable {
                    continue;
                }
                let mut matched = Space::default();
                let mut bound: BTreeMap<String, Ty> = BTreeMap::new();
                for (pat, typed) in &compiled {
                    let tp = TypedPat { pat, types: typed };
                    let meeting = left.meet_typed(&tp);
                    if meeting.is_empty() {
                        continue;
                    }
                    let taken = meeting.bindings_typed(&tp);
                    matched.extend(meeting);
                    for (name, ty) in taken {
                        match bound.get(&name) {
                            None => {
                                bound.insert(name, ty);
                            }
                            Some(existing) => {
                                if let Some(joined) = unify_ty(existing, &ty) {
                                    bound.insert(name, joined);
                                }
                            }
                        }
                    }
                }
                if let Target::End { levels, ending } = &arm.target
                    && (*levels).max(1) == 1
                {
                    let mut arm_scope = seen.clone();
                    for (name, ty) in bound {
                        arm_scope.values.insert(
                            name.clone(),
                            Known {
                                expr: Expr::Bound(name),
                                ty,
                                origin: None,
                            },
                        );
                    }
                    let ty = match ending {
                        None => Ty::Out(matched.clone()),
                        Some(ending) => self.ending(ending, &arm_scope, arm.place, &matched).1,
                    };
                    match ty {
                        Ty::Out(space) => produced.extend(space),
                        _ => produced.add(Shape::Anything),
                    }
                }
                for (pat, typed) in &compiled {
                    left = left.minus_typed(&TypedPat { pat, types: typed });
                }
            }
        }
        self.used = saved_used;
        self.origins = saved_origins;
        self.wrong = saved_wrong;
        (!produced.is_empty()).then_some(produced)
    }

    /// What a machine called ends with, by its header, or by its step.
    fn callee_space(&mut self, run: &Run<'p>) -> Space {
        match &run.callee {
            Callee::Open { ends } => ends.clone(),
            Callee::Machine {
                module, machine, ..
            } => match (&machine.ends, &machine.body) {
                (Some(ends), _) => self.space(ends, *module),
                (None, Body::Step(Written::Command(_) | Written::Arguments(_))) => Space::command(),
                (None, Body::Step(Written::Wait { .. })) => Space::wait(),
                (None, Body::Step(Written::Data(_))) => Space::of(vec![Shape::Anything]),
                (None, _) => Space::default(),
            },
        }
    }

    // Patterns.

    /// A pattern, as a run matches it. Each name it takes is said once, and
    /// typed bindings record their resolved types in `typed`.
    fn pattern(
        &mut self,
        pattern: &Pattern,
        module: usize,
        names: &mut BTreeSet<String>,
        typed: &mut BTreeMap<String, Ty>,
    ) -> Pat {
        let bind =
            |bind: &Option<String>, names: &mut BTreeSet<String>, wrong: &mut Vec<String>| {
                if let Some(name) = bind
                    && !names.insert(name.clone())
                {
                    wrong.push(format!("{name} is taken twice in one pattern"));
                }
                bind.clone()
            };
        let mut wrong = Vec::new();
        let compiled = match pattern {
            Pattern::Outcome {
                head,
                fields,
                bind: name,
            } => {
                let fields = fields.as_ref().map(|fields| {
                    fields
                        .iter()
                        .map(|field| self.pattern_field(field, module, names, typed, &mut wrong))
                        .collect()
                });
                Pat::Outcome {
                    head: head.clone(),
                    fields,
                    bind: bind(name, names, &mut wrong),
                }
            }
            Pattern::Kind { bind: name } => Pat::Kind {
                bind: bind(name, names, &mut wrong),
            },
            Pattern::Anything { bind: name } => Pat::Anything {
                bind: bind(name, names, &mut wrong),
            },
            Pattern::List { fields, bind: name } => Pat::List {
                fields: fields
                    .iter()
                    .map(|field| self.pattern_field(field, module, names, typed, &mut wrong))
                    .collect(),
                bind: bind(name, names, &mut wrong),
            },
        };
        let rests = match pattern {
            Pattern::Outcome {
                fields: Some(fields),
                ..
            } => fields
                .iter()
                .filter(|field| **field == PatternField::Rest)
                .count(),
            Pattern::List { fields, .. } => {
                let rests = fields
                    .iter()
                    .filter(|field| **field == PatternField::Rest)
                    .count();
                let search = matches!(
                    fields.as_slice(),
                    [PatternField::Rest, _, PatternField::Rest]
                );
                if search { 1 } else { rests }
            }
            _ => 0,
        };
        if rests > 1 {
            wrong.push("one ... in a pattern's parentheses".into());
        }
        for message in wrong {
            self.refuse(module, self.here, message);
        }
        compiled
    }

    fn pattern_field(
        &mut self,
        field: &PatternField,
        module: usize,
        names: &mut BTreeSet<String>,
        typed: &mut BTreeMap<String, Ty>,
        wrong: &mut Vec<String>,
    ) -> PatField {
        match field {
            PatternField::Literal(literal) => PatField::Literal(literal_value(literal)),
            PatternField::Bind { name, ty } => {
                if !names.insert(name.clone()) {
                    wrong.push(format!("{name} is taken twice in one pattern"));
                }
                let reading = ty.as_ref().map(|ty| {
                    let ty = self.value_type(ty, module);
                    typed.insert(name.clone(), ty.clone());
                    self.reading(&ty)
                });
                PatField::Bind {
                    name: name.clone(),
                    reading,
                }
            }
            PatternField::Any => PatField::Any,
            PatternField::Rest => PatField::Rest,
            PatternField::Pattern(pattern) => {
                PatField::Pattern(self.pattern(pattern, module, names, typed))
            }
        }
    }

    /// Checks that alternatives joined by `|` take the same names with
    /// compatible types, and returns the matched space and unified bindings.
    fn alternative_bindings(
        &mut self,
        compiled: &[(Pat, BTreeMap<String, Ty>)],
        left: &Space,
        module: usize,
        place: Place,
        check_names: bool,
    ) -> (Space, BTreeMap<String, Ty>) {
        if check_names && let Some((first, _)) = compiled.first() {
            let expected = first.names();
            for (pat, _) in compiled.iter().skip(1) {
                let theirs = pat.names();
                if let Some(alone) = expected.symmetric_difference(&theirs).next() {
                    self.refuse(
                        module,
                        place,
                        format!("both sides of | take the same names: {alone} is on one side only"),
                    );
                }
            }
        }
        let mut matched = Space::default();
        let mut bound: BTreeMap<String, Ty> = BTreeMap::new();
        for (pat, typed) in compiled {
            let tp = TypedPat { pat, types: typed };
            let meeting = left.meet_typed(&tp);
            if meeting.is_empty() {
                continue;
            }
            let taken = meeting.bindings_typed(&tp);
            matched.extend(meeting);
            for (name, ty) in taken {
                match bound.get(&name) {
                    None => {
                        bound.insert(name, ty);
                    }
                    Some(existing) => match unify_ty(existing, &ty) {
                        Some(joined) => {
                            bound.insert(name, joined);
                        }
                        None => {
                            if check_names {
                                self.refuse(
                                    module,
                                    place,
                                    format!(
                                        "both sides of | give {name} the same type: {existing} and {ty}"
                                    ),
                                );
                            }
                            bound.insert(name, Ty::Any);
                        }
                    },
                }
            }
        }
        (matched, bound)
    }

    // Compiling.

    /// Compiles a plan, so that its outcome goes where `then` says. Returns
    /// what starts it, and what it ends with.
    fn compile(
        &mut self,
        plan: Plan<'p>,
        then: &Then,
        within: &[Call],
        module: usize,
        place: Place,
        ends: &mut BTreeSet<String>,
    ) -> (To, Space) {
        match plan {
            Plan::Unit => {
                let to = then.to(Expr::Known(Val::ok()), ends);
                (to, Space::ok())
            }
            Plan::One(run) => self.compile_run(*run, then, within, ends),
            Plan::Sequence(plans) => {
                let mut next: Option<To> = None;
                let mut space = Space::default();
                let mut each: Vec<Plan<'p>> = plans;
                let mut starts = Vec::new();
                while let Some(plan) = each.pop() {
                    if matches!(plan, Plan::Side(_)) {
                        self.refuse(module, place, "in a sequence, a list side by side is not a success: join it with all or any");
                        continue;
                    }
                    let then = match &next {
                        None => then.clone(),
                        Some(ok) => Then::Next {
                            ok: Box::new(ok.clone()),
                            rest: Box::new(then.clone()),
                        },
                    };
                    let (to, plan_space) = self.compile(plan, &then, within, module, place, ends);
                    if starts.is_empty() {
                        space.extend(plan_space);
                    } else {
                        space.extend(plan_space.minus(&Pat::Outcome {
                            head: Head::Ok,
                            fields: None,
                            bind: None,
                        }));
                    }
                    starts.push(to.clone());
                    next = Some(to);
                }
                (
                    next.unwrap_or_else(|| then.to(Expr::Known(Val::ok()), ends)),
                    space,
                )
            }
            Plan::Side(_) => {
                self.refuse(module, place, "a list side by side stands where one machine is expected: join it with all or any");
                (then.to(Expr::Known(Val::ok()), ends), Space::default())
            }
        }
    }

    /// Compiles one call: the state that holds where its outcome goes, and
    /// what it calls.
    fn compile_run(
        &mut self,
        run: Run<'p>,
        then: &Then,
        within: &[Call],
        ends: &mut BTreeSet<String>,
    ) -> (To, Space) {
        let name = match &run.item {
            Some(item) => format!("{}{}/{item}", run.prefix, run.name),
            None => format!("{}{}", run.prefix, run.name),
        };
        let header_space = self.callee_space(&run);
        let arms = then.arms(ends);
        let mut inside = within.to_vec();
        inside.push(Call {
            state: run.prefix.trim_end_matches('/').to_owned(),
            machine: run.name.clone(),
            item: run.item.clone(),
        });
        let (step, space) = match run.callee {
            Callee::Open { ends: open } => {
                let (renames, space) = self.renames(
                    &run.renames,
                    &header_space,
                    run.module,
                    run.place,
                    &run.name,
                );
                let mut step = plain(Does::Open {});
                step.samples = samples(&open, &renames, &arms);
                step.renames = renames;
                step.arms = arms;
                step.within = within.to_vec();
                (step, space)
            }
            Callee::Machine {
                module,
                machine,
                around,
            } => match &machine.body {
                Body::Step(written) => {
                    let (renames, space) = self.renames(
                        &run.renames,
                        &header_space,
                        run.module,
                        run.place,
                        &run.name,
                    );
                    let (does, work_space) =
                        self.work(written, &run.scope, &machine.name, module, machine.place);
                    if let Some(header) = &machine.ends {
                        let header = self.space(header, module);
                        if let Some(outside) = work_space.outside(&header).first() {
                            self.refuse(
                                module,
                                machine.place,
                                format!(
                                    "{} can end with {outside}, which its header does not list",
                                    machine.name
                                ),
                            );
                        }
                    }
                    let mut step = plain(does);
                    step.samples = samples(&work_space, &renames, &arms);
                    step.renames = renames;
                    step.arms = arms;
                    step.within = within.to_vec();
                    (step, space)
                }
                Body::States(_) => {
                    let header = match &machine.ends {
                        Some(header) => self.space(header, module),
                        None => {
                            self.refuse(
                                module,
                                machine.place,
                                format!(
                                    "`{}` has states, and its header says no outcomes",
                                    machine.name
                                ),
                            );
                            Space::default()
                        }
                    };
                    let key = format!("{name}/");
                    let mut thens = vec![Then::Feed(name.clone())];
                    let mut headers = vec![Level {
                        owner: machine.name.clone(),
                        header,
                        key: key.clone(),
                    }];
                    if let Some((their_thens, their_headers)) = around {
                        thens.extend(their_thens);
                        headers.extend(their_headers);
                    }
                    let start = self.machine_states(
                        module, machine, run.scope, &key, thens, headers, &inside, ends,
                    );
                    let body_space = if has_machine_params(machine) {
                        self.produced
                            .get(&key)
                            .filter(|space| !space.is_empty())
                            .cloned()
                            .unwrap_or(header_space)
                    } else {
                        header_space
                    };
                    let (renames, space) =
                        self.renames(&run.renames, &body_space, run.module, run.place, &run.name);
                    let mut step = plain(Does::Call {
                        start: To::Enter {
                            state: start.unwrap_or_default(),
                            binds: Vec::new(),
                        },
                    });
                    step.renames = renames;
                    step.arms = arms;
                    step.within = within.to_vec();
                    (step, space)
                }
            },
        };
        self.keep(&name, step, run.module, run.place);
        (
            To::Enter {
                state: name,
                binds: Vec::new(),
            },
            space,
        )
    }

    /// The new names of a call, checked against what it ends with, and what
    /// it ends with then.
    fn renames(
        &mut self,
        renames: &[&'p Rename],
        space: &Space,
        module: usize,
        place: Place,
        name: &str,
    ) -> (Vec<Rule>, Space) {
        let mut rules = Vec::new();
        let mut left = space.clone();
        for rename in renames {
            let compiled: Vec<(Pat, BTreeMap<String, Ty>)> = rename
                .patterns
                .iter()
                .map(|pattern| {
                    let mut names = BTreeSet::new();
                    let mut typed = BTreeMap::new();
                    let pat = self.pattern(pattern, module, &mut names, &mut typed);
                    (pat, typed)
                })
                .collect();
            if !compiled
                .iter()
                .any(|(pat, typed)| left.may_typed(&TypedPat { pat, types: typed }))
            {
                self.refuse(
                    module,
                    place,
                    format!(
                        "{name} never ends with {}",
                        written_patterns(&rename.patterns)
                    ),
                );
                continue;
            }
            let (matched, bound) = self.alternative_bindings(&compiled, &left, module, place, true);
            let scope = Scope {
                module,
                owner: name.to_owned(),
                values: bound
                    .iter()
                    .map(|(name, ty)| {
                        (
                            name.clone(),
                            Known {
                                expr: Expr::Bound(name.clone()),
                                ty: ty.clone(),
                                origin: None,
                            },
                        )
                    })
                    .collect(),
                machines: BTreeMap::new(),
                inner: BTreeMap::new(),
            };
            let (expr, ty) = self.ending(&rename.to, &scope, place, &matched);
            let patterns: Vec<Pat> = compiled.iter().map(|(pat, _)| pat.clone()).collect();
            rules.push(Rule {
                patterns,
                written: format!(
                    "{} -> {}",
                    written_patterns(&rename.patterns),
                    written_ending(&rename.to)
                ),
                to: To::Rename(expr),
            });
            for (pat, typed) in &compiled {
                left = left.minus_typed(&TypedPat { pat, types: typed });
            }
            if let Ty::Out(renamed) = ty {
                left.extend(renamed);
            }
        }
        (rules, left)
    }

    /// The outcome an end, or a new name, gives, and its type.
    fn ending(
        &mut self,
        ending: &Ending,
        scope: &Scope,
        place: Place,
        matched: &Space,
    ) -> (Expr, Ty) {
        match ending {
            Ending::Value(name) => match self.seen(scope, name) {
                Some(known) => (known.expr, known.ty),
                None => {
                    self.refuse(
                        scope.module,
                        place,
                        format!("{name} is no outcome that this arm took"),
                    );
                    (Expr::Missing(name.clone()), Ty::Any)
                }
            },
            Ending::Outcome { head, values } => {
                let mut exprs = Vec::new();
                let mut fields = Vec::new();
                for term in values {
                    match self.value(term, scope, place) {
                        Some(known) => {
                            let field = match (&term, known.expr.known()) {
                                (Term::Name { .. } | Term::Number(_), Some(value)) => {
                                    FieldTy::Literal(value)
                                }
                                _ => FieldTy::Ty(known.ty.clone()),
                            };
                            exprs.push(known.expr);
                            fields.push(field);
                        }
                        None => {
                            exprs.push(Expr::Missing("?".into()));
                            fields.push(FieldTy::Ty(Ty::Any));
                        }
                    }
                }
                let _ = matched;
                (
                    Expr::Outcome {
                        head: head.clone(),
                        values: exprs,
                    }
                    .folded(),
                    Ty::Out(Space::of(vec![Space::outcome(head.clone(), fields)])),
                )
            }
        }
    }

    /// A parallel state: one flat machine for each machine of the list,
    /// and the list of their outcomes.
    fn parallel(
        &mut self,
        plan: Plan<'p>,
        name: &str,
        module: usize,
        place: Place,
    ) -> (Does, Space) {
        let Plan::Side(plans) = plan else {
            unreachable!("a parallel state runs a list");
        };
        let mut branches = Vec::new();
        let mut spaces = Vec::new();
        for plan in plans {
            let (machine, item) = match &plan {
                Plan::One(run) => (run.name.clone(), run.item.clone()),
                _ => (name.to_owned(), None),
            };
            self.flats.push(BTreeMap::new());
            let mut ends = BTreeSet::new();
            let end = match (&plan, &item) {
                (Plan::One(run), Some(item)) => format!("{}{}/{item}/^", run.prefix, run.name),
                (Plan::One(run), None) => format!("{}{}/^", run.prefix, run.name),
                _ => format!("{name}/^"),
            };
            let (to, space) = self.compile(plan, &Then::End(end), &[], module, place, &mut ends);
            for end in ends {
                self.keep(&end, plain(Does::End {}), module, place);
            }
            let start = match to {
                To::Enter { state, binds } if binds.is_empty() => state,
                to => {
                    let start = format!("{name}/{machine}");
                    self.keep(&start, plain(Does::Call { start: to }), module, place);
                    start
                }
            };
            let states = self.flats.pop().expect("a branch under way");
            branches.push(Flat {
                machine,
                item,
                start,
                states,
            });
            spaces.push(space);
        }
        let mut named: BTreeSet<&str> = BTreeSet::new();
        let mut twice = Vec::new();
        for branch in &branches {
            for state in branch.states.keys() {
                if !named.insert(state) {
                    twice.push(state.clone());
                }
            }
        }
        for state in twice {
            self.refuse(
                module,
                place,
                format!("two states would be named `{state}`"),
            );
        }
        (
            Does::Parallel(branches),
            Space::of(vec![Shape::List(spaces)]),
        )
    }

    // Machines with states.

    /// Copies the states of a machine under a prefix, with the values and
    /// machines it is given. Returns the name of its first state.
    #[allow(clippy::too_many_arguments)]
    fn machine_states(
        &mut self,
        module: usize,
        machine: &'p MachineDefinition,
        scope: Scope<'p>,
        prefix: &str,
        thens: Vec<Then>,
        headers: Vec<Level>,
        within: &[Call],
        ends: &mut BTreeSet<String>,
    ) -> Option<String> {
        let Body::States(body) = &machine.body else {
            unreachable!("a machine with states")
        };
        let mut scope = scope;
        let around = Rc::new(scope.clone());
        for inner in &body.inner {
            scope.inner.insert(
                inner.name.clone(),
                Inner {
                    machine: inner,
                    around: around.clone(),
                    thens: thens.clone(),
                    headers: headers.clone(),
                },
            );
        }
        let mut shared_reached = vec![false; body.shared.len()];
        for (index, state) in body.states.iter().enumerate() {
            if index == 0 && !state.parameters.is_empty() {
                self.refuse(
                    module,
                    state.place,
                    format!(
                        "{} is where {} starts: it takes no parameters",
                        state.name, machine.name
                    ),
                );
            }
            self.state(
                module,
                machine,
                body,
                state,
                &scope,
                prefix,
                &thens,
                &headers,
                within,
                ends,
                &mut shared_reached,
            );
        }
        for (arm, reached) in body.shared.iter().zip(&shared_reached) {
            if !reached {
                self.refuse(
                    module,
                    arm.place,
                    format!(
                        "the shared arm {} is reached by no state of {}",
                        written_patterns(&arm.patterns),
                        machine.name
                    ),
                );
            }
        }
        let declared = self
            .declared_produced
            .get(&headers[0].key)
            .cloned()
            .unwrap_or_default();
        for shape in &headers[0].header.0 {
            let given = declared
                .0
                .iter()
                .any(|made| Space::of(vec![made.clone()]).fits(&Space::of(vec![shape.clone()])));
            if !given {
                self.refuse(
                    module,
                    machine.place,
                    format!("{} lists {shape}, which no end gives", machine.name),
                );
            }
        }
        body.states
            .first()
            .map(|state| format!("{prefix}{}", state.name))
    }

    /// The declared outcome space of a step term when it depends on any
    /// machine parameter in `scope`, or `None` otherwise.
    fn declared_term_space(
        &mut self,
        term: &'p Term,
        scope: &Scope<'p>,
        module: usize,
        place: Place,
    ) -> Option<Space> {
        if !term_uses_machine_param(term, &scope.machines) {
            return None;
        }
        let mut declared = scope.clone();
        for taken in declared.machines.values_mut() {
            taken.given = Given::Open {
                ends: taken.ends.clone(),
            };
        }
        let saved_used = self.used.clone();
        let saved_origins = self.origins.clone();
        let saved_wrong = self.wrong.clone();
        let plan = self.plan(term, &declared, "?/", module, place);
        let space = self.plan_space(&plan);
        self.used = saved_used;
        self.origins = saved_origins;
        self.wrong = saved_wrong;
        Some(space)
    }

    /// One state of a machine, and its arms.
    #[allow(clippy::too_many_arguments)]
    fn state(
        &mut self,
        module: usize,
        machine: &'p MachineDefinition,
        body: &'p crate::syntax::States,
        state: &'p StateDefinition,
        scope: &Scope<'p>,
        prefix: &str,
        thens: &[Then],
        headers: &[Level],
        within: &[Call],
        ends: &mut BTreeSet<String>,
        shared_reached: &mut [bool],
    ) {
        let name = format!("{prefix}{}", state.name);
        let mut seen = scope.clone();
        seen.owner = state.name.clone();
        for parameter in &state.parameters {
            if let Parameter::Value {
                name: parameter,
                ty,
                place,
                ..
            } = parameter
            {
                self.here = *place;
                self.value_name(module, *place, parameter);
                if seen.values.contains_key(parameter) {
                    self.refuse(
                        module,
                        *place,
                        format!("{parameter} is already a parameter of {}: values never change, so a name is taken once", machine.name),
                    );
                }
                let ty = match ty {
                    Some(ty) => self.value_type(ty, module),
                    None => Ty::Text,
                };
                let origin = (module, state.name.clone(), parameter.clone());
                self.origins.insert(origin.clone(), *place);
                seen.values.insert(
                    parameter.clone(),
                    Known {
                        expr: Expr::Slot(format!("{name}:{parameter}")),
                        ty,
                        origin: Some(origin),
                    },
                );
            }
        }
        // What it does, and what it ends with.
        let (does, mut space, declared) = match &state.step {
            Written::Run(term) => {
                let declared = self.declared_term_space(term, &seen, module, state.place);
                let plan = self.plan(term, &seen, &format!("{name}/"), module, state.place);
                let (does, space) = match plan {
                    Plan::Side(_) => self.parallel(plan, &name, module, state.place),
                    plan => {
                        let (start, space) = self.compile(
                            plan,
                            &Then::Feed(name.clone()),
                            within,
                            module,
                            state.place,
                            ends,
                        );
                        (Does::Call { start }, space)
                    }
                };
                (does, space, declared)
            }
            written => {
                let (does, space) = self.work(written, &seen, &state.name, module, state.place);
                (does, space, None)
            }
        };
        let mut reach = declared.unwrap_or_else(|| space.clone());
        let visits = match &state.cap {
            None => None,
            Some(Cap::Number(number)) => match u32::try_from(*number) {
                Ok(0) | Err(_) => {
                    self.refuse(
                        module,
                        state.place,
                        format!("[{number}]: a cap is from 1 to 4294967295"),
                    );
                    None
                }
                Ok(number) => Some(number),
            },
            Some(Cap::Value(value)) => match self.seen(&seen, value) {
                Some(Known {
                    expr: Expr::Known(Val::Number(number)),
                    ..
                }) if number > 0 => u32::try_from(number).ok(),
                Some(Known {
                    expr: Expr::Slot(_),
                    ..
                })
                | None => {
                    self.refuse(
                        module,
                        state.place,
                        format!("[{value}]: a cap takes a parameter of its machine, known when the file loads"),
                    );
                    None
                }
                Some(_) => {
                    self.refuse(
                        module,
                        state.place,
                        format!("[{value}]: a cap is a number from 1"),
                    );
                    None
                }
            },
        };
        if visits.is_some() {
            space.add(Space::outcome(Head::Exhausted, Vec::new()));
            reach.add(Space::outcome(Head::Exhausted, Vec::new()));
        }
        let arms = self.arms(
            module,
            machine,
            body,
            state,
            &seen,
            prefix,
            &space,
            &reach,
            thens,
            headers,
            ends,
            shared_reached,
        );
        let mut step = plain(does);
        if let Does::Wait(asking) = &mut step.does {
            asking.answers = answers(&arms);
        }
        if matches!(step.does, Does::Work(_) | Does::Wait(_)) {
            let mut task = space.clone();
            task.0.retain(|shape| {
                !matches!(
                    shape,
                    Shape::Outcome {
                        head: Head::Exhausted,
                        ..
                    }
                )
            });
            step.samples = samples(&task, &[], &arms);
        }
        step.arms = arms;
        step.visits = visits;
        step.within = within.to_vec();
        self.keep(&name, step, module, state.place);
    }

    /// The arms of a state, its own then the shared ones, with every check
    /// of what they take.
    #[allow(clippy::too_many_arguments)]
    fn arms(
        &mut self,
        module: usize,
        machine: &'p MachineDefinition,
        body: &'p crate::syntax::States,
        state: &'p StateDefinition,
        scope: &Scope<'p>,
        prefix: &str,
        space: &Space,
        reach: &Space,
        thens: &[Then],
        headers: &[Level],
        ends: &mut BTreeSet<String>,
        shared_reached: &mut [bool],
    ) -> Vec<Rule> {
        let same_space = space == reach;
        let mut left = space.clone();
        let mut reach_left = reach.clone();
        let mut rules = Vec::new();
        let own = state.arms.len();
        let mut last_written = String::new();
        for (index, arm) in state.arms.iter().chain(&body.shared).enumerate() {
            let shared = index >= own;
            self.here = arm.place;
            let compiled: Vec<(Pat, BTreeMap<String, Ty>)> = arm
                .patterns
                .iter()
                .map(|pattern| {
                    let mut names = BTreeSet::new();
                    let mut typed = BTreeMap::new();
                    let pat = self.pattern(pattern, module, &mut names, &mut typed);
                    (pat, typed)
                })
                .collect();
            let written = written_patterns(&arm.patterns);
            let reachable = compiled
                .iter()
                .any(|(pat, typed)| reach_left.may_typed(&TypedPat { pat, types: typed }));
            if !reachable {
                if !shared {
                    let never = compiled
                        .iter()
                        .all(|(pat, typed)| !reach.may_typed(&TypedPat { pat, types: typed }));
                    if never {
                        let message = self.never(reach, &arm.patterns, &state.name);
                        self.refuse(module, arm.place, message);
                    } else {
                        self.refuse(
                            module,
                            arm.place,
                            format!("{written} can never match: {last_written} above takes it"),
                        );
                    }
                }
                continue;
            }
            if shared {
                shared_reached[index - own] = true;
            }
            let (reach_matched, reach_bound) =
                self.alternative_bindings(&compiled, &reach_left, module, arm.place, true);
            let mut seen = scope.clone();
            for (taken, ty) in &reach_bound {
                if seen.values.contains_key(taken) {
                    self.refuse(
                        module,
                        arm.place,
                        format!("{taken} is already a value that {} sees: values never change, so a name is taken once", state.name),
                    );
                }
                seen.values.insert(
                    taken.clone(),
                    Known {
                        expr: Expr::Bound(taken.clone()),
                        ty: ty.clone(),
                        origin: None,
                    },
                );
            }
            let concrete = if same_space {
                None
            } else if compiled
                .iter()
                .any(|(pat, typed)| left.may_typed(&TypedPat { pat, types: typed }))
            {
                let (matched, bound) =
                    self.alternative_bindings(&compiled, &left, module, arm.place, false);
                let mut concrete_seen = scope.clone();
                for (taken, ty) in &bound {
                    concrete_seen.values.insert(
                        taken.clone(),
                        Known {
                            expr: Expr::Bound(taken.clone()),
                            ty: ty.clone(),
                            origin: None,
                        },
                    );
                }
                Some((concrete_seen, matched))
            } else {
                Some((scope.clone(), Space::default()))
            };
            let to = self.target(
                module,
                machine,
                body,
                &arm.target,
                &seen,
                arm.place,
                &reach_matched,
                concrete.as_ref(),
                prefix,
                thens,
                headers,
                ends,
            );
            let patterns: Vec<Pat> = compiled.iter().map(|(pat, _)| pat.clone()).collect();
            rules.push(Rule {
                patterns,
                written: written.clone(),
                to,
            });
            for (pat, typed) in &compiled {
                let tp = TypedPat { pat, types: typed };
                left = left.minus_typed(&tp);
                reach_left = reach_left.minus_typed(&tp);
            }
            last_written = written;
        }
        if let Some(shape) = left.0.first().or_else(|| reach_left.0.first()) {
            let message = match shape {
                Shape::Anything => format!(
                    "{} is data and can end with anything: it needs a * arm",
                    state.name
                ),
                shape => format!("{} can end with {shape}, which no arm takes", state.name),
            };
            self.refuse(module, state.place, message);
        }
        rules
    }

    /// Why a pattern can never match what a state ends with.
    fn never(&self, space: &Space, patterns: &[Pattern], state: &str) -> String {
        let written = written_patterns(patterns);
        for pattern in patterns {
            let Pattern::Outcome {
                head,
                fields: Some(fields),
                ..
            } = pattern
            else {
                continue;
            };
            for shape in &space.0 {
                let Shape::Outcome {
                    head: theirs,
                    fields: Fields::Exact(types),
                } = shape
                else {
                    continue;
                };
                if theirs != head {
                    continue;
                }
                let rest = fields.contains(&PatternField::Rest);
                if !rest && fields.len() != types.len() {
                    return format!(
                        "{state} ends with {shape}, of {} values: {written} names {}",
                        types.len(),
                        fields.len()
                    );
                }
                for (field, ty) in fields.iter().zip(types) {
                    if let (PatternField::Literal(Literal::Text(text)), FieldTy::Ty(Ty::Number)) =
                        (field, ty)
                    {
                        return format!(
                            "\"{text}\" is text, and the value it stands for is a Number"
                        );
                    }
                    if let (PatternField::Literal(Literal::Number(number)), FieldTy::Ty(Ty::Text)) =
                        (field, ty)
                    {
                        return format!(
                            "{number} is a number, and the value it stands for is text"
                        );
                    }
                }
            }
        }
        format!("{written} can never match: {state} never ends with it")
    }

    /// Where an arm leads.
    #[allow(clippy::too_many_arguments)]
    fn target(
        &mut self,
        module: usize,
        machine: &'p MachineDefinition,
        body: &'p crate::syntax::States,
        target: &'p Target,
        scope: &Scope<'p>,
        place: Place,
        matched: &Space,
        concrete: Option<&(Scope<'p>, Space)>,
        prefix: &str,
        thens: &[Then],
        headers: &[Level],
        ends: &mut BTreeSet<String>,
    ) -> To {
        match target {
            Target::State { name, arguments } => {
                let Some(next) = body.states.iter().find(|state| state.name == *name) else {
                    self.refuse(
                        module,
                        place,
                        format!("no state `{name}` in {}", machine.name),
                    );
                    return To::Enter {
                        state: name.clone(),
                        binds: Vec::new(),
                    };
                };
                let full = format!("{prefix}{name}");
                let binds = self.state_arguments(module, next, arguments, scope, place, &full);
                To::Enter { state: full, binds }
            }
            Target::End { levels, ending } => {
                let levels = (*levels).max(1);
                let Some(then) = thens.get(levels - 1) else {
                    self.refuse(
                        module,
                        place,
                        format!(
                            "{} is inside no machine: ^^ has no parent to end",
                            machine.name
                        ),
                    );
                    return To::End {
                        state: String::new(),
                        outcome: Expr::Missing("^".into()),
                    };
                };
                let (expr, ty) = match ending {
                    None => (Expr::Bound(WHOLE.into()), Ty::Out(matched.clone())),
                    Some(ending) => self.ending(ending, scope, place, matched),
                };
                let Level { owner, header, key } = headers[levels - 1].clone();
                let outcomes = match &ty {
                    Ty::Out(space) => space.clone(),
                    _ => Space::of(vec![Shape::Anything]),
                };
                let written = match ending {
                    None => "^".into(),
                    Some(ending) => format!("{}{}", "^".repeat(levels), written_ending(ending)),
                };
                if outcomes.holds_run_outcomes() {
                    let which = outcomes
                        .0
                        .iter()
                        .find(|shape| {
                            matches!(
                                shape,
                                Shape::Outcome {
                                    head: Head::Exhausted | Head::Timeout,
                                    ..
                                }
                            )
                        })
                        .map(Shape::to_string)
                        .unwrap_or_default();
                    self.refuse(
                        module,
                        place,
                        format!("{written} can end {owner} with {which}: route it by name"),
                    );
                } else if let Some(outside) = outcomes.outside(&header).first() {
                    match ending {
                        Some(Ending::Outcome { .. }) => {
                            self.refuse(
                                module,
                                place,
                                format!("{written}: {owner} does not list it"),
                            );
                        }
                        _ => {
                            self.refuse(module, place, format!("{written} can end {owner} with {outside}, which {owner} does not list"));
                        }
                    }
                }
                self.declared_produced
                    .entry(key.clone())
                    .or_default()
                    .extend(outcomes.clone());
                match concrete {
                    None => {
                        self.produced.entry(key).or_default().extend(outcomes);
                    }
                    Some((_, concrete_matched)) if concrete_matched.is_empty() => {}
                    Some((concrete_scope, concrete_matched)) => {
                        let concrete_ty = match ending {
                            None => Ty::Out(concrete_matched.clone()),
                            Some(ending) => {
                                self.ending(ending, concrete_scope, place, concrete_matched)
                                    .1
                            }
                        };
                        let concrete_outcomes = match concrete_ty {
                            Ty::Out(space) => space,
                            _ => Space::of(vec![Shape::Anything]),
                        };
                        self.produced
                            .entry(key)
                            .or_default()
                            .extend(concrete_outcomes);
                    }
                }
                match then {
                    Then::End(state) if state.is_empty() => {
                        let end = format!("^{}", written.trim_start_matches('^'));
                        ends.insert(end.clone());
                        To::End {
                            state: end,
                            outcome: expr,
                        }
                    }
                    then => then.to(expr, ends),
                }
            }
        }
    }

    /// The values an arm gives the state it leads to.
    fn state_arguments(
        &mut self,
        module: usize,
        state: &'p StateDefinition,
        arguments: &'p [Argument],
        scope: &Scope<'p>,
        place: Place,
        full: &str,
    ) -> Vec<(String, Expr)> {
        let mut given: BTreeMap<String, &'p Term> = BTreeMap::new();
        let mut position = 0;
        let mut named = false;
        for argument in arguments {
            match argument {
                Argument::Given(term) => {
                    if named {
                        self.refuse(module, place, "a positional argument after a named one");
                        return Vec::new();
                    }
                    let Some(parameter) = state.parameters.get(position) else {
                        self.refuse(
                            module,
                            place,
                            format!("{} takes {} values", state.name, state.parameters.len()),
                        );
                        return Vec::new();
                    };
                    position += 1;
                    given.insert(parameter_name(parameter).to_owned(), term);
                }
                Argument::Named { name, given: term } => {
                    named = true;
                    if given.insert(name.clone(), term).is_some() {
                        self.refuse(
                            module,
                            place,
                            format!("{name} of {} is given twice", state.name),
                        );
                    }
                }
                _ => self.refuse(
                    module,
                    place,
                    format!("a state takes values: {}(…)", state.name),
                ),
            }
        }
        let mut binds = Vec::new();
        for parameter in &state.parameters {
            let Parameter::Value {
                name, ty, default, ..
            } = parameter
            else {
                continue;
            };
            let ty = match ty {
                Some(ty) => self.value_type(ty, module),
                None => Ty::Text,
            };
            let term = given.get(name).copied().or(default.as_ref());
            let Some(term) = term else {
                self.refuse(module, place, format!("{} needs {name}", state.name));
                continue;
            };
            let Some(known) = self.value(term, scope, place) else {
                continue;
            };
            if !ty_fits(&known.ty, &ty) {
                self.refuse(
                    module,
                    place,
                    format!(
                        "{name} of {} is a {ty}, and is given {}",
                        state.name,
                        a_ty(&known.ty)
                    ),
                );
            }
            binds.push((format!("{full}:{name}"), known.expr));
        }
        binds
    }
}

/// What a name resolves to.
enum Resolved<'p> {
    Machine(usize, &'p MachineDefinition),
    Parameter(Taken<'p>),
    Inner(Inner<'p>),
}

/// A step that does this, and nothing else yet.
fn plain(does: Does) -> Step {
    let missing = missing(&does);
    Step {
        does,
        renames: Vec::new(),
        arms: Vec::new(),
        visits: None,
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
        _ => {}
    }
    missing
}

/// The literal answers that the arms of a wait name.
fn answers(arms: &[Rule]) -> Vec<String> {
    let mut answers = Vec::new();
    for arm in arms {
        for pattern in &arm.patterns {
            if let Pat::Outcome {
                head: Head::Ok,
                fields: Some(fields),
                ..
            } = pattern
                && let [PatField::Literal(Val::Text(answer))] = fields.as_slice()
                && !answers.contains(answer)
            {
                answers.push(answer.clone());
            }
        }
    }
    answers
}

/// Outcomes of a space, one for each way the arms can go: values made of
/// the literals the arms name, and of others, which the arms are tried
/// with as a run tries them.
pub(crate) fn samples(space: &Space, renames: &[Rule], arms: &[Rule]) -> Vec<Val> {
    let mut texts = vec![String::from("x")];
    let mut numbers = vec![1i64];
    for rule in renames.iter().chain(arms) {
        for pattern in &rule.patterns {
            literals(pattern, &mut texts, &mut numbers);
        }
    }
    // And a number and a text that no arm names.
    let fresh = numbers.iter().max().map_or(1, |most| most + 1);
    numbers.push(fresh);
    let mut other = String::from("other");
    while texts.contains(&other) {
        other.push('-');
    }
    texts.push(other);
    let mut candidates = Vec::new();
    for shape in &space.0 {
        candidates.extend(shape_samples(shape, &texts, &numbers));
    }
    // One for each arm, and each head that reaches it, so that what a caller
    // matches on the outcome passed on is there too.
    let mut taken: BTreeSet<(usize, Head)> = BTreeSet::new();
    let mut samples = Vec::new();
    for candidate in candidates {
        let mut renamed = candidate.clone();
        for rule in renames {
            if let Some(mut bound) = rule
                .patterns
                .iter()
                .find_map(|pattern| pattern.matches(&candidate))
            {
                if let To::Rename(expr) = &rule.to {
                    bound.insert(WHOLE.into(), candidate.clone());
                    let slots = BTreeMap::new();
                    renamed = expr.eval(&crate::value::Scope {
                        slots: &slots,
                        bound: &bound,
                    });
                }
                break;
            }
        }
        let arm = arms.iter().position(|rule| {
            rule.patterns
                .iter()
                .any(|pattern| pattern.matches(&renamed).is_some())
        });
        let head = match &renamed {
            Val::Outcome { head, .. } => head.clone(),
            _ => Head::Named(String::new()),
        };
        if let Some(arm) = arm
            && taken.insert((arm, head))
        {
            samples.push((arm, candidate));
        }
    }
    // In the order of the arms, the first first.
    samples.sort_by_key(|(arm, _)| *arm);
    samples.into_iter().map(|(_, sample)| sample).collect()
}

fn literals(pattern: &Pat, texts: &mut Vec<String>, numbers: &mut Vec<i64>) {
    let fields = match pattern {
        Pat::Outcome { fields, .. } => fields.as_deref().unwrap_or_default(),
        Pat::List { fields, .. } => fields.as_slice(),
        _ => &[],
    };
    for field in fields {
        match field {
            PatField::Literal(Val::Text(text)) if !texts.contains(text) => texts.push(text.clone()),
            PatField::Literal(Val::Number(number)) if !numbers.contains(number) => {
                numbers.push(*number)
            }
            PatField::Bind {
                reading: Some(reading),
                ..
            } => {
                let sample = reading_sample(reading);
                if !texts.contains(&sample) {
                    texts.push(sample);
                }
            }
            PatField::Pattern(pattern) => literals(pattern, texts, numbers),
            _ => {}
        }
    }
}

/// Text that a reading reads: JSON of its type.
fn reading_sample(reading: &Reading) -> String {
    fn json(reading: &Reading) -> Value {
        match reading {
            Reading::Text => Value::String("x".into()),
            Reading::Number => Value::Number(1.into()),
            Reading::List(_) => Value::Array(vec![Value::String("x".into())]),
            Reading::Record { fields, .. } => Value::Object(
                fields
                    .iter()
                    .map(|(name, reading)| (name.clone(), json(reading)))
                    .collect(),
            ),
            Reading::Any => Value::String("x".into()),
        }
    }
    json(reading).to_string()
}

/// Values of a shape, made of these texts and numbers.
fn shape_samples(shape: &Shape, texts: &[String], numbers: &[i64]) -> Vec<Val> {
    match shape {
        Shape::Outcome { head, fields } => {
            let types = match fields {
                Fields::Exact(types) => types.clone(),
                Fields::Any => vec![FieldTy::Ty(Ty::Text)],
            };
            let mut values: Vec<Vec<Val>> = vec![Vec::new()];
            for ty in &types {
                let each: Vec<Val> = match ty {
                    FieldTy::Literal(value) => vec![value.clone()],
                    FieldTy::Ty(Ty::Number) => {
                        numbers.iter().map(|number| Val::Number(*number)).collect()
                    }
                    FieldTy::Ty(Ty::Out(space)) => space
                        .0
                        .iter()
                        .flat_map(|shape| shape_samples(shape, texts, numbers))
                        .take(4)
                        .collect(),
                    FieldTy::Ty(_) => texts.iter().map(|text| Val::Text(text.clone())).collect(),
                };
                let mut more = Vec::new();
                for value in &values {
                    for one in &each {
                        let mut value = value.clone();
                        value.push(one.clone());
                        more.push(value);
                        if more.len() > 256 {
                            break;
                        }
                    }
                }
                values = more;
            }
            let mut samples: Vec<Val> = values
                .into_iter()
                .map(|values| Val::Outcome {
                    head: head.clone(),
                    values,
                })
                .collect();
            if matches!(fields, Fields::Any) {
                samples.push(Val::Outcome {
                    head: head.clone(),
                    values: Vec::new(),
                });
            }
            samples
        }
        Shape::Anything => {
            let mut samples = Vec::new();
            for head in [Head::Ok, Head::Fail] {
                samples.push(Val::Outcome {
                    head: head.clone(),
                    values: Vec::new(),
                });
                for text in texts {
                    samples.push(Val::Outcome {
                        head: head.clone(),
                        values: vec![Val::Text(text.clone())],
                    });
                    for other in texts {
                        samples.push(Val::Outcome {
                            head: head.clone(),
                            values: vec![Val::Text(text.clone()), Val::Text(other.clone())],
                        });
                    }
                }
            }
            samples.push(Val::Outcome {
                head: Head::Named("other".into()),
                values: Vec::new(),
            });
            samples
        }
        Shape::List(_) | Shape::ListOf(_) => Vec::new(),
    }
}

/// The items of a term given to a value: `a & b`, `(a, b)`, with named
/// items for other text. `None` for one value.
fn items_of(term: &Term) -> Option<Vec<(String, String)>> {
    let each = match term {
        Term::Side(each) | Term::Sequence(each) => each,
        Term::Item { name, text } => return Some(vec![(name.clone(), text.clone())]),
        _ => return None,
    };
    each.iter()
        .map(|term| match term {
            Term::Name {
                module: None,
                name,
                arguments: None,
                ..
            } => Some((name.clone(), name.clone())),
            Term::Item { name, text } => Some((name.clone(), text.clone())),
            _ => None,
        })
        .collect()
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

fn term_uses_machine_param(term: &Term, machines: &BTreeMap<String, Taken<'_>>) -> bool {
    if machines.is_empty() {
        return false;
    }
    match term {
        Term::Side(each) | Term::Sequence(each) => each
            .iter()
            .any(|term| term_uses_machine_param(term, machines)),
        Term::Name {
            module,
            name,
            arguments,
            ..
        } => {
            (module.is_none() && machines.contains_key(name))
                || arguments.iter().flatten().any(|argument| match argument {
                    Argument::Given(term) | Argument::Named { given: term, .. } => {
                        term_uses_machine_param(term, machines)
                    }
                    Argument::Written { body, .. } => term_uses_machine_param(body, machines),
                    Argument::Rename(_) => false,
                })
        }
        _ => false,
    }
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

fn is_value_type(ty: &TypeExpression) -> bool {
    matches!(
        ty,
        TypeExpression::Text
            | TypeExpression::Number
            | TypeExpression::Named(_)
            | TypeExpression::List(_)
    ) && !matches!(ty, TypeExpression::List(each) if each.len() != 1 || !is_value_type(&each[0]))
}

fn literal_value(literal: &Literal) -> Val {
    match literal {
        Literal::Word(word) => Val::Text(word.clone()),
        Literal::Number(number) => Val::Number(*number),
        Literal::Text(text) => Val::Text(text.clone()),
    }
}

/// A value the run gives a parameter of the entry, as its type.
fn given_as(value: &Val, ty: &Ty) -> Option<Val> {
    match (ty, value) {
        (Ty::Number, Val::Number(_)) | (Ty::Text, Val::Text(_)) => Some(value.clone()),
        (Ty::Number, Val::Text(text)) => text.trim().parse().ok().map(Val::Number),
        (Ty::Text, Val::Number(number)) => Some(Val::Text(number.to_string())),
        (Ty::Any, value) => Some(value.clone()),
        (ty, value) => Reading::Any
            .read(value)
            .filter(|_| ty_fits(&value_ty(value), ty)),
    }
}

/// A type, with its article, for messages.
fn a_ty(ty: &Ty) -> String {
    match ty {
        Ty::Text => "text".into(),
        ty => format!("a {ty}"),
    }
}

/// How a term is written, for messages.
fn shown_term(term: &Term) -> String {
    match term {
        Term::Text(text) => format!("\"{text}\""),
        Term::Number(number) => number.to_string(),
        Term::Name { module, name, .. } => match module {
            Some(module) => format!("{module}.{name}"),
            None => name.clone(),
        },
        Term::Value { name, field, .. } => match field {
            Some(field) => format!("{name}.{field}"),
            None => name.clone(),
        },
        Term::Record { ty, .. } => format!("{ty}(…)"),
        Term::Item { name, .. } => name.clone(),
        Term::Unit => "()".into(),
        Term::Side(each) => each.iter().map(shown_term).collect::<Vec<_>>().join(" & "),
        Term::Sequence(each) => format!(
            "({})",
            each.iter().map(shown_term).collect::<Vec<_>>().join(", ")
        ),
    }
}

/// How patterns are written, for messages and what is drawn.
pub(crate) fn written_patterns(patterns: &[Pattern]) -> String {
    patterns
        .iter()
        .map(written_pattern)
        .collect::<Vec<_>>()
        .join(" | ")
}

fn written_pattern(pattern: &Pattern) -> String {
    let (core, bind) = match pattern {
        Pattern::Outcome { head, fields, bind } => {
            let mut core = head_name(head).to_owned();
            if let Some(fields) = fields {
                let each: Vec<String> = fields.iter().map(written_field).collect();
                core = format!("{core}({})", each.join(", "));
            }
            (core, bind)
        }
        Pattern::Kind { bind } => ("@".into(), bind),
        Pattern::Anything { bind } => ("*".into(), bind),
        Pattern::List { fields, bind } => {
            let each: Vec<String> = fields.iter().map(written_field).collect();
            (format!("[{}]", each.join(", ")), bind)
        }
    };
    match bind {
        Some(bind) => format!("{core} as {bind}"),
        None => core,
    }
}

fn written_field(field: &PatternField) -> String {
    match field {
        PatternField::Literal(Literal::Word(word)) => word.clone(),
        PatternField::Literal(Literal::Number(number)) => number.to_string(),
        PatternField::Literal(Literal::Text(text)) => format!("\"{text}\""),
        PatternField::Bind { name, ty: None } => name.clone(),
        PatternField::Bind { name, ty: Some(ty) } => format!("{name}: {}", written_type(ty)),
        PatternField::Any => "*".into(),
        PatternField::Rest => "...".into(),
        PatternField::Pattern(pattern) => written_pattern(pattern),
    }
}

fn written_type(ty: &TypeExpression) -> String {
    match ty {
        TypeExpression::Text => "Text".into(),
        TypeExpression::Number => "Number".into(),
        TypeExpression::Named(name) => name.clone(),
        TypeExpression::List(each) => format!(
            "[{}]",
            each.iter().map(written_type).collect::<Vec<_>>().join(", ")
        ),
        TypeExpression::Union(each) => each
            .iter()
            .map(written_type)
            .collect::<Vec<_>>()
            .join(" | "),
        TypeExpression::Outcome { head, fields } => match fields {
            None => head_name(head).to_owned(),
            Some(fields) => {
                let each: Vec<String> = fields
                    .iter()
                    .map(|field| match field {
                        TypeField::Type(ty) => written_type(ty),
                        TypeField::Literal(Literal::Word(word)) => word.clone(),
                        TypeField::Literal(Literal::Number(number)) => number.to_string(),
                        TypeField::Literal(Literal::Text(text)) => format!("\"{text}\""),
                        TypeField::Rest => "...".into(),
                    })
                    .collect();
                format!("{}({})", head_name(head), each.join(", "))
            }
        },
    }
}

/// How an end is written.
fn written_ending(ending: &Ending) -> String {
    match ending {
        Ending::Value(name) => name.clone(),
        Ending::Outcome { head, values } if values.is_empty() => head_name(head).to_owned(),
        Ending::Outcome { head, values } => {
            let each: Vec<String> = values.iter().map(shown_term).collect();
            format!("{}({})", head_name(head), each.join(", "))
        }
    }
}
