//! Parsing: the text of a machine file into its syntax tree, or the first
//! thing wrong in it, with its line.
//!
//! It goes in three steps. Physical lines join into logical ones: inside
//! brackets, after or before an operator, and after a `\` that ends a
//! command line, with the comments among them kept aside. Each logical line
//! is cut into tokens, a command line and data each being one, each with
//! where it is written. Then lines are read by their indentation: imports
//! and definitions at the margin, the states of a machine under it, their
//! arms deeper.

use std::fmt;
use std::ops::Range;
use std::time::Duration;

use humantime_serde::re::humantime;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::syntax::{
    Argument, Arm, Body, Cap, Definition, Dep, Ending, Field, Head, Imported, Limit, Literal,
    MachineDefinition, Module, ModulePath, Parameter, Pattern, PatternField, Place, Rename,
    StateDefinition, States, Step, Target, Term, TypeBody, TypeDefinition, TypeExpression,
    TypeField, TypeParameter, Use,
};

/// What is wrong in a file: the first thing found, and its line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Error {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        write!(formatter, "{}: {}", self.line, self.message)
    }
}

impl std::error::Error for Error {}

/// Reads the text of a machine file into its syntax tree.
pub fn parse(text: &str) -> Result<Module, Error> {
    let lines = logical(text)?;
    let mut reading = Reading {
        lines: &lines,
        at: 0,
    };
    reading.module()
}

/// A logical line: what it says, with its indentation, the physical line
/// of each of its characters, and the comments written among its lines.
pub(crate) struct Line {
    pub(crate) indent: usize,
    pub(crate) text: String,
    /// The physical line where each piece of the text starts: its offset in
    /// the text, and its line.
    pub(crate) starts: Vec<(usize, usize)>,
    pub(crate) comments: Vec<Comment>,
}

/// A comment, from its `#`: on a line of its own, or after what a line
/// says.
pub(crate) struct Comment {
    pub(crate) line: usize,
    pub(crate) text: String,
    pub(crate) alone: bool,
}

impl Line {
    /// The physical line of an offset of the text.
    pub(crate) fn line_at(&self, offset: usize) -> usize {
        let before = self.starts.iter().take_while(|(start, _)| *start <= offset);
        before.last().map_or(self.starts[0].1, |(_, line)| *line)
    }

    pub(crate) fn first_line(&self) -> usize {
        self.starts[0].1
    }

    pub(crate) fn last_line(&self) -> usize {
        self.starts[self.starts.len() - 1].1
    }
}

/// The operators that a line goes on after, or before.
const GOING_ON: [&str; 6] = ["&", ",", "|", "=", "->", "<"];

/// Whether a physical line holds nothing to read.
pub(crate) fn empty(line: &str) -> bool {
    let trimmed = line.trim_start();
    trimmed.is_empty() || trimmed.starts_with('#')
}

/// How a scan of a logical line stands at the end of a physical line.
#[derive(Default)]
struct Scan {
    depth: usize,
    /// In a command line, which takes the rest of the line as it is.
    command: bool,
    /// The comments cut off so far.
    comments: Vec<Comment>,
}

/// Scans a piece of a logical line: its brackets and strings, where a
/// command line starts, and where a comment does, which is cut off and
/// kept aside.
fn scan(piece: &str, scan: &mut Scan, line: usize) -> Result<String, Error> {
    let mut kept = String::new();
    let mut characters = piece.char_indices().peekable();
    let mut in_text = false;
    let mut before = ' ';
    while let Some((offset, character)) = characters.next() {
        if scan.command {
            kept.push(character);
            continue;
        }
        if in_text {
            kept.push(character);
            match character {
                '\\' => {
                    if let Some((_, escaped)) = characters.next() {
                        kept.push(escaped);
                    }
                }
                '"' => in_text = false,
                _ => {}
            }
            before = character;
            continue;
        }
        match character {
            '"' => in_text = true,
            '(' | '[' | '{' => scan.depth += 1,
            ')' | ']' | '}' => scan.depth = scan.depth.saturating_sub(1),
            '#' if before.is_whitespace() => {
                scan.comments.push(Comment {
                    line,
                    text: piece[offset..].trim_end().to_owned(),
                    alone: false,
                });
                break;
            }
            '$' if scan.depth == 0
                && before.is_whitespace()
                && characters
                    .peek()
                    .is_none_or(|(_, next)| next.is_whitespace()) =>
            {
                scan.command = true;
            }
            _ => {}
        }
        kept.push(character);
        before = character;
    }
    if in_text {
        return Err(Error {
            line,
            message: "text that does not end on its line: a `\"` is missing".into(),
        });
    }
    Ok(kept)
}

/// Joins the physical lines of a text into logical lines.
pub(crate) fn logical(text: &str) -> Result<Vec<Line>, Error> {
    let physical: Vec<&str> = text.lines().collect();
    let mut lines = Vec::new();
    let mut at = 0;
    while at < physical.len() {
        let raw = physical[at];
        if empty(raw) {
            at += 1;
            continue;
        }
        let indent = raw.len() - raw.trim_start_matches(' ').len();
        if raw[indent..].starts_with('\t') {
            return Err(Error {
                line: at + 1,
                message: "indentation is made of spaces, not tabs".into(),
            });
        }
        let mut state = Scan::default();
        let mut text = scan(&raw[indent..], &mut state, at + 1)?;
        let mut starts = vec![(0, at + 1)];
        at += 1;
        loop {
            let goes_on = if state.command {
                let last = text.rsplit('\n').next().unwrap_or(&text);
                if !last.ends_with('\\') && last.trim_end().ends_with('\\') {
                    return Err(Error {
                        line: at,
                        message: "spaces after `\\` at the end of a command line: remove them to continue the line, or quote them".into(),
                    });
                }
                text.ends_with('\\')
            } else if state.depth > 0 {
                true
            } else {
                let trimmed = text.trim_end();
                let after = GOING_ON.iter().any(|operator| trimmed.ends_with(operator));
                let next = physical[at..].iter().find(|line| !empty(line));
                let before = next.is_some_and(|next| {
                    let next_indent = next.len() - next.trim_start_matches(' ').len();
                    let next = next.trim_start();
                    next_indent > indent
                        && GOING_ON.iter().any(|operator| next.starts_with(operator))
                });
                after || before
            };
            if !goes_on {
                break;
            }
            // Lines with nothing to read are passed by, outside a command.
            while !state.command && at < physical.len() && empty(physical[at]) {
                let comment = physical[at].trim();
                if !comment.is_empty() {
                    state.comments.push(Comment {
                        line: at + 1,
                        text: comment.to_owned(),
                        alone: true,
                    });
                }
                at += 1;
            }
            let Some(next) = physical.get(at) else {
                if state.command {
                    return Err(Error {
                        line: at,
                        message: "a command line that ends with `\\` has nothing on the next line"
                            .into(),
                    });
                }
                if state.depth > 0 {
                    return Err(Error {
                        line: at,
                        message: "a bracket that is never closed".into(),
                    });
                }
                break;
            };
            if state.command && next.trim().is_empty() {
                return Err(Error {
                    line: at,
                    message: "a command line that ends with `\\` has nothing on the next line"
                        .into(),
                });
            }
            text.push('\n');
            starts.push((text.len(), at + 1));
            let piece = if state.command {
                next
            } else {
                next.trim_start()
            };
            text.push_str(&scan(piece, &mut state, at + 1)?);
            at += 1;
        }
        let text = text.trim_end().to_owned();
        lines.push(Line {
            indent,
            text,
            starts,
            comments: state.comments,
        });
    }
    Ok(lines)
}

