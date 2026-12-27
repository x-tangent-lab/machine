//! Values during a run: what outcomes carry and states are given, the
//! patterns that arms match them against, and the expressions that make
//! new values from those a state sees and an arm took.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::syntax::Head;

/// A value: text, a number, a list, a record, or an outcome with the values
/// it carries.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Val {
    Text(String),
    Number(i64),
    List(Vec<Val>),
    Record {
        ty: String,
        fields: BTreeMap<String, Val>,
    },
    Outcome {
        head: Head,
        values: Vec<Val>,
    },
}

impl Val {
    /// An outcome with these values.
    pub fn outcome(head: Head, values: Vec<Val>) -> Val {
        Val::Outcome { head, values }
    }

    /// `@ok`, with no value.
    pub fn ok() -> Val {
        Val::outcome(Head::Ok, Vec::new())
    }

    /// `@fail`, with no value.
    pub fn fail() -> Val {
        Val::outcome(Head::Fail, Vec::new())
    }

    /// The value as JSON: an outcome as `{"kind": "@fail", "values": […]}`,
    /// a record as `{"record": "Pr", "fields": {…}}`.
    pub fn to_json(&self) -> Value {
        match self {
            Val::Text(text) => Value::String(text.clone()),
            Val::Number(number) => Value::Number((*number).into()),
            Val::List(list) => Value::Array(list.iter().map(Val::to_json).collect()),
            Val::Record { ty, fields } => {
                let fields: Map<String, Value> = fields
                    .iter()
                    .map(|(name, value)| (name.clone(), value.to_json()))
                    .collect();
                serde_json::json!({ "record": ty, "fields": fields })
            }
            Val::Outcome { head, values } => serde_json::json!({
                "kind": head_name(head),
                "values": values.iter().map(Val::to_json).collect::<Vec<_>>(),
            }),
        }
    }

    /// The value as native JSON for `Work::Data` and `Wait.about`: records
    /// serialize as plain objects of their fields (matching
    /// `Reading::read_json`), numbers as JSON numbers, and lists as JSON arrays.
    pub fn to_data_json(&self) -> Value {
        match self {
            Val::Text(text) => Value::String(text.clone()),
            Val::Number(number) => Value::Number((*number).into()),
            Val::List(list) => Value::Array(list.iter().map(Val::to_data_json).collect()),
            Val::Record { fields, .. } => Value::Object(
                fields
                    .iter()
                    .map(|(name, value)| (name.clone(), value.to_data_json()))
                    .collect(),
            ),
            Val::Outcome { head, values } => serde_json::json!({
                "kind": head_name(head),
                "values": values.iter().map(Val::to_data_json).collect::<Vec<_>>(),
            }),
        }
    }

    /// Reads a value from the JSON that [`Val::to_json`] writes.
    pub fn from_json(json: &Value) -> Result<Val, String> {
        Ok(match json {
            Value::String(text) => Val::Text(text.clone()),
            Value::Number(number) => Val::Number(
                number
                    .as_i64()
                    .ok_or_else(|| format!("{number} is no whole number"))?,
            ),
            Value::Array(list) => {
                Val::List(list.iter().map(Val::from_json).collect::<Result<_, _>>()?)
            }
            Value::Object(object) => {
                if let (Some(Value::String(kind)), Some(Value::Array(values))) =
                    (object.get("kind"), object.get("values"))
                {
                    let values = values
                        .iter()
                        .map(Val::from_json)
                        .collect::<Result<_, _>>()?;
                    Val::Outcome {
                        head: head_of(kind)?,
                        values,
                    }
                } else if let (Some(Value::String(ty)), Some(Value::Object(fields))) =
                    (object.get("record"), object.get("fields"))
                {
                    let fields = fields
                        .iter()
                        .map(|(name, value)| Ok((name.clone(), Val::from_json(value)?)))
                        .collect::<Result<_, String>>()?;
                    Val::Record {
                        ty: ty.clone(),
                        fields,
                    }
                } else {
                    return Err(format!("{json} is neither an outcome nor a record"));
                }
            }
            other => return Err(format!("{other} is no value")),
        })
    }

    /// The value as text, filled into a command or text: text as it is, a
    /// number in decimal, a list one element a line.
    pub fn text(&self) -> String {
        match self {
            Val::Text(text) => text.clone(),
            Val::Number(number) => number.to_string(),
            Val::List(list) => list.iter().map(Val::text).collect::<Vec<_>>().join("\n"),
            other => other.to_json().to_string(),
        }
    }
}

