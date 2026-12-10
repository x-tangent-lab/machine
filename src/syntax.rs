//! The syntax tree of a machine file: what a file says, as the parser reads
//! it, or as a program builds it in code. Nothing here is checked: names
//! are not resolved, and types are not known yet.

use std::time::Duration;

use serde_json::Value;

/// Where something is written: the line of its file, from 1. Two places are
/// always equal, so that two trees compare by what they say.
#[derive(Debug, Clone, Copy, Default, Eq)]
pub struct Place {
    pub line: usize,
}

impl PartialEq for Place {
    fn eq(&self, _: &Place) -> bool {
        true
    }
}

/// What a file says: what it imports, then its definitions.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Module {
    pub uses: Vec<Use>,
    pub definitions: Vec<Definition>,
}

/// An import: `use lib.checks`, `use lib.checks as c`, or
/// `use lib.checks: build, todo as later`.
#[derive(Debug, Clone, PartialEq)]
pub struct Use {
    pub path: ModulePath,
    /// The name the module takes in the file, when it is imported whole.
    pub alias: Option<String>,
    /// The definitions it takes from the module; none takes the module whole.
    pub names: Vec<Imported>,
    pub place: Place,
}

/// The path of a module: from a root, as `lib.checks`, or from the folder of
/// the importing file, as `.checks` or `..shared.checks`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ModulePath {
    /// How many dots it starts with: 0 from a root, 1 next to the importing
    /// file, 2 one folder up, and so on.
    pub dots: usize,
    pub parts: Vec<String>,
}

/// A definition that an import takes, with the name it takes in the file.
#[derive(Debug, Clone, PartialEq)]
pub struct Imported {
    pub name: String,
    pub alias: Option<String>,
    pub place: Place,
}

/// A definition of a file: a type, or a machine.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Definition {
    Type(TypeDefinition),
    Machine(MachineDefinition),
}

/// `type Pr = (number: Number, url: Text)`, or `type Review = @ok | …`.
#[derive(Debug, Clone, PartialEq)]
pub struct TypeDefinition {
    pub name: String,
    pub body: TypeBody,
    pub place: Place,
}

/// What a type is: a record of named fields, or outcomes.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum TypeBody {
    Record(Vec<Field>),
    Outcomes(TypeExpression),
}

/// A field of a record, with its type.
#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    pub name: String,
    pub ty: TypeExpression,
}

/// An outcome type parameter of a machine header: `Out`, `Ok: @ok(...)`.
#[derive(Debug, Clone, PartialEq)]
pub struct TypeParameter {
    pub name: String,
    /// Upper bound on outcomes; `None` means any outcome (`*`).
    pub bound: Option<TypeExpression>,
    pub place: Place,
}

/// A machine: its header, then one step, or states.
#[derive(Debug, Clone, PartialEq)]
pub struct MachineDefinition {
    pub name: String,
    pub type_parameters: Vec<TypeParameter>,
    pub parameters: Vec<Parameter>,
    /// The outcomes after `->`, which a one-step machine may leave out.
    pub ends: Option<TypeExpression>,
    pub body: Body,
    pub place: Place,
}

/// The body of a machine.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Body {
    /// `= step`: a machine of one step.
    Step(Step),
    States(States),
}

/// The body of a machine with states: its shared arms, its states, the first
/// of which is where a run starts, and the machines written inside it.
#[derive(Debug, Clone, PartialEq)]
pub struct States {
    pub shared: Vec<Arm>,
    pub states: Vec<StateDefinition>,
    pub inner: Vec<MachineDefinition>,
}

/// A parameter of a machine, or of a state.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Parameter {
    /// `PR`, `PR: Pr`, `METHOD = squash`: a value, text unless typed.
    Value {
        name: String,
        ty: Option<TypeExpression>,
        default: Option<Term>,
        place: Place,
    },
    /// `bots: (Pr) -> Review`, `checks: @ok | @fail = (build & test)`: a
    /// machine, with the types of the values it is given, and its outcomes.
    Machine {
        name: String,
        takes: Vec<TypeExpression>,
        ends: TypeExpression,
        default: Option<Term>,
        place: Place,
    },
}

