//! Types: of values and of outcomes, what fits what, and what a pattern can
//! match, takes surely, and leaves to the arms after it. `check` proves
//! with them that each arm can be reached, and that the arms of a state
//! take every outcome it can end with.
//!
//! What is left after a pattern is exact where outcomes are known, as the
//! heads and literals of a type are, and kept whole where they are not:
//! text minus one literal is still any text.

use std::collections::BTreeMap;
use std::fmt;

use crate::BranchDep;
use crate::syntax::Head;
use crate::value::{Pat, PatField, Reading, Val, head_name, under};

/// Identity of a record type: canonical `(module, definition)` when resolved
/// during compilation, or a bare name when coming from an external value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RecordTy {
    pub(crate) id: Option<(usize, usize)>,
    pub(crate) name: String,
}

impl RecordTy {
    pub(crate) fn defined(module: usize, index: usize, name: String) -> RecordTy {
        RecordTy {
            id: Some((module, index)),
            name,
        }
    }

    pub(crate) fn named(name: String) -> RecordTy {
        RecordTy { id: None, name }
    }

    /// Whether two record types are compatible: nominal `(module, index)` when
    /// both are resolved, or by name when comparing against an external value.
    pub(crate) fn matches(&self, other: &RecordTy) -> bool {
        match (self.id, other.id) {
            (Some(a), Some(b)) => a == b,
            _ => self.name == other.name,
        }
    }
}

impl fmt::Display for RecordTy {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        write!(formatter, "{}", self.name)
    }
}

/// A compiled pattern paired with the resolved types of its typed bindings,
/// preserving canonical record identities during compile-time checks.
pub(crate) struct TypedPat<'a> {
    pub(crate) pat: &'a Pat,
    pub(crate) types: &'a BTreeMap<String, Ty>,
}

/// The type of a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Ty {
    Text,
    Number,
    List(Box<Ty>),
    Record(RecordTy),
    /// An outcome, or a list of outcomes, taken whole.
    Out(Space),
    /// What only the run knows: data, or a value of `...`.
    Any,
}

/// Outcomes: any of these shapes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Space(pub Vec<Shape>);

/// One shape of outcomes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Shape {
    Outcome {
        head: Head,
        fields: Fields,
    },
    /// Exactly these, in this order: machines side by side, with optional
    /// DAG dependency gates (`after[j]` depends only on branch indices `< j`).
    List {
        elements: Vec<Space>,
        after: Vec<Option<BranchDep>>,
    },
    /// A list of elements of `each`, with length in `min..=max` (`max == None`
    /// means unbounded).
    ListOf {
        each: Box<Space>,
        min: usize,
        max: Option<usize>,
    },
    /// A non-outcome value of type `ty`, excluding any literal values already
    /// handled by earlier arms of a `match` state.
    Value {
        ty: Ty,
        excluded: Vec<Val>,
    },
    /// An outcome type variable (e.g. `Out`, `Ok`, `Err`), refined by its
    /// upper bound (`*` when unbounded).
    Var {
        name: String,
        bound: Box<Space>,
    },
    /// What only the run knows: the outcome of data.
    Anything,
}

/// The values an outcome carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Fields {
    Exact(Vec<FieldTy>),
    /// `...`: any values.
    Any,
}

/// One value an outcome carries: of a type, or a literal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FieldTy {
    Ty(Ty),
    Literal(Val),
}

impl Space {
    pub(crate) fn of(shapes: Vec<Shape>) -> Space {
        let mut space = Space::default();
        for shape in shapes {
            space.add(shape);
        }
        space
    }

    pub(crate) fn add(&mut self, shape: Shape) {
        if !self.0.contains(&shape) {
            self.0.push(shape);
        }
    }