impl fmt::Display for Val {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Val::Text(text) if crate::types::is_word(text) => write!(formatter, "{text}"),
            Val::Text(text) => write!(formatter, "{}", Value::String(text.clone())),
            Val::Number(number) => write!(formatter, "{number}"),
            Val::List(list) => {
                let each: Vec<String> = list.iter().map(Val::to_string).collect();
                write!(formatter, "[{}]", each.join(", "))
            }
            Val::Record { ty, fields } => {
                let each: Vec<String> = fields
                    .iter()
                    .map(|(name, value)| format!("{name} = {value}"))
                    .collect();
                write!(formatter, "{ty}({})", each.join(", "))
            }
            Val::Outcome { head, values } if values.is_empty() => {
                write!(formatter, "{}", head_name(head))
            }
            Val::Outcome { head, values } => {
                let each: Vec<String> = values.iter().map(Val::to_string).collect();
                write!(formatter, "{}({})", head_name(head), each.join(", "))
            }
        }
    }
}

impl Serialize for Val {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_json().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Val {
    fn deserialize<D: Deserializer<'de>>(data: D) -> Result<Val, D::Error> {
        Val::from_json(&Value::deserialize(data)?).map_err(D::Error::custom)
    }
}

/// How a head is written.
pub fn head_name(head: &Head) -> &str {
    match head {
        Head::Ok => "@ok",
        Head::Fail => "@fail",
        Head::Exhausted => "@exhausted",
        Head::Timeout => "@timeout",
        Head::Blocked => "@blocked",
        Head::Named(name) => name,
    }
}

/// The head that is written so.
pub fn head_of(written: &str) -> Result<Head, String> {
    Ok(match written {
        "@ok" => Head::Ok,
        "@fail" => Head::Fail,
        "@exhausted" => Head::Exhausted,
        "@timeout" => Head::Timeout,
        "@blocked" => Head::Blocked,
        name if !name.starts_with('@') && !name.is_empty() => Head::Named(name.to_owned()),
        other => return Err(format!("`{other}` is no kind")),
    })
}

impl Serialize for Head {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(head_name(self))
    }
}

impl<'de> Deserialize<'de> for Head {
    fn deserialize<D: Deserializer<'de>>(data: D) -> Result<Head, D::Error> {
        head_of(&String::deserialize(data)?).map_err(D::Error::custom)
    }
}

/// Whether an outcome of this head is under that one: `@fail` takes
/// `@exhausted`, `@timeout` and `@blocked` too.
pub fn under(head: &Head, pattern: &Head) -> bool {
    head == pattern
        || (*pattern == Head::Fail
            && matches!(head, Head::Exhausted | Head::Timeout | Head::Blocked))
}

/// A type a value is read as, or checked against, during a run: text that a
/// typed name takes is read as JSON when the type is not text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum Reading {
    Text,
    Number,
    List(Box<Reading>),
    Record {
        ty: String,
        fields: Vec<(String, Reading)>,
    },
    /// Anything: what a value of a type that only check knows is.
    Any,
}

impl Reading {
    /// The value read as this type, or none when it does not fit.
    pub fn read(&self, value: &Val) -> Option<Val> {
        match (self, value) {
            (Reading::Any, value) => Some(value.clone()),
            (Reading::Text, Val::Text(_)) => Some(value.clone()),
            (_, Val::Text(text)) => {
                let json: Value = serde_json::from_str(text).ok()?;
                self.read_json(&json)
            }
            (Reading::Number, Val::Number(_)) => Some(value.clone()),
            (Reading::List(each), Val::List(list)) => {
                let list = list.iter().map(|value| each.read(value));
                Some(Val::List(list.collect::<Option<_>>()?))
            }
            (
                Reading::Record { ty, fields },
                Val::Record {
                    ty: theirs,
                    fields: their_fields,
                },
            ) => {
                if ty != theirs {
                    return None;
                }
                let mut read = BTreeMap::new();
                for (name, reading) in fields {
                    read.insert(name.clone(), reading.read(their_fields.get(name)?)?);
                }
                Some(Val::Record {
                    ty: ty.clone(),
                    fields: read,
                })
            }
            _ => None,
        }
    }

