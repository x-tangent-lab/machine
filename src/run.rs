//! Running a flat machine to its end: its work and its waits are done by the
//! caller, at the same time in the branches of a parallel state. And work as
//! a shell command, whose exit status is its outcome.

use std::collections::{BTreeMap, BTreeSet};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Sender};
use std::thread;
use std::{fmt, io};

use serde_json::Value;

use crate::{At, Does, Flat, Refused, Wait, routed};

impl Flat {
    /// Runs the machine to its end, and returns the outcome it ends with.
    /// `work` does the work of a state, and `wait` waits for the outcome of
    /// a state that waits, each with the name of the state, and each gives
    /// the outcome it ended with. The branches of a parallel state have
    /// theirs done at the same time, each on a thread of its own. A machine
    /// with an open state, or a state that misses a value, is refused
    /// before anything runs.
    pub fn run(
        &self,
        work: impl Fn(&str, &Value) -> String + Sync,
        wait: impl Fn(&str, &Wait) -> String + Sync,
    ) -> Result<String, Stopped> {
        if let Some(stopped) = self.unrunnable() {
            return Err(stopped);
        }
        thread::scope(|scope| {
            let (done, results) = mpsc::channel();
            let mut position = self.start()?;
            let mut started = BTreeSet::new();
            loop {
                let tasks = match self.at(&position) {
                    At::End(outcome) => return Ok(outcome.to_owned()),
                    At::Pending(tasks) => tasks,
                };
                for task in tasks.into_iter().filter(|task| started.insert(task.state)) {
                    let told = Told {
                        state: task.state.to_owned(),
                        done: Some(done.clone()),
                    };
                    let (work, wait) = (&work, &wait);
                    scope.spawn(move || {
                        let outcome = match task.does {
                            Does::Work(what) => work(task.state, what),
                            Does::Wait(what) => wait(task.state, what),
                            Does::Parallel(_) | Does::End(_) | Does::Open {} | Does::Call {} => {
                                unreachable!("a task works or waits")
                            }
                        };
                        told.tell(outcome);
                    });
                }
                let (state, outcome) = results.recv().expect("each task tells how it ended");
                let Some(outcome) = outcome else {
                    panic!("the work of the state `{state}` panicked");
                };
                started.remove(state.as_str());
                position = self.next(&position, &state, &outcome)?;
            }
        })
    }

    /// Why no run can do the machine: its first state, or that of one of
    /// its branches, that is open, or that misses a value.
    fn unrunnable(&self) -> Option<Stopped> {
        self.states.iter().find_map(|(name, step)| {
            if let Some(value) = step.missing.first() {
                let state = name.clone();
                let value = value.clone();
                return Some(Stopped::Missing { state, value });
            }
            match &step.does {
                Does::Open {} => Some(Stopped::Open(name.clone())),
                Does::Parallel(branches) => branches.iter().find_map(Flat::unrunnable),
                _ => None,
            }
        })
    }

    /// What keeps the machine from running with [`shell`] as its work, with
    /// the names involved: work that is not a command, and a state that does
    /// not route each outcome that its command may end with: those of its
    /// codes, `fail`, and `ok` unless a code gives 0 another one.
    pub fn shell_check(&self) -> Vec<String> {
        let mut wrong = Vec::new();
        for (name, step) in &self.states {
            let codes = match &step.does {
                Does::Work(work) => command(work).map(|(_, codes)| codes),
                Does::Parallel(branches) => {
                    wrong.extend(branches.iter().flat_map(Flat::shell_check));
                    continue;
                }
                Does::Wait(_) | Does::End(_) | Does::Open {} | Does::Call {} => continue,
            };
            let Some(codes) = codes else {
                wrong.push(format!("the work of `{name}` is not a command"));
                continue;
            };
            let mut outcomes: BTreeSet<&str> = codes.values().map(String::as_str).collect();
            outcomes.insert("fail");
            if !codes.contains_key("0") {
                outcomes.insert("ok");
            }
            for outcome in outcomes
                .into_iter()
                .filter(|outcome| routed(&step.on, outcome).is_none())
            {
                wrong.push(format!(
                    "the state `{name}` has no route for `{outcome}`, which its command may end with"
                ));
            }
        }
        wrong
    }
}

/// Why a whole run stopped before its end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stopped {
    /// An outcome that the run could not take.
    Refused(Refused),
    /// A state that is open, which no run can do.
    Open(String),
    /// A state whose text uses a name that no value gives.
    Missing { state: String, value: String },
}

impl From<Refused> for Stopped {
    fn from(refused: Refused) -> Stopped {
        Stopped::Refused(refused)
    }
}

impl fmt::Display for Stopped {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Stopped::Refused(refused) => refused.fmt(formatter),
            Stopped::Open(state) => {
                write!(formatter, "the state `{state}` is open: nothing fills it")
            }
            Stopped::Missing { state, value } => write!(
                formatter,
                "the state `{state}` uses `{{{{{value}}}}}`, which no value gives"
            ),
        }
    }
}

impl std::error::Error for Stopped {}

/// Tells how the task of a state ended, or, when it panicked, that it did.
struct Told {
    state: String,
    done: Option<Sender<(String, Option<String>)>>,
}

impl Told {
    fn tell(mut self, outcome: String) {
        if let Some(done) = self.done.take() {
            let _ = done.send((self.state.clone(), Some(outcome)));
        }
    }
}

impl Drop for Told {
    fn drop(&mut self) {
        // It is dropped without having told only when its task panicked.
        if let Some(done) = self.done.take() {
            let _ = done.send((self.state.clone(), None));
        }
    }
}

/// The command of some work: a command line alone, or a table with the
/// `command` and its `codes`, the outcome of each exit status that it names.
fn command(work: &Value) -> Option<(&str, BTreeMap<String, String>)> {
    if let Some(line) = work.as_str() {
        return Some((line, BTreeMap::new()));
    }
    let line = work.get("command")?.as_str()?;
    let codes = match work.get("codes") {
        None => BTreeMap::new(),
        Some(codes) => serde_json::from_value(codes.clone()).ok()?,
    };
    let known = work
        .as_object()?
        .keys()
        .all(|key| key == "command" || key == "codes");
    known.then_some((line, codes))
}

/// Runs some work as a shell command, with `/bin/sh`: the outcome that its
/// codes give its exit status, or else `ok` for 0 and `fail` for anything
/// else, or when it cannot start, which it says on the standard error. The
/// work is a command line, or a table with the `command` and its `codes`.
/// What the command writes goes to the standard error, and it reads the
/// standard input of the caller.
pub fn shell(work: &Value) -> String {
    let Some((line, codes)) = command(work) else {
        eprintln!("machine: the work {work} is not a command");
        return "fail".to_owned();
    };
    let ran = Command::new("/bin/sh")
        .args(["-c", line])
        .stdout(Stdio::from(io::stderr()))
        .status();
    match ran {
        Ok(status) => {
            let code = status.code().map(|code| code.to_string());
            let named = code.as_ref().and_then(|code| codes.get(code)).cloned();
            named.unwrap_or_else(|| if status.success() { "ok" } else { "fail" }.to_owned())
        }
        Err(error) => {
            eprintln!("machine: {line}: {error}");
            "fail".to_owned()
        }
    }
}
