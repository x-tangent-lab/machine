//! The `machine` command: loads the machine files that its chain of files
//! and operations names into one flat machine, and checks it, explores it,
//! prints it, draws it or runs it, with commands as the work of its states,
//! and the answers to its waits read on its input or given by a command. A
//! run can save itself to a file where only waits without an answer are
//! left, and resume from it. It also writes the machine files it is given,
//! or that its folders hold, in their layout.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::env;
use std::error::Error;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, SystemTime};

use machine::syntax::Head;
use machine::{Doing, Ending, Flat, Position, Program, Ran, Running, Val};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The status of a run that saved itself, to resume later: the one that
/// `sysexits` has for "try again later".
const SAVED: u8 = 75;

/// What the command reads: which file and machine to start, where modules
/// are found, the run's arguments, and how a run answers its waits and
/// keeps itself.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Described {
    #[serde(deserialize_with = "clic::path")]
    entry: PathBuf,
    start: Option<String>,
    /// Roots of module paths, after the entry's folder.
    #[serde(default)]
    library: Vec<Root>,
    /// The arguments of the start, by name.
    #[serde(default)]
    arg: BTreeMap<String, Value>,
    /// A command line that answers each wait, in place of the input.
    answer: Option<String>,
    /// The file where a run saves itself once nothing is left to do but
    /// waits without an answer, in place of waiting for one.
    #[serde(default, deserialize_with = "placed")]
    save: Option<PathBuf>,
    /// Whether what commands write is shown on the standard error.
    show: Option<bool>,
    /// A folder where what commands write is kept.
    #[serde(default, deserialize_with = "placed")]
    logs: Option<PathBuf>,
    /// An argument list put before every command.
    #[serde(default)]
    prefix: Vec<String>,
    /// A command line run before each state's work or wait.
    before: Option<String>,
    /// A command line run once that work or wait has ended.
    after: Option<String>,
}

impl Described {
    /// How the run does its work.
    fn running(&self) -> Running {
        Running {
            show: self.show.unwrap_or(true),
            logs: self.logs.clone(),
            prefix: self.prefix.clone(),
            before: self.before.clone(),
            after: self.after.clone(),
        }
    }
}

/// A root of module paths, from where it is written.
#[derive(Deserialize)]
struct Root(#[serde(deserialize_with = "clic::path")] PathBuf);

fn placed<'de, D: serde::Deserializer<'de>>(data: D) -> Result<Option<PathBuf>, D::Error> {
    clic::path(data).map(Some)
}

fn main() -> ExitCode {
    let verbs = [
        "check", "explore", "flatten", "fmt", "graph", "run", "resume",
    ];
    let chain = clic::chain("machine", &verbs, env::args_os().skip(1));
    let status = chain.map_err(Into::into).and_then(|(verb, chain)| {
        if verb == "resume" {
            return resume(&chain);
        }
        if verb == "fmt" {
            return formatted(&chain);
        }
        let described: Described = clic::described(&chain)?;
        let mut roots: Vec<PathBuf> = described
            .library
            .iter()
            .map(|root| root.0.clone())
            .collect();
        if let Some(path) = env::var_os("MACHINE_PATH") {
            roots.extend(env::split_paths(&path));
        }
        let program = match Program::load(&described.entry, &roots) {
            Ok(program) => program,
            Err(wrong) => return Ok(said(&wrong.0)),
        };
        let arguments: BTreeMap<String, Val> = described
            .arg
            .iter()
            .map(|(name, value)| (name.clone(), argument(value)))
            .collect();
        Ok(
            match program.flatten(described.start.as_deref(), &arguments) {
                Ok(flat) => act(verb, &flat, &described)?,
                Err(wrong) => said(&wrong.0),
            },
        )
    });
    ExitCode::from(status.unwrap_or_else(|error: Box<dyn Error>| {
        eprintln!("machine: {error}");
        clic::FAILED
    }))
}

/// Writes each machine file it is given, or that a folder it is given
/// holds, in its layout, and prints the name of each one it changed. Each
/// file is laid out before any is written, and one that cannot be read or
/// laid out is said with its name, and left as it is. It ends with 1 when
/// it changed a file, so that a check can tell a file out of its layout.
fn formatted(given: &[OsString]) -> Result<u8, Box<dyn Error>> {
    if given.is_empty() {
        return Err("fmt takes the machine files to lay out, or folders that hold them".into());
    }
    let mut files = Vec::new();
    let mut wrong = Vec::new();
    for given in given.iter().map(Path::new) {
        if !given.is_dir() {
            files.push(given.to_owned());
            continue;
        }
        // A folder that holds none is said, as a list of none is refused.
        let before = files.len();
        match held(given, &mut files) {
            Ok(()) if files.len() == before => {
                wrong.push(format!("{}: holds no machine file", given.display()));
            }
            Ok(()) => {}
            Err(error) => wrong.push(format!("{}: {error}", given.display())),
        }
    }
    let mut laid = Vec::new();
    for file in &files {
        let text = match fs::read_to_string(file) {
            Ok(text) => text,
            Err(error) => {
                wrong.push(format!("{}: {error}", file.display()));
                continue;
            }
        };
        match machine::format(&text) {
            Ok(written) if written != text => laid.push((file, written)),
            Ok(_) => {}
            Err(fault) => wrong.push(format!(
                "{}:{}: {}",
                file.display(),
                fault.line,
                fault.message
            )),
        }
    }
    for (file, written) in &laid {
        fs::write(file, written)?;
        println!("{}", file.display());
    }
    if !wrong.is_empty() {
        said(&wrong);
        return Ok(clic::FAILED);
    }
    Ok(u8::from(!laid.is_empty()))
}

/// Adds the machine files that a folder holds, in it and in the folders it
/// holds, in the order of their names: those whose name ends with
/// `.machine`. A link to a folder is not followed.
fn held(folder: &Path, files: &mut Vec<PathBuf>) -> io::Result<()> {
    let mut entries = fs::read_dir(folder)?.collect::<io::Result<Vec<_>>>()?;
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            held(&path, files)?;
        } else if path.extension() == Some("machine".as_ref()) {
            files.push(path);
        }
    }
    Ok(())
}