    /// A value of JSON read as this type.
    fn read_json(&self, json: &Value) -> Option<Val> {
        match (self, json) {
            (Reading::Any, json) => Val::from_json(json).ok(),
            (Reading::Text, Value::String(text)) => Some(Val::Text(text.clone())),
            (Reading::Number, Value::Number(number)) => number.as_i64().map(Val::Number),
            (Reading::List(each), Value::Array(list)) => {
                let list = list.iter().map(|json| each.read_json(json));
                Some(Val::List(list.collect::<Option<_>>()?))
            }
            (Reading::Record { ty, fields }, Value::Object(object)) => {
                let mut read = BTreeMap::new();
                for (name, reading) in fields {
                    read.insert(name.clone(), reading.read_json(object.get(name)?)?);
                }
                Some(Val::Record {
                    ty: ty.clone(),
                    fields: read,
                })
            }
            _ => None,
        }
    }
}

/// A pattern, as a run matches it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum Pat {
    Outcome {
        head: Head,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fields: Option<Vec<PatField>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bind: Option<String>,
    },
    Kind {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bind: Option<String>,
    },
    Anything {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bind: Option<String>,
    },
    List {
        fields: Vec<PatField>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bind: Option<String>,
    },
    Literal {
        value: Val,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bind: Option<String>,
    },
    Bind {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reading: Option<Reading>,
    },
}

/// One place of a pattern, as a run matches it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum PatField {
    Literal(Val),
    Bind {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reading: Option<Reading>,
    },
    Any,
    Rest,
    Pattern(Pat),
}

/// The values a pattern took, by their names.
pub type Bindings = BTreeMap<String, Val>;

impl Pat {
    /// Whether the value matches, and what the pattern took if it does.
    pub fn matches(&self, value: &Val) -> Option<Bindings> {
        let mut taken = Bindings::new();
        self.take(value, &mut taken).then_some(taken)
    }

    fn take(&self, value: &Val, taken: &mut Bindings) -> bool {
        let (fits, bind) = match self {
            Pat::Anything { bind } => (true, bind),
            Pat::Kind { bind } => (
                matches!(value, Val::Outcome { head, .. } if !matches!(head, Head::Named(_))),
                bind,
            ),
            Pat::Outcome { head, fields, bind } => {
                let fits = match value {
                    Val::Outcome {
                        head: theirs,
                        values,
                    } if under(theirs, head) => match fields {
                        None => true,
                        Some(fields) => take_fields(fields, values, taken),
                    },
                    _ => false,
                };
                (fits, bind)
            }
            Pat::List { fields, bind } => {
                let fits = match value {
                    Val::List(list) => take_list(fields, list, taken),
                    _ => false,
                };
                (fits, bind)
            }
            Pat::Literal {
                value: literal,
                bind,
            } => (literal == value, bind),
            Pat::Bind { name, reading } => {
                let read = match reading {
                    Some(reading) => reading.read(value),
                    None => Some(value.clone()),
                };
                if let Some(read) = read {
                    taken.insert(name.clone(), read);
                    return true;
                }
                return false;
            }
        };
        if fits && let Some(name) = bind {
            taken.insert(name.clone(), value.clone());
        }
        fits
    }

    /// Matches this pattern against a partial list of branch outcomes where
    /// `None` represents an unfinished branch (`Pending` or `Active`).
    /// `...` skips unfinished branches, while every concrete field requires a
    /// finished branch. Whole-list bindings are never produced.
    pub fn matches_partial(&self, list: &[Option<Val>]) -> Option<Bindings> {
        let Pat::List { fields, bind: None } = self else {
            return None;
        };
        let mut taken = Bindings::new();
        if let [PatField::Rest, found, PatField::Rest] = fields.as_slice() {
            for slot in list {
                let Some(value) = slot else { continue };
                let mut tried = Bindings::new();
                if take_field(found, value, &mut tried) {
                    taken.extend(tried);
                    return Some(taken);
                }
            }
            return None;
        }
        let aligned = crate::types::align(fields, list.len())?;
        for (field, at) in fields.iter().zip(&aligned) {
            let Some(index) = *at else { continue };
            let Some(value) = &list[index] else {
                return None;
            };
            if !take_field(field, value, &mut taken) {
                return None;
            }
        }
        Some(taken)
    }

    /// The names the pattern takes, in their order.
    pub fn names(&self) -> BTreeSet<String> {
        let mut names = BTreeSet::new();
        self.collect_names(&mut names);
        names
    }

