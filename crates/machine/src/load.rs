//! Loading: the entry file, every module it imports, found under the roots,
//! and the standard library, each read once; and the names that each file
//! sees, with what is wrong in them.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
#[cfg(feature = "run")]
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::parse::{self, Error as ParseError};
use crate::syntax::{
    Argument, Body, Definition, Dep, Ending, MachineDefinition, Module, ModulePath, Parameter,
    Pattern, PatternField, Step, Target, Term, TypeBody, TypeExpression, TypeField,
};

/// The standard library, which ships with the command.
const STD: &str = include_str!("std.machine");

/// One problem found while loading, flattening, or checking a machine.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Diagnostic {
    /// Source file path when known (loading and flattening).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// 1-indexed source line number when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    /// Flat machine state name when known (`Flat::check`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    /// Human-readable description of the problem.
    pub message: String,
}

impl Diagnostic {
    pub(crate) fn at(file: impl Into<String>, line: usize, message: impl Into<String>) -> Self {
        Diagnostic {
            file: Some(file.into()),
            line: Some(line),
            state: None,
            message: message.into(),
        }
    }

    pub(crate) fn in_file(file: impl Into<String>, message: impl Into<String>) -> Self {
        Diagnostic {
            file: Some(file.into()),
            line: None,
            state: None,
            message: message.into(),
        }
    }

    pub(crate) fn at_state(state: impl Into<String>, message: impl Into<String>) -> Self {
        Diagnostic {
            file: None,
            line: None,
            state: Some(state.into()),
            message: message.into(),
        }
    }

    pub(crate) fn plain(message: impl Into<String>) -> Self {
        Diagnostic {
            file: None,
            line: None,
            state: None,
            message: message.into(),
        }
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        match (&self.file, self.line) {
            (Some(file), Some(line)) => write!(formatter, "{file}:{line}: {}", self.message),
            (Some(file), None) => write!(formatter, "{file}: {}", self.message),
            (None, _) => write!(formatter, "{}", self.message),
        }
    }
}

/// What is wrong, each as a structured [`Diagnostic`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Refusals(pub Vec<Diagnostic>);

impl Refusals {
    /// The structured diagnostics in this refusal set.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.0
    }
}

impl fmt::Display for Refusals {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        let lines: Vec<String> = self.0.iter().map(Diagnostic::to_string).collect();
        write!(formatter, "{}", lines.join("\n"))
    }
}

impl IntoIterator for Refusals {
    type Item = Diagnostic;
    type IntoIter = std::vec::IntoIter<Diagnostic>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl<'a> IntoIterator for &'a Refusals {
    type Item = &'a Diagnostic;
    type IntoIter = std::slice::Iter<'a, Diagnostic>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl std::error::Error for Refusals {}

/// A program: its modules, the names that each sees, and its entry.
#[derive(Debug, Clone)]
pub struct Program {
    pub(crate) modules: Vec<Loaded>,
    pub(crate) entry: usize,
}

/// A module, as it is loaded.
#[derive(Debug, Clone)]
pub(crate) struct Loaded {
    /// How messages name its file.
    pub(crate) file: String,
    pub(crate) syntax: Module,
    pub(crate) names: BTreeMap<String, Name>,
}

/// What a name of a file stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Name {
    /// A definition: of this module, at this index of its definitions.
    Definition(usize, usize),
    /// A module, imported whole.
    Module(usize),
}

/// Where modules are read from: files under roots, or modules that a
/// program built, under the paths their files would have.
enum Source<'a> {
    #[cfg(feature = "run")]
    Disk,
    Memory(&'a BTreeMap<PathBuf, Module>),
}

impl Source<'_> {
    fn is_module(&self, path: &Path) -> bool {
        match self {
            #[cfg(feature = "run")]
            Source::Disk => path.is_file(),
            Source::Memory(modules) => modules.contains_key(path),
        }
    }

    fn is_folder(&self, path: &Path) -> bool {
        match self {
            #[cfg(feature = "run")]
            Source::Disk => path.is_dir(),
            Source::Memory(modules) => modules
                .keys()
                .any(|file| file.starts_with(path) && file != path),
        }
    }

    fn read(&self, path: &Path) -> Result<Module, Diagnostic> {
        match self {
            #[cfg(feature = "run")]
            Source::Disk => {
                let text = fs::read_to_string(path).map_err(|error| {
                    Diagnostic::in_file(path.display().to_string(), error.to_string())
                })?;
                parse::parse(&text)
                    .map_err(|wrong| Diagnostic::at(shown(path), wrong.line, wrong.message))
            }
            Source::Memory(modules) => Ok(modules[path].clone()),
        }
    }
}