/// A state: its name, its parameters, its cap, its time limit, its step and its arms.
#[derive(Debug, Clone, PartialEq)]
pub struct StateDefinition {
    pub name: String,
    pub parameters: Vec<Parameter>,
    pub cap: Option<Cap>,
    pub limit: Option<Limit>,
    pub step: Step,
    pub arms: Vec<Arm>,
    pub place: Place,
}

/// How many times one run of a machine may enter a state: a number, or a
/// parameter of the machine.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Cap {
    Number(u64),
    Value(String),
}

/// How long a work step or wait may run at most: a duration literal, or a
/// parameter of the machine.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Limit {
    Duration(Duration),
    Value(String),
}

/// What a state does, or a machine of one step.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Step {
    /// `$ …`: a command line, which the shell runs, as it is written.
    Command(String),
    /// `["gh", "pr", …]`: an argument list, run with no shell.
    Arguments(Vec<String>),
    /// A JSON object, for the program that runs the machine.
    Data(Value),
    /// `? "…" 1d`: a wait for an answer from outside.
    Wait { about: Value, limit: Option<Limit> },
    /// A call, a list of machines, or `()`.
    Run(Term),
    /// `match EXPR`: synchronously matches a value or bound outcome against
    /// the state's arms.
    Match(Term),
}

/// A type, of values or of outcomes, as it is written. What a name stands
/// for, a record or outcomes, is known once names are resolved.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum TypeExpression {
    Text,
    Number,
    /// `Pr`, `Review`: a type that a file defines or imports.
    Named(String),
    /// `[Text]`, `[@ok | @fail]`: a list of any length, with one type; or
    /// `[A, B]`, a list of exactly these.
    List(Vec<TypeExpression>),
    /// `@ok | @fail(stuck)`: any of these outcomes.
    Union(Vec<TypeExpression>),
    /// `@ok(Pr, Text)`, `@fail(stuck)`, `handed-over`, `@fail(...)`: an
    /// outcome, with the values it carries. `None` is no parentheses.
    Outcome {
        head: Head,
        fields: Option<Vec<TypeField>>,
    },
}

/// A value an outcome carries, in a type: of a type, a literal, or `...`.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum TypeField {
    Type(TypeExpression),
    Literal(Literal),
    Rest,
}

/// The head of an outcome: a kind, or a name of a machine's own, which is
/// neither a success nor a failure.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Head {
    Ok,
    Fail,
    Exhausted,
    Timeout,
    Blocked,
    Named(String),
}

/// A literal: a lowercase word, a whole number, or quoted text.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Literal {
    Word(String),
    Number(i64),
    Text(String),
}

/// An expression whose meaning depends on where it goes: a machine, a list
/// of machines, a value, or items. A parameter says which.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Term {
    /// `()`: nothing, which succeeds.
    Unit,
    /// `a & b`: side by side.
    Side(Vec<Term>),
    /// `(a, b)`: one after the other.
    Sequence(Vec<Term>),
    /// `build`, `rust.quick`, `bot(PR, BOT = claude)`: a call, or a word.
    Name {
        module: Option<String>,
        name: String,
        arguments: Option<Vec<Argument>>,
        place: Place,
    },
    /// `unit: "--lib"`: an item with text of its own.
    Item {
        name: String,
        text: String,
    },
    /// `first: all(a & b)`: a machine expression with an explicit label.
    Labeled {
        label: String,
        term: Box<Term>,
        place: Place,
    },
    /// `tests < build`, `summary < (probe(@ok | skipped), other)`,
    /// `notify < (api(@fail) | web(@fail))`: a parallel branch gated on
    /// earlier branches in the same parallel list.
    After {
        term: Box<Term>,
        after: Dep,
        place: Place,
    },
    /// `deploy(T) for T in TARGETS`: runs `body` once per element of `list`
    /// side by side, binding each element to `item`, ending with `[Out]`.
    ForEach {
        body: Box<Term>,
        item: String,
        list: Box<Term>,
        place: Place,
    },
    /// `deploy(R) each R in REGIONS` (sequential dynamic iteration ending with
    /// `[Out]`) or `apply(F, CUR) each F in FILES with CUR = BASE` (stateful
    /// sequential fold ending with `@ok(T) | Rest`).
    Each {
        body: Box<Term>,
        item: String,
        list: Box<Term>,
        with: Option<(String, Box<Term>)>,
        place: Place,
    },
    /// `PR`, `PR.number`: a value, or one of its fields.
    Value {
        name: String,
        field: Option<String>,
        place: Place,
    },
    /// Quoted text, with `{{NAME}}` in it still to be filled in.
    Text(String),
    Number(i64),
    /// `Pr(NUMBER, URL)`: a record made from its fields.
    Record {
        ty: String,
        arguments: Vec<Argument>,
        place: Place,
    },
}