/// A value of the chain, as the run gives it: a whole number as a number,
/// anything else as text.
fn argument(value: &Value) -> Val {
    match value {
        Value::Number(number) if number.is_i64() => {
            Val::Number(number.as_i64().unwrap_or_default())
        }
        Value::String(text) => Val::Text(text.clone()),
        other => Val::Text(other.to_string()),
    }
}

/// Does what the verb says with a flat machine, and returns the status to
/// end with.
fn act(verb: &str, flat: &Flat, described: &Described) -> Result<u8, Box<dyn Error>> {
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
        _ => run(flat, described),
    }
}

/// Runs a machine whose work is commands, once it has passed every check,
/// from its start. A run that saves itself starts a file of its own, which
/// may not be there yet.
fn run(flat: &Flat, described: &Described) -> Result<u8, Box<dyn Error>> {
    let mut wrong = flat.check();
    wrong.extend(flat.shell_check());
    if !wrong.is_empty() {
        return Ok(said(&wrong));
    }
    let kept = match &described.save {
        Some(path) => {
            let kept = Kept::lock(path)?;
            if path.exists() {
                let path = path.display();
                return Err(format!("{path} holds a run already: resume it, or remove it").into());
            }
            Some(kept)
        }
        None => None,
    };
    let start = flat.start()?;
    let answer = described.answer.as_deref();
    go(
        flat,
        start,
        answer,
        &described.running(),
        kept,
        BTreeMap::new(),
    )
}

/// Goes on with the run that a file keeps, from where it stopped, and
/// keeps it there again. A run that has ended says so again.
fn resume(chain: &[OsString]) -> Result<u8, Box<dyn Error>> {
    let [path] = chain else {
        return Err("resume takes the file that a run saved, alone".into());
    };
    let path = Path::new(path);
    let kept = Kept::lock(path)?;
    let read = fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let saved: Saved =
        serde_json::from_slice(&read).map_err(|error| format!("{}: {error}", path.display()))?;
    match saved.run {
        Progress::Ended { outcome, .. } => {
            print(&json!({ "ended": outcome.to_string() }))?;
            Ok(status(&outcome))
        }
        Progress::Waiting { position, waits } => {
            let answer = saved.answer.as_deref();
            go(
                &saved.machine,
                position,
                answer,
                &saved.running,
                Some(kept),
                waits,
            )
        }
    }
}

/// A run that a file keeps.
#[derive(Serialize, Deserialize)]
struct Saved {
    /// The machine that the run started with.
    machine: Flat,
    /// The command line that answers its waits.
    answer: Option<String>,
    /// How it does its work.
    #[serde(default)]
    running: Running,
    run: Progress,
}

