//! Compiling: turning planned calls, sequences, parallel lists, states,
//! patterns, arms, renames and targets into states of a flat machine.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use crate::explore::samples;
use crate::print::{written_ending, written_patterns};
use crate::syntax::{
    Argument, Body, Cap, Ending, Head, Literal, MachineDefinition, Parameter, Pattern,
    PatternField, Place, Rename, StateDefinition, Step as Written, Target, Term,
};
use crate::types::{FieldTy, Fields, Shape, Space, Ty, TypedPat, ty_fits, unify_ty};
use crate::value::{Expr, Pat, PatField, Val};
use crate::{Call, Does, Flat, Rule, To, WHOLE};

use super::{
    Callee, Expanding, Inner, Known, Level, Plan, Run, Scope, Then, a_ty, has_machine_params,
    literal_value, parameter_name, plain,
};

impl<'p> Expanding<'p> {
    /// A pattern, as a run matches it. Each name it takes is said once, and
    /// typed bindings record their resolved types in `typed`.
    pub(super) fn pattern(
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
    pub(super) fn compile(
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
    pub(super) fn renames(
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
    pub(super) fn ending(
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
    pub(super) fn parallel(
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
    pub(super) fn machine_states(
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
