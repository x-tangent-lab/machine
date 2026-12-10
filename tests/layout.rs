//! The layout of machine files: the files of the example and the standard
//! library are laid out already, and come back to it from another
//! indentation and from arrows out of their column; comments stay where
//! they stand, in lines that break or join.

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use machine::syntax::{
    Arm, Body, Definition, Ending, Head, Limit, MachineDefinition, Module, Pattern, Place,
    StateDefinition, States, Step, Target, Term, TypeExpression,
};
use machine::{format, format_module, parse};
use serde_json::json;

/// The machine files of the example, and the standard library.
fn files() -> Vec<(PathBuf, String)> {
    let mut files = Vec::new();
    let mut folders = vec![PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/factory"
    ))];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else if path
                .extension()
                .is_some_and(|extension| extension == "machine")
            {
                let text = fs::read_to_string(&path).unwrap();
                files.push((path, text));
            }
        }
    }
    let std = include_str!("../src/std.machine");
    files.push(("std.machine".into(), std.to_owned()));
    files.sort();
    files
}

/// Each line twice as deep, but those that go on with a command line, which
/// are its own.
fn deeper(text: &str) -> String {
    let mut deeper = String::new();
    let mut command = false;
    for line in text.lines() {
        if command {
            deeper.push_str(line);
        } else {
            let indent = line.len() - line.trim_start().len();
            deeper.push_str(&" ".repeat(indent * 2));
            deeper.push_str(line.trim_start());
        }
        deeper.push('\n');
        command = line.ends_with('\\');
    }
    deeper
}

/// Each arrow of an arm right after its pattern.
fn unaligned(text: &str) -> String {
    let mut unaligned = String::new();
    for line in text.lines() {
        match line.find("  -> ") {
            Some(at) => {
                unaligned.push_str(line[..at].trim_end());
                unaligned.push_str(&line[at + 1..]);
            }
            None => unaligned.push_str(line),
        }
        unaligned.push('\n');
    }
    unaligned
}

#[test]
fn files_come_back_to_their_layout() {
    for (path, text) in files() {
        for (how, written) in [
            ("as it is", text.clone()),
            ("deeper", deeper(&text)),
            ("with unaligned arrows", unaligned(&text)),
        ] {
            let laid =
                format(&written).unwrap_or_else(|wrong| panic!("{}: {wrong}", path.display()));
            assert_eq!(laid, text, "{} {how}", path.display());
        }
    }
}

#[test]
fn comments_stay_where_they_stand() {
    let cases = [
        // Comments in a header that fits on one line keep it broken, one
        // parameter a line.
        (
            "publish(NOTE,  # the file\n        # Who reads it.\n        READER = \"team\") -> @ok  # done\n  send: $ true\n    @ok -> ^@ok\n",
            "publish(\n  NOTE,  # the file\n  # Who reads it.\n  READER = \"team\"\n) -> @ok  # done\n  send: $ true\n    @ok                         -> ^@ok\n",
        ),
        // A comment after a list of machines that joins goes with the
        // machine it followed, each on its line.
        (
            "checks = build  # the first\n  & test\n",
            "checks = build  # the first\n  & test\n",
        ),
        // A comment where no line can break is kept, at the end of the line.
        (
            "x -> @ok  # why\n  | @fail\n  send: $ true\n    @ -> ^@ok\n",
            "x -> @ok | @fail  # why\n  send: $ true\n    @                           -> ^@ok\n",
        ),
        // A command line takes the rest of its line: a comment that would
        // follow one goes before it.
        ("x =  # why\n  $ true\n", "# why\nx = $ true\n"),
        // A comment after the last line of a machine stays in it, and one
        // before a machine goes with it, after the blank line.
        (
            "x -> @ok\n  send: $ true\n    @ -> ^@ok\n  # more states here\n# The next one.\ny = $ true\n",
            "x -> @ok\n  send: $ true\n    @                           -> ^@ok\n  # more states here\n\n# The next one.\ny = $ true\n",
        ),
    ];
    for (written, laid) in cases {
        assert_eq!(format(written).unwrap(), laid, "{written}");
        assert_eq!(format(laid).unwrap(), laid, "{laid}");
    }
}