    pub(crate) fn extend(&mut self, other: Space) {
        for shape in other.0 {
            self.add(shape);
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// An outcome with exactly these values.
    pub(crate) fn outcome(head: Head, fields: Vec<FieldTy>) -> Shape {
        Shape::Outcome {
            head,
            fields: Fields::Exact(fields),
        }
    }

    /// What a command line or an argument list ends with: output and errors,
    /// or exit status, output and errors.
    pub(crate) fn command() -> Space {
        let text = || FieldTy::Ty(Ty::Text);
        Space::of(vec![
            Space::outcome(Head::Ok, vec![text(), text()]),
            Space::outcome(Head::Fail, vec![FieldTy::Ty(Ty::Number), text(), text()]),
        ])
    }

    /// What a wait ends with: the answer, a failed answering command, or the
    /// end of its limit.
    pub(crate) fn wait() -> Space {
        Space::of(vec![
            Space::outcome(Head::Ok, vec![FieldTy::Ty(Ty::Text)]),
            Space::outcome(Head::Fail, Vec::new()),
            Space::outcome(Head::Timeout, Vec::new()),
        ])
    }

    /// `@ok`, alone.
    pub(crate) fn ok() -> Space {
        Space::of(vec![Space::outcome(Head::Ok, Vec::new())])
    }

    /// `@blocked`, alone.
    pub(crate) fn blocked() -> Space {
        Space::of(vec![Space::outcome(Head::Blocked, Vec::new())])
    }

    /// `*`: any outcome.
    pub(crate) fn anything() -> Space {
        Space::of(vec![Shape::Anything])
    }

    /// An outcome type variable with its upper bound.
    pub(crate) fn var(name: impl Into<String>, bound: Space) -> Shape {
        Shape::Var {
            name: name.into(),
            bound: Box::new(bound),
        }
    }

    /// A list of any number of `each` (length `0..`).
    pub(crate) fn list_of(each: Space) -> Shape {
        Shape::ListOf {
            each: Box::new(each),
            min: 0,
            max: None,
        }
    }

    /// Converts a value type into the `Space` matched by a `match` state's arms.
    pub(crate) fn from_ty(ty: &Ty) -> Space {
        match ty {
            Ty::Out(space) => space.clone(),
            Ty::List(each) => Space::of(vec![Space::list_of(Space::from_ty(each))]),
            Ty::Any => Space::anything(),
            Ty::Text | Ty::Number | Ty::Record(_) => Space::of(vec![Shape::Value {
                ty: ty.clone(),
                excluded: Vec::new(),
            }]),
        }
    }

    /// Converts a matched `Space` back into its underlying `Ty` (`Text`,
    /// `Number`, `Record`, `[T]`, `Any`, or `Ty::Out(self)`).
    pub(crate) fn into_ty(self) -> Ty {
        if self.0.len() == 1 {
            return match &self.0[0] {
                Shape::Value { ty, .. } => ty.clone(),
                Shape::ListOf { each, .. } => {
                    let elem = (**each).clone().into_ty();
                    match elem {
                        Ty::Out(_) => Ty::Out(self),
                        other => Ty::List(Box::new(other)),
                    }
                }
                Shape::List { elements, .. } if !elements.is_empty() => {
                    let first = elements[0].clone().into_ty();
                    if !matches!(first, Ty::Out(_))
                        && elements
                            .iter()
                            .skip(1)
                            .all(|e| e.clone().into_ty() == first)
                    {
                        Ty::List(Box::new(first))
                    } else {
                        Ty::Out(self)
                    }
                }
                Shape::Anything => Ty::Any,
                _ => Ty::Out(self),
            };
        }
        Ty::Out(self)
    }

    /// Replaces outcome type variables according to `subst`, preserving any
    /// refinement bounds narrowed onto a variable.
    pub(crate) fn substitute(&self, subst: &BTreeMap<String, Space>) -> Space {
        if subst.is_empty() {
            return self.clone();
        }
        let mut out = Space::default();
        for shape in &self.0 {
            substitute_shape(shape, subst, &mut out);
        }
        out
    }

    /// Builds a `Shape::List` for a parallel or DAG state, adding `@blocked`
    /// to any branch whose dependency gate can fail, and returning per-branch
    /// reachability (`can_run`) and effective outcome spaces.
    pub(crate) fn dag_list_checked(
        raw: Vec<Space>,
        after: Vec<Option<BranchDep>>,
    ) -> (Shape, Vec<Space>, Vec<bool>) {
        let mut dag = DagState::with_capacity(raw.len());
        let mut afters = after.into_iter();
        for space in raw {
            dag.push(space, afters.next().flatten());
        }
        dag.into_checked()
    }

    /// Builds a `Shape::List` for a parallel or DAG state.
    pub(crate) fn dag_list(raw: Vec<Space>, after: Vec<Option<BranchDep>>) -> Shape {
        Self::dag_list_checked(raw, after).0
    }

    /// Whether a plain pattern (no typed bindings) can match this space.
    pub(crate) fn may(&self, pattern: &Pat) -> bool {
        let none = BTreeMap::new();
        self.may_typed(&TypedPat {
            pat: pattern,
            types: &none,
        })
    }

    /// Whether every value of this space is a value of that one.
    pub(crate) fn fits(&self, other: &Space) -> bool {
        self.0.iter().all(|shape| shape_fits_space(shape, other))
    }

    /// The shapes of this space that do not fit that one.
    pub(crate) fn outside(&self, other: &Space) -> Vec<&Shape> {
        let outside = self.0.iter();
        outside
            .filter(|shape| !shape_fits_space(shape, other))
            .collect()
    }

    /// What is left of this space once a pattern has taken what it surely
    /// takes.
    pub(crate) fn minus(&self, pattern: &Pat) -> Space {
        let none = BTreeMap::new();
        self.minus_typed(&TypedPat {
            pat: pattern,
            types: &none,
        })
    }

    /// What is left of this space once a typed pattern has taken what it
    /// surely takes.
    pub(crate) fn minus_typed(&self, pattern: &TypedPat) -> Space {
        Space::of(
            self.0
                .iter()
                .flat_map(|shape| minus_shape(shape, pattern.pat, pattern.types))
                .collect(),
        )
    }

    /// What remains reachable for subsequent early (`!`) arms after an earlier
    /// early arm matched on partial branch tuples (where non-matching branches
    /// may still be unfinished).
    pub(crate) fn minus_early_typed(&self, pattern: &TypedPat) -> Space {
        Space::of(
            self.0
                .iter()
                .flat_map(|shape| minus_early_shape(shape, pattern.pat, pattern.types))
                .collect(),
        )
    }

    /// Whether a typed pattern can match a value of this space.
    pub(crate) fn may_typed(&self, pattern: &TypedPat) -> bool {
        self.0
            .iter()
            .any(|shape| may_shape(pattern.pat, shape, pattern.types))
    }

    /// The part of this space that a typed pattern can match.
    pub(crate) fn meet_typed(&self, pattern: &TypedPat) -> Space {
        let mut out = Space::default();
        for shape in &self.0 {
            if let Shape::Var { name, bound } = shape {
                if matches!(pattern.pat, Pat::Anything { .. }) {
                    out.add(shape.clone());
                } else {
                    let narrowed = meet_pat_typed(bound, pattern.pat, pattern.types);
                    if !narrowed.is_empty() {
                        out.add(Shape::Var {
                            name: name.clone(),
                            bound: Box::new(narrowed),
                        });
                    }
                }
            } else if may_shape(pattern.pat, shape, pattern.types) {
                out.add(shape.clone());
            }
        }
        out
    }

    /// Whether every shape of this space is a list of outcomes (parallel
    /// branches or a list-typed machine parameter).
    pub(crate) fn is_list(&self) -> bool {
        !self.0.is_empty()
            && self.0.iter().all(|shape| match shape {
                Shape::List { .. } | Shape::ListOf { .. } => true,
                Shape::Var { bound, .. } => bound.is_list(),
                _ => false,
            })
    }

    /// Whether it holds an outcome that only the run gives: `@exhausted` or
    /// `@timeout`.
    pub(crate) fn holds_run_outcomes(&self) -> bool {
        self.0.iter().any(|shape| {
            matches!(
                shape,
                Shape::Outcome {
                    head: Head::Exhausted | Head::Timeout,
                    ..
                }
            )
        })
    }

    /// The types of the values a typed pattern takes from this space, by name.
    pub(crate) fn bindings_typed(&self, pattern: &TypedPat) -> BTreeMap<String, Ty> {
        let mut found: BTreeMap<String, Ty> = BTreeMap::new();
        for shape in self
            .0
            .iter()
            .filter(|shape| may_shape(pattern.pat, shape, pattern.types))
        {
            bind_shape(pattern.pat, shape, pattern.types, &mut found);
        }
        found
    }
}

/// Combines the types that two `|` alternatives give to the same bound name,
/// or `None` when the alternatives give incompatible types.
pub(crate) fn unify_ty(left: &Ty, right: &Ty) -> Option<Ty> {
    match (left, right) {
        (Ty::Any, _) | (_, Ty::Any) => Some(Ty::Any),
        (Ty::Out(a), Ty::Out(b)) => {
            let mut both = a.clone();
            both.extend(b.clone());
            Some(Ty::Out(both))
        }
        (Ty::List(a), Ty::List(b)) => Some(Ty::List(Box::new(unify_ty(a, b)?))),
        (Ty::Record(a), Ty::Record(b)) if a.matches(b) => Some(Ty::Record(if a.id.is_some() {
            a.clone()
        } else {
            b.clone()
        })),
        (a, b) if a == b => Some(a.clone()),
        _ => None,
    }
}

impl Ty {
    /// Replaces outcome type variables inside this value type according to `subst`.
    pub(crate) fn substitute(&self, subst: &BTreeMap<String, Space>) -> Ty {
        if subst.is_empty() {
            return self.clone();
        }
        match self {
            Ty::List(each) => Ty::List(Box::new(each.substitute(subst))),
            Ty::Out(space) => Ty::Out(space.substitute(subst)),
            other => other.clone(),
        }
    }
}

/// Joins the type of one more place where a name is taken.
fn join(found: &mut BTreeMap<String, Ty>, name: &str, ty: Ty) {
    match found.get_mut(name) {
        None => {
            found.insert(name.to_owned(), ty);
        }
        Some(Ty::Out(space)) => match ty {
            Ty::Out(more) => space.extend(more),
            _ => *found.get_mut(name).expect("a name found") = Ty::Any,
        },
        Some(Ty::Record(existing)) => match ty {
            Ty::Record(other) if existing.matches(&other) => {
                if existing.id.is_none() && other.id.is_some() {
                    *existing = other;
                }
            }
            _ => *found.get_mut(name).expect("a name found") = Ty::Any,
        },
        Some(known) if *known == ty => {}
        Some(known) => *known = Ty::Any,
    }
}

fn bind_shape(
    pattern: &Pat,
    shape: &Shape,
    typed: &BTreeMap<String, Ty>,
    found: &mut BTreeMap<String, Ty>,
) {
    if let Pat::Bind { name, reading } = pattern {
        let ty = match reading {
            Some(reading) => bound_reading_ty(name, reading, typed),
            None => Space::of(vec![shape.clone()]).into_ty(),
        };
        join(found, name, ty);
        return;
    }
    let (bind, fields) = match pattern {
        Pat::Anything { bind } | Pat::Kind { bind } | Pat::Literal { bind, .. } => (bind, None),
        Pat::Outcome { bind, fields, .. } => (bind, fields.as_deref()),
        Pat::List { bind, fields } => (bind, Some(fields.as_slice())),
        Pat::Bind { .. } => unreachable!("handled above"),
    };
    if let Shape::Var { name, bound } = shape {
        if let Some(bind_name) = bind {
            let whole = if matches!(pattern, Pat::Anything { .. }) {
                Some(shape.clone())
            } else {
                let narrowed = meet_pat_typed(bound, pattern, typed);
                (!narrowed.is_empty()).then(|| Shape::Var {
                    name: name.clone(),
                    bound: Box::new(narrowed),
                })
            };
            if let Some(whole) = whole {
                join(found, bind_name, Ty::Out(Space::of(vec![whole])));
            }
        }
        if fields.is_some() {
            let without_bind = strip_bind(pattern);
            for inner in &bound.0 {
                if may_shape(&without_bind, inner, typed) {
                    bind_shape(&without_bind, inner, typed, found);
                }
            }
        }
        return;
    }
    if let Some(name) = bind {
        join(found, name, Space::of(vec![shape.clone()]).into_ty());
    }
    let Some(fields) = fields else { return };
    match (pattern, shape) {
        (Pat::Outcome { .. }, Shape::Outcome { fields: theirs, .. }) => {
            let types: Vec<FieldTy> = match theirs {
                Fields::Exact(types) => types.clone(),
                Fields::Any => Vec::new(),
            };
            let aligned = align(fields, types.len());
            for (index, field) in fields.iter().enumerate() {
                let ty = match (theirs, aligned.as_ref().and_then(|aligned| aligned[index])) {
                    (Fields::Exact(types), Some(at)) => field_ty(&types[at]),
                    _ => Ty::Any,
                };
                bind_field(field, ty, typed, found);
            }
        }
        (Pat::List { .. }, Shape::List { elements, after }) => {
            if let [PatField::Rest, found_one, PatField::Rest] = fields {
                let mut each = Space::default();
                for (index, element) in elements.iter().enumerate() {
                    each.extend(first_match_space(
                        index, element, elements, after, found_one, typed,
                    ));
                }
                bind_field(found_one, each.into_ty(), typed, found);
                return;
            }
            let aligned = align(fields, elements.len());
            let pruned = if !after.is_empty()
                && let Some(aligned) = &aligned
            {
                intersect_dag_row(fields, aligned, elements, after, typed)
            } else {
                None
            };
            let source = pruned.as_deref().unwrap_or(elements.as_slice());
            for (index, field) in fields.iter().enumerate() {
                let ty = match aligned.as_ref().and_then(|aligned| aligned[index]) {
                    Some(at) => source[at].clone().into_ty(),
                    None => Ty::Any,
                };
                bind_field(field, ty, typed, found);
            }
        }
        (Pat::List { .. }, Shape::ListOf { each, .. }) => {
            let elem_ty = (**each).clone().into_ty();
            for field in fields {
                bind_field(field, elem_ty.clone(), typed, found);
            }
        }
        (_, Shape::Anything) => {
            for field in fields {
                bind_field(field, Ty::Any, typed, found);
            }
        }
        _ => {}
    }
}

fn bind_field(
    field: &PatField,
    ty: Ty,
    typed: &BTreeMap<String, Ty>,
    found: &mut BTreeMap<String, Ty>,
) {
    match field {
        PatField::Bind { name, reading } => {
            let ty = match reading {
                Some(reading) => bound_reading_ty(name, reading, typed),
                None => ty,
            };
            join(found, name, ty);
        }
        PatField::Pattern(pattern) => match ty {
            Ty::Out(space) => {
                for shape in space
                    .0
                    .iter()
                    .filter(|shape| may_shape(pattern, shape, typed))
                {
                    bind_shape(pattern, shape, typed, found);
                }
            }
            _ => bind_shape(pattern, &Shape::Anything, typed, found),
        },
        _ => {}
    }
}

fn bound_reading_ty(name: &str, reading: &Reading, typed: &BTreeMap<String, Ty>) -> Ty {
    typed
        .get(name)
        .cloned()
        .unwrap_or_else(|| reading_ty(reading))
}

/// The type a reading gives what it reads.
pub(crate) fn reading_ty(reading: &Reading) -> Ty {
    match reading {
        Reading::Text => Ty::Text,
        Reading::Number => Ty::Number,
        Reading::List(each) => Ty::List(Box::new(reading_ty(each))),
        Reading::Record { ty, .. } => Ty::Record(RecordTy::named(ty.clone())),
        Reading::Any => Ty::Any,
    }
}

/// The type of a value an outcome carries.
fn field_ty(field: &FieldTy) -> Ty {
    match field {
        FieldTy::Ty(ty) => ty.clone(),
        FieldTy::Literal(value) => value_ty(value),
    }
}

/// The type of a value.
pub(crate) fn value_ty(value: &Val) -> Ty {
    match value {
        Val::Text(_) => Ty::Text,
        Val::Number(_) => Ty::Number,
        Val::List(list) => Ty::List(Box::new(list.first().map_or(Ty::Any, value_ty))),
        Val::Record { ty, .. } => Ty::Record(RecordTy::named(ty.clone())),
        Val::Outcome { head, values } => Ty::Out(Space::of(vec![Space::outcome(
            head.clone(),
            values
                .iter()
                .map(|value| FieldTy::Literal(value.clone()))
                .collect(),
        )])),
    }
}

/// Where each field of a pattern stands among this many values: `None` for
/// `...`, and no alignment at all when the counts cannot agree.
pub(crate) fn align(fields: &[PatField], count: usize) -> Option<Vec<Option<usize>>> {
    let rest = fields.iter().position(|field| *field == PatField::Rest);
    match rest {
        None => (fields.len() == count).then(|| (0..count).map(Some).collect()),
        Some(rest) => {
            let after = fields.len() - rest - 1;
            if rest + after > count {
                return None;
            }
            let mut aligned: Vec<Option<usize>> = (0..rest).map(Some).collect();
            aligned.push(None);
            aligned.extend((count - after..count).map(Some));
            Some(aligned)
        }
    }
}

/// Whether one type of value fits another.
pub(crate) fn ty_fits(ty: &Ty, other: &Ty) -> bool {
    match (ty, other) {
        (Ty::Any, _) | (_, Ty::Any) => true,
        (Ty::List(ty), Ty::List(other)) => ty_fits(ty, other),
        (Ty::Out(space), Ty::Out(other)) => space.fits(other),
        (Ty::Record(a), Ty::Record(b)) => a.matches(b),
        (ty, other) => ty == other,
    }
}

fn shape_fits_space(shape: &Shape, other: &Space) -> bool {
    if let Shape::Var { name, bound } = shape {
        return other.0.iter().any(|theirs| match theirs {
            Shape::Var {
                name: their_name,
                bound: their_bound,
            } => name == their_name && bound.fits(their_bound),
            Shape::Anything => true,
            _ => false,
        }) || bound.fits(other);
    }
    other.0.iter().any(|theirs| shape_fits(shape, theirs))
}

fn strip_bind(pattern: &Pat) -> Pat {
    match pattern {
        Pat::Outcome { head, fields, .. } => Pat::Outcome {
            head: head.clone(),
            fields: fields.clone(),
            bind: None,
        },
        Pat::Kind { .. } => Pat::Kind { bind: None },
        Pat::Anything { .. } => Pat::Anything { bind: None },
        Pat::List { fields, .. } => Pat::List {
            fields: fields.clone(),
            bind: None,
        },
        Pat::Literal { value, .. } => Pat::Literal {
            value: value.clone(),
            bind: None,
        },
        Pat::Bind { .. } => Pat::Anything { bind: None },
    }
}

fn shape_has_vars(shape: &Shape) -> bool {
    match shape {
        Shape::Var { .. } => true,
        Shape::Anything => false,
        Shape::Value { ty, .. } => ty_has_vars(ty),
        Shape::ListOf { each, .. } => each.0.iter().any(shape_has_vars),
        Shape::List { elements, .. } => elements
            .iter()
            .any(|space| space.0.iter().any(shape_has_vars)),
        Shape::Outcome { fields, .. } => match fields {
            Fields::Any => false,
            Fields::Exact(fields) => fields.iter().any(field_has_vars),
        },
    }
}

fn field_has_vars(field: &FieldTy) -> bool {
    match field {
        FieldTy::Literal(_) => false,
        FieldTy::Ty(ty) => ty_has_vars(ty),
    }
}

fn ty_has_vars(ty: &Ty) -> bool {
    match ty {
        Ty::Out(space) => space.0.iter().any(shape_has_vars),
        Ty::List(each) => ty_has_vars(each),
        _ => false,
    }
}

fn substitute_shape(shape: &Shape, subst: &BTreeMap<String, Space>, out: &mut Space) {
    match shape {
        Shape::Var { name, bound } => {
            let bound = bound.substitute(subst);
            match subst.get(name) {
                Some(actual) => {
                    if bound.0.contains(&Shape::Anything) {
                        out.extend(actual.clone());
                    } else {
                        for item in &actual.0 {
                            if shape_fits_space(item, &bound) {
                                out.add(item.clone());
                            } else if *item == Shape::Anything {
                                out.extend(bound.clone());
                            }
                        }
                    }
                }
                None => out.add(Shape::Var {
                    name: name.clone(),
                    bound: Box::new(bound),
                }),
            }
        }
        Shape::Outcome { head, fields } => {
            let fields = match fields {
                Fields::Any => Fields::Any,
                Fields::Exact(fields) => Fields::Exact(
                    fields
                        .iter()
                        .map(|field| match field {
                            FieldTy::Ty(ty) => FieldTy::Ty(ty.substitute(subst)),
                            FieldTy::Literal(value) => FieldTy::Literal(value.clone()),
                        })
                        .collect(),
                ),
            };
            out.add(Shape::Outcome {
                head: head.clone(),
                fields,
            });
        }
        Shape::List { elements, after } => {
            out.add(Shape::List {
                elements: elements
                    .iter()
                    .map(|space| space.substitute(subst))
                    .collect(),
                after: after.clone(),
            });
        }
        Shape::ListOf { each, min, max } => {
            out.add(Shape::ListOf {
                each: Box::new(each.substitute(subst)),
                min: *min,
                max: *max,
            });
        }
        Shape::Value { ty, excluded } => {
            out.add(Shape::Value {
                ty: ty.substitute(subst),
                excluded: excluded.clone(),
            });
        }
        Shape::Anything => out.add(Shape::Anything),
    }
}

/// Infers outcome type-variable bindings by matching `actual` against a
/// polymorphic `expected` space, returning any shapes of `actual` that do not
/// fit `expected`.
pub(crate) fn infer_space(
    actual: &Space,
    expected: &Space,
    subst: &mut BTreeMap<String, Space>,
) -> Vec<Shape> {
    let mut outside = Vec::new();
    for shape in &actual.0 {
        // 1. Concrete (var-free) shape in `expected` already covers `shape`.
        let concrete_expected = Space::of(
            expected
                .0
                .iter()
                .filter(|theirs| !shape_has_vars(theirs))
                .cloned()
                .collect(),
        );
        if !concrete_expected.is_empty() && shape_fits_space(shape, &concrete_expected) {
            continue;
        }
        // 2. Structural wrapper shape containing type variables.
        if infer_structural(shape, expected, subst, &mut outside) {
            continue;
        }
        // 3. Direct outcome type variable in `expected`, preferring the first
        //    bounded variable (e.g. `Ok: @ok(...)`) over an unbounded (`*`) one.
        let one = Space::of(vec![shape.clone()]);
        let matching_var = expected
            .0
            .iter()
            .find_map(|theirs| match theirs {
                Shape::Var { name, bound }
                    if !bound.0.contains(&Shape::Anything) && one.fits(bound) =>
                {
                    Some(name.clone())
                }
                _ => None,
            })
            .or_else(|| {
                expected.0.iter().find_map(|theirs| match theirs {
                    Shape::Var { name, bound } if one.fits(bound) => Some(name.clone()),
                    _ => None,
                })
            });
        if let Some(name) = matching_var {
            subst.entry(name).or_default().add(shape.clone());
            continue;
        }
        outside.push(shape.clone());
    }
    outside
}

fn infer_structural(
    shape: &Shape,
    expected: &Space,
    subst: &mut BTreeMap<String, Space>,
    outside: &mut Vec<Shape>,
) -> bool {
    match shape {
        Shape::List { elements, .. } => {
            for theirs in &expected.0 {
                if !shape_has_vars(theirs) {
                    continue;
                }
                match theirs {
                    Shape::ListOf { each: each_exp, .. } => {
                        for element in elements {
                            outside.extend(infer_space(element, each_exp, subst));
                        }
                        return true;
                    }
                    Shape::List {
                        elements: exp_elements,
                        ..
                    } if elements.len() == exp_elements.len() => {
                        for (element, exp) in elements.iter().zip(exp_elements) {
                            outside.extend(infer_space(element, exp, subst));
                        }
                        return true;
                    }
                    _ => {}
                }
            }
            false
        }
        Shape::ListOf { each: each_act, .. } => {
            for theirs in &expected.0 {
                if let Shape::ListOf { each: each_exp, .. } = theirs
                    && shape_has_vars(theirs)
                {
                    outside.extend(infer_space(each_act, each_exp, subst));
                    return true;
                }
            }
            false
        }
        Shape::Outcome { head, fields } => {
            for theirs in &expected.0 {
                let Shape::Outcome {
                    head: exp_head,
                    fields: exp_fields,
                } = theirs
                else {
                    continue;
                };
                if !shape_has_vars(theirs) {
                    continue;
                }
                if !(head == exp_head || (*head == Head::Blocked && *exp_head == Head::Fail)) {
                    continue;
                }
                match (fields, exp_fields) {
                    (_, Fields::Any) => return true,
                    (Fields::Exact(act_f), Fields::Exact(exp_f)) if act_f.len() == exp_f.len() => {
                        let mut trial = subst.clone();
                        let ok = act_f
                            .iter()
                            .zip(exp_f)
                            .all(|(a, e)| infer_field(a, e, &mut trial));
                        if ok {
                            *subst = trial;
                            return true;
                        }
                    }
                    _ => {}
                }
            }
            false
        }
        _ => false,
    }
}

fn infer_field(actual: &FieldTy, expected: &FieldTy, subst: &mut BTreeMap<String, Space>) -> bool {
    match (actual, expected) {
        (FieldTy::Literal(v), FieldTy::Literal(e)) => v == e,
        (FieldTy::Literal(v), FieldTy::Ty(ty)) => infer_ty(&value_ty(v), ty, subst),
        (FieldTy::Ty(Ty::Any), _) => true,
        (FieldTy::Ty(_), FieldTy::Literal(_)) => false,
        (FieldTy::Ty(a), FieldTy::Ty(e)) => infer_ty(a, e, subst),
    }
}

/// Infers outcome type-variable bindings from a value type `actual` against `expected`.
pub(crate) fn infer_ty(actual: &Ty, expected: &Ty, subst: &mut BTreeMap<String, Space>) -> bool {
    match (actual, expected) {
        (Ty::Any, _) | (_, Ty::Any) => true,
        (Ty::Out(a), Ty::Out(e)) => infer_space(a, e, subst).is_empty(),
        (Ty::List(a), Ty::List(e)) => infer_ty(a, e, subst),
        (Ty::Record(a), Ty::Record(b)) => a.matches(b),
        (a, b) => a == b,
    }
}

fn field_fits(field: &FieldTy, other: &FieldTy) -> bool {
    match (field, other) {
        (FieldTy::Literal(value), FieldTy::Literal(theirs)) => value == theirs,
        (FieldTy::Literal(value), FieldTy::Ty(ty)) => ty_fits(&value_ty(value), ty),
        (FieldTy::Ty(Ty::Any), _) => true,
        (FieldTy::Ty(_), FieldTy::Literal(_)) => false,
        (FieldTy::Ty(ty), FieldTy::Ty(other)) => ty_fits(ty, other),
    }
}

fn shape_fits(shape: &Shape, other: &Shape) -> bool {
    match (shape, other) {
        (Shape::Value { .. }, _) => false,
        (_, Shape::Anything) => true,
        (
            Shape::Outcome { head, fields },
            Shape::Outcome {
                head: theirs,
                fields: their_fields,
            },
        ) => {
            (head == theirs || (*head == Head::Blocked && *theirs == Head::Fail))
                && match (fields, their_fields) {
                    (_, Fields::Any) => true,
                    (Fields::Any, Fields::Exact(_)) => false,
                    (Fields::Exact(fields), Fields::Exact(theirs)) => {
                        fields.len() == theirs.len()
                            && fields
                                .iter()
                                .zip(theirs)
                                .all(|(one, other)| field_fits(one, other))
                    }
                }
        }
        (
            Shape::List { elements, .. },
            Shape::List {
                elements: theirs, ..
            },
        ) => {
            elements.len() == theirs.len()
                && elements
                    .iter()
                    .zip(theirs)
                    .all(|(one, other)| one.fits(other))
        }
        (Shape::List { elements, .. }, Shape::ListOf { each, min, max }) => {
            elements.len() >= *min
                && max.is_none_or(|m| elements.len() <= m)
                && elements.iter().all(|one| one.fits(each))
        }
        (
            Shape::ListOf { each, min, max },
            Shape::ListOf {
                each: theirs,
                min: their_min,
                max: their_max,
            },
        ) => {
            *min >= *their_min
                && match (max, their_max) {
                    (_, None) => true,
                    (Some(a), Some(b)) => a <= b,
                    (None, Some(_)) => false,
                }
                && each.fits(theirs)
        }
        _ => false,
    }
}

/// Whether a pattern can match a value of a shape.
pub(crate) fn may_shape(pattern: &Pat, shape: &Shape, typed: &BTreeMap<String, Ty>) -> bool {
    if *shape == Shape::Anything {
        return true;
    }
    if let Shape::Var { bound, .. } = shape {
        return match pattern {
            Pat::Anything { .. } | Pat::Bind { reading: None, .. } => true,
            _ => bound.may_typed(&TypedPat {
                pat: pattern,
                types: typed,
            }),
        };
    }
    match pattern {
        Pat::Anything { .. } => true,
        Pat::Bind {
            name,
            reading: Some(reading),
        } => {
            let read = bound_reading_ty(name, reading, typed);
            match shape {
                Shape::Value { ty, .. } => match ty {
                    Ty::Text | Ty::Any => true,
                    other => ty_fits(other, &read),
                },
                Shape::ListOf { .. } | Shape::List { .. } => match &read {
                    Ty::Any => true,
                    Ty::List(_) => ty_fits(&Space::of(vec![shape.clone()]).into_ty(), &read),
                    Ty::Out(space) => Space::of(vec![shape.clone()]).fits(space),
                    _ => false,
                },
                Shape::Outcome { .. } => match &read {
                    Ty::Any => true,
                    Ty::Out(space) => Space::of(vec![shape.clone()]).fits(space),
                    _ => false,
                },
                Shape::Anything | Shape::Var { .. } => unreachable!("handled above"),
            }
        }
        Pat::Bind { reading: None, .. } => true,
        Pat::Literal { value, .. } => match shape {
            Shape::Value { ty, excluded } => {
                ty_fits(&value_ty(value), ty) && !excluded.contains(value)
            }
            _ => false,
        },
        Pat::Kind { .. } => {
            matches!(shape, Shape::Outcome { head, .. } if !matches!(head, Head::Named(_)))
        }
        Pat::Outcome { head, fields, .. } => match shape {
            Shape::Outcome {
                head: theirs,
                fields: their_fields,
            } if under(theirs, head) => match (fields, their_fields) {
                (None, _) | (Some(_), Fields::Any) => true,
                (Some(fields), Fields::Exact(types)) => match align(fields, types.len()) {
                    None => false,
                    Some(aligned) => fields.iter().zip(&aligned).all(|(field, at)| match at {
                        None => true,
                        Some(at) => may_field(field, &types[*at], typed),
                    }),
                },
            },
            _ => false,
        },
        Pat::List { fields, .. } => match shape {
            Shape::List { elements, after } => {
                if let [PatField::Rest, found, PatField::Rest] = fields.as_slice() {
                    return elements.iter().enumerate().any(|(index, element)| {
                        let space =
                            first_match_space(index, element, elements, after, found, typed);
                        may_element(found, &space, typed)
                    });
                }
                match align(fields, elements.len()) {
                    None => false,
                    Some(aligned) => {
                        let ok = fields.iter().zip(&aligned).all(|(field, at)| match at {
                            None => true,
                            Some(at) => may_element(field, &elements[*at], typed),
                        });
                        if !ok {
                            return false;
                        }
                        if after.is_empty() {
                            true
                        } else {
                            intersect_dag_row(fields, &aligned, elements, after, typed).is_some()
                        }
                    }
                }
            }
            Shape::ListOf { each, min, max } => {
                let has_rest = fields.contains(&PatField::Rest);
                let fixed = fields.iter().filter(|f| **f != PatField::Rest).count();
                if !has_rest && fixed < *min {
                    return false;
                }
                if max.is_some_and(|m| fixed > m) {
                    return false;
                }
                if each.is_empty() && fixed > 0 {
                    return false;
                }
                fields
                    .iter()
                    .all(|field| *field == PatField::Rest || may_element(field, each, typed))
            }
            _ => false,
        },
    }
}

fn may_element(field: &PatField, element: &Space, typed: &BTreeMap<String, Ty>) -> bool {
    if element.is_empty() {
        return false;
    }
    match field {
        PatField::Pattern(pattern) => element.may_typed(&TypedPat {
            pat: pattern,
            types: typed,
        }),
        PatField::Literal(val) => element.may_typed(&TypedPat {
            pat: &Pat::Literal {
                value: val.clone(),
                bind: None,
            },
            types: typed,
        }),
        PatField::Bind {
            name,
            reading: Some(reading),
        } => element.may_typed(&TypedPat {
            pat: &Pat::Bind {
                name: name.clone(),
                reading: Some(reading.clone()),
            },
            types: typed,
        }),
        _ => true,
    }
}

/// For `[..., found, ...]` left-to-right matching on a DAG list, `@blocked` at
/// `index` can never be the first matching element if every falsifying path of
/// `after[index]` guarantees some predecessor already matched `found`.
fn first_match_space(
    index: usize,
    element: &Space,
    elements: &[Space],
    after: &[Option<BranchDep>],
    found: &PatField,
    typed: &BTreeMap<String, Ty>,
) -> Space {
    let Some(dep) = after.get(index).and_then(Option::as_ref) else {
        return element.clone();
    };
    let PatField::Pattern(pat) = found else {
        return element.clone();
    };
    if dep_block_covered_by(dep, elements, pat, typed) {
        let blocked = Pat::Outcome {
            head: Head::Blocked,
            fields: None,
            bind: None,
        };
        element.minus(&blocked)
    } else {
        element.clone()
    }
}

fn dep_block_covered_by(
    dep: &BranchDep,
    elements: &[Space],
    pat: &Pat,
    typed: &BTreeMap<String, Ty>,
) -> bool {
    match dep {
        BranchDep::On { branch, when } => space_minus_when(&elements[*branch], when)
            .minus_typed(&TypedPat { pat, types: typed })
            .is_empty(),
        BranchDep::All(items) => items
            .iter()
            .all(|item| dep_block_covered_by(item, elements, pat, typed)),
        BranchDep::Any(items) => items
            .iter()
            .any(|item| dep_block_covered_by(item, elements, pat, typed)),
    }
}

fn space_may_when(space: &Space, when: &[Pat]) -> bool {
    if when.is_empty() {
        space.may(&BranchDep::ok_pat())
    } else {
        when.iter().any(|pat| space.may(pat))
    }
}

fn space_minus_when(space: &Space, when: &[Pat]) -> Space {
    if when.is_empty() {
        space.minus(&BranchDep::ok_pat())
    } else {
        when.iter()
            .fold(space.clone(), |remaining, pat| remaining.minus(pat))
    }
}

fn space_meet_when(space: &Space, when: &[Pat]) -> Space {
    if when.is_empty() {
        meet_pat(space, &BranchDep::ok_pat())
    } else {
        let mut out = Space::default();
        for pat in when {
            out.extend(meet_pat(space, pat));
        }
        out
    }
}

/// Incremental DAG reachability and effective-space tracker.
///
/// Branches are appended in topological order (`after` references only
/// indices `< index`), computing each branch's effective outcome space and
/// reachability (`can_run`) once without recomputing earlier prefixes.
#[derive(Default)]
pub(crate) struct DagState {
    effective: Vec<Space>,
    afters: Vec<Option<BranchDep>>,
    can_runs: Vec<bool>,
    /// Inclusive transitive ancestor bitset per branch (`ancestors[i]` has bit
    /// `j` set iff `j == i` or `j` is a transitive predecessor of `i`).
    ancestors: Vec<Vec<u64>>,
    has_any_dep: bool,
}

impl DagState {
    pub(crate) fn with_capacity(capacity: usize) -> DagState {
        DagState {
            effective: Vec::with_capacity(capacity),
            afters: Vec::with_capacity(capacity),
            can_runs: Vec::with_capacity(capacity),
            ancestors: Vec::with_capacity(capacity),
            has_any_dep: false,
        }
    }

    pub(crate) fn effective(&self) -> &[Space] {
        &self.effective
    }

    pub(crate) fn push(&mut self, mut space: Space, after: Option<BranchDep>) {
        let index = self.effective.len();
        let mut bits = vec![0u64; (index / 64) + 1];
        bits[index / 64] |= 1u64 << (index % 64);

        let (can_run, can_block) = match &after {
            None => (true, false),
            Some(dep) => {
                self.has_any_dep = true;
                let mut has_diamond = false;
                dep.for_each_leaf(&mut |pred, _| {
                    let pred_bits = &self.ancestors[pred];
                    for (w, &pb) in pred_bits.iter().enumerate() {
                        if (bits[w] & pb) != 0 {
                            has_diamond = true;
                        }
                        bits[w] |= pb;
                    }
                });
                let local_run = dep_can_run(dep, self.effective.as_slice());
                let local_block = dep_can_block(dep, self.effective.as_slice());
                if !has_diamond {
                    (local_run, local_block)
                } else {
                    let can_run = local_run
                        && dag_trial_satisfiable(&self.effective, &self.afters, dep, &bits, true);
                    let can_block = local_block
                        && dag_trial_satisfiable(&self.effective, &self.afters, dep, &bits, false);
                    (can_run, can_block)
                }
            }
        };

        if !can_run {
            space = Space::blocked();
        } else if can_block {
            space.add(Space::outcome(Head::Blocked, Vec::new()));
        }
        self.effective.push(space);
        self.afters.push(after);
        self.can_runs.push(can_run);
        self.ancestors.push(bits);
    }

    pub(crate) fn into_checked(self) -> (Shape, Vec<Space>, Vec<bool>) {
        if !self.has_any_dep {
            let elements = self.effective.clone();
            return (
                Shape::List {
                    elements,
                    after: Vec::new(),
                },
                self.effective,
                self.can_runs,
            );
        }
        (
            Shape::List {
                elements: self.effective.clone(),
                after: self.afters,
            },
            self.effective,
            self.can_runs,
        )
    }
}

trait SpaceRow {
    fn get(&self, index: usize) -> &Space;
    fn set(&mut self, index: usize, space: Space);
}

impl SpaceRow for [Space] {
    fn get(&self, index: usize) -> &Space {
        &self[index]
    }

    fn set(&mut self, index: usize, space: Space) {
        self[index] = space;
    }
}

struct SparseRow<'a> {
    base: &'a [Space],
    overrides: BTreeMap<usize, Space>,
}

impl SpaceRow for SparseRow<'_> {
    fn get(&self, index: usize) -> &Space {
        self.overrides.get(&index).unwrap_or(&self.base[index])
    }

