//! Running a flat machine from a position: its work and its waits are done
//! by the caller, at the same time in the branches of a parallel state, to
//! the end of the machine, or until nothing is left but waits that have no
//! answer yet. And work as a command, whose output, errors and exit status
//! are its outcome, and the answer to a wait from a shell command.

use std::collections::BTreeSet;
use std::fmt;
use std::io::{self, Read, Write};
use std::os::unix::process::ExitStatusExt;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Sender};
use std::thread;
use std::time::Duration;

use humantime_serde::re::humantime;
use serde_json::Value;

use crate::syntax::Head;
use crate::{At, Does, Doing, Flat, Position, Refused, Val, Work};

/// How a whole run stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ran {
    /// The machine ended, at this state, with this outcome.
    Ended(String, Val),
    /// Nothing is left to do but waits that have no answer yet, at this
    /// position, from which a run can go on later.
    Waiting(Position),
}

impl Flat {
    /// Runs the machine from a position, such as its start, and tells how
    /// it stopped. `work` does the work of a state and gives the outcome it
    /// ended with. `wait` waits for the outcome of a state that waits, or
    /// gives none when it has no answer yet: the run then goes on with what
    /// else there is to do, and stops once only such waits are left. Each
    /// is given the name of the state, and what to do with its values
    /// filled in. The branches of a parallel state have theirs done at the
    /// same time, each on a thread of its own. A machine with a state that
    /// no run can do is refused before anything runs.
    pub fn run(
        &self,
        from: Position,
        work: impl Fn(&str, &Doing) -> Val + Sync,
        wait: impl Fn(&str, &Doing) -> Option<Val> + Sync,
    ) -> Result<Ran, Stopped> {
        if let Some(stopped) = self.unrunnable() {
            return Err(stopped);
        }
        thread::scope(|scope| {
            let (done, results) = mpsc::channel();
            let mut position = from;
            // The states whose task was started and has not ended with an
            // outcome, and how many of those tasks still run.
            let mut started: BTreeSet<String> = BTreeSet::new();
            let mut running = 0;
            loop {
                let tasks = match self.at(&position) {
                    At::End(state, outcome) => {
                        return Ok(Ran::Ended(state.to_owned(), outcome.clone()));
                    }
                    At::Pending(tasks) => tasks,
                };
                let fresh: Vec<_> = tasks
                    .into_iter()
                    .filter(|task| started.insert(task.state.to_owned()))
                    .map(|task| (task.state.to_owned(), task.doing))
                    .collect();
                for (state, doing) in fresh {
                    running += 1;
                    let told = Told {
                        state: state.clone(),
                        done: Some(done.clone()),
                    };
                    let (work, wait) = (&work, &wait);
                    scope.spawn(move || {
                        let outcome = match &doing {
                            Doing::Wait { .. } => wait(&state, &doing),
                            _ => Some(work(&state, &doing)),
                        };
                        told.tell(outcome);
                    });
                }
                if running == 0 {
                    return Ok(Ran::Waiting(position));
                }
                let (state, ending) = results.recv().expect("each task tells how it ended");
                running -= 1;
                let outcome = match ending {
                    Ending::Outcome(outcome) => outcome,
                    Ending::Unanswered => continue,
                    Ending::Panicked => panic!("the task of the state `{state}` panicked"),
                };
                started.remove(&state);
                position = self.next(&position, &state, &outcome)?;
            }
        })
    }