/// A token of a logical line.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Token {
    /// A lowercase name: `open-pr`, `findings`.
    Name(String),
    /// A value's name, in capitals: `PR`, `MAX_ROUNDS`.
    Value(String),
    /// A type's name: `Pr`, `Text`.
    Type(String),
    /// `@ok`, `@fail`, `@exhausted`, `@timeout`, `@blocked`.
    Kind(Head),
    /// `@` alone.
    AnyKind,
    Number(i64),
    Text(String),
    Duration(Duration),
    /// `$`, and the rest of the line.
    Command(String),
    Data(Value),
    Arrow,
    Caret,
    Bar,
    Amp,
    Less,
    Greater,
    Comma,
    Colon,
    Equals,
    Dot,
    Star,
    Rest,
    Open,
    Close,
    OpenList,
    CloseList,
    Question,
    Bang,
    Use,
    As,
    TypeWord,
}

impl fmt::Display for Token {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        let shown = match self {
            Token::Name(name) | Token::Value(name) | Token::Type(name) => name.clone(),
            Token::Kind(head) => kind_name(head).to_owned(),
            Token::AnyKind => "@".into(),
            Token::Number(number) => number.to_string(),
            Token::Text(_) => "text".into(),
            Token::Duration(_) => "a length of time".into(),
            Token::Command(_) => "a command line".into(),
            Token::Data(_) => "data".into(),
            Token::Arrow => "->".into(),
            Token::Caret => "^".into(),
            Token::Bar => "|".into(),
            Token::Amp => "&".into(),
            Token::Less => "<".into(),
            Token::Greater => ">".into(),
            Token::Comma => ",".into(),
            Token::Colon => ":".into(),
            Token::Equals => "=".into(),
            Token::Dot => ".".into(),
            Token::Star => "*".into(),
            Token::Rest => "...".into(),
            Token::Open => "(".into(),
            Token::Close => ")".into(),
            Token::OpenList => "[".into(),
            Token::CloseList => "]".into(),
            Token::Question => "?".into(),
            Token::Bang => "!".into(),
            Token::Use => "use".into(),
            Token::As => "as".into(),
            Token::TypeWord => "type".into(),
        };
        write!(formatter, "`{shown}`")
    }
}

/// How a kind is written.
pub(crate) fn kind_name(head: &Head) -> &str {
    match head {
        Head::Ok => "@ok",
        Head::Fail => "@fail",
        Head::Exhausted => "@exhausted",
        Head::Timeout => "@timeout",
        Head::Blocked => "@blocked",
        Head::Named(name) => name,
    }
}

/// A token, with its physical line, and where it is written in the text of
/// its logical line.
pub(crate) struct Lexed {
    pub(crate) token: Token,
    pub(crate) line: usize,
    pub(crate) span: Range<usize>,
}

/// Cuts a logical line into tokens.
pub(crate) fn tokens(line: &Line) -> Result<Vec<Lexed>, Error> {
    let text = &line.text;
    let bytes = text.as_bytes();
    let mut tokens = Vec::new();
    let mut at = 0;
    let wrong = |offset: usize, message: String| Error {
        line: line.line_at(offset),
        message,
    };
    while at < bytes.len() {
        let character = text[at..].chars().next().expect("a character");
        let start = at;
        if character.is_whitespace() {
            at += character.len_utf8();
            continue;
        }
        let token = match character {
            '$' => {
                let command = text[at + 1..].trim();
                at = bytes.len();
                Token::Command(command.to_owned())
            }
            '{' => {
                let end = data_end(text, at)
                    .ok_or_else(|| wrong(at, "data whose braces are never closed".into()))?;
                let data = serde_json::from_str(&text[at..end])
                    .map_err(|error| wrong(at, format!("data that is not JSON: {error}")))?;
                at = end;
                Token::Data(data)
            }
            '"' => {
                let (read, end) = quoted(text, at).map_err(|message| wrong(at, message))?;
                at = end;
                Token::Text(read)
            }
            '@' => {
                let word: String = text[at + 1..]
                    .chars()
                    .take_while(|one| one.is_ascii_alphanumeric() || *one == '-' || *one == '_')
                    .collect();
                at += 1 + word.len();
                match word.as_str() {
                    "" => Token::AnyKind,
                    "ok" => Token::Kind(Head::Ok),
                    "fail" => Token::Kind(Head::Fail),
                    "exhausted" => Token::Kind(Head::Exhausted),
                    "timeout" => Token::Kind(Head::Timeout),
                    "blocked" => Token::Kind(Head::Blocked),
                    other => {
                        return Err(wrong(
                            start,
                            format!(
                                "`@{other}` is no kind: @ok, @fail, @exhausted, @timeout, @blocked or @"
                            ),
                        ));
                    }
                }
            }
            '-' if text[at..].starts_with("->") => {
                at += 2;
                Token::Arrow
            }
            '-' if text[at + 1..]
                .chars()
                .next()
                .is_some_and(|one| one.is_ascii_digit()) =>
            {
                let digits: String = text[at + 1..]
                    .chars()
                    .take_while(char::is_ascii_alphanumeric)
                    .collect();
                at += 1 + digits.len();
                if !digits.chars().all(|one| one.is_ascii_digit()) {
                    return Err(wrong(start, format!("`-{digits}` is not a whole number")));
                }
                let raw = format!("-{digits}");
                let number = raw
                    .parse::<i64>()
                    .map_err(|_| wrong(start, format!("`{raw}` is too small a number")))?;
                Token::Number(number)
            }
            '.' if text[at..].starts_with("...") => {
                at += 3;
                Token::Rest
            }
            '.' => {
                at += 1;
                Token::Dot
            }
            '^' => {
                at += 1;
                Token::Caret
            }
            '|' => {
                at += 1;
                Token::Bar
            }
            '&' => {
                at += 1;
                Token::Amp
            }
            '<' => {
                at += 1;
                Token::Less
            }
            '>' => {
                at += 1;
                Token::Greater
            }
            ',' => {
                at += 1;
                Token::Comma
            }
            ':' => {
                at += 1;
                Token::Colon
            }
            '=' => {
                at += 1;
                Token::Equals
            }
            '*' => {
                at += 1;
                Token::Star
            }
            '(' => {
                at += 1;
                Token::Open
            }
            ')' => {
                at += 1;
                Token::Close
            }
            '[' => {
                at += 1;
                Token::OpenList
            }
            ']' => {
                at += 1;
                Token::CloseList
            }
            '?' => {
                at += 1;
                Token::Question
            }
            '!' => {
                at += 1;
                Token::Bang
            }
            '0'..='9' => {
                let word: String = text[at..]
                    .chars()
                    .take_while(char::is_ascii_alphanumeric)
                    .collect();
                at += word.len();
                if word.chars().all(|one| one.is_ascii_digit()) {
                    let number = word
                        .parse()
                        .map_err(|_| wrong(start, format!("`{word}` is too large a number")))?;
                    Token::Number(number)
                } else {
                    let limit = humantime::parse_duration(&word).map_err(|_| {
                        wrong(
                            start,
                            format!("`{word}` is neither a number nor a length of time"),
                        )
                    })?;
                    Token::Duration(limit)
                }
            }
            'a'..='z' => {
                let word: String = text[at..]
                    .chars()
                    .take_while(|one| {
                        one.is_ascii_lowercase() || one.is_ascii_digit() || *one == '-'
                    })
                    .collect();
                at += word.len();
                if let Some(next) = text[at..].chars().next()
                    && (next.is_ascii_uppercase() || next == '_')
                {
                    return Err(wrong(
                        start,
                        format!(
                            "`{word}{next}…` mixes cases: a name is lowercase, a value's name capitals"
                        ),
                    ));
                }
                match word.as_str() {
                    "use" => Token::Use,
                    "as" => Token::As,
                    "type" => Token::TypeWord,
                    _ => Token::Name(word),
                }
            }
            'A'..='Z' => {
                let word: String = text[at..]
                    .chars()
                    .take_while(|one| one.is_ascii_alphanumeric() || *one == '_')
                    .collect();
                at += word.len();
                let lower = word.chars().any(|one| one.is_ascii_lowercase());
                if !lower {
                    Token::Value(word)
                } else if word.contains('_') {
                    return Err(wrong(
                        start,
                        format!("`{word}` mixes cases: a type is a capital, then lowercase"),
                    ));
                } else {
                    Token::Type(word)
                }
            }
            other => {
                return Err(wrong(start, format!("`{other}` has no meaning here")));
            }
        };
        tokens.push(Lexed {
            token,
            line: line.line_at(start),
            span: start..at,
        });
    }
    Ok(tokens)
}