    fn set(&mut self, index: usize, space: Space) {
        self.overrides.insert(index, space);
    }
}

fn bitset_indices(bits: &[u64], limit: usize) -> Vec<usize> {
    let mut out = Vec::new();
    for (word_idx, &word) in bits.iter().enumerate() {
        let mut w = word;
        let base = word_idx * 64;
        while w != 0 {
            let bit = w.trailing_zeros() as usize;
            let idx = base + bit;
            if idx >= limit {
                return out;
            }
            out.push(idx);
            w &= w - 1;
        }
    }
    out
}

/// Checks whether a diamond dependency `dep` on a new branch can be satisfied
/// (`expect_run == true`) or falsified (`expect_run == false`) consistently
/// with its ancestor cone, using copy-on-write overrides over `effective`.
fn dag_trial_satisfiable(
    effective: &[Space],
    afters: &[Option<BranchDep>],
    dep: &BranchDep,
    cone_bits: &[u64],
    expect_run: bool,
) -> bool {
    let mut row = SparseRow {
        base: effective,
        overrides: BTreeMap::new(),
    };
    let mut changed = false;
    let ok = if expect_run {
        enforce_dep_true(dep, &mut row, &mut changed)
    } else {
        enforce_dep_false(dep, &mut row, &mut changed)
    };
    if !ok {
        return false;
    }
    if !changed {
        return true;
    }
    let cone = bitset_indices(cone_bits, effective.len());
    let blocked = Pat::Outcome {
        head: Head::Blocked,
        fields: None,
        bind: None,
    };
    loop {
        let mut iter_changed = false;
        for &idx in cone.iter().rev() {
            let Some(node_dep) = afters[idx].as_ref() else {
                continue;
            };
            let space = row.get(idx);
            if !space.may(&blocked) {
                if !enforce_dep_true(node_dep, &mut row, &mut iter_changed) {
                    return false;
                }
            } else if space.minus(&blocked).is_empty()
                && !enforce_dep_false(node_dep, &mut row, &mut iter_changed)
            {
                return false;
            }
        }
        for &idx in &cone {
            let Some(node_dep) = afters[idx].as_ref() else {
                continue;
            };
            let must_block = !dep_can_run(node_dep, &row);
            let cannot_block = !dep_can_block(node_dep, &row);
            if !must_block && !cannot_block {
                continue;
            }
            let current = row.get(idx);
            let narrowed = if must_block {
                meet_pat(current, &blocked)
            } else {
                current.minus(&blocked)
            };
            if narrowed.is_empty() {
                return false;
            }
            if narrowed != *current {
                row.set(idx, narrowed);
                iter_changed = true;
            }
        }
        let ok = if expect_run {
            enforce_dep_true(dep, &mut row, &mut iter_changed)
        } else {
            enforce_dep_false(dep, &mut row, &mut iter_changed)
        };
        if !ok {
            return false;
        }
        if !iter_changed {
            return true;
        }
    }
}

