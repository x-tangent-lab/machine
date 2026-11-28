//! Work as shell commands: a line of text in each state, run by `/bin/sh`,
//! whose exit status is its outcome.

use std::io;
use std::process::{Command, Stdio};

use serde_json::Value;

use crate::{Flat, Step};

/// Runs the work of a state as a shell command: `ok` when it exits with 0,
/// and `fail` otherwise, or when it cannot start, which it says on the
/// standard error. What the command writes goes to the standard error too,
/// and it reads the standard input of the caller.
pub fn shell(work: &Value) -> String {
    let Some(line) = work.as_str() else {
        eprintln!("machine: the work {work} is not a command line");
        return "fail".to_owned();
    };
    let ran = Command::new("/bin/sh")
        .args(["-c", line])
        .stdout(Stdio::from(io::stderr()))
        .status();
    match ran {
        Ok(status) if status.success() => "ok".to_owned(),
        Ok(_) => "fail".to_owned(),
        Err(error) => {
            eprintln!("machine: {line}: {error}");
            "fail".to_owned()
        }
    }
}

impl Flat {
    /// What keeps the machine from running with [`shell`], with the names
    /// involved: work that is not a command line, and a state that does not
    /// route both `ok` and `fail`, the two outcomes that a command has.
    pub fn shell_check(&self) -> Vec<String> {
        let mut wrong = Vec::new();
        for (name, step) in &self.states {
            let Step::Work { work, on, .. } = step else {
                continue;
            };
            if !work.is_string() {
                wrong.push(format!("the work of `{name}` is not a command line"));
            }
            for outcome in ["ok", "fail"]
                .into_iter()
                .filter(|outcome| !on.contains_key(*outcome))
            {
                wrong.push(format!("the state `{name}` has no route for `{outcome}`, which its command may end with"));
            }
        }
        wrong
    }
}