/// Every file of the complete example and `std.machine` round-trips cleanly
/// through `format_module`, in canonical layout, and programmatic modules
/// with special escapes, compound durations, and nested terms format cleanly
/// while invalid trees are refused.
#[test]
fn format_module_round_trips_and_refuses_invalid_trees() {
    for (path, text) in files() {
        let parsed = parse(&text).unwrap();
        let printed =
            format_module(&parsed).unwrap_or_else(|wrong| panic!("{}: {wrong}", path.display()));
        assert_eq!(
            parse(&printed).unwrap(),
            parsed,
            "{} AST changed after format_module",
            path.display()
        );
        assert_eq!(
            format(&printed).unwrap(),
            printed,
            "{} not in canonical layout",
            path.display()
        );
        assert_eq!(
            format_module(&parse(&printed).unwrap()).unwrap(),
            printed,
            "{} not idempotent",
            path.display()
        );
    }

    // Programmatic module with escapes, compound duration, and nested sequence.
    let built = Module {
        uses: Vec::new(),
        definitions: vec![Definition::Machine(MachineDefinition {
            name: "demo".into(),
            type_parameters: Vec::new(),
            parameters: Vec::new(),
            ends: Some(TypeExpression::Outcome {
                head: Head::Ok,
                fields: None,
            }),
            body: Body::States(States {
                shared: Vec::new(),
                states: vec![
                    StateDefinition {
                        name: "ask".into(),
                        parameters: Vec::new(),
                        cap: None,
                        limit: None,
                        step: Step::Wait {
                            about: json!("Line 1\n\"quoted\" and \\slash\\"),
                            limit: Some(Limit::Duration(Duration::from_millis(5_400_500))),
                        },
                        arms: vec![Arm {
                            early: false,
                            patterns: vec![Pattern::Anything { bind: None }],
                            target: Target::State {
                                name: "run".into(),
                                arguments: Vec::new(),
                            },
                            place: Place::default(),
                        }],
                        place: Place::default(),
                    },
                    StateDefinition {
                        name: "run".into(),
                        parameters: Vec::new(),
                        cap: None,
                        limit: None,
                        step: Step::Run(Term::Side(vec![
                            Term::Sequence(vec![Term::Unit, Term::Unit]),
                            Term::Unit,
                        ])),
                        arms: vec![Arm {
                            early: false,
                            patterns: vec![Pattern::Anything { bind: None }],
                            target: Target::End {
                                levels: 1,
                                ending: Some(Ending::Outcome {
                                    head: Head::Ok,
                                    values: Vec::new(),
                                }),
                            },
                            place: Place::default(),
                        }],
                        place: Place::default(),
                    },
                ],
                inner: Vec::new(),
            }),
            place: Place::default(),
        })],
    };
    let formatted = format_module(&built).unwrap();
    assert!(formatted.contains("1h30m500ms"), "{formatted}");
    assert!(formatted.contains("((), ()) & ()"), "{formatted}");
    assert_eq!(parse(&formatted).unwrap(), built);
    assert_eq!(format(&formatted).unwrap(), formatted);

    // Dynamic `for X in XS` comprehensions round-trip cleanly through both `format` and `format_module`.
    let for_src = r#"use std: all

type Env = (name: Text, services: [Text])

deploy(E, S) = $ echo "$E:$S"
check(T) = $ echo "$T"

rollout(ENVS: [Env], TARGETS: [Text]) -> @ok(...) | @fail(...)
  one: all(check(T) for T in TARGETS)
    @ok                         -> two
    @fail as F                  -> ^F
  two: (check(T), check(T)) for T in TARGETS
    [...]                       -> grid
  grid: all(all(deploy(E.name, S) for S in E.services) for E in ENVS)
    *                           -> ^@ok
"#;
    let for_parsed = parse(for_src).unwrap();
    let for_formatted = format(for_src).unwrap();
    assert_eq!(for_formatted, for_src);
    let for_printed = format_module(&for_parsed).unwrap();
    assert_eq!(parse(&for_printed).unwrap(), for_parsed);
    assert_eq!(format(&for_printed).unwrap(), for_printed);

    // Invalid programmatic module (uppercase machine name) is refused.
    let invalid = Module {
        uses: Vec::new(),
        definitions: vec![Definition::Machine(MachineDefinition {
            name: "INVALID".into(),
            type_parameters: Vec::new(),
            parameters: Vec::new(),
            ends: None,
            body: Body::Step(Step::Command("true".into())),
            place: Place::default(),
        })],
    };
    assert!(format_module(&invalid).is_err());

    // Invalid command ending in `\` with no next line is refused.
    let dangling = Module {
        uses: Vec::new(),
        definitions: vec![Definition::Machine(MachineDefinition {
            name: "bad".into(),
            type_parameters: Vec::new(),
            parameters: Vec::new(),
            ends: None,
            body: Body::Step(Step::Command("echo hi \\".into())),
            place: Place::default(),
        })],
    };
    assert!(format_module(&dangling).is_err());

    // Labeled expressions in sequences, parallel lists, and state steps round-trip.
    let labeled = "\
pipeline = first: all(a & b), second: all(c & d)
both = all(frontend: (build, test) & backend: (build, test))

flow -> @ok | @fail(...)
  run: first: all(a & b), second: all(c & d)
    @ok                         -> ^@ok
    @fail as F                  -> ^F
";
    assert_eq!(format(labeled).unwrap(), labeled);
    assert_eq!(format_module(&parse(labeled).unwrap()).unwrap(), labeled);

    // Static DAG expressions with `< dep` and `< (dep1, dep2)` round-trip.
    let dag = "\
check = all(
  api-build
  & web-build
  & api-tests < api-build
  & web-tests < web-build
  & e2e: run(SUITE = e2e) < (api-build, web-build)
)
";
    assert_eq!(format(dag).unwrap(), dag);
    assert_eq!(format_module(&parse(dag).unwrap()).unwrap(), dag);

    // Negative integer literals round-trip through format and format_module.
    let neg = "\
offset(N: Number = -5) -> @ok(-1) | @fail(-2)
  step: $ echo \"$N\"
    @fail(-1, ...)              -> ^@fail(-2)
    @                           -> ^@ok(-1)