    fn collect_names(&self, names: &mut BTreeSet<String>) {
        let (fields, bind) = match self {
            Pat::Outcome { fields, bind, .. } => (fields.as_deref().unwrap_or_default(), bind),
            Pat::List { fields, bind } => (fields.as_slice(), bind),
            Pat::Kind { bind } | Pat::Anything { bind } | Pat::Literal { bind, .. } => {
                (&[][..], bind)
            }
            Pat::Bind { name, .. } => {
                names.insert(name.clone());
                return;
            }
        };
        names.extend(bind.clone());
        for field in fields {
            match field {
                PatField::Bind { name, .. } => {
                    names.insert(name.clone());
                }
                PatField::Pattern(pattern) => pattern.collect_names(names),
                _ => {}
            }
        }
    }
}

/// Matches the values of an outcome, with at most one `...` among the
/// fields.
fn take_fields(fields: &[PatField], values: &[Val], taken: &mut Bindings) -> bool {
    let rest = fields.iter().position(|field| *field == PatField::Rest);
    let Some(rest) = rest else {
        return fields.len() == values.len()
            && fields
                .iter()
                .zip(values)
                .all(|(field, value)| take_field(field, value, taken));
    };
    let (before, after) = (&fields[..rest], &fields[rest + 1..]);
    if before.len() + after.len() > values.len() {
        return false;
    }
    let tail = &values[values.len() - after.len()..];
    before
        .iter()
        .zip(values)
        .all(|(field, value)| take_field(field, value, taken))
        && after
            .iter()
            .zip(tail)
            .all(|(field, value)| take_field(field, value, taken))
}

/// Matches a list: by position, with one `...`, or `[..., P, ...]`, which
/// takes the first element that matches.
fn take_list(fields: &[PatField], list: &[Val], taken: &mut Bindings) -> bool {
    if let [PatField::Rest, found, PatField::Rest] = fields {
        return list.iter().any(|value| {
            let mut tried = Bindings::new();
            let fits = take_field(found, value, &mut tried);
            if fits {
                taken.extend(tried);
            }
            fits
        });
    }
    take_fields(fields, list, taken)
}

fn take_field(field: &PatField, value: &Val, taken: &mut Bindings) -> bool {
    match field {
        PatField::Literal(literal) => literal == value,
        PatField::Any => true,
        PatField::Rest => true,
        PatField::Bind { name, reading } => {
            let read = match reading {
                Some(reading) => reading.read(value),
                None => Some(value.clone()),
            };
            match read {
                Some(read) => {
                    taken.insert(name.clone(), read);
                    true
                }
                None => false,
            }
        }
        PatField::Pattern(pattern) => pattern.take(value, taken),
    }
}

/// An expression that makes a value during a run, from the values a state
/// sees and those an arm took.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum Expr {
    /// A value known when the file loads.
    Known(Val),
    /// A value given during the run, kept by the run under this key.
    Slot(String),
    /// A value an arm took, by its name.
    Bound(String),
    /// A value that the run is not given, which no run can do without:
    /// filled into text as it is written.
    Missing(String),
    /// A field of a record.
    Field(Box<Expr>, String),
    /// Text with values filled in.
    Text(Vec<Piece>),
    Record {
        ty: String,
        fields: Vec<(String, Expr)>,
    },
    Outcome {
        head: Head,
        values: Vec<Expr>,
    },
}

/// A piece of text: as it is written, or a value filled in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum Piece {
    Text(String),
    Fill(Expr),
}

/// What an expression is evaluated with: the values the run keeps, and
/// those an arm took.
#[derive(Debug, Clone, Copy)]
pub struct Scope<'a> {
    pub slots: &'a BTreeMap<String, Val>,
    pub bound: &'a Bindings,
}

