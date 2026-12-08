//! Modular static checking of a [`Program`]: checks type definitions for
//! cycles and validity, checks call-graph acyclicity once across all modules,
//! and checks each reachable machine definition once against callee signatures
//! (in post-order, without inlining sub-machine call trees), including modular
//! termination and cap verification in O(program size).

use std::collections::{BTreeMap, BTreeSet};

use crate::expand::{Calls, Expanding};
use crate::load::{Diagnostic, Program};
use crate::syntax::{Definition, MachineDefinition, TypeBody};
use crate::value::Val;

impl Program {
    /// Checks every top-level type and machine in the entry file (and every
    /// top-level machine they transitively call across imported modules)
    /// modularly, once per definition, returning all diagnostics found.
    pub fn check_all(&self, arguments: &BTreeMap<String, Val>) -> Vec<Diagnostic> {
        self.check(None, arguments)
    }

    /// Modularly checks `start` (or every top-level machine and type in the
    /// entry file when `start` is `None`) together with every top-level
    /// machine transitively called by it, without flattening call trees.
    pub fn check(&self, start: Option<&str>, arguments: &BTreeMap<String, Val>) -> Vec<Diagnostic> {
        let mut wrong: BTreeSet<Diagnostic> = BTreeSet::new();
        let mut checker = Expanding::new_modular(self);
        let edges = checker.cycles();

        // Check every top-level type definition in the entry file (including
        // types not referenced by any machine in a type-only library).
        let entry = &self.modules[self.entry];
        let mut entry_machines: Vec<&MachineDefinition> = Vec::new();
        for (index, definition) in entry.syntax.definitions.iter().enumerate() {
            match definition {
                Definition::Machine(machine) => entry_machines.push(machine),
                Definition::Type(ty) => {
                    checker.set_place(ty.place);
                    if !checker.check_type_cycle(self.entry, index) {
                        match &ty.body {
                            TypeBody::Record(fields) => {
                                for field in fields {
                                    let _ =
                                        checker.value_type(&field.ty, self.entry, &BTreeMap::new());
                                }
                            }
                            TypeBody::Outcomes(outcomes) => {
                                let _ = checker.space(outcomes, self.entry, &BTreeMap::new());
                            }
                        }
                    }
                }
            }
        }

        let roots: Vec<(usize, String)> = match start {
            Some(name) => {
                if !entry_machines.iter().any(|m| m.name == name) {
                    wrong.extend(checker.take_wrong());
                    wrong.insert(Diagnostic::plain(format!(
                        "no machine {name} in {}",
                        entry.file
                    )));
                    return wrong.into_iter().collect();
                }
                vec![(self.entry, name.to_owned())]
            }
            None => entry_machines
                .iter()
                .map(|m| (self.entry, m.name.clone()))
                .collect(),
        };

        // If the call graph itself has cycles, stop before walking callees.
        if checker.has_wrong() && roots.is_empty() {
            wrong.extend(checker.take_wrong());
            return wrong.into_iter().collect();
        }
        let has_call_cycle = checker.has_call_cycle();
        wrong.extend(checker.take_wrong());
        if has_call_cycle {
            return wrong.into_iter().collect();
        }

        // Order all reachable top-level machines in post-order (callees before
        // callers) so one-step and polymorphic outcome spaces are cached before
        // any caller needs them.
        let order = post_order(&roots, &edges);
        let empty_args = BTreeMap::new();
        for (module, name) in order {
            let Some(machine) = self.modules[module]
                .syntax
                .definitions
                .iter()
                .find_map(|def| match def {
                    Definition::Machine(m) if m.name == name => Some(m),
                    _ => None,
                })
            else {
                continue;
            };
            let is_entry_start = module == self.entry && start == Some(name.as_str());
            let args = if module == self.entry && (start.is_none() || is_entry_start) {
                arguments
            } else {
                &empty_args
            };
            let (stub, space) = checker.check_machine(module, machine, args, is_entry_start);
            wrong.extend(checker.take_wrong());
            if let Some(flat) = stub {
                wrong.extend(flat.check());
            }
            if !space.is_empty() {
                checker.cache_modular_space(module, name, space);
            }
        }

        wrong.into_iter().collect()
    }
}

/// Returns every top-level `(module, machine_name)` reachable from `roots`
/// through `edges` (including calls made inside inner machines), ordered
/// callees-first so each definition is checked once before its callers.
fn post_order(roots: &[(usize, String)], edges: &Calls) -> Vec<(usize, String)> {
    // Group all inner-machine edges onto their enclosing top-level machine.
    let mut top_edges: BTreeMap<(usize, String), Vec<(usize, String)>> = BTreeMap::new();
    for ((module, path), targets) in edges {
        let Some(owner) = path.first() else {
            continue;
        };
        let from = (*module, owner.clone());
        let entry = top_edges.entry(from).or_default();
        for ((target_mod, target_path), _) in targets {
            if let Some(target_top) = target_path.first() {
                let to = (*target_mod, target_top.clone());
                if to != (*module, owner.clone()) {
                    entry.push(to);
                }
            }
        }
    }

    fn visit(
        node: &(usize, String),
        top_edges: &BTreeMap<(usize, String), Vec<(usize, String)>>,
        seen: &mut BTreeSet<(usize, String)>,
        order: &mut Vec<(usize, String)>,
    ) {
        if !seen.insert(node.clone()) {
            return;
        }
        if let Some(nexts) = top_edges.get(node) {
            for next in nexts {
                visit(next, top_edges, seen, order);
            }
        }
        order.push(node.clone());
    }

    let mut seen = BTreeSet::new();
    let mut order = Vec::new();
    for root in roots {
        visit(root, &top_edges, &mut seen, &mut order);
    }
    order
}
