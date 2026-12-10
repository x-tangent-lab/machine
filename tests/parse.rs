//! Parsing machine files into their syntax tree: the complete example of
//! the language, whose every part the parser reads, and what it refuses,
//! with the line.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use machine::syntax::{
    Argument, Body, Cap, Definition, Dep, Ending, Head, Limit, Literal, MachineDefinition, Module,
    Parameter, Pattern, PatternField, Step, Target, Term, TypeBody, TypeExpression, TypeField,
};
use machine::{ParseError, parse};
use serde_json::json;

/// The files of the complete example, under `tests/factory`.
fn example() -> Vec<PathBuf> {
    fn walk(folder: &Path, files: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, files);
            } else if path
                .extension()
                .is_some_and(|extension| extension == "machine")
            {
                files.push(path);
            }
        }
    }
    let mut files = Vec::new();
    walk(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/factory"),
        &mut files,
    );
    files.sort();
    files
}

fn parsed(file: &str) -> Module {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/factory")
        .join(file);
    parse(&fs::read_to_string(path).unwrap()).unwrap()
}

fn machine<'a>(module: &'a Module, name: &str) -> &'a MachineDefinition {
    let found = module
        .definitions
        .iter()
        .find_map(|definition| match definition {
            Definition::Machine(machine) if machine.name == name => Some(machine),
            _ => None,
        });
    found.unwrap_or_else(|| panic!("no machine {name}"))
}

fn refused(text: &str) -> ParseError {
    parse(text).expect_err("refused")
}

/// Every file of the example, and the standard library, are read.
#[test]
fn every_file_of_the_complete_example_parses() {
    let files = example();
    assert_eq!(files.len(), 13);
    for file in files {
        let text = fs::read_to_string(&file).unwrap();
        if let Err(wrong) = parse(&text) {
            panic!("{}:{wrong}", file.display());
        }
    }
    let std = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/std.machine");
    parse(&fs::read_to_string(std).unwrap()).unwrap();
}

/// States, caps, arms with patterns, and the machine written inside another.
#[test]
fn a_machine_reads_as_its_states_arms_and_inner_machines() {
    let merge = parsed("factory/lib/merge.machine");
    assert_eq!(merge.uses.len(), 1);
    assert_eq!(merge.uses[0].names[0].name, "Pr");
    let merging = machine(&merge, "merge");
    assert!(matches!(
        &merging.parameters[1],
        Parameter::Value { name, default: Some(Term::Name { name: method, .. }), .. }
            if name == "METHOD" && method == "squash"
    ));
    let Body::States(states) = &merging.body else {
        panic!("states")
    };
    assert_eq!(states.shared.len(), 1);
    let names: Vec<&str> = states
        .states
        .iter()
        .map(|state| state.name.as_str())
        .collect();
    assert_eq!(names, ["seen", "asking", "now", "same", "land"]);
    assert_eq!(states.states[0].cap, Some(Cap::Number(3)));
    assert_eq!(states.states[2].parameters.len(), 1);
    let Step::Arguments(land) = &states.states[4].step else {
        panic!("an argument list over several lines")
    };
    assert_eq!(land.len(), 7);
    assert_eq!(land[3], "{{PR.url}}");
    // The machine inside, and its end of two levels.
    assert_eq!(states.inner.len(), 1);
    let confirm = &states.inner[0];
    assert_eq!(confirm.name, "confirm");
    let Body::States(inside) = &confirm.body else {
        panic!("states")
    };
    let ask = &inside.states[0];
    let Step::Wait { about, limit } = &ask.step else {
        panic!("a wait")
    };
    assert_eq!(
        about,
        &json!("Merge #{{PR.number}} at {{SEEN}}? Answer \"merge\" or \"no\".")
    );
    assert_eq!(*limit, Some(Limit::Duration(Duration::from_secs(86_400))));
    assert!(matches!(
        &ask.arms[1].target,
        Target::End { levels: 2, ending: Some(Ending::Outcome { head: Head::Fail, values }) }
            if values == &[Term::Name { module: None, name: "declined".into(), arguments: None, place: Default::default() }]
    ));
}