/// Where the data that starts at an offset ends: after its closing brace.
fn data_end(text: &str, start: usize) -> Option<usize> {
    let mut depth = 0;
    let mut in_text = false;
    let mut escaped = false;
    for (offset, character) in text[start..].char_indices() {
        if in_text {
            match (escaped, character) {
                (true, _) => escaped = false,
                (false, '\\') => escaped = true,
                (false, '"') => in_text = false,
                _ => {}
            }
            continue;
        }
        match character {
            '"' => in_text = true,
            '{' | '[' => depth += 1,
            '}' | ']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(start + offset + 1);
                }
            }
            _ => {}
        }
    }
    None
}

/// Reads quoted text from an offset: what it says, and where it ends.
fn quoted(text: &str, start: usize) -> Result<(String, usize), String> {
    let mut read = String::new();
    let mut characters = text[start + 1..].char_indices();
    while let Some((offset, character)) = characters.next() {
        match character {
            '"' => return Ok((read, start + 1 + offset + 1)),
            '\\' => match characters.next() {
                Some((_, '"')) => read.push('"'),
                Some((_, '\\')) => read.push('\\'),
                Some((_, 'n')) => read.push('\n'),
                Some((_, other)) => {
                    return Err(format!(
                        "`\\{other}` in text: only `\\\"`, `\\\\` and `\\n` are written so"
                    ));
                }
                None => break,
            },
            '\n' => break,
            other => read.push(other),
        }
    }
    Err("text that does not end on its line: a `\"` is missing".into())
}

/// The tokens of one logical line, read one after the other.
struct Cursor {
    tokens: Vec<(Token, usize)>,
    at: usize,
    /// The physical line where the logical line ends, for what is missing.
    last: usize,
}

type Read<T> = Result<T, Error>;

