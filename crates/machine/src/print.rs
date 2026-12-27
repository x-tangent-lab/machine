//! Printing: syntax trees as machine text, for canonical formatting of
//! programmatic modules and for messages, graphs and exploration.

use std::time::Duration;

use serde_json::Value;

use crate::layout::format;
use crate::parse::{Error as ParseError, parse};
use crate::syntax::{
    Argument, Arm, Body, Cap, Definition, Dep, Ending, Limit, Literal, MachineDefinition, Module,
    Parameter, Pattern, PatternField, Rename, StateDefinition, Step, Target, Term, TypeBody,
    TypeDefinition, TypeExpression, TypeField, Use,
};
use crate::value::head_name;

/// Writes a syntax tree as canonical `.machine` source text, laid out by the
/// same rules as [`format()`]. Refuses trees that cannot be written as valid
/// machine text without changing what they say.
pub fn format_module(module: &Module) -> Result<String, ParseError> {
    let raw = write_module(module);
    let laid = format(&raw)?;
    if parse(&laid).ok().as_ref() != Some(module) {
        return Err(ParseError {
            line: 1,
            message: "the module cannot be written as valid machine text".into(),
        });
    }
    Ok(laid)
}

/// Prints a full module as valid `.machine` text before canonical layout.
fn write_module(module: &Module) -> String {
    let mut out = String::new();
    for import in &module.uses {
        write_use(import, &mut out);
        out.push('\n');
    }
    if !module.uses.is_empty() && !module.definitions.is_empty() {
        out.push('\n');
    }
    for definition in &module.definitions {
        match definition {
            Definition::Type(ty) => {
                write_typedef(ty, &mut out);
                out.push('\n');
            }
            Definition::Machine(machine) => write_machine(machine, 0, &mut out),
        }
    }
    out
}

fn write_use(import: &Use, out: &mut String) {
    out.push_str("use ");
    for _ in 0..import.path.dots {
        out.push('.');
    }
    out.push_str(&import.path.parts.join("."));
    if import.names.is_empty() {
        if let Some(alias) = &import.alias {
            out.push_str(" as ");
            out.push_str(alias);
        }
        return;
    }
    out.push_str(": ");
    for (index, item) in import.names.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        out.push_str(&item.name);
        if let Some(alias) = &item.alias {
            out.push_str(" as ");
            out.push_str(alias);
        }
    }
}

fn write_typedef(ty: &TypeDefinition, out: &mut String) {
    out.push_str("type ");
    out.push_str(&ty.name);
    out.push_str(" = ");
    match &ty.body {
        TypeBody::Record(fields) => {
            out.push('(');
            for (index, field) in fields.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                out.push_str(&field.name);
                out.push_str(": ");
                out.push_str(&written_type(&field.ty));
            }
            out.push(')');
        }
        TypeBody::Outcomes(outcomes) => out.push_str(&written_type(outcomes)),
    }
}

fn write_machine(machine: &MachineDefinition, depth: usize, out: &mut String) {
    indent(depth, out);
    out.push_str(&machine.name);
    if !machine.type_parameters.is_empty() {
        out.push('<');
        for (index, parameter) in machine.type_parameters.iter().enumerate() {
            if index > 0 {
                out.push_str(", ");
            }
            out.push_str(&parameter.name);
            if let Some(bound) = &parameter.bound {
                out.push_str(": ");
                out.push_str(&written_type(bound));
            }
        }
        out.push('>');
    }
    if !machine.parameters.is_empty() {
        out.push('(');
        write_parameters(&machine.parameters, out);
        out.push(')');
    }
    if let Some(ends) = &machine.ends {
        out.push_str(" -> ");
        out.push_str(&written_type(ends));
    }
    match &machine.body {
        Body::Step(step) => {
            out.push_str(" = ");
            write_step(step, out);
            out.push('\n');
        }
        Body::States(body) => {
            out.push('\n');
            for arm in &body.shared {
                indent(depth + 1, out);
                write_arm(arm, out);
                out.push('\n');
            }
            for state in &body.states {
                write_state(state, depth + 1, out);
            }
            for inner in &body.inner {
                write_machine(inner, depth + 1, out);
            }
        }
    }
}