/// Patterns: literals, names, `*`, `...` in each place, typed names, `as`,
/// lists and alternatives.
#[test]
fn patterns_read_with_every_kind_of_place() {
    let bots = parsed("shared/bots.machine");
    let Body::States(states) = &machine(&bots, "bot").body else {
        panic!("states")
    };
    let arms = &states.states[0].arms;
    assert_eq!(
        arms[1].patterns,
        [Pattern::Outcome {
            head: Head::Fail,
            fields: Some(vec![
                PatternField::Literal(Literal::Number(3)),
                PatternField::Bind {
                    name: "NOTES".into(),
                    ty: Some(TypeExpression::List(vec![TypeExpression::Text]))
                },
                PatternField::Any,
            ]),
            bind: None,
        }]
    );
    assert_eq!(
        arms[2].patterns,
        [Pattern::Outcome {
            head: Head::Fail,
            fields: Some(vec![
                PatternField::Rest,
                PatternField::Bind {
                    name: "ERR".into(),
                    ty: None
                }
            ]),
            bind: None,
        }]
    );
    let docs = parsed("factory/lib/checks/docs.machine");
    let Body::States(spelling) = &machine(&docs, "spelling").body else {
        panic!("states")
    };
    assert_eq!(
        spelling.states[0].arms[1].patterns,
        [Pattern::List {
            fields: vec![
                PatternField::Pattern(Pattern::Outcome {
                    head: Head::Fail,
                    fields: None,
                    bind: Some("F".into())
                }),
                PatternField::Any
            ],
            bind: None,
        }]
    );
    let std = parse(include_str!("../src/std.machine")).unwrap();
    let Body::States(all) = &machine(&std, "all").body else {
        panic!("states")
    };
    let arms = &all.states[0].arms;
    assert_eq!(
        arms[0].patterns,
        [Pattern::List {
            fields: vec![
                PatternField::Rest,
                PatternField::Pattern(Pattern::Outcome {
                    head: Head::Fail,
                    fields: None,
                    bind: Some("F".into())
                }),
                PatternField::Rest
            ],
            bind: None,
        }]
    );
    assert_eq!(
        arms[1].patterns,
        [Pattern::List {
            fields: vec![PatternField::Rest],
            bind: Some("OKS".into())
        }]
    );
    let draft = parsed("factory/lib/draft.machine");
    let Body::States(states) = &machine(&draft, "draft").body else {
        panic!("states")
    };
    assert_eq!(states.states[2].arms[4].patterns.len(), 2);
}

/// Headers over several lines, machine parameters with their types and
/// defaults, outcome types with literals, records and named types.
#[test]
fn headers_and_types_read_with_their_parameters() {
    let implement = parsed("factory/lib/implement.machine");
    let header = machine(&implement, "implement");
    assert_eq!(header.parameters.len(), 4);
    let Parameter::Machine {
        name,
        takes,
        ends,
        default,
        ..
    } = &header.parameters[3]
    else {
        panic!("a machine parameter")
    };
    assert_eq!(name, "checks");
    assert!(takes.is_empty());
    let TypeExpression::Union(each) = ends else {
        panic!("a union")
    };
    assert_eq!(
        each[1],
        TypeExpression::Outcome {
            head: Head::Fail,
            fields: Some(vec![TypeField::Literal(Literal::Word("changes".into()))])
        }
    );
    assert_eq!(
        each[2],
        TypeExpression::Outcome {
            head: Head::Fail,
            fields: Some(vec![TypeField::Rest])
        }
    );
    assert!(matches!(
        default,
        Some(Term::Name { name, arguments: Some(arguments), .. })
            if name == "all" && matches!(&arguments[0], Argument::Given(Term::Side(both)) if both.len() == 2)
    ));
    let github = parsed("factory/lib/github.machine");
    let Definition::Type(pr) = &github.definitions[0] else {
        panic!("a type first")
    };
    assert_eq!(pr.name, "Pr");
    let TypeBody::Record(fields) = &pr.body else {
        panic!("a record")
    };
    assert_eq!(fields[0].ty, TypeExpression::Number);
    let task = parsed("factory/lib/task.machine");
    let review = task
        .definitions
        .iter()
        .find_map(|definition| match definition {
            Definition::Type(review) => Some(review),
            _ => None,
        });
    assert!(
        matches!(&review.unwrap().body, TypeBody::Outcomes(TypeExpression::Union(each)) if each.len() == 3)
    );
    let header = machine(&task, "task");
    assert!(matches!(
        &header.parameters[2],
        Parameter::Machine { takes, ends: TypeExpression::Named(review), .. }
            if takes == &[TypeExpression::Named("Pr".into())] && review == "Review"
    ));
}

