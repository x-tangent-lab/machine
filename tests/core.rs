//! Exercises the pure platform-independent core (`--no-default-features`):
//! in-memory module loading (`Program::of`), validation (`check_all`, `check`,
//! `check_runnable`, `shell_check`), exploration, DOT generation, formatting,
//! and pure step-by-step execution without any filesystem, thread, or shell API.

use std::collections::BTreeMap;
use std::path::PathBuf;

use machine::syntax::Head;
use machine::{At, Does, Program, Stopped, Val, format, format_module, parse};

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
    assert_eq!(program.check_all(&BTreeMap::new()), Vec::<String>::new());

    // Missing TARGET is checkable, and caught by `check_runnable` in pure core.
    let unrunnable = program.flatten(Some("flow"), &BTreeMap::new()).unwrap();
    assert_eq!(unrunnable.machine(), "flow");
    assert_eq!(unrunnable.item(), None);
    assert_eq!(unrunnable.check(), Vec::<String>::new());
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
    assert_eq!(flat.check(), Vec::<String>::new());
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
}