fn dep_can_run<R: SpaceRow + ?Sized>(dep: &BranchDep, elements: &R) -> bool {
    match dep {
        BranchDep::On { branch, when } => space_may_when(elements.get(*branch), when),
        BranchDep::All(items) => items.iter().all(|item| dep_can_run(item, elements)),
        BranchDep::Any(items) => items.iter().any(|item| dep_can_run(item, elements)),
    }
}

fn dep_can_block<R: SpaceRow + ?Sized>(dep: &BranchDep, elements: &R) -> bool {
    match dep {
        BranchDep::On { branch, when } => !space_minus_when(elements.get(*branch), when).is_empty(),
        BranchDep::All(items) => items.iter().any(|item| dep_can_block(item, elements)),
        BranchDep::Any(items) => items.iter().all(|item| dep_can_block(item, elements)),
    }
}

fn enforce_dep_true<R: SpaceRow + ?Sized>(
    dep: &BranchDep,
    elements: &mut R,
    changed: &mut bool,
) -> bool {
    match dep {
        BranchDep::On { branch, when } => {
            let current = elements.get(*branch);
            let narrowed = space_meet_when(current, when);
            if narrowed.is_empty() {
                return false;
            }
            if narrowed != *current {
                elements.set(*branch, narrowed);
                *changed = true;
            }
            true
        }
        BranchDep::All(items) => items
            .iter()
            .all(|item| enforce_dep_true(item, elements, changed)),
        BranchDep::Any(items) => {
            let mut single: Option<&BranchDep> = None;
            let mut count = 0usize;
            for item in items {
                if dep_can_run(item, elements) {
                    single = Some(item);
                    count += 1;
                    if count > 1 {
                        return true;
                    }
                }
            }
            match single {
                None => false,
                Some(only) => enforce_dep_true(only, elements, changed),
            }
        }
    }
}

