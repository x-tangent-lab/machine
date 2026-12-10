//! Drawing: the graph of a flat machine in DOT, the language of Graphviz,
//! with the states that each call copied in drawn in a box of their own, and
//! the machines of a parallel state in boxes inside it.

use std::collections::BTreeMap;

use humantime_serde::re::humantime;

use crate::check::target;
use crate::value::{Data, Expr, Pat, PatField, Piece, head_name};
use crate::{BranchDep, Call, Does, Flat, Step, Work};

impl Flat {
    /// The graph of the machine in DOT, which Graphviz and the viewers of
    /// that language draw:
    ///
    /// - a dot points at the state that the machine starts in;
    /// - a state is a box with its name, rounded for a wait with its limit,
    ///   dashed for a machine the run was not given, and with the cap of its
    ///   visits; a call is a circle, which an arrow joins to what it calls;
    ///   an end is a double circle;
    /// - each arm is an arrow with its pattern, dashed for `@exhausted`,
    ///   `@timeout` and `*`;
    /// - the states that a call copied in are in a box named after the
    ///   calling state and the machine, with the item it runs for;
    /// - a parallel state is a box that holds a dashed box for each of its
    ///   machines;
    /// - a state shows its full name when the pointer is on it, with its
    ///   work, or what it waits for.
    pub fn graph(&self) -> String {
        let mut dot = String::from("digraph {\n");
        if self.has_dag_edges() {
            dot.push_str("compound=true\n");
        }
        self.draw(&mut 0, &mut dot);
        dot.push_str("}\n");
        dot
    }

    fn has_dag_edges(&self) -> bool {
        self.states.values().any(|step| match &step.does {
            Does::Parallel(branches) => branches
                .iter()
                .any(|branch| branch.after.is_some() || branch.flat.has_dag_edges()),
            Does::ForEach(for_each) => for_each.body.has_dag_edges(),
            Does::Fold(fold) => fold.body.has_dag_edges(),
            _ => false,
        })
    }