";
    assert_eq!(format(neg).unwrap(), neg);
    assert_eq!(format_module(&parse(neg).unwrap()).unwrap(), neg);

    // Work state limits, variable wait limits, bare duration defaults, and `!`
    // early arms round-trip through format and format_module.
    let timed = "\
timed(MAX: Number = 2, LIMIT = 10m, WAIT = 1h) -> @ok | @fail(...)
  run[MAX] LIMIT: $ true
    @ok                         -> fixed
    @timeout                    -> ^@fail(slow)
    @exhausted                  -> ^@fail(done)
    @fail as F                  -> ^F
  fixed 30s: $ true
    @ok                         -> ask
    @fail                       -> ^@fail(bad)
  ask: ? \"Proceed?\" WAIT
    @ok                         -> par
    @fail                       -> ^@fail(no)
  par: a & b
    ![..., @fail as F, ...]     -> ^F
    [...]                       -> ^@ok
";
    assert_eq!(format(timed).unwrap(), timed);
    let parsed_timed = parse(timed).unwrap();
    let reprinted = format_module(&parsed_timed).unwrap();
    assert_eq!(parse(&reprinted).unwrap(), parsed_timed);
    assert_eq!(format(&reprinted).unwrap(), reprinted);

    // Polymorphic machine headers (including std.machine) round-trip cleanly.
    let std_src = include_str!("../src/std.machine");
    assert_eq!(format(std_src).unwrap(), std_src);
    let std_ast = parse(std_src).unwrap();
    let std_reprinted = format_module(&std_ast).unwrap();
    assert_eq!(parse(&std_reprinted).unwrap(), std_ast);
    assert_eq!(format(&std_reprinted).unwrap(), std_reprinted);

    let poly = "\
retry-with-cleanup<Out, Err: @fail(...)>(job: Out | Err, cleanup: @ok(...) | @fail(...)) -> Out | Err
  run: job
    * as R                      -> clean(R)
  clean(RESULT: Out | Err): cleanup
    @                           -> ^RESULT
";
    let formatted_poly = format(poly).unwrap();
    assert_eq!(format(&formatted_poly).unwrap(), formatted_poly);
    assert_eq!(parse(&formatted_poly).unwrap(), parse(poly).unwrap());
    assert_eq!(
        parse(&format_module(&parse(poly).unwrap()).unwrap()).unwrap(),
        parse(poly).unwrap()
    );
}