/// How far a run that a file keeps has gone.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Progress {
    /// It waits at this position, and since when each of its waits does.
    Waiting {
        position: Position,
        waits: BTreeMap<String, Since>,
    },
    /// It ended, at this state, with this outcome.
    Ended { state: String, outcome: Val },
}

/// Since when a state waits, and until when it may, if it has a limit.
#[derive(Clone, Serialize, Deserialize)]
struct Since {
    #[serde(with = "humantime_serde")]
    since: SystemTime,
    #[serde(
        default,
        with = "humantime_serde",
        skip_serializing_if = "Option::is_none"
    )]
    until: Option<SystemTime>,
}

/// The file of a run, locked for as long as this lives, so that two runs
/// never go on with it at once: the lock is a file of its own, next to it,
/// so that the run's file can be replaced in one step.
struct Kept {
    path: PathBuf,
    _lock: File,
}

impl Kept {
    /// Locks the file of a run, waiting for another run that holds it.
    fn lock(path: &Path) -> Result<Kept, Box<dyn Error>> {
        let mut named = path.as_os_str().to_owned();
        named.push(".lock");
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&named);
        let lock = lock.map_err(|error| format!("{}: {error}", Path::new(&named).display()))?;
        lock.lock()?;
        Ok(Kept {
            path: path.to_owned(),
            _lock: lock,
        })
    }

    /// Writes the run in its file, in one step.
    fn keep(&self, saved: &Saved) -> Result<(), Box<dyn Error>> {
        let mut new = self.path.as_os_str().to_owned();
        new.push(".new");
        fs::write(&new, serde_json::to_vec_pretty(saved)?)?;
        fs::rename(&new, &self.path)?;
        Ok(())
    }
}

/// Runs a machine whose work is commands from a position, and prints when
/// each state starts and ends, with its outcome, and the outcome of the
/// machine. Ends with 0 when that is a success. A run that a file keeps
/// waits for no answer that is not there: once only such waits are left,
/// it saves itself, and ends with 75. `waits` are the states that waited
/// already, and since when.
fn go(
    flat: &Flat,
    from: Position,
    answer: Option<&str>,
    running: &Running,
    kept: Option<Kept>,
    waits: BTreeMap<String, Since>,
) -> Result<u8, Box<dyn Error>> {
    /// A state that has ended, with its outcome.
    #[derive(Serialize)]
    struct Done<'a> {
        state: &'a str,
        outcome: String,
    }
    /// A state that waits, and what for.
    #[derive(Serialize)]
    struct Waits<'a> {
        wait: &'a str,
        about: &'a Value,
    }
    let saving = kept.is_some();
    let answers = Answers::listen(saving);
    let waits = Mutex::new(waits);
    let timeout = || Val::outcome(Head::Timeout, Vec::new());
    // A reader that has left misses what it would have read: the run goes
    // on, as the work it started does.
    let ran = flat.run(
        from,
        |task| {
            let state = task.state.as_str();
            let _ = print(&json!({ "start": state }));
            let outcome = running.shell(task);
            let _ = print(&Done {
                state,
                outcome: outcome.to_string(),
            });
            outcome
        },
        |task| {
            let (state, doing) = (task.state.as_str(), &task.doing);
            let Doing::Wait { about, limit, .. } = doing else {
                return Some(Val::fail());
            };
            let _ = print(&Waits { wait: state, about });
            let since = locked(&waits)
                .entry(state.to_owned())
                .or_insert_with(|| {
                    // A wait that starts, and not one that a resume goes on
                    // with, runs the command before.
                    running.before(task);
                    let since = SystemTime::now();
                    let until = limit.map(|limit| since + limit);
                    Since { since, until }
                })
                .clone();
            // How long the wait may go on, from now.
            let left = || {
                let until = since.until?;
                Some(until.duration_since(SystemTime::now()).unwrap_or_default())
            };
            let outcome = answers
                .early(state)
                .or_else(|| (left() == Some(Duration::ZERO)).then(timeout))
                .or_else(|| {
                    answer.and_then(|command| machine::answer(command, state, doing, left()))
                })
                .or_else(|| (!saving).then(|| answers.wait(state, left())));
            if let Some(outcome) = &outcome {
                locked(&waits).remove(state);
                running.after(task, outcome);
                let _ = print(&Done {
                    state,
                    outcome: outcome.to_string(),
                });
            }
            outcome
        },
    );
    // A machine that the run was not given, a state that misses a value,
    // or an answer that no arm takes, is said as what is wrong.
    let ran = match ran {
        Ok(ran) => ran,
        Err(stopped) => return Ok(said(&[stopped.to_string()])),
    };
    let (run, ended) = match ran {
        Ran::Ended(state, outcome) => {
            let _ = print(&json!({ "ended": outcome.to_string() }));
            let status = status(&outcome);
            (Progress::Ended { state, outcome }, status)
        }
        Ran::Waiting(position) => {
            let waits = waits.into_inner().unwrap_or_else(PoisonError::into_inner);
            (Progress::Waiting { position, waits }, SAVED)
        }
    };
    if let Some(kept) = kept {
        let machine = flat.clone();
        let answer = answer.map(str::to_owned);
        let running = running.clone();
        kept.keep(&Saved {
            machine,
            answer,
            running,
            run,
        })?;
    }
    Ok(ended)
}

