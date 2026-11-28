//! Running a flat machine from a position: its work and its waits are done
//! by the caller, at the same time in the branches of a parallel state, to
//! the end of the machine, or until nothing is left but waits that have no
//! answer yet. And work as a shell command, whose exit status is its
//! outcome, and the answer to a wait from a shell command.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::{self, Read};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Sender};
use std::thread;
use std::time::Duration;

use humantime_serde::re::humantime;
use serde_json::Value;

use crate::{At, Does, Flat, Position, Refused, TIMEOUT, Wait, routed, text};

/// How a whole run stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ran {
    /// The machine ended, with this outcome.
    Ended(String),
    /// Nothing is left to do but waits that have no answer yet, at this
    /// position, from which a run can go on later.
    Waiting(Position),
}

impl Flat {
    /// Runs the machine from a position, such as its start, and tells how
    /// it stopped. `work` does the work of a state, and gives the outcome
    /// it ended with. `wait` waits for the outcome of a state that waits,
    /// or gives none when it has no answer yet: the run then goes on with
    /// what else there is to do, and stops once only such waits are left.
    /// Each is given the name of the state. The branches of a parallel
    /// state have theirs done at the same time, each on a thread of its
    /// own. A machine with an open state, or a state that misses a value,
    /// is refused before anything runs.
    pub fn run(
        &self,
        from: Position,
        work: impl Fn(&str, &Value) -> String + Sync,
        wait: impl Fn(&str, &Wait) -> Option<String> + Sync,
    ) -> Result<Ran, Stopped> {
        if let Some(stopped) = self.unrunnable() {
            return Err(stopped);
        }
        thread::scope(|scope| {
            let (done, results) = mpsc::channel();
            let mut position = from;
            // The states whose task was started and has not ended with an
            // outcome, and how many of those tasks still run.
            let mut started = BTreeSet::new();
            let mut running = 0;
            loop {
                let tasks = match self.at(&position) {
                    At::End(outcome) => return Ok(Ran::Ended(outcome.to_owned())),
                    At::Pending(tasks) => tasks,
                };
                for task in tasks.into_iter().filter(|task| started.insert(task.state)) {
                    running += 1;
                    let told = Told {
                        state: task.state.to_owned(),
                        done: Some(done.clone()),
                    };
                    let (work, wait) = (&work, &wait);
                    scope.spawn(move || {
                        let outcome = match task.does {
                            Does::Work(what) => Some(work(task.state, what)),
                            Does::Wait(what) => wait(task.state, what),
                            Does::Parallel(_) | Does::End(_) | Does::Open {} | Does::Call {} => {
                                unreachable!("a task works or waits")
                            }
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

    /// What keeps the waits of the machine from being answered by
    /// [`answer`], with the names involved: a wait that does not route
    /// `fail`, which a command that fails ends with.
    pub fn answer_check(&self) -> Vec<String> {
        let mut wrong = Vec::new();
        for (name, step) in &self.states {
            match &step.does {
                Does::Wait(_) if routed(&step.on, "fail").is_none() => wrong.push(format!(
                    "the state `{name}` has no route for `fail`, which its answer may end with"
                )),
                Does::Parallel(branches) => {
                    wrong.extend(branches.iter().flat_map(Flat::answer_check))
                }
                _ => {}
            }
        }
        wrong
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

/// How the task of a state ended.
enum Ending {
    Outcome(String),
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
    fn tell(mut self, outcome: Option<String>) {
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

/// Asks a shell command, with `/bin/sh`, for the outcome of a state that
/// waits, for as long as `limit` allows: the first line that it writes on
/// its standard output, or none when it writes nothing, having asked for an
/// answer that comes later. The outcome is `fail` when the command fails or
/// cannot start, and `timeout` once the limit has passed, when the command
/// is stopped. The command finds the name of the state in `MACHINE_STATE`,
/// what the wait is about in `MACHINE_ABOUT`, text as it is and anything
/// else as JSON, and the limit of the wait in `MACHINE_LIMIT`. It reads
/// nothing, and what it writes on its standard error goes to the caller's.
pub fn answer(command: &str, state: &str, wait: &Wait, limit: Option<Duration>) -> Option<String> {
    let mut asking = Command::new("/bin/sh");
    asking
        .args(["-c", command])
        .env("MACHINE_STATE", state)
        .stdin(Stdio::null())
        .stdout(Stdio::piped());
    if let Some(about) = &wait.about {
        asking.env("MACHINE_ABOUT", text(about));
    }
    if let Some(limit) = wait.limit {
        asking.env(
            "MACHINE_LIMIT",
            humantime::format_duration(limit).to_string(),
        );
    }
    let mut asked = match asking.spawn() {
        Ok(asked) => asked,
        Err(error) => {
            eprintln!("machine: {command}: {error}");
            return Some("fail".to_owned());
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
        return Some(TIMEOUT.to_owned());
    };
    match asked.wait() {
        Ok(status) if status.success() => {
            let line = answer.lines().map(str::trim).find(|line| !line.is_empty());
            line.map(str::to_owned)
        }
        _ => Some("fail".to_owned()),
    }
}