/// A path as messages show it: from the folder the command works in, when
/// it is under it.
fn shown(path: &Path) -> String {
    #[cfg(feature = "run")]
    let here = std::env::current_dir().ok();
    #[cfg(not(feature = "run"))]
    let here: Option<PathBuf> = None;
    let path = here
        .as_deref()
        .and_then(|here| path.strip_prefix(here).ok())
        .unwrap_or(path);
    let path = path.strip_prefix(".").unwrap_or(path);
    path.display().to_string()
}

fn said(file: &str, wrong: &ParseError) -> String {
    format!("{file}:{}: {}", wrong.line, wrong.message)
}

/// The places a module is looked for under, in their order.
struct Roots(Vec<PathBuf>);

impl Program {
    /// Loads the program of an entry file: the file, and the modules it
    /// imports, from its folder, then from each root in its order.
    #[cfg(feature = "run")]
    pub fn load(entry: &Path, roots: &[PathBuf]) -> Result<Program, Refusals> {
        let folder = entry.parent().map(Path::to_owned).unwrap_or_default();
        let mut all = vec![folder];
        all.extend(roots.iter().cloned());
        Loading::new(Source::Disk, Roots(all)).program(entry)
    }

    /// Loads a program that is built in code: its entry, and the modules it
    /// may import, under the paths their files would have from the folder
    /// of the entry, as `lib/task.machine`.
    pub fn of(entry: Module, modules: &BTreeMap<PathBuf, Module>) -> Result<Program, Refusals> {
        let mut all = modules.clone();
        let entry_path = PathBuf::from("entry.machine");
        all.insert(entry_path.clone(), entry);
        let mut loading = Loading::new(Source::Memory(&all), Roots(vec![PathBuf::new()]));
        loading.program(&entry_path)
    }
}

/// A loading under way.
struct Loading<'a> {
    source: Source<'a>,
    roots: Roots,
    modules: Vec<Loaded>,
    /// The modules loaded already, by their path.
    loaded: BTreeMap<PathBuf, usize>,
    wrong: Vec<Diagnostic>,
}