/// The status of a run that ended with this outcome: 0 for a success, and
/// 1 otherwise.
fn status(ended: &Val) -> u8 {
    u8::from(!matches!(ended, Val::Outcome { head: Head::Ok, .. }))
}

/// The answers to the waits of a run, which the input of the command gives,
/// one on each line: the state that waits, a space and the answer. An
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
    states: HashMap<String, Sender<Val>>,
    early: HashMap<String, VecDeque<Val>>,
}

impl Answers {
    /// Reads the answers on the input of the command: all of them at once,
    /// before anything runs, when `first`, and nothing from a terminal
    /// then; otherwise on a thread of its own, as they come, until the
    /// input ends.
    fn listen(first: bool) -> Arc<Answers> {
        let answers = Arc::new(Answers {
            waiting: Mutex::new(Waiting::default()),
            over: AtomicBool::new(false),
        });
        if first {
            if !io::stdin().is_terminal() {
                for line in io::stdin().lock().lines().map_while(Result::ok) {
                    answers.heard(&line);
                }
            }
            answers.over.store(true, Ordering::SeqCst);
            return answers;
        }
        let listening = Arc::clone(&answers);
        thread::spawn(move || {
            for line in io::stdin().lock().lines().map_while(Result::ok) {
                listening.heard(&line);
            }
            listening.over.store(true, Ordering::SeqCst);
            // The waits that are left end at once.
            locked(&listening.waiting).states.clear();
        });
        answers
    }

    /// Takes a line of the input: an answer for the state that waits for
    /// it, or one that it keeps until its state waits.
    fn heard(&self, line: &str) {
        let Some((state, answer)) = line.trim().split_once(' ') else {
            eprintln!("machine: an answer is a state, a space and the answer: {line}");
            return;
        };
        let answer = Val::outcome(Head::Ok, vec![Val::Text(answer.trim().to_owned())]);
        let mut waiting = locked(&self.waiting);
        if let Some(waits) = waiting.states.remove(state) {
            if let Err(mpsc::SendError(answer)) = waits.send(answer) {
                waiting
                    .early
                    .entry(state.to_owned())
                    .or_default()
                    .push_back(answer);
            }
        } else {
            waiting
                .early
                .entry(state.to_owned())
                .or_default()
                .push_back(answer);
        }
    }

    /// The first answer that came for a state before it waited, if one did.
    fn early(&self, state: &str) -> Option<Val> {
        locked(&self.waiting).early.get_mut(state)?.pop_front()
    }

    /// Waits for the answer to a state, for as long as the limit says:
    /// `@timeout` once the limit has passed, or the input has ended.
    fn wait(&self, state: &str, limit: Option<Duration>) -> Val {
        let timeout = || Val::outcome(Head::Timeout, Vec::new());
        let (answer, answered) = mpsc::channel();
        {
            let mut waiting = locked(&self.waiting);
            let early = waiting.early.get_mut(state).and_then(VecDeque::pop_front);
            if let Some(answer) = early {
                return answer;
            }
            if self.over.load(Ordering::SeqCst) {
                return timeout();
            }
            waiting.states.insert(state.to_owned(), answer);
        }
        let mut answer = match limit {
            Some(limit) => answered.recv_timeout(limit).ok(),
            None => answered.recv().ok(),
        };
        if answer.is_none() {
            let mut waiting = locked(&self.waiting);
            waiting.states.remove(state);
            answer = answered.try_recv().ok();
        }
        answer.unwrap_or_else(timeout)
    }
}

/// What a mutex holds, which a thread that panicked does not keep from the
/// others.
fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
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