fn enforce_dep_false<R: SpaceRow + ?Sized>(
    dep: &BranchDep,
    elements: &mut R,
    changed: &mut bool,
) -> bool {
    match dep {
        BranchDep::On { branch, when } => {
            let current = elements.get(*branch);
            let narrowed = space_minus_when(current, when);
            if narrowed.is_empty() {
                return false;
            }
            if narrowed != *current {
                elements.set(*branch, narrowed);
                *changed = true;
            }
            true
        }
        BranchDep::Any(items) => items
            .iter()
            .all(|item| enforce_dep_false(item, elements, changed)),
        BranchDep::All(items) => {
            let mut single: Option<&BranchDep> = None;
            let mut count = 0usize;
            for item in items {
                if dep_can_block(item, elements) {
                    single = Some(item);
                    count += 1;
                    if count > 1 {
                        return true;
                    }
                }
            }
            match single {
                None => false,
                Some(only) => enforce_dep_false(only, elements, changed),
            }
        }
    }
}

fn meet_pat_typed(space: &Space, pat: &Pat, typed: &BTreeMap<String, Ty>) -> Space {
    let mut out = Space::default();
    for shape in &space.0 {
        match (shape, pat) {
            (Shape::Anything, Pat::Anything { .. }) => out.add(Shape::Anything),
            (Shape::Anything, Pat::Outcome { head, .. }) => {
                out.add(Shape::Outcome {
                    head: head.clone(),
                    fields: if *head == Head::Blocked {
                        Fields::Exact(Vec::new())
                    } else {
                        Fields::Any
                    },
                });
            }
            (Shape::Anything, Pat::Kind { .. }) => {
                out.add(Shape::Outcome {
                    head: Head::Ok,
                    fields: Fields::Any,
                });
                out.add(Shape::Outcome {
                    head: Head::Fail,
                    fields: Fields::Any,
                });
            }
            (Shape::Anything, Pat::List { .. }) => {
                out.add(Space::list_of(Space::anything()));
            }
            (Shape::Anything, Pat::Literal { value, .. }) => {
                out.add(Shape::Value {
                    ty: value_ty(value),
                    excluded: Vec::new(),
                });
            }
            (Shape::Anything, Pat::Bind { reading: None, .. }) => out.add(Shape::Anything),
            (
                Shape::Anything,
                Pat::Bind {
                    name,
                    reading: Some(reading),
                },
            ) => {
                out.extend(Space::from_ty(&bound_reading_ty(name, reading, typed)));
            }
            (
                Shape::Var { name, bound },
                Pat::Anything { .. } | Pat::Bind { reading: None, .. },
            ) => {
                out.add(Shape::Var {
                    name: name.clone(),
                    bound: bound.clone(),
                });
            }
            (Shape::Var { name, bound }, _) => {
                let narrowed = meet_pat_typed(bound, pat, typed);
                if !narrowed.is_empty() {
                    out.add(Shape::Var {
                        name: name.clone(),
                        bound: Box::new(narrowed),
                    });
                }
            }
            (
                Shape::Value { .. },
                Pat::Bind {
                    name,
                    reading: Some(reading),
                },
            ) if may_shape(pat, shape, typed) => {
                out.extend(Space::from_ty(&bound_reading_ty(name, reading, typed)));
            }
            _ if may_shape(pat, shape, typed) => out.add(shape.clone()),
            _ => {}
        }
    }
    out
}