fn write_parameters(parameters: &[Parameter], out: &mut String) {
    for (index, parameter) in parameters.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        match parameter {
            Parameter::Value {
                name, ty, default, ..
            } => {
                out.push_str(name);
                if let Some(ty) = ty {
                    out.push_str(": ");
                    out.push_str(&written_type(ty));
                }
                if let Some(default) = default {
                    out.push_str(" = ");
                    out.push_str(&written_term(default, true));
                }
            }
            Parameter::Machine {
                name,
                takes,
                ends,
                default,
                ..
            } => {
                out.push_str(name);
                out.push_str(": ");
                if !takes.is_empty() {
                    let each: Vec<String> = takes.iter().map(written_type).collect();
                    out.push('(');
                    out.push_str(&each.join(", "));
                    out.push_str(") -> ");
                }
                out.push_str(&written_type(ends));
                if let Some(default) = default {
                    out.push_str(" = ");
                    out.push_str(&written_term(default, true));
                }
            }
        }
    }
}

fn write_state(state: &StateDefinition, depth: usize, out: &mut String) {
    indent(depth, out);
    out.push_str(&state.name);
    if !state.parameters.is_empty() {
        out.push('(');
        write_parameters(&state.parameters, out);
        out.push(')');
    }
    if let Some(cap) = &state.cap {
        out.push('[');
        match cap {
            Cap::Number(number) => out.push_str(&number.to_string()),
            Cap::Value(name) => out.push_str(name),
        }
        out.push(']');
    }
    if let Some(limit) = &state.limit {
        out.push(' ');
        out.push_str(&written_limit(limit));
    }
    out.push_str(": ");
    write_step(&state.step, out);
    out.push('\n');
    for arm in &state.arms {
        indent(depth + 1, out);
        write_arm(arm, out);
        out.push('\n');
    }
}

fn write_step(step: &Step, out: &mut String) {
    match step {
        Step::Command(line) => {
            out.push_str("$ ");
            out.push_str(line);
        }
        Step::Arguments(arguments) => {
            out.push('[');
            for (index, argument) in arguments.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                out.push_str(&quoted_text(argument));
            }
            out.push(']');
        }
        Step::Data(data) => {
            let text = serde_json::to_string_pretty(data).unwrap_or_else(|_| data.to_string());
            out.push_str(&text);
        }
        Step::Wait { about, limit } => {
            out.push_str("? ");
            match about {
                Value::String(text) => out.push_str(&quoted_text(text)),
                other => out.push_str(&other.to_string()),
            }
            if let Some(limit) = limit {
                out.push(' ');
                out.push_str(&written_limit(limit));
            }
        }
        Step::Run(term) => out.push_str(&written_term(term, false)),
        Step::Match(term) => {
            out.push_str("match ");
            out.push_str(&written_term(term, true));
        }
    }
}

fn write_arm(arm: &Arm, out: &mut String) {
    if arm.early {
        out.push('!');
    }
    out.push_str(&written_patterns(&arm.patterns));
    out.push_str(" -> ");
    write_target(&arm.target, out);
}

fn written_limit(limit: &Limit) -> String {
    match limit {
        Limit::Duration(duration) => written_duration(*duration),
        Limit::Value(name) => name.clone(),
    }
}

fn write_target(target: &Target, out: &mut String) {
    match target {
        Target::State { name, arguments } => {
            out.push_str(name);
            if !arguments.is_empty() {
                out.push('(');
                let each: Vec<String> = arguments.iter().map(written_argument).collect();
                out.push_str(&each.join(", "));
                out.push(')');
            }
        }
        Target::End { levels, ending } => {
            for _ in 0..(*levels).max(1) {
                out.push('^');
            }
            if let Some(ending) = ending {
                out.push_str(&written_ending(ending));
            }
        }
    }
}

fn written_argument(argument: &Argument) -> String {
    match argument {
        Argument::Given(term) => written_term(term, true),
        Argument::Named { name, given } => format!("{name} = {}", written_term(given, true)),
        Argument::Written {
            name,
            parameters,
            body,
        } => format!(
            "{name}({}) = {}",
            parameters.join(", "),
            written_term(body, true)
        ),
        Argument::Rename(Rename { patterns, to }) => {
            format!("{} -> {}", written_patterns(patterns), written_ending(to))
        }
    }
}