impl Cursor {
    fn new(line: &Line) -> Read<Cursor> {
        let tokens: Vec<(Token, usize)> = tokens(line)?
            .into_iter()
            .map(|lexed| (lexed.token, lexed.line))
            .collect();
        let last = tokens.last().map_or(line.first_line(), |(_, line)| *line);
        Ok(Cursor {
            tokens,
            at: 0,
            last,
        })
    }

    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.at).map(|(token, _)| token)
    }

    fn peek_at(&self, ahead: usize) -> Option<&Token> {
        self.tokens.get(self.at + ahead).map(|(token, _)| token)
    }

    fn line(&self) -> usize {
        self.tokens
            .get(self.at)
            .map_or(self.last, |(_, line)| *line)
    }

    fn place(&self) -> Place {
        Place { line: self.line() }
    }

    fn next(&mut self) -> Option<Token> {
        let token = self.tokens.get(self.at).map(|(token, _)| token.clone());
        self.at += 1;
        token
    }

    fn done(&self) -> bool {
        self.at >= self.tokens.len()
    }

    fn wrong<T>(&self, message: impl Into<String>) -> Read<T> {
        Err(Error {
            line: self.line(),
            message: message.into(),
        })
    }

    /// What stands here, for a message.
    fn here(&self) -> String {
        match self.peek() {
            Some(token) => token.to_string(),
            None => "the end of the line".into(),
        }
    }

    /// Takes this token, or says what was expected.
    fn expect(&mut self, token: &Token, what: &str) -> Read<()> {
        if self.peek() == Some(token) {
            self.at += 1;
            Ok(())
        } else {
            self.wrong(format!(
                "{what} is expected, and {} stands here",
                self.here()
            ))
        }
    }

    /// Takes this token if it stands here.
    fn take(&mut self, token: &Token) -> bool {
        let here = self.peek() == Some(token);
        if here {
            self.at += 1;
        }
        here
    }

    fn end(&self) -> Read<()> {
        if self.done() {
            Ok(())
        } else {
            self.wrong(format!("{} is more than the line can say", self.here()))
        }
    }

    fn name(&mut self, what: &str) -> Read<String> {
        match self.peek() {
            Some(Token::Name(name)) => {
                let name = name.clone();
                self.at += 1;
                Ok(name)
            }
            _ => self.wrong(format!(
                "{what} is expected, and {} stands here",
                self.here()
            )),
        }
    }

    fn value_name(&mut self, what: &str) -> Read<String> {
        match self.peek() {
            Some(Token::Value(name)) => {
                let name = name.clone();
                self.at += 1;
                Ok(name)
            }
            _ => self.wrong(format!(
                "{what} is expected, and {} stands here",
                self.here()
            )),
        }
    }

    /// Whether a top-level token of this kind stands between here and the
    /// next top-level `,` or closing bracket.
    fn ahead_in_argument(&self, wanted: &Token) -> bool {
        let mut depth = 0usize;
        for (token, _) in &self.tokens[self.at..] {
            match token {
                Token::Open | Token::OpenList => depth += 1,
                Token::Close | Token::CloseList if depth == 0 => return false,
                Token::Close | Token::CloseList => depth -= 1,
                Token::Comma if depth == 0 => return false,
                token if depth == 0 && token == wanted => return true,
                _ => {}
            }
        }
        false
    }

    // Types.

    /// `A | B | …`, or one type alone.
    fn type_expression(&mut self) -> Read<TypeExpression> {
        let mut each = vec![self.type_term()?];
        while self.take(&Token::Bar) {
            each.push(self.type_term()?);
        }
        Ok(if each.len() == 1 {
            each.pop().expect("one type")
        } else {
            TypeExpression::Union(each)
        })
    }

    fn type_term(&mut self) -> Read<TypeExpression> {
        match self.next() {
            Some(Token::Type(name)) => Ok(match name.as_str() {
                "Text" => TypeExpression::Text,
                "Number" => TypeExpression::Number,
                _ => TypeExpression::Named(name),
            }),
            Some(Token::Kind(head)) => self.outcome_type(head),
            Some(Token::Name(name)) => self.outcome_type(Head::Named(name)),
            Some(Token::OpenList) => {
                let mut each = vec![self.type_expression()?];
                while self.take(&Token::Comma) {
                    each.push(self.type_expression()?);
                }
                self.expect(&Token::CloseList, "`]`")?;
                Ok(TypeExpression::List(each))
            }
            _ => {
                self.at -= 1;
                self.wrong(format!(
                    "a type is expected, and {} stands here",
                    self.here()
                ))
            }
        }
    }

    fn outcome_type(&mut self, head: Head) -> Read<TypeExpression> {
        if !self.take(&Token::Open) {
            return Ok(TypeExpression::Outcome { head, fields: None });
        }
        let mut fields = Vec::new();
        if !self.take(&Token::Close) {
            loop {
                fields.push(self.type_field()?);
                if self.take(&Token::Close) {
                    break;
                }
                self.expect(&Token::Comma, "`,` or `)`")?;
            }
        }
        Ok(TypeExpression::Outcome {
            head,
            fields: Some(fields),
        })
    }

    fn type_field(&mut self) -> Read<TypeField> {
        Ok(match self.peek() {
            Some(Token::Rest) => {
                self.at += 1;
                TypeField::Rest
            }
            Some(Token::Name(word)) => {
                let word = word.clone();
                self.at += 1;
                TypeField::Literal(Literal::Word(word))
            }
            Some(Token::Number(number)) => {
                let number = *number;
                self.at += 1;
                TypeField::Literal(Literal::Number(number))
            }
            Some(Token::Text(text)) => {
                let text = text.clone();
                self.at += 1;
                TypeField::Literal(Literal::Text(text))
            }
            _ => TypeField::Type(self.type_expression()?),
        })
    }

    // Headers and parameters.

    fn type_parameters(&mut self) -> Read<Vec<TypeParameter>> {
        let mut parameters = Vec::new();
        if !self.take(&Token::Less) {
            return Ok(parameters);
        }
        if self.take(&Token::Greater) {
            return self.wrong("a type parameter is expected inside `<…>`");
        }
        loop {
            let place = self.place();
            let name = match self.next() {
                Some(Token::Type(name)) => name,
                Some(Token::Value(name)) => {
                    return Err(Error {
                        line: place.line,
                        message: format!(
                            "{name} is a value's name: a type parameter starts with a capital and holds lowercase, as {}",
                            capitalized(&name)
                        ),
                    });
                }
                _ => {
                    self.at -= 1;
                    return self.wrong(format!(
                        "a type parameter is expected, and {} stands here",
                        self.here()
                    ));
                }
            };
            let bound = if self.take(&Token::Colon) {
                Some(self.type_expression()?)
            } else {
                None
            };
            parameters.push(TypeParameter { name, bound, place });
            if self.take(&Token::Greater) {
                return Ok(parameters);
            }
            self.expect(&Token::Comma, "`,` or `>`")?;
        }
    }

    fn parameters(&mut self) -> Read<Vec<Parameter>> {
        let mut parameters = Vec::new();
        if !self.take(&Token::Open) {
            return Ok(parameters);
        }
        if self.take(&Token::Close) {
            return Ok(parameters);
        }
        loop {
            parameters.push(self.parameter()?);
            if self.take(&Token::Close) {
                return Ok(parameters);
            }
            self.expect(&Token::Comma, "`,` or `)`")?;
        }
    }

    fn parameter(&mut self) -> Read<Parameter> {
        let place = self.place();
        match self.next() {
            Some(Token::Value(name)) => {
                let ty = if self.take(&Token::Colon) {
                    Some(self.type_expression()?)
                } else {
                    None
                };
                let default = if self.take(&Token::Equals) {
                    Some(self.given()?)
                } else {
                    None
                };
                Ok(Parameter::Value {
                    name,
                    ty,
                    default,
                    place,
                })
            }
            Some(Token::Name(name)) => {
                self.expect(&Token::Colon, "`:` and the type of the machine")?;
                let mut takes = Vec::new();
                if self.take(&Token::Open) {
                    if !self.take(&Token::Close) {
                        loop {
                            takes.push(self.type_term()?);
                            if self.take(&Token::Close) {
                                break;
                            }
                            self.expect(&Token::Comma, "`,` or `)`")?;
                        }
                    }
                    self.expect(&Token::Arrow, "`->` and the outcomes of the machine")?;
                }
                let ends = self.type_expression()?;
                let default = if self.take(&Token::Equals) {
                    Some(self.given()?)
                } else {
                    None
                };
                Ok(Parameter::Machine {
                    name,
                    takes,
                    ends,
                    default,
                    place,
                })
            }
            _ => {
                self.at -= 1;
                self.wrong(format!(
                    "a parameter is expected, and {} stands here",
                    self.here()
                ))
            }
        }
    }

    // Steps and terms.

    fn step(&mut self) -> Read<Step> {
        let step = match self.peek() {
            Some(Token::Command(command)) => {
                let command = command.clone();
                self.at += 1;
                if command.is_empty() {
                    return self.wrong("a `$` with no command line after it");
                }
                Step::Command(command)
            }
            Some(Token::Data(data)) => {
                let data = data.clone();
                self.at += 1;
                if !data.is_object() {
                    return self.wrong("data is a JSON object");
                }
                Step::Data(data)
            }
            Some(Token::OpenList) => {
                self.at += 1;
                let mut arguments = Vec::new();
                loop {
                    match self.next() {
                        Some(Token::Text(text)) => arguments.push(text),
                        _ => {
                            self.at -= 1;
                            return self.wrong(format!(
                                "an argument list holds quoted text only, and {} stands here",
                                self.here()
                            ));
                        }
                    }
                    if self.take(&Token::CloseList) {
                        break;
                    }
                    self.expect(&Token::Comma, "`,` or `]`")?;
                }
                Step::Arguments(arguments)
            }
            Some(Token::Question) => {
                self.at += 1;
                let about = match self.next() {
                    Some(Token::Text(text)) => Value::String(text),
                    Some(Token::Data(data)) if data.is_object() => data,
                    _ => {
                        self.at -= 1;
                        return self.wrong(format!(
                            "a wait says what it is about, as text or a JSON object, and {} stands here",
                            self.here()
                        ));
                    }
                };
                let limit = match self.peek() {
                    Some(Token::Duration(limit)) => {
                        let limit = *limit;
                        self.at += 1;
                        Some(Limit::Duration(limit))
                    }
                    Some(Token::Value(name)) => {
                        let name = name.clone();
                        self.at += 1;
                        Some(Limit::Value(name))
                    }
                    _ => None,
                };
                Step::Wait { about, limit }
            }
            Some(Token::Name(word))
                if word == "match"
                    && matches!(
                        self.peek_at(1),
                        Some(Token::Value(_) | Token::Text(_) | Token::Number(_) | Token::Type(_))
                    ) =>
            {
                self.at += 1;
                Step::Match(self.term()?)
            }
            _ => Step::Run(self.expression()?),
        };
        self.end()?;
        Ok(step)
    }

    /// `a & b`, `a, b`, or one term: what a state runs.
    fn expression(&mut self) -> Read<Term> {
        let first = self.branch()?;
        if self.peek() == Some(&Token::Amp) {
            let mut each = vec![first];
            while self.take(&Token::Amp) {
                each.push(self.branch()?);
            }
            return Ok(Term::Side(each));
        }
        if self.peek() == Some(&Token::Comma) {
            let mut each = vec![first];
            while self.take(&Token::Comma) {
                each.push(self.branch()?);
            }
            return Ok(Term::Sequence(each));
        }
        Ok(first)
    }

    /// `a & b`, or one term: an argument, whose commas belong to the call.
    fn given(&mut self) -> Read<Term> {
        let first = self.branch()?;
        if self.peek() != Some(&Token::Amp) {
            return Ok(first);
        }
        let mut each = vec![first];
        while self.take(&Token::Amp) {
            each.push(self.branch()?);
        }
        Ok(Term::Side(each))
    }

    /// One term, optionally followed by `for ITEM in LIST`,
    /// `each ITEM in LIST [with ACC = INIT]`, and/or `< Dep`.
    fn branch(&mut self) -> Read<Term> {
        let mut term = self.term()?;
        while let Some(Token::Name(word)) = self.peek()
            && (word == "for" || word == "each")
        {
            let is_each = word == "each";
            let kw = if is_each { "each" } else { "for" };
            let place = self.place();
            self.at += 1;
            let item = self.value_name(&format!("a value name in capitals after `{kw}`"))?;
            match self.peek() {
                Some(Token::Name(word)) if word == "in" => {
                    self.at += 1;
                }
                _ => {
                    return self.wrong(format!(
                        "expected `in` after `{kw} {item}`, and {} stands here",
                        self.here()
                    ));
                }
            }
            let list = self.term()?;
            if is_each {
                let with = if matches!(self.peek(), Some(Token::Name(word)) if word == "with") {
                    self.at += 1;
                    let acc = self.value_name("a value name in capitals after `with`")?;
                    self.expect(&Token::Equals, "`=`")?;
                    let init = self.term()?;
                    Some((acc, Box::new(init)))
                } else {
                    None
                };
                term = Term::Each {
                    body: Box::new(term),
                    item,
                    list: Box::new(list),
                    with,
                    place,
                };
            } else {
                term = Term::ForEach {
                    body: Box::new(term),
                    item,
                    list: Box::new(list),
                    place,
                };
            }
        }
        let place = self.place();
        if !self.take(&Token::Less) {
            return Ok(term);
        }
        let after = self.dep_term()?;
        Ok(Term::After {
            term: Box::new(term),
            after,
            place,
        })
    }

    fn dep_term(&mut self) -> Read<Dep> {
        let place = self.place();
        if self.take(&Token::Open) {
            if self.take(&Token::Close) {
                return Err(Error {
                    line: place.line,
                    message: "expected a predecessor name after `<`".into(),
                });
            }
            let first = self.dep_term()?;
            if self.take(&Token::Close) {
                return Ok(first);
            }
            if self.take(&Token::Comma) {
                let mut deps = vec![first, self.dep_term()?];
                while self.take(&Token::Comma) {
                    deps.push(self.dep_term()?);
                }
                if self.peek() == Some(&Token::Bar) {
                    return self.wrong("cannot mix `,` and `|` in `<`: group with parentheses");
                }
                self.expect(&Token::Close, "`,` or `)`")?;
                return Ok(Dep::All(deps));
            }
            if self.take(&Token::Bar) {
                let mut deps = vec![first, self.dep_term()?];
                while self.take(&Token::Bar) {
                    deps.push(self.dep_term()?);
                }
                if self.peek() == Some(&Token::Comma) {
                    return self.wrong("cannot mix `,` and `|` in `<`: group with parentheses");
                }
                self.expect(&Token::Close, "`|` or `)`")?;
                return Ok(Dep::Any(deps));
            }
            return self.wrong(format!(
                "expected `,`, `|` or `)` in `<`, and {} stands here",
                self.here()
            ));
        }
        let name = self.name("the name of a predecessor")?;
        let when = if self.take(&Token::Open) {
            if self.take(&Token::Close) {
                return Err(Error {
                    line: place.line,
                    message: format!("expected an outcome pattern inside `{name}(…)`"),
                });
            }
            let pats = self.alternatives()?;
            self.expect(&Token::Close, "`|` or `)`")?;
            for pat in &pats {
                if matches!(pat, Pattern::List { .. }) {
                    return Err(Error {
                        line: place.line,
                        message: "a dependency pattern matches an outcome, not a list".into(),
                    });
                }
            }
            pats
        } else {
            Vec::new()
        };
        Ok(Dep::Branch { name, when, place })
    }

    fn term(&mut self) -> Read<Term> {
        let place = self.place();
        match self.next() {
            Some(Token::Open) => {
                if self.take(&Token::Close) {
                    return Ok(Term::Unit);
                }
                let inner = self.expression()?;
                self.expect(&Token::Close, "`)`")?;
                Ok(inner)
            }
            Some(Token::Name(name)) => {
                if self.peek() == Some(&Token::Colon) {
                    if let Some(Token::Text(text)) = self.peek_at(1) {
                        let text = text.clone();
                        self.at += 2;
                        return Ok(Term::Item { name, text });
                    }
                    self.at += 1;
                    let term = self.term()?;
                    if matches!(term, Term::Labeled { .. }) {
                        return Err(Error {
                            line: place.line,
                            message: "a label cannot be placed on another label".into(),
                        });
                    }
                    return Ok(Term::Labeled {
                        label: name,
                        term: Box::new(term),
                        place,
                    });
                }
                let (module, name) = if self.take(&Token::Dot) {
                    (
                        Some(name),
                        self.name("the name of a machine of the module")?,
                    )
                } else {
                    (None, name)
                };
                let arguments = if self.peek() == Some(&Token::Open) {
                    Some(self.arguments()?)
                } else {
                    None
                };
                Ok(Term::Name {
                    module,
                    name,
                    arguments,
                    place,
                })
            }
            Some(Token::Value(name)) => {
                let field = if self.take(&Token::Dot) {
                    Some(self.name("the name of a field")?)
                } else {
                    None
                };
                Ok(Term::Value { name, field, place })
            }
            Some(Token::Type(ty)) => {
                if self.peek() != Some(&Token::Open) {
                    self.at -= 1;
                    return self.wrong(format!(
                        "`{ty}` is a type: a record is made with its fields, as `{ty}(…)`"
                    ));
                }
                let arguments = self.arguments()?;
                Ok(Term::Record {
                    ty,
                    arguments,
                    place,
                })
            }
            Some(Token::Text(text)) => Ok(Term::Text(text)),
            Some(Token::Number(number)) => Ok(Term::Number(number)),
            Some(Token::Duration(duration)) => {
                Ok(Term::Text(crate::print::written_duration(duration)))
            }
            _ => {
                self.at -= 1;
                self.wrong(format!("{} has no meaning here", self.here()))
            }
        }
    }

    /// `(…)`: the arguments of a call, then its new names.
    fn arguments(&mut self) -> Read<Vec<Argument>> {
        self.expect(&Token::Open, "`(`")?;
        let mut arguments = Vec::new();
        if self.take(&Token::Close) {
            return Ok(arguments);
        }
        loop {
            arguments.push(self.argument()?);
            if self.take(&Token::Close) {
                return Ok(arguments);
            }
            self.expect(&Token::Comma, "`,` or `)`")?;
        }
    }

    fn argument(&mut self) -> Read<Argument> {
        if self.ahead_in_argument(&Token::Arrow) {
            let patterns = self.alternatives()?;
            self.expect(&Token::Arrow, "`->`")?;
            let to = self.ending()?;
            return Ok(Argument::Rename(Rename { patterns, to }));
        }
        match (self.peek(), self.peek_at(1)) {
            (Some(Token::Value(name)), Some(Token::Equals)) => {
                let name = name.clone();
                self.at += 2;
                let given = self.given()?;
                Ok(Argument::Named { name, given })
            }
            (Some(Token::Name(name)), Some(Token::Equals)) => {
                let name = name.clone();
                self.at += 2;
                let given = self.given()?;
                Ok(Argument::Named { name, given })
            }
            (Some(Token::Name(name)), Some(Token::Open)) if self.written_ahead() => {
                let name = name.clone();
                self.at += 2;
                let mut parameters = Vec::new();
                if !self.take(&Token::Close) {
                    loop {
                        parameters.push(self.value_name("a parameter, in capitals")?);
                        if self.take(&Token::Close) {
                            break;
                        }
                        self.expect(&Token::Comma, "`,` or `)`")?;
                    }
                }
                self.expect(&Token::Equals, "`=`")?;
                let body = self.given()?;
                Ok(Argument::Written {
                    name,
                    parameters,
                    body,
                })
            }
            _ => Ok(Argument::Given(self.given()?)),
        }
    }

    /// Whether a name and parentheses here are followed by `=`: a machine
    /// written in place, and not a call.
    fn written_ahead(&self) -> bool {
        let mut depth = 0usize;
        for (offset, (token, _)) in self.tokens[self.at + 1..].iter().enumerate() {
            match token {
                Token::Open | Token::OpenList => depth += 1,
                Token::Close | Token::CloseList => {
                    depth -= 1;
                    if depth == 0 {
                        let after = self.tokens.get(self.at + 1 + offset + 1);
                        return matches!(after, Some((Token::Equals, _)));
                    }
                }
                _ => {}
            }
        }
        false
    }

    // Patterns, arms and ends.

    fn alternatives(&mut self) -> Read<Vec<Pattern>> {
        let mut each = vec![self.pattern()?];
        while self.take(&Token::Bar) {
            each.push(self.pattern()?);
        }
        Ok(each)
    }

    fn pattern(&mut self) -> Read<Pattern> {
        let pattern = match self.next() {
            Some(Token::Kind(head)) => {
                let fields = self.outcome_fields()?;
                Pattern::Outcome {
                    head,
                    fields,
                    bind: None,
                }
            }
            Some(Token::Name(name)) => {
                let fields = self.outcome_fields()?;
                Pattern::Outcome {
                    head: Head::Named(name),
                    fields,
                    bind: None,
                }
            }
            Some(Token::AnyKind) => Pattern::Kind { bind: None },
            Some(Token::Star) => Pattern::Anything { bind: None },
            Some(Token::OpenList) => {
                let mut fields = Vec::new();
                if !self.take(&Token::CloseList) {
                    loop {
                        fields.push(self.list_field()?);
                        if self.take(&Token::CloseList) {
                            break;
                        }
                        self.expect(&Token::Comma, "`,` or `]`")?;
                    }
                }
                Pattern::List { fields, bind: None }
            }
            Some(Token::Text(text)) => Pattern::Literal {
                value: Literal::Text(text),
                bind: None,
            },
            Some(Token::Number(number)) => Pattern::Literal {
                value: Literal::Number(number),
                bind: None,
            },
            Some(Token::Value(name)) => {
                let ty = if self.take(&Token::Colon) {
                    Some(self.type_term()?)
                } else {
                    None
                };
                Pattern::Bind { name, ty }
            }
            _ => {
                self.at -= 1;
                return self.wrong(format!(
                    "a pattern is expected, and {} stands here",
                    self.here()
                ));
            }
        };
        if !self.take(&Token::As) {
            return Ok(pattern);
        }
        if matches!(pattern, Pattern::Bind { .. }) {
            return self.wrong("`as` cannot follow a binding name");
        }
        let name = self.value_name("a name in capitals after `as`")?;
        Ok(match pattern {
            Pattern::Outcome { head, fields, .. } => Pattern::Outcome {
                head,
                fields,
                bind: Some(name),
            },
            Pattern::Kind { .. } => Pattern::Kind { bind: Some(name) },
            Pattern::Anything { .. } => Pattern::Anything { bind: Some(name) },
            Pattern::List { fields, .. } => Pattern::List {
                fields,
                bind: Some(name),
            },
            Pattern::Literal { value, .. } => Pattern::Literal {
                value,
                bind: Some(name),
            },
            Pattern::Bind { .. } => unreachable!("handled above"),
        })
    }

    /// The values of an outcome in a pattern, if it has parentheses.
    fn outcome_fields(&mut self) -> Read<Option<Vec<PatternField>>> {
        if !self.take(&Token::Open) {
            return Ok(None);
        }
        let mut fields = Vec::new();
        if !self.take(&Token::Close) {
            loop {
                fields.push(self.outcome_field()?);
                if self.take(&Token::Close) {
                    break;
                }
                self.expect(&Token::Comma, "`,` or `)`")?;
            }
        }
        Ok(Some(fields))
    }

    /// A value of an outcome in a pattern: a lowercase word is a literal.
    fn outcome_field(&mut self) -> Read<PatternField> {
        match self.peek() {
            Some(Token::Name(word)) => {
                let word = word.clone();
                self.at += 1;
                Ok(PatternField::Literal(Literal::Word(word)))
            }
            Some(Token::Kind(_) | Token::AnyKind | Token::OpenList) => {
                Ok(PatternField::Pattern(self.pattern()?))
            }
            _ => self.common_field(),
        }
    }

    /// An element of a list in a pattern: a lowercase word is an outcome.
    fn list_field(&mut self) -> Read<PatternField> {
        match self.peek() {
            Some(Token::Name(_) | Token::Kind(_) | Token::AnyKind | Token::OpenList) => {
                Ok(PatternField::Pattern(self.pattern()?))
            }
            Some(Token::Star) if self.peek_at(1) == Some(&Token::As) => {
                Ok(PatternField::Pattern(self.pattern()?))
            }
            _ => self.common_field(),
        }
    }

    fn common_field(&mut self) -> Read<PatternField> {
        match self.next() {
            Some(Token::Rest) => Ok(PatternField::Rest),
            Some(Token::Star) => Ok(PatternField::Any),
            Some(Token::Number(number)) => Ok(PatternField::Literal(Literal::Number(number))),
            Some(Token::Text(text)) => Ok(PatternField::Literal(Literal::Text(text))),
            Some(Token::Value(name)) => {
                let ty = if self.take(&Token::Colon) {
                    Some(self.type_term()?)
                } else {
                    None
                };
                Ok(PatternField::Bind { name, ty })
            }
            _ => {
                self.at -= 1;
                self.wrong(format!(
                    "a value of a pattern is expected, and {} stands here",
                    self.here()
                ))
            }
        }
    }

    /// The outcome after `^`, or of a new name.
    fn ending(&mut self) -> Read<Ending> {
        let head = match self.next() {
            Some(Token::Kind(head)) => head,
            Some(Token::Name(name)) => Head::Named(name),
            Some(Token::Value(name)) => return Ok(Ending::Value(name)),
            _ => {
                self.at -= 1;
                return self.wrong(format!(
                    "an outcome is expected, and {} stands here",
                    self.here()
                ));
            }
        };
        let mut values = Vec::new();
        if self.take(&Token::Open) && !self.take(&Token::Close) {
            loop {
                values.push(self.term()?);
                if self.take(&Token::Close) {
                    break;
                }
                self.expect(&Token::Comma, "`,` or `)`")?;
            }
        }
        Ok(Ending::Outcome { head, values })
    }

    fn arm(&mut self) -> Read<Arm> {
        let place = self.place();
        let early = self.take(&Token::Bang);
        let patterns = self.alternatives()?;
        self.expect(&Token::Arrow, "`->` and where the arm leads")?;
        let target = if self.peek() == Some(&Token::Caret) {
            let mut levels = 0;
            while self.take(&Token::Caret) {
                levels += 1;
            }
            let ending = if self.done() {
                None
            } else {
                Some(self.ending()?)
            };
            Target::End { levels, ending }
        } else {
            let name = self.name("a state, or `^` and an end")?;
            let arguments = if self.peek() == Some(&Token::Open) {
                self.arguments()?
            } else {
                Vec::new()
            };
            Target::State { name, arguments }
        };
        self.end()?;
        Ok(Arm {
            early,
            patterns,
            target,
            place,
        })
    }

    /// Whether the line is a state: a name, its parameters and cap if any,
    /// then `:`.
    fn is_state(&self) -> bool {
        let mut at = self.at;
        if !matches!(self.tokens.get(at), Some((Token::Name(_), _))) {
            return false;
        }
        at += 1;
        for (open, close) in [
            (Token::Open, Token::Close),
            (Token::OpenList, Token::CloseList),
        ] {
            if self.tokens.get(at).map(|(token, _)| token) != Some(&open) {
                continue;
            }
            let mut depth = 0usize;
            while let Some((token, _)) = self.tokens.get(at) {
                at += 1;
                if *token == open {
                    depth += 1;
                } else if *token == close {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
            }
        }
        if matches!(
            self.tokens.get(at),
            Some((Token::Duration(_) | Token::Value(_), _))
        ) {
            at += 1;
        }
        matches!(self.tokens.get(at), Some((Token::Colon, _)))
    }
}