fn meet_pat(space: &Space, pat: &Pat) -> Space {
    meet_pat_typed(space, pat, &BTreeMap::new())
}

fn meet_element(field: &PatField, element: &Space, typed: &BTreeMap<String, Ty>) -> Space {
    match field {
        PatField::Pattern(pattern) => meet_pat_typed(element, pattern, typed),
        PatField::Literal(val) => meet_pat_typed(
            element,
            &Pat::Literal {
                value: val.clone(),
                bind: None,
            },
            typed,
        ),
        PatField::Bind {
            name,
            reading: Some(reading),
        } => meet_pat_typed(
            element,
            &Pat::Bind {
                name: name.clone(),
                reading: Some(reading.clone()),
            },
            typed,
        ),
        _ => element.clone(),
    }
}

/// Intersects a positional list pattern with a DAG `Shape::List` and prunes
/// inconsistent branch outcomes.
fn intersect_dag_row(
    fields: &[PatField],
    aligned: &[Option<usize>],
    elements: &[Space],
    after: &[Option<BranchDep>],
    typed: &BTreeMap<String, Ty>,
) -> Option<Vec<Space>> {
    let mut row = elements.to_vec();
    for (field, at) in fields.iter().zip(aligned) {
        if let Some(at) = *at {
            row[at] = meet_element(field, &row[at], typed);
            if row[at].is_empty() {
                return None;
            }
        }
    }
    prune_dag_row(row, after)
}

/// Enforces DAG consistency on a tuple of branch outcome spaces:
/// - if a branch's dependency gate cannot be satisfied, it must be `@blocked`;
/// - if its gate cannot fail, it cannot be `@blocked`;
/// - backward pass narrows predecessors whenever a dependent must or cannot be
///   `@blocked`.
fn prune_dag_row(mut elements: Vec<Space>, after: &[Option<BranchDep>]) -> Option<Vec<Space>> {
    if after.is_empty() {
        return Some(elements);
    }
    let blocked = Pat::Outcome {
        head: Head::Blocked,
        fields: None,
        bind: None,
    };
    loop {
        let mut changed = false;
        for index in 0..elements.len() {
            let Some(dep) = after.get(index).and_then(Option::as_ref) else {
                continue;
            };
            let must_block = !dep_can_run(dep, elements.as_slice());
            let cannot_block = !dep_can_block(dep, elements.as_slice());
            if !must_block && !cannot_block {
                continue;
            }
            let narrowed = if must_block {
                meet_pat(&elements[index], &blocked)
            } else {
                elements[index].minus(&blocked)
            };
            if narrowed.is_empty() {
                return None;
            }
            if narrowed != elements[index] {
                elements[index] = narrowed;
                changed = true;
            }
        }
        for index in (0..elements.len()).rev() {
            let Some(dep) = after.get(index).and_then(Option::as_ref) else {
                continue;
            };
            if !elements[index].may(&blocked) {
                if !enforce_dep_true(dep, elements.as_mut_slice(), &mut changed) {
                    return None;
                }
            } else if elements[index].minus(&blocked).is_empty()
                && !enforce_dep_false(dep, elements.as_mut_slice(), &mut changed)
            {
                return None;
            }
        }
        if !changed {
            return Some(elements);
        }
    }
}

fn may_field(field: &PatField, ty: &FieldTy, typed: &BTreeMap<String, Ty>) -> bool {
    match (field, ty) {
        (PatField::Any | PatField::Rest, _) | (PatField::Bind { reading: None, .. }, _) => true,
        (
            PatField::Bind {
                name,
                reading: Some(reading),
            },
            ty,
        ) => {
            let read = bound_reading_ty(name, reading, typed);
            match ty {
                FieldTy::Ty(Ty::Text | Ty::Any) => true,
                FieldTy::Ty(ty) => ty_fits(ty, &read),
                FieldTy::Literal(value) => ty_fits(&value_ty(value), &read),
            }
        }
        (PatField::Literal(value), FieldTy::Literal(theirs)) => value == theirs,
        (PatField::Literal(value), FieldTy::Ty(ty)) => ty_fits(&value_ty(value), ty),
        (PatField::Pattern(pattern), FieldTy::Ty(Ty::Out(space))) => space.may_typed(&TypedPat {
            pat: pattern,
            types: typed,
        }),
        (PatField::Pattern(_), FieldTy::Ty(Ty::Any)) => true,
        (PatField::Pattern(_), _) => false,
    }
}

/// Whether a pattern's place takes every value of a type.
fn covers_field(field: &PatField, ty: &FieldTy, typed: &BTreeMap<String, Ty>) -> bool {
    match (field, ty) {
        (PatField::Any | PatField::Rest, _) | (PatField::Bind { reading: None, .. }, _) => true,
        (
            PatField::Bind {
                name,
                reading: Some(reading),
            },
            ty,
        ) => {
            let read = bound_reading_ty(name, reading, typed);
            match ty {
                FieldTy::Ty(Ty::Any) => false,
                FieldTy::Ty(ty) => match (&read, ty) {
                    (Ty::Record(a), Ty::Record(b)) => a.matches(b),
                    _ => read == *ty,
                },
                FieldTy::Literal(value) => ty_fits(&value_ty(value), &read),
            }
        }
        (PatField::Literal(value), FieldTy::Literal(theirs)) => value == theirs,
        (PatField::Literal(_), FieldTy::Ty(_)) => false,
        (PatField::Pattern(pattern), FieldTy::Ty(Ty::Out(space))) => space
            .minus_typed(&TypedPat {
                pat: pattern,
                types: typed,
            })
            .is_empty(),
        (PatField::Pattern(_), _) => false,
    }
}

/// What is left of a value's type once a pattern's place has taken what it
/// surely takes: `Some` when that is known, empty when it takes all.
fn field_left(
    field: &PatField,
    ty: &FieldTy,
    typed: &BTreeMap<String, Ty>,
) -> Option<Vec<FieldTy>> {
    if covers_field(field, ty, typed) {
        return Some(Vec::new());
    }
    match (field, ty) {
        (PatField::Pattern(pattern), FieldTy::Ty(Ty::Out(space))) => {
            Some(vec![FieldTy::Ty(Ty::Out(space.minus_typed(&TypedPat {
                pat: pattern,
                types: typed,
            })))])
        }
        _ => None,
    }
}

