//! Runtime and CLI integration tests: executing commands via `Running::shell`,
//! answering waits via `answer`, saving and resuming runs with parallel waits
//! and deadlines, and consecutive stdin answer delivery without races.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use machine::syntax::Head;
use machine::{
    Cancel, Doing, Program, Ran, RunOptions, Running, ShellOptions, Stopped, Stream, Task, Val,
    answer,
};
use serde_json::json;

fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("run")
        .join(format!("{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// `Running::shell` captures stdout/stderr (stripping only the final newline),
/// reports exit status, signals (`128 + sig`) and missing binaries (`127`),
/// prepends `prefix` without shell interpolation, invokes `before`/`after`
/// hooks without altering outcomes, and numbers per-state log files from 1.
#[test]
fn running_shell_outcomes_prefix_hooks_and_logs() {
    let dir = scratch("shell");
    let logs = dir.join("logs");
    let running = Running {
        show: false,
        logs: Some(logs.clone()),
        prefix: vec!["env".into(), "PREFIX_MARK=from-prefix".into()],
        before: Some("printf 'before:%s|%s' \"$MACHINE_STATE\" \"$MACHINE_WORK\"; exit 3".into()),
        after: Some("printf 'after:%s' \"$MACHINE_OUTCOME\"".into()),
        ..Running::default()
    };

    // Exit 0 strips trailing newline while preserving internal newlines, sees
    // both task environment and prefix environment, and ignores failing `before`.
    let ok_task = Task::new(
        "build/step",
        Doing::Command {
            line: "printf '%s\\n%s\\n' \"$GREET\" \"$PREFIX_MARK\"; printf 'warn\\n' >&2".into(),
            environment: vec![("GREET".into(), "hello".into())],
        },
    );
    let out = running.shell(&ok_task);
    assert_eq!(
        out,
        Val::outcome(
            Head::Ok,
            vec![
                Val::Text("hello\nfrom-prefix".into()),
                Val::Text("warn".into()),
            ]
        )
    );
    assert_eq!(
        fs::read_to_string(logs.join("build/step/1.out")).unwrap(),
        "hello\nfrom-prefix\n"
    );
    assert_eq!(
        fs::read_to_string(logs.join("build/step/1.err")).unwrap(),
        "warn\n"
    );
    assert!(
        fs::read_to_string(logs.join("build/step/1.before.out"))
            .unwrap()
            .starts_with("before:build/step|")
    );
    let after_log = fs::read_to_string(logs.join("build/step/1.after.out")).unwrap();
    assert!(after_log.contains("\"kind\":\"@ok\""), "{after_log}");

    // Second run of the same state uses log number 2.
    let _ = running.shell(&ok_task);
    assert!(logs.join("build/step/2.out").exists());

    // Non-zero exit returns `@fail(code, out, err)`.
    let plain = Running {
        show: false,
        ..Running::default()
    };
    let fail_task = Task::new(
        "fail",
        Doing::Command {
            line: "printf 'out'; printf 'err' >&2; exit 7".into(),
            environment: Vec::new(),
        },
    );
    assert_eq!(
        plain.shell(&fail_task),
        Val::outcome(
            Head::Fail,
            vec![
                Val::Number(7),
                Val::Text("out".into()),
                Val::Text("err".into()),
            ]
        )
    );

    // Signal termination uses shell convention `128 + signal` (SIGKILL = 9 -> 137).
    let sig_task = Task::new(
        "sig",
        Doing::Command {
            line: "kill -9 $$".into(),
            environment: Vec::new(),
        },
    );
    assert_eq!(
        plain.shell(&sig_task),
        Val::outcome(
            Head::Fail,
            vec![
                Val::Number(137),
                Val::Text(String::new()),
                Val::Text(String::new()),
            ]
        )
    );

    // Unstartable binary fails with exit status 127 and an error message.
    let missing_bin = Task::new(
        "missing",
        Doing::Arguments {
            arguments: vec!["/nonexistent/machine-test-program".into()],
            environment: Vec::new(),
        },
    );
    let Val::Outcome {
        head: Head::Fail,
        values,
    } = plain.shell(&missing_bin)
    else {
        panic!("expected failure")
    };
    assert_eq!(values[0], Val::Number(127));
    assert_eq!(values[1], Val::Text(String::new()));
    assert!(matches!(&values[2], Val::Text(err) if !err.is_empty()));
}

/// `answer` returns the first trimmed non-empty line, `None` on empty output,
/// `@fail` on non-zero exit, and `@timeout` when the deadline passes.
#[test]
fn answer_command_handles_reply_empty_failure_and_timeout() {
    let doing = Doing::Wait {
        about: json!("Approve release?"),
        limit: Some(Duration::from_secs(60)),
        answers: vec!["yes".into(), "no".into()],
    };

    // First non-empty trimmed line, with expected MACHINE_* env variables.
    let reply = answer(
        "printf '\\n  %s|%s|%s|%s  \\nignored\\n' \"$MACHINE_STATE\" \"$MACHINE_ABOUT\" \"$MACHINE_ANSWERS\" \"$MACHINE_LIMIT\"",
        "approve",
        &doing,
        Some(Duration::from_secs(5)),
    );
    assert_eq!(
        reply,
        Some(Val::outcome(
            Head::Ok,
            vec![Val::Text("approve|Approve release?|yes no|1m".into())]
        ))
    );

    // Empty stdout means asked elsewhere -> `None`.
    assert_eq!(answer("true", "approve", &doing, None), None);

    // Non-zero exit -> `@fail`.
    assert_eq!(answer("exit 2", "approve", &doing, None), Some(Val::fail()));

    // Exceeding limit -> `@timeout`.
    assert_eq!(
        answer(
            "sleep 5",
            "approve",
            &doing,
            Some(Duration::from_millis(50))
        ),
        Some(Val::outcome(Head::Timeout, Vec::new()))
    );
}

#[cfg(unix)]
fn process_alive(pid: i32) -> bool {
    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    unsafe { kill(pid, 0) == 0 }
}

/// Waits briefly until `path` holds a parseable PID written by a spawned shell.
#[cfg(unix)]
fn wait_for_pid(path: &Path) -> i32 {
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if let Ok(text) = fs::read_to_string(path)
            && let Ok(pid) = text.trim().parse::<i32>()
            && pid > 0
        {
            return pid;
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for pid file {}", path.display());
}

/// `Flat::check_runnable`, `Flat::run_with` work-only concurrency, `Running`
/// `dir`/`env` isolation, and line-buffered `on_output` streaming hooks.
#[test]
fn check_runnable_concurrency_dir_env_and_streaming() {
    let dir = scratch("run-options");
    let file = dir.join("flow.machine");
    fs::write(
        &file,
        r#"
use std: all

need(VAL) = $ echo "$VAL"
open-runner(job: @ok | @fail(...)) = job

work(NAME) = $ echo "$NAME"
waiter -> @ok | @fail
  ask: ? "Go?"
    @ok(yes)                    -> ^@ok
    *                           -> ^@fail

mixed -> @ok | @fail(...)
  both: all(work(NAME = a & b & c) & waiter & waiter)
    @ok                         -> ^@ok
    @fail as F                  -> ^F
"#,
    )
    .unwrap();
    let program = Program::load(&file, &[]).unwrap();

    // `check_runnable` catches missing values and open machine parameters.
    let missing = program.flatten(Some("need"), &BTreeMap::new()).unwrap();
    assert!(matches!(
        missing.check_runnable(),
        Err(Stopped::Missing { ref value, .. }) if value == "VAL"
    ));
    let open = program
        .flatten(Some("open-runner"), &BTreeMap::new())
        .unwrap();
    assert!(matches!(open.check_runnable(), Err(Stopped::Open(_))));

    // `concurrency = Some(1)` bounds work tasks to 1 while both waits run
    // immediately without deadlocking or starving work.
    let flat = program.flatten(Some("mixed"), &BTreeMap::new()).unwrap();
    flat.check_runnable().unwrap();
    let active_work = AtomicUsize::new(0);
    let max_work = AtomicUsize::new(0);
    let waits_started = Arc::new(AtomicUsize::new(0));
    let saw_concurrent = Arc::new(Mutex::new(Vec::new()));
    let ran = flat
        .run_with(
            flat.start().unwrap(),
            &RunOptions::new().concurrency(1),
            |_task, ctx| {
                let now = active_work.fetch_add(1, Ordering::SeqCst) + 1;
                max_work.fetch_max(now, Ordering::SeqCst);
                saw_concurrent.lock().unwrap().push(ctx.concurrent);
                thread::sleep(Duration::from_millis(25));
                active_work.fetch_sub(1, Ordering::SeqCst);
                Val::ok()
            },
            |_task, _ctx| {
                waits_started.fetch_add(1, Ordering::SeqCst);
                // Block until BOTH waits have started while work is capped at 1.
                let deadline = Instant::now() + Duration::from_secs(3);
                while waits_started.load(Ordering::SeqCst) < 2 && Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(5));
                }
                assert_eq!(waits_started.load(Ordering::SeqCst), 2);
                Some(Val::outcome(Head::Ok, vec![Val::Text("yes".into())]))
            },
        )
        .unwrap();
    assert!(matches!(
        ran,
        Ran::Ended(_, Val::Outcome { head: Head::Ok, .. })
    ));
    assert_eq!(max_work.load(Ordering::SeqCst), 1);
    assert!(saw_concurrent.lock().unwrap().iter().all(|&c| !c));

    // `Running.dir` and `Running.env` isolate working dir and base env (with
    // state env taking precedence), and `on_output` streams lines + partial EOF.
    let workdir = dir.join("sub");
    fs::create_dir_all(&workdir).unwrap();
    let running = Running {
        show: false,
        dir: Some(workdir.clone()),
        env: BTreeMap::from([
            ("BASE".into(), "from-base".into()),
            ("OVERRIDE".into(), "from-base".into()),
        ]),
        ..Running::default()
    };
    let task = Task::new(
        "stream/test",
        Doing::Command {
            line: "printf '%s\\n%s|%s' \"$(pwd -P)\" \"$BASE\" \"$OVERRIDE\"; printf 'err-line\\npartial' >&2".into(),
            environment: vec![("OVERRIDE".into(), "from-state".into())],
        },
    );
    let lines: Mutex<Vec<(String, Stream, String)>> = Mutex::new(Vec::new());
    let hook = |state: &str, stream: Stream, line: &str| {
        lines
            .lock()
            .unwrap()
            .push((state.to_owned(), stream, line.to_owned()));
    };
    let out = running.shell_with(&task, &ShellOptions::new().on_output(&hook));
    let canonical = fs::canonicalize(&workdir).unwrap();
    assert_eq!(
        out,
        Val::outcome(
            Head::Ok,
            vec![
                Val::Text(format!("{}\nfrom-base|from-state", canonical.display())),
                Val::Text("err-line\npartial".into()),
            ]
        )
    );
    let collected = lines.into_inner().unwrap();
    assert!(collected.contains(&(
        "stream/test".into(),
        Stream::Stdout,
        canonical.display().to_string()
    )));
    assert!(collected.contains(&(
        "stream/test".into(),
        Stream::Stdout,
        "from-base|from-state".into()
    )));
    assert!(collected.contains(&("stream/test".into(), Stream::Stderr, "err-line".into())));
    assert!(collected.contains(&("stream/test".into(), Stream::Stderr, "partial".into())));
}

/// Cancelling a run and timing out `answer` both kill entire Unix process
/// groups, leaving no orphaned grandchildren behind.
#[cfg(unix)]
#[test]
fn cancel_and_answer_timeout_kill_process_groups() {
    let dir = scratch("pgid");
    let pid_file = dir.join("grandchild.pid");
    let machine_file = dir.join("sleep.machine");
    fs::write(
        &machine_file,
        format!(
            "top = $ sleep 30 & echo $! > {}; wait\n",
            pid_file.display()
        ),
    )
    .unwrap();
    let flat = Program::load(&machine_file, &[])
        .unwrap()
        .flatten(Some("top"), &BTreeMap::new())
        .unwrap();
    let cancel = Cancel::new();
    let trigger = cancel.clone();
    let pid_watch = pid_file.clone();
    let handle = thread::spawn(move || {
        let pid = wait_for_pid(&pid_watch);
        assert!(process_alive(pid));
        trigger.cancel();
        pid
    });
    let running = Running {
        show: false,
        ..Running::default()
    };
    let result = flat.run_with(
        flat.start().unwrap(),
        &RunOptions::new().cancel(cancel),
        |task, ctx| running.shell_with(task, &ShellOptions::new().cancel(&ctx.cancel)),
        |_, _| None,
    );
    let grandchild = handle.join().unwrap();
    assert!(matches!(result, Err(Stopped::Cancelled(_))), "{result:?}");
    thread::sleep(Duration::from_millis(50));
    assert!(
        !process_alive(grandchild),
        "grandchild {grandchild} survived cancel"
    );

    // `answer` timeout also kills grandchildren in the command's process group.
    let ans_pid = dir.join("answer-child.pid");
    let doing = Doing::Wait {
        about: json!("Slow?"),
        limit: Some(Duration::from_millis(150)),
        answers: Vec::new(),
    };
    let cmd = format!("sleep 30 & echo $! > {}; wait", ans_pid.display());
    assert_eq!(
        answer(&cmd, "ask", &doing, Some(Duration::from_millis(150))),
        Some(Val::outcome(Head::Timeout, Vec::new()))
    );
    let child_pid = wait_for_pid(&ans_pid);
    thread::sleep(Duration::from_millis(50));
    assert!(
        !process_alive(child_pid),
        "answer grandchild {child_pid} survived timeout"
    );
}

/// Per-step work timeouts and `!` early-exit arms (`fail-fast`, `race`)
/// terminate grandchild process groups, let subsequent states run, and handle
/// immediate loop re-entry without stale completion races.
#[cfg(unix)]
#[test]
fn step_timeout_and_early_exit_cancel_process_groups() {
    let dir = scratch("step-timeout-and-early");
    let timeout_pid = dir.join("timeout.pid");
    let ff_pid = dir.join("ff.pid");
    let cleanup_marker = dir.join("cleanup.done");
    let race_pid = dir.join("race.pid");
    let retry_log = dir.join("retry.log");
    let file = dir.join("flow.machine");
    fs::write(
        &file,
        format!(
            r#"
use std: fail-fast, race

timed -> @ok(timed-out) | @fail(...)
  run 150ms: $ sleep 30 & echo $! > {timeout_pid}; wait
    @timeout                    -> ^@ok(timed-out)
    @ok                         -> ^@fail(finished)
    @fail as F                  -> ^F

slow-ff = $ sleep 30 & echo $! > {ff_pid}; wait
fast-fail = $ while [ ! -s {ff_pid} ]; do sleep 0.01; done; exit 7

ff-then-cleanup -> @ok(cleaned) | @fail(...)
  run: fail-fast(slow-ff & fast-fail)
    @ok                         -> ^@fail(unexpected)
    @fail                       -> cleanup
  cleanup: $ echo cleaned > {cleanup_marker}
    @ok                         -> ^@ok(cleaned)
    @fail as F                  -> ^F

slow-race = $ sleep 30 & echo $! > {race_pid}; wait
fast-ok = $ while [ ! -s {race_pid} ]; do sleep 0.01; done; echo won

racer -> @ok(Text) | @fail(...)
  run: race(slow-race & fast-ok)
    @ok(OUT, *)                 -> ^@ok(OUT)
    @fail as F                  -> ^F

slow-retry = $ echo slow >> {retry_log}; sleep 30
fast-retry = $ sleep 0.03; exit 3

retry-ff -> @ok(exhausted) | @fail(...)
  try[2]: fail-fast(slow-retry & fast-retry)
    @ok                         -> ^@fail(unexpected)
    @exhausted                  -> ^@ok(exhausted)
    @fail                       -> try
"#,
            timeout_pid = timeout_pid.display(),
            ff_pid = ff_pid.display(),
            cleanup_marker = cleanup_marker.display(),
            race_pid = race_pid.display(),
            retry_log = retry_log.display(),
        ),
    )
    .unwrap();

    let prog = Program::load(&file, &[]).unwrap();
    let running = Running {
        show: false,
        ..Running::default()
    };
    let run_flat = |start: &str| {
        let flat = prog.flatten(Some(start), &BTreeMap::new()).unwrap();
        assert!(flat.check().is_empty());
        flat.run_with(
            flat.start().unwrap(),
            &RunOptions::default(),
            |task, ctx| running.shell_with(task, &ShellOptions::new().cancel(&ctx.cancel)),
            |_, _| None,
        )
        .unwrap()
    };

    // 1. Per-step work timeout triggers `@timeout` and kills the grandchild PGID.
    let res = run_flat("timed");
    assert_eq!(
        res,
        Ran::Ended(
            "^@ok(timed-out)".into(),
            Val::outcome(Head::Ok, vec![Val::Text("timed-out".into())])
        )
    );
    let pid = wait_for_pid(&timeout_pid);
    thread::sleep(Duration::from_millis(50));
    assert!(!process_alive(pid), "timed-out grandchild {pid} survived");

    // 2. `fail-fast` cancels the slow sibling's PGID and continues to `cleanup`.
    let res = run_flat("ff-then-cleanup");
    assert_eq!(
        res,
        Ran::Ended(
            "^@ok(cleaned)".into(),
            Val::outcome(Head::Ok, vec![Val::Text("cleaned".into())])
        )
    );
    assert_eq!(
        fs::read_to_string(&cleanup_marker).unwrap().trim(),
        "cleaned"
    );
    let pid = wait_for_pid(&ff_pid);
    thread::sleep(Duration::from_millis(50));
    assert!(!process_alive(pid), "fail-fast sibling {pid} survived");

    // 3. `race` cancels the slow sibling's PGID and returns the winner's output.
    let res = run_flat("racer");
    assert_eq!(
        res,
        Ran::Ended(
            "^@ok(OUT)".into(),
            Val::outcome(Head::Ok, vec![Val::Text("won".into())])
        )
    );
    let pid = wait_for_pid(&race_pid);
    thread::sleep(Duration::from_millis(50));
    assert!(!process_alive(pid), "race sibling {pid} survived");

    // 4. Re-entering `fail-fast` in a loop spawns fresh `slow-retry` tasks per
    // visit and cancels each obsolete visit cleanly until `@exhausted`.
    let res = run_flat("retry-ff");
    assert_eq!(
        res,
        Ran::Ended(
            "^@ok(exhausted)".into(),
            Val::outcome(Head::Ok, vec![Val::Text("exhausted".into())])
        )
    );
    let retry_contents = fs::read_to_string(&retry_log).unwrap();
    let slow_runs: Vec<&str> = retry_contents
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    assert_eq!(
        slow_runs.len(),
        2,
        "expected 2 fresh slow runs: {slow_runs:?}"
    );
}

#[cfg(feature = "command")]
mod cli {
    use std::io::Write;
    use std::process::{Command, Output, Stdio};
    use std::thread;
    use std::time::Duration;

    use super::*;

    fn machine_bin(args: &[&str], stdin_data: Option<&str>) -> Output {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_machine"));
        cmd.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
        if stdin_data.is_some() {
            cmd.stdin(Stdio::piped());
        } else {
            cmd.stdin(Stdio::null());
        }
        let mut child = cmd.spawn().unwrap();
        if let Some(data) = stdin_data {
            child
                .stdin
                .take()
                .unwrap()
                .write_all(data.as_bytes())
                .unwrap();
        }
        child.wait_with_output().unwrap()
    }

    /// Saving and resuming with parallel waits: one answered wait advances
    /// while the other pauses with exit 75, refusing overwrite on `run`,
    /// resuming later to completion (exit 0), reprinting ended outcome on
    /// repeat resume, and timing out expired wait deadlines across resume.
    #[test]
    fn cli_save_resume_parallel_waits_and_deadlines() {
        let dir = scratch("cli-save-resume");
        let file = dir.join("flow.machine");
        fs::write(
            &file,
            r#"
use std: all

left -> @ok | @fail
  ask: ? "Left?"
    @ok(yes)                    -> ^@ok
    *                           -> ^@fail

right -> @ok | @fail
  ask: ? "Right?" 1h
    @ok(ok)                     -> ^@ok
    *                           -> ^@fail

top -> @ok | @fail(...)
  both: all(left & right)
    @ok                         -> ^@ok
    @fail as F                  -> ^F
"#,
        )
        .unwrap();
        let save = dir.join("run.json");
        let entry_arg = format!("entry={}", file.display());
        let save_arg = format!("save={}", save.display());

        // Run 1: answer only `left`, so `right` pauses and saves with exit 75.
        let out = machine_bin(
            &["run", &entry_arg, "start=top", &save_arg],
            Some("both/all/run/left/ask yes\n"),
        );
        assert_eq!(out.status.code(), Some(75), "{out:?}");
        assert!(save.exists());

        // Starting a new run over an existing save file fails with 1.
        let overwrite = machine_bin(&["run", &entry_arg, "start=top", &save_arg], None);
        assert_eq!(overwrite.status.code(), Some(1), "{overwrite:?}");

        // Resuming with no answer keeps waiting (exit 75).
        let still_waiting = machine_bin(&["resume", save.to_str().unwrap()], Some(""));
        assert_eq!(still_waiting.status.code(), Some(75), "{still_waiting:?}");

        // Resuming with the remaining answer completes with exit 0.
        let done = machine_bin(
            &["resume", save.to_str().unwrap()],
            Some("both/all/run/right/ask ok\n"),
        );
        assert_eq!(done.status.code(), Some(0), "{done:?}");
        let stdout = String::from_utf8_lossy(&done.stdout);
        assert!(stdout.contains("{\"ended\":\"@ok\"}"), "{stdout}");

        // Re-resuming a completed run reprints the outcome and exits 0.
        let again = machine_bin(&["resume", save.to_str().unwrap()], None);
        assert_eq!(again.status.code(), Some(0), "{again:?}");
        assert_eq!(
            String::from_utf8_lossy(&again.stdout).trim(),
            "{\"ended\":\"@ok\"}"
        );

        // Wait deadline expiration across `resume` produces `@timeout`.
        let expire_file = dir.join("expire.machine");
        fs::write(
            &expire_file,
            r#"
top -> @ok(timed-out) | @fail
  ask: ? "Quick?" 100ms
    @timeout                    -> ^@ok(timed-out)
    *                           -> ^@fail
"#,
        )
        .unwrap();
        let expire_save = dir.join("expire.json");
        let expire_entry = format!("entry={}", expire_file.display());
        let expire_save_arg = format!("save={}", expire_save.display());
        let saved = machine_bin(&["run", &expire_entry, &expire_save_arg], Some(""));
        assert_eq!(saved.status.code(), Some(75), "{saved:?}");
        thread::sleep(Duration::from_millis(200));
        let resumed = machine_bin(&["resume", expire_save.to_str().unwrap()], Some(""));
        assert_eq!(resumed.status.code(), Some(0), "{resumed:?}");
        let stdout = String::from_utf8_lossy(&resumed.stdout);
        assert!(
            stdout.contains("{\"ended\":\"@ok(timed-out)\"}"),
            "{stdout}"
        );
    }

    /// Consecutive stdin answers for a looping wait state are delivered in
    /// order without dropping answers on the background reader thread.
    #[test]
    fn cli_consecutive_stdin_answers_for_looping_wait() {
        let dir = scratch("cli-loop-answers");
        let file = dir.join("loop.machine");
        fs::write(
            &file,
            r#"
top -> @ok | @fail
  ask[5]: ? "Next?" 5s
    @ok(done)                   -> ^@ok
    @ok                         -> ask
    @fail                       -> ^@fail
"#,
        )
        .unwrap();
        let entry_arg = format!("entry={}", file.display());
        let input = "ask one\nask two\nask three\nask done\n";
        for _ in 0..5 {
            let out = machine_bin(&["run", &entry_arg], Some(input));
            assert_eq!(out.status.code(), Some(0), "{out:?}");
            let stdout = String::from_utf8_lossy(&out.stdout);
            assert!(stdout.contains("@ok(one)"), "{stdout}");
            assert!(stdout.contains("@ok(two)"), "{stdout}");
            assert!(stdout.contains("@ok(three)"), "{stdout}");
            assert!(stdout.contains("@ok(done)"), "{stdout}");
            assert!(stdout.contains("{\"ended\":\"@ok\"}"), "{stdout}");
        }
    }

    /// CLI supports `dir`, `env.*`, `concurrency`, auto-tags parallel stderr
    /// lines (leaving single-task output raw), and terminates grandchild
    /// process groups cleanly on `SIGTERM`.
    #[test]
    fn cli_dir_env_auto_tag_and_sigterm_cleanup() {
        let dir = scratch("cli-options");
        let workdir = dir.join("work");
        fs::create_dir_all(&workdir).unwrap();
        let file = dir.join("flow.machine");
        fs::write(
            &file,
            r#"
use std: all

one = $ printf '%s|%s\n' "$(pwd -P)" "$BASE" >&2
a = $ sleep 0.05; printf 'from-a\n' >&2
b = $ sleep 0.05; printf 'from-b\n' >&2
par = all(a & b)
"#,
        )
        .unwrap();
        let entry = format!("entry={}", file.display());
        let dir_arg = format!("dir={}", workdir.display());
        let canonical = fs::canonicalize(&workdir).unwrap();

        // Single-task run stays byte-transparent (no `[state]` prefix) and uses `dir` + `env`.
        let single = machine_bin(
            &["run", &entry, "start=one", &dir_arg, "env.BASE=ok-env"],
            None,
        );
        assert_eq!(single.status.code(), Some(0), "{single:?}");
        let single_err = String::from_utf8_lossy(&single.stderr);
        assert_eq!(single_err, format!("{}|ok-env\n", canonical.display()));

        // Concurrent parallel run auto-prefixes stderr lines with `[<state>] `.
        let par = machine_bin(&["run", &entry, "start=par"], None);
        assert_eq!(par.status.code(), Some(0), "{par:?}");
        let par_err = String::from_utf8_lossy(&par.stderr);
        assert!(par_err.contains("[run/a] from-a\n"), "{par_err}");
        assert!(par_err.contains("[run/b] from-b\n"), "{par_err}");

        // `concurrency=1` runs parallel branches serially -> untagged stderr.
        let serial = machine_bin(&["run", &entry, "start=par", "concurrency=1"], None);
        assert_eq!(serial.status.code(), Some(0), "{serial:?}");
        let serial_err = String::from_utf8_lossy(&serial.stderr);
        assert!(serial_err.contains("from-a\n") && !serial_err.contains("[run/a]"));

        // `concurrency=0` is refused cleanly by `clic` validation (`min = 1`).
        let bad = machine_bin(&["run", &entry, "start=par", "concurrency=0"], None);
        assert_eq!(bad.status.code(), Some(1), "{bad:?}");

        // `SIGTERM` stops the run with 143 and leaves no orphan grandchild.
        #[cfg(unix)]
        {
            unsafe extern "C" {
                fn kill(pid: i32, sig: i32) -> i32;
            }
            let pid_file = dir.join("cli-grandchild.pid");
            let slow = dir.join("slow.machine");
            fs::write(
                &slow,
                format!(
                    "top = $ sleep 30 & echo $! > {}; wait\n",
                    pid_file.display()
                ),
            )
            .unwrap();
            let slow_entry = format!("entry={}", slow.display());
            let mut child = Command::new(env!("CARGO_BIN_EXE_machine"))
                .args(["run", &slow_entry])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let grandchild = wait_for_pid(&pid_file);
            assert!(process_alive(grandchild));
            unsafe {
                kill(child.id() as i32, 15);
            }
            let status = child.wait().unwrap();
            assert_eq!(status.code(), Some(143));
            thread::sleep(Duration::from_millis(50));
            assert!(
                !process_alive(grandchild),
                "CLI grandchild {grandchild} survived SIGTERM"
            );
        }
    }

    /// `machine check` checks every top-level machine in a multi-machine
    /// library when `start` is omitted, and CLI `arg.*` passes TOML arrays and
    /// tables into `[T]` and record parameters.
    #[test]
    fn cli_check_all_libraries_and_toml_list_record_args() {
        let dir = scratch("cli-check-all-and-args");
        let lib = dir.join("lib.machine");
        fs::write(
            &lib,
            r#"
good-one = $ true
good-two -> @ok | @fail
  run: $ true
    @ok                         -> ^@ok
    @fail                       -> ^@fail
"#,
        )
        .unwrap();
        let entry = format!("entry={}", lib.display());
        let ok = machine_bin(&["check", &entry], None);
        assert_eq!(ok.status.code(), Some(0), "{ok:?}");

        // `flatten` without `start` on a multi-machine file still requires `start`.
        let needs_start = machine_bin(&["flatten", &entry], None);
        assert_eq!(needs_start.status.code(), Some(1), "{needs_start:?}");

        // TOML file supplying a list and a record table via `arg.*`.
        let flow = dir.join("flow.machine");
        fs::write(
            &flow,
            r#"
type Pr = (number: Number, url: Text)

show(PR: Pr, TAGS: [Text]) -> @ok
  run: ["printf", "%s:%s:%s", "{{PR.number}}", "{{PR.url}}", "{{TAGS}}"]
    @ok                         -> ^@ok
    @fail                       -> ^@ok
"#,
        )
        .unwrap();
        let toml = dir.join("flow.toml");
        fs::write(
            &toml,
            r#"
entry = "flow.machine"
start = "show"

[arg]
TAGS = ["ci", "release"]

[arg.PR]
number = 7
url = "https://example.test/7"
"#,
        )
        .unwrap();
        let out = machine_bin(&["run", "-c", toml.to_str().unwrap()], None);
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        let stdout = String::from_utf8_lossy(&out.stdout);
        // `{{TAGS}}` splats in `Work::Arguments` -> printf "%s:%s:%s" 7 https://example.test/7 ci release
        assert!(stdout.contains("7:https://example.test/7:ci"), "{stdout}");

        // JSON config file (`-c flow.json`), POSIX `--flag` overrides, `--unset`,
        // `--help`, `--version`, and standard usage exit code 2.
        let json_cfg = dir.join("flow.json");
        fs::write(
            &json_cfg,
            r#"{
  "entry": "flow.machine",
  "start": "show",
  "arg": {
    "TAGS": ["json", "cfg"],
    "PR": { "number": 11, "url": "https://example.test/11" }
  }
}"#,
        )
        .unwrap();
        let out = machine_bin(
            &[
                "run",
                "-c",
                json_cfg.to_str().unwrap(),
                "--arg.PR.number=12",
                "--arg.PR.url=\"12\"",
                "--no-show",
            ],
            None,
        );
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(stdout.contains("12:12:json"), "{stdout}");

        // Leading-zero text stays Text; inline JSON and inline TOML record literals both work.
        let leading_zero = machine_bin(
            &[
                "run",
                "-c",
                json_cfg.to_str().unwrap(),
                "--arg.PR.url=007",
                "--no-show",
            ],
            None,
        );
        assert_eq!(leading_zero.status.code(), Some(0), "{leading_zero:?}");
        assert!(
            String::from_utf8_lossy(&leading_zero.stdout).contains("11:007:json"),
            "{leading_zero:?}"
        );

        let inline_json = machine_bin(
            &[
                "run",
                "-c",
                json_cfg.to_str().unwrap(),
                r#"--arg.PR={"number": 15, "url": "https://example.test/15"}"#,
                "--no-show",
            ],
            None,
        );
        assert_eq!(inline_json.status.code(), Some(0), "{inline_json:?}");
        assert!(
            String::from_utf8_lossy(&inline_json.stdout)
                .contains("15:https://example.test/15:json"),
            "{inline_json:?}"
        );

        let inline_toml = machine_bin(
            &[
                "run",
                "-c",
                json_cfg.to_str().unwrap(),
                r#"--arg.PR={ number = 16, url = "https://example.test/16" }"#,
                "--no-show",
            ],
            None,
        );
        assert_eq!(inline_toml.status.code(), Some(0), "{inline_toml:?}");
        assert!(
            String::from_utf8_lossy(&inline_toml.stdout)
                .contains("16:https://example.test/16:json"),
            "{inline_toml:?}"
        );

        // `--unset` clears an inherited config arg so `check` still passes while `run` refuses missing arg.
        let unset_check = machine_bin(
            &["check", "-c", toml.to_str().unwrap(), "--unset", "arg.TAGS"],
            None,
        );
        assert_eq!(unset_check.status.code(), Some(0), "{unset_check:?}");
        let unset_run = machine_bin(
            &["run", "-c", toml.to_str().unwrap(), "--unset", "arg.TAGS"],
            None,
        );
        assert_eq!(unset_run.status.code(), Some(1), "{unset_run:?}");

        // `--help`, `--version`, and CLI usage error (`exit::USAGE = 2`).
        let help = machine_bin(&["--help"], None);
        assert_eq!(help.status.code(), Some(0), "{help:?}");
        let ver = machine_bin(&["--version"], None);
        assert_eq!(ver.status.code(), Some(0), "{ver:?}");
        assert!(
            String::from_utf8_lossy(&ver.stdout)
                .contains(concat!("machine ", env!("CARGO_PKG_VERSION")))
        );
        let missing_entry = machine_bin(&["check"], None);
        assert_eq!(missing_entry.status.code(), Some(2), "{missing_entry:?}");
        let bad_flag = machine_bin(&["run", "--not-a-flag"], None);
        assert_eq!(bad_flag.status.code(), Some(2), "{bad_flag:?}");
    }

    /// CLI `race(fast-work & slow-wait)` cancels the unanswered wait promptly
    /// even while stdin stays open, exiting 0 instead of hanging.
    #[test]
    fn cli_race_work_and_wait_exits_promptly() {
        let dir = scratch("cli-race-wait");
        let file = dir.join("race.machine");
        fs::write(
            &file,
            r#"
use std: race

fast = $ sleep 0.05; echo done
ask -> @ok(Text) | @fail
  wait: ? "Never answered" 1h
    @ok(ANS)                    -> ^@ok(ANS)
    @fail                       -> ^@fail

top = race(fast & ask)
"#,
        )
        .unwrap();
        let entry = format!("entry={}", file.display());
        let started = std::time::Instant::now();
        let mut child = Command::new(env!("CARGO_BIN_EXE_machine"))
            .args(["run", &entry, "start=top"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // Keep stdin open for the duration of the run so the wait can only
        // terminate via early-exit cancellation.
        let _keep_stdin_open = child.stdin.take();
        let output = child.wait_with_output().unwrap();
        let elapsed = started.elapsed();
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert!(
            elapsed < Duration::from_secs(5),
            "CLI race(fast & wait) took too long: {elapsed:?}"
        );
    }

    /// `machine resume` strictly requires `"schema_version": 1` in saved files.
    #[test]
    fn cli_saved_file_validates_schema_version() {
        let dir = scratch("cli-saved-schema");
        let file = dir.join("wait.machine");
        fs::write(
            &file,
            r#"
ask -> @ok | @fail
  wait: ? "Proceed?"
    @ok                         -> ^@ok
    @fail                       -> ^@fail
"#,
        )
        .unwrap();
        let save = dir.join("run.json");
        let entry = format!("entry={}", file.display());
        let save_arg = format!("save={}", save.display());
        let paused = machine_bin(&["run", &entry, &save_arg], None);
        assert_eq!(paused.status.code(), Some(75), "{paused:?}");

        let mut saved: serde_json::Value =
            serde_json::from_slice(&fs::read(&save).unwrap()).unwrap();
        assert_eq!(saved["schema_version"], machine::SCHEMA_VERSION);
        assert_eq!(saved["machine"]["schema_version"], machine::SCHEMA_VERSION);
        assert_eq!(
            saved["run"]["waiting"]["position"]["schema_version"],
            machine::SCHEMA_VERSION
        );

        // Missing schema_version is refused cleanly.
        let missing = dir.join("missing.json");
        let mut without = saved.clone();
        without.as_object_mut().unwrap().remove("schema_version");
        fs::write(&missing, serde_json::to_vec(&without).unwrap()).unwrap();
        let out = machine_bin(&["resume", missing.to_str().unwrap()], None);
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("schema_version"),
            "{out:?}"
        );

        // Unsupported future schema_version is refused cleanly.
        let future = dir.join("future.json");
        saved["schema_version"] = serde_json::json!(machine::SCHEMA_VERSION + 1);
        fs::write(&future, serde_json::to_vec(&saved).unwrap()).unwrap();
        let out = machine_bin(&["resume", future.to_str().unwrap()], None);
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("unsupported schema_version"),
            "{out:?}"
        );
    }

    /// Dynamic `for X in XS` fan-out runs concurrently with `concurrency`
    /// throttling, cancels remaining dynamic process groups on `fail-fast`,
    /// retries cleanly with distinct visit keys, and saves/resumes waits.
    #[test]
    fn cli_dynamic_fan_out_concurrency_early_exit_retry_and_resume() {
        let dir = scratch("cli-for-each");

        // 1. Real shell concurrency throttling + early-exit cancellation + retry.
        let flaky_file = dir.join("flaky.count");
        let slow_file = dir.join("slow.count");
        let fan_file = dir.join("fan.machine");
        fs::write(
            &fan_file,
            format!(
                r#"use std: fail-fast, retry

work(ITEM) -> @ok(Text) | @fail(Text)
  run: $ \
    if [ "$ITEM" = "flaky" ]; then \
      count=$(cat "{flaky}" 2>/dev/null || echo 0); \
      next=$((count + 1)); \
      echo "$next" > "{flaky}"; \
      if [ "$next" -eq 1 ]; then sleep 0.1; exit 1; fi; \
      echo "ok:$ITEM"; \
    elif [ "$ITEM" = "slow" ]; then \
      count=$(cat "{slow}" 2>/dev/null || echo 0); \
      next=$((count + 1)); \
      echo "$next" > "{slow}"; \
      if [ "$next" -eq 1 ]; then sleep 30; fi; \
      echo "ok:$ITEM"; \
    else \
      echo "ok:$ITEM"; \
    fi
    @ok(OUT, *)                 -> ^@ok(OUT)
    @fail                       -> ^@fail(ITEM)

top(TARGETS: [Text]) -> @ok([@ok(Text)]) | @fail(Text)
  run: retry(fail-fast(work(T) for T in TARGETS), RETRIES = 1)
    @ok(OKS)                    -> ^@ok(OKS)
    @fail(WHO)                  -> ^@fail(WHO)
"#,
                flaky = flaky_file.display(),
                slow = slow_file.display(),
            ),
        )
        .unwrap();
        let started = Instant::now();
        let entry = format!("entry={}", fan_file.display());
        let out = machine_bin(
            &[
                "run",
                &entry,
                "start=top",
                "arg.TARGETS=[\"flaky\",\"slow\",\"fast\"]",
                "concurrency=2",
                "show=false",
            ],
            None,
        );
        let elapsed = started.elapsed();
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        assert!(
            elapsed < Duration::from_secs(10),
            "fail-fast retry over dynamic fan-out should cancel slow sibling quickly: {elapsed:?}"
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            stdout.contains(
                r#"{"ended":"@ok([@ok(\"ok:flaky\"), @ok(\"ok:slow\"), @ok(\"ok:fast\")])"}"#
            ),
            "{stdout}"
        );

        // 2. Save & resume mid-fan-out waits discovered dynamically at runtime.
        let wait_file = dir.join("wait_fan.machine");
        fs::write(
            &wait_file,
            r#"use std: all

discover -> @ok([Text]) | @fail
  list: $ printf '["eu","us"]\n'
    @ok(TARGETS: [Text], *)     -> ^@ok(TARGETS)
    *                           -> ^@fail

approve(REGION) -> @ok(Text) | @fail
  ask: ? "Deploy {{REGION}}?"
    @ok(ANS)                    -> ^@ok(ANS)
    *                           -> ^@fail

top -> @ok([@ok(Text)]) | @fail
  find: discover
    @ok(TARGETS)                -> fan(TARGETS)
    @fail                       -> ^@fail
  fan(TARGETS: [Text]): all(approve(R) for R in TARGETS)
    @ok(OKS)                    -> ^@ok(OKS)
    @fail                       -> ^@fail
"#,
        )
        .unwrap();
        let save = dir.join("fan-wait.json");
        let entry = format!("entry={}", wait_file.display());
        let save_arg = format!("save={}", save.display());
        // Answer only the first dynamic wait (`fan/all/run/0/approve/ask`), leaving branch 1 paused.
        let paused = machine_bin(
            &["run", &entry, "start=top", &save_arg, "show=false"],
            Some("fan/all/run/0/approve/ask yes-eu\n"),
        );
        assert_eq!(paused.status.code(), Some(75), "{paused:?}");
        // Resume and answer the second dynamic wait (`fan/all/run/1/approve/ask`).
        let resumed = machine_bin(
            &["resume", save.to_str().unwrap()],
            Some("fan/all/run/1/approve/ask yes-us\n"),
        );
        assert_eq!(resumed.status.code(), Some(0), "{resumed:?}");
        let stdout = String::from_utf8_lossy(&resumed.stdout);
        assert!(
            stdout.contains(r#"{"ended":"@ok([@ok(yes-eu), @ok(yes-us)])"}"#),
            "{stdout}"
        );
    }

    /// `machine fmt --check`, `machine check --json`, and checkpoint saving on
    /// `SIGTERM` followed by `machine resume` (plus `Debug` on run types).
    #[test]
    fn cli_fmt_check_check_json_and_sigterm_checkpoint_resume() {
        let dir = scratch("cli-v1-polish");

        // Verify `Debug` impls on public run types.
        let cancel = Cancel::new();
        assert!(format!("{cancel:?}").contains("cancelled: false"));
        let opts = RunOptions::new().concurrency(2).cancel(cancel.clone());
        assert!(format!("{opts:?}").contains("concurrency: Some(2)"));
        let sopts = ShellOptions::new().cancel(&cancel).tag(true);
        assert!(format!("{sopts:?}").contains("tag: true"));

        // 1. `machine fmt --check` checks layout without modifying the file.
        let messy = dir.join("messy.machine");
        let original = "top -> @ok\n    run:()\n        @ok -> ^@ok\n";
        fs::write(&messy, original).unwrap();
        let checked = machine_bin(&["fmt", "--check", messy.to_str().unwrap()], None);
        assert_eq!(checked.status.code(), Some(1), "{checked:?}");
        assert!(
            String::from_utf8_lossy(&checked.stdout).contains("messy.machine"),
            "{checked:?}"
        );
        assert_eq!(
            fs::read_to_string(&messy).unwrap(),
            original,
            "`fmt --check` must not modify files"
        );
        // Format in place, then `--check` exits 0 with no output.
        let fixed = machine_bin(&["fmt", messy.to_str().unwrap()], None);
        assert_eq!(fixed.status.code(), Some(1), "{fixed:?}");
        let recheck = machine_bin(&["fmt", "--check", messy.to_str().unwrap()], None);
        assert_eq!(recheck.status.code(), Some(0), "{recheck:?}");
        assert!(recheck.stdout.is_empty(), "{recheck:?}");

        // 2. `machine check --json` emits structured JSON for ok, check errors, and parse errors.
        let entry_ok = format!("entry={}", messy.display());
        let ok_json = machine_bin(&["check", "--json", &entry_ok], None);
        assert_eq!(ok_json.status.code(), Some(0), "{ok_json:?}");
        let parsed_ok: serde_json::Value = serde_json::from_slice(&ok_json.stdout).unwrap();
        assert_eq!(parsed_ok, serde_json::json!([]));

        let bad_type = dir.join("bad_type.machine");
        fs::write(&bad_type, "top -> @ok\n  run: $ true\n    @ok -> ^@ok\n").unwrap();
        let entry_bad = format!("entry={}", bad_type.display());
        let bad_json = machine_bin(&["check", "--json", &entry_bad], None);
        assert_eq!(bad_json.status.code(), Some(1), "{bad_json:?}");
        let parsed_bad: Vec<machine::Diagnostic> =
            serde_json::from_slice(&bad_json.stdout).unwrap();
        assert_eq!(parsed_bad.len(), 1, "{parsed_bad:?}");
        assert!(parsed_bad[0].message.contains("no arm takes"));
        assert_eq!(parsed_bad[0].line, Some(2));

        let bad_parse = dir.join("bad_parse.machine");
        fs::write(&bad_parse, "top = (\n").unwrap();
        let entry_parse = format!("entry={}", bad_parse.display());
        let parse_json = machine_bin(&["check", "--json", &entry_parse], None);
        assert_eq!(parse_json.status.code(), Some(1), "{parse_json:?}");
        let parsed_err: Vec<machine::Diagnostic> =
            serde_json::from_slice(&parse_json.stdout).unwrap();
        assert_eq!(parsed_err.len(), 1, "{parsed_err:?}");
        assert_eq!(parsed_err[0].line, Some(1));

        // 3. `SIGTERM` on a saved run persists the last consistent position so
        //    `machine resume` picks up at state 2 without re-running state 1.
        #[cfg(unix)]
        {
            let step1_count = dir.join("step1.count");
            let step2_pid = dir.join("step2.pid");
            let step2_allow = dir.join("step2.allow");
            let save = dir.join("interrupted.json");
            let flow = dir.join("checkpoint.machine");
            fs::write(
                &flow,
                format!(
                    r#"flow -> @ok | @fail
  first: $ count=$(cat "{c}" 2>/dev/null || echo 0); echo $((count + 1)) > "{c}"
    @ok                         -> second
    @fail                       -> ^@fail
  second: $ if [ ! -f "{allow}" ]; then echo $$ > "{pid}"; sleep 30; fi
    @ok                         -> ^@ok
    @fail                       -> ^@fail
"#,
                    c = step1_count.display(),
                    allow = step2_allow.display(),
                    pid = step2_pid.display(),
                ),
            )
            .unwrap();
            let entry = format!("entry={}", flow.display());
            let save_arg = format!("save={}", save.display());
            let child = Command::new(env!("CARGO_BIN_EXE_machine"))
                .args(["run", &entry, &save_arg, "show=false"])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let _sub = wait_for_pid(&step2_pid);
            let bin_pid = i32::try_from(child.id()).unwrap();
            unsafe extern "C" {
                fn kill(pid: i32, sig: i32) -> i32;
            }
            unsafe {
                kill(bin_pid, 15);
            }
            let interrupted = child.wait_with_output().unwrap();
            assert_eq!(interrupted.status.code(), Some(128 + 15), "{interrupted:?}");
            assert!(
                save.exists(),
                "SIGTERM should persist checkpoint to {save:?}"
            );

            // Allow step 2 to succeed on resume; step 1 must NOT run a second time.
            fs::write(&step2_allow, "go\n").unwrap();
            let resumed = machine_bin(&["resume", save.to_str().unwrap()], None);
            assert_eq!(resumed.status.code(), Some(0), "{resumed:?}");
            assert_eq!(fs::read_to_string(&step1_count).unwrap().trim(), "1");
            assert!(
                String::from_utf8_lossy(&resumed.stdout).contains(r#"{"ended":"@ok"}"#),
                "{resumed:?}"
            );
        }
    }
}