/// Prints a full term as valid `.machine` syntax. `nested` wraps a sequence
/// in parentheses so commas cannot be mistaken for argument separators or
/// mixed with `&`.
pub(crate) fn written_term(term: &Term, nested: bool) -> String {
    match term {
        Term::Unit => "()".into(),
        Term::Side(each) => {
            let parts: Vec<String> = each.iter().map(|t| written_term(t, true)).collect();
            parts.join(" & ")
        }
        Term::Sequence(each) => {
            let parts: Vec<String> = each.iter().map(|t| written_term(t, true)).collect();
            let joined = parts.join(", ");
            if nested {
                format!("({joined})")
            } else {
                joined
            }
        }
        Term::Name {
            module,
            name,
            arguments,
            ..
        } => {
            let mut text = match module {
                Some(module) => format!("{module}.{name}"),
                None => name.clone(),
            };
            if let Some(arguments) = arguments {
                let each: Vec<String> = arguments.iter().map(written_argument).collect();
                text.push('(');
                text.push_str(&each.join(", "));
                text.push(')');
            }
            text
        }
        Term::Item { name, text } => format!("{name}: {}", quoted_text(text)),
        Term::Labeled { label, term, .. } => {
            let inner = match term.as_ref() {
                Term::Side(_) | Term::Sequence(_) | Term::ForEach { .. } | Term::Each { .. } => {
                    format!("({})", written_term(term, false))
                }
                _ => written_term(term, true),
            };
            format!("{label}: {inner}")
        }
        Term::After { term, after, .. } => {
            let base = match term.as_ref() {
                Term::Side(_) | Term::Sequence(_) => format!("({})", written_term(term, false)),
                _ => written_term(term, true),
            };
            format!("{base} < {}", written_dep(after))
        }
        Term::ForEach {
            body, item, list, ..
        } => {
            let inner = match body.as_ref() {
                Term::Side(_)
                | Term::Sequence(_)
                | Term::ForEach { .. }
                | Term::Each { .. }
                | Term::After { .. }
                | Term::Labeled { .. } => format!("({})", written_term(body, false)),
                _ => written_term(body, true),
            };
            format!("{inner} for {item} in {}", written_term(list, true))
        }
        Term::Each {
            body,
            item,
            list,
            with,
            ..
        } => {
            let inner = match body.as_ref() {
                Term::Side(_)
                | Term::Sequence(_)
                | Term::ForEach { .. }
                | Term::Each { .. }
                | Term::After { .. }
                | Term::Labeled { .. } => format!("({})", written_term(body, false)),
                _ => written_term(body, true),
            };
            let base = format!("{inner} each {item} in {}", written_term(list, true));
            match with {
                Some((acc, init)) => format!("{base} with {acc} = {}", written_term(init, true)),
                None => base,
            }
        }
        Term::Value { name, field, .. } => match field {
            Some(field) => format!("{name}.{field}"),
            None => name.clone(),
        },
        Term::Text(text) => quoted_text(text),
        Term::Number(number) => number.to_string(),
        Term::Record { ty, arguments, .. } => {
            let each: Vec<String> = arguments.iter().map(written_argument).collect();
            format!("{ty}({})", each.join(", "))
        }
    }
}

/// How a term is written in concise diagnostics.
pub(crate) fn shown_term(term: &Term) -> String {
    match term {
        Term::Text(text) => quoted_text(text),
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
        Term::Labeled { label, term, .. } => format!("{label}: {}", shown_term(term)),
        Term::After { term, after, .. } => {
            format!("{} < {}", shown_term(term), written_dep(after))
        }
        Term::ForEach {
            body, item, list, ..
        } => format!("{} for {item} in {}", shown_term(body), shown_term(list)),
        Term::Each {
            body,
            item,
            list,
            with,
            ..
        } => {
            let base = format!("{} each {item} in {}", shown_term(body), shown_term(list));
            match with {
                Some((acc, init)) => format!("{base} with {acc} = {}", shown_term(init)),
                None => base,
            }
        }
        Term::Unit => "()".into(),
        Term::Side(each) => each.iter().map(shown_term).collect::<Vec<_>>().join(" & "),
        Term::Sequence(each) => format!(
            "({})",
            each.iter().map(shown_term).collect::<Vec<_>>().join(", ")
        ),
    }
}