/// Machines of one step, lines that go on before an operator, calls with
/// arguments by position and by name, items, machines written in place, and
/// new names.
#[test]
fn calls_read_with_their_arguments_items_and_new_names() {
    let factory = parsed("factory/factory.machine");
    assert_eq!(factory.uses.len(), 9);
    assert_eq!(factory.uses[6].alias.as_deref(), Some("doc"));
    let rust = machine(&factory, "rust-checks");
    let Body::Step(Step::Run(Term::Side(checks))) = &rust.body else {
        panic!("three checks side by side")
    };
    assert_eq!(checks.len(), 3);
    let Term::Name {
        module, arguments, ..
    } = &checks[1]
    else {
        panic!("a call")
    };
    assert_eq!(module.as_deref(), Some("rust"));
    assert!(
        matches!(&arguments.as_ref().unwrap()[0], Argument::Rename(rename) if rename.patterns.len() == 1)
    );
    let Term::Name { arguments, .. } = &checks[2] else {
        panic!("a call")
    };
    assert!(matches!(
        &arguments.as_ref().unwrap()[0],
        Argument::Named { name, given: Term::Side(items) }
            if name == "FLAGS" && items[1] == Term::Item { name: "doctests".into(), text: "--doc".into() }
    ));
    let entry = machine(&factory, "factory");
    let Body::Step(Step::Run(Term::Name { arguments, .. })) = &entry.body else {
        panic!("a call")
    };
    let arguments = arguments.as_ref().unwrap();
    assert!(matches!(&arguments[0], Argument::Given(Term::Value { name, .. }) if name == "TICKET"));
    assert!(matches!(
        &arguments[1],
        Argument::Written { name, parameters, .. } if name == "implement" && parameters == &["TITLE"]
    ));
    assert!(matches!(
        &arguments[3],
        Argument::Written { body: Term::Sequence(steps), .. } if steps.len() == 4
    ));
    let clean = machine(&factory, "clean");
    assert!(matches!(&clean.body, Body::Step(Step::Arguments(arguments)) if arguments.len() == 3));
    let github = parsed("factory/lib/github.machine");
    let Body::States(states) = &machine(&github, "open-pr").body else {
        panic!("states")
    };
    let Step::Command(create) = &states.states[1].step else {
        panic!("a command")
    };
    assert_eq!(
        create,
        "gh pr create --draft --head \"$BRANCH\" --title \"$TITLE\" \\\n      --body \"Opened by the factory.\""
    );
    let Target::End {
        ending: Some(Ending::Outcome { values, .. }),
        ..
    } = &states.states[2].arms[0].target
    else {
        panic!("an end")
    };
    assert!(
        matches!(&values[1], Term::Record { ty, arguments, .. } if ty == "Pr" && arguments.len() == 2)
    );
    let agents = parsed("shared/agents.machine");
    let Body::States(states) = &machine(&agents, "agent").body else {
        panic!("states")
    };
    assert_eq!(
        states.states[0].step,
        Step::Data(json!({"role": "{{ROLE}}", "prompt": "{{PROMPT}}", "sandbox": true}))
    );
}