    fn draw(&self, ids: &mut usize, dot: &mut String) -> usize {
        // Numbers, not names, so that nothing a name holds can clash.
        let id: BTreeMap<&str, usize> = self
            .states
            .keys()
            .map(|name| (name.as_str(), next(ids)))
            .collect();
        let start = next(ids);
        dot.push_str(&format!("{start} [shape=point]\n"));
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
                let caller = short(&call.state, &inside(&open));
                let label = format!("{caller}: {}", named(&call.machine, &call.item));
                let cluster = next(ids);
                dot.push_str(&format!(
                    "subgraph cluster_{cluster} {{\nlabel={} style=rounded\n",
                    quoted(&label)
                ));
                open.push(call);
            }
            let label = short(name, &inside(&open));
            self.node(name, label, id[name.as_str()], ids, dot);
        }
        for _ in &open {
            dot.push_str("}\n");
        }
        if let Some(&entry) = id.get(self.start.as_str()) {
            dot.push_str(&format!("{start} -> {entry}\n"));
        }
        for (name, step) in &self.states {
            if let Does::Call { start } = &step.does
                && let Some(to) = id.get(target(start))
            {
                dot.push_str(&format!("{} -> {to} [style=bold]\n", id[name.as_str()]));
            }
            for arm in &step.arms {
                let Some(to) = id.get(target(&arm.to)) else {
                    continue;
                };
                let written = arm.written.as_str();
                let dashed = written.starts_with("@exhausted")
                    || written.starts_with("@timeout")
                    || written == "*";
                let style = if dashed { " style=dashed" } else { "" };
                dot.push_str(&format!(
                    "{} -> {to} [label={}{style}]\n",
                    id[name.as_str()],
                    quoted(written)
                ));
            }
        }
        start
    }

    /// Draws one state, as the node of this number, and the machines of a
    /// parallel state around it.
    fn node(&self, name: &str, label: &str, id: usize, ids: &mut usize, dot: &mut String) {
        let Some(step) = self.states.get(name) else {
            return;
        };
        let mut label = label.to_owned();
        let mut tooltip = name.to_owned();
        let shape = match &step.does {
            Does::Work(work) => {
                if let Some(limit) = step.limit {
                    label = format!("{label}\nlimit {}", humantime::format_duration(limit));
                }
                tooltip = format!("{tooltip}\n{}", written_work(work));
                "shape=box"
            }
            Does::Wait(asking) => {
                if let Some(limit) = asking.limit {
                    label = format!("{label}\nlimit {}", humantime::format_duration(limit));
                }
                tooltip = format!("{tooltip}\n{}", written_data(&asking.about));
                "shape=box style=rounded"
            }
            Does::End {} => "shape=doublecircle",
            Does::Parallel(_) => "shape=box style=bold",
            Does::ForEach(for_each) => {
                let item = for_each
                    .body
                    .item
                    .as_deref()
                    .or_else(|| for_each.slot.rsplit(':').next())
                    .unwrap_or(&for_each.slot);
                let kw = if for_each.sequential { "each" } else { "for" };
                tooltip = format!(
                    "{tooltip}\n{kw} {item} in {}",
                    written_expr(&for_each.items)
                );
                "shape=box style=bold"
            }
            Does::Fold(fold) => {
                let item = fold
                    .body
                    .item
                    .as_deref()
                    .or_else(|| fold.slot.rsplit(':').next())
                    .unwrap_or(&fold.slot);
                let acc = fold.acc_slot.rsplit(':').next().unwrap_or(&fold.acc_slot);
                tooltip = format!(
                    "{tooltip}\neach {item} in {} with {acc} = {}",
                    written_expr(&fold.items),
                    written_expr(&fold.init)
                );
                "shape=box style=bold"
            }
            Does::Open {} => {
                label = format!("{label}\nopen");
                "shape=box style=dashed"
            }
            Does::Call { .. } => "shape=circle",
            Does::Match(expr) => {
                tooltip = format!("{tooltip}\nmatch {}", written_expr(expr));
                "shape=diamond"
            }
        };
        if let Some(visits) = step.visits {
            label = format!("{label}\nvisits {visits}");
        }
        match &step.does {
            Does::Parallel(branches) => {
                dot.push_str(&format!(
                    "subgraph cluster_{} {{\nlabel=\"\" style=solid\n{id} [label={} {shape} tooltip={}]\n",
                    next(ids),
                    quoted(&label),
                    quoted(&tooltip)
                ));
                let mut drawn: Vec<(usize, usize)> = Vec::with_capacity(branches.len());
                for branch in branches {
                    let cluster = next(ids);
                    dot.push_str(&format!(
                        "subgraph cluster_{cluster} {{\nlabel={} style=dashed\n",
                        quoted(&named(&branch.flat.machine, &branch.flat.item))
                    ));
                    let anchor = branch.flat.draw(ids, dot);
                    dot.push_str("}\n");
                    drawn.push((cluster, anchor));
                }
                for (index, branch) in branches.iter().enumerate() {
                    let (to_cluster, to_anchor) = drawn[index];
                    if let Some(after) = &branch.after {
                        draw_dep_edges(after, false, &drawn, to_cluster, to_anchor, dot);
                    }
                }
                dot.push_str("}\n");
            }
            Does::ForEach(for_each) => {
                let item = for_each
                    .body
                    .item
                    .as_deref()
                    .or_else(|| for_each.slot.rsplit(':').next())
                    .unwrap_or(&for_each.slot);
                let kw = if for_each.sequential { "each" } else { "for" };
                let cluster_label = format!(
                    "{kw} {item} in {}: {}",
                    written_expr(&for_each.items),
                    for_each.body.machine
                );
                dot.push_str(&format!(
                    "subgraph cluster_{} {{\nlabel=\"\" style=solid\n{id} [label={} {shape} tooltip={}]\n",
                    next(ids),
                    quoted(&label),
                    quoted(&tooltip)
                ));
                let inner_cluster = next(ids);
                dot.push_str(&format!(
                    "subgraph cluster_{inner_cluster} {{\nlabel={} style=dashed\n",
                    quoted(&cluster_label)
                ));
                for_each.body.draw(ids, dot);
                dot.push_str("}\n}\n");
            }
            Does::Fold(fold) => {
                let item = fold
                    .body
                    .item
                    .as_deref()
                    .or_else(|| fold.slot.rsplit(':').next())
                    .unwrap_or(&fold.slot);
                let acc = fold.acc_slot.rsplit(':').next().unwrap_or(&fold.acc_slot);
                let cluster_label = format!(
                    "each {item} in {} with {acc} = {}: {}",
                    written_expr(&fold.items),
                    written_expr(&fold.init),
                    fold.body.machine
                );
                dot.push_str(&format!(
                    "subgraph cluster_{} {{\nlabel=\"\" style=solid\n{id} [label={} {shape} tooltip={}]\n",
                    next(ids),
                    quoted(&label),
                    quoted(&tooltip)
                ));
                let inner_cluster = next(ids);
                dot.push_str(&format!(
                    "subgraph cluster_{inner_cluster} {{\nlabel={} style=dashed\n",
                    quoted(&cluster_label)
                ));
                fold.body.draw(ids, dot);
                dot.push_str("}\n}\n");
            }
            _ => {
                dot.push_str(&format!(
                    "{id} [label={} {shape} tooltip={}]\n",
                    quoted(&label),
                    quoted(&tooltip)
                ));
            }
        }
    }
}

