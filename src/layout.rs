//! Formatting: the text of a machine file in its one layout, with its
//! comments where they stand, and what it means unchanged. Commands,
//! texts, numbers and lengths of time are kept as written, and so is data,
//! but for the indentation of its lines.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use crate::parse::{Error, Lexed, Line, Token, logical, parse, tokens};
use crate::syntax::{Body, Definition, MachineDefinition, Module};

/// The columns that a line fits in.
const WIDTH: usize = 100;
/// The column of the `->` of arms, unless a pattern goes further.
const ARROWS: usize = 32;
/// The spaces of a level.
const LEVEL: usize = 2;

/// What a logical line is, which says how it is laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Import,
    Type,
    /// A machine of one step: `name(…) = step`.
    Step,
    /// The header of a machine with states.
    Machine,
    State,
    Arm,
    /// An arm that the states of a machine share.
    Shared,
}

/// Where a logical line stands: what it is, its level, and the definition
/// at the margin that holds it, which an import is in none of.
#[derive(Debug, Clone, Copy)]
struct Role {
    kind: Kind,
    depth: usize,
    top: Option<usize>,
}

/// What a file is made of, in its order.
enum Item<'a> {
    Code {
        line: &'a Line,
        role: Role,
        lexed: Vec<Lexed>,
    },
    /// A comment on a line of its own, between logical lines, with its
    /// indentation in the file.
    Comment { indent: usize, text: &'a str },
}

/// A line of output: its indentation, what it says, and the tokens it holds.
struct Out {
    indent: usize,
    text: String,
    tokens: Range<usize>,
}

/// Writes the text of a machine file in its one layout. A text that does
/// not parse is refused with the first thing wrong in it, and so is one
/// that the layout would make mean something else, which would be a fault
/// of the layout.
pub fn format(text: &str) -> Result<String, Error> {
    let module = parse(text)?;
    let lines = logical(text)?;
    let roles = roles(&module);
    let physical: Vec<&str> = text.lines().collect();
    // The items of the file, each with whether a blank line is before it.
    let mut items: Vec<(Item, bool)> = Vec::new();
    let mut next = lines.iter().peekable();
    let mut blank = false;
    let mut at = 1;
    while at <= physical.len() {
        if let Some(line) = next.next_if(|line| line.first_line() == at) {
            let Some(role) = roles.get(&at).copied() else {
                return Err(fault());
            };
            let lexed = tokens(line)?;
            items.push((Item::Code { line, role, lexed }, blank));
            at = line.last_line() + 1;
            blank = false;
            continue;
        }
        let raw = physical[at - 1];
        let text = raw.trim();
        if text.is_empty() {
            blank = true;
        } else {
            let indent = raw.len() - raw.trim_start().len();
            items.push((Item::Comment { indent, text }, blank));
            blank = false;
        }
        at += 1;
    }
    let depths = depths(&items);
    let arrows = arrows(&items);
    let blanks = blanks(&items, &depths, &module);
    let mut written: Vec<String> = Vec::new();
    for (index, (item, _)) in items.iter().enumerate() {
        if blanks[index] {
            written.push(String::new());
        }
        let indent = depths[index] * LEVEL;
        match item {
            Item::Comment { text, .. } => written.push(format!("{}{text}", spaces(indent))),
            Item::Code { line, role, lexed } => {
                let column = role.top.and_then(|top| arrows.get(&top)).copied();
                let lines = laid(line, *role, lexed, indent, column);
                written.extend(lines);
            }
        }
    }
    let mut formatted = String::new();
    for line in written.iter().flat_map(|line| line.split('\n')) {
        formatted.push_str(line.trim_end());
        formatted.push('\n');
    }
    if parse(&formatted).ok().as_ref() != Some(&module) {
        return Err(fault());
    }
    Ok(formatted)
}

/// A file that the layout cannot write without making it mean something
/// else, which is a fault of the layout.
fn fault() -> Error {
    Error {
        line: 1,
        message: "the layout would make this file mean something else: it is left as it is".into(),
    }
}