/// What cannot be read is said with its line.
#[test]
fn what_cannot_be_read_is_said_with_its_line() {
    let wrong = refused("a -> @ok\n  b: $ true\n    @okay -> ^@ok\n");
    assert_eq!(wrong.line, 3);
    assert_eq!(
        wrong.message,
        "`@okay` is no kind: @ok, @fail, @exhausted, @timeout, @blocked or @"
    );
    let wrong = refused("a = notify(\"open\n");
    assert_eq!(wrong.line, 1);
    let wrong = refused("a -> @ok\n\tb: $ true\n");
    assert_eq!(wrong.line, 2);
    assert_eq!(wrong.message, "indentation is made of spaces, not tabs");
    let wrong = refused("a -> @ok\n  b: $ true\n    @ok -> ^@ok\n  @fail -> ^@fail\n");
    assert_eq!(wrong.line, 4);
    let wrong = refused("type PR = (number: Number)\n");
    assert_eq!(
        wrong.message,
        "PR is a value's name: a type starts with a capital and holds lowercase, as Pr"
    );
    let wrong = refused("a -> @ok\n  b(c: @ok): $ true\n    @ok -> ^@ok\n");
    assert_eq!(
        wrong.message,
        "a state takes values only, and `c` is a machine"
    );
    let wrong = refused("a = b(\n  C,\n");
    assert_eq!(wrong.message, "a bracket that is never closed");
    let wrong = refused("a = $ true\nuse lib\n");
    assert_eq!(wrong.message, "imports come first, before definitions");
    // Trailing whitespace after `\` on a command line, or `\` with no next
    // line, would corrupt the command on re-parse or format.
    let wrong = refused("a = $ printf a\\ \nb = $ true\n");
    assert_eq!(wrong.line, 1);
    assert!(wrong.message.contains("spaces after `\\`"));
    let wrong = refused("a = $ echo hi \\\n  there\\ \n");
    assert_eq!(wrong.line, 2);
    assert!(wrong.message.contains("spaces after `\\`"));
    let wrong = refused("a = $ echo hi \\\n");
    assert_eq!(wrong.line, 1);
    assert!(wrong.message.contains("nothing on the next line"));
    let wrong = refused("a = $ echo hi \\\n\nb = $ true\n");
    assert_eq!(wrong.line, 1);
    assert!(wrong.message.contains("nothing on the next line"));
    // Nested labels are refused while `name: "text"` stays an item and
    // `name: expr` parses as a labeled machine expression.
    let wrong = refused("a = one: two: build\n");
    assert_eq!(wrong.line, 1);
    assert!(
        wrong
            .message
            .contains("label cannot be placed on another label")
    );
    let parsed_labels = parse(
        "pipeline = first: all(a & b), second: all(c & d)\nboth = all(frontend: (build, test) & backend: (build, test))\nitems = run(FLAG = unit: \"--lib\")\n",
    )
    .unwrap();
    let Body::Step(Step::Run(Term::Sequence(seq))) = &machine(&parsed_labels, "pipeline").body
    else {
        panic!("sequence")
    };
    assert!(matches!(&seq[0], Term::Labeled { label, .. } if label == "first"));
    assert!(matches!(&seq[1], Term::Labeled { label, .. } if label == "second"));
    let Body::Step(Step::Run(Term::Name {
        arguments: Some(args),
        ..
    })) = &machine(&parsed_labels, "items").body
    else {
        panic!("items call")
    };
    assert!(matches!(
        &args[0],
        Argument::Named {
            given: Term::Item { name, text },
            ..
        } if name == "unit" && text == "--lib"
    ));
    // Static DAG dependency syntax: `< dep` and `< (dep1, dep2)`, plus refusals.
    let dag = parse(
        "check = all(api-build & web-build & api-tests < api-build & e2e: run(T = all) < (api-build, web-build))\n",
    )
    .unwrap();
    let Body::Step(Step::Run(Term::Name {
        arguments: Some(args),
        ..
    })) = &machine(&dag, "check").body
    else {
        panic!("dag call")
    };
    let Argument::Given(Term::Side(branches)) = &args[0] else {
        panic!("side")
    };
    assert_eq!(branches.len(), 4);
    assert!(matches!(
        &branches[2],
        Term::After {
            after: Dep::Branch { name, when, .. },
            ..
        } if name == "api-build" && when.is_empty()
    ));
    assert!(matches!(
        &branches[3],
        Term::After {
            term,
            after: Dep::All(deps),
            ..
        } if matches!(term.as_ref(), Term::Labeled { label, .. } if label == "e2e")
            && deps.len() == 2
            && matches!(&deps[0], Dep::Branch { name, when, .. } if name == "api-build" && when.is_empty())
            && matches!(&deps[1], Dep::Branch { name, when, .. } if name == "web-build" && when.is_empty())
    ));
    let filtered = parse(
        "flow = (a & b & c < a(@ok | skipped) & d < (a(@fail) | b(*)) & e < ((a(@ok) | b(@ok)), c(@ok)))\n",
    )
    .unwrap();
    let Body::Step(Step::Run(Term::Side(fbranches))) = &machine(&filtered, "flow").body else {
        panic!("filtered side")
    };
    assert!(matches!(
        &fbranches[2],
        Term::After {
            after: Dep::Branch { name, when, .. },
            ..
        } if name == "a" && when.len() == 2
    ));
    assert!(matches!(
        &fbranches[3],
        Term::After {
            after: Dep::Any(items),
            ..
        } if items.len() == 2
    ));
    assert!(matches!(
        &fbranches[4],
        Term::After {
            after: Dep::All(items),
            ..
        } if items.len() == 2 && matches!(&items[0], Dep::Any(inner) if inner.len() == 2)
    ));
    let wrong = refused("a = b < ()\n");
    assert_eq!(wrong.line, 1);
    assert!(wrong.message.contains("predecessor"));
    let wrong = refused("a = b < c()\n");
    assert_eq!(wrong.line, 1);
    assert!(wrong.message.contains("outcome pattern"));
    let wrong = refused("a = (b & c & d < (b, c | b))\n");
    assert_eq!(wrong.line, 1);
    assert!(wrong.message.contains("mix"));
    let wrong = refused("a = (b & c & d < (b | c, b))\n");
    assert_eq!(wrong.line, 1);
    assert!(wrong.message.contains("mix"));
    let wrong = refused("a = (b & c < b([@ok]))\n");
    assert_eq!(wrong.line, 1);
    assert!(wrong.message.contains("not a list"));
    let bound_dep = parse("a = (b & c(X) < b(@ok(X)) & d(P) < b(@ok(P: Pr)))\n").unwrap();
    let Body::Step(Step::Run(Term::Side(bbranches))) = &machine(&bound_dep, "a").body else {
        panic!("bound dep side")
    };
    assert!(matches!(
        &bbranches[1],
        Term::After {
            after: Dep::Branch { name, when, .. },
            ..
        } if name == "b"
            && matches!(
                when.as_slice(),
                [Pattern::Outcome { head: Head::Ok, fields: Some(fs), .. }]
                    if matches!(fs.as_slice(), [PatternField::Bind { name, ty: None }] if name == "X")
            )
    ));
    let wrong = refused("a = c < b < a\n");
    assert_eq!(wrong.line, 1);

    // Negative integer literals work in defaults, types, and patterns, while
    // negative caps and negative durations are refused.
    let neg = parse(
        "offset(N: Number = -5) -> @ok(-1) | @fail(-9223372036854775808)\n  step: $ echo \"$N\"\n    @fail(-1, ...) -> ^@fail(-9223372036854775808)\n    @ -> ^@ok(-1)\n",
    )
    .unwrap();
    let off = machine(&neg, "offset");
    assert!(matches!(
        &off.parameters[0],
        Parameter::Value {
            default: Some(Term::Number(-5)),
            ..
        }
    ));
    let wrong = refused("a -> @ok\n  b[-1]: $ true\n    @ok -> ^@ok\n");
    assert_eq!(wrong.line, 2);
    assert!(wrong.message.contains("whole number"));
    let wrong = refused("a = f(-10m)\n");
    assert_eq!(wrong.line, 1);
    assert!(wrong.message.contains("not a whole number"));

    // State time limits (literal and variable), variable wait limits, bare
    // duration values, and `!` early-exit arms parse into the expected AST.
    let timed = parse(
        r#"
timed(MAX: Number = 2, LIMIT = 10m, WAIT_FOR = 5m) -> @ok | @fail(...)
  run[MAX] LIMIT: $ true
    @ok                         -> fixed
    @timeout                    -> ^@fail(slow)
    @exhausted                  -> ^@fail(done)
    @fail as F                  -> ^F
  fixed 30s: $ true
    @ok                         -> ask
    @fail                       -> ^@fail(bad)
  ask: ? "Proceed?" WAIT_FOR
    @ok                         -> par
    @fail                       -> ^@fail(no)
  par: run-a & run-b
    ![..., @fail as F, ...]     -> ^F
    [...]                       -> ^@ok
"#,
    )
    .unwrap();
    let m = machine(&timed, "timed");
    assert!(matches!(
        &m.parameters[1],
        Parameter::Value {
            name,
            default: Some(Term::Text(text)),
            ..
        } if name == "LIMIT" && text == "10m"
    ));
    let Body::States(states) = &m.body else {
        panic!("states")
    };
    assert_eq!(states.states[0].cap, Some(Cap::Value("MAX".into())));
    assert_eq!(states.states[0].limit, Some(Limit::Value("LIMIT".into())));
    assert_eq!(
        states.states[1].limit,
        Some(Limit::Duration(Duration::from_secs(30)))
    );
    assert!(matches!(
        &states.states[2].step,
        Step::Wait {
            limit: Some(Limit::Value(name)),
            ..
        } if name == "WAIT_FOR"
    ));
    assert!(states.states[3].arms[0].early);
    assert!(!states.states[3].arms[1].early);

    // Sequential `each` and stateful `each ... with` parse into `Term::Each`,
    // while `each` and `with` remain usable as ordinary machine names.
    let each_mod = parse(
        r#"
each(X) = $ echo "$X"
with(X) = $ echo "$X"
roll(REGIONS: [Text]) = deploy(R) each R in REGIONS
fold(FILES: [Text], BASE: Number) = apply(F, CUR) each F in FILES with CUR = BASE
dag(REGIONS: [Text]) = (prep & deploy(R) each R in REGIONS < prep)
"#,
    )
    .unwrap();
    assert_eq!(each_mod.definitions.len(), 5);
    assert!(matches!(
        &machine(&each_mod, "roll").body,
        Body::Step(Step::Run(Term::Each {
            item,
            with: None,
            ..
        })) if item == "R"
    ));
    assert!(matches!(
        &machine(&each_mod, "fold").body,
        Body::Step(Step::Run(Term::Each {
            item,
            with: Some((acc, _)),
            ..
        })) if item == "F" && acc == "CUR"
    ));
    assert!(matches!(
        &machine(&each_mod, "dag").body,
        Body::Step(Step::Run(Term::Side(branches)))
            if matches!(&branches[1], Term::After { term, .. } if matches!(term.as_ref(), Term::Each { .. }))
    ));
    let wrong = refused("a = b each r in RS\n");
    assert_eq!(wrong.line, 1);
    assert!(wrong.message.contains("capitals"));
    let wrong = refused("a = b each R RS\n");
    assert_eq!(wrong.line, 1);
    assert!(wrong.message.contains("`in`"));
    let wrong = refused("a = b each R in RS with cur = 0\n");
    assert_eq!(wrong.line, 1);
    assert!(wrong.message.contains("capitals"));
    let wrong = refused("a = b each R in RS with CUR 0\n");
    assert_eq!(wrong.line, 1);
    assert!(wrong.message.contains("`=`"));

    // Pure value/outcome `match`, literal/bind patterns, and contextual `match` machine name.
    let match_mod = parse(
        r#"
match(X) = ["echo", "{{X}}"]

caller -> @ok | @fail(...)
  run: match("ok")
    @ok                         -> ^@ok
    @fail as F                  -> ^F

router(PR: Pr, CODE: Number, REGIONS: [Text], RAW: Text) -> @ok | @fail(...)
  env: match PR.env
    "prod"                      -> code
    "staging" | "qa"            -> code
    * as E                      -> ^@fail(E)
  code: match CODE
    0                           -> list
    -1 | 2                      -> ^@fail(bad)
    N                           -> ^@fail(N)
  list: match REGIONS
    []                          -> ^@fail(empty)
    [ONLY]                      -> ^@fail(ONLY)
    ["us", ...]                 -> decode
    [FIRST, ...]                -> ^@fail(FIRST)
  decode: match RAW
    P: Pr                       -> ^@ok
    *                           -> ^@fail(bad)
"#,
    )
    .unwrap();
    let router = machine(&match_mod, "router");
    let Body::States(states) = &router.body else {
        panic!("states")
    };
    assert!(matches!(
        &states.states[0].step,
        Step::Match(Term::Value { name, field: Some(field), .. }) if name == "PR" && field == "env"
    ));
    assert!(matches!(
        &states.states[0].arms[0].patterns[0],
        Pattern::Literal { value: Literal::Text(t), bind: None } if t == "prod"
    ));
    assert!(matches!(
        &states.states[1].arms[1].patterns[0],
        Pattern::Literal {
            value: Literal::Number(-1),
            bind: None
        }
    ));
    assert!(matches!(
        &states.states[1].arms[2].patterns[0],
        Pattern::Bind { name, ty: None } if name == "N"
    ));
    assert!(matches!(
        &states.states[3].arms[0].patterns[0],
        Pattern::Bind { name, ty: Some(TypeExpression::Named(ty)) } if name == "P" && ty == "Pr"
    ));
    let wrong = refused("a(X) -> @ok\n  s: match X\n    Y as Z -> ^@ok\n");
    assert_eq!(wrong.line, 3);
    assert!(wrong.message.contains("`as`"));
}
