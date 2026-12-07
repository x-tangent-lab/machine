//! Running a flat machine from a position: its work and its waits are done
//! by the caller, at the same time in the branches of a parallel state, to
//! the end of the machine, or until nothing is left but waits that have no
//! answer yet. And work as a command, whose output, errors and exit status
//! are its outcome, with what it writes shown, kept in files or neither, a
//! prefix before it, and commands before and after; and the answer to a
//! wait from a shell command.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::{Duration, Instant};

use humantime_serde::re::humantime;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::syntax::Head;
use crate::{At, Does, Doing, Flat, Position, Refused, Task, Val, VisitChain, Work};

/// Which output stream of a command produced a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stream {
    Stdout,
    Stderr,
}

/// A cloneable, thread-safe handle that cancels a run (or one task) and
/// terminates any active child process groups registered with it.
#[derive(Clone, Default)]
pub struct Cancel {
    inner: Arc<CancelInner>,
}

#[derive(Default)]
struct CancelInner {
    cancelled: AtomicBool,
    state: Mutex<CancelState>,
}

#[derive(Default)]
struct CancelState {
    cancelled: bool,
    pgids: BTreeSet<i32>,
    children: Vec<Weak<CancelInner>>,
}

impl Cancel {
    /// Creates a new cancellation handle.
    pub fn new() -> Cancel {
        Cancel::default()
    }

    /// Whether cancellation has been triggered.
    pub fn is_cancelled(&self) -> bool {
        self.inner.cancelled.load(Ordering::SeqCst)
    }

    /// Creates a child handle that cancels automatically when this handle is
    /// cancelled, while allowing independent cancellation of the child alone.
    pub fn child(&self) -> Cancel {
        let mut state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let child = Cancel::new();
        if state.cancelled {
            child.inner.cancelled.store(true, Ordering::SeqCst);
            child
                .inner
                .state
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .cancelled = true;
            return child;
        }
        state.children.retain(|weak| weak.strong_count() > 0);
        state.children.push(Arc::downgrade(&child.inner));
        child
    }

    /// Triggers cancellation, cascades to child handles, and terminates every
    /// tracked child process group (`SIGTERM`, brief grace, then `SIGKILL`).
    pub fn cancel(&self) {
        let mut pgids = Vec::new();
        let mut stack = vec![Arc::clone(&self.inner)];
        while let Some(node) = stack.pop() {
            node.cancelled.store(true, Ordering::SeqCst);
            let mut state = node
                .state
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            state.cancelled = true;
            pgids.extend(state.pgids.iter().copied());
            for weak in &state.children {
                if let Some(child) = weak.upgrade() {
                    stack.push(child);
                }
            }
            state.children.retain(|weak| weak.strong_count() > 0);
        }
        unix::terminate_pgids(&pgids);
    }

    /// Registers a spawned child process group; if already cancelled,
    /// terminates it immediately so no child can escape a concurrent cancel.
    fn register_pgid(&self, pgid: i32) -> PgidGuard {
        let already_cancelled = {
            let mut state = self
                .inner
                .state
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            state.pgids.insert(pgid);
            state.cancelled
        };
        if already_cancelled {
            unix::terminate_pgid(pgid);
        }
        PgidGuard {
            inner: Arc::clone(&self.inner),
            pgid,
        }
    }
}

struct PgidGuard {
    inner: Arc<CancelInner>,
    pgid: i32,
}

impl Drop for PgidGuard {
    fn drop(&mut self) {
        let mut state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        state.pgids.remove(&self.pgid);
    }
}

/// Execution options for [`Flat::run_with`].
#[derive(Clone, Default)]
pub struct RunOptions {
    /// Maximum number of work tasks (`Command`, `Arguments`, `Data`) running
    /// concurrently. `Wait` tasks are never queued behind this limit.
    /// `None` (or `Some(0)`) means unbounded.
    pub concurrency: Option<usize>,
    /// Optional cancellation handle for the run.
    pub cancel: Option<Cancel>,
}