/// Draws DOT edges for a branch's DAG dependency tree.
fn draw_dep_edges(
    dep: &BranchDep,
    in_any: bool,
    drawn: &[(usize, usize)],
    to_cluster: usize,
    to_anchor: usize,
    dot: &mut String,
) {
    match dep {
        BranchDep::On { branch, when } => {
            let Some(&(from_cluster, from_anchor)) = drawn.get(*branch) else {
                return;
            };
            let gate = if when.is_empty() {
                "@ok".to_owned()
            } else {
                when.iter().map(written_pat).collect::<Vec<_>>().join(" | ")
            };
            let label = if in_any { format!("| {gate}") } else { gate };
            let style = if in_any { "dashed" } else { "dotted" };
            dot.push_str(&format!(
                "{from_anchor} -> {to_anchor} [ltail=cluster_{from_cluster} lhead=cluster_{to_cluster} style={style} label={}]\n",
                quoted(&label)
            ));
        }
        BranchDep::All(items) => {
            for item in items {
                draw_dep_edges(item, in_any, drawn, to_cluster, to_anchor, dot);
            }
        }
        BranchDep::Any(items) => {
            for item in items {
                draw_dep_edges(item, true, drawn, to_cluster, to_anchor, dot);
            }
        }
    }
}

pub(crate) fn written_pat(pat: &Pat) -> String {
    let (core, bind) = match pat {
        Pat::Outcome { head, fields, bind } => {
            let mut core = head_name(head).to_owned();
            if let Some(fields) = fields {
                let each: Vec<String> = fields.iter().map(written_pat_field).collect();
                core = format!("{core}({})", each.join(", "));
            }
            (core, bind)
        }
        Pat::Kind { bind } => ("@".into(), bind),
        Pat::Anything { bind } => ("*".into(), bind),
        Pat::List { fields, bind } => {
            let each: Vec<String> = fields.iter().map(written_pat_field).collect();
            (format!("[{}]", each.join(", ")), bind)
        }
        Pat::Literal { value, bind } => (value.to_string(), bind),
        Pat::Bind { name, .. } => return name.clone(),
    };
    match bind {
        Some(name) => format!("{core} as {name}"),
        None => core,
    }
}

fn written_pat_field(field: &PatField) -> String {
    match field {
        PatField::Literal(val) => val.to_string(),
        PatField::Bind { name, .. } => name.clone(),
        PatField::Any => "*".into(),
        PatField::Rest => "...".into(),
        PatField::Pattern(pat) => written_pat(pat),
    }
}

/// Work as it is written, with the values the run gives shown by name.
pub(crate) fn written_work(work: &Work) -> String {
    match work {
        Work::Command { line, .. } => format!("$ {}", written_pieces(line)),
        Work::Arguments { arguments, .. } => {
            let each: Vec<String> = arguments
                .iter()
                .map(|argument| format!("{:?}", written_pieces(argument)))
                .collect();
            format!("[{}]", each.join(", "))
        }
        Work::Data(data) => written_data(data),
    }
}

fn written_data(data: &Data) -> String {
    match data {
        Data::Text(pieces) => written_pieces(pieces),
        Data::Value(expr) => written_expr(expr),
        Data::Other(value) => value.to_string(),
        Data::List(list) => format!(
            "[{}]",
            list.iter().map(written_data).collect::<Vec<_>>().join(", ")
        ),
        Data::Object(object) => {
            let each: Vec<String> = object
                .iter()
                .map(|(key, data)| format!("{key:?}: {}", written_data(data)))
                .collect();
            format!("{{{}}}", each.join(", "))
        }
    }
}

fn written_pieces(pieces: &[Piece]) -> String {
    pieces
        .iter()
        .map(|piece| match piece {
            Piece::Text(text) => text.clone(),
            Piece::Fill(expr) => written_expr(expr),
        })
        .collect()
}

fn written_expr(expr: &Expr) -> String {
    match expr {
        Expr::Known(value) => value.text(),
        Expr::Slot(key) => format!("{{{{{}}}}}", key.rsplit(':').next().unwrap_or(key)),
        Expr::Bound(name) | Expr::Missing(name) => format!("{{{{{name}}}}}"),
        Expr::Field(record, field) => {
            let record = written_expr(record);
            let record = record.trim_start_matches("{{").trim_end_matches("}}");
            format!("{{{{{record}.{field}}}}}")
        }
        Expr::Text(pieces) => written_pieces(pieces),
        other => format!("{other:?}"),
    }
}

/// The next number, for a node or a box.
fn next(ids: &mut usize) -> usize {
    *ids += 1;
    *ids
}

/// The prefix of the states in the innermost of these boxes: the calling
/// state, the machine, and the item it runs for.
fn inside(open: &[&Call]) -> String {
    match open.last() {
        Some(call) => {
            let mut prefix = format!("{}/{}/", call.state, call.machine);
            if let Some(item) = &call.item {
                prefix = format!("{prefix}{item}/");
            }
            prefix
        }
        None => String::new(),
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
