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
use crate::{Branch, BranchDep, Call, Does, Flat, Rule, To, WHOLE};

use super::plan::plan_label;
use super::{
    Callee, Expanding, FoldPlan, ForEachPlan, Inner, Known, Level, Plan, Run, Scope, Then, a_ty,
    has_machine_params, literal_value, parameter_name, plain,
};

impl<'p> Expanding<'p> {
    /// A pattern, as a run matches it. Each name it takes is said once, and
    /// typed bindings record their resolved types in `typed`.
    pub(super) fn pattern(
        &mut self,
        pattern: &Pattern,
        module: usize,
        type_params: &BTreeMap<String, Space>,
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
                        .map(|field| {
                            self.pattern_field(field, module, type_params, names, typed, &mut wrong)
                        })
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
                    .map(|field| {
                        self.pattern_field(field, module, type_params, names, typed, &mut wrong)
                    })
                    .collect(),
                bind: bind(name, names, &mut wrong),
            },
            Pattern::Literal { value, bind: name } => Pat::Literal {
                value: literal_value(value),
                bind: bind(name, names, &mut wrong),
            },
            Pattern::Bind { name, ty } => {
                if !names.insert(name.clone()) {
                    wrong.push(format!("{name} is taken twice in one pattern"));
                }
                let reading = ty.as_ref().map(|ty| {
                    let ty = self.value_type(ty, module, type_params);
                    typed.insert(name.clone(), ty.clone());
                    self.reading(&ty)
                });
                Pat::Bind {
                    name: name.clone(),
                    reading,
                }
            }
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
        type_params: &BTreeMap<String, Space>,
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
                    let ty = self.value_type(ty, module, type_params);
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
                PatField::Pattern(self.pattern(pattern, module, type_params, names, typed))
            }
        }
    }

    /// Checks that alternatives joined by `|` take the same names with
    /// compatible types, and returns the matched space and unified bindings.
    pub(super) fn alternative_bindings(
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

    /// Compiles a plan under `prefix`, so that its outcome goes where `then`
    /// says. Returns what starts it, and what it ends with.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn compile(
        &mut self,
        plan: Plan<'p>,
        prefix: &str,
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
            Plan::One(run) => self.compile_run(*run, prefix, then, within, ends),
            Plan::Named {
                name,
                item,
                explicit: true,
                place: label_place,
                plan,
            } => match *plan {
                Plan::One(mut run) if run.item.is_none() => {
                    run.name = name;
                    self.compile_run(*run, prefix, then, within, ends)
                }
                Plan::ForEach(fe) => {
                    let state_name = format!("{prefix}{name}");
                    self.compile_for_each(fe, &state_name, then, within, module, label_place, ends)
                }
                Plan::Fold(fold) => {
                    let state_name = format!("{prefix}{name}");
                    self.compile_fold(fold, &state_name, then, within, module, label_place, ends)
                }
                Plan::Named {
                    explicit: false,
                    plan: inner,
                    ..
                } => {
                    let sub = format!("{prefix}{name}/");
                    self.compile(*inner, &sub, then, within, module, label_place, ends)
                }
                other => {
                    let sub = format!("{prefix}{}/", segment(&name, &item));
                    self.compile(other, &sub, then, within, module, label_place, ends)
                }
            },
            Plan::Named {
                name,
                item,
                explicit: false,
                place: wrap_place,
                plan,
            } => {
                let sub = format!("{prefix}{}/", segment(&name, &item));
                self.compile(*plan, &sub, then, within, module, wrap_place, ends)
            }
            Plan::Sequence(mut plans) => {
                self.disambiguate_siblings(&mut plans, false, module, place);
                let mut next: Option<To> = None;
                let mut space = Space::default();
                let mut starts = Vec::new();
                while let Some(plan) = plans.pop() {
                    if matches!(plan, Plan::Side(_)) {
                        self.refuse(module, place, "in a sequence, a list side by side is not a success: join it with all or any");
                        continue;
                    }
                    if let Plan::ForEach(fe) = &plan {
                        let kw = if fe.sequential { "each" } else { "for" };
                        self.refuse(
                            module,
                            place,
                            format!(
                                "in a sequence, a `{kw}` list is not a success: join it with all or any"
                            ),
                        );
                        continue;
                    }
                    let then = match &next {
                        None => then.clone(),
                        Some(ok) => Then::Next {
                            ok: Box::new(ok.clone()),
                            rest: Box::new(then.clone()),
                        },
                    };
                    let (to, plan_space) =
                        self.compile(plan, prefix, &then, within, module, place, ends);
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
            Plan::ForEach(fe) => {
                let kw = if fe.sequential { "each" } else { "for" };
                let state_name = format!("{prefix}{kw}-{}", fe.item);
                let for_place = fe.place;
                self.compile_for_each(fe, &state_name, then, within, module, for_place, ends)
            }
            Plan::Fold(fold) => {
                let state_name = format!("{prefix}{}", fold.state_name);
                let fold_place = fold.place;
                self.compile_fold(fold, &state_name, then, within, module, fold_place, ends)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn compile_for_each(
        &mut self,
        fe: ForEachPlan<'p>,
        state_name: &str,
        then: &Then,
        within: &[Call],
        module: usize,
        place: Place,
        ends: &mut BTreeSet<String>,
    ) -> (To, Space) {
        let (does, space) = self.for_each(fe, module, place);
        let mut step = plain(does);
        step.arms = then.arms(ends);
        step.within = within.to_vec();
        self.keep(state_name, step, module, place);
        (
            To::Enter {
                state: state_name.to_owned(),
                binds: Vec::new(),
            },
            space,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn compile_fold(
        &mut self,
        fold: FoldPlan<'p>,
        state_name: &str,
        then: &Then,
        within: &[Call],
        module: usize,
        place: Place,
        ends: &mut BTreeSet<String>,
    ) -> (To, Space) {
        let (does, space) = self.fold(fold, module, place);
        let mut step = plain(does);
        step.arms = then.arms(ends);
        step.within = within.to_vec();
        self.keep(state_name, step, module, place);
        (
            To::Enter {
                state: state_name.to_owned(),
                binds: Vec::new(),
            },
            space,
        )
    }

    /// Compiles the body plan of a `for`, `each`, or `each ... with` loop into
    /// its own `Flat` and outcome space.
    fn compile_loop_body(
        &mut self,
        body: Plan<'p>,
        item: String,
        module: usize,
        place: Place,
    ) -> (Flat, Space) {
        let body_name = plan_label(&body).to_owned();
        self.flats.push(BTreeMap::new());
        let mut ends = BTreeSet::new();
        let then = Then::End("^".into());
        let (start, body_space) = match body {
            Plan::Side(_) => {
                let (does, space) = self.parallel(body, "", module, place);
                let mut step = plain(does);
                step.arms = then.arms(&mut ends);
                self.keep("parallel", step, module, place);
                ("parallel".to_owned(), space)
            }
            body => {
                let (to, space) = self.compile(body, "", &then, &[], module, place, &mut ends);
                let start = match to {
                    To::Enter { state, binds } if binds.is_empty() => state,
                    to => {
                        self.keep("body", plain(Does::Call { start: to }), module, place);
                        "body".to_owned()
                    }
                };
                (start, space)
            }
        };
        for end in ends {
            self.keep(&end, plain(Does::End {}), module, place);
        }
        let states = self.flats.pop().expect("a loop body under way");
        (
            Flat {
                machine: body_name,
                item: Some(item),
                start,
                states,
            },
            body_space,
        )
    }

    /// Compiles a dynamic `for` or `each` comprehension into a `Does::ForEach`
    /// state body `Flat` and its `[BodySpace]` outcome space.
    pub(super) fn for_each(
        &mut self,
        fe: ForEachPlan<'p>,
        module: usize,
        place: Place,
    ) -> (Does, Space) {
        let (body, body_space) = self.compile_loop_body(*fe.body, fe.item, module, place);
        (
            Does::ForEach(Box::new(crate::ForEach {
                items: fe.items,
                slot: fe.slot,
                sequential: fe.sequential,
                body,
            })),
            Space::of(vec![Space::list_of(body_space)]),
        )
    }

    /// Compiles a stateful sequential fold (`each ... with`) into a
    /// `Does::Fold` state and its `@ok(T) | Rest` outcome space.
    pub(super) fn fold(
        &mut self,
        fold: FoldPlan<'p>,
        module: usize,
        place: Place,
    ) -> (Does, Space) {
        let (body, body_space) = self.compile_loop_body(*fold.body, fold.item, module, place);
        let space = self.check_fold_space(
            &body_space,
            &fold.init_ty,
            &fold.acc,
            fold.module,
            fold.place,
            true,
        );
        (
            Does::Fold(Box::new(crate::Fold {
                items: fold.items,
                slot: fold.slot,
                init: fold.init,
                acc_slot: fold.acc_slot,
                body,
            })),
            space,
        )
    }

    /// Compiles one call: the state that holds where its outcome goes, and
    /// what it calls.
    fn compile_run(
        &mut self,
        run: Run<'p>,
        prefix: &str,
        then: &Then,
        within: &[Call],
        ends: &mut BTreeSet<String>,
    ) -> (To, Space) {
        let name = format!("{prefix}{}", segment(&run.name, &run.item));
        let header_space = self.callee_space(&run);
        let arms = then.arms(ends);
        let mut inside = within.to_vec();
        inside.push(Call {
            state: prefix.trim_end_matches('/').to_owned(),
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
            } if self.modular && around.is_none() => {
                let body_space = if has_machine_params(machine)
                    && matches!(&machine.body, Body::States(body) if body.inner.is_empty())
                {
                    self.specialize_space(module, machine, &run.scope)
                        .unwrap_or(header_space)
                } else {
                    header_space
                };
                let (renames, space) =
                    self.renames(&run.renames, &body_space, run.module, run.place, &run.name);
                let mut step = plain(Does::Open {});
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
                    let (does, work_space, missing_limit) =
                        self.work(written, &run.scope, &machine.name, module, machine.place);
                    if let Some(header) = &machine.ends {
                        let header = self.space(header, module, &run.scope.declared_type_params);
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
                    if let Some(name) = missing_limit {
                        step.missing.insert(name);
                    }
                    step.samples = samples(&work_space, &renames, &arms);
                    step.renames = renames;
                    step.arms = arms;
                    step.within = within.to_vec();
                    (step, space)
                }
                Body::States(_) => {
                    let concrete_type_params = run.scope.concrete_type_params.clone();
                    let header = match &machine.ends {
                        Some(header) => self.space(header, module, &run.scope.declared_type_params),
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
                            .map(|space| space.substitute(&concrete_type_params))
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
        let empty_tp = BTreeMap::new();
        for rename in renames {
            let compiled: Vec<(Pat, BTreeMap<String, Ty>)> = rename
                .patterns
                .iter()
                .map(|pattern| {
                    let mut names = BTreeSet::new();
                    let mut typed = BTreeMap::new();
                    let pat = self.pattern(pattern, module, &empty_tp, &mut names, &mut typed);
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
                declared_type_params: BTreeMap::new(),
                concrete_type_params: BTreeMap::new(),
            };
            let (expr, ty) = self.ending(&rename.to, &scope, place, &matched);
            let patterns: Vec<Pat> = compiled.iter().map(|(pat, _)| pat.clone()).collect();
            rules.push(Rule {
                early: false,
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

    /// A parallel state: one flat machine for each machine of the list, with
    /// optional DAG dependencies on earlier branches, and the list of their
    /// outcomes.
    pub(super) fn parallel(
        &mut self,
        plan: Plan<'p>,
        prefix: &str,
        module: usize,
        place: Place,
    ) -> (Does, Space) {
        let Plan::Side(items) = plan else {
            unreachable!("a parallel state runs a list");
        };
        let mut plans = Vec::with_capacity(items.len());
        let mut afters: Vec<Option<BranchDep>> = Vec::with_capacity(items.len());
        let mut after_places: Vec<Place> = Vec::with_capacity(items.len());
        for item in items {
            plans.push(item.plan);
            afters.push(item.after);
            after_places.push(item.after_place);
        }
        self.disambiguate_siblings(&mut plans, true, module, place);
        let mut branches = Vec::new();
        let mut spaces = Vec::new();
        for (plan, after) in plans.into_iter().zip(&afters) {
            let (machine, item, end) = branch_meta(&plan, prefix);
            self.flats.push(BTreeMap::new());
            let mut ends = BTreeSet::new();
            let (to, space) = self.compile(
                plan,
                prefix,
                &Then::End(end.clone()),
                &[],
                module,
                place,
                &mut ends,
            );
            for end in ends {
                self.keep(&end, plain(Does::End {}), module, place);
            }
            let start = match to {
                To::Enter { state, binds } if binds.is_empty() => state,
                to => {
                    let start = end.strip_suffix("/^").unwrap_or(&end).to_owned();
                    self.keep(&start, plain(Does::Call { start: to }), module, place);
                    start
                }
            };
            let states = self.flats.pop().expect("a branch under way");
            branches.push(Branch {
                flat: Flat {
                    machine,
                    item,
                    start,
                    states,
                },
                after: after.clone(),
            });
            spaces.push(space);
        }
        let mut named: BTreeSet<&str> = BTreeSet::new();
        let mut twice = Vec::new();
        for branch in &branches {
            for state in branch.flat.states.keys() {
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
        let names: Vec<String> = branches
            .iter()
            .map(|branch| branch.flat.machine.clone())
            .collect();
        let origins: Vec<(usize, Place)> = after_places.iter().map(|&p| (module, p)).collect();
        let dag_space = self.check_dag_deps(spaces, afters, &names, &origins);
        (Does::Parallel(branches), dag_space)
    }

    /// Disambiguates colliding unnamed siblings in source order (`-1`, `-2`, …),
    /// wraps anonymous parallel branches (`1`, `2`, …), and refuses duplicate
    /// explicit labels.
    fn disambiguate_siblings(
        &mut self,
        plans: &mut [Plan<'p>],
        for_parallel: bool,
        module: usize,
        place: Place,
    ) {
        let mut explicit_labels: BTreeSet<String> = BTreeSet::new();
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for plan in plans.iter_mut() {
            if let Plan::Named {
                name,
                explicit: true,
                place: label_place,
                ..
            } = plan
                && !explicit_labels.insert(name.clone())
            {
                self.refuse(
                    module,
                    *label_place,
                    format!("two steps are labeled `{name}`"),
                );
                // Disambiguate internally after reporting so compilation
                // does not emit cascade state-name collision errors.
                let mut n = 2usize;
                while !explicit_labels.insert(format!("{name}-{n}")) {
                    n += 1;
                }
                *name = format!("{name}-{n}");
            }
            if let Some(key) = sibling_key(plan) {
                *counts.entry(key).or_default() += 1;
            }
        }
        let mut taken: BTreeSet<String> = explicit_labels.clone();
        let mut taken_roots: BTreeSet<String> = explicit_labels.clone();
        for plan in plans.iter() {
            if matches!(plan, Plan::Named { explicit: true, .. }) {
                continue;
            }
            if let Some(key) = sibling_key(plan)
                && counts[&key] == 1
                && root_segment(plan).is_none_or(|root| !explicit_labels.contains(root))
            {
                taken.insert(key);
                if let Some(root) = root_segment(plan) {
                    taken_roots.insert(root.to_owned());
                }
            }
        }
        let mut anon = 0usize;
        for plan in plans.iter_mut() {
            if matches!(plan, Plan::Named { explicit: true, .. }) {
                continue;
            }
            if let Some(key) = sibling_key(plan) {
                if let Some(root) = root_segment(plan).map(str::to_owned)
                    && explicit_labels.contains(&root)
                {
                    let mut n = 1usize;
                    let tail = key.strip_prefix(&root).unwrap_or("");
                    loop {
                        let candidate_root = format!("{root}-{n}");
                        let candidate_key = format!("{candidate_root}{tail}");
                        if !taken_roots.contains(&candidate_root) && !taken.contains(&candidate_key)
                        {
                            suffix_root(plan, n);
                            taken_roots.insert(candidate_root);
                            taken.insert(candidate_key);
                            break;
                        }
                        n += 1;
                    }
                } else if counts[&key] > 1 {
                    let mut n = 1usize;
                    loop {
                        let candidate = format!("{key}-{n}");
                        let root_conflict =
                            !candidate.contains('/') && taken_roots.contains(&candidate);
                        if !taken.contains(&candidate) && !root_conflict {
                            suffix_leaf(plan, n);
                            if !candidate.contains('/') {
                                taken_roots.insert(candidate.clone());
                            }
                            taken.insert(candidate);
                            break;
                        }
                        n += 1;
                    }
                }
            } else if for_parallel {
                anon += 1;
                let inner = std::mem::replace(plan, Plan::Unit);
                *plan = Plan::Named {
                    name: anon.to_string(),
                    item: None,
                    explicit: false,
                    place,
                    plan: Box::new(inner),
                };
            }
        }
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
        for arm in &body.shared {
            if arm.early {
                self.refuse(
                    module,
                    arm.place,
                    "early arms (`!`) belong on a parallel state, not as shared arms",
                );
            }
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
                    Some(ty) => self.value_type(ty, module, &seen.declared_type_params),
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
        let (does, mut space, declared, mut missing_limit) = match &state.step {
            Written::Run(term) => {
                let declared = self.declared_term_space(term, &seen, module, state.place);
                let plan = self.plan(term, &seen, module, state.place);
                let step_prefix = format!("{name}/");
                let (does, space) = match plan {
                    Plan::Side(_) => self.parallel(plan, &step_prefix, module, state.place),
                    Plan::ForEach(fe) => self.for_each(fe, module, state.place),
                    Plan::Fold(fold) => self.fold(fold, module, state.place),
                    plan => {
                        let (start, space) = self.compile(
                            plan,
                            &step_prefix,
                            &Then::Feed(name.clone()),
                            within,
                            module,
                            state.place,
                            ends,
                        );
                        (Does::Call { start }, space)
                    }
                };
                (does, space, declared, None)
            }
            Written::Match(term) => {
                let (expr, ty) = match self.value(term, &seen, state.place) {
                    Some(known) => (known.expr, known.ty),
                    None => (Expr::Missing("?".into()), Ty::Any),
                };
                let space = Space::from_ty(&ty);
                (Does::Match(expr), space, None, None)
            }
            written => {
                let (does, space, missing_limit) =
                    self.work(written, &seen, &state.name, module, state.place);
                (does, space, None, missing_limit)
            }
        };
        let mut reach = declared.unwrap_or_else(|| space.clone());
        let step_limit = match &state.limit {
            None => None,
            Some(limit) => match &state.step {
                Written::Wait { .. } => {
                    self.refuse(
                        module,
                        state.place,
                        "put a wait's time limit after `? …`, not on the state header",
                    );
                    None
                }
                Written::Run(_) | Written::Match(_) => {
                    self.refuse(
                        module,
                        state.place,
                        "a time limit applies to work states (`$`, `[…]`, `{…}`), not calls, parallel lists, or `match`",
                    );
                    None
                }
                Written::Command(_) | Written::Arguments(_) | Written::Data(_) => {
                    let (resolved, missing_name) =
                        self.resolve_limit(limit, &seen, module, state.place);
                    if let Some(missing_name) = missing_name {
                        missing_limit = Some(missing_name);
                    }
                    space.add(Space::outcome(Head::Timeout, Vec::new()));
                    reach.add(Space::outcome(Head::Timeout, Vec::new()));
                    resolved
                }
            },
        };
        let mut missing_cap: Option<String> = None;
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
                }) if number > 0 => match u32::try_from(number) {
                    Ok(number) => Some(number),
                    Err(_) => {
                        self.refuse(
                            module,
                            state.place,
                            format!("[{value}]: a cap is from 1 to 4294967295"),
                        );
                        None
                    }
                },
                Some(Known {
                    expr: Expr::Missing(missing_name),
                    ty: Ty::Number,
                    ..
                }) => {
                    missing_cap = Some(missing_name);
                    Some(1)
                }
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
        let is_parallel = !matches!(does, Does::Match(_))
            && (matches!(does, Does::Parallel(_) | Does::ForEach(_)) || reach.is_list());
        let arms = self.arms(
            module,
            machine,
            body,
            state,
            &seen,
            prefix,
            &space,
            &reach,
            is_parallel,
            thens,
            headers,
            ends,
            shared_reached,
        );
        let mut step = plain(does);
        if let Some(missing_name) = missing_limit {
            step.missing.insert(missing_name);
        }
        if let Some(missing_name) = missing_cap {
            step.missing.insert(missing_name);
        }
        if let Does::Wait(asking) = &mut step.does {
            asking.answers = answers(&arms);
        }
        if !self.modular && matches!(step.does, Does::Work(_) | Does::Wait(_) | Does::Match(_)) {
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
        step.limit = step_limit;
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
        is_parallel: bool,
        thens: &[Then],
        headers: &[Level],
        ends: &mut BTreeSet<String>,
        shared_reached: &mut [bool],
    ) -> Vec<Rule> {
        let same_space = space == reach;
        let mut left = space.clone();
        let mut reach_left = reach.clone();
        let mut early_left = space.clone();
        let mut early_reach_left = reach.clone();
        let mut rules = Vec::new();
        let own = state.arms.len();
        let mut last_written = String::new();
        let mut seen_normal = false;
        for (index, arm) in state.arms.iter().chain(&body.shared).enumerate() {
            let shared = index >= own;
            self.here = arm.place;
            let compiled: Vec<(Pat, BTreeMap<String, Ty>)> = arm
                .patterns
                .iter()
                .map(|pattern| {
                    let mut names = BTreeSet::new();
                    let mut typed = BTreeMap::new();
                    let pat = self.pattern(
                        pattern,
                        module,
                        &scope.declared_type_params,
                        &mut names,
                        &mut typed,
                    );
                    (pat, typed)
                })
                .collect();
            if !shared {
                if arm.early {
                    if !is_parallel {
                        self.refuse(
                            module,
                            arm.place,
                            "early arms (`!`) can only appear on a parallel state",
                        );
                    }
                    if seen_normal {
                        self.refuse(
                            module,
                            arm.place,
                            "early arms (`!`) must appear before normal arms",
                        );
                    }
                    for (pat, _) in &compiled {
                        match pat {
                            Pat::List { fields, bind } => {
                                if bind.is_some() {
                                    self.refuse(
                                        module,
                                        arm.place,
                                        "an early arm cannot bind the whole list with `as`: unfinished branches have no outcome",
                                    );
                                }
                                if fields.iter().all(|field| *field == PatField::Rest) {
                                    self.refuse(
                                        module,
                                        arm.place,
                                        "an early arm must match at least one finished branch",
                                    );
                                }
                            }
                            _ => {
                                self.refuse(
                                    module,
                                    arm.place,
                                    "an early arm must match a list pattern",
                                );
                            }
                        }
                    }
                    if matches!(arm.target, Target::End { ending: None, .. }) {
                        self.refuse(
                            module,
                            arm.place,
                            "an early arm must name the outcome it ends with: unfinished branches have no whole list",
                        );
                    }
                } else {
                    seen_normal = true;
                }
            }
            let raw_written = written_patterns(&arm.patterns);
            let written = if arm.early {
                format!("!{raw_written}")
            } else {
                raw_written
            };
            let is_early = !shared && arm.early;
            let active_reach = if is_early {
                &early_reach_left
            } else {
                &reach_left
            };
            let active_left = if is_early { &early_left } else { &left };
            let reachable = compiled
                .iter()
                .any(|(pat, typed)| active_reach.may_typed(&TypedPat { pat, types: typed }));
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
                self.alternative_bindings(&compiled, active_reach, module, arm.place, true);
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
                .any(|(pat, typed)| active_left.may_typed(&TypedPat { pat, types: typed }))
            {
                let (matched, bound) =
                    self.alternative_bindings(&compiled, active_left, module, arm.place, false);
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
                early: arm.early,
                patterns,
                written: written.clone(),
                to,
            });
            for (pat, typed) in &compiled {
                let tp = TypedPat { pat, types: typed };
                left = left.minus_typed(&tp);
                reach_left = reach_left.minus_typed(&tp);
                if is_early {
                    early_left = early_left.minus_early_typed(&tp);
                    early_reach_left = early_reach_left.minus_early_typed(&tp);
                }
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
            if let Pattern::Literal { value, .. } = pattern {
                for shape in &space.0 {
                    if let Shape::Value { ty, .. } = shape {
                        if let (Literal::Text(text), Ty::Number) = (value, ty) {
                            return format!(
                                "\"{text}\" is text, and the value it stands for is a Number"
                            );
                        }
                        if let (Literal::Number(number), Ty::Text) = (value, ty) {
                            return format!(
                                "{number} is a number, and the value it stands for is text"
                            );
                        }
                    }
                }
            }
            if let Pattern::Outcome {
                head: Head::Named(word),
                fields: None,
                ..
            } = pattern
                && space
                    .0
                    .iter()
                    .all(|shape| matches!(shape, Shape::Value { ty: Ty::Text, .. }))
                && !space.0.is_empty()
            {
                return format!(
                    "{word} is an outcome, not text: quote it as \"{word}\" to match Text"
                );
            }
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
                Some(ty) => self.value_type(ty, module, &scope.declared_type_params),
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

fn segment(name: &str, item: &Option<String>) -> String {
    match item {
        Some(item) => format!("{name}/{item}"),
        None => name.to_owned(),
    }
}

fn sibling_key(plan: &Plan<'_>) -> Option<String> {
    match plan {
        Plan::One(run) => Some(segment(&run.name, &run.item)),
        Plan::Named {
            name,
            explicit: true,
            ..
        } => Some(name.clone()),
        Plan::Named {
            name,
            item,
            explicit: false,
            plan,
            ..
        } => {
            let seg = segment(name, item);
            if matches!(
                plan.as_ref(),
                Plan::One(_)
                    | Plan::Named {
                        explicit: false,
                        ..
                    }
            ) && let Some(child) = sibling_key(plan)
            {
                Some(format!("{seg}/{child}"))
            } else {
                Some(seg)
            }
        }
        Plan::Fold(fold) => Some(fold.state_name.clone()),
        Plan::Unit | Plan::Sequence(_) | Plan::Side(_) | Plan::ForEach(_) => None,
    }
}

fn root_segment<'a>(plan: &'a Plan<'_>) -> Option<&'a str> {
    match plan {
        Plan::One(run) => Some(&run.name),
        Plan::Named { name, .. } => Some(name),
        Plan::Fold(fold) => Some(&fold.state_name),
        Plan::Unit | Plan::Sequence(_) | Plan::Side(_) | Plan::ForEach(_) => None,
    }
}

fn suffix_leaf(plan: &mut Plan<'_>, suffix: usize) {
    match plan {
        Plan::One(run) => match &mut run.item {
            Some(item) => *item = format!("{item}-{suffix}"),
            None => run.name = format!("{}-{suffix}", run.name),
        },
        Plan::Fold(fold) => fold.state_name = format!("{}-{suffix}", fold.state_name),
        Plan::Named {
            name,
            item,
            explicit: false,
            plan,
            ..
        } => {
            if matches!(
                plan.as_ref(),
                Plan::One(_)
                    | Plan::Named {
                        explicit: false,
                        ..
                    }
            ) {
                suffix_leaf(plan, suffix);
            } else if let Some(item) = item {
                *item = format!("{item}-{suffix}");
            } else {
                *name = format!("{name}-{suffix}");
            }
        }
        _ => {}
    }
}

fn suffix_root(plan: &mut Plan<'_>, suffix: usize) {
    match plan {
        Plan::One(run) => run.name = format!("{}-{suffix}", run.name),
        Plan::Named { name, .. } => *name = format!("{name}-{suffix}"),
        Plan::Fold(fold) => fold.state_name = format!("{}-{suffix}", fold.state_name),
        _ => {}
    }
}

fn branch_meta(plan: &Plan<'_>, prefix: &str) -> (String, Option<String>, String) {
    match plan {
        Plan::One(run) => (
            run.name.clone(),
            run.item.clone(),
            format!("{prefix}{}/^", segment(&run.name, &run.item)),
        ),
        Plan::Named {
            name,
            explicit: true,
            ..
        } => (name.clone(), None, format!("{prefix}{name}/^")),
        Plan::Named {
            name,
            item,
            explicit: false,
            plan,
            ..
        } => {
            if matches!(
                plan.as_ref(),
                Plan::One(_)
                    | Plan::Named {
                        explicit: false,
                        ..
                    }
            ) {
                let sub = format!("{prefix}{}/", segment(name, item));
                branch_meta(plan, &sub)
            } else {
                (
                    name.clone(),
                    item.clone(),
                    format!("{prefix}{}/^", segment(name, item)),
                )
            }
        }
        Plan::Fold(fold) => (
            fold.state_name.clone(),
            None,
            format!("{prefix}{}/^", fold.state_name),
        ),
        Plan::Unit | Plan::Sequence(_) | Plan::Side(_) | Plan::ForEach(_) => {
            unreachable!("anonymous branches are named before compiling")
        }
    }
}