/// How a DAG dependency expression is written, for messages and formatting.
pub(crate) fn written_dep(dep: &Dep) -> String {
    match dep {
        Dep::Branch { name, when, .. } => {
            if when.is_empty() {
                name.clone()
            } else {
                format!("{name}({})", written_patterns(when))
            }
        }
        Dep::All(items) => {
            let each: Vec<String> = items.iter().map(written_dep).collect();
            format!("({})", each.join(", "))
        }
        Dep::Any(items) => {
            let each: Vec<String> = items.iter().map(written_dep).collect();
            format!("({})", each.join(" | "))
        }
    }
}

/// How patterns are written, for messages, graphs and formatting.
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
        Pattern::Literal { value, bind } => {
            let core = match value {
                Literal::Word(word) => word.clone(),
                Literal::Number(number) => number.to_string(),
                Literal::Text(text) => quoted_text(text),
            };
            (core, bind)
        }
        Pattern::Bind { name, ty: None } => return name.clone(),
        Pattern::Bind { name, ty: Some(ty) } => return format!("{name}: {}", written_type(ty)),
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
        PatternField::Literal(Literal::Text(text)) => quoted_text(text),
        PatternField::Bind { name, ty: None } => name.clone(),
        PatternField::Bind { name, ty: Some(ty) } => format!("{name}: {}", written_type(ty)),
        PatternField::Any => "*".into(),
        PatternField::Rest => "...".into(),
        PatternField::Pattern(pattern) => written_pattern(pattern),
    }
}

pub(crate) fn written_type(ty: &TypeExpression) -> String {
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
                        TypeField::Literal(Literal::Text(text)) => quoted_text(text),
                        TypeField::Rest => "...".into(),
                    })
                    .collect();
                format!("{}({})", head_name(head), each.join(", "))
            }
        },
    }
}

/// How an end is written.
pub(crate) fn written_ending(ending: &Ending) -> String {
    match ending {
        Ending::Value(name) => name.clone(),
        Ending::Outcome { head, values } if values.is_empty() => head_name(head).to_owned(),
        Ending::Outcome { head, values } => {
            let each: Vec<String> = values.iter().map(|t| written_term(t, true)).collect();
            format!("{}({})", head_name(head), each.join(", "))
        }
    }
}

/// Quotes text using the escapes that the machine parser accepts: `\"`, `\\`,
/// and `\n`.
fn quoted_text(text: &str) -> String {
    let mut quoted = String::with_capacity(text.len() + 2);
    quoted.push('"');
    for ch in text.chars() {
        match ch {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            '\n' => quoted.push_str("\\n"),
            other => quoted.push(other),
        }
    }
    quoted.push('"');
    quoted
}

/// Formats a duration as a single compact token without spaces (as the parser
/// reads lengths of time, e.g. `1h30m`, `7d`, `500ms`).
pub(crate) fn written_duration(duration: Duration) -> String {
    let total_secs = duration.as_secs();
    let days = total_secs / 86_400;
    let hours = (total_secs % 86_400) / 3_600;
    let minutes = (total_secs % 3_600) / 60;
    let seconds = total_secs % 60;
    let nanos = duration.subsec_nanos();
    let millis = nanos / 1_000_000;
    let micros = (nanos % 1_000_000) / 1_000;
    let rem_nanos = nanos % 1_000;
    let mut out = String::new();
    for (value, unit) in [
        (days, "d"),
        (hours, "h"),
        (minutes, "m"),
        (seconds, "s"),
        (u64::from(millis), "ms"),
        (u64::from(micros), "us"),
        (u64::from(rem_nanos), "ns"),
    ] {
        if value > 0 {
            out.push_str(&value.to_string());
            out.push_str(unit);
        }
    }
    if out.is_empty() {
        out.push_str("0s");
    }
    out
}

fn indent(depth: usize, out: &mut String) {
    for _ in 0..depth {
        out.push_str("  ");
    }
}