/// A DAG dependency expression on a parallel branch: a predecessor with
/// optional outcome patterns (`probe`, `probe(@ok | skipped)`), a conjunction
/// (`(a, b)`), or a disjunction (`(a | b)`).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Dep {
    /// `probe` (empty `when` defaults to `@ok`) or `probe(P1 | P2)`.
    Branch {
        name: String,
        when: Vec<Pattern>,
        place: Place,
    },
    /// `(d1, d2, …)`: every sub-dependency must be satisfied.
    All(Vec<Dep>),
    /// `(d1 | d2 | …)`: any sub-dependency satisfied starts the branch.
    Any(Vec<Dep>),
}

/// An argument of a call.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Argument {
    /// By position.
    Given(Term),
    /// `BOT = claude`, `checks = all-checks`: by name.
    Named { name: String, given: Term },
    /// `implement(TITLE) = implement(TICKET, TITLE)`: a machine written in
    /// place, for a parameter, with its own parameters.
    Written {
        name: String,
        parameters: Vec<String>,
        body: Term,
    },
    /// `@fail(unformatted) -> @fail(changes)`: a new name for outcomes.
    Rename(Rename),
}

/// A new name for the outcomes that its patterns take.
#[derive(Debug, Clone, PartialEq)]
pub struct Rename {
    pub patterns: Vec<Pattern>,
    pub to: Ending,
}

/// An arm: whether it short-circuits a parallel state (`!`), the patterns it
/// takes, and where it leads.
#[derive(Debug, Clone, PartialEq)]
pub struct Arm {
    pub early: bool,
    pub patterns: Vec<Pattern>,
    pub target: Target,
    pub place: Place,
}

/// A pattern, which an outcome matches or not, and which can take values.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Pattern {
    /// `@ok`, `@fail(3, NOTES, *)`, `handed-over`: an outcome by its head,
    /// and its values when it has parentheses.
    Outcome {
        head: Head,
        fields: Option<Vec<PatternField>>,
        bind: Option<String>,
    },
    /// `@`: any success or failure.
    Kind { bind: Option<String> },
    /// `*`: anything.
    Anything { bind: Option<String> },
    /// `[@ok, *]`, `[..., @fail as F, ...]`: a list of outcomes or values.
    List {
        fields: Vec<PatternField>,
        bind: Option<String>,
    },
    /// `"prod"`, `0`, `-1`: a literal text or number value.
    Literal {
        value: Literal,
        bind: Option<String>,
    },
    /// `PR: Pr`, `N: Number`, `X`: binds a value, optionally reading/checking
    /// it as a type.
    Bind {
        name: String,
        ty: Option<TypeExpression>,
    },
}

/// One place of a pattern.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum PatternField {
    Literal(Literal),
    /// `NOTES`, `PR: Pr`: takes the value, when it reads as the type.
    Bind {
        name: String,
        ty: Option<TypeExpression>,
    },
    /// `*`: any one value.
    Any,
    /// `...`: any number of values.
    Rest,
    /// A pattern, in a list or in an outcome's values.
    Pattern(Pattern),
}

/// Where an arm leads.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Target {
    /// A state of the same machine, given its parameters.
    State {
        name: String,
        arguments: Vec<Argument>,
    },
    /// `^`, `^^`: the end of the machine, and of as many machines around it
    /// as there are marks after the first, with an outcome, or with the one
    /// the arm took when there is none.
    End {
        levels: usize,
        ending: Option<Ending>,
    },
}

/// The outcome a machine ends with: an outcome made of values, or a value
/// that a pattern took whole.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Ending {
    Outcome { head: Head, values: Vec<Term> },
    Value(String),
}