impl<'a> Loading<'a> {
    fn new(source: Source<'a>, roots: Roots) -> Loading<'a> {
        Loading {
            source,
            roots,
            modules: Vec::new(),
            loaded: BTreeMap::new(),
            wrong: Vec::new(),
        }
    }

    fn program(&mut self, entry: &Path) -> Result<Program, Refusals> {
        let entry = match self.module(entry) {
            Ok(entry) => entry,
            Err(wrong) => return Err(Refusals(vec![wrong])),
        };
        if self.wrong.is_empty() {
            for module in 0..self.modules.len() {
                unused(&self.modules[module], &mut self.wrong);
            }
        }
        if self.wrong.is_empty() {
            Ok(Program {
                modules: std::mem::take(&mut self.modules),
                entry,
            })
        } else {
            Err(Refusals(std::mem::take(&mut self.wrong)))
        }
    }

    /// Loads the module of a file, once, and the modules it imports.
    fn module(&mut self, path: &Path) -> Result<usize, Diagnostic> {
        let key = match &self.source {
            #[cfg(feature = "run")]
            Source::Disk => fs::canonicalize(path).unwrap_or_else(|_| path.to_owned()),
            Source::Memory(_) => path.to_owned(),
        };
        if let Some(index) = self.loaded.get(&key) {
            return Ok(*index);
        }
        let syntax = self.source.read(path)?;
        self.add(key, shown(path), syntax, Some(path))
    }

    /// Adds a module, and the modules it imports.
    fn add(
        &mut self,
        key: PathBuf,
        file: String,
        syntax: Module,
        path: Option<&Path>,
    ) -> Result<usize, Diagnostic> {
        let index = self.modules.len();
        self.loaded.insert(key, index);
        self.modules.push(Loaded {
            file: file.clone(),
            syntax,
            names: BTreeMap::new(),
        });
        let mut names = BTreeMap::new();
        let syntax = self.modules[index].syntax.clone();
        // Its own definitions.
        for (at, definition) in syntax.definitions.iter().enumerate() {
            let (name, place) = match definition {
                Definition::Type(ty) => (&ty.name, ty.place),
                Definition::Machine(machine) => (&machine.name, machine.place),
            };
            if names
                .insert(name.clone(), Name::Definition(index, at))
                .is_some()
            {
                self.wrong.push(Diagnostic::at(
                    &file,
                    place.line,
                    format!("two definitions are named `{name}`"),
                ));
            }
        }
        // What it imports.
        for import in &syntax.uses {
            let line = import.place.line;
            let found = match self.find(&import.path, path) {
                Ok(found) => found,
                Err(wrong) => {
                    self.wrong.push(Diagnostic::at(&file, line, wrong));
                    continue;
                }
            };
            if import.names.is_empty() {
                let alias = import.alias.clone().unwrap_or_else(|| {
                    import
                        .path
                        .parts
                        .last()
                        .cloned()
                        .expect("a module has a name")
                });
                match names.get(&alias) {
                    Some(Name::Definition(..)) => {
                        self.wrong.push(Diagnostic::at(
                            &file,
                            line,
                            format!("`{alias}` names a module and a definition"),
                        ));
                        continue;
                    }
                    Some(Name::Module(first)) => {
                        let message = if *first == found {
                            format!("`{alias}` is imported twice")
                        } else {
                            let first = self.module_name(*first);
                            let second = self.module_name(found);
                            format!("{alias} names two things: {first} and {second}")
                        };
                        self.wrong.push(Diagnostic::at(&file, line, message));
                        continue;
                    }
                    None => {}
                }
                names.insert(alias, Name::Module(found));
                continue;
            }
            for imported in &import.names {
                let theirs = &self.modules[found];
                let defined =
                    theirs
                        .syntax
                        .definitions
                        .iter()
                        .position(|definition| match definition {
                            Definition::Type(ty) => ty.name == imported.name,
                            Definition::Machine(machine) => machine.name == imported.name,
                        });
                let Some(at) = defined else {
                    let inside =
                        theirs
                            .syntax
                            .definitions
                            .iter()
                            .find_map(|definition| match definition {
                                Definition::Machine(machine) => match &machine.body {
                                    Body::States(states)
                                        if states
                                            .inner
                                            .iter()
                                            .any(|inner| inner.name == imported.name) =>
                                    {
                                        Some(machine.name.clone())
                                    }
                                    _ => None,
                                },
                                Definition::Type(_) => None,
                            });
                    let message = match inside {
                        Some(outer) => format!(
                            "{} lives inside {outer}: only {outer}'s states call it",
                            imported.name
                        ),
                        None => format!("{} has no `{}`", theirs.file, imported.name),
                    };
                    self.wrong
                        .push(Diagnostic::at(&file, imported.place.line, message));
                    continue;
                };
                let alias = imported
                    .alias
                    .clone()
                    .unwrap_or_else(|| imported.name.clone());
                if let Some(other) = names.get(&alias) {
                    let first = match other {
                        Name::Definition(module, at) => {
                            let module_name = self.module_name(*module);
                            let name =
                                definition_name(&self.modules[*module].syntax.definitions[*at]);
                            format!("{module_name}.{name}")
                        }
                        Name::Module(module) => self.module_name(*module),
                    };
                    let second = format!("{}.{}", self.module_name(found), imported.name);
                    self.wrong.push(Diagnostic::at(
                        &file,
                        imported.place.line,
                        format!("{alias} names two things: {first} and {second}"),
                    ));
                    continue;
                }
                names.insert(alias, Name::Definition(found, at));
            }
        }
        self.modules[index].names = names;
        Ok(index)
    }

    /// The name of a module, as its import gives it: its file without the
    /// folder or `.machine`.
    fn module_name(&self, module: usize) -> String {
        let file = &self.modules[module].file;
        let base = Path::new(file)
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned());
        base.unwrap_or_else(|| file.clone())
    }