    /// Why no run can do the machine: its first state, or that of one of
    /// its branches, that is a machine the run was not given, or that
    /// misses a value.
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
    /// the names involved: work that is data, which a program that uses the
    /// library does.
    pub fn shell_check(&self) -> Vec<String> {
        let mut wrong = Vec::new();
        for (name, step) in &self.states {
            match &step.does {
                Does::Work(Work::Data(_)) => wrong.push(format!(
                    "{name} is data, which machine run does not do: a program that uses the library does"
                )),
                Does::Parallel(branches) => wrong.extend(branches.iter().flat_map(Flat::shell_check)),
                _ => {}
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
    /// A machine that the run was not given, which no run can do.
    Open(String),
    /// A state whose work uses a value that the run was not given.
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
            Stopped::Open(state) => write!(
                formatter,
                "the state `{state}` is a machine that the run was not given"
            ),
            Stopped::Missing { state, value } => write!(
                formatter,
                "the state `{state}` uses `{value}`, which the run does not give"
            ),
        }
    }
}

impl std::error::Error for Stopped {}

/// How the task of a state ended.
enum Ending {
    Outcome(Val),
    /// A wait that has no answer yet.
    Unanswered,
    Panicked,
}

/// Tells how the task of a state ended, or, when it panicked, that it did.
struct Told {
    state: String,
    done: Option<Sender<(String, Ending)>>,
}

impl Told {
    fn tell(mut self, outcome: Option<Val>) {
        if let Some(done) = self.done.take() {
            let ending = outcome.map_or(Ending::Unanswered, Ending::Outcome);
            let _ = done.send((self.state.clone(), ending));
        }
    }
}

impl Drop for Told {
    fn drop(&mut self) {
        // It is dropped without having told only when its task panicked.
        if let Some(done) = self.done.take() {
            let _ = done.send((self.state.clone(), Ending::Panicked));
        }
    }
}

/// Runs a command line with `/bin/sh`, or an argument list with no shell,
/// and gives its outcome: `@ok(output, errors)` for exit status 0, and
/// `@fail(status, output, errors)` otherwise, each without its last line
/// break. A program ended by a signal has the status a shell gives it, and
/// one that cannot start fails with 127 and why. What it writes is copied
/// to the standard error as it comes, and it reads nothing.
pub fn shell(doing: &Doing) -> Val {
    let (mut command, environment) = match doing {
        Doing::Command { line, environment } => {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", line]);
            (command, environment)
        }
        Doing::Arguments {
            arguments,
            environment,
        } => {
            let Some((program, rest)) = arguments.split_first() else {
                return Val::outcome(
                    Head::Fail,
                    vec![
                        Val::Number(127),
                        Val::Text(String::new()),
                        Val::Text("an empty argument list".into()),
                    ],
                );
            };
            let mut command = Command::new(program);
            command.args(rest);
            (command, environment)
        }
        Doing::Data(_) | Doing::Wait { .. } => {
            return Val::outcome(
                Head::Fail,
                vec![
                    Val::Number(127),
                    Val::Text(String::new()),
                    Val::Text("data is no command".into()),
                ],
            );
        }
    };
    command
        .envs(environment.iter().map(|(name, value)| (name, value)))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    match command.spawn() {
        Ok(child) => finished(child),
        Err(error) => Val::outcome(
            Head::Fail,
            vec![
                Val::Number(127),
                Val::Text(String::new()),
                Val::Text(error.to_string()),
            ],
        ),
    }
}

/// The outcome of a program that started: what it wrote, kept and copied,
/// and how it ended.
fn finished(mut child: Child) -> Val {
    let copy = |mut from: Box<dyn Read + Send>| {
        thread::spawn(move || {
            let mut kept = Vec::new();
            let mut buffer = [0; 8192];
            while let Ok(read) = from.read(&mut buffer) {
                if read == 0 {
                    break;
                }
                kept.extend_from_slice(&buffer[..read]);
                let mut shown = io::stderr().lock();
                let _ = shown.write_all(&buffer[..read]);
            }
            kept
        })
    };
    let output = copy(Box::new(
        child.stdout.take().expect("the output of the program"),
    ));
    let errors = copy(Box::new(
        child.stderr.take().expect("the errors of the program"),
    ));
    let status = child.wait();
    let output = text(output.join().unwrap_or_default());
    let errors = text(errors.join().unwrap_or_default());
    match status {
        Ok(status) if status.success() => Val::outcome(Head::Ok, vec![output, errors]),
        Ok(status) => Val::outcome(Head::Fail, vec![Val::Number(code(status)), output, errors]),
        Err(error) => Val::outcome(
            Head::Fail,
            vec![Val::Number(127), output, Val::Text(error.to_string())],
        ),
    }
}

/// The exit status of a program, as a shell gives it.
fn code(status: ExitStatus) -> i64 {
    match (status.code(), status.signal()) {
        (Some(code), _) => i64::from(code),
        (None, Some(signal)) => 128 + i64::from(signal),
        (None, None) => 1,
    }
}

/// What a program wrote, as text, without its last line break.
fn text(bytes: Vec<u8>) -> Val {
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    if text.ends_with('\n') {
        text.pop();
    }
    Val::Text(text)
}

/// Asks a shell command, with `/bin/sh`, for the answer to a state that
/// waits, for as long as `limit` allows: the first line that it writes, as
/// `@ok(answer)`, or none when it writes nothing, having asked for an
/// answer that comes later. It ends the wait with `@fail` when the command
/// fails or cannot start, and with `@timeout` once the limit has passed,
/// when the command is stopped. The command finds the name of the state in
/// `MACHINE_STATE`, what the wait is about in `MACHINE_ABOUT`, text as it is
/// and anything else as JSON, the limit in `MACHINE_LIMIT`, and the answers
/// that the arms name in `MACHINE_ANSWERS`. It reads nothing, and what it
/// writes as errors goes to the caller's.
pub fn answer(command: &str, state: &str, doing: &Doing, limit: Option<Duration>) -> Option<Val> {
    let Doing::Wait {
        about,
        answers,
        limit: whole,
    } = doing
    else {
        return Some(Val::fail());
    };
    let mut asking = Command::new("/bin/sh");
    asking
        .args(["-c", command])
        .env("MACHINE_STATE", state)
        .env("MACHINE_ABOUT", about_text(about))
        .env("MACHINE_ANSWERS", answers.join(" "))
        .stdin(Stdio::null())
        .stdout(Stdio::piped());
    if let Some(whole) = whole {
        asking.env(
            "MACHINE_LIMIT",
            humantime::format_duration(*whole).to_string(),
        );
    }
    let mut asked = match asking.spawn() {
        Ok(asked) => asked,
        Err(error) => {
            eprintln!("machine: {command}: {error}");
            return Some(Val::fail());
        }
    };
    let mut said = asked
        .stdout
        .take()
        .expect("the standard output of the command");
    let (heard, hearing) = mpsc::channel();
    thread::spawn(move || {
        let mut answer = String::new();
        let _ = said.read_to_string(&mut answer);
        let _ = heard.send(answer);
    });
    let answer = match limit {
        Some(limit) => hearing.recv_timeout(limit).ok(),
        None => hearing.recv().ok(),
    };
    let Some(answer) = answer else {
        let _ = asked.kill();
        let _ = asked.wait();
        return Some(Val::outcome(Head::Timeout, Vec::new()));
    };
    match asked.wait() {
        Ok(status) if status.success() => {
            let line = answer.lines().map(str::trim).find(|line| !line.is_empty());
            line.map(|line| Val::outcome(Head::Ok, vec![Val::Text(line.to_owned())]))
        }
        _ => Some(Val::fail()),
    }
}

/// What a wait is about, as text: text as it is, anything else as JSON.
pub(crate) fn about_text(about: &Value) -> String {
    match about {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}