/// What each logical line is, by the physical line where it starts.
fn roles(module: &Module) -> BTreeMap<usize, Role> {
    let mut roles = BTreeMap::new();
    for import in &module.uses {
        let role = Role {
            kind: Kind::Import,
            depth: 0,
            top: None,
        };
        roles.insert(import.place.line, role);
    }
    for (top, definition) in module.definitions.iter().enumerate() {
        match definition {
            Definition::Type(ty) => {
                let role = Role {
                    kind: Kind::Type,
                    depth: 0,
                    top: Some(top),
                };
                roles.insert(ty.place.line, role);
            }
            Definition::Machine(machine) => machine_roles(machine, 0, top, &mut roles),
        }
    }
    roles
}

fn machine_roles(
    machine: &MachineDefinition,
    depth: usize,
    top: usize,
    roles: &mut BTreeMap<usize, Role>,
) {
    let mut put = |line: usize, kind: Kind, depth: usize| {
        let top = Some(top);
        roles.insert(line, Role { kind, depth, top });
    };
    let Body::States(body) = &machine.body else {
        put(machine.place.line, Kind::Step, depth);
        return;
    };
    put(machine.place.line, Kind::Machine, depth);
    for arm in &body.shared {
        put(arm.place.line, Kind::Shared, depth + 1);
    }
    for state in &body.states {
        put(state.place.line, Kind::State, depth + 1);
        for arm in &state.arms {
            put(arm.place.line, Kind::Arm, depth + 2);
        }
    }
    for inner in &body.inner {
        machine_roles(inner, depth + 1, top, roles);
    }
}

/// The level of each item. A comment takes the level of the line after it,
/// unless it is written deeper than that line: it then takes the deepest
/// level open before it that is not written deeper than it.
fn depths(items: &[(Item, bool)]) -> Vec<usize> {
    let mut depths = Vec::with_capacity(items.len());
    // The levels open before an item: their indentation in the file, and
    // their level.
    let mut open: Vec<(usize, usize)> = Vec::new();
    for (index, (item, _)) in items.iter().enumerate() {
        match item {
            Item::Code { line, role, .. } => {
                while open
                    .last()
                    .is_some_and(|(indent, _)| *indent >= line.indent)
                {
                    open.pop();
                }
                open.push((line.indent, role.depth));
                depths.push(role.depth);
            }
            Item::Comment { indent, .. } => {
                let after = items[index + 1..].iter().find_map(|(item, _)| match item {
                    Item::Code { line, role, .. } => Some((line.indent, role.depth)),
                    Item::Comment { .. } => None,
                });
                let depth = match after {
                    Some((written, depth)) if *indent <= written => depth,
                    _ => open
                        .iter()
                        .rev()
                        .find(|(written, _)| written <= indent)
                        .map_or(0, |(_, depth)| *depth),
                };
                depths.push(depth);
            }
        }
    }
    depths
}

/// The column of the `->` of the arms of each definition at the margin:
/// one space after its longest pattern, and no sooner than `ARROWS`.
fn arrows(items: &[(Item, bool)]) -> BTreeMap<usize, usize> {
    let mut arrows = BTreeMap::new();
    for (item, _) in items {
        let Item::Code { line, role, lexed } = item else {
            continue;
        };
        let (Kind::Arm | Kind::Shared, Some(top)) = (role.kind, role.top) else {
            continue;
        };
        let layout = Layout::new(line, *role, lexed, 0);
        let pattern = layout.flat(0..arrow(lexed));
        let end = role.depth * LEVEL + width(&pattern) + 1;
        let column = arrows.entry(top).or_insert(ARROWS);
        *column = end.max(*column);
    }
    arrows
}

/// Where the `->` of an arm is.
fn arrow(lexed: &[Lexed]) -> usize {
    let mut depth = 0usize;
    for (at, lexed) in lexed.iter().enumerate() {
        match lexed.token {
            Token::Open | Token::OpenList => depth += 1,
            Token::Close | Token::CloseList => depth = depth.saturating_sub(1),
            Token::Arrow if depth == 0 => return at,
            _ => {}
        }
    }
    lexed.len()
}

