//! Executes the language-neutral golden conformance suite under `conformance/`
//! against the pure core of `machine` (runs under both default features and
//! `--no-default-features`).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use machine::{
    At, Exploration, Flat, Position, Program, SCHEMA_VERSION, Task, Val, format, format_module,
    parse,
};
use serde::Deserialize;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../conformance")
}

fn load_program(source: &str, modules: &BTreeMap<String, String>) -> Program {
    let entry = parse(source).unwrap_or_else(|e| panic!("parse entry failed: {e:?}"));
    let parsed_modules: BTreeMap<PathBuf, _> = modules
        .iter()
        .map(|(path, src)| {
            let m = parse(src).unwrap_or_else(|e| panic!("parse module {path} failed: {e:?}"));
            (PathBuf::from(path), m)
        })
        .collect();
    Program::of(entry, &parsed_modules).unwrap_or_else(|e| panic!("Program::of failed: {e}"))
}

#[derive(Deserialize)]
struct FormatVector {
    name: String,
    input: String,
    expected: Option<String>,
    error_line: Option<usize>,
}

#[test]
fn conformance_format() {
    let path = root().join("format/vectors.json");
    let vectors: Vec<FormatVector> =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert!(!vectors.is_empty());
    for v in vectors {
        match (v.expected, v.error_line) {
            (Some(expected), None) => {
                let formatted = format(&v.input)
                    .unwrap_or_else(|e| panic!("[{}] format failed: {e:?}", v.name));
                assert_eq!(formatted, expected, "[{}] formatted output", v.name);
                assert_eq!(
                    format(&formatted).unwrap(),
                    expected,
                    "[{}] idempotence",
                    v.name
                );
                let ast_in = parse(&v.input).unwrap();
                let ast_out = parse(&formatted).unwrap();
                assert_eq!(ast_in, ast_out, "[{}] AST preserved", v.name);
                let printed = format_module(&ast_in).unwrap();
                assert_eq!(
                    parse(&printed).unwrap(),
                    ast_in,
                    "[{}] format_module AST round-trip",
                    v.name
                );
            }
            (None, Some(line)) => {
                let err = format(&v.input)
                    .expect_err(&format!("[{}] expected parse/format error", v.name));
                assert_eq!(err.line, line, "[{}] error line: {err:?}", v.name);
            }
            _ => panic!(
                "[{}] format vector must set either expected or error_line",
                v.name
            ),
        }
    }
}

#[derive(Deserialize)]
struct CheckVector {
    name: String,
    source: String,
    #[serde(default)]
    modules: BTreeMap<String, String>,
    start: Option<String>,
    #[serde(default)]
    args: BTreeMap<String, Val>,
    ok: bool,
    contains: Option<String>,
}

#[test]
fn conformance_check() {
    let path = root().join("check/vectors.json");
    let vectors: Vec<CheckVector> =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert!(!vectors.is_empty());
    for v in vectors {
        let diagnostics: Vec<String> = match parse(&v.source) {
            Err(err) => vec![format!("{}: {}", err.line, err.message)],
            Ok(entry) => {
                let mut parsed_modules = BTreeMap::new();
                let mut mod_err = None;
                for (path, src) in &v.modules {
                    match parse(src) {
                        Ok(m) => {
                            parsed_modules.insert(PathBuf::from(path), m);
                        }
                        Err(err) => {
                            mod_err = Some(format!("{path}:{}: {}", err.line, err.message));
                            break;
                        }
                    }
                }
                if let Some(err) = mod_err {
                    vec![err]
                } else {
                    match Program::of(entry, &parsed_modules) {
                        Err(refusals) => refusals.0.into_iter().map(|d| d.to_string()).collect(),
                        Ok(program) => match v.start.as_deref() {
                            None => program
                                .check_all(&v.args)
                                .into_iter()
                                .map(|d| d.to_string())
                                .collect(),
                            Some(start) => {
                                // Also assert modular `Program::check` agrees with
                                // flattening + `Flat::check`.
                                let mod_diags: Vec<String> = program
                                    .check(Some(start), &v.args)
                                    .into_iter()
                                    .map(|d| d.to_string())
                                    .collect();
                                if v.ok {
                                    assert!(
                                        mod_diags.is_empty(),
                                        "[{}] modular check failed unexpectedly: {mod_diags:?}",
                                        v.name
                                    );
                                } else {
                                    assert!(
                                        !mod_diags.is_empty(),
                                        "[{}] modular check passed unexpectedly",
                                        v.name
                                    );
                                    if let Some(needle) = &v.contains {
                                        assert!(
                                            mod_diags.iter().any(|d| d.contains(needle)),
                                            "[{}] modular check expected `{needle}` in {mod_diags:?}",
                                            v.name
                                        );
                                    }
                                }
                                match program.flatten(Some(start), &v.args) {
                                    Err(refusals) => {
                                        refusals.0.into_iter().map(|d| d.to_string()).collect()
                                    }
                                    Ok(flat) => {
                                        flat.check().into_iter().map(|d| d.to_string()).collect()
                                    }
                                }
                            }
                        },
                    }
                }
            }
        };
        if v.ok {
            assert!(
                diagnostics.is_empty(),
                "[{}] expected pass, got: {diagnostics:?}",
                v.name
            );
        } else {
            assert!(
                !diagnostics.is_empty(),
                "[{}] expected refusal/check error, but passed",
                v.name
            );
            if let Some(needle) = &v.contains {
                assert!(
                    diagnostics.iter().any(|d| d.contains(needle)),
                    "[{}] expected `{needle}` in {diagnostics:?}",
                    v.name
                );
            }
        }
    }
}