/// What is left of one shape once a pattern has taken what it surely takes.
fn minus_shape(shape: &Shape, pattern: &Pat, typed: &BTreeMap<String, Ty>) -> Vec<Shape> {
    if !may_shape(pattern, shape, typed) {
        return vec![shape.clone()];
    }
    match (pattern, shape) {
        (Pat::Anything { .. } | Pat::Bind { reading: None, .. }, _) => Vec::new(),
        (_, Shape::Anything) => vec![shape.clone()],
        (_, Shape::Var { name, bound }) => {
            let rem = bound.minus_typed(&TypedPat {
                pat: pattern,
                types: typed,
            });
            if rem.is_empty() {
                Vec::new()
            } else {
                vec![Shape::Var {
                    name: name.clone(),
                    bound: Box::new(rem),
                }]
            }
        }
        (
            Pat::Bind {
                name,
                reading: Some(reading),
            },
            shape,
        ) => {
            let read = bound_reading_ty(name, reading, typed);
            let covered = match shape {
                Shape::Value { ty, .. } => match (&read, ty) {
                    (_, Ty::Any) => false,
                    (Ty::Record(a), Ty::Record(b)) => a.matches(b),
                    _ => read == *ty,
                },
                Shape::ListOf { .. } | Shape::List { .. } => {
                    let shape_ty = Space::of(vec![shape.clone()]).into_ty();
                    match (&read, &shape_ty) {
                        (Ty::List(_), Ty::List(_)) => ty_fits(&shape_ty, &read),
                        (Ty::Out(s), _) => Space::of(vec![shape.clone()]).fits(s),
                        _ => false,
                    }
                }
                Shape::Outcome { .. } => {
                    matches!(&read, Ty::Out(s) if Space::of(vec![shape.clone()]).fits(s))
                }
                Shape::Anything | Shape::Var { .. } => unreachable!("handled above"),
            };
            if covered {
                Vec::new()
            } else {
                vec![shape.clone()]
            }
        }
        (Pat::Literal { value, .. }, Shape::Value { ty, excluded }) => {
            let mut next = excluded.clone();
            if !next.contains(value) {
                next.push(value.clone());
            }
            vec![Shape::Value {
                ty: ty.clone(),
                excluded: next,
            }]
        }
        (Pat::Kind { .. }, _) => Vec::new(),
        (Pat::Outcome { fields: None, .. }, _) => Vec::new(),
        (
            Pat::Outcome {
                fields: Some(fields),
                ..
            },
            Shape::Outcome {
                head,
                fields: their_fields,
            },
        ) => match their_fields {
            Fields::Any => {
                if fields.iter().all(|field| *field == PatField::Rest) {
                    Vec::new()
                } else {
                    vec![shape.clone()]
                }
            }
            Fields::Exact(types) => {
                let aligned = align(fields, types.len()).expect("a pattern that may match aligns");
                let rows = decompose(
                    fields,
                    &aligned,
                    types,
                    |field, ty| covers_field(field, ty, typed),
                    |field, ty| field_left(field, ty, typed),
                );
                rows.into_iter()
                    .map(|types| Shape::Outcome {
                        head: head.clone(),
                        fields: Fields::Exact(types),
                    })
                    .collect()
            }
        },
        (Pat::List { fields, .. }, Shape::List { elements, after }) => {
            let types: Vec<FieldTy> = elements
                .iter()
                .map(|element| FieldTy::Ty(Ty::Out(element.clone())))
                .collect();
            if let [PatField::Rest, found, PatField::Rest] = fields.as_slice() {
                // No element matches: each is what the pattern leaves of it.
                let left: Option<Vec<Space>> = elements
                    .iter()
                    .map(|element| element_left(found, element, typed))
                    .collect();
                return match left {
                    Some(left) if left.iter().any(Space::is_empty) => Vec::new(),
                    Some(left) => prune_dag_row(left, after)
                        .map(|elements| Shape::List {
                            elements,
                            after: after.clone(),
                        })
                        .into_iter()
                        .collect(),
                    None => vec![shape.clone()],
                };
            }
            let aligned = align(fields, elements.len()).expect("a pattern that may match aligns");
            let rows = decompose(
                fields,
                &aligned,
                &types,
                |field, ty| covers_element(field, ty, typed),
                |field, ty| element_field_left(field, ty, typed),
            );
            rows.into_iter()
                .filter_map(|row| {
                    let elements: Vec<Space> = row
                        .into_iter()
                        .map(|field| match field {
                            FieldTy::Ty(Ty::Out(space)) => space,
                            _ => unreachable!("an element is outcomes"),
                        })
                        .collect();
                    prune_dag_row(elements, after).map(|elements| Shape::List {
                        elements,
                        after: after.clone(),
                    })
                })
                .collect()
        }
        (Pat::List { fields, .. }, Shape::ListOf { each, min, max }) => {
            if let [PatField::Rest, found, PatField::Rest] = fields.as_slice() {
                return match element_left(found, each, typed) {
                    Some(left) if left.is_empty() => {
                        if *min == 0 {
                            vec![Shape::ListOf {
                                each: each.clone(),
                                min: 0,
                                max: Some(0),
                            }]
                        } else {
                            Vec::new()
                        }
                    }
                    Some(left) => vec![Shape::ListOf {
                        each: Box::new(left),
                        min: *min,
                        max: *max,
                    }],
                    None => vec![shape.clone()],
                };
            }
            let has_rest = fields.contains(&PatField::Rest);
            let fixed = fields.iter().filter(|f| **f != PatField::Rest).count();
            if each.is_empty() {
                return Vec::new();
            }
            let each_ft = FieldTy::Ty(Ty::Out((**each).clone()));
            let all_cover = fields
                .iter()
                .all(|f| *f == PatField::Rest || covers_element(f, &each_ft, typed));
            if all_cover {
                if has_rest {
                    if fixed <= *min {
                        return Vec::new();
                    }
                    let upper = match max {
                        Some(m) => (*m).min(fixed - 1),
                        None => fixed - 1,
                    };
                    if *min <= upper {
                        return vec![Shape::ListOf {
                            each: each.clone(),
                            min: *min,
                            max: Some(upper),
                        }];
                    }
                    return Vec::new();
                }
                // Exact length `fixed` (`*min <= fixed`, and `max.is_none_or(|m| fixed <= m)`).
                let mut out = Vec::new();
                if *min < fixed {
                    out.push(Shape::ListOf {
                        each: each.clone(),
                        min: *min,
                        max: Some(fixed - 1),
                    });
                }
                if max.is_none_or(|m| fixed < m) {
                    out.push(Shape::ListOf {
                        each: each.clone(),
                        min: fixed + 1,
                        max: *max,
                    });
                }
                return out;
            }
            if !has_rest && fixed >= *min && fixed - *min <= 4 && max.is_none_or(|m| fixed <= m) {
                let mut out = Vec::new();
                if *min < fixed {
                    out.push(Shape::ListOf {
                        each: each.clone(),
                        min: *min,
                        max: Some(fixed - 1),
                    });
                }
                let exact = Shape::List {
                    elements: vec![(**each).clone(); fixed],
                    after: Vec::new(),
                };
                out.extend(minus_shape(&exact, pattern, typed));
                if max.is_none_or(|m| fixed < m) {
                    out.push(Shape::ListOf {
                        each: each.clone(),
                        min: fixed + 1,
                        max: *max,
                    });
                }
                return out;
            }
            vec![shape.clone()]
        }
        _ => vec![shape.clone()],
    }
}

/// What remains of `shape` for subsequent early (`!`) arms when `pattern` was
/// tried as an earlier early arm on partial tuples (where other branches may
/// still be unfinished).
fn minus_early_shape(shape: &Shape, pattern: &Pat, typed: &BTreeMap<String, Ty>) -> Vec<Shape> {
    if !may_shape(pattern, shape, typed) {
        return vec![shape.clone()];
    }
    match (pattern, shape) {
        (Pat::List { fields, .. }, Shape::List { elements, after }) => {
            if let [PatField::Rest, found, PatField::Rest] = fields.as_slice() {
                let left: Option<Vec<Space>> = elements
                    .iter()
                    .map(|element| element_left(found, element, typed))
                    .collect();
                return match left {
                    Some(left) if left.iter().all(Space::is_empty) => Vec::new(),
                    Some(left) => vec![Shape::List {
                        elements: left,
                        after: after.clone(),
                    }],
                    None => vec![shape.clone()],
                };
            }
            if let Some(aligned) = align(fields, elements.len()) {
                let concrete: Vec<(&PatField, usize)> = fields
                    .iter()
                    .zip(&aligned)
                    .filter_map(|(field, at)| at.map(|index| (field, index)))
                    .collect();
                if let [(field, at)] = concrete.as_slice()
                    && let Some(rem) = element_left(field, &elements[*at], typed)
                {
                    let mut next = elements.clone();
                    next[*at] = rem;
                    return if next.iter().all(Space::is_empty) {
                        Vec::new()
                    } else {
                        vec![Shape::List {
                            elements: next,
                            after: after.clone(),
                        }]
                    };
                }
            }
            vec![shape.clone()]
        }
        (Pat::List { fields, .. }, Shape::ListOf { each, min, max }) => {
            if let [PatField::Rest, found, PatField::Rest] = fields.as_slice() {
                return match element_left(found, each, typed) {
                    Some(left) if left.is_empty() => Vec::new(),
                    Some(left) => vec![Shape::ListOf {
                        each: Box::new(left),
                        min: *min,
                        max: *max,
                    }],
                    None => vec![shape.clone()],
                };
            }
            vec![shape.clone()]
        }
        (_, Shape::Var { name, bound }) => {
            let rem = bound.minus_early_typed(&TypedPat {
                pat: pattern,
                types: typed,
            });
            if rem.is_empty() {
                Vec::new()
            } else {
                vec![Shape::Var {
                    name: name.clone(),
                    bound: Box::new(rem),
                }]
            }
        }
        _ => minus_shape(shape, pattern, typed),
    }
}

/// What a pattern's place leaves of the outcomes of an element, when that is
/// known.
fn element_left(field: &PatField, element: &Space, typed: &BTreeMap<String, Ty>) -> Option<Space> {
    match field {
        PatField::Pattern(pattern) => Some(element.minus_typed(&TypedPat {
            pat: pattern,
            types: typed,
        })),
        PatField::Literal(val) => Some(element.minus_typed(&TypedPat {
            pat: &Pat::Literal {
                value: val.clone(),
                bind: None,
            },
            types: typed,
        })),
        PatField::Bind {
            name,
            reading: Some(reading),
        } => Some(element.minus_typed(&TypedPat {
            pat: &Pat::Bind {
                name: name.clone(),
                reading: Some(reading.clone()),
            },
            types: typed,
        })),
        PatField::Any | PatField::Bind { reading: None, .. } => Some(Space::default()),
        PatField::Rest => None,
    }
}

fn covers_element(field: &PatField, ty: &FieldTy, typed: &BTreeMap<String, Ty>) -> bool {
    match (field, ty) {
        (PatField::Pattern(pattern), FieldTy::Ty(Ty::Out(space))) => space
            .minus_typed(&TypedPat {
                pat: pattern,
                types: typed,
            })
            .is_empty(),
        (PatField::Literal(val), FieldTy::Ty(Ty::Out(space))) => space
            .minus_typed(&TypedPat {
                pat: &Pat::Literal {
                    value: val.clone(),
                    bind: None,
                },
                types: typed,
            })
            .is_empty(),
        (
            PatField::Bind {
                name,
                reading: Some(reading),
            },
            FieldTy::Ty(Ty::Out(space)),
        ) => space
            .minus_typed(&TypedPat {
                pat: &Pat::Bind {
                    name: name.clone(),
                    reading: Some(reading.clone()),
                },
                types: typed,
            })
            .is_empty(),
        (PatField::Any | PatField::Rest | PatField::Bind { reading: None, .. }, _) => true,
        _ => false,
    }
}

fn element_field_left(
    field: &PatField,
    ty: &FieldTy,
    typed: &BTreeMap<String, Ty>,
) -> Option<Vec<FieldTy>> {
    if covers_element(field, ty, typed) {
        return Some(Vec::new());
    }
    match (field, ty) {
        (PatField::Pattern(pattern), FieldTy::Ty(Ty::Out(space))) => {
            Some(vec![FieldTy::Ty(Ty::Out(space.minus_typed(&TypedPat {
                pat: pattern,
                types: typed,
            })))])
        }
        (PatField::Literal(val), FieldTy::Ty(Ty::Out(space))) => {
            Some(vec![FieldTy::Ty(Ty::Out(space.minus_typed(&TypedPat {
                pat: &Pat::Literal {
                    value: val.clone(),
                    bind: None,
                },
                types: typed,
            })))])
        }
        (
            PatField::Bind {
                name,
                reading: Some(reading),
            },
            FieldTy::Ty(Ty::Out(space)),
        ) => Some(vec![FieldTy::Ty(Ty::Out(space.minus_typed(&TypedPat {
            pat: &Pat::Bind {
                name: name.clone(),
                reading: Some(reading.clone()),
            },
            types: typed,
        })))]),
        _ => None,
    }
}