/// Runtime context passed to each task invoked by [`Flat::run_with`].
pub struct Context {
    /// Cancellation handle for this task (cancelled when the run is cancelled).
    pub cancel: Cancel,
    /// Whether more than one work task is running concurrently.
    pub concurrent: bool,
}

/// Line-buffered callback invoked for each line written by a command.
pub type OutputHook<'a> = dyn Fn(&str, Stream, &str) + Sync + 'a;

/// Per-call runtime controls for [`Running::shell_with`] that are not part of
/// serializable [`Running`] configuration.
#[derive(Default)]
pub struct ShellOptions<'a> {
    /// Cancellation handle whose tracked child process group is killed on cancel.
    pub cancel: Option<&'a Cancel>,
    /// When `true` and `Running.show` is enabled, prefix each line written to
    /// stderr with `[<state>] ` so concurrent output never interleaves mid-line.
    pub tag: bool,
    /// Optional line-buffered hook invoked with `(state, stream, line)` for
    /// every line written by the command (flushing any trailing partial line
    /// on EOF).
    pub on_output: Option<&'a OutputHook<'a>>,
}

#[cfg(unix)]
mod unix {
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command};
    use std::thread;
    use std::time::{Duration, Instant};

    const SIGTERM: i32 = 15;
    const SIGKILL: i32 = 9;
    const GRACE: Duration = Duration::from_millis(200);

    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }

    pub fn isolate(command: &mut Command) {
        command.process_group(0);
    }

    pub fn terminate_pgid(pgid: i32) {
        terminate_pgids(&[pgid]);
    }

    pub fn terminate_pgids(pgids: &[i32]) {
        let valid: Vec<i32> = pgids.iter().copied().filter(|&p| p > 0).collect();
        if valid.is_empty() {
            return;
        }
        for &pgid in &valid {
            // SAFETY: POSIX `kill(-pgid, SIGTERM)` signals the process group.
            unsafe {
                kill(-pgid, SIGTERM);
            }
        }
        let deadline = Instant::now() + GRACE;
        while Instant::now() < deadline {
            let any_alive = valid.iter().any(|&pgid| unsafe { kill(-pgid, 0) } == 0);
            if !any_alive {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        for &pgid in &valid {
            unsafe {
                kill(-pgid, SIGKILL);
            }
        }
    }

    /// Terminates a process group whose leader is `child`, reaping `child`
    /// during the grace period so `kill(-pgid, 0)` does not wait on a zombie.
    pub fn terminate_child_group(child: &mut Child) {
        let pgid = i32::try_from(child.id()).unwrap_or(0);
        if pgid <= 0 {
            let _ = child.kill();
            let _ = child.wait();
            return;
        }
        unsafe {
            kill(-pgid, SIGTERM);
        }
        let deadline = Instant::now() + GRACE;
        while Instant::now() < deadline {
            let _ = child.try_wait();
            if unsafe { kill(-pgid, 0) } != 0 {
                let _ = child.wait();
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        unsafe {
            kill(-pgid, SIGKILL);
        }
        let _ = child.wait();
    }
}

#[cfg(not(unix))]
mod unix {
    use std::process::{Child, Command};

    pub fn isolate(_command: &mut Command) {}
    pub fn terminate_pgid(_pgid: i32) {}
    pub fn terminate_pgids(_pgids: &[i32]) {}
    pub fn terminate_child_group(child: &mut Child) {
        let _ = child.kill();
        let _ = child.wait();
    }
}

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
    /// is given the task: the state, what to do with its values filled in,
    /// and how many times its call has entered it. The branches of a
    /// parallel state have theirs done at the same time, each on a thread
    /// of its own. A machine with a state that no run can do is refused
    /// before anything runs.
    pub fn run(
        &self,
        from: Position,
        work: impl Fn(&Task) -> Val + Sync,
        wait: impl Fn(&Task) -> Option<Val> + Sync,
    ) -> Result<Ran, Stopped> {
        self.run_with(
            from,
            &RunOptions::default(),
            |task, _| work(task),
            |task, _| wait(task),
        )
    }

    /// Runs the machine from a position with execution options (work-only
    /// concurrency bound and cancellation handle). `Wait` tasks are never
    /// queued behind `options.concurrency`.
    pub fn run_with(
        &self,
        from: Position,
        options: &RunOptions,
        work: impl Fn(&Task, &Context) -> Val + Sync,
        wait: impl Fn(&Task, &Context) -> Option<Val> + Sync,
    ) -> Result<Ran, Stopped> {
        self.check_runnable()?;
        let root_cancel = options.cancel.clone().unwrap_or_default();
        if root_cancel.is_cancelled() {
            return Err(Stopped::Cancelled(Box::new(from)));
        }
        let work_limit = options.concurrency.filter(|&cap| cap > 0);
        thread::scope(|scope| {
            let (done, results) = mpsc::channel();
            let mut position = from;
            // Active tasks mapped to their unique generation id, visit-chain
            // key, and task-local cancellation handle.
            struct ActiveTask {
                id: u64,
                key: VisitChain,
                cancel: Cancel,
            }
            let mut next_id = 0u64;
            let mut started: BTreeMap<String, ActiveTask> = BTreeMap::new();
            let mut running_work = 0usize;
            let mut running_waits = 0usize;
            loop {
                if root_cancel.is_cancelled() {
                    return Err(Stopped::Cancelled(Box::new(position)));
                }
                let tasks = match self.at(&position) {
                    At::End(state, outcome) => {
                        return Ok(Ran::Ended(state.to_owned(), outcome.clone()));
                    }
                    At::Pending(tasks) => tasks,
                };
                let keys = self.task_keys(&position);
                let mut wait_batch = Vec::new();
                let mut work_batch = Vec::new();
                for task in tasks {
                    if started.contains_key(&task.state) {
                        continue;
                    }
                    if matches!(task.doing, Doing::Wait { .. }) {
                        wait_batch.push(task);
                    } else if work_limit.is_none_or(|cap| running_work + work_batch.len() < cap) {
                        work_batch.push(task);
                    }
                }
                let concurrent_work = running_work + work_batch.len() > 1;
                for task in wait_batch {
                    next_id += 1;
                    let id = next_id;
                    let task_cancel = root_cancel.child();
                    let key = keys.get(&task.state).cloned().unwrap_or_default();
                    started.insert(
                        task.state.clone(),
                        ActiveTask {
                            id,
                            key,
                            cancel: task_cancel.clone(),
                        },
                    );
                    running_waits += 1;
                    let told = Told {
                        id,
                        state: task.state.clone(),
                        is_work: false,
                        done: Some(done.clone()),
                    };
                    let ctx = Context {
                        cancel: task_cancel,
                        concurrent: false,
                    };
                    let wait = &wait;
                    scope.spawn(move || {
                        let outcome = wait(&task, &ctx);
                        told.tell(outcome);
                    });
                }
                for task in work_batch {
                    next_id += 1;
                    let id = next_id;
                    let task_cancel = root_cancel.child();
                    let key = keys.get(&task.state).cloned().unwrap_or_default();
                    started.insert(
                        task.state.clone(),
                        ActiveTask {
                            id,
                            key,
                            cancel: task_cancel.clone(),
                        },
                    );
                    running_work += 1;
                    let told = Told {
                        id,
                        state: task.state.clone(),
                        is_work: true,
                        done: Some(done.clone()),
                    };
                    let ctx = Context {
                        cancel: task_cancel,
                        concurrent: concurrent_work,
                    };
                    let work = &work;
                    scope.spawn(move || {
                        let outcome = Some(work(&task, &ctx));
                        told.tell(outcome);
                    });
                }
                if running_work + running_waits == 0 {
                    return Ok(Ran::Waiting(position));
                }
                let (id, state, is_work, ending) =
                    results.recv().expect("each task tells how it ended");
                if is_work {
                    running_work -= 1;
                } else {
                    running_waits -= 1;
                }
                if root_cancel.is_cancelled() {
                    return Err(Stopped::Cancelled(Box::new(position)));
                }
                if !started.get(&state).is_some_and(|active| active.id == id) {
                    // Task was already cancelled after an early-exit arm; ignore its outcome.
                    continue;
                }
                let outcome = match ending {
                    Ending::Outcome(outcome) => outcome,
                    Ending::Unanswered => continue,
                    Ending::Panicked => {
                        for active in started.into_values() {
                            active.cancel.cancel();
                        }
                        panic!("the task of the state `{state}` panicked");
                    }
                };
                started.remove(&state);
                position = match self.next(&position, &state, &outcome) {
                    Ok(position) => position,
                    Err(refused) => {
                        for active in started.into_values() {
                            active.cancel.cancel();
                        }
                        return Err(refused.into());
                    }
                };
                // Cancel any active tasks no longer present under the same visit
                // instance in the new position (e.g. after an early-exit `!` arm
                // exited or restarted a parallel state).
                let still_pending = self.task_keys(&position);
                let obsolete: Vec<(String, Cancel)> = started
                    .iter()
                    .filter(|(name, active)| still_pending.get(*name) != Some(&active.key))
                    .map(|(name, active)| (name.clone(), active.cancel.clone()))
                    .collect();
                for (name, cancel) in obsolete {
                    started.remove(&name);
                    cancel.cancel();
                }
            }
        })
    }

    /// Checks that every state (and parallel branch) of this flat machine can
    /// be run: no state is open (missing a machine argument) or misses a value.
    pub fn check_runnable(&self) -> Result<(), Stopped> {
        match self.unrunnable() {
            Some(stopped) => Err(stopped),
            None => Ok(()),
        }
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
                Does::Parallel(branches) => {
                    branches.iter().find_map(|branch| branch.flat.unrunnable())
                }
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
                Does::Parallel(branches) => wrong.extend(
                    branches
                        .iter()
                        .flat_map(|branch| branch.flat.shell_check()),
                ),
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
    /// The run was cancelled before reaching an end, at its last consistent
    /// position.
    Cancelled(Box<Position>),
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
            Stopped::Cancelled(_) => write!(formatter, "the run was cancelled"),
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
    id: u64,
    state: String,
    is_work: bool,
    done: Option<Sender<(u64, String, bool, Ending)>>,
}

impl Told {
    fn tell(mut self, outcome: Option<Val>) {
        if let Some(done) = self.done.take() {
            let ending = outcome.map_or(Ending::Unanswered, Ending::Outcome);
            let _ = done.send((self.id, self.state.clone(), self.is_work, ending));
        }
    }
}

impl Drop for Told {
    fn drop(&mut self) {
        // It is dropped without having told only when its task panicked.
        if let Some(done) = self.done.take() {
            let _ = done.send((self.id, self.state.clone(), self.is_work, Ending::Panicked));
        }
    }
}

/// How work is done as commands: where what they write goes, besides the
/// outcome, which always keeps it; what comes before each command; and
/// the command lines that run before and after each state's work or wait.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Running {
    /// Whether what commands write is copied to the standard error as it
    /// comes.
    pub show: bool,
    /// A folder where each run of each state's command writes what it
    /// writes: `<logs>/<state>/<number>.out` and `.err`, numbered from 1, and
    /// what the commands before and after it write, as `<number>.after.out`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub logs: Option<PathBuf>,
    /// An argument list put before every command: `["time", "-p"]` runs a
    /// command line as `time -p /bin/sh -c …`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub prefix: Vec<String>,
    /// A command line run before each state's work or wait, with `/bin/sh`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    /// A command line run once that work or wait has ended.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    /// Working directory for commands and before/after hooks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<PathBuf>,
    /// Base environment variables applied to commands and hooks before state
    /// values.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
}

impl Default for Running {
    fn default() -> Running {
        Running {
            show: true,
            logs: None,
            prefix: Vec::new(),
            before: None,
            after: None,
            dir: None,
            env: BTreeMap::new(),
        }
    }
}

impl Running {
    /// Does the work of a task as a command, between the commands before
    /// and after: a command line with `/bin/sh`, or an argument list with
    /// no shell, each after the prefix. Its outcome is `@ok(output, errors)`
    /// for exit status 0, and `@fail(status, output, errors)` otherwise,
    /// each without its last line break. A program ended by a signal has
    /// the status a shell gives it, and one that cannot start fails with
    /// 127 and why. It reads nothing.
    pub fn shell(&self, task: &Task) -> Val {
        self.shell_with(task, &ShellOptions::default())
    }

    /// Like [`Running::shell`], with per-call cancellation, line-tagged
    /// stderr output, and line-buffered output streaming hooks.
    pub fn shell_with(&self, task: &Task, options: &ShellOptions<'_>) -> Val {
        let number = self.number(task);
        if let Some(hook) = &self.before {
            self.hook(hook, "before", task, None, number, options);
        }
        if options.cancel.is_some_and(Cancel::is_cancelled) {
            return refused(130, "cancelled");
        }
        let outcome = self.command(task, number, options);
        if !options.cancel.is_some_and(Cancel::is_cancelled)
            && let Some(hook) = &self.after
        {
            self.hook(hook, "after", task, Some(&outcome), number, options);
        }
        outcome
    }

    /// Runs the command before a state's wait, if there is one.
    pub fn before(&self, task: &Task) {
        if let Some(hook) = &self.before {
            self.hook(hook, "before", task, None, None, &ShellOptions::default());
        }
    }

    /// Runs the command after a state's wait, if there is one.
    pub fn after(&self, task: &Task, outcome: &Val) {
        if let Some(hook) = &self.after {
            self.hook(
                hook,
                "after",
                task,
                Some(outcome),
                None,
                &ShellOptions::default(),
            );
        }
    }

    /// The number of the files that keep what this run of a state writes:
    /// the first free one in its folder.
    fn number(&self, task: &Task) -> Option<u32> {
        let folder = self.logs.as_ref()?.join(&task.state);
        (1..).find(|number| !folder.join(format!("{number}.out")).exists())
    }

    /// Runs a command before or after a state. It finds the state in
    /// `MACHINE_STATE`, what the state does in `MACHINE_WORK`, and, after,
    /// its outcome in `MACHINE_OUTCOME`, as JSON. What it writes goes where
    /// a command's goes, and one that fails is said, while the run goes on.
    fn hook(
        &self,
        hook: &str,
        when: &str,
        task: &Task,
        outcome: Option<&Val>,
        number: Option<u32>,
        options: &ShellOptions<'_>,
    ) {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", hook]).envs(&self.env);
        if let Some(dir) = &self.dir {
            command.current_dir(dir);
        }
        command
            .env("MACHINE_STATE", &task.state)
            .env("MACHINE_WORK", work_text(&task.doing));
        if let Some(outcome) = outcome {
            command.env("MACHINE_OUTCOME", outcome.to_json().to_string());
        }
        match self.started(command, task, number, &format!(".{when}"), None, options) {
            Val::Outcome { head: Head::Ok, .. } => {}
            Val::Outcome { values, .. } => {
                let status = values.first().map(Val::to_string).unwrap_or_default();
                eprintln!(
                    "machine: the command {when} `{}` ended with {status}",
                    task.state
                );
            }
            _ => {}
        }
    }

    /// Runs the command of a task, after the prefix.
    fn command(&self, task: &Task, number: Option<u32>, options: &ShellOptions<'_>) -> Val {
        let mut arguments: Vec<String> = self.prefix.clone();
        let environment = match &task.doing {
            Doing::Command { line, environment } => {
                arguments.extend(["/bin/sh".to_owned(), "-c".to_owned(), line.clone()]);
                environment
            }
            Doing::Arguments {
                arguments: given,
                environment,
            } => {
                arguments.extend(given.iter().cloned());
                environment
            }
            Doing::Data(_) | Doing::Wait { .. } => return refused(127, "data is no command"),
        };
        let Some((program, rest)) = arguments.split_first() else {
            return refused(127, "an empty argument list");
        };
        let mut command = Command::new(program);
        command.args(rest).envs(&self.env);
        if let Some(dir) = &self.dir {
            command.current_dir(dir);
        }
        command.envs(environment.iter().map(|(name, value)| (name, value)));
        self.started(command, task, number, "", task.limit, options)
    }

    /// Starts a program, and gives its outcome: what it wrote, kept, shown
    /// and logged as the options say, and how it ended.
    fn started(
        &self,
        mut command: Command,
        task: &Task,
        number: Option<u32>,
        kind: &str,
        limit: Option<Duration>,
        options: &ShellOptions<'_>,
    ) -> Val {
        if options.cancel.is_some_and(Cancel::is_cancelled) {
            return refused(130, "cancelled");
        }
        unix::isolate(&mut command);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let logs = match self.logged(task, number, kind) {
            Ok(logs) => logs,
            Err(error) => {
                eprintln!("machine: the logs of `{}`: {error}", task.state);
                None
            }
        };
        match command.spawn() {
            Ok(child) => finished(child, &task.state, self.show, logs, limit, options),
            Err(error) => refused(127, &error.to_string()),
        }
    }

    /// The files that keep what a run of a state writes, when there is a
    /// folder of logs.
    fn logged(
        &self,
        task: &Task,
        number: Option<u32>,
        kind: &str,
    ) -> io::Result<Option<(File, File)>> {
        let (Some(folder), Some(number)) = (&self.logs, number) else {
            return Ok(None);
        };
        let folder = folder.join(&task.state);
        fs::create_dir_all(&folder)?;
        let output = File::create(folder.join(format!("{number}{kind}.out")))?;
        let errors = File::create(folder.join(format!("{number}{kind}.err")))?;
        Ok(Some((output, errors)))
    }
}

/// What a task does, as text, for the commands before and after it.
fn work_text(doing: &Doing) -> String {
    match doing {
        Doing::Command { line, .. } => line.clone(),
        Doing::Arguments { arguments, .. } => serde_json::to_string(arguments).unwrap_or_default(),
        Doing::Data(data) => data.to_string(),
        Doing::Wait { about, .. } => about_text(about),
    }
}

/// The failure of a program that could not start.
fn refused(status: i64, why: &str) -> Val {
    Val::outcome(
        Head::Fail,
        vec![
            Val::Number(status),
            Val::Text(String::new()),
            Val::Text(why.to_owned()),
        ],
    )
}

/// The outcome of a program that started: what it wrote, kept, shown when
/// `show` says so (auto-tagged with `[<state>] ` when `options.tag` is set),
/// delivered line-by-line to `options.on_output`, written in its logs, and how
/// it ended.
fn finished(
    mut child: Child,
    state: &str,
    show: bool,
    logs: Option<(File, File)>,
    limit: Option<Duration>,
    options: &ShellOptions<'_>,
) -> Val {
    let pgid = i32::try_from(child.id()).unwrap_or(0);
    let _guard = options
        .cancel
        .filter(|_| pgid > 0)
        .map(|cancel| cancel.register_pgid(pgid));
    let (output_log, errors_log) = match logs {
        Some((output, errors)) => (Some(output), Some(errors)),
        None => (None, None),
    };
    let stdout = child.stdout.take().expect("the output of the program");
    let stderr = child.stderr.take().expect("the errors of the program");
    let (timed_out, status, output_bytes, errors_bytes) = thread::scope(|scope| {
        let out_handle = scope
            .spawn(move || drain_stream(stdout, Stream::Stdout, state, show, output_log, options));
        let err_handle = scope
            .spawn(move || drain_stream(stderr, Stream::Stderr, state, show, errors_log, options));
        let (timed_out, status) = match limit {
            None => (false, child.wait()),
            Some(duration) => {
                let deadline = Instant::now() + duration;
                let mut timed_out = false;
                let status = loop {
                    match child.try_wait() {
                        Ok(Some(status)) => break Ok(status),
                        Ok(None) => {
                            if options.cancel.is_some_and(Cancel::is_cancelled) {
                                break child.wait();
                            }
                            let now = Instant::now();
                            if now >= deadline {
                                timed_out = true;
                                unix::terminate_child_group(&mut child);
                                break child.wait();
                            }
                            thread::sleep((deadline - now).min(Duration::from_millis(10)));
                        }
                        Err(error) => break Err(error),
                    }
                };
                (timed_out, status)
            }
        };
        let output_bytes = out_handle.join().unwrap_or_default();
        let errors_bytes = err_handle.join().unwrap_or_default();
        (timed_out, status, output_bytes, errors_bytes)
    });
    if timed_out {
        return Val::outcome(Head::Timeout, Vec::new());
    }
    let output = text(output_bytes);
    let errors = text(errors_bytes);
    match status {
        Ok(status) if status.success() => Val::outcome(Head::Ok, vec![output, errors]),
        Ok(status) => Val::outcome(Head::Fail, vec![Val::Number(code(status)), output, errors]),
        Err(error) => Val::outcome(
            Head::Fail,
            vec![Val::Number(127), output, Val::Text(error.to_string())],
        ),
    }
}

/// Reads all bytes from one child pipe, writing them to `log`, optionally
/// forwarding to stderr (raw when untagged, line-prefixed with `[<state>] `
/// when `options.tag` is set), and invoking `options.on_output` per line.
fn drain_stream(
    mut from: impl Read,
    stream: Stream,
    state: &str,
    show: bool,
    mut log: Option<File>,
    options: &ShellOptions<'_>,
) -> Vec<u8> {
    let mut kept = Vec::new();
    let mut pending = Vec::new();
    let line_mode = options.tag || options.on_output.is_some();
    let mut buffer = [0; 8192];
    while let Ok(read) = from.read(&mut buffer) {
        if read == 0 {
            break;
        }
        let chunk = &buffer[..read];
        kept.extend_from_slice(chunk);
        if let Some(log) = &mut log {
            let _ = log.write_all(chunk);
        }
        if !line_mode {
            if show {
                let _ = io::stderr().lock().write_all(chunk);
            }
            continue;
        }
        pending.extend_from_slice(chunk);
        while let Some(nl) = pending.iter().position(|&b| b == b'\n') {
            let mut raw: Vec<u8> = pending.drain(..=nl).collect();
            raw.pop(); // '\n'
            if raw.last() == Some(&b'\r') {
                raw.pop();
            }
            let line = String::from_utf8_lossy(&raw);
            if show {
                let mut err = io::stderr().lock();
                if options.tag {
                    let _ = writeln!(err, "[{state}] {line}");
                } else {
                    let _ = writeln!(err, "{line}");
                }
            }
            if let Some(hook) = options.on_output {
                hook(state, stream, &line);
            }
        }
    }
    if line_mode && !pending.is_empty() {
        if pending.last() == Some(&b'\r') {
            pending.pop();
        }
        let line = String::from_utf8_lossy(&pending);
        if show {
            let mut err = io::stderr().lock();
            if options.tag {
                let _ = writeln!(err, "[{state}] {line}");
            } else {
                let _ = write!(err, "{line}");
            }
        }
        if let Some(hook) = options.on_output {
            hook(state, stream, &line);
        }
    }
    kept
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
    answer_with(command, state, doing, limit, None)
}

/// Like [`answer`], with an optional cancellation handle and Unix process-group
/// cleanup on timeout or cancellation.
pub fn answer_with(
    command: &str,
    state: &str,
    doing: &Doing,
    limit: Option<Duration>,
    cancel: Option<&Cancel>,
) -> Option<Val> {
    let Doing::Wait {
        about,
        answers,
        limit: whole,
    } = doing
    else {
        return Some(Val::fail());
    };
    if cancel.is_some_and(Cancel::is_cancelled) {
        return None;
    }
    let mut asking = Command::new("/bin/sh");
    unix::isolate(&mut asking);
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
    let pgid = i32::try_from(asked.id()).unwrap_or(0);
    let _guard = cancel
        .filter(|_| pgid > 0)
        .map(|cancel| cancel.register_pgid(pgid));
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
    let deadline = limit.map(|limit| Instant::now() + limit);
    let answer = match deadline {
        Some(deadline) => {
            let left = deadline.saturating_duration_since(Instant::now());
            hearing.recv_timeout(left).ok()
        }
        None => hearing.recv().ok(),
    };
    if cancel.is_some_and(Cancel::is_cancelled) {
        unix::terminate_child_group(&mut asked);
        return None;
    }
    let Some(answer) = answer else {
        unix::terminate_child_group(&mut asked);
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
