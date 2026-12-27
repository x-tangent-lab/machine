//! Exercises the pure platform-independent core (`--no-default-features`):
//! in-memory module loading (`Program::of`), validation (`check_all`, `check`,
//! `check_runnable`, `shell_check`), exploration, DOT generation, formatting,
//! and pure step-by-step execution without any filesystem, thread, or shell API.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use machine::syntax::Head;
use machine::{
    At, Diagnostic, Does, Doing, Exploration, Flat, ParseError, Position, Program, SCHEMA_VERSION,
    Stopped, Task, Val, format, format_module, parse,
};

#[test]
fn pure_core_compiles_checks_explores_and_steps_without_os() {
    let lib = parse(
        r#"
step(NAME) -> @ok(Text) | @fail(Text)
  work 5s: {"step": "{{NAME}}"}
    @ok(OUT: Text)              -> ^@ok(OUT)
    @timeout                    -> ^@fail(NAME)
    *                           -> ^@fail(NAME)
"#,
    )
    .unwrap();
    let entry_src = "\
use std: fail-fast
use lib: step

flow(TARGET) -> @ok(...) | @fail(Text)
  run: fail-fast(a: step(TARGET) & b: step(after) < a & c: step(side))
    @ok as OKS                  -> ^@ok(OKS)
    @fail(WHO)                  -> ^@fail(WHO)
";
    assert_eq!(format(entry_src).unwrap(), entry_src);
    let entry = parse(entry_src).unwrap();
    assert_eq!(format_module(&entry).unwrap(), entry_src);

    let modules = BTreeMap::from([(PathBuf::from("lib.machine"), lib)]);
    let program = Program::of(entry, &modules).unwrap();
    assert!(program.check_all(&BTreeMap::new()).is_empty());

    // Missing TARGET is checkable, and caught by `check_runnable` in pure core.
    let unrunnable = program.flatten(Some("flow"), &BTreeMap::new()).unwrap();
    assert_eq!(unrunnable.machine(), "flow");
    assert_eq!(unrunnable.item(), None);
    assert!(unrunnable.check().is_empty());
    assert_eq!(
        unrunnable.check_runnable(),
        Err(Stopped::Missing {
            state: "run/fail-fast/run/a/work".into(),
            value: "TARGET".into(),
        })
    );
    assert!(!unrunnable.shell_check().is_empty());

    // Supplying TARGET makes the flat machine runnable and steppable purely.
    let flat = program
        .flatten(
            Some("flow"),
            &BTreeMap::from([("TARGET".into(), Val::Text("api".into()))]),
        )
        .unwrap();
    assert!(flat.check().is_empty());
    assert_eq!(flat.check_runnable(), Ok(()));
    assert!(flat.graph().contains("limit 5s"));
    let found = flat.explore();
    assert!(found.ends.contains_key("^@ok(OKS)"), "{found:?}");
    assert!(found.ends.contains_key("^@fail(WHO)"), "{found:?}");
    assert!(found.unreached.is_empty(), "{found:?}");
    assert!(found.untaken.is_empty(), "{found:?}");

    // Pure DAG + early-exit stepping: `a` times out -> `b` becomes `@blocked`,
    // and `fail-fast` immediately exits with `@fail(api)` without waiting on `c`.
    let start = flat.start().unwrap();
    let At::Pending(tasks) = flat.at(&start) else {
        panic!("pending")
    };
    let names: Vec<&str> = tasks.iter().map(|t| t.state.as_str()).collect();
    assert_eq!(
        names,
        ["run/fail-fast/run/a/work", "run/fail-fast/run/c/work"]
    );
    let Does::Parallel(branches) = &flat.states()["run/fail-fast/run"].does else {
        panic!("parallel")
    };
    assert_eq!(branches[0].flat.machine(), "a");
    let ended = flat
        .next(
            &start,
            "run/fail-fast/run/a/work",
            &Val::outcome(Head::Timeout, Vec::new()),
        )
        .unwrap();
    assert_eq!(
        flat.at(&ended),
        At::End(
            "^@fail(WHO)",
            &Val::outcome(Head::Fail, vec![Val::Text("api".into())])
        )
    );

    // Versioned JSON IR invariants: root `Flat` and `Position` carry
    // `"schema_version": 1`, nested branches/positions do not repeat it,
    // missing or unsupported versions are strictly rejected, and `Task`,
    // `Doing`, and `Exploration` round-trip cleanly with humantime durations.
    let flat_val = serde_json::to_value(&flat).unwrap();
    assert_eq!(flat_val["schema_version"], SCHEMA_VERSION);
    let parallel_branches = flat_val["states"]["run/fail-fast/run"]["parallel"]
        .as_array()
        .unwrap();
    for branch in parallel_branches {
        assert!(
            branch.get("schema_version").is_none(),
            "nested branch should omit schema_version: {branch}"
        );
    }
    assert_eq!(
        serde_json::from_value::<Flat>(flat_val.clone()).unwrap(),
        flat
    );
    let mut missing_flat = flat_val.clone();
    missing_flat
        .as_object_mut()
        .unwrap()
        .remove("schema_version");
    assert!(serde_json::from_value::<Flat>(missing_flat).is_err());
    let mut future_flat = flat_val;
    future_flat["schema_version"] = serde_json::json!(SCHEMA_VERSION + 1);
    let err = serde_json::from_value::<Flat>(future_flat).unwrap_err();
    assert!(
        err.to_string().contains("unsupported schema_version"),
        "{err}"
    );

    let pos_val = serde_json::to_value(&start).unwrap();
    assert_eq!(pos_val["schema_version"], SCHEMA_VERSION);
    for branch in pos_val["branches"].as_array().unwrap() {
        if let Some(active) = branch.get("active") {
            assert!(
                active.get("schema_version").is_none(),
                "nested active branch position should omit schema_version: {active}"
            );
        }
    }
    assert_eq!(
        serde_json::from_value::<Position>(pos_val.clone()).unwrap(),
        start
    );
    let mut missing_pos = pos_val.clone();
    missing_pos
        .as_object_mut()
        .unwrap()
        .remove("schema_version");
    assert!(serde_json::from_value::<Position>(missing_pos).is_err());
    let mut future_pos = pos_val;
    future_pos["schema_version"] = serde_json::json!(99);
    let err = serde_json::from_value::<Position>(future_pos).unwrap_err();
    assert!(
        err.to_string().contains("unsupported schema_version"),
        "{err}"
    );

    // `Task`, `Doing` (with `humantime_serde` duration), and `Exploration` round-trip.
    let task = &tasks[0];
    let task_val = serde_json::to_value(task).unwrap();
    assert_eq!(task_val["limit"], "5s");
    assert_eq!(serde_json::from_value::<Task>(task_val).unwrap(), *task);

    let wait_doing = Doing::Wait {
        about: serde_json::json!("Approve?"),
        limit: Some(std::time::Duration::from_secs(90)),
        answers: vec!["yes".into(), "no".into()],
    };
    let wait_val = serde_json::to_value(&wait_doing).unwrap();
    assert_eq!(wait_val["wait"]["limit"], "1m 30s");
    assert_eq!(
        serde_json::from_value::<Doing>(wait_val).unwrap(),
        wait_doing
    );

    let exp_val = serde_json::to_value(&found).unwrap();
    assert_eq!(
        serde_json::from_value::<Exploration>(exp_val).unwrap(),
        found
    );

    // Structured diagnostics preserve exact file/line/state/message fields and
    // round-trip through JSON alongside `ParseError`.
    let bad_arm = parse("top -> @ok\n  run: $ true\n    @ok -> ^@ok\n").unwrap();
    let refusals = Program::of(bad_arm, &BTreeMap::new())
        .unwrap()
        .flatten(Some("top"), &BTreeMap::new())
        .unwrap_err();
    assert_eq!(refusals.diagnostics().len(), 1);
    let d = &refusals.diagnostics()[0];
    assert_eq!(d.file.as_deref(), Some("entry.machine"));
    assert_eq!(d.line, Some(2));
    assert_eq!(d.state, None);
    assert!(d.message.contains("no arm takes"), "{d}");
    assert_eq!(d.to_string(), format!("entry.machine:2: {}", d.message));
    assert_eq!(
        serde_json::from_value::<Diagnostic>(serde_json::to_value(d).unwrap()).unwrap(),
        *d
    );

    let uncapped =
        parse("top -> @ok\n  spin: $ true\n    @ok -> spin\n    @fail -> ^@ok\n").unwrap();
    let loop_flat = Program::of(uncapped, &BTreeMap::new())
        .unwrap()
        .flatten(Some("top"), &BTreeMap::new())
        .unwrap();
    let check_diags = loop_flat.check();
    assert_eq!(check_diags.len(), 1);
    let cd = &check_diags[0];
    assert_eq!(cd.file, None);
    assert_eq!(cd.line, None);
    assert_eq!(cd.state.as_deref(), Some("spin"));
    assert!(cd.message.contains("can go round for ever"), "{cd}");
    assert_eq!(
        serde_json::from_value::<Diagnostic>(serde_json::to_value(cd).unwrap()).unwrap(),
        *cd
    );

    let parse_err = parse("top = (\n").unwrap_err();
    assert_eq!(
        serde_json::from_value::<ParseError>(serde_json::to_value(&parse_err).unwrap()).unwrap(),
        parse_err
    );
}