/// The rows that a pattern of several places leaves of values of several
/// types: one for each place that it does not take whole, where that place
/// holds what it leaves, and the places before it what it takes.
fn decompose(
    fields: &[PatField],
    aligned: &[Option<usize>],
    types: &[FieldTy],
    covers: impl Fn(&PatField, &FieldTy) -> bool,
    left: impl Fn(&PatField, &FieldTy) -> Option<Vec<FieldTy>>,
) -> Vec<Vec<FieldTy>> {
    let mut by_place: Vec<Option<&PatField>> = vec![None; types.len()];
    for (field, at) in fields.iter().zip(aligned) {
        if let Some(at) = at {
            by_place[*at] = Some(field);
        }
    }
    let mut rows = Vec::new();
    for place in 0..types.len() {
        let Some(field) = by_place[place] else {
            continue;
        };
        if covers(field, &types[place]) {
            continue;
        }
        let Some(lefts) = left(field, &types[place]) else {
            // What it leaves is not known: the values stay whole.
            return vec![types.to_vec()];
        };
        for remaining in lefts {
            if matches!(&remaining, FieldTy::Ty(Ty::Out(space)) if space.is_empty()) {
                continue;
            }
            let mut row = types.to_vec();
            row[place] = remaining;
            rows.push(row);
        }
    }
    rows
}

impl fmt::Display for Ty {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Ty::Text => write!(formatter, "Text"),
            Ty::Number => write!(formatter, "Number"),
            Ty::List(each) => write!(formatter, "[{each}]"),
            Ty::Record(name) => write!(formatter, "{name}"),
            Ty::Out(space) => write!(formatter, "{space}"),
            Ty::Any => write!(formatter, "..."),
        }
    }
}

impl fmt::Display for Space {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        let each: Vec<String> = self.0.iter().map(Shape::to_string).collect();
        write!(formatter, "{}", each.join(" | "))
    }
}

impl fmt::Display for Shape {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Shape::Outcome { head, fields } => {
                write!(formatter, "{}", head_name(head))?;
                match fields {
                    Fields::Any => write!(formatter, "(...)"),
                    Fields::Exact(types) if types.is_empty() => Ok(()),
                    Fields::Exact(types) => {
                        let each: Vec<String> = types.iter().map(FieldTy::to_string).collect();
                        write!(formatter, "({})", each.join(", "))
                    }
                }
            }
            Shape::List { elements, .. } => {
                let each: Vec<String> = elements.iter().map(Space::to_string).collect();
                write!(formatter, "[{}]", each.join(", "))
            }
            Shape::ListOf {
                each, max: Some(0), ..
            } => {
                let _ = each;
                write!(formatter, "[]")
            }
            Shape::ListOf { each, .. } if each.is_empty() => write!(formatter, "[]"),
            Shape::ListOf {
                each,
                min,
                max: Some(max),
            } if min == max => {
                let repeated = vec![each.to_string(); *min];
                write!(formatter, "[{}]", repeated.join(", "))
            }
            Shape::ListOf { each, min, .. } if *min >= 2 => {
                let repeated = vec![each.to_string(); *min];
                write!(formatter, "[{}, ...]", repeated.join(", "))
            }
            Shape::ListOf { each, .. } => write!(formatter, "[{each}, ...]"),
            Shape::Value { ty, .. } => write!(formatter, "{ty}"),
            Shape::Var { name, .. } => write!(formatter, "{name}"),
            Shape::Anything => write!(formatter, "*"),
        }
    }
}

impl fmt::Display for FieldTy {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        match self {
            FieldTy::Ty(ty) => write!(formatter, "{ty}"),
            FieldTy::Literal(Val::Text(text)) if is_word(text) => write!(formatter, "{text}"),
            FieldTy::Literal(value) => write!(formatter, "{value}"),
        }
    }
}

/// Whether text is a lowercase word, written without quotes.
pub(crate) fn is_word(text: &str) -> bool {
    let mut characters = text.chars();
    characters
        .next()
        .is_some_and(|first| first.is_ascii_lowercase())
        && characters.all(|one| one.is_ascii_lowercase() || one.is_ascii_digit() || one == '-')
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Brute-force full-prefix reference implementation of `dag_list_checked`.
    fn reference_dag_list_checked(
        raw: Vec<Space>,
        after: Vec<Option<BranchDep>>,
    ) -> (Shape, Vec<Space>, Vec<bool>) {
        if after.iter().all(Option::is_none) {
            let can_run = vec![true; raw.len()];
            let effective = raw.clone();
            return (
                Shape::List {
                    elements: raw,
                    after: Vec::new(),
                },
                effective,
                can_run,
            );
        }
        let mut effective: Vec<Space> = Vec::with_capacity(raw.len());
        let mut can_runs: Vec<bool> = Vec::with_capacity(raw.len());
        for (index, mut space) in raw.into_iter().enumerate() {
            let (can_run, can_block) = match &after[index] {
                None => (true, false),
                Some(dep) => {
                    let local_run = dep_can_run(dep, effective.as_slice());
                    let local_block = dep_can_block(dep, effective.as_slice());
                    let can_run = local_run && {
                        let mut trial = effective.clone();
                        trial.push(Space::ok());
                        prune_dag_row(trial, &after[..=index]).is_some()
                    };
                    let can_block = local_block && {
                        let mut trial = effective.clone();
                        trial.push(Space::blocked());
                        prune_dag_row(trial, &after[..=index]).is_some()
                    };
                    (can_run, can_block)
                }
            };
            if !can_run {
                space = Space::blocked();
            } else if can_block {
                space.add(Space::outcome(Head::Blocked, Vec::new()));
            }
            effective.push(space);
            can_runs.push(can_run);
        }
        (
            Shape::List {
                elements: effective.clone(),
                after,
            },
            effective,
            can_runs,
        )
    }

    fn ok_fail() -> Space {
        Space::of(vec![
            Space::outcome(Head::Ok, Vec::new()),
            Space::outcome(Head::Fail, Vec::new()),
        ])
    }

    fn pat(head: Head) -> Pat {
        Pat::Outcome {
            head,
            fields: None,
            bind: None,
        }
    }

    fn on(branch: usize, heads: &[Head]) -> BranchDep {
        BranchDep::On {
            branch,
            when: heads.iter().cloned().map(pat).collect(),
        }
    }

    #[test]
    fn dag_state_matches_full_prefix_reference_across_diamonds_and_word_boundaries() {
        // 1. Contradictory diamond, tautological diamond, nested All/Any,
        //    repeated-predecessor deps, and disjoint subtrees.
        let raw = vec![
            ok_fail(),   // 0: x
            Space::ok(), // 1: a < x(@ok)
            Space::ok(), // 2: b < x(@fail)
            Space::ok(), // 3: contra < (a, b) -> can_run = false
            Space::ok(), // 4: taut < (a | b) -> can_run = true, can_block = false
            Space::ok(), // 5: same_contra < (x(@ok), x(@fail)) -> can_run = false
            Space::ok(), // 6: same_taut < (x(@ok) | x(@fail)) -> can_block = false
            ok_fail(),   // 7: y (disjoint)
            Space::ok(), // 8: nested_taut < (taut | y(@ok)) -> can_block = false
            Space::ok(), // 9: nested_all < (taut, y(@ok)) -> can_block = true via y
            ok_fail(),   // 10: z (disjoint)
            Space::ok(), // 11: disjoint_all < (y(@ok), z(@ok))
            Space::ok(), // 12: chain_after_taut < taut(@ok)
        ];
        let after = vec![
            None,
            Some(on(0, &[Head::Ok])),
            Some(on(0, &[Head::Fail])),
            Some(BranchDep::All(vec![on(1, &[]), on(2, &[])])),
            Some(BranchDep::Any(vec![on(1, &[]), on(2, &[])])),
            Some(BranchDep::All(vec![
                on(0, &[Head::Ok]),
                on(0, &[Head::Fail]),
            ])),
            Some(BranchDep::Any(vec![
                on(0, &[Head::Ok]),
                on(0, &[Head::Fail]),
            ])),
            None,
            Some(BranchDep::Any(vec![on(4, &[]), on(7, &[Head::Ok])])),
            Some(BranchDep::All(vec![on(4, &[]), on(7, &[Head::Ok])])),
            None,
            Some(BranchDep::All(vec![
                on(7, &[Head::Ok]),
                on(10, &[Head::Ok]),
            ])),
            Some(on(4, &[Head::Ok])),
        ];
        assert_eq!(
            Space::dag_list_checked(raw.clone(), after.clone()),
            reference_dag_list_checked(raw, after),
        );

        // 2. Multi-word ancestor bitsets spanning indices 0..135 (words 0, 1, 2)
        //    with contradictory & tautological diamonds crossing 64-bit boundaries.
        let mut big_raw = Vec::with_capacity(135);
        let mut big_after = Vec::with_capacity(135);
        big_raw.push(ok_fail()); // 0: root
        big_after.push(None);
        // Left chain: odd indices 1, 3, ..., 129 gated by root(@ok)
        // Right chain: even indices 2, 4, ..., 130 gated by root(@fail)
        for i in 1..=130usize {
            big_raw.push(Space::ok());
            if i == 1 {
                big_after.push(Some(on(0, &[Head::Ok])));
            } else if i == 2 {
                big_after.push(Some(on(0, &[Head::Fail])));
            } else {
                big_after.push(Some(on(i - 2, &[])));
            }
        }
        // 131: contradictory diamond across word 0/1/2 (129 & 130)
        big_raw.push(Space::ok());
        big_after.push(Some(BranchDep::All(vec![on(129, &[]), on(130, &[])])));
        // 132: tautological diamond across word 0/1/2 (129 | 130)
        big_raw.push(Space::ok());
        big_after.push(Some(BranchDep::Any(vec![on(129, &[]), on(130, &[])])));
        // 133: non-contradictory diamond on the same side (63 & 129)
        big_raw.push(Space::ok());
        big_after.push(Some(BranchDep::All(vec![on(63, &[]), on(129, &[])])));
        // 134: branch after tautology (132)
        big_raw.push(Space::ok());
        big_after.push(Some(on(132, &[])));

        let fast = Space::dag_list_checked(big_raw.clone(), big_after.clone());
        let expected = reference_dag_list_checked(big_raw, big_after);
        assert_eq!(fast, expected);
        assert!(!fast.2[131]); // contradictory diamond cannot run
        assert!(fast.2[132]); // tautological diamond runs
        assert!(!fast.1[132].may(&pat(Head::Blocked))); // and never blocks
        assert!(fast.2[133]);
        assert!(!fast.1[134].may(&pat(Head::Blocked)));
    }
}
