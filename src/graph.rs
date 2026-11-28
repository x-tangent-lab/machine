//! Drawing: the graph of a flat machine in DOT, the language of Graphviz,
//! with the states that each call copied in drawn in a box of their own, and
//! the machines of a parallel state in boxes inside it.

use std::collections::BTreeMap;

use humantime_serde::re::humantime;
use serde_json::Value;

use crate::combine::placed;
use crate::{Call, Does, EXHAUSTED, Flat, OTHER, Step, TIMEOUT};

impl Flat {
    /// The graph of the machine in DOT, which Graphviz and the viewers of
    /// that language draw:
    ///
    /// - a dot points at the state that the machine starts in;
    /// - a state is a box with its name, rounded for a wait with its limit,
    ///   dashed for an open state, and with the cap of its visits; a call
    ///   with a cap is a circle that counts its entries; an end is a double
    ///   circle with its outcome;
    /// - each route is an arrow with its outcome, dashed for `exhausted`,
    ///   `timeout` and `other`;
    /// - the states that a call copied in are in a box named after the
    ///   calling state and the machine, with the item it runs for, as
    ///   `verify: todo` or `round: bot (claude)`;
    /// - a parallel state is a box that holds a dashed box for each of its
    ///   machines, and each of their items;
    /// - a state shows its full name when the pointer is on it, with its
    ///   work, or what it waits for.
    pub fn graph(&self) -> String {
        let mut dot = String::from("digraph {\n");
        self.draw("", &mut 0, &mut dot);
        dot.push_str("}\n");
        dot
    }

    /// Draws the machine, whose states are named under a prefix. Each node
    /// and box takes the next number of `ids` as its own.
    fn draw(&self, prefix: &str, ids: &mut usize, dot: &mut String) {
        // Numbers, not names, so that nothing a name holds can clash.
        let id: BTreeMap<&str, usize> = self
            .states
            .keys()
            .map(|name| (name.as_str(), next(ids)))
            .collect();
        let start = next(ids);
        dot.push_str(&format!("{start} [shape=point]\n"));
        // In the order of their calls, the states of each box come together.
        let mut states: Vec<(&String, &Step)> = self.states.iter().collect();
        states.sort_by_key(|(name, step)| (&step.within, *name));
        let mut open: Vec<&Call> = Vec::new();
        for (name, step) in states {
            let kept = open
                .iter()
                .zip(&step.within)
                .take_while(|(open, within)| **open == *within)
                .count();
            for _ in kept..open.len() {
                dot.push_str("}\n");
            }
            open.truncate(kept);
            for call in &step.within[kept..] {
                let caller = short(&call.state, &inside(prefix, &open));
                let label = format!("{caller}: {}", named(&call.machine, &call.item));
                let cluster = next(ids);
                dot.push_str(&format!(
                    "subgraph cluster_{cluster} {{\nlabel={} style=rounded\n",
                    quoted(&label)
                ));
                open.push(call);
            }
            let label = short(name, &inside(prefix, &open));
            self.node(name, label, id[name.as_str()], ids, dot);
        }
        for _ in &open {
            dot.push_str("}\n");
        }
        dot.push_str(&format!("{start} -> {}\n", id[self.start.as_str()]));
        for (name, step) in &self.states {
            for (outcome, to) in &step.on {
                let dashed = [EXHAUSTED, TIMEOUT, OTHER].contains(&outcome.as_str());
                let style = if dashed { " style=dashed" } else { "" };
                dot.push_str(&format!(
                    "{} -> {} [label={}{style}]\n",
                    id[name.as_str()],
                    id[to.as_str()],
                    quoted(outcome)
                ));
            }
        }
    }

    /// Draws one state, as the node of this number, and the machines of a
    /// parallel state around it.
    fn node(&self, name: &str, label: &str, id: usize, ids: &mut usize, dot: &mut String) {
        let step = &self.states[name];
        let mut label = label.to_owned();
        let mut tooltip = name.to_owned();
        let shape = match &step.does {
            Does::Work(work) => {
                tooltip = format!("{tooltip}\n{}", text(work));
                "shape=box"
            }
            Does::Wait(wait) => {
                if let Some(limit) = wait.limit {
                    label = format!("{label}\nlimit {}", humantime::format_duration(limit));
                }
                if let Some(about) = &wait.about {
                    tooltip = format!("{tooltip}\n{}", text(about));
                }
                "shape=box style=rounded"
            }
            Does::End(outcome) => {
                label = outcome.clone();
                "shape=doublecircle"
            }
            Does::Parallel(_) => "shape=box style=bold",
            Does::Open {} => {
                label = format!("{label}\nopen");
                "shape=box style=dashed"
            }
            Does::Call {} => "shape=circle",
        };
        if let Some(visits) = step.visits {
            label = format!("{label}\nvisits {visits}");
        }
        let Does::Parallel(branches) = &step.does else {
            dot.push_str(&format!(
                "{id} [label={} {shape} tooltip={}]\n",
                quoted(&label),
                quoted(&tooltip)
            ));
            return;
        };
        dot.push_str(&format!(
            "subgraph cluster_{} {{\nlabel=\"\" style=solid\n{id} [label={} {shape} tooltip={}]\n",
            next(ids),
            quoted(&label),
            quoted(&tooltip)
        ));
        for branch in branches {
            dot.push_str(&format!(
                "subgraph cluster_{} {{\nlabel={} style=dashed\n",
                next(ids),
                quoted(&named(&branch.machine, &branch.item))
            ));
            let item = branch.item.as_deref();
            branch.draw(&placed(name, &branch.machine, item), ids, dot);
            dot.push_str("}\n");
        }
        dot.push_str("}\n");
    }
}

/// The next number, for a node or a box.
fn next(ids: &mut usize) -> usize {
    *ids += 1;
    *ids
}

/// The prefix of the states in the innermost of these boxes, or of the
/// machine's own states, outside any.
fn inside(prefix: &str, open: &[&Call]) -> String {
    match open.last() {
        Some(call) => placed(&call.state, &call.machine, call.item.as_deref()),
        None => prefix.to_owned(),
    }
}

/// A machine, with the item that it runs for, as in `bot (claude)`.
fn named(machine: &str, item: &Option<String>) -> String {
    match item {
        Some(item) => format!("{machine} ({item})"),
        None => machine.to_owned(),
    }
}

/// A name without the prefix of where it is drawn.
fn short<'a>(name: &'a str, prefix: &str) -> &'a str {
    name.strip_prefix(prefix).unwrap_or(name)
}

/// Some data as text: a string as it is, anything else as JSON.
fn text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        value => value.to_string(),
    }
}

/// A string of DOT, whose lines are centred.
fn quoted(text: &str) -> String {
    let mut quoted = String::from("\"");
    for character in text.chars() {
        match character {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            '\n' => quoted.push_str("\\n"),
            character => quoted.push(character),
        }
    }
    quoted.push('"');
    quoted
}
