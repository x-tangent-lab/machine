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
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, SystemTime};

use clic::Clic;
use machine::syntax::Head;
use machine::{
    Cancel, Doing, Ending, Flat, Position, Program, Ran, RunOptions, Running, ShellOptions,
    Stopped, Val,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The status of a run that saved itself, to resume later: the one that
/// `sysexits` has for "try again later".
const SAVED: u8 = 75;

/// Describe, check, explore, draw, run, and format state machines.
#[derive(Clic)]
#[clic(name = "machine", version, no_env, overrides = "both")]
struct Cli {
    /// Entry `.machine` file, resolved relative to the config file or working folder.
    entry: Option<clic::Path>,
    /// Machine of the entry file to start (omit for the only one, or all in `check`).
    start: Option<String>,
    /// Roots of module paths, after the entry's folder.
    #[clic(default)]
    library: Vec<clic::Path>,
    /// Arguments given to the starting machine, by name.
    #[clic(default)]
    arg: BTreeMap<String, ArgValue>,
    /// Command line that answers each wait, in place of standard input.
    answer: Option<String>,
    /// File where a run saves itself once only unanswered waits are left.
    save: Option<clic::Path>,
    /// Whether what commands write goes to standard error as it comes.
    #[clic(default = true)]
    show: bool,
    /// Folder where each run of each state's command keeps what it writes.
    logs: Option<clic::Path>,
    /// Argument list put before every command of a state.
    #[clic(default)]
    prefix: Vec<String>,
    /// Command line run before each state's work or wait.
    before: Option<String>,
    /// Command line run once each state's work or wait has ended.
    after: Option<String>,
    /// Working directory for commands and before/after hooks.
    dir: Option<clic::Path>,
    /// Base environment variables applied before state values.
    #[clic(default)]
    env: BTreeMap<String, String>,
    /// Maximum number of concurrent work tasks (waits are unbounded).
    #[clic(min = 1)]
    concurrency: Option<usize>,
    #[clic(subcommand)]
    command: Command,
}

#[derive(Clic)]
enum Command {
    /// Check the flat machine (or every top-level machine and type when `start` is omitted).
    Check {
        /// Print diagnostics as a JSON array on standard output.
        #[clic(default)]
        json: bool,
    },
    /// Explore every path of the flat machine and print JSON lines.
    Explore,
    /// Print the flat machine as versioned JSON (`schema_version = 2`).
    Flatten,
    /// Print the flat machine as a Graphviz DOT graph.
    Graph,
    /// Run the flat machine with commands as its work.
    Run,
    /// Resume a run previously saved with `--save`.
    #[clic(no_config)]
    Resume {
        /// Saved run file.
        #[clic(positional)]
        file: PathBuf,
    },
    /// Format machine files and folders in place (or verify layout with `--check`).
    #[clic(no_config)]
    Fmt {
        /// Check layout without rewriting files; exit 1 if any file would change.
        #[clic(default)]
        check: bool,
        /// Machine files or folders to format.
        #[clic(positional, non_empty)]
        files: Vec<PathBuf>,
    },
}

impl Cli {
    /// How the run does its work.
    fn running(&self) -> Running {
        Running {
            show: self.show,
            logs: self.logs.as_ref().map(|path| path.0.clone()),
            prefix: self.prefix.clone(),
            before: self.before.clone(),
            after: self.after.clone(),
            dir: self.dir.as_ref().map(|path| path.0.clone()),
            env: self.env.clone(),
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let status = match &cli.command {
        Command::Resume { file } => resume(file),
        Command::Fmt { check, files } => formatted(files, *check),
        Command::Check { .. }
        | Command::Explore
        | Command::Flatten
        | Command::Graph
        | Command::Run => dispatch(&cli),
    };
    ExitCode::from(status.unwrap_or_else(|error: Box<dyn Error>| {
        eprintln!("machine: {error}");
        clic::exit::ERROR
    }))
}

fn dispatch(cli: &Cli) -> Result<u8, Box<dyn Error>> {
    let Some(entry) = &cli.entry else {
        eprintln!("machine: missing required option `entry`");
        return Ok(clic::exit::USAGE);
    };
    let mut roots: Vec<PathBuf> = cli.library.iter().map(|root| root.0.clone()).collect();
    if let Some(path) = env::var_os("MACHINE_PATH") {
        roots.extend(env::split_paths(&path));
    }
    let check_json = matches!(cli.command, Command::Check { json: true });
    let program = match Program::load(entry, &roots) {
        Ok(program) => program,
        Err(wrong) => {
            return if check_json {
                report_json(&wrong.0)
            } else {
                Ok(said(&wrong.0))
            };
        }
    };
    let arguments: BTreeMap<String, Val> = cli
        .arg
        .iter()
        .map(|(name, value)| (name.clone(), value.0.clone()))
        .collect();
    if let Command::Check { json } = cli.command {
        let diagnostics = program.check(cli.start.as_deref(), &arguments);
        return if json {
            report_json(&diagnostics)
        } else {
            Ok(said(&diagnostics))
        };
    }
    Ok(match program.flatten(cli.start.as_deref(), &arguments) {
        Ok(flat) => act(&cli.command, &flat, cli)?,
        Err(wrong) => said(&wrong.0),
    })
}

fn report_json(diagnostics: &[machine::Diagnostic]) -> Result<u8, Box<dyn Error>> {
    let mut printed = io::stdout().lock();
    serde_json::to_writer_pretty(&mut printed, diagnostics)?;
    writeln!(printed)?;
    Ok(u8::from(!diagnostics.is_empty()))
}

/// Writes each machine file it is given, or that a folder it is given
/// holds, in its layout, and prints the name of each one it changed (or,
/// with `check_only`, checks layout without rewriting files). Each file is
/// laid out before any is written, and one that cannot be read or laid out
/// is said with its name, and left as it is. It ends with 1 when any file
/// changed (or would change) or failed.
fn formatted(given: &[PathBuf], check_only: bool) -> Result<u8, Box<dyn Error>> {
    let mut files = Vec::new();
    let mut wrong = Vec::new();
    for given in given.iter().map(PathBuf::as_path) {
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
        if !check_only {
            fs::write(file, written)?;
        }
        println!("{}", file.display());
    }
    if !wrong.is_empty() {
        said(&wrong);
        return Ok(clic::exit::ERROR);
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

/// A starting-machine argument read from `clic`'s merged tree (config files
/// and CLI overrides).
struct ArgValue(Val);

impl clic::value::Value for ArgValue {
    const TYPE_SPEC: clic::value::TypeSpec = clic::value::TypeSpec::Custom("value");

    fn read(entry: &clic::tree::Entry, ctx: &mut clic::value::ReadCtx) -> Option<Self> {
        entry_to_json(entry, ctx).map(|value| Self(argument(&value)))
    }
}

/// Converts a `clic` tree entry into JSON so whole numbers, arrays, and
/// nested record tables keep their native types across config files and
/// CLI overrides.
fn entry_to_json(entry: &clic::tree::Entry, ctx: &mut clic::value::ReadCtx) -> Option<Value> {
    use clic::tree::{Node, Scalar};
    match &entry.node {
        Node::Scalar(Scalar::Int(i)) => Some(
            i64::try_from(*i)
                .map(|n| Value::Number(n.into()))
                .or_else(|_| u64::try_from(*i).map(|n| Value::Number(n.into())))
                .unwrap_or_else(|_| Value::String(i.to_string())),
        ),
        Node::Scalar(Scalar::Uint(u)) => Some(
            u64::try_from(*u)
                .map(|n| Value::Number(n.into()))
                .unwrap_or_else(|_| Value::String(u.to_string())),
        ),
        Node::Scalar(Scalar::Float(f)) => Some(
            serde_json::Number::from_f64(*f)
                .map_or_else(|| Value::String(f.to_string()), Value::Number),
        ),
        Node::Scalar(Scalar::Bool(b)) => Some(Value::Bool(*b)),
        Node::Scalar(Scalar::String(s)) => Some(Value::String(s.clone())),
        Node::Scalar(Scalar::Null) => Some(Value::Null),
        Node::Scalar(Scalar::OsString(_)) => {
            ctx.error(
                entry,
                clic::ErrorKind::Deserialize,
                "argument must be valid UTF-8",
            );
            None
        }
        Node::Typed { value, .. } => Some(match canonical_i64(value) {
            Some(n) => Value::Number(n.into()),
            None => Value::String(value.clone()),
        }),
        Node::List(items) => {
            let mut out = Vec::with_capacity(items.len());
            let mut ok = true;
            for item in items {
                match entry_to_json(item, ctx) {
                    Some(v) => out.push(v),
                    None => ok = false,
                }
            }
            ok.then_some(Value::Array(out))
        }
        Node::Table(table) => {
            let mut out = serde_json::Map::with_capacity(table.len());
            let mut ok = true;
            for (key, child) in table {
                ctx.push(key.clone());
                match entry_to_json(child, ctx) {
                    Some(v) => {
                        out.insert(key.clone(), v);
                    }
                    None => ok = false,
                }
                ctx.pop();
            }
            ok.then_some(Value::Object(out))
        }
        other => {
            ctx.error(
                entry,
                clic::ErrorKind::Deserialize,
                format!("unsupported argument value type `{}`", other.type_name()),
            );
            None
        }
    }
}

/// Parses an unquoted canonical base-10 `i64` (rejecting leading zeros, `+`,
/// and `-0` so strings like `007` or `+1` stay text).
fn canonical_i64(text: &str) -> Option<i64> {
    let digits = text.strip_prefix('-').unwrap_or(text);
    let valid = digits == "0"
        || (digits
            .as_bytes()
            .first()
            .is_some_and(|b| b.is_ascii_digit() && *b != b'0')
            && digits.bytes().all(|b| b.is_ascii_digit()));
    if valid && text != "-0" {
        text.parse().ok()
    } else {
        None
    }
}

/// A value of the chain, as the run gives it: whole numbers as numbers,
/// arrays as lists, and tables or other values as JSON text (which typed
/// record parameters read into records).
fn argument(value: &Value) -> Val {
    match value {
        Value::Number(number) if number.is_i64() => {
            Val::Number(number.as_i64().unwrap_or_default())
        }
        Value::String(text) => Val::Text(text.clone()),
        Value::Array(list) => Val::List(list.iter().map(argument).collect()),
        other => Val::Text(other.to_string()),
    }
}

/// Does what the command says with a flat machine, and returns the status to
/// end with.
fn act(command: &Command, flat: &Flat, cli: &Cli) -> Result<u8, Box<dyn Error>> {
    match command {
        Command::Check { .. } => Ok(said(&flat.check())),
        Command::Explore => {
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
        Command::Graph => {
            print!("{}", flat.graph());
            Ok(0)
        }
        Command::Flatten => {
            let mut printed = io::stdout().lock();
            serde_json::to_writer_pretty(&mut printed, flat)?;
            writeln!(printed)?;
            Ok(0)
        }
        Command::Run => run(flat, cli),
        Command::Resume { .. } | Command::Fmt { .. } => unreachable!(),
    }
}

/// Runs a machine whose work is commands, once it has passed every check,
/// from its start. A run that saves itself starts a file of its own, which
/// may not be there yet.
fn run(flat: &Flat, cli: &Cli) -> Result<u8, Box<dyn Error>> {
    let mut wrong: Vec<String> = flat.check().into_iter().map(|d| d.to_string()).collect();
    wrong.extend(flat.shell_check());
    if !wrong.is_empty() {
        return Ok(said(&wrong));
    }
    let kept = match &cli.save {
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
    let answer = cli.answer.as_deref();
    go(
        flat,
        start,
        answer,
        &cli.running(),
        cli.concurrency,
        kept,
        BTreeMap::new(),
    )
}

/// Goes on with the run that a file keeps, from where it stopped, and
/// keeps it there again. A run that has ended says so again.
fn resume(path: &Path) -> Result<u8, Box<dyn Error>> {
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
                saved.concurrency,
                Some(kept),
                waits,
            )
        }
    }
}

/// A run that a file keeps.
#[derive(Serialize, Deserialize)]
struct Saved {
    #[serde(
        serialize_with = "serialize_schema_version",
        deserialize_with = "deserialize_schema_version"
    )]
    schema_version: u32,
    /// The machine that the run started with.
    machine: Flat,
    /// The command line that answers its waits.
    answer: Option<String>,
    /// How it does its work.
    #[serde(default)]
    running: Running,
    /// Work-only concurrency bound, if one was set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    concurrency: Option<usize>,
    run: Progress,
}

fn serialize_schema_version<S: serde::Serializer>(
    version: &u32,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_u32(*version)
}

fn deserialize_schema_version<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<u32, D::Error> {
    let version = u32::deserialize(deserializer)?;
    if version != machine::SCHEMA_VERSION {
        return Err(serde::de::Error::custom(format!(
            "unsupported schema_version {version}: this version of machine supports schema_version {}",
            machine::SCHEMA_VERSION
        )));
    }
    Ok(version)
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
    concurrency: Option<usize>,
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
    let cancel = Cancel::new();
    let wake_answers = Arc::clone(&answers);
    let sig_guard =
        signals::Guard::install(cancel.clone(), Arc::new(move || wake_answers.cancel()));
    let mut options = RunOptions::new().cancel(cancel);
    options.concurrency = concurrency;
    let waits = Mutex::new(waits);
    let timeout = || Val::outcome(Head::Timeout, Vec::new());
    // A reader that has left misses what it would have read: the run goes
    // on, as the work it started does.
    let ran = flat.run_with(
        from,
        &options,
        |task, ctx| {
            let state = task.state.as_str();
            let _ = print(&json!({ "start": state }));
            let outcome = running.shell_with(
                task,
                &ShellOptions::new().cancel(&ctx.cancel).tag(ctx.concurrent),
            );
            if !ctx.cancel.is_cancelled() {
                let _ = print(&Done {
                    state,
                    outcome: outcome.to_string(),
                });
            }
            outcome
        },
        |task, ctx| {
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
                    answer.and_then(|command| {
                        machine::answer_with(command, state, doing, left(), Some(&ctx.cancel))
                    })
                })
                .or_else(|| (!saving).then(|| answers.wait(state, left(), &ctx.cancel)));
            if !ctx.cancel.is_cancelled()
                && let Some(outcome) = &outcome
            {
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
    let caught_signal = sig_guard.as_ref().and_then(signals::Guard::caught);
    drop(sig_guard);
    // A machine that the run was not given, a state that misses a value,
    // or an answer that no arm takes, is said as what is wrong.
    let ran = match ran {
        Ok(ran) => ran,
        Err(Stopped::Cancelled(position)) => {
            if let Some(kept) = kept {
                let waits = waits.into_inner().unwrap_or_else(PoisonError::into_inner);
                kept.keep(&Saved {
                    schema_version: machine::SCHEMA_VERSION,
                    machine: flat.clone(),
                    answer: answer.map(str::to_owned),
                    running: running.clone(),
                    concurrency,
                    run: Progress::Waiting {
                        position: *position,
                        waits,
                    },
                })?;
            }
            let code = caught_signal.map_or(1, |sig| (128 + sig) as u8);
            return Ok(code);
        }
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
        other => return Err(format!("unexpected run outcome: {other:?}").into()),
    };
    if let Some(kept) = kept {
        let machine = flat.clone();
        let answer = answer.map(str::to_owned);
        let running = running.clone();
        kept.keep(&Saved {
            schema_version: machine::SCHEMA_VERSION,
            machine,
            answer,
            running,
            concurrency,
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
    /// Whether the run was cancelled by a signal.
    cancelled: AtomicBool,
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
            cancelled: AtomicBool::new(false),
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

    /// Wakes every thread waiting on stdin answers after cancellation.
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.over.store(true, Ordering::SeqCst);
        locked(&self.waiting).states.clear();
    }

    /// Waits for the answer to a state, for as long as the limit says:
    /// `@timeout` once the limit has passed, the input has ended, or `cancel`
    /// is triggered.
    fn wait(&self, state: &str, limit: Option<Duration>, cancel: &Cancel) -> Val {
        let timeout = || Val::outcome(Head::Timeout, Vec::new());
        if self.cancelled.load(Ordering::SeqCst) || cancel.is_cancelled() {
            return timeout();
        }
        let (answer, answered) = mpsc::channel();
        {
            let mut waiting = locked(&self.waiting);
            let early = waiting.early.get_mut(state).and_then(VecDeque::pop_front);
            if let Some(answer) = early {
                return answer;
            }
            if self.over.load(Ordering::SeqCst) || cancel.is_cancelled() {
                return timeout();
            }
            waiting.states.insert(state.to_owned(), answer);
        }
        let deadline = limit.map(|limit| std::time::Instant::now() + limit);
        let mut answer = loop {
            if cancel.is_cancelled() || self.cancelled.load(Ordering::SeqCst) {
                break None;
            }
            let step = match deadline {
                Some(deadline) => {
                    let now = std::time::Instant::now();
                    if now >= deadline {
                        break None;
                    }
                    (deadline - now).min(Duration::from_millis(50))
                }
                None => Duration::from_millis(50),
            };
            match answered.recv_timeout(step) {
                Ok(value) => break Some(value),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break None,
            }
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
fn said<T: fmt::Display>(wrong: &[T]) -> u8 {
    for wrong in wrong {
        eprintln!("machine: {wrong}");
    }
    u8::from(!wrong.is_empty())
}

#[cfg(unix)]
mod signals {
    use std::ffi::c_void;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicI32, Ordering};
    use std::thread::{self, JoinHandle};

    use machine::Cancel;

    const SIGINT: i32 = 2;
    const SIGTERM: i32 = 15;
    const SIG_DFL: usize = 0;

    static WRITE_FD: AtomicI32 = AtomicI32::new(-1);
    static CAUGHT: AtomicI32 = AtomicI32::new(0);

    unsafe extern "C" {
        fn pipe(fds: *mut i32) -> i32;
        fn read(fd: i32, buf: *mut c_void, count: usize) -> isize;
        fn write(fd: i32, buf: *const c_void, count: usize) -> isize;
        fn close(fd: i32) -> i32;
        fn signal(sig: i32, handler: usize) -> usize;
    }

    extern "C" fn handle(sig: i32) {
        CAUGHT.store(sig, Ordering::SeqCst);
        let fd = WRITE_FD.load(Ordering::SeqCst);
        if fd >= 0 {
            let byte = sig as u8;
            // SAFETY: POSIX `write` on a pipe descriptor is async-signal-safe.
            unsafe {
                write(fd, (&byte as *const u8).cast::<c_void>(), 1);
            }
        }
    }

    pub struct Guard {
        write_fd: i32,
        watcher: Option<JoinHandle<()>>,
    }

    impl Guard {
        pub fn install(cancel: Cancel, on_cancel: Arc<dyn Fn() + Send + Sync>) -> Option<Guard> {
            let mut fds = [-1i32; 2];
            if unsafe { pipe(fds.as_mut_ptr()) } != 0 {
                return None;
            }
            let (read_fd, write_fd) = (fds[0], fds[1]);
            CAUGHT.store(0, Ordering::SeqCst);
            WRITE_FD.store(write_fd, Ordering::SeqCst);
            unsafe {
                signal(SIGINT, handle as *const () as usize);
                signal(SIGTERM, handle as *const () as usize);
            }
            let watcher = thread::spawn(move || {
                let mut byte = 0u8;
                let n = unsafe { read(read_fd, (&mut byte as *mut u8).cast::<c_void>(), 1) };
                unsafe {
                    close(read_fd);
                }
                if n > 0 && byte != 0 {
                    on_cancel();
                    cancel.cancel();
                }
            });
            Some(Guard {
                write_fd,
                watcher: Some(watcher),
            })
        }

        pub fn caught(&self) -> Option<i32> {
            let sig = CAUGHT.load(Ordering::SeqCst);
            (sig > 0).then_some(sig)
        }
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            unsafe {
                signal(SIGINT, SIG_DFL);
                signal(SIGTERM, SIG_DFL);
            }
            WRITE_FD.store(-1, Ordering::SeqCst);
            let zero = 0u8;
            unsafe {
                write(self.write_fd, (&zero as *const u8).cast::<c_void>(), 1);
                close(self.write_fd);
            }
            if let Some(watcher) = self.watcher.take() {
                let _ = watcher.join();
            }
        }
    }
}

#[cfg(not(unix))]
mod signals {
    use machine::Cancel;
    use std::sync::Arc;

    pub struct Guard;

    impl Guard {
        pub fn install(_cancel: Cancel, _on_cancel: Arc<dyn Fn() + Send + Sync>) -> Option<Guard> {
            Some(Guard)
        }

        pub fn caught(&self) -> Option<i32> {
            None
        }
    }
}