/// Whether a blank line comes before each item: one after the imports,
/// around a machine with states, after the shared arms of a machine, and
/// before a machine inside a machine, ahead of the comments at its level
/// right before it; elsewhere, where the file has one, but at the start of
/// a level.
fn blanks(items: &[(Item, bool)], depths: &[usize], module: &Module) -> Vec<bool> {
    let with_states = |top: Option<usize>| {
        top.is_some_and(|top| {
            matches!(&module.definitions[top], Definition::Machine(machine)
                if matches!(machine.body, Body::States(_)))
        })
    };
    let role = |item: &Item| match item {
        Item::Code { role, .. } => Some(*role),
        Item::Comment { .. } => None,
    };
    // The first line of code at each item or after it.
    let mut next = vec![None; items.len() + 1];
    for index in (0..items.len()).rev() {
        next[index] = role(&items[index].0).or(next[index + 1]);
    }
    let mut blanks = vec![false; items.len()];
    let mut previous: Option<Role> = None;
    for (index, (item, blank)) in items.iter().enumerate() {
        if index > 0 && *blank {
            let opens = matches!((previous, next[index]), (Some(before), Some(after))
                if after.depth > before.depth);
            blanks[index] = !opens;
        }
        let Some(role) = role(item) else {
            continue;
        };
        if let Some(before) = previous {
            let wanted = match (before.kind, role.kind) {
                (Kind::Import, Kind::Import) => false,
                (Kind::Import, _) => true,
                (Kind::Shared, kind) if kind != Kind::Shared && role.depth == before.depth => true,
                (_, Kind::Machine | Kind::Step) if role.depth > 0 => true,
                _ => before.top != role.top && (with_states(before.top) || with_states(role.top)),
            };
            if wanted {
                // The comments right before a line, at its level, go with it.
                let mut first = index;
                while matches!(items[first - 1].0, Item::Comment { .. })
                    && depths[first - 1] == role.depth
                    && !items[first].1
                {
                    first -= 1;
                }
                blanks[first] = true;
            }
        }
        previous = Some(role);
    }
    blanks
}

/// A logical line, laid out at its indentation: an arm with its `->` at a
/// column, anything else in lines that fit, with its comments.
fn laid(
    line: &Line,
    role: Role,
    lexed: &[Lexed],
    indent: usize,
    column: Option<usize>,
) -> Vec<String> {
    let block = match role.kind {
        // What a state's step goes on with stands deeper than its arms.
        Kind::State => indent + LEVEL,
        _ => indent,
    };
    let layout = Layout::new(line, role, lexed, block);
    let all = 0..lexed.len();
    let mut outs = Vec::new();
    match (role.kind, column) {
        (Kind::Arm | Kind::Shared, Some(column)) => {
            let arrow = arrow(lexed);
            let pattern = layout.flat(0..arrow);
            let target = layout.flat(arrow + 1..lexed.len());
            let pad = column.saturating_sub(indent + width(&pattern)).max(1);
            let text = format!("{pattern}{}-> {target}", spaces(pad));
            outs.push(Out {
                indent,
                text,
                tokens: all,
            });
        }
        _ => layout.lay(all, indent, block, 0, false, &mut outs),
    }
    commented(line, lexed, outs)
}

