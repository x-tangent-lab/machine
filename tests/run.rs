//! Runtime and CLI integration tests: executing commands via `Running::shell`,
//! answering waits via `answer`, saving and resuming runs with parallel waits
//! and deadlines, and consecutive stdin answer delivery without races.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use machine::syntax::Head;
use machine::{Doing, Running, Task, Val, answer};
use serde_json::json;

fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("run")
        .join(name);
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
    };

    // Exit 0 strips trailing newline while preserving internal newlines, sees
    // both task environment and prefix environment, and ignores failing `before`.
    let ok_task = Task {
        state: "build/step".into(),
        doing: Doing::Command {
            line: "printf '%s\\n%s\\n' \"$GREET\" \"$PREFIX_MARK\"; printf 'warn\\n' >&2".into(),
            environment: vec![("GREET".into(), "hello".into())],
        },
        entry: 1,
    };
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
    let fail_task = Task {
        state: "fail".into(),
        doing: Doing::Command {
            line: "printf 'out'; printf 'err' >&2; exit 7".into(),
            environment: Vec::new(),
        },
        entry: 1,
    };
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
    let sig_task = Task {
        state: "sig".into(),
        doing: Doing::Command {
            line: "kill -9 $$".into(),
            environment: Vec::new(),
        },
        entry: 1,
    };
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
    let missing_bin = Task {
        state: "missing".into(),
        doing: Doing::Arguments {
            arguments: vec!["/nonexistent/machine-test-program".into()],
            environment: Vec::new(),
        },
        entry: 1,
    };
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

        // Starting a new run over an existing save file fails with 125.
        let overwrite = machine_bin(&["run", &entry_arg, "start=top", &save_arg], None);
        assert_eq!(overwrite.status.code(), Some(125), "{overwrite:?}");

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
}