#[derive(Deserialize)]
struct ExpectedEnd {
    state: String,
    outcome: Val,
}

#[derive(Deserialize)]
struct StepTransition {
    state: String,
    outcome: Val,
    expect_pending: Option<Vec<Task>>,
    expect_end: Option<ExpectedEnd>,
    #[serde(default)]
    expect_refused: bool,
}

#[derive(Deserialize)]
struct StepTrace {
    name: String,
    initial_pending: Option<Vec<Task>>,
    initial_end: Option<ExpectedEnd>,
    #[serde(default)]
    steps: Vec<StepTransition>,
}

#[derive(Deserialize)]
struct StepVector {
    name: String,
    source: String,
    #[serde(default)]
    modules: BTreeMap<String, String>,
    start: String,
    #[serde(default)]
    args: BTreeMap<String, Val>,
    flat: serde_json::Value,
    traces: Vec<StepTrace>,
}

fn assert_position_roundtrip(pos: &Position, label: &str) -> Position {
    let val = serde_json::to_value(pos).unwrap();
    assert_eq!(
        val["schema_version"], SCHEMA_VERSION,
        "{label}: position schema_version"
    );
    let round: Position = serde_json::from_value(val).unwrap();
    assert_eq!(&round, pos, "{label}: position JSON round-trip");
    round
}

#[test]
fn conformance_step() {
    let dir = root().join("step");
    let mut entries: Vec<PathBuf> = fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension() == Some("json".as_ref()))
        .collect();
    entries.sort();
    assert!(!entries.is_empty());

    for path in entries {
        let vector: StepVector = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        // 1. Compiler check: source flattens to exact golden v2 Flat IR JSON.
        let program = load_program(&vector.source, &vector.modules);
        let compiled = program
            .flatten(Some(&vector.start), &vector.args)
            .unwrap_or_else(|e| panic!("[{}] flatten failed: {e}", vector.name));
        assert!(compiled.check().is_empty(), "[{}]", vector.name);
        assert_eq!(
            serde_json::to_value(&compiled).unwrap(),
            vector.flat,
            "[{}] compiled Flat JSON differs from golden IR",
            vector.name
        );

        // 2. Standalone IR runtime check: deserialize golden Flat JSON directly
        // and execute every trace against it.
        let flat: Flat = serde_json::from_value(vector.flat).unwrap();
        assert!(flat.check().is_empty());
        assert_eq!(flat.check_runnable(), Ok(()));

        for trace in &vector.traces {
            let label = format!("{}/{}", vector.name, trace.name);
            let mut pos = flat.start().unwrap();
            pos = assert_position_roundtrip(&pos, &format!("{label}#start"));
            match (&trace.initial_pending, &trace.initial_end) {
                (Some(expected), None) => match flat.at(&pos) {
                    At::Pending(tasks) => assert_eq!(&tasks, expected, "{label}#start"),
                    other => panic!("{label}#start: expected pending, got {other:?}"),
                },
                (None, Some(expected)) => match flat.at(&pos) {
                    At::End(state, outcome) => {
                        assert_eq!(state, expected.state, "{label}#start end state");
                        assert_eq!(outcome, &expected.outcome, "{label}#start end outcome");
                    }
                    other => panic!("{label}#start: expected end, got {other:?}"),
                },
                _ => panic!("{label}: set either initial_pending or initial_end"),
            }

            for (index, step) in trace.steps.iter().enumerate() {
                let step_label = format!("{label}#step{index}");
                let result = flat.next(&pos, &step.state, &step.outcome);
                if step.expect_refused {
                    assert!(
                        result.is_err(),
                        "{step_label}: expected Refused, got {result:?}"
                    );
                    continue;
                }
                pos = result.unwrap_or_else(|e| panic!("{step_label}: unexpected refusal: {e}"));
                pos = assert_position_roundtrip(&pos, &step_label);
                match (&step.expect_pending, &step.expect_end) {
                    (Some(expected), None) => match flat.at(&pos) {
                        At::Pending(tasks) => assert_eq!(&tasks, expected, "{step_label}"),
                        other => panic!("{step_label}: expected pending, got {other:?}"),
                    },
                    (None, Some(expected)) => match flat.at(&pos) {
                        At::End(state, outcome) => {
                            assert_eq!(state, expected.state, "{step_label} end state");
                            assert_eq!(outcome, &expected.outcome, "{step_label} end outcome");
                        }
                        other => panic!("{step_label}: expected end, got {other:?}"),
                    },
                    _ => panic!("{step_label}: set expect_pending, expect_end, or expect_refused"),
                }
            }
        }
    }
}

#[derive(Deserialize)]
struct ExploreVector {
    name: String,
    source: String,
    #[serde(default)]
    modules: BTreeMap<String, String>,
    start: String,
    #[serde(default)]
    args: BTreeMap<String, Val>,
    expected: Exploration,
}

#[test]
fn conformance_explore() {
    let path = root().join("explore/vectors.json");
    let vectors: Vec<ExploreVector> =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert!(!vectors.is_empty());
    for v in vectors {
        let program = load_program(&v.source, &v.modules);
        let flat = program
            .flatten(Some(&v.start), &v.args)
            .unwrap_or_else(|e| panic!("[{}] flatten failed: {e}", v.name));
        assert!(flat.check().is_empty(), "[{}]", v.name);
        let found = flat.explore();
        assert_eq!(found, v.expected, "[{}] exploration", v.name);
    }
}