#[test]
fn deserialized_corrupt_flat_and_position_never_panic() {
    // 1. Missing `start` state in a hand-edited `Flat` JSON.
    let missing_start: Flat = serde_json::from_value(serde_json::json!({
        "schema_version": SCHEMA_VERSION,
        "machine": "broken",
        "start": "ghost",
        "states": {
            "^@ok": { "end": {} }
        }
    }))
    .unwrap();
    let diags = missing_start.check();
    assert!(
        diags
            .iter()
            .any(|d| d.message.contains("start state `ghost` does not exist")),
        "{diags:?}"
    );
    assert!(missing_start.start().is_err());
    let exp = missing_start.explore();
    assert!(!exp.refused.is_empty(), "{exp:?}");
    let _ = missing_start.graph();

    // 2. Dangling arm target in a hand-edited `Flat` JSON.
    let dangling_target: Flat = serde_json::from_value(serde_json::json!({
        "schema_version": SCHEMA_VERSION,
        "machine": "dangling",
        "start": "a",
        "states": {
            "a": {
                "work": { "data": { "other": 1 } },
                "arms": [{
                    "patterns": [{ "anything": {} }],
                    "written": "*",
                    "to": { "enter": { "state": "missing-state" } }
                }]
            }
        }
    }))
    .unwrap();
    let diags = dangling_target.check();
    assert!(
        diags.iter().any(|d| d
            .message
            .contains("refers to unknown state `missing-state`")),
        "{diags:?}"
    );
    let pos = dangling_target.start().unwrap();
    assert!(dangling_target.next(&pos, "a", &Val::ok()).is_err());

    // 3. Mismatched `Position` state and mismatched `Parallel` branch count.
    let src = "use std: all\na = $ true\nb = $ true\ntop = all(a & b)\n";
    let flat = Program::of(parse(src).unwrap(), &BTreeMap::new())
        .unwrap()
        .flatten(Some("top"), &BTreeMap::new())
        .unwrap();

    let bad_state_pos: Position = serde_json::from_value(serde_json::json!({
        "schema_version": SCHEMA_VERSION,
        "state": "nonexistent"
    }))
    .unwrap();
    assert!(flat.validate_position(&bad_state_pos).is_err());
    assert_eq!(flat.at(&bad_state_pos), At::Pending(Vec::new()));
    assert!(
        flat.next(&bad_state_pos, "nonexistent", &Val::ok())
            .is_err()
    );

    let bad_branches_pos: Position = serde_json::from_value(serde_json::json!({
        "schema_version": SCHEMA_VERSION,
        "state": "run",
        "branches": []
    }))
    .unwrap();
    assert!(flat.validate_position(&bad_branches_pos).is_err());
    assert!(flat.next(&bad_branches_pos, "run/a", &Val::ok()).is_err());

    // 4. Corrupt deserialized `BranchDep` (empty group / out-of-range index) is
    //    flagged by `Flat::check` and never panics in `graph()` or `start()`.
    let bad_dep_flat: Flat = serde_json::from_value(serde_json::json!({
        "schema_version": SCHEMA_VERSION,
        "machine": "bad-dep",
        "start": "run",
        "states": {
            "run": {
                "parallel": [
                    {
                        "machine": "a",
                        "start": "a/end",
                        "states": { "a/end": { "end": {} } },
                        "after": { "any": [] }
                    },
                    {
                        "machine": "b",
                        "start": "b/end",
                        "states": { "b/end": { "end": {} } },
                        "after": { "on": { "branch": 99 } }
                    }
                ],
                "arms": [{
                    "patterns": [{ "anything": {} }],
                    "written": "*",
                    "to": { "end": { "state": "^@ok", "outcome": { "known": { "kind": "@ok", "values": [] } } } }
                }]
            },
            "^@ok": { "end": {} }
        }
    }))
    .unwrap();
    let bad_dep_diags = bad_dep_flat.check();
    assert!(
        bad_dep_diags
            .iter()
            .any(|d| d.message.contains("empty dependency group")),
        "{bad_dep_diags:?}"
    );
    assert!(
        bad_dep_diags
            .iter()
            .any(|d| d.message.contains("branch 99")),
        "{bad_dep_diags:?}"
    );
    let _ = bad_dep_flat.graph();
}

