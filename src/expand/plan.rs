//! Call planning: resolving machine names, binding Python-style arguments
//! and items, checking that machine arguments fit their parameters, and
//! deriving declared and specialized outcome spaces.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use crate::BranchDep;
use crate::graph::written_pat;
use crate::load::Name;
use crate::print::shown_term;
use crate::syntax::{
    Argument, Body, Cap, Definition, Dep, Head, Limit, MachineDefinition, Parameter, Place, Rename,
    Step as Written, Target, Term,
};
use crate::types::{
    DagState, FieldTy, Fields, Shape, Space, Ty, TypedPat, infer_space, infer_ty, ty_fits, unify_ty,
};
use crate::value::{Expr, Pat, Val};

use super::{
    Callee, Expanding, FoldPlan, ForEachPlan, Given, Inner, Known, Level, Plan, Run, Scope,
    SideItem, Taken, Then, a_ty, has_machine_params, parameter_name,
};

impl<'p> Expanding<'p> {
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

    /// Plans what a term runs, where a scope is.
    pub(super) fn plan(
        &mut self,
        term: &'p Term,
        scope: &Scope<'p>,
        module: usize,
        place: Place,
    ) -> Plan<'p> {
        match term {
            Term::Unit => Plan::Unit,
            Term::Side(each) => {
                // Collect every branch name in this `&` list so forward
                // references can be distinguished from unknown names.
                let term_names: Vec<Option<&str>> = each
                    .iter()
                    .map(|term| match term {
                        Term::After { term, .. } => side_term_name(term),
                        other => side_term_name(other),
                    })
                    .collect();
                let last_after = each
                    .iter()
                    .rposition(|term| matches!(term, Term::After { .. }));
                let mut seen_indices: BTreeMap<&str, Option<Vec<usize>>> = BTreeMap::new();
                let mut items: Vec<SideItem<'p>> = Vec::new();
                let mut dag =
                    DagState::with_capacity(if last_after.is_some() { each.len() } else { 0 });
                for (pos, raw_term) in each.iter().enumerate() {
                    let (inner_term, dep_expr, dep_place) = match raw_term {
                        Term::After {
                            term,
                            after,
                            place: after_place,
                        } => (term.as_ref(), Some(after), *after_place),
                        other => (other, None, place),
                    };
                    let (resolved_dep, dep_bindings) = match dep_expr {
                        Some(dep) => self.resolve_dep(
                            dep,
                            pos,
                            &term_names,
                            &seen_indices,
                            dag.effective(),
                            scope,
                            module,
                        ),
                        None => (None, BTreeMap::new()),
                    };
                    let wrong_before = self.wrong.len();
                    let base = items.len();
                    let mut tracked: Vec<(String, (usize, String, String), bool)> = Vec::new();
                    let planned = if dep_bindings.is_empty() {
                        self.plan(inner_term, scope, module, place)
                    } else {
                        let mut branch_scope = scope.clone();
                        for (name, ty) in dep_bindings {
                            self.value_name(module, dep_place, &name);
                            if scope.values.contains_key(&name) {
                                self.refuse(
                                    module,
                                    dep_place,
                                    format!(
                                        "{name} is already a value that {} sees: values never change, so a name is taken once",
                                        scope.owner
                                    ),
                                );
                            }
                            let origin = (
                                module,
                                format!("{}:dag@{}", scope.owner, dep_place.line),
                                name.clone(),
                            );
                            let was_used = self.used.remove(&origin);
                            branch_scope.values.insert(
                                name.clone(),
                                Known {
                                    expr: Expr::Slot(format!("@dag:{name}")),
                                    ty,
                                    origin: Some(origin.clone()),
                                },
                            );
                            tracked.push((name, origin, was_used));
                        }
                        self.plan(inner_term, &branch_scope, module, place)
                    };
                    match planned {
                        Plan::Side(inner) => {
                            for mut sub in inner {
                                sub.after = match (sub.after, &resolved_dep) {
                                    (None, outer) => outer.clone(),
                                    (Some(mut inner_dep), None) => {
                                        inner_dep.shift(base);
                                        Some(inner_dep)
                                    }
                                    (Some(mut inner_dep), Some(outer)) => {
                                        inner_dep.shift(base);
                                        Some(BranchDep::All(vec![outer.clone(), inner_dep]))
                                    }
                                };
                                if dep_expr.is_some() {
                                    sub.after_place = dep_place;
                                }
                                items.push(sub);
                            }
                        }
                        plan => items.push(SideItem {
                            plan,
                            after: resolved_dep,
                            after_place: dep_place,
                        }),
                    }
                    for (name, origin, was_used) in tracked {
                        let used = self.used.remove(&origin);
                        if was_used {
                            self.used.insert(origin);
                        }
                        if !used && self.wrong.len() == wrong_before {
                            self.refuse(
                                module,
                                dep_place,
                                format!("{name} bound in `<` is never used"),
                            );
                        }
                    }
                    let added: Vec<usize> = (base..items.len()).collect();
                    if last_after.is_some_and(|last| pos < last) {
                        let saved_mod = self.modular;
                        self.modular = false;
                        for &idx in &added {
                            dag.push(self.plan_space(&items[idx].plan), items[idx].after.clone());
                        }
                        self.modular = saved_mod;
                    }
                    if let Some(name) = term_names[pos] {
                        seen_indices
                            .entry(name)
                            .and_modify(|existing| *existing = None)
                            .or_insert(Some(added));
                    }
                }
                if self.modular {
                    self.check_duplicate_labels(items.iter().map(|item| &item.plan), module);
                }
                Plan::Side(items)
            }
            Term::After {
                term,
                place: after_place,
                ..
            } => {
                self.refuse(
                    module,
                    *after_place,
                    "dependencies with `<` can only appear on branches of a `&` list",
                );
                self.plan(term, scope, module, *after_place)
            }
            Term::Sequence(each) => {
                let mut plans = Vec::new();
                for term in each {
                    match self.plan(term, scope, module, place) {
                        Plan::Sequence(inner) => plans.extend(inner),
                        plan => plans.push(plan),
                    }
                }
                if self.modular {
                    self.check_duplicate_labels(plans.iter(), module);
                    if plans.iter().any(|plan| matches!(plan, Plan::Side(_))) {
                        self.refuse(
                            module,
                            place,
                            "in a sequence, a list side by side is not a success: join it with all or any",
                        );
                    }
                    if let Some(Plan::ForEach(fe)) =
                        plans.iter().find(|plan| matches!(plan, Plan::ForEach(_)))
                    {
                        let kw = if fe.sequential { "each" } else { "for" };
                        self.refuse(
                            module,
                            place,
                            format!(
                                "in a sequence, a `{kw}` list is not a success: join it with all or any"
                            ),
                        );
                    }
                }
                Plan::Sequence(plans)
            }
            Term::ForEach {
                body,
                item,
                list,
                place: for_place,
            } => self.plan_each_loop(body, item, list, false, scope, module, *for_place),
            Term::Each {
                body,
                item,
                list,
                with: None,
                place: each_place,
            } => self.plan_each_loop(body, item, list, true, scope, module, *each_place),
            Term::Each {
                body,
                item,
                list,
                with: Some((acc, init)),
                place: each_place,
            } => {
                let (items, elem_ty) =
                    self.plan_list_expr(list, scope, module, *each_place, "each");
                let (init_expr, init_ty) = match self.value(init, scope, *each_place) {
                    Some(known) => (known.expr, known.ty),
                    None => (Expr::Missing("?".into()), Ty::Any),
                };
                self.value_name(module, *each_place, item);
                if scope.values.contains_key(item) {
                    self.refuse(
                        module,
                        *each_place,
                        format!(
                            "{item} is already a value that {} sees: values never change, so a name is taken once",
                            scope.owner
                        ),
                    );
                }
                self.value_name(module, *each_place, acc);
                if acc == item {
                    self.refuse(
                        module,
                        *each_place,
                        format!("{acc} cannot be both the item and the accumulator in `each`"),
                    );
                } else if scope.values.contains_key(acc) {
                    self.refuse(
                        module,
                        *each_place,
                        format!(
                            "{acc} is already a value that {} sees: values never change, so a name is taken once",
                            scope.owner
                        ),
                    );
                }
                let slot = format!("@for:{item}");
                let acc_slot = format!("@acc:{acc}");
                let item_origin = (
                    module,
                    format!("{}:each@{}", scope.owner, each_place.line),
                    item.clone(),
                );
                let acc_origin = (
                    module,
                    format!("{}:with@{}", scope.owner, each_place.line),
                    acc.clone(),
                );
                let mut body_scope = scope.clone();
                body_scope.values.insert(
                    item.clone(),
                    Known {
                        expr: Expr::Slot(slot.clone()),
                        ty: elem_ty,
                        origin: Some(item_origin.clone()),
                    },
                );
                if acc != item {
                    body_scope.values.insert(
                        acc.clone(),
                        Known {
                            expr: Expr::Slot(acc_slot.clone()),
                            ty: init_ty.clone(),
                            origin: Some(acc_origin.clone()),
                        },
                    );
                }
                let item_was_used = self.used.remove(&item_origin);
                let acc_was_used = self.used.remove(&acc_origin);
                let wrong_before = self.wrong.len();
                let planned_body = self.plan(body, &body_scope, module, *each_place);
                let item_used = self.used.remove(&item_origin);
                let acc_used = self.used.remove(&acc_origin);
                if item_was_used {
                    self.used.insert(item_origin);
                }
                if acc_was_used {
                    self.used.insert(acc_origin);
                }
                if self.wrong.len() == wrong_before {
                    if !item_used {
                        self.refuse(
                            module,
                            *each_place,
                            format!(
                                "{item} in `each {item} in {}` is never used",
                                shown_term(list)
                            ),
                        );
                    }
                    if !acc_used {
                        self.refuse(
                            module,
                            *each_place,
                            format!("{acc} in `with {acc} = {}` is never used", shown_term(init)),
                        );
                    }
                }
                Plan::Fold(FoldPlan {
                    items,
                    slot,
                    item: item.clone(),
                    init: init_expr,
                    acc_slot,
                    acc: acc.clone(),
                    init_ty,
                    state_name: format!("each-{item}"),
                    body: Box::new(planned_body),
                    module,
                    place: *each_place,
                })
            }
            Term::Labeled {
                label,
                term,
                place: label_place,
            } => {
                let inner = self.plan(term, scope, module, *label_place);
                if matches!(inner, Plan::Side(_)) {
                    self.refuse(
                        module,
                        *label_place,
                        "a label cannot be placed on a list side by side: label each machine or join them with all or any",
                    );
                    return inner;
                }
                Plan::Named {
                    name: label.clone(),
                    item: None,
                    explicit: true,
                    place: *label_place,
                    plan: Box::new(inner),
                }
            }
            Term::Name {
                module: module_name,
                name,
                arguments,
                place,
            } => {
                let arguments: &'p [Argument] = arguments.as_deref().unwrap_or(&[]);
                self.plan_call(scope, module_name.as_deref(), name, arguments, *place)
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

    /// Resolves the list expression of a `for` or `each` loop into its runtime
    /// expression and element type.
    fn plan_list_expr(
        &mut self,
        list: &Term,
        scope: &Scope<'p>,
        module: usize,
        place: Place,
        kw: &str,
    ) -> (Expr, Ty) {
        match self.value(list, scope, place) {
            Some(known) => match known.ty {
                Ty::List(elem) => (known.expr, *elem),
                Ty::Out(ref space) if space.is_list() => {
                    let mut elem = Space::default();
                    for shape in &space.0 {
                        match shape {
                            Shape::ListOf { each, .. } => elem.extend((**each).clone()),
                            Shape::List { elements, .. } => {
                                for each in elements {
                                    elem.extend(each.clone());
                                }
                            }
                            Shape::Var { bound, .. } => {
                                for inner in &bound.0 {
                                    if let Shape::ListOf { each, .. } = inner {
                                        elem.extend((**each).clone());
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                    (known.expr, Ty::Out(elem))
                }
                Ty::Any => (known.expr, Ty::Any),
                other => {
                    let shown = shown_term(list);
                    self.refuse(
                        module,
                        place,
                        format!("{shown} is {}, and `{kw}` needs a list", a_ty(&other)),
                    );
                    (known.expr, Ty::Any)
                }
            },
            None => (Expr::Missing("?".into()), Ty::Any),
        }
    }

    /// Plans a list-returning `for` (parallel) or `each` (sequential) loop.
    #[allow(clippy::too_many_arguments)]
    fn plan_each_loop(
        &mut self,
        body: &'p Term,
        item: &str,
        list: &Term,
        sequential: bool,
        scope: &Scope<'p>,
        module: usize,
        place: Place,
    ) -> Plan<'p> {
        let kw = if sequential { "each" } else { "for" };
        let (items, elem_ty) = self.plan_list_expr(list, scope, module, place, kw);
        self.value_name(module, place, item);
        if scope.values.contains_key(item) {
            self.refuse(
                module,
                place,
                format!(
                    "{item} is already a value that {} sees: values never change, so a name is taken once",
                    scope.owner
                ),
            );
        }
        let slot = format!("@for:{item}");
        let origin = (
            module,
            format!("{}:{kw}@{}", scope.owner, place.line),
            item.to_owned(),
        );
        let mut body_scope = scope.clone();
        body_scope.values.insert(
            item.to_owned(),
            Known {
                expr: Expr::Slot(slot.clone()),
                ty: elem_ty,
                origin: Some(origin.clone()),
            },
        );
        let was_used = self.used.remove(&origin);
        let wrong_before = self.wrong.len();
        let planned_body = self.plan(body, &body_scope, module, place);
        let used = self.used.remove(&origin);
        if was_used {
            self.used.insert(origin);
        }
        if !used && self.wrong.len() == wrong_before {
            self.refuse(
                module,
                place,
                format!(
                    "{item} in `{kw} {item} in {}` is never used",
                    shown_term(list)
                ),
            );
        }
        Plan::ForEach(ForEachPlan {
            items,
            slot,
            item: item.to_owned(),
            sequential,
            body: Box::new(planned_body),
            place,
        })
    }

    /// Plans a call, by the name of what it calls.
    fn plan_call(
        &mut self,
        scope: &Scope<'p>,
        module_name: Option<&str>,
        name: &str,
        arguments: &'p [Argument],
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
                        let non_rename: Vec<Argument> = arguments
                            .iter()
                            .filter(|argument| !matches!(argument, Argument::Rename(_)))
                            .cloned()
                            .collect();
                        let _ =
                            self.positional_values(&non_rename, scope, &taken.takes, name, place);
                        let callee_scope = Scope {
                            module,
                            owner: name.to_owned(),
                            values: BTreeMap::new(),
                            machines: BTreeMap::new(),
                            inner: BTreeMap::new(),
                            declared_type_params: BTreeMap::new(),
                            concrete_type_params: BTreeMap::new(),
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
                                    *their_place,
                                )
                            }
                            Term::Unit => Plan::Unit,
                            term => {
                                if !values.is_empty() {
                                    self.refuse(module, place, format!("{name} is given values, and what it stands for takes none"));
                                }
                                let theirs = (**theirs).clone();
                                self.plan(term, &theirs, theirs.module, place)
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
                        self.plan(body, &inside, inside.module, place)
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
                    place,
                )
            }
            Resolved::Machine(theirs, machine) => {
                self.plan_machine(scope, theirs, machine, name, None, None, arguments, place)
            }
        }
    }

    /// The values a machine parameter is given by position, checked against
    /// the types the parameter names.
    fn positional_values(
        &mut self,
        arguments: &[Argument],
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
        let mut subst: BTreeMap<String, Space> = BTreeMap::new();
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
                        Some(ty) => self.value_type(ty, theirs, &callee.declared_type_params),
                        None => Ty::Text,
                    };
                    let known = match values.next() {
                        Some(known) => {
                            if !infer_ty(&known.ty, &ty, &mut subst) {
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
                    if !self.modular {
                        self.origins.insert(origin.clone(), *place);
                    }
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
                    let takes: Vec<Ty> = takes
                        .iter()
                        .map(|ty| self.value_type(ty, theirs, &callee.declared_type_params))
                        .collect();
                    let ends = self.space(ends, theirs, &callee.declared_type_params);
                    let origin = (theirs, machine.name.clone(), parameter.clone());
                    if !self.modular {
                        self.origins.insert(origin.clone(), *place);
                    }
                    let taken = Given::Term {
                        term: default,
                        scope: Rc::new(callee.clone()),
                    };
                    self.fits(&taken, &takes, &ends, &mut subst, parameter, theirs, *place);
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
        for tp in &machine.type_parameters {
            let concrete = subst.remove(&tp.name).unwrap_or_default();
            callee
                .concrete_type_params
                .insert(tp.name.clone(), concrete);
        }
        self.plan_body(
            callee,
            theirs,
            machine,
            name,
            None,
            Vec::new(),
            None,
            module,
            place,
        )
    }

    /// The scope of a machine called: its file, and what the machine around
    /// it sees for one written inside another.
    fn callee_scope(
        &mut self,
        module: usize,
        machine: &'p MachineDefinition,
        around: Option<Rc<Scope<'p>>>,
    ) -> Scope<'p> {
        let declared_type_params = self.declared_type_params(module, machine, around.as_deref());
        match around {
            Some(around) => Scope {
                owner: machine.name.clone(),
                declared_type_params,
                ..(*around).clone()
            },
            None => Scope {
                module,
                owner: machine.name.clone(),
                values: BTreeMap::new(),
                machines: BTreeMap::new(),
                inner: BTreeMap::new(),
                declared_type_params,
                concrete_type_params: BTreeMap::new(),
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
                Some(item.join("/")),
                caller.module,
                place,
            ));
        }
        if side {
            Plan::Side(
                plans
                    .into_iter()
                    .map(|plan| SideItem {
                        plan,
                        after: None,
                        after_place: place,
                    })
                    .collect(),
            )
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
        item: Option<String>,
        caller: usize,
        place: Place,
    ) -> Plan<'p> {
        if let Body::Step(Written::Run(term)) = &machine.body {
            if !renames.is_empty() {
                self.refuse(caller, place, format!("new names for {}, a machine of one step that runs machines: give them where it calls", machine.name));
            }
            if self.modular
                && around.is_none()
                && !matches!(term, Term::Side(_))
                && !has_machine_params(machine)
                && let Some(cached) = self
                    .modular_spaces
                    .get(&(module, machine.name.clone()))
                    .cloned()
            {
                return Plan::One(Box::new(Run {
                    callee: Callee::Open { ends: cached },
                    scope: callee,
                    renames,
                    name: called.to_owned(),
                    item,
                    module: caller,
                    place,
                }));
            }
            // A machine of one step that runs machines adds its name.
            let inner = self.plan(term, &callee, module, machine.place);
            return match inner {
                Plan::Side(items) => Plan::Side(
                    items
                        .into_iter()
                        .map(|side_item| SideItem {
                            plan: Plan::Named {
                                name: called.to_owned(),
                                item: item.clone(),
                                explicit: false,
                                place,
                                plan: Box::new(side_item.plan),
                            },
                            after: side_item.after,
                            after_place: side_item.after_place,
                        })
                        .collect(),
                ),
                Plan::ForEach(mut fe) => {
                    fe.body = Box::new(Plan::Named {
                        name: called.to_owned(),
                        item,
                        explicit: false,
                        place,
                        plan: fe.body,
                    });
                    Plan::ForEach(fe)
                }
                Plan::Fold(mut fold) => {
                    fold.body = Box::new(Plan::Named {
                        name: called.to_owned(),
                        item,
                        explicit: false,
                        place,
                        plan: fold.body,
                    });
                    Plan::Fold(fold)
                }
                plan => Plan::Named {
                    name: called.to_owned(),
                    item,
                    explicit: false,
                    place,
                    plan: Box::new(plan),
                },
            };
        }
        Plan::One(Box::new(Run {
            callee: Callee::Machine {
                module,
                machine,
                around,
            },
            scope: callee,
            renames,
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
        let mut subst: BTreeMap<String, Space> = BTreeMap::new();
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
                        Some(ty) => self.value_type(ty, module, &callee.declared_type_params),
                        None => Ty::Text,
                    };
                    let origin = (module, machine.name.clone(), name.clone());
                    if !self.modular {
                        self.origins.insert(origin.clone(), *defined);
                    }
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
                                if !infer_ty(&known.ty, &ty, &mut subst) {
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
                    let takes: Vec<Ty> = takes
                        .iter()
                        .map(|ty| self.value_type(ty, module, &callee.declared_type_params))
                        .collect();
                    let ends = self.space(ends, module, &callee.declared_type_params);
                    let origin = (module, machine.name.clone(), name.clone());
                    if !self.modular {
                        self.origins.insert(origin.clone(), *defined);
                    }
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
                    self.fits(&taken, &takes, &ends, &mut subst, name, here, place);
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
        for tp in &machine.type_parameters {
            let concrete = subst.remove(&tp.name).unwrap_or_default();
            callee
                .concrete_type_params
                .insert(tp.name.clone(), concrete);
        }
        if self.modular {
            self.check_callee_cap_and_limit_args(module, machine, callee, here, place);
        }
        Some((items, renames))
    }

    fn check_duplicate_labels<'a>(
        &mut self,
        plans: impl IntoIterator<Item = &'a Plan<'p>>,
        module: usize,
    ) where
        'p: 'a,
    {
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        for plan in plans {
            if let Plan::Named {
                name,
                explicit: true,
                place,
                ..
            } = plan
                && !seen.insert(name.as_str())
            {
                self.refuse(module, *place, format!("two steps are labeled `{name}`"));
            }
        }
    }

    /// In modular mode, validates concrete cap/limit arguments passed across a
    /// call boundary without inlining the callee's body.
    fn check_callee_cap_and_limit_args(
        &mut self,
        callee_module: usize,
        machine: &'p MachineDefinition,
        callee: &Scope<'p>,
        caller_module: usize,
        call_place: Place,
    ) {
        let mut caps = BTreeSet::new();
        let mut limits = BTreeSet::new();
        collect_machine_caps_and_limits(machine, &mut caps, &mut limits);
        for name in caps {
            if let Some(known) = callee.values.get(&name)
                && let Expr::Known(val) = &known.expr
            {
                let valid = matches!(val, Val::Number(n) if *n > 0 && u32::try_from(*n).is_ok());
                if !valid {
                    self.refuse(
                        caller_module,
                        call_place,
                        format!("[{name}]: a cap is a number from 1"),
                    );
                }
            }
        }
        for name in limits {
            if let Some(known) = callee.values.get(&name)
                && matches!(known.expr, Expr::Known(_))
            {
                let _ = self.resolve_limit(&Limit::Value(name), callee, callee_module, call_place);
            }
        }
    }

    /// Checks that a machine given fits the parameter it is given for,
    /// recording any inferred outcome type-variable bindings into `subst`.
    #[allow(clippy::too_many_arguments)]
    fn fits(
        &mut self,
        given: &Given<'p>,
        takes: &[Ty],
        ends: &Space,
        subst: &mut BTreeMap<String, Space>,
        name: &str,
        module: usize,
        place: Place,
    ) {
        let effective_takes: Vec<Ty> = takes.iter().map(|ty| ty.substitute(subst)).collect();
        let (space, shown) = match given {
            Given::Term { term, scope } => {
                let scope = (**scope).clone();
                let values: Vec<Known> = effective_takes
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
                    } if !values.is_empty() => {
                        self.plan_given(&scope, their_module.as_deref(), their_name, values, *place)
                    }
                    term => self.plan(term, &scope, scope.module, place),
                };
                (self.plan_space(&plan), shown_term(term))
            }
            Given::Written {
                parameters,
                body,
                scope,
            } => {
                if parameters.len() != effective_takes.len() {
                    let types: Vec<String> = effective_takes.iter().map(Ty::to_string).collect();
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
                for (parameter, ty) in parameters.iter().zip(&effective_takes) {
                    inside.values.insert(
                        parameter.clone(),
                        Known {
                            expr: Expr::Missing(parameter.clone()),
                            ty: ty.clone(),
                            origin: None,
                        },
                    );
                }
                let plan = self.plan(body, &inside, inside.module, place);
                (self.plan_space(&plan), name.to_owned())
            }
            Given::Open { .. } => return,
        };
        if let Some(outside) = infer_space(&space, ends, subst).first() {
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
            Plan::Named { plan, .. } => self.plan_space(plan),
            Plan::Side(items) => {
                let spaces: Vec<Space> = items
                    .iter()
                    .map(|item| self.plan_space(&item.plan))
                    .collect();
                let after: Vec<Option<BranchDep>> =
                    items.iter().map(|item| item.after.clone()).collect();
                if self.modular {
                    let names: Vec<String> = items
                        .iter()
                        .map(|item| plan_label(&item.plan).to_owned())
                        .collect();
                    let origins: Vec<(usize, Place)> = items
                        .iter()
                        .map(|item| {
                            let (m, p) = plan_origin(&item.plan);
                            (
                                m,
                                if item.after.is_some() {
                                    item.after_place
                                } else {
                                    p
                                },
                            )
                        })
                        .collect();
                    self.check_dag_deps(spaces, after, &names, &origins)
                } else {
                    Space::of(vec![Space::dag_list(spaces, after)])
                }
            }
            Plan::ForEach(fe) => {
                let each = self.plan_space(&fe.body);
                Space::of(vec![Space::list_of(each)])
            }
            Plan::Fold(fold) => {
                let body_space = self.plan_space(&fold.body);
                self.check_fold_space(
                    &body_space,
                    &fold.init_ty,
                    &fold.acc,
                    fold.module,
                    fold.place,
                    self.modular,
                )
            }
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
    pub(super) fn specialize_space(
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
                        Some(ty) => self.value_type(ty, module, &scope.declared_type_params),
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
                    let plan = self.plan(term, &seen, module, state.place);
                    self.plan_space(&plan)
                }
                Written::Command(_) | Written::Arguments(_) => Space::command(),
                Written::Wait { .. } => Space::wait(),
                Written::Data(_) => Space::of(vec![Shape::Anything]),
                Written::Match(term) => match self.value(term, &seen, state.place) {
                    Some(known) => Space::from_ty(&known.ty),
                    None => Space::default(),
                },
            };
            if state.cap.is_some() {
                left.add(Space::outcome(Head::Exhausted, Vec::new()));
            }
            if state.limit.is_some()
                && matches!(
                    state.step,
                    Written::Command(_) | Written::Arguments(_) | Written::Data(_)
                )
            {
                left.add(Space::outcome(Head::Timeout, Vec::new()));
            }
            let mut early_left = left.clone();
            for arm in state.arms.iter().chain(&body.shared) {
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
                let active_left = if arm.early { &early_left } else { &left };
                let reachable = compiled
                    .iter()
                    .any(|(pat, typed)| active_left.may_typed(&TypedPat { pat, types: typed }));
                if !reachable {
                    continue;
                }
                let mut matched = Space::default();
                let mut bound: BTreeMap<String, Ty> = BTreeMap::new();
                for (pat, typed) in &compiled {
                    let tp = TypedPat { pat, types: typed };
                    let meeting = active_left.meet_typed(&tp);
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
                    let tp = TypedPat { pat, types: typed };
                    left = left.minus_typed(&tp);
                    if arm.early {
                        early_left = early_left.minus_early_typed(&tp);
                    }
                }
            }
        }
        self.used = saved_used;
        self.origins = saved_origins;
        self.wrong = saved_wrong;
        let mut produced = produced.substitute(&scope.concrete_type_params);
        if !machine.type_parameters.is_empty() {
            produced = collapse_outcome_lists(produced);
        }
        (!produced.is_empty()).then_some(produced)
    }

    /// What a machine called ends with, by its header, or by its step.
    pub(super) fn callee_space(&mut self, run: &Run<'p>) -> Space {
        match &run.callee {
            Callee::Open { ends } => ends.clone(),
            Callee::Machine {
                module, machine, ..
            } => match (&machine.ends, &machine.body) {
                (Some(ends), _) => self
                    .space(ends, *module, &run.scope.declared_type_params)
                    .substitute(&run.scope.concrete_type_params),
                (None, Body::Step(Written::Command(_) | Written::Arguments(_))) => Space::command(),
                (None, Body::Step(Written::Wait { .. })) => Space::wait(),
                (None, Body::Step(Written::Data(_))) => Space::of(vec![Shape::Anything]),
                (None, _) => Space::default(),
            },
        }
    }

    /// The declared outcome space of a step term when it depends on any
    /// machine parameter in `scope`, or `None` otherwise.
    pub(super) fn declared_term_space(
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
        let plan = self.plan(term, &declared, module, place);
        let space = self.plan_space(&plan);
        self.used = saved_used;
        self.origins = saved_origins;
        self.wrong = saved_wrong;
        Some(space)
    }

    /// Resolves a parsed DAG dependency expression into compiled branch
    /// indices, patterns, and value bindings inferred from predecessor spaces.
    #[allow(clippy::too_many_arguments)]
    fn resolve_dep(
        &mut self,
        dep: &Dep,
        pos: usize,
        term_names: &[Option<&str>],
        seen_indices: &BTreeMap<&str, Option<Vec<usize>>>,
        effective: &[Space],
        scope: &Scope<'p>,
        module: usize,
    ) -> (Option<BranchDep>, BTreeMap<String, Ty>) {
        match dep {
            Dep::Branch { name, when, place } => {
                if term_names[pos] == Some(name.as_str()) {
                    self.refuse(module, *place, format!("`{name}` cannot depend on itself"));
                    return (None, BTreeMap::new());
                }
                match seen_indices.get(name.as_str()) {
                    Some(Some(indices)) => {
                        let saved_here = self.here;
                        self.here = *place;
                        let mut compiled_with_types: Vec<(Pat, BTreeMap<String, Ty>)> =
                            Vec::with_capacity(when.len());
                        for pat in when {
                            let mut names = BTreeSet::new();
                            let mut typed = BTreeMap::new();
                            let compiled = self.pattern(
                                pat,
                                module,
                                &scope.declared_type_params,
                                &mut names,
                                &mut typed,
                            );
                            compiled_with_types.push((compiled, typed));
                        }
                        self.here = saved_here;
                        let compiled_pats: Vec<Pat> = compiled_with_types
                            .iter()
                            .map(|(pat, _)| pat.clone())
                            .collect();
                        let has_any_binding =
                            compiled_pats.iter().any(|pat| !pat.names().is_empty());
                        if indices.len() > 1 {
                            if has_any_binding {
                                self.refuse(
                                    module,
                                    *place,
                                    format!(
                                        "cannot bind values from `{name}`, which expands to multiple branches"
                                    ),
                                );
                            }
                            return (
                                Some(BranchDep::All(
                                    indices
                                        .iter()
                                        .map(|&branch| BranchDep::On {
                                            branch,
                                            when: compiled_pats.clone(),
                                        })
                                        .collect(),
                                )),
                                BTreeMap::new(),
                            );
                        }
                        let pred = indices[0];
                        let mut bound = if compiled_with_types.is_empty() {
                            BTreeMap::new()
                        } else {
                            let (_, mut inferred) = self.alternative_bindings(
                                &compiled_with_types,
                                &effective[pred],
                                module,
                                *place,
                                true,
                            );
                            // Keep syntactic names present even if the pattern
                            // cannot match, avoiding spurious unknown-value errors.
                            if let Some((first_pat, first_typed)) = compiled_with_types.first() {
                                for bound_name in first_pat.names() {
                                    inferred.entry(bound_name.clone()).or_insert_with(|| {
                                        first_typed.get(&bound_name).cloned().unwrap_or(Ty::Any)
                                    });
                                }
                            }
                            inferred
                        };
                        // Substitute concrete call-site type params when flattening.
                        if !scope.concrete_type_params.is_empty() {
                            for ty in bound.values_mut() {
                                if let Ty::Out(space) = ty {
                                    *space = space.substitute(&scope.concrete_type_params);
                                }
                            }
                        }
                        (
                            Some(BranchDep::On {
                                branch: pred,
                                when: compiled_pats,
                            }),
                            bound,
                        )
                    }
                    Some(None) => {
                        self.refuse(
                            module,
                            *place,
                            format!(
                                "`{name}` matches more than one earlier branch: give each a label"
                            ),
                        );
                        (None, BTreeMap::new())
                    }
                    None => {
                        if term_names[pos + 1..].contains(&Some(name.as_str())) {
                            self.refuse(
                                module,
                                *place,
                                format!(
                                    "`{name}` must appear earlier in the list to be depended on"
                                ),
                            );
                        } else {
                            self.refuse(
                                module,
                                *place,
                                format!("no earlier branch named `{name}` in this list"),
                            );
                        }
                        (None, BTreeMap::new())
                    }
                }
            }
            Dep::All(items) | Dep::Any(items) => {
                let is_any = matches!(dep, Dep::Any(_));
                let mut seen_direct: BTreeSet<&str> = BTreeSet::new();
                let mut resolved = Vec::new();
                let mut child_bounds: Vec<(Place, BTreeMap<String, Ty>)> = Vec::new();
                for item in items {
                    let item_place = dep_first_place(item).unwrap_or(self.here);
                    if let Dep::Branch { name, place, .. } = item
                        && !seen_direct.insert(name.as_str())
                    {
                        self.refuse(
                            module,
                            *place,
                            format!("`{name}` is listed twice after `<`"),
                        );
                        continue;
                    }
                    let (sub, sub_bound) = self.resolve_dep(
                        item,
                        pos,
                        term_names,
                        seen_indices,
                        effective,
                        scope,
                        module,
                    );
                    if let Some(sub) = sub {
                        resolved.push(sub);
                        child_bounds.push((item_place, sub_bound));
                    }
                }
                let mut combined: BTreeMap<String, Ty> = BTreeMap::new();
                if is_any {
                    if let Some((_, first)) = child_bounds.first() {
                        let expected: BTreeSet<&String> = first.keys().collect();
                        for (item_place, map) in child_bounds.iter().skip(1) {
                            let theirs: BTreeSet<&String> = map.keys().collect();
                            if let Some(alone) = expected.symmetric_difference(&theirs).next() {
                                self.refuse(
                                    module,
                                    *item_place,
                                    format!(
                                        "both sides of | take the same names: {alone} is on one side only"
                                    ),
                                );
                            }
                        }
                    }
                    for (item_place, map) in child_bounds {
                        for (name, ty) in map {
                            match combined.get(&name) {
                                None => {
                                    combined.insert(name, ty);
                                }
                                Some(existing) => match unify_ty(existing, &ty) {
                                    Some(joined) => {
                                        combined.insert(name, joined);
                                    }
                                    None => {
                                        self.refuse(
                                            module,
                                            item_place,
                                            format!(
                                                "both sides of | give {name} the same type: {existing} and {ty}"
                                            ),
                                        );
                                        combined.insert(name, Ty::Any);
                                    }
                                },
                            }
                        }
                    }
                } else {
                    for (item_place, map) in child_bounds {
                        for (name, ty) in map {
                            match combined.entry(name) {
                                std::collections::btree_map::Entry::Occupied(entry) => {
                                    self.refuse(
                                        module,
                                        item_place,
                                        format!("{} is bound twice in `<`", entry.key()),
                                    );
                                }
                                std::collections::btree_map::Entry::Vacant(entry) => {
                                    entry.insert(ty);
                                }
                            }
                        }
                    }
                }
                let dep = match resolved.len() {
                    0 => None,
                    1 => resolved.into_iter().next(),
                    _ if is_any => Some(BranchDep::Any(resolved)),
                    _ => Some(BranchDep::All(resolved)),
                };
                (dep, combined)
            }
        }
    }

    /// Validates a fold body's outcome space against the accumulator's type:
    /// every `@ok` shape must carry one value fitting `init_ty`, at least one
    /// `@ok` shape must be reachable, and the fold's outcome space is
    /// `@ok(init_ty) | rest`.
    pub(super) fn check_fold_space(
        &mut self,
        body_space: &Space,
        init_ty: &Ty,
        acc: &str,
        module: usize,
        place: Place,
        report: bool,
    ) -> Space {
        let ok_shape = Space::outcome(Head::Ok, vec![FieldTy::Ty(init_ty.clone())]);
        let expected_ok = Space::of(vec![ok_shape.clone()]);
        let mut out = expected_ok.clone();
        let mut saw_ok = false;
        let mut refused_body = false;
        let ok_pat = Pat::Outcome {
            head: Head::Ok,
            fields: None,
            bind: None,
        };
        for shape in &body_space.0 {
            match shape {
                Shape::Outcome { head: Head::Ok, .. } => {
                    saw_ok = true;
                    if !Space::of(vec![shape.clone()]).fits(&expected_ok) {
                        if report {
                            self.refuse(
                                module,
                                place,
                                format!(
                                    "body of `each ... with {acc}` can end with {shape}, and {acc} needs {ok_shape}"
                                ),
                            );
                        }
                        refused_body = true;
                    }
                }
                Shape::Outcome { .. } => {
                    out.add(shape.clone());
                }
                Shape::Anything => {
                    if report {
                        self.refuse(
                            module,
                            place,
                            format!(
                                "body of `each ... with {acc}` can end with anything, and {acc} needs {ok_shape}"
                            ),
                        );
                    }
                    refused_body = true;
                }
                Shape::List { .. } | Shape::ListOf { .. } | Shape::Value { .. } => {
                    if report {
                        self.refuse(
                            module,
                            place,
                            format!(
                                "body of `each ... with {acc}` ends with a list, and {acc} needs {ok_shape}"
                            ),
                        );
                    }
                    refused_body = true;
                }
                Shape::Var { name, bound } => {
                    if bound.may(&ok_pat) {
                        saw_ok = true;
                        let empty = BTreeMap::new();
                        let ok_part = bound.meet_typed(&TypedPat {
                            pat: &ok_pat,
                            types: &empty,
                        });
                        if !ok_part.fits(&expected_ok) {
                            if report {
                                self.refuse(
                                    module,
                                    place,
                                    format!(
                                        "body of `each ... with {acc}` can end with {shape}, and {acc} needs {ok_shape}"
                                    ),
                                );
                            }
                            refused_body = true;
                        }
                    }
                    let rest = bound.minus(&ok_pat);
                    if !rest.is_empty() {
                        out.add(Shape::Var {
                            name: name.clone(),
                            bound: Box::new(rest),
                        });
                    }
                }
            }
        }
        if !saw_ok && !refused_body && !body_space.is_empty() && report {
            self.refuse(
                module,
                place,
                format!("body of `each ... with {acc}` never ends with {ok_shape}"),
            );
        }
        out
    }

    /// Validates DAG edge pattern reachability, non-redundancy, and branch
    /// startability (including diamond consistency), returning the DAG list's
    /// outcome `Space`.
    pub(super) fn check_dag_deps(
        &mut self,
        spaces: Vec<Space>,
        afters: Vec<Option<BranchDep>>,
        names: &[String],
        origins: &[(usize, Place)],
    ) -> Space {
        let (shape, effective, can_runs) = Space::dag_list_checked(spaces, afters.clone());
        for (index, after) in afters.iter().enumerate() {
            let Some(dep) = after else { continue };
            let (branch_mod, branch_place) = origins[index];
            let mut reported_unrunnable = false;
            self.check_dep_node(
                dep,
                false,
                index,
                &effective,
                names,
                branch_mod,
                branch_place,
                &mut reported_unrunnable,
            );
            if !can_runs[index] && !reported_unrunnable {
                self.refuse(
                    branch_mod,
                    branch_place,
                    format!(
                        "branch `{}` can never start: no run satisfies its `<` dependency",
                        names[index]
                    ),
                );
            }
        }
        Space::of(vec![shape])
    }

    #[allow(clippy::too_many_arguments)]
    fn check_dep_node(
        &mut self,
        dep: &BranchDep,
        in_any: bool,
        index: usize,
        effective: &[Space],
        names: &[String],
        branch_mod: usize,
        branch_place: Place,
        reported_unrunnable: &mut bool,
    ) {
        match dep {
            BranchDep::On { branch, when } => {
                let pred = *branch;
                if when.is_empty() {
                    if !effective[pred].may(&BranchDep::ok_pat()) {
                        if in_any {
                            self.refuse(
                                branch_mod,
                                branch_place,
                                format!(
                                    "`@ok` can never match: `{}` never ends with it",
                                    names[pred]
                                ),
                            );
                        } else {
                            self.refuse(
                                branch_mod,
                                branch_place,
                                format!(
                                    "branch `{}` can never start because `{}` never ends with `@ok`",
                                    names[index], names[pred]
                                ),
                            );
                            *reported_unrunnable = true;
                        }
                    }
                } else {
                    let mut remaining = effective[pred].clone();
                    let mut any_matched = false;
                    for pat in when {
                        if !effective[pred].may(pat) {
                            self.refuse(
                                branch_mod,
                                branch_place,
                                format!(
                                    "`{}` can never match: `{}` never ends with it",
                                    written_pat(pat),
                                    names[pred]
                                ),
                            );
                        } else if !remaining.may(pat) {
                            self.refuse(
                                branch_mod,
                                branch_place,
                                format!(
                                    "`{}` is already covered by an earlier pattern",
                                    written_pat(pat)
                                ),
                            );
                        } else {
                            any_matched = true;
                            remaining = remaining.minus(pat);
                        }
                    }
                    if !any_matched && !in_any {
                        *reported_unrunnable = true;
                    }
                }
            }
            BranchDep::All(items) => {
                for item in items {
                    self.check_dep_node(
                        item,
                        in_any,
                        index,
                        effective,
                        names,
                        branch_mod,
                        branch_place,
                        reported_unrunnable,
                    );
                }
            }
            BranchDep::Any(items) => {
                for item in items {
                    self.check_dep_node(
                        item,
                        true,
                        index,
                        effective,
                        names,
                        branch_mod,
                        branch_place,
                        reported_unrunnable,
                    );
                }
            }
        }
    }
}

/// What a name resolves to.
enum Resolved<'p> {
    Machine(usize, &'p MachineDefinition),
    Parameter(Taken<'p>),
    Inner(Inner<'p>),
}

fn dep_first_place(dep: &Dep) -> Option<Place> {
    match dep {
        Dep::Branch { place, .. } => Some(*place),
        Dep::All(items) | Dep::Any(items) => items.iter().find_map(dep_first_place),
    }
}

fn side_term_name(term: &Term) -> Option<&str> {
    match term {
        Term::Labeled { label, .. } => Some(label),
        Term::Name { name, .. } => Some(name),
        _ => None,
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

fn term_uses_machine_param(term: &Term, machines: &BTreeMap<String, Taken<'_>>) -> bool {
    if machines.is_empty() {
        return false;
    }
    match term {
        Term::Side(each) | Term::Sequence(each) => each
            .iter()
            .any(|term| term_uses_machine_param(term, machines)),
        Term::Labeled { term, .. } | Term::After { term, .. } => {
            term_uses_machine_param(term, machines)
        }
        Term::ForEach { body, .. } | Term::Each { body, .. } => {
            term_uses_machine_param(body, machines)
        }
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

fn collect_machine_caps_and_limits(
    machine: &MachineDefinition,
    caps: &mut BTreeSet<String>,
    limits: &mut BTreeSet<String>,
) {
    match &machine.body {
        Body::Step(Written::Wait {
            limit: Some(Limit::Value(name)),
            ..
        }) => {
            limits.insert(name.clone());
        }
        Body::Step(_) => {}
        Body::States(body) => {
            for state in &body.states {
                if let Some(Cap::Value(name)) = &state.cap {
                    caps.insert(name.clone());
                }
                if let Some(Limit::Value(name)) = &state.limit {
                    limits.insert(name.clone());
                }
                if let Written::Wait {
                    limit: Some(Limit::Value(name)),
                    ..
                } = &state.step
                {
                    limits.insert(name.clone());
                }
            }
            for inner in &body.inner {
                collect_machine_caps_and_limits(inner, caps, limits);
            }
        }
    }
}

/// Collapses fixed `Shape::List` fields inside outcome payloads of polymorphic
/// combinators into `Shape::ListOf` so nested `all(m & m)` types stay linear.
fn collapse_outcome_lists(space: Space) -> Space {
    Space::of(
        space
            .0
            .into_iter()
            .map(|shape| match shape {
                Shape::Outcome {
                    head,
                    fields: Fields::Exact(fields),
                } => Shape::Outcome {
                    head,
                    fields: Fields::Exact(
                        fields
                            .into_iter()
                            .map(|field| match field {
                                FieldTy::Ty(Ty::Out(inner)) => {
                                    let collapsed = Space::of(
                                        inner
                                            .0
                                            .into_iter()
                                            .map(|s| match s {
                                                Shape::List { elements, .. } => {
                                                    let mut union = Space::default();
                                                    for elem in elements {
                                                        union.extend(elem);
                                                    }
                                                    Space::list_of(union)
                                                }
                                                other => other,
                                            })
                                            .collect(),
                                    );
                                    FieldTy::Ty(Ty::Out(collapsed))
                                }
                                other => other,
                            })
                            .collect(),
                    ),
                },
                other => other,
            })
            .collect(),
    )
}

pub(super) fn plan_label<'a>(plan: &'a Plan<'_>) -> &'a str {
    match plan {
        Plan::Unit => "()",
        Plan::One(run) => &run.name,
        Plan::Named { name, .. } => name,
        Plan::Side(_) => "&",
        Plan::ForEach(fe) => plan_label(&fe.body),
        Plan::Fold(fold) => plan_label(&fold.body),
        Plan::Sequence(plans) => plans.first().map_or("()", plan_label),
    }
}

fn plan_origin(plan: &Plan<'_>) -> (usize, Place) {
    match plan {
        Plan::One(run) => (run.module, run.place),
        Plan::Named { plan, place, .. } => (plan_origin(plan).0, *place),
        Plan::ForEach(fe) => (plan_origin(&fe.body).0, fe.place),
        Plan::Fold(fold) => (fold.module, fold.place),
        Plan::Sequence(plans) => plans.first().map_or((0, Place::default()), plan_origin),
        Plan::Side(items) => items
            .first()
            .map_or((0, Place::default()), |item| plan_origin(&item.plan)),
        Plan::Unit => (0, Place::default()),
    }
}