/// The lines of output, with the comments of the logical line where they
/// stand: one on a line of its own before the line that holds what came
/// after it, one after code at the end of the line that holds what came
/// before it, or before that line when it ends with a command line, which
/// takes the rest of its line.
fn commented(line: &Line, lexed: &[Lexed], outs: Vec<Out>) -> Vec<String> {
    let mut before: BTreeMap<usize, Vec<&str>> = BTreeMap::new();
    let mut after: BTreeMap<usize, Vec<&str>> = BTreeMap::new();
    let holding = |token: usize| {
        let found = outs.iter().position(|out| out.tokens.contains(&token));
        found.unwrap_or(outs.len() - 1)
    };
    for comment in &line.comments {
        if comment.alone {
            let token = lexed.iter().position(|lexed| lexed.line > comment.line);
            let out = token.map_or(outs.len() - 1, holding);
            before.entry(out).or_default().push(&comment.text);
        } else {
            let token = lexed.iter().rposition(|lexed| lexed.line <= comment.line);
            let out = token.map_or(0, holding);
            let last = &lexed[outs[out].tokens.end - 1].token;
            let place = if matches!(last, Token::Command(_)) {
                &mut before
            } else {
                &mut after
            };
            place.entry(out).or_default().push(&comment.text);
        }
    }
    let mut lines = Vec::new();
    for (index, out) in outs.iter().enumerate() {
        for comment in before.get(&index).into_iter().flatten() {
            lines.push(format!("{}{comment}", spaces(out.indent)));
        }
        let mut text = format!("{}{}", spaces(out.indent), out.text);
        for comment in after.get(&index).into_iter().flatten() {
            text = format!("{text}  {comment}");
        }
        lines.push(text);
    }
    lines
}

/// A logical line being laid out: its tokens as they are written, and
/// where it may break.
struct Layout<'a> {
    lexed: &'a [Lexed],
    /// Each token, as it is written.
    written: Vec<String>,
    /// The `<…>` type-parameter span of a machine header, if any.
    header_angles: Option<Range<usize>>,
    /// The groups that may have one item a line: where each opens, and
    /// where it closes.
    groups: BTreeMap<usize, usize>,
    /// The `&` of lists of machines, which may each start a line.
    joins: BTreeSet<usize>,
    /// The tokens that must start a line, for a comment before them, or
    /// after the one before them.
    breaks: BTreeSet<usize>,
}