/// The logical lines of a file, read one after the other.
struct Reading<'a> {
    lines: &'a [Line],
    at: usize,
}

impl Reading<'_> {
    fn module(&mut self) -> Read<Module> {
        let mut module = Module::default();
        while let Some(line) = self.lines.get(self.at) {
            let cursor = Cursor::new(line)?;
            if cursor.peek() != Some(&Token::Use) {
                break;
            }
            module.uses.push(self.import(cursor)?);
            self.at += 1;
        }
        while let Some(line) = self.lines.get(self.at) {
            let cursor = Cursor::new(line)?;
            if line.indent != 0 {
                return cursor.wrong("this line is indented, under no machine");
            }
            match cursor.peek() {
                Some(Token::Use) => return cursor.wrong("imports come first, before definitions"),
                Some(Token::TypeWord) => {
                    module
                        .definitions
                        .push(Definition::Type(self.type_definition(cursor)?));
                    self.at += 1;
                }
                _ => {
                    let machine = self.machine(0)?;
                    module.definitions.push(Definition::Machine(machine));
                }
            }
        }
        Ok(module)
    }

    fn import(&self, mut cursor: Cursor) -> Read<Use> {
        let place = cursor.place();
        cursor.expect(&Token::Use, "`use`")?;
        let mut dots = 0;
        loop {
            if cursor.take(&Token::Dot) {
                dots += 1;
            } else if cursor.take(&Token::Rest) {
                dots += 3;
            } else {
                break;
            }
        }
        let mut parts = vec![cursor.name("the name of a module")?];
        while cursor.take(&Token::Dot) {
            parts.push(cursor.name("the name of a module")?);
        }
        let alias = if cursor.take(&Token::As) {
            Some(cursor.name("the name the module takes")?)
        } else {
            None
        };
        let mut names = Vec::new();
        if cursor.take(&Token::Colon) {
            loop {
                let place = cursor.place();
                let (name, alias) = match cursor.next() {
                    Some(Token::Name(name)) => {
                        let alias = if cursor.take(&Token::As) {
                            Some(cursor.name("the name the machine takes")?)
                        } else {
                            None
                        };
                        (name, alias)
                    }
                    Some(Token::Type(name)) => {
                        let alias = if cursor.take(&Token::As) {
                            match cursor.next() {
                                Some(Token::Type(alias)) => Some(alias),
                                _ => return cursor.wrong("a type takes a type's name, as `Pull`"),
                            }
                        } else {
                            None
                        };
                        (name, alias)
                    }
                    _ => {
                        return cursor.wrong("a machine or a type to import is expected");
                    }
                };
                names.push(Imported { name, alias, place });
                if !cursor.take(&Token::Comma) {
                    break;
                }
            }
        }
        cursor.end()?;
        if alias.is_some() && !names.is_empty() {
            return Err(Error {
                line: place.line,
                message: "a module is imported whole, with `as`, or by its names, not both".into(),
            });
        }
        Ok(Use {
            path: ModulePath { dots, parts },
            alias,
            names,
            place,
        })
    }

    fn type_definition(&self, mut cursor: Cursor) -> Read<TypeDefinition> {
        let place = cursor.place();
        cursor.expect(&Token::TypeWord, "`type`")?;
        let name = match cursor.next() {
            Some(Token::Type(name)) => name,
            Some(Token::Value(name)) => {
                return Err(Error {
                    line: place.line,
                    message: format!(
                        "{name} is a value's name: a type starts with a capital and holds lowercase, as {}",
                        capitalized(&name)
                    ),
                });
            }
            _ => return cursor.wrong("the name of a type is expected"),
        };
        cursor.expect(&Token::Equals, "`=`")?;
        let is_record = cursor.peek() == Some(&Token::Open)
            && matches!(cursor.peek_at(1), Some(Token::Name(_)))
            && cursor.peek_at(2) == Some(&Token::Colon);
        let body = if is_record {
            cursor.expect(&Token::Open, "`(`")?;
            let mut fields = Vec::new();
            loop {
                let name = cursor.name("the name of a field")?;
                cursor.expect(&Token::Colon, "`:` and the type of the field")?;
                let ty = cursor.type_term()?;
                fields.push(Field { name, ty });
                if cursor.take(&Token::Close) {
                    break;
                }
                cursor.expect(&Token::Comma, "`,` or `)`")?;
            }
            TypeBody::Record(fields)
        } else {
            TypeBody::Outcomes(cursor.type_expression()?)
        };
        cursor.end()?;
        Ok(TypeDefinition { name, body, place })
    }

    /// A machine whose header is the current line, at this indentation, and
    /// the lines under it.
    fn machine(&mut self, indent: usize) -> Read<MachineDefinition> {
        let line = &self.lines[self.at];
        let mut cursor = Cursor::new(line)?;
        let place = cursor.place();
        let name = cursor.name("the name of a machine")?;
        let type_parameters = cursor.type_parameters()?;
        let parameters = cursor.parameters()?;
        let ends = if cursor.take(&Token::Arrow) {
            Some(cursor.type_expression()?)
        } else {
            None
        };
        self.at += 1;
        if cursor.take(&Token::Equals) {
            let step = cursor.step()?;
            if self
                .lines
                .get(self.at)
                .is_some_and(|next| next.indent > indent)
            {
                return Err(Error {
                    line: self.lines[self.at].first_line(),
                    message: format!("`{name}` is a machine of one step, with nothing under it"),
                });
            }
            return Ok(MachineDefinition {
                name,
                type_parameters,
                parameters,
                ends,
                body: Body::Step(step),
                place,
            });
        }
        cursor.end()?;
        let Some(first) = self.lines.get(self.at).filter(|next| next.indent > indent) else {
            return Err(Error {
                line: place.line,
                message: format!("`{name}` has neither `=` and a step, nor states under it"),
            });
        };
        let level = first.indent;
        let mut states = States {
            shared: Vec::new(),
            states: Vec::new(),
            inner: Vec::new(),
        };
        while let Some(line) = self.lines.get(self.at).filter(|line| line.indent == level) {
            let mut cursor = Cursor::new(line)?;
            if cursor.is_state() {
                break;
            }
            states.shared.push(cursor.arm()?);
            self.at += 1;
        }
        while let Some(line) = self.lines.get(self.at).filter(|line| line.indent == level) {
            let cursor = Cursor::new(line)?;
            if !cursor.is_state() {
                break;
            }
            states.states.push(self.state(cursor, level)?);
        }
        if states.states.is_empty() {
            let line = self.lines.get(self.at).map_or(place.line, Line::first_line);
            return Err(Error {
                line,
                message: format!("`{name}` has no state: a state is a name, `:` and a step"),
            });
        }
        while let Some(line) = self.lines.get(self.at).filter(|line| line.indent == level) {
            let cursor = Cursor::new(line)?;
            if matches!(
                cursor.peek(),
                Some(Token::Kind(_) | Token::AnyKind | Token::Star | Token::OpenList | Token::Bang)
            ) {
                return cursor.wrong(
                    "an arm at the indent of the states, after them: shared arms come before the first state",
                );
            }
            states.inner.push(self.machine(level)?);
        }
        if let Some(line) = self.lines.get(self.at)
            && line.indent > indent
        {
            return Err(Error {
                line: line.first_line(),
                message: "this line is indented as nothing above it".into(),
            });
        }
        Ok(MachineDefinition {
            name,
            type_parameters,
            parameters,
            ends,
            body: Body::States(states),
            place,
        })
    }

    /// A state whose line the cursor reads, and its arms, under it.
    fn state(&mut self, mut cursor: Cursor, level: usize) -> Read<StateDefinition> {
        let place = cursor.place();
        let name = cursor.name("the name of a state")?;
        let parameters = cursor.parameters()?;
        if let Some(Parameter::Machine { name, place, .. }) = parameters
            .iter()
            .find(|parameter| matches!(parameter, Parameter::Machine { .. }))
        {
            return Err(Error {
                line: place.line,
                message: format!("a state takes values only, and `{name}` is a machine"),
            });
        }
        let cap = if cursor.take(&Token::OpenList) {
            let cap = match cursor.next() {
                Some(Token::Number(number)) => {
                    Cap::Number(u64::try_from(number).map_err(|_| Error {
                        line: place.line,
                        message: "a cap is a whole number".into(),
                    })?)
                }
                Some(Token::Value(name)) => Cap::Value(name),
                _ => return cursor.wrong("a cap is a number, or a parameter of the machine"),
            };
            cursor.expect(&Token::CloseList, "`]`")?;
            Some(cap)
        } else {
            None
        };
        let limit = match cursor.peek() {
            Some(Token::Duration(duration)) => {
                let duration = *duration;
                cursor.at += 1;
                Some(Limit::Duration(duration))
            }
            Some(Token::Value(name)) => {
                let name = name.clone();
                cursor.at += 1;
                Some(Limit::Value(name))
            }
            _ => None,
        };
        cursor.expect(&Token::Colon, "`:`")?;
        let step = cursor.step()?;
        self.at += 1;
        let mut arms = Vec::new();
        while let Some(line) = self.lines.get(self.at).filter(|line| line.indent > level) {
            let mut cursor = Cursor::new(line)?;
            arms.push(cursor.arm()?);
            self.at += 1;
        }
        Ok(StateDefinition {
            name,
            parameters,
            cap,
            limit,
            step,
            arms,
            place,
        })
    }
}

/// A name in capitals, as a type would be named.
fn capitalized(name: &str) -> String {
    let mut characters = name.chars();
    let first = characters.next().map(|first| first.to_string());
    first.unwrap_or_default() + &characters.as_str().to_lowercase()
}