#[test]
fn guide_examples_parse_format_and_check() {
    let guide_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/guide.md");
    let guide = std::fs::read_to_string(&guide_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", guide_path.display()));
    let mut lines = guide.lines().enumerate().peekable();
    let mut pending_refuse: Option<String> = None;
    let mut pending_modules: Vec<String> = Vec::new();
    let mut collected_modules: Vec<(String, String)> = Vec::new();
    let mut valid_count = 0usize;
    let mut refuse_count = 0usize;

    let check_program = |label: &str, entry_src: &str, libs: &[(String, String)]| {
        assert_eq!(
            format(entry_src).unwrap_or_else(|e| panic!("{label}: format failed: {e}")),
            entry_src,
            "{label}: docs/guide.md example is not in canonical `machine fmt` layout"
        );
        let entry = parse(entry_src).unwrap_or_else(|e| panic!("{label}: parse failed: {e}"));
        let mut modules = BTreeMap::new();
        for (name, src) in libs {
            assert_eq!(
                format(src).unwrap_or_else(|e| panic!("{label} ({name}): format failed: {e}")),
                *src,
                "{label} ({name}): docs/guide.md module is not in canonical `machine fmt` layout"
            );
            let parsed =
                parse(src).unwrap_or_else(|e| panic!("{label} ({name}): parse failed: {e}"));
            modules.insert(PathBuf::from(name), parsed);
        }
        let machine_names: Vec<String> = entry
            .definitions
            .iter()
            .filter_map(|def| match def {
                machine::syntax::Definition::Machine(m) => Some(m.name.clone()),
                _ => None,
            })
            .collect();
        let program =
            Program::of(entry, &modules).unwrap_or_else(|e| panic!("{label}: load failed: {e}"));
        let diags = program.check_all(&BTreeMap::new());
        assert!(
            diags.is_empty(),
            "{label}: unexpected check_all diagnostics: {diags:?}"
        );
        for name in machine_names {
            let flat = program
                .flatten(Some(&name), &BTreeMap::new())
                .unwrap_or_else(|e| panic!("{label} ({name}): flatten failed: {e}"));
            let flat_diags = flat.check();
            assert!(
                flat_diags.is_empty(),
                "{label} ({name}): unexpected Flat::check diagnostics: {flat_diags:?}"
            );
        }
    };

    while let Some((idx, line)) = lines.next() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed
            .strip_prefix("<!-- refuse:")
            .and_then(|s| s.strip_suffix("-->"))
        {
            pending_refuse = Some(rest.trim().to_owned());
            continue;
        }
        if let Some(rest) = trimmed
            .strip_prefix("<!-- module-set:")
            .and_then(|s| s.strip_suffix("-->"))
        {
            pending_modules = rest.split(',').map(|s| s.trim().to_owned()).collect();
            collected_modules.clear();
            continue;
        }
        if trimmed == "```machine" {
            let start_line = idx + 1;
            let mut block = String::new();
            for (_, body_line) in lines.by_ref() {
                if body_line.trim() == "```" {
                    break;
                }
                block.push_str(body_line);
                block.push('\n');
            }
            if let Some(expected) = pending_refuse.take() {
                let parsed = parse(&block).unwrap_or_else(|e| {
                    panic!("docs/guide.md line {start_line}: refused example failed to parse: {e}")
                });
                let program = Program::of(parsed, &BTreeMap::new()).unwrap_or_else(|e| {
                    panic!("docs/guide.md line {start_line}: refused example failed to load: {e}")
                });
                let diags = program.check_all(&BTreeMap::new());
                assert!(
                    diags.iter().any(|d| d.message.contains(&expected)),
                    "docs/guide.md line {start_line}: expected refusal containing `{expected}`, got {diags:?}"
                );
                refuse_count += 1;
            } else if !pending_modules.is_empty() {
                let name = pending_modules.remove(0);
                collected_modules.push((name, block));
                if pending_modules.is_empty() {
                    let (entry_name, entry_src) = collected_modules.pop().expect("entry module");
                    check_program(
                        &format!("docs/guide.md line {start_line} ({entry_name})"),
                        &entry_src,
                        &collected_modules,
                    );
                    collected_modules.clear();
                    valid_count += 1;
                }
            } else {
                check_program(&format!("docs/guide.md line {start_line}"), &block, &[]);
                valid_count += 1;
            }
        }
    }

    assert!(pending_refuse.is_none(), "dangling refuse directive");
    assert!(pending_modules.is_empty(), "incomplete module-set");
    assert!(valid_count >= 7, "expected >= 7 valid guide examples");
    assert!(refuse_count >= 5, "expected >= 5 refused guide examples");
}