    /// Finds the module of a path, from a root or from the folder of the
    /// importing file, and loads it.
    fn find(&mut self, path: &ModulePath, importing: Option<&Path>) -> Result<usize, String> {
        let dotted = format!("{}{}", ".".repeat(path.dots), path.parts.join("."));
        if path.dots == 0 && path.parts == ["std"] {
            for root in &self.roots.0 {
                if self.source.is_module(&root.join("std.machine")) {
                    return Err(format!(
                        "std is the standard library: {} cannot hold std.machine",
                        shown_folder(root)
                    ));
                }
            }
            let key = PathBuf::from("$std");
            if let Some(index) = self.loaded.get(&key) {
                return Ok(*index);
            }
            let syntax = parse::parse(STD).map_err(|wrong| said("std.machine", &wrong))?;
            return self
                .add(key, "std.machine".into(), syntax, None)
                .map_err(|diag| diag.to_string());
        }
        let relative: PathBuf = path.parts.iter().collect();
        let bases: Vec<PathBuf> = if path.dots == 0 {
            self.roots.0.clone()
        } else {
            let mut folder = importing
                .and_then(Path::parent)
                .map(Path::to_owned)
                .unwrap_or_default();
            for _ in 1..path.dots {
                folder.push("..");
            }
            vec![folder]
        };
        let mut found = Vec::new();
        for base in &bases {
            let file = base.join(&relative).with_extension("machine");
            if self.source.is_module(&file) {
                found.push((base.clone(), file));
            }
        }
        match found.as_slice() {
            [] => {
                let folder = bases
                    .iter()
                    .find(|base| self.source.is_folder(&base.join(&relative)));
                if let Some(base) = folder {
                    let name = shown(&base.join(&relative));
                    return Err(format!(
                        "{dotted} is a folder, not a module: no {name}.machine"
                    ));
                }
                let roots: Vec<String> = bases.iter().map(|base| shown_folder(base)).collect();
                Err(format!(
                    "no module `{dotted}` under the roots: {}",
                    roots.join(", ")
                ))
            }
            [(base, file)] => {
                let mut step = base.clone();
                for part in &path.parts {
                    step.push(part);
                    let module = step.with_extension("machine");
                    if self.source.is_folder(&step) && self.source.is_module(&module) {
                        return Err(format!(
                            "{} and {}/ have the same name",
                            shown(&module),
                            shown(&step)
                        ));
                    }
                }
                let file = file.clone();
                self.module(&file).map_err(|diag| diag.to_string())
            }
            [first, second, ..] => Err(format!(
                "module `{dotted}` is under two roots: {} and {}",
                shown_folder(&first.0),
                shown_folder(&second.0)
            )),
        }
    }
}

/// A folder as messages show it, with its last `/`.
fn shown_folder(folder: &Path) -> String {
    let shown = shown(folder);
    if shown.is_empty() {
        "./".into()
    } else {
        format!("{shown}/")
    }
}

/// The name of a definition.
pub(crate) fn definition_name(definition: &Definition) -> &str {
    match definition {
        Definition::Type(ty) => &ty.name,
        Definition::Machine(machine) => &machine.name,
    }
}

/// Says each import that the file never uses.
fn unused(module: &Loaded, wrong: &mut Vec<Diagnostic>) {
    let mut used = BTreeSet::new();
    for definition in &module.syntax.definitions {
        match definition {
            Definition::Type(ty) => match &ty.body {
                TypeBody::Record(fields) => fields
                    .iter()
                    .for_each(|field| type_names(&field.ty, &mut used)),
                TypeBody::Outcomes(outcomes) => type_names(outcomes, &mut used),
            },
            Definition::Machine(machine) => machine_names(machine, &mut used),
        }
    }
    for import in &module.syntax.uses {
        let line = import.place.line;
        if import.names.is_empty() {
            let alias = import
                .alias
                .clone()
                .unwrap_or_else(|| import.path.parts.last().cloned().unwrap_or_default());
            if !used.contains(&alias) {
                wrong.push(Diagnostic::at(
                    &module.file,
                    line,
                    format!("{alias} is imported and never used"),
                ));
            }
            continue;
        }
        for imported in &import.names {
            let alias = imported.alias.as_ref().unwrap_or(&imported.name);
            if !used.contains(alias) {
                wrong.push(Diagnostic::at(
                    &module.file,
                    imported.place.line,
                    format!("{alias} is imported and never used"),
                ));
            }
        }
    }
}

fn type_names(ty: &TypeExpression, used: &mut BTreeSet<String>) {
    match ty {
        TypeExpression::Named(name) => {
            used.insert(name.clone());
        }
        TypeExpression::List(each) | TypeExpression::Union(each) => {
            each.iter().for_each(|ty| type_names(ty, used));
        }
        TypeExpression::Outcome { fields, .. } => {
            for field in fields.iter().flatten() {
                if let TypeField::Type(ty) = field {
                    type_names(ty, used);
                }
            }
        }
        TypeExpression::Text | TypeExpression::Number => {}
    }
}

fn machine_names(machine: &MachineDefinition, used: &mut BTreeSet<String>) {
    for tp in &machine.type_parameters {
        if let Some(bound) = &tp.bound {
            type_names(bound, used);
        }
    }
    parameter_names(&machine.parameters, used);
    if let Some(ends) = &machine.ends {
        type_names(ends, used);
    }
    match &machine.body {
        Body::Step(step) => step_names(step, used),
        Body::States(states) => {
            states
                .shared
                .iter()
                .for_each(|arm| arm_names(&arm.patterns, &arm.target, used));
            for state in &states.states {
                parameter_names(&state.parameters, used);
                step_names(&state.step, used);
                state
                    .arms
                    .iter()
                    .for_each(|arm| arm_names(&arm.patterns, &arm.target, used));
            }
            states
                .inner
                .iter()
                .for_each(|inner| machine_names(inner, used));
        }
    }
}