#[test]
fn wide_parallel_branches_break_without_recursing_on_leading_amp() {
    let check_roundtrip = |src: &str| {
        let ast = parse(src).expect("input parses");
        let formatted = format(src).expect("format succeeds");
        assert_eq!(parse(&formatted).expect("formatted parses"), ast);
        assert_eq!(format(&formatted).expect("format is idempotent"), formatted);
        let printed = format_module(&ast).expect("format_module succeeds");
        assert_eq!(parse(&printed).expect("printed parses"), ast);
        assert_eq!(format(&printed).expect("printed is canonical"), printed);
        formatted
    };

    // 1. Wide `&`-prefixed branch whose `< (dep1, dep2, ...)` exceeds 100 columns.
    let wide_deps = "\
use std: all

build-a = $ echo a
build-b = $ echo b
build-c = $ echo c
test-a = $ echo ta
test-b = $ echo tb
test-c = $ echo tc
verify-schema = $ echo vs
lint-docs = $ echo ld
deploy-everything-to-production = $ echo deploy

check = all(build-a & build-b & build-c & test-a & test-b & test-c & verify-schema & lint-docs & deploy-everything-to-production < (build-a, build-b, build-c, test-a, test-b, test-c, verify-schema, lint-docs))
";
    let formatted_deps = check_roundtrip(wide_deps);
    assert!(
        formatted_deps.contains("& deploy-everything-to-production < (\n"),
        "{formatted_deps}"
    );

    // 2. Multi-gate v2.0.0 value-passing `|` dependencies inside a call and a state.
    let multi_gate = "\
gate-a -> @ok(Text, Text) | skipped | @fail(Number, Text, Text)
  guard: $ exit 1
    @fail(1, *, *)              -> ^skipped
    @ok                         -> run
    @fail as F                  -> ^F
  run: $ echo gate-a
    @ok as O                    -> ^O
    @fail as F                  -> ^F

gate-b -> @ok(Text, Text) | skipped | @fail(Number, Text, Text)
  guard: $ exit 0
    @fail(1, *, *)              -> ^skipped
    @ok                         -> run
    @fail as F                  -> ^F
  run: $ echo gate-b
    @ok as O                    -> ^O
    @fail as F                  -> ^F

mid(GATE_0: @ok(...) | skipped, GATE_1: @ok(...) | skipped) -> @ok(Text, Text) | skipped | @fail(Number, Text, Text)
  gate-0: match GATE_0
    skipped                     -> ^skipped
    @ok                         -> gate-1
  gate-1: match GATE_1
    skipped                     -> ^skipped
    @ok                         -> run
  run: $ echo mid
    @ok as O                    -> ^O
    @fail as F                  -> ^F

run-all<Out>(jobs: [Out]) -> @ok | @fail(failed)
  run: jobs
    [..., @fail(*, ...), ...]   -> ^@fail(failed)
    [...]                       -> ^@ok

check = run-all(gate-a & gate-b & mid(GATE_0, GATE_1) < (gate-a(@ok as GATE_0 | skipped as GATE_0), gate-b(@ok as GATE_1 | skipped as GATE_1)))

state-check -> @ok | @fail(failed)
  run: gate-a & gate-b & mid(GATE_0, GATE_1) < (gate-a(@ok as GATE_0 | skipped as GATE_0), gate-b(@ok as GATE_1 | skipped as GATE_1))
    [..., @fail(*, ...), ...]   -> ^@fail(failed)
    [...]                       -> ^@ok
";
    let formatted_gate = check_roundtrip(multi_gate);
    assert!(
        formatted_gate.contains("& mid(GATE_0, GATE_1) < (\n"),
        "{formatted_gate}"
    );

    // 3. Over-100-column `&`-prefixed branch with no breakable group terminates flat.
    let long_name = format!("job-{}", "x".repeat(110));
    let unbreakable = format!(
        "use std: all\n\na = $ echo a\n{long_name} = $ echo long\n\ncheck = all(a & {long_name})\n"
    );
    let formatted_long = check_roundtrip(&unbreakable);
    assert!(
        formatted_long.contains(&format!("  & {long_name}\n")),
        "{formatted_long}"
    );

    // 4. Short `&`-prefixed branch with an interior comment (`forced == true`).
    let commented = "\
use std: all

a = $ echo a
b(X) = $ echo \"$X\"

check = all(
  a
  & b(
    # note inside branch
    \"hi\"
  )
)
";
    let formatted_commented = check_roundtrip(commented);
    assert!(
        formatted_commented.contains("# note inside branch"),
        "{formatted_commented}"
    );
}
