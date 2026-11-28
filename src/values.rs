//! Values: the text of work, and of what a wait is about, with each
//! `{{NAME}}` in it replaced by the value of that name. A name is made of
//! letters, digits, `_` and `-`; anything else between braces stays as it
//! is written.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

/// The values that the work, or the wait, of a state is given, and the
/// names that its text uses and that none of them gives.
pub(crate) struct Filling {
    pub(crate) values: BTreeMap<String, String>,
    pub(crate) missing: BTreeSet<String>,
}

impl Filling {
    pub(crate) fn new(values: BTreeMap<String, String>) -> Filling {
        Filling {
            values,
            missing: BTreeSet::new(),
        }
    }

    /// Some data with each `{{NAME}}` in its text replaced by its value. A
    /// name that no value gives stays as it is written.
    pub(crate) fn fill(&mut self, data: &Value) -> Value {
        match data {
            Value::String(text) => Value::String(self.text(text)),
            Value::Array(list) => Value::Array(list.iter().map(|each| self.fill(each)).collect()),
            Value::Object(table) => {
                let each = table.iter();
                Value::Object(
                    each.map(|(key, each)| (key.clone(), self.fill(each)))
                        .collect(),
                )
            }
            data => data.clone(),
        }
    }

    /// A text with each `{{NAME}}` in it replaced by its value.
    fn text(&mut self, text: &str) -> String {
        let mut filled = String::new();
        let mut rest = text;
        while let Some(at) = rest.find("{{") {
            filled.push_str(&rest[..at]);
            let after = &rest[at + 2..];
            let named = |one: char| one.is_ascii_alphanumeric() || one == '_' || one == '-';
            let end = after.find(|one| !named(one)).unwrap_or(after.len());
            let name = &after[..end];
            if name.is_empty() || !after[end..].starts_with("}}") {
                filled.push_str("{{");
                rest = after;
                continue;
            }
            match self.values.get(name) {
                Some(value) => filled.push_str(value),
                None => {
                    self.missing.insert(name.to_owned());
                    filled.push_str(&rest[at..at + 4 + end]);
                }
            }
            rest = &after[end + 2..];
        }
        filled.push_str(rest);
        filled
    }
}