fn parameter_names(parameters: &[Parameter], used: &mut BTreeSet<String>) {
    for parameter in parameters {
        match parameter {
            Parameter::Value { ty, default, .. } => {
                if let Some(ty) = ty {
                    type_names(ty, used);
                }
                if let Some(default) = default {
                    term_names(default, used);
                }
            }
            Parameter::Machine {
                takes,
                ends,
                default,
                ..
            } => {
                takes.iter().for_each(|ty| type_names(ty, used));
                type_names(ends, used);
                if let Some(default) = default {
                    term_names(default, used);
                }
            }
        }
    }
}

fn step_names(step: &Step, used: &mut BTreeSet<String>) {
    match step {
        Step::Run(term) | Step::Match(term) => term_names(term, used),
        _ => {}
    }
}

fn term_names(term: &Term, used: &mut BTreeSet<String>) {
    match term {
        Term::Side(each) | Term::Sequence(each) => {
            each.iter().for_each(|term| term_names(term, used))
        }
        Term::Labeled { term, .. } => term_names(term, used),
        Term::After { term, after, .. } => {
            term_names(term, used);
            dep_names(after, used);
        }
        Term::ForEach { body, list, .. } => {
            term_names(body, used);
            term_names(list, used);
        }
        Term::Each {
            body, list, with, ..
        } => {
            term_names(body, used);
            term_names(list, used);
            if let Some((_, init)) = with {
                term_names(init, used);
            }
        }
        Term::Name {
            module,
            name,
            arguments,
            ..
        } => {
            used.insert(module.clone().unwrap_or_else(|| name.clone()));
            for argument in arguments.iter().flatten() {
                argument_names(argument, used);
            }
        }
        Term::Record { ty, arguments, .. } => {
            used.insert(ty.clone());
            arguments
                .iter()
                .for_each(|argument| argument_names(argument, used));
        }
        Term::Unit | Term::Item { .. } | Term::Value { .. } | Term::Text(_) | Term::Number(_) => {}
    }
}

fn dep_names(dep: &Dep, used: &mut BTreeSet<String>) {
    match dep {
        Dep::Branch { when, .. } => when.iter().for_each(|p| pattern_names(p, used)),
        Dep::All(items) | Dep::Any(items) => items.iter().for_each(|d| dep_names(d, used)),
    }
}

fn argument_names(argument: &Argument, used: &mut BTreeSet<String>) {
    match argument {
        Argument::Given(term) | Argument::Named { given: term, .. } => term_names(term, used),
        Argument::Written { body, .. } => term_names(body, used),
        Argument::Rename(rename) => {
            rename
                .patterns
                .iter()
                .for_each(|pattern| pattern_names(pattern, used));
            ending_names(&rename.to, used);
        }
    }
}

fn arm_names(patterns: &[Pattern], target: &Target, used: &mut BTreeSet<String>) {
    patterns
        .iter()
        .for_each(|pattern| pattern_names(pattern, used));
    match target {
        Target::State { arguments, .. } => arguments
            .iter()
            .for_each(|argument| argument_names(argument, used)),
        Target::End { ending, .. } => {
            if let Some(ending) = ending {
                ending_names(ending, used);
            }
        }
    }
}

fn ending_names(ending: &Ending, used: &mut BTreeSet<String>) {
    if let Ending::Outcome { values, .. } = ending {
        values.iter().for_each(|term| term_names(term, used));
    }
}

fn pattern_names(pattern: &Pattern, used: &mut BTreeSet<String>) {
    let fields = match pattern {
        Pattern::Outcome { fields, .. } => fields.as_deref().unwrap_or_default(),
        Pattern::List { fields, .. } => fields.as_slice(),
        Pattern::Bind { ty: Some(ty), .. } => {
            type_names(ty, used);
            return;
        }
        Pattern::Kind { .. }
        | Pattern::Anything { .. }
        | Pattern::Literal { .. }
        | Pattern::Bind { ty: None, .. } => &[],
    };
    for field in fields {
        match field {
            PatternField::Bind { ty: Some(ty), .. } => type_names(ty, used),
            PatternField::Pattern(pattern) => pattern_names(pattern, used),
            _ => {}
        }
    }
}