impl Expr {
    /// The value of the expression. An expression that `check` passed only
    /// reads what is there; one that does not finds text that says so.
    pub fn eval(&self, scope: &Scope) -> Val {
        match self {
            Expr::Known(value) => value.clone(),
            Expr::Slot(key) => scope
                .slots
                .get(key)
                .cloned()
                .unwrap_or_else(|| Val::Text(format!("{{{{{key}}}}}"))),
            Expr::Bound(name) => scope
                .bound
                .get(name)
                .cloned()
                .unwrap_or_else(|| Val::Text(format!("{{{{{name}}}}}"))),
            Expr::Missing(name) => Val::Text(format!("{{{{{name}}}}}")),
            Expr::Field(record, field) => match record.eval(scope) {
                Val::Record { fields, .. } => fields
                    .get(field)
                    .cloned()
                    .unwrap_or_else(|| Val::Text(String::new())),
                other => other,
            },
            Expr::Text(pieces) => Val::Text(fill(pieces, scope)),
            Expr::Record { ty, fields } => Val::Record {
                ty: ty.clone(),
                fields: fields
                    .iter()
                    .map(|(name, expr)| (name.clone(), expr.eval(scope)))
                    .collect(),
            },
            Expr::Outcome { head, values } => Val::Outcome {
                head: head.clone(),
                values: values.iter().map(|expr| expr.eval(scope)).collect(),
            },
        }
    }

    /// The value, when it is known before the run.
    pub fn known(&self) -> Option<Val> {
        let empty = BTreeMap::new();
        let none = Bindings::new();
        self.is_known().then(|| {
            self.eval(&Scope {
                slots: &empty,
                bound: &none,
            })
        })
    }

    fn is_known(&self) -> bool {
        match self {
            Expr::Known(_) => true,
            Expr::Slot(_) | Expr::Bound(_) | Expr::Missing(_) => false,
            Expr::Field(record, _) => record.is_known(),
            Expr::Text(pieces) => pieces.iter().all(|piece| match piece {
                Piece::Text(_) => true,
                Piece::Fill(expr) => expr.is_known(),
            }),
            Expr::Record { fields, .. } => fields.iter().all(|(_, expr)| expr.is_known()),
            Expr::Outcome { values, .. } => values.iter().all(Expr::is_known),
        }
    }

    /// The same expression, with what is known before the run made a value.
    pub fn folded(self) -> Expr {
        match self.known() {
            Some(value) => Expr::Known(value),
            None => self,
        }
    }

    /// The names that it misses, which no run is given.
    pub fn missing(&self, into: &mut BTreeSet<String>) {
        match self {
            Expr::Missing(name) => {
                into.insert(name.clone());
            }
            Expr::Field(record, _) => record.missing(into),
            Expr::Text(pieces) => {
                for piece in pieces {
                    if let Piece::Fill(expr) = piece {
                        expr.missing(into);
                    }
                }
            }
            Expr::Record { fields, .. } => fields.iter().for_each(|(_, expr)| expr.missing(into)),
            Expr::Outcome { values, .. } => values.iter().for_each(|expr| expr.missing(into)),
            Expr::Known(_) | Expr::Slot(_) | Expr::Bound(_) => {}
        }
    }
}

/// Text made of its pieces, with each value filled in once.
pub fn fill(pieces: &[Piece], scope: &Scope) -> String {
    let mut filled = String::new();
    for piece in pieces {
        match piece {
            Piece::Text(text) => filled.push_str(text),
            Piece::Fill(expr) => filled.push_str(&expr.eval(scope).text()),
        }
    }
    filled
}

/// Data whose strings have values filled in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum Data {
    Text(Vec<Piece>),
    /// A standalone `"{{EXPR}}"` JSON slot filled with the value's native JSON.
    Value(Expr),
    Other(Value),
    List(Vec<Data>),
    Object(Vec<(String, Data)>),
}

impl Data {
    /// The data, filled in.
    pub fn fill(&self, scope: &Scope) -> Value {
        match self {
            Data::Text(pieces) => Value::String(fill(pieces, scope)),
            Data::Value(expr) => expr.eval(scope).to_data_json(),
            Data::Other(value) => value.clone(),
            Data::List(list) => Value::Array(list.iter().map(|data| data.fill(scope)).collect()),
            Data::Object(object) => Value::Object(
                object
                    .iter()
                    .map(|(key, data)| (key.clone(), data.fill(scope)))
                    .collect(),
            ),
        }
    }

    pub fn missing(&self, into: &mut BTreeSet<String>) {
        match self {
            Data::Text(pieces) => {
                for piece in pieces {
                    if let Piece::Fill(expr) = piece {
                        expr.missing(into);
                    }
                }
            }
            Data::Value(expr) => expr.missing(into),
            Data::Other(_) => {}
            Data::List(list) => list.iter().for_each(|data| data.missing(into)),
            Data::Object(object) => object.iter().for_each(|(_, data)| data.missing(into)),
        }
    }
}
