//! The `machine` command: combines the machines that its chain of files and
//! operations describes into one flat machine, and checks it, explores it,
//! prints it, draws it or runs it, with a shell command as the work of each state and
//! the answers to its waits read on its input.

use std::collections::{HashMap, VecDeque};
use std::env;
use std::error::Error;
use std::io::{self, BufRead, Write};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use machine::{Description, Ending, Flat, TIMEOUT};
use serde::Serialize;
use serde_json::{Value, json};

fn main() -> ExitCode {
    let verbs = ["check", "explore", "flatten", "graph", "run"];
    let chain = cli_support::chain("machine", &verbs, env::args_os().skip(1));
    let status = chain.map_err(Into::into).and_then(|(verb, chain)| {
        let description: Description = cli_support::described(&chain)?;
        Ok(match description.flatten() {
            Ok(flat) => act(verb, &flat)?,
            Err(wrong) => said(&wrong),
        })
    });
    ExitCode::from(status.unwrap_or_else(|error: Box<dyn Error>| {
        eprintln!("machine: {error}");
        cli_support::FAILED
    }))
}

/// Does what the verb says with a flat machine, and returns the status to
/// end with.
fn act(verb: &str, flat: &Flat) -> Result<u8, Box<dyn Error>> {
    match verb {
        "check" => Ok(said(&flat.check())),
        "explore" => {
            let found = flat.explore();
            #[derive(Serialize)]
            struct Paths<'a> {
                end: &'a str,
                #[serde(flatten)]
                ending: &'a Ending,
            }
            for (end, ending) in &found.ends {
                print(&Paths { end, ending })?;
            }
            let pairs = |pairs: &[(String, String)]| -> Vec<String> {
                let each = pairs.iter();
                each.map(|(state, outcome)| format!("{state}:{outcome}"))
                    .collect()
            };
            let lists = [
                ("unreached", found.unreached.clone()),
                ("untaken", pairs(&found.untaken)),
                ("refused", pairs(&found.refused)),
            ];
            for (name, list) in lists.into_iter().filter(|(_, list)| !list.is_empty()) {
                print(&json!({ name: list }))?;
            }
            if found.cut_short {
                print(&json!("cut-short"))?;
            }
            Ok(0)
        }
        "graph" => {
            print!("{}", flat.graph());
            Ok(0)
        }
        "flatten" => {
            let mut printed = io::stdout().lock();
            serde_json::to_writer_pretty(&mut printed, flat)?;
            writeln!(printed)?;
            Ok(0)
        }
        _ => run(flat),
    }
}

/// Runs a machine whose work is shell commands, once it has passed every
/// check, and prints when each state starts and ends, with its outcome, and
/// the outcome of the machine. Ends with 0 when that is `ok`.
fn run(flat: &Flat) -> Result<u8, Box<dyn Error>> {
    let mut wrong = flat.check();
    wrong.extend(flat.shell_check());
    if !wrong.is_empty() {
        return Ok(said(&wrong));
    }
    /// A state that has ended, with its outcome.
    #[derive(Serialize)]
    struct Done<'a> {
        state: &'a str,
        outcome: &'a str,
    }
    /// A state that waits, and what for.
    #[derive(Serialize)]
    struct Waits<'a> {
        wait: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        about: Option<&'a Value>,
    }
    let answers = Answers::listen();
    // A reader that has left misses what it would have read: the run goes
    // on, as the work it started does.
    let ran = flat.run(
        |state, work| {
            let _ = print(&json!({ "start": state }));
            let outcome = machine::shell(work);
            let _ = print(&Done {
                state,
                outcome: &outcome,
            });
            outcome
        },
        |state, wait| {
            let _ = print(&Waits {
                wait: state,
                about: wait.about.as_ref(),
            });
            let outcome = answers.wait(state, wait.limit);
            let _ = print(&Done {
                state,
                outcome: &outcome,
            });
            outcome
        },
    );
    // An open state, or an answer that no route takes, is said as what is
    // wrong.
    let ended = match ran {
        Ok(ended) => ended,
        Err(stopped) => return Ok(said(&[stopped.to_string()])),
    };
    print(&json!({ "ended": ended }))?;
    Ok(if ended == "ok" { 0 } else { 1 })
}

/// The answers to the waits of a run, which the input of the command gives,
/// one on each line: the state that waits, a space and its outcome. An
/// answer that comes before its state waits is kept for it.
struct Answers {
    /// Where the answer to each state that waits goes.
    waiting: Mutex<Waiting>,
    /// Whether the input has ended, after which no answer comes.
    over: AtomicBool,
}

/// The states that wait, and the answers that came before their state
/// waited, in the order they came.
#[derive(Default)]
struct Waiting {
    states: HashMap<String, Sender<String>>,
    early: HashMap<String, VecDeque<String>>,
}

impl Answers {
    /// Reads the answers on the input of the command, on a thread of its
    /// own, until the input ends.
    fn listen() -> Arc<Answers> {
        let answers = Arc::new(Answers {
            waiting: Mutex::new(Waiting::default()),
            over: AtomicBool::new(false),
        });
        let listening = Arc::clone(&answers);
        thread::spawn(move || {
            for line in io::stdin().lock().lines().map_while(Result::ok) {
                let Some((state, outcome)) = line.trim().split_once(' ') else {
                    eprintln!("machine: an answer is a state, a space and an outcome: {line}");
                    continue;
                };
                let mut waiting = listening
                    .waiting
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                let outcome = outcome.trim().to_owned();
                match waiting.states.get(state) {
                    Some(answer) => {
                        let _ = answer.send(outcome);
                    }
                    None => waiting
                        .early
                        .entry(state.to_owned())
                        .or_default()
                        .push_back(outcome),
                }
            }
            listening.over.store(true, Ordering::SeqCst);
            // The waits that are left end at once.
            let mut waiting = listening
                .waiting
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            waiting.states.clear();
        });
        answers
    }

    /// Waits for the answer to a state, for as long as the limit says, and
    /// gives its outcome: `timeout` once the limit has passed, or the input
    /// has ended.
    fn wait(&self, state: &str, limit: Option<Duration>) -> String {
        let (answer, answered) = mpsc::channel();
        {
            let mut waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
            let early = waiting.early.get_mut(state).and_then(VecDeque::pop_front);
            if let Some(outcome) = early {
                return outcome;
            }
            if self.over.load(Ordering::SeqCst) {
                return TIMEOUT.to_owned();
            }
            waiting.states.insert(state.to_owned(), answer);
        }
        let outcome = match limit {
            Some(limit) => answered.recv_timeout(limit).ok(),
            None => answered.recv().ok(),
        };
        let mut waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        waiting.states.remove(state);
        outcome.unwrap_or_else(|| TIMEOUT.to_owned())
    }
}

/// Prints one line of JSON, at once, so that it comes before what the next
/// command writes.
fn print(line: &impl Serialize) -> io::Result<()> {
    let mut printed = io::stdout().lock();
    serde_json::to_writer(&mut printed, line)?;
    writeln!(printed)?;
    printed.flush()
}

/// Says each thing that is wrong, and returns the status to end with: 1
/// when there is any.
fn said(wrong: &[String]) -> u8 {
    for wrong in wrong {
        eprintln!("machine: {wrong}");
    }
    u8::from(!wrong.is_empty())
}