impl<'a> Layout<'a> {
    fn new(line: &Line, role: Role, lexed: &'a [Lexed], block: usize) -> Layout<'a> {
        let written = lexed
            .iter()
            .map(|token| written(line, token, block))
            .collect();
        let closing = closing(lexed);
        let mut groups = BTreeMap::new();
        let mut joins = BTreeSet::new();
        let mut header_angles = None;
        let headed = matches!(role.kind, Kind::Step | Kind::Machine | Kind::State);
        if headed {
            let params_at = if matches!(role.kind, Kind::Step | Kind::Machine)
                && matches!(lexed.get(1).map(|lexed| &lexed.token), Some(Token::Less))
                && let Some(close) = closing_angle(lexed, 1)
            {
                header_angles = Some(1..close + 1);
                groups.insert(1, close);
                close + 1
            } else {
                1
            };
            if matches!(
                lexed.get(params_at).map(|lexed| &lexed.token),
                Some(Token::Open)
            ) {
                groups.insert(params_at, closing[&params_at]);
            }
        }
        // Where the machines that a line runs start: after the `=` of a
        // machine of one step, or the `:` of a state.
        let start = match role.kind {
            Kind::Step => outside(lexed, &Token::Equals),
            Kind::State => outside(lexed, &Token::Colon),
            _ => None,
        };
        if let Some(start) = start {
            let mut at = start + 1;
            while at < lexed.len() {
                match lexed[at].token {
                    Token::Open | Token::OpenList => {
                        let outcome =
                            matches!(lexed[at - 1].token, Token::Kind(_) | Token::AnyKind);
                        if outcome {
                            // An outcome is a pattern or a value, and never breaks.
                            at = closing[&at];
                        } else {
                            groups.insert(at, closing[&at]);
                        }
                    }
                    Token::Amp => {
                        joins.insert(at);
                    }
                    _ => {}
                }
                at += 1;
            }
        }
        let mut breaks = BTreeSet::new();
        for comment in &line.comments {
            if comment.line == line.last_line() && !comment.alone {
                continue;
            }
            let token = if comment.alone {
                lexed.iter().position(|lexed| lexed.line > comment.line)
            } else {
                let before = lexed.iter().rposition(|lexed| lexed.line <= comment.line);
                before.map(|before| before + 1)
            };
            let token = token.map(|at| {
                if at > 0 && joins.contains(&(at - 1)) {
                    at - 1
                } else {
                    at
                }
            });
            breaks.extend(token);
        }
        Layout {
            lexed,
            written,
            header_angles,
            groups,
            joins,
            breaks,
        }
    }

    /// Whether a space goes before token `at` inside this line.
    fn spaced_at(&self, at: usize) -> bool {
        if let Some(angles) = &self.header_angles
            && (at == angles.start
                || at == angles.start + 1
                || at + 1 == angles.end
                || (at == angles.end && self.lexed[at].token == Token::Open))
        {
            return false;
        }
        spaced(&self.lexed[at - 1].token, &self.lexed[at].token)
    }

    /// The tokens of a range on one line.
    fn flat(&self, range: Range<usize>) -> String {
        let mut text = String::new();
        for at in range.clone() {
            if at > range.start && self.spaced_at(at) {
                text.push(' ');
            }
            text.push_str(&self.written[at]);
        }
        text
    }

    /// Lays out the tokens of a range from a line at `indent`, with `after`
    /// columns to follow on its last line, and what goes on from it at
    /// `block`. An item of a group that broke is laid with `item`, and a
    /// list of machines that it is goes on at its own indentation.
    fn lay(
        &self,
        range: Range<usize>,
        indent: usize,
        block: usize,
        after: usize,
        item: bool,
        outs: &mut Vec<Out>,
    ) {
        if range.is_empty() {
            return;
        }
        let flat = self.flat(range.clone());
        let forced = self
            .breaks
            .range(range.start + 1..range.end)
            .next()
            .is_some();
        if !forced && indent + width(&flat) + after <= WIDTH {
            outs.push(Out {
                indent,
                text: flat,
                tokens: range,
            });
            return;
        }
        let levels = self.levels(range.clone());
        let joins: Vec<usize> = (range.start + 1..range.end)
            .filter(|at| self.joins.contains(at) && levels[at - range.start] == 0)
            .collect();
        if !joins.is_empty() {
            let then = if item { indent } else { block + LEVEL };
            let ends = joins.iter().copied().chain([range.end]);
            let mut start = range.start;
            for (index, end) in ends.enumerate() {
                let (at, goes_on) = if index == 0 {
                    (indent, block)
                } else {
                    (then, then)
                };
                let last = if end == range.end { after } else { 0 };
                self.lay(start..end, at, goes_on, last, false, outs);
                start = end;
            }
            return;
        }
        let group = range.clone().rev().find(|at| {
            levels[at - range.start] == 0
                && self
                    .groups
                    .get(at)
                    .is_some_and(|close| *close < range.end && *close > at + 1)
        });
        let Some(open) = group else {
            outs.push(Out {
                indent,
                text: flat,
                tokens: range,
            });
            return;
        };
        let close = self.groups[&open];
        self.lay(range.start..open + 1, indent, block, 0, false, outs);
        let inner = block + LEVEL;
        let inside = self.levels(open + 1..close);
        let commas = (open + 1..close)
            .filter(|at| self.lexed[*at].token == Token::Comma && inside[at - open - 1] == 0);
        let mut start = open + 1;
        for end in commas.chain([close]) {
            if start < end {
                let comma = end < close;
                self.lay(start..end, inner, inner, usize::from(comma), true, outs);
                if comma && let Some(last) = outs.last_mut() {
                    last.text.push(',');
                    last.tokens.end = end + 1;
                }
            }
            start = end + 1;
        }
        self.lay(close..range.end, block, block, after, false, outs);
    }

    /// How deep in brackets each token of a range is, from its start.
    fn levels(&self, range: Range<usize>) -> Vec<isize> {
        let mut level = 0isize;
        let mut levels = Vec::with_capacity(range.len());
        let angle_open = self.header_angles.as_ref().map(|r| r.start);
        let angle_close = self.header_angles.as_ref().map(|r| r.end - 1);
        for at in range {
            if Some(at) == angle_open {
                levels.push(level);
                level += 1;
                continue;
            }
            if Some(at) == angle_close {
                level -= 1;
                levels.push(level);
                continue;
            }
            match self.lexed[at].token {
                Token::Open | Token::OpenList => {
                    levels.push(level);
                    level += 1;
                }
                Token::Close | Token::CloseList => {
                    level -= 1;
                    levels.push(level);
                }
                _ => levels.push(level),
            }
        }
        levels
    }
}

/// Finds the matching `>` for a header `<` at `open`, tracking nested `()` and `[]`.
fn closing_angle(lexed: &[Lexed], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (at, item) in lexed.iter().enumerate().skip(open + 1) {
        match item.token {
            Token::Open | Token::OpenList => depth += 1,
            Token::Close | Token::CloseList => depth = depth.saturating_sub(1),
            Token::Greater if depth == 0 => return Some(at),
            _ => {}
        }
    }
    None
}

/// Where each bracket of a line that opens closes.
fn closing(lexed: &[Lexed]) -> BTreeMap<usize, usize> {
    let mut closing = BTreeMap::new();
    let mut open = Vec::new();
    for (at, lexed) in lexed.iter().enumerate() {
        match lexed.token {
            Token::Open | Token::OpenList => open.push(at),
            Token::Close | Token::CloseList => {
                if let Some(start) = open.pop() {
                    closing.insert(start, at);
                }
            }
            _ => {}
        }
    }
    closing
}

/// Where a token stands first outside brackets.
fn outside(lexed: &[Lexed], wanted: &Token) -> Option<usize> {
    let mut depth = 0usize;
    for (at, lexed) in lexed.iter().enumerate() {
        match &lexed.token {
            Token::Open | Token::OpenList => depth += 1,
            Token::Close | Token::CloseList => depth = depth.saturating_sub(1),
            token if depth == 0 && token == wanted => return Some(at),
            _ => {}
        }
    }
    None
}

/// A token as it is written out: a command line after `$ `, data on the
/// lines it is written on, each a level deeper than `block` for each
/// bracket it is in, and anything else as the file writes it.
fn written(line: &Line, lexed: &Lexed, block: usize) -> String {
    let source = &line.text[lexed.span.clone()];
    match &lexed.token {
        Token::Command(command) => format!("$ {command}"),
        Token::Data(_) => {
            let mut text = String::new();
            let mut depth = 0usize;
            for (index, piece) in source.split('\n').enumerate() {
                if index > 0 {
                    let closes = piece.starts_with(['}', ']']);
                    text.push('\n');
                    text.push_str(&spaces(
                        block + LEVEL * depth.saturating_sub(usize::from(closes)),
                    ));
                }
                text.push_str(piece);
                depth = nested(piece, depth);
            }
            text
        }
        _ => source.to_owned(),
    }
}

/// How deep in brackets data is after a line of it, from how deep it was
/// before. Data is JSON, whose texts hold no line break.
fn nested(piece: &str, mut depth: usize) -> usize {
    let mut in_text = false;
    let mut escaped = false;
    for character in piece.chars() {
        match (in_text, escaped, character) {
            (true, true, _) => escaped = false,
            (true, false, '\\') => escaped = true,
            (true, false, '"') => in_text = false,
            (false, _, '"') => in_text = true,
            (false, _, '{' | '[') => depth += 1,
            (false, _, '}' | ']') => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    depth
}

/// Whether a space goes between two tokens.
fn spaced(before: &Token, after: &Token) -> bool {
    match (before, after) {
        (Token::Use, Token::Dot) => true,
        (Token::Open | Token::OpenList | Token::Dot | Token::Caret | Token::Bang, _) => false,
        (_, Token::Comma | Token::Colon | Token::Close | Token::CloseList | Token::Dot) => false,
        (
            Token::Name(_) | Token::Value(_) | Token::Type(_) | Token::Kind(_) | Token::AnyKind,
            Token::Open,
        ) => false,
        (Token::Name(_) | Token::Close, Token::OpenList) => false,
        _ => true,
    }
}

/// The columns of the first line of a text.
fn width(text: &str) -> usize {
    text.split('\n').next().unwrap_or_default().chars().count()
}

fn spaces(count: usize) -> String {
    " ".repeat(count)
}
