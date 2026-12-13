# machine

Describe state machines in a language of their own, load them into one flat machine, check it, explore every path it can take, draw it, and run it, and write their files in one layout.

## Scope

- Write machines in files of the machine language. A file is a module and a folder a namespace: a file imports machines and types by name, renamed or not, or a module whole. Modules are found from the folder of the entry, then under roots, and the standard library ships with the command.
- A machine is a function: its header names its parameters, values or machines with their types, and every outcome it ends with. Then comes one step, or states. A state is a function too: it sees its machine's parameters and its own, and an arm that leads to it gives it its own. A machine can be written inside another, and `^^` ends both.
- A step is a command line for the shell, an argument list run with no shell, data for the caller, a wait for an answer from outside with an optional limit, a call of a machine, machines side by side (with optional `<` outcome-filtered, disjunctive `|`, and value-passing static DAG dependencies plus explicit `label: expr` names), dynamic parallel fan-out (`term for X in XS`), sequential dynamic iteration (`term each X in XS`), stateful sequential fold (`term each X in XS with ACC = INIT`), pure synchronous value/outcome matching (`match EXPR`), machines one after the other, items that run a machine once for each, or `()`.
- Outcomes are values: a kind, `@ok`, `@fail`, `@exhausted`, `@timeout` or `@blocked`, or a name of a machine's own, with the values it carries. A command ends with its output and errors, or with its exit status, output and errors. Machines side by side and list-returning `for`/`each` loops end with the list of their outcomes, which polymorphic combinators (`all`, `any`, `fail-fast`, `race`) of the standard library join alongside `retry`, `fallback` and `with-cleanup`. A stateful fold (`each ... with`) ends with `@ok(T) | Rest` and composes directly in sequences and DAGs.
- Arms match outcomes, lists, or runtime values (`match EXPR`) against patterns, and the first that matches wins: literals, names that take values, `*` for any one value, `...` for any number, names with a type that read JSON, `as` for a whole outcome or value, lists (`[]`, `[ONLY]`, `[FIRST, ...]`), `!` early-exit arms on parallel and sequential `each` states, and alternatives.
- Types: text, signed 64-bit numbers, lists, records, named outcome types, and the types of machines. A call takes its arguments as Python does: by position, then by name, with defaults.
- Give values to work: a command finds them in its environment, `{{!NAME}}` pastes one into a command line on purpose, and `{{NAME}}` fills text, argument lists, data (emitting native JSON types for standalone `"{{NAME}}"` slots) and what a wait is about.
- Cap how many times one call of a machine may enter a state (`state[CAP]:`), and limit how long a work state or wait may take (`state[CAP] LIMIT:` / `? "…" LIMIT`, as a literal duration or a machine parameter). Exceeding a cap ends with `@exhausted`; exceeding a time limit ends with `@timeout` and terminates the command's process group.
- Load files into one flat machine, every call copied in where it is made, and refuse what is wrong with its file and line:
  - names, imports and modules that are not there, or that say two things;
  - a machine that runs itself;
  - a value or a type that does not fit, or that nothing sees;
  - an outcome that no arm takes, and an arm that can never match;
  - an end that the header does not list, an outcome that the header lists and nothing gives, and `@exhausted` or `@timeout` leaving its machine;
  - arguments that a call does not give, gives twice, or that its machine does not have, and a machine that does not fit its parameter.
- Check the flat machine: every state can reach an end, and no loop is left once the caps that bound it are used up. A cap bounds a loop only when its machine keeps running all along it.
- Explore the flat machine without doing any work: take each way each state's arms can go, within the caps, and tell for each end how many paths lead to it, the shortest and the longest, and what no path reaches or takes.
- Draw the flat machine as a graph in DOT, the language of Graphviz: each state with what it does and its cap, each arm with its pattern, and a box for each call and each machine side by side.
- Run the flat machine, once nothing in it misses a value or a machine:
  - step by step: from a position, what it waits for, filled in, and the next position once one of them has ended with an outcome, which changes nothing;
  - or a whole run from a position, with the work and the waits done by the caller, those of machines side by side at the same time (with optional work-only `concurrency` limit and `Cancel` handle), to the end of the machine. A wait may have no answer yet: once nothing else is left to do, the run stops, at a position from which a run goes on later. A flat machine and a position are versioned JSON (`schema_version = 2`) that can be kept or executed by any conformant runtime.
- Run work as commands, and answer a wait with a shell command, which writes the answer, or writes nothing when it asked for an answer that comes later. What commands write is always kept as their outcome's values, and is shown as it comes (automatically prefixed with `[<state>] ` when multiple work tasks run concurrently, or routed through a line-buffered `on_output` hook), kept in files for each run of each state, both, or neither. Working directory (`dir`), base environment (`env`), a prefix such as `time` or `nice`, and `before`/`after` hooks configure how commands run, and Unix process groups ensure timeouts, cancellation, and `!` early-exit arms terminate entire process trees.
- Write a machine file in one layout, which changes nothing it means:
  - two spaces for each level, and the `->` of all the arms of a machine in one column: 32 columns in, or one space after its longest pattern;
  - one space around `->`, `|`, `=` and `&`, and after `,` and `:`;
  - a header or a call on one line when it fits in 100 columns, and otherwise one parameter or argument a line; a list of machines that does not fit, one machine a line, each `&` at the start of one;
  - a blank line after the imports, around a machine with states, after the shared arms, and before a machine inside a machine; elsewhere where the file has one, but at the start of a level;
  - comments where they stand: one in a header or a call keeps it broken, one parameter or argument a line;
  - commands, texts and numbers as written, and data on the lines it is written on, each indented by how deep in the data it is.
- Build machines in code: the syntax tree of a file is public, a program loads modules it built (`Program::of`), and `format_module` formats syntax trees canonically.
- Portable three-tier Cargo features:
  - `--no-default-features`: pure, platform-independent core (`parse`, `syntax`, `Program::of`, `flatten`, `check_all`, `Flat`, `check`, `check_runnable`, `explore`, `graph`, `start`/`at`/`next`, `format`, `format_module`, `Val`) with zero OS/filesystem/thread/shell dependencies — compiles cleanly on `wasm32-unknown-unknown`.
  - `run`: adds filesystem loading (`Program::load`), multi-threaded execution (`Flat::run`, `Flat::run_with`), and shell command work/wait runners (`Running`, `answer`).
  - `command` (default, implies `run`): adds the `machine` CLI binary.

See [GUIDE.md](GUIDE.md) for a progressive guide and pattern cookbook, [MODEL.md](MODEL.md) for the formal mathematical model and operational semantics, [SPEC.md](SPEC.md) for the complete language specification, [IR.md](IR.md) for the versioned JSON IR (`schema_version = 2`) and stepping rules, and [conformance/](conformance/README.md) for the language-neutral golden conformance suite.

## What it does not do

- Know what data means, or what a wait is for. Both are for the caller.
- Build arbitrary new machines during a run. Every state graph and arm is known and verified when the files load (dynamic `for`/`each` and stateful folds instantiate a statically checked body over a runtime list).
- Let independent concurrent branches communicate mid-flight (downstream DAG branches receive outcomes and typed values from earlier branches once they finish).

## The language

A file holds imports, then types and machines:

| Written | What it is |
| --- | --- |
| `use lib.checks`, `use lib.checks as c`, `use .github: Pr, open-pr as open` | an import: a module whole, renamed, or what it defines |
| `type Pr = (number: Number, url: Text)`, `type Review = @ok \| handed-over \| @fail(...)` | a record, and a named outcome type |
| `build = $ cargo build --quiet`, `quick = all(build & clippy)` | a machine of one step |
| `review(PR: Pr, bots: (Pr) -> Review, METHOD = squash) -> @ok \| @fail(...)` | a header, then states, indented |
| `ask(TITLE)[5]: ? "Create {{TICKET}}?" 7d` | a state with a parameter and a cap: a wait of seven days at most |
| `run[3] TIMEOUT: $ cargo test` | a work state with a visit cap and a time limit (literal `10m` or parameter `TIMEOUT`) |
| `a & b & c < a & e2e: run < (a, b)` | a static DAG in a parallel list (`c` waits for `a`, `e2e` waits for `a` and `b`) |
| `deploy(IMG) < build(@ok(IMG)) & alert < (build(@fail) \| test(@fail))` | outcome-filtered, disjunctive (`\|`), and value-passing DAG edges evaluated in Kleene 3-valued logic |
| `fail-fast(deploy(T) for T in TARGETS)` | dynamic parallel fan-out over a runtime list (`[]` when empty), composable with `std` combinators |
| `fail-fast(deploy(R) each R in REGIONS)` | sequential dynamic iteration over a runtime list, stopping before later elements on early exit |
| `apply(F, CUR) each F in FILES with CUR = BASE` | stateful sequential fold threading a typed accumulator via `@ok(NEXT)` and stopping early on non-`@ok` |
| `route: match PR.env` / `pick: match REGIONS` | synchronous value or bound-outcome matching with exact exhaustiveness, literal deduplication, and list-length coverage |
| `![..., @fail as F, ...] -> ^F` | an early-exit arm on a parallel state: exits as soon as any branch fails and cancels the rest |
| `@fail(3, NOTES, *) -> address(NOTES)` | an arm: what a failure with exit status 3 printed, given to a state |
| `@ok(PR: Pr, *) -> ^@ok(exists, PR)` | an arm that reads JSON into a record, and ends the machine with it |
| `@fail as F -> ^F`, before the first state | a shared arm, which every state tries after its own |
| `bot(PR.number, BOT = claude & codex, @fail(broken, ...) -> @ok)` | a call: by position, by name, with items side by side, and a new name for an outcome |

The kinds sit in one hierarchy: `*` takes anything, `@` any success or failure, `@fail` every failure, `@exhausted`, `@timeout` and `@blocked` included. A name of a machine's own, as `handed-over`, is neither a success nor a failure.

## The command

```text
machine check -c flow.toml
machine explore -c flow.toml
machine flatten -c flow.toml
machine graph -c flow.toml
machine run -c flow.toml --arg.TICKET=LAN-42
machine run -c flow.toml save=run.json
machine resume run.json
machine fmt flow.machine lib/
```

All but `fmt` and `resume` load the files of the machine first, flatten it, and say what is wrong. `clic` reads TOML or JSON config files (`-c` / `--config`, repeatable), POSIX `--flag` options, bare `key=value` overrides (`overrides = "both"`), and `--unset <path>` (plus built-in `--help`, `--version`, `--print-config`, `--print-default-config`, and `--completions <bash|zsh|fish>`):

- `entry`: the file of the machine to start, from the folder of the file that names it;
- `start`: the machine of the entry to start, or the entry's only one (`check` checks every top-level machine and type in the entry file when `start` is omitted);
- `library`: roots of module paths, after the entry's folder, and before those of `MACHINE_PATH`, separated by `:`;
- `arg.<NAME>`: an argument of the start (number, text, list, or table for a record), by name. One that the run does not give leaves the machine checkable, and no run does it;
- `answer`: a command line that answers each wait, in place of the input;
- `save`: a file where a run keeps itself, in place of waiting for an answer;
- `show`: whether what commands write goes to the standard error as it comes, `true` unless it says `false` (lines are prefixed with `[<state>] ` when multiple work tasks run concurrently);
- `logs`: a folder where each run of each state's command writes what it writes, as `logs/verify/todo/look/1.out` and `.err`, numbered from 1;
- `prefix`: an argument list put before every command, as `["time", "-p"]`: a command line runs as `time -p /bin/sh -c '…'`. Nothing is pasted into shell code;
- `before` and `after`: command lines run before each state's work or wait, and once it has ended. They find the state in `MACHINE_STATE`, its work in `MACHINE_WORK`, and, after, its outcome in `MACHINE_OUTCOME`, as JSON. What they write goes where a command's goes, and one that fails is said while the run goes on;
- `dir`: working directory for commands and `before`/`after` hooks;
- `env.<NAME>`: base environment variables applied before state values;
- `concurrency`: maximum number of concurrent work tasks (waits are never queued behind it).

What each verb does:

- `check` validates the machine modularly and says what is wrong, one thing on each line of the standard error (`--json` writes a JSON array of structured diagnostics to standard output instead).
- `explore` prints a line of JSON for each end of the machine: how many paths lead to it, the shortest and the longest, each as its moves. A move is a state and the arm its outcome took, as `look:@ok(LINES, *)`, and the end is last. Then come the states that no path reaches, the arms that no path takes, and `"cut-short"` when there were too many paths to see them all.
- `flatten` prints the flat machine as JSON.
- `graph` prints the flat machine as a graph in DOT.
- `run` runs the machine, once it passes every check, with each work as a command; data is for a program that uses the library.
  - It prints a line of JSON when a state starts, when it waits and what for, when it ends and with which outcome, and with the outcome of the machine. What the commands write goes to the standard error, unless `show` is `false`, and to `logs`.
  - It reads the answers to its waits on its input, one on each line: the state that waits, a space, and the answer. An answer can come before its state waits. Once the input has ended, a wait ends with `@timeout`.
  - `answer` is a command line that is asked first, each time a state waits. It finds the state in `MACHINE_STATE`, what the wait is about in `MACHINE_ABOUT`, as text or JSON, its limit in `MACHINE_LIMIT`, and the answers that its arms name in `MACHINE_ANSWERS`. The first line that it writes is the answer; when it writes nothing, it has asked elsewhere, and the answer comes on the input. It ends the wait with `@fail` when it fails, and with `@timeout` when the limit passes while it runs.
  - `save` is a file where the run keeps itself: it waits for no answer that is not there. It reads its input first, but from a terminal, and once nothing is left to do but waits without an answer, it writes the file and ends with 75. If interrupted by `SIGINT` or `SIGTERM`, it checkpoints the last consistent position to `save` before exiting with `128 + signal`. The file holds the flat machine, `answer` and how commands run, where the run is with its values, and since when each wait waits, and until when.
- `fmt` takes machine files and folders in place of a chain, writes each file in its layout (or checks layout without rewriting when `--check` is passed), and prints the name of each one it changed (or would change). A folder gives the files whose name ends with `.machine` in it and in its folders, in the order of their names, and one that holds none is wrong. Each file is laid out before any is written, and one that cannot be read or laid out is left as it is, with what is wrong said.
- `resume` takes such a file alone, and goes on with its run in the same way, with the answers on its input. A wait whose limit has passed ends with `@timeout`. It writes the file again, with how the run ended once it has; a run that has ended says so again. A lock, in the file's name with `.lock`, keeps two resumes from going on with the same run at once.

The command ends with 0 when nothing is wrong (or `--help`/`--version` ran, or the machine ended with a success, or `fmt` changed nothing), with 1 on machine/config/I/O/runtime errors or when `fmt` changed a file, with 2 on CLI usage errors (unknown flag, missing subcommand, missing `entry`), and with 75 when the run saved itself to go on later.

## Requirements

Pure core (`--no-default-features`): none beyond standard Rust (`wasm32`-ready). Command execution (`run` / `command`): `/bin/sh` for `$` command lines and `answer` / `before` / `after` hooks.

## Examples

`cargo test` runs the code that is folded below an example, and not the files and commands of the examples.

### Write, check, fix, and publish

A note is written, checked, and fixed until the checks pass, three times at most. What a check found goes to the state that fixes. The note is published on the way to the end.

```machine
# flow.machine
use checks: empty, todo

# A note is written, checked, and fixed until the checks pass, three times
# at most. It is published on its way out.
change -> @ok | @fail(...)
  # A shared arm: any failure that a state does not take ends the machine.
  @fail as F                    -> ^F

  write: $ printf 'hello\nTODO: say goodbye\n' > note.txt
    @ok                         -> verify
  # Two checks, one after the other, three times at most.
  verify[3]: empty, todo
    @ok                         -> publish
    @fail(found, LINES)         -> fix(LINES)
    @exhausted                  -> ^@fail(given-up)
  # What the check found, given to the state that fixes.
  fix(LINES): $ grep -v -F "$LINES" note.txt > fixed.txt; mv fixed.txt note.txt
    @ok                         -> verify
  publish: ["cp", "note.txt", "published.txt"]
    @ok                         -> ^@ok
```

```machine
# checks.machine
# A machine of one step: it fails when the note is empty.
empty = ["test", "-s", "note.txt"]

# Fails with the lines it found when the note holds a TODO.
todo -> @ok | @fail(found, Text) | @fail(...)
  look: $ grep TODO note.txt
    @ok(LINES, *)               -> ^@fail(found, LINES)
    @fail(1, ...)               -> ^@ok
    @fail as F                  -> ^F
```

```toml
# flow.toml
entry = "flow.machine"
start = "change"
```

It passes the checks, and exploring it tells every way it can end. The calls are copied in where they are made, as `verify/todo/look`:

```console
$ machine check -c flow.toml
$ machine explore -c flow.toml
{"end":"^@fail(given-up)","paths":1,"shortest":["write:@ok","verify/empty:@ok","verify/todo/look:@ok(LINES, *)","fix:@ok","verify/empty:@ok","verify/todo/look:@ok(LINES, *)","fix:@ok","verify/empty:@ok","verify/todo/look:@ok(LINES, *)","fix:@ok","^@fail(given-up)"],"longest":["write:@ok","verify/empty:@ok","verify/todo/look:@ok(LINES, *)","fix:@ok","verify/empty:@ok","verify/todo/look:@ok(LINES, *)","fix:@ok","verify/empty:@ok","verify/todo/look:@ok(LINES, *)","fix:@ok","^@fail(given-up)"]}
{"end":"^@ok","paths":3,"shortest":["write:@ok","verify/empty:@ok","verify/todo/look:@fail(1, ...)","publish:@ok","^@ok"],"longest":["write:@ok","verify/empty:@ok","verify/todo/look:@ok(LINES, *)","fix:@ok","verify/empty:@ok","verify/todo/look:@ok(LINES, *)","fix:@ok","verify/empty:@ok","verify/todo/look:@fail(1, ...)","publish:@ok","^@ok"]}
{"end":"^F","paths":13,"shortest":["write:@fail as F","^F"],"longest":["write:@ok","verify/empty:@ok","verify/todo/look:@ok(LINES, *)","fix:@ok","verify/empty:@ok","verify/todo/look:@ok(LINES, *)","fix:@ok","verify/empty:@ok","verify/todo/look:@ok(LINES, *)","fix:@fail as F","^F"]}
```

Running it does the work. The check finds the line once, its output comes back as `LINES`, the fix removes the line, and the checks pass the second time:

```console
$ machine run -c flow.toml
{"start":"write"}
{"state":"write","outcome":"@ok(\"\", \"\")"}
{"start":"verify/empty"}
{"state":"verify/empty","outcome":"@ok(\"\", \"\")"}
{"start":"verify/todo/look"}
TODO: say goodbye
{"state":"verify/todo/look","outcome":"@ok(\"TODO: say goodbye\", \"\")"}
{"start":"fix"}
{"state":"fix","outcome":"@ok(\"\", \"\")"}
{"start":"verify/empty"}
{"state":"verify/empty","outcome":"@ok(\"\", \"\")"}
{"start":"verify/todo/look"}
{"state":"verify/todo/look","outcome":"@fail(1, \"\", \"\")"}
{"start":"publish"}
{"state":"publish","outcome":"@ok(\"\", \"\")"}
{"ended":"@ok"}
$ cat published.txt
hello
```

The same run can keep what each command writes in files, show none of it, put a prefix before every command, and tell another command what each state ended with:

```console
$ machine run -c flow.toml --no-show --logs logs 'prefix=["env", "LC_ALL=C"]' 'after=echo "$MACHINE_STATE $MACHINE_OUTCOME" >> outcomes.txt' | tail -n 1
{"ended":"@ok"}
$ cat logs/verify/todo/look/1.out
TODO: say goodbye
$ cat outcomes.txt
write {"kind":"@ok","values":["",""]}
verify/empty {"kind":"@ok","values":["",""]}
verify/todo/look {"kind":"@ok","values":["TODO: say goodbye",""]}
fix {"kind":"@ok","values":["",""]}
verify/empty {"kind":"@ok","values":["",""]}
verify/todo/look {"kind":"@fail","values":[1,"",""]}
publish {"kind":"@ok","values":["",""]}
```

What cannot run is refused when it loads, with its file and line: here a failure that no arm takes. A loop that no cap bounds is refused too, once every failure has an arm:

```machine
# uncovered.machine
use checks: todo

again -> @ok
  look: todo
    @ok                         -> ^@ok
    @fail(found, *)             -> look
```

```machine
# looping.machine
use checks: todo

again -> @ok
  look: todo
    @ok                         -> ^@ok
    @fail                       -> look
```

```console
$ machine check entry=uncovered.machine
machine: uncovered.machine:5: look can end with @fail(...), which no arm takes
$ machine check entry=looping.machine
machine: a loop through `look` can go round for ever: it passes no cap of a machine that keeps running all along it
```

<details>
<summary>The same in code</summary>

The work here is done by the test: each state says the outcome it ends with, and the check finds the line once.

```rust
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

use machine::syntax::Head;
use machine::{At, Doing, Program, Ran, Val};

fn main() {
    let flow = machine::parse(r#"
use checks: empty, todo

change -> @ok | @fail(...)
  @fail as F                    -> ^F

  write: $ printf 'hello\nTODO: say goodbye\n' > note.txt
    @ok                         -> verify
  verify[3]: empty, todo
    @ok                         -> publish
    @fail(found, LINES)         -> fix(LINES)
    @exhausted                  -> ^@fail(given-up)
  fix(LINES): $ grep -v -F "$LINES" note.txt > fixed.txt; mv fixed.txt note.txt
    @ok                         -> verify
  publish: ["cp", "note.txt", "published.txt"]
    @ok                         -> ^@ok
"#).unwrap();
    let checks = machine::parse(r#"
empty = ["test", "-s", "note.txt"]

todo -> @ok | @fail(found, Text) | @fail(...)
  look: $ grep TODO note.txt
    @ok(LINES, *)               -> ^@fail(found, LINES)
    @fail(1, ...)               -> ^@ok
    @fail as F                  -> ^F
"#).unwrap();
    // A program built in code, its modules under the paths their files
    // would have.
    let modules = BTreeMap::from([(PathBuf::from("checks.machine"), checks)]);
    let program = Program::of(flow, &modules).unwrap();
    let flat = program.flatten(Some("change"), &BTreeMap::new()).unwrap();
    assert!(flat.check().is_empty());

    // Exploring finds each end.
    let found = flat.explore();
    assert_eq!(found.ends["^@ok"].paths, 3);

    // Its graph in DOT, with each call in a box.
    assert!(flat.graph().contains("label=\"verify: todo\""));

    // A whole run, with the work done here: the check finds the line once.
    let command = |head: Head, values: Vec<Val>| Val::outcome(head, values);
    let empty = || Val::Text(String::new());
    let done = Mutex::new(Vec::new());
    let ended = flat.run(
        flat.start().unwrap(),
        |task| {
            let mut done = done.lock().unwrap();
            done.push((task.state.clone(), task.doing.clone()));
            let looked = done.iter().filter(|(state, _)| state == "verify/todo/look").count();
            match task.state.as_str() {
                "verify/todo/look" if looked == 1 => {
                    command(Head::Ok, vec![Val::Text("TODO: say goodbye".into()), empty()])
                }
                "verify/todo/look" => command(Head::Fail, vec![Val::Number(1), empty(), empty()]),
                _ => command(Head::Ok, vec![empty(), empty()]),
            }
        },
        |_| unreachable!("nothing waits"),
    );
    assert_eq!(ended.unwrap(), Ran::Ended("^@ok".into(), Val::ok()));
    let done = done.into_inner().unwrap();
    assert_eq!(done.len(), 7);
    // The state that fixes finds what the check found in its environment.
    let Doing::Command { environment, .. } = &done[3].1 else { panic!("a command") };
    assert!(environment.contains(&("LINES".into(), "TODO: say goodbye".into())));

    // Or one step at a time, from positions that change nothing.
    let start = flat.start().unwrap();
    let At::Pending(tasks) = flat.at(&start) else { panic!("work first") };
    assert_eq!(tasks[0].state, "write");
    let failed = command(Head::Fail, vec![Val::Number(1), empty(), empty()]);
    let next = flat.next(&start, "write", &failed).unwrap();
    assert_eq!(flat.at(&next), At::End("^F", &failed));
}
```

</details>

### Check side by side, then ask

The same check runs twice at the same time, once for each of its items, with a command of its own, and the release waits for an answer once both have passed. The check has an outcome of its own for one exit status, which stops the release. An answer that is none of those the release expects asks again, three times at most. The question names the version, an argument that the command line can change.

```machine
# release.machine
use std: all

# A check that runs the command it is given, pasted into its line. Exit
# status 2 says it found changes.
check(COMMAND) -> @ok | @fail(changes) | @fail(...)
  run: $ {{!COMMAND}}
    @ok                         -> ^@ok
    @fail(2, ...)               -> ^@fail(changes)
    @fail as F                  -> ^F

# Both checks side by side, then a person decides.
release(VERSION) -> @ok | @fail(stopped) | @fail(...)
  # One check for each item, side by side; `all` succeeds when both do.
  checks: all(check(COMMAND = build: "sleep 0.2" & style: "sleep 0.1"))
    @ok                         -> approve
    @fail(changes)              -> ^@fail(stopped)
    @fail as F                  -> ^F
  # An answer from outside, an hour at most. Any other answer asks again,
  # three times at most; no answer stops the release.
  approve[3]: ? "Release {{VERSION}}?" 1h
    @ok(yes)                    -> ^@ok
    @ok(no)                     -> ^@fail(stopped)
    @ok                         -> approve
    @fail                       -> ^@fail(stopped)
```

```toml
# release.toml
entry = "release.machine"
start = "release"
arg.VERSION = "1.2"
```

Both checks start before either ends, in an order that varies, sorted here. The answer, typed here too, is read once the release waits for it:

```console
$ echo 'approve yes' | machine run -c release.toml | sed -n 1,2p | sort
{"start":"checks/all/run/check/build/run"}
{"start":"checks/all/run/check/style/run"}
$ echo 'approve yes' | machine run -c release.toml | tail -n 3
{"wait":"approve","about":"Release 1.2?"}
{"state":"approve","outcome":"@ok(yes)"}
{"ended":"@ok"}
$ echo 'approve no' | machine run -c release.toml | tail -n 1
{"ended":"@fail(stopped)"}
$ printf 'approve maybe\napprove yes\n' | machine run -c release.toml | tail -n 5
{"wait":"approve","about":"Release 1.2?"}
{"state":"approve","outcome":"@ok(maybe)"}
{"wait":"approve","about":"Release 1.2?"}
{"state":"approve","outcome":"@ok(yes)"}
{"ended":"@ok"}
```

An argument on the command line replaces the one of the file. A machine that misses an argument still passes its checks, and no run does it. Once the input ends, a wait ends with `@timeout`:

```console
$ echo 'approve yes' | machine run -c release.toml --arg.VERSION=1.3 | grep wait
{"wait":"approve","about":"Release 1.3?"}
$ machine check -c release.toml --unset arg.VERSION
$ machine run -c release.toml --unset arg.VERSION
machine: the state `approve` uses `VERSION`, which the run does not give
$ machine run -c release.toml | tail -n 2
{"state":"approve","outcome":"@timeout"}
{"ended":"@fail(stopped)"}
```

The same release can ask elsewhere, and go on later. The command that answers writes the question down, as a page would show it, with the answers its arms name, and writes no answer: the run saves itself instead of waiting, and the answer, once it comes, resumes it:

```console
$ machine run -c release.toml --save run.json 'answer=echo "$MACHINE_STATE: $MACHINE_ABOUT ($MACHINE_ANSWERS)" >> asked.txt' | tail -n 1
{"wait":"approve","about":"Release 1.2?"}
$ cat asked.txt
approve: Release 1.2? (yes no)
$ echo 'approve yes' | machine resume run.json | tail -n 2
{"state":"approve","outcome":"@ok(yes)"}
{"ended":"@ok"}
$ machine resume run.json
{"ended":"@ok"}
```

### Lay out a file

A file written in another layout: four spaces a level, no spaces around operators, arrows anywhere, a blank line at the start of a level and none after the imports, a comment inside a header that would fit on one line, and an argument list that does not.

```machine
# tidy.machine
use checks: todo
# Publishes a note once it holds no TODO.
publish(NOTE,
        # Who reads it.
        READER="team")->@ok|@fail(stuck)|@fail(...)

    @fail as F -> ^F
    check[3]: todo
        @ok -> send
        @fail(found, LINES) -> fix(LINES)
        @exhausted -> ^@fail(stuck)
    fix(LINES):$ grep -v -F "$LINES" note.txt > fixed.txt; mv fixed.txt note.txt
        @ok -> check
    send: ["mail", "--subject", "{{NOTE}}, with every TODO fixed", "--attach", "{{NOTE}}.md", "{{READER}}"]
        @ok -> ^@ok
```

Given it and the file it imports, which is laid out already, `fmt` writes it in its layout and ends with 1. Once more, on the whole folder, which holds every file of these examples, it changes nothing:

```console
$ machine fmt tidy.machine checks.machine; echo $?
tidy.machine
1
$ cat tidy.machine
# tidy.machine
use checks: todo

# Publishes a note once it holds no TODO.
publish(
  NOTE,
  # Who reads it.
  READER = "team"
) -> @ok | @fail(stuck) | @fail(...)
  @fail as F                    -> ^F

  check[3]: todo
    @ok                         -> send
    @fail(found, LINES)         -> fix(LINES)
    @exhausted                  -> ^@fail(stuck)
  fix(LINES): $ grep -v -F "$LINES" note.txt > fixed.txt; mv fixed.txt note.txt
    @ok                         -> check
  send: [
      "mail",
      "--subject",
      "{{NOTE}}, with every TODO fixed",
      "--attach",
      "{{NOTE}}.md",
      "{{READER}}"
    ]
    @ok                         -> ^@ok
$ machine fmt .; echo $?
0
```

<details>
<summary>The same in code</summary>

```rust
let written = r#"
use checks: todo
publish(NOTE,  # the file
        READER="team")->@ok|@fail(...)
    send: ["mail", "--subject", "{{NOTE}}, with every TODO fixed", "--attach", "{{NOTE}}.md", "{{READER}}"]
        @ok -> ^@ok
"#;
let laid = machine::format(written).unwrap();
// The comment keeps the header broken, and the list breaks.
assert!(laid.starts_with("use checks: todo\n\npublish(\n  NOTE,  # the file\n"));
assert!(laid.contains("  send: [\n      \"mail\",\n"));
assert!(laid.ends_with("    ]\n    @ok                         -> ^@ok\n"));
// What it means does not change, and laying it out again changes nothing.
assert_eq!(machine::parse(&laid), machine::parse(written));
assert_eq!(machine::format(&laid).unwrap(), laid);
// A file that does not parse is refused, with its line.
assert_eq!(machine::format("use checks: todo\nx = (\n").unwrap_err().line, 2);
```

</details>

### Build a DAG, fail fast, and time out

A static dependency graph runs two builds side by side, starts each test suite only after its own build passes, and starts end-to-end tests only after both builds pass. Each step carries a parameterized time limit, and `std: fail-fast` cancels slower branches immediately when any branch fails or times out.

```machine
# pipeline.machine
use std: fail-fast

# A timed work step: its time limit comes from a machine parameter.
step(CMD, LIMIT = 5m) -> @ok | @fail(Text)
  run LIMIT: $ {{!CMD}}
    @ok                         -> ^@ok
    @timeout                    -> ^@fail(timed-out)
    @fail                       -> ^@fail(failed)

# Static DAG in topological order: dependents wait for `@ok` predecessors.
ci(LIMIT = 5m) -> @ok | @fail(Text)
  run: fail-fast(
    api-build: step("echo building api", LIMIT)
    & web-build: step("echo building web", LIMIT)
    & api-tests: step("echo testing api", LIMIT) < api-build
    & web-tests: step("echo testing web", LIMIT) < web-build
    & e2e: step("echo running e2e", LIMIT) < (api-build, web-build)
  )
    @ok                         -> ^@ok
    @fail(WHY)                  -> ^@fail(WHY)
```

```console
$ machine check entry=pipeline.machine
$ machine run entry=pipeline.machine start=ci arg.LIMIT=30s concurrency=2 | tail -n 1
{"ended":"@ok"}
```

<details>
<summary>The same in code</summary>

```rust
use std::collections::BTreeMap;

use machine::syntax::Head;
use machine::{At, Flat, Program, SCHEMA_VERSION, Val};

let src = r#"
use std: fail-fast

step(CMD, LIMIT = 5m) -> @ok | @fail(Text)
  run LIMIT: $ {{!CMD}}
    @ok                         -> ^@ok
    @timeout                    -> ^@fail(timed-out)
    @fail                       -> ^@fail(failed)

ci(LIMIT = 5m) -> @ok | @fail(Text)
  run: fail-fast(
    api-build: step("echo building api", LIMIT)
    & web-build: step("echo building web", LIMIT)
    & api-tests: step("echo testing api", LIMIT) < api-build
    & web-tests: step("echo testing web", LIMIT) < web-build
    & e2e: step("echo running e2e", LIMIT) < (api-build, web-build)
  )
    @ok                         -> ^@ok
    @fail(WHY)                  -> ^@fail(WHY)
"#;
let module = machine::parse(src).unwrap();
let program = Program::of(module, &BTreeMap::new()).unwrap();
assert!(program.check_all(&BTreeMap::new()).is_empty());

// Flatten with an overridden duration limit and round-trip the versioned IR.
let args = BTreeMap::from([("LIMIT".into(), Val::Text("30s".into()))]);
let flat = program.flatten(Some("ci"), &args).unwrap();
let json = serde_json::to_value(&flat).unwrap();
assert_eq!(json["schema_version"], SCHEMA_VERSION);
let flat: Flat = serde_json::from_value(json).unwrap();

// Only the two root builds are ready at start; a timeout in `api-build` blocks
// its dependents and short-circuits `fail-fast` without waiting on `web-build`.
let start = flat.start().unwrap();
let At::Pending(tasks) = flat.at(&start) else { panic!("pending") };
let ready: Vec<&str> = tasks.iter().map(|t| t.state.as_str()).collect();
assert_eq!(
    ready,
    ["run/fail-fast/run/api-build/run", "run/fail-fast/run/web-build/run"]
);
let ended = flat
    .next(
        &start,
        "run/fail-fast/run/api-build/run",
        &Val::outcome(Head::Timeout, Vec::new()),
    )
    .unwrap();
assert_eq!(
    flat.at(&ended),
    At::End(
        "^@fail(WHY)",
        &Val::outcome(Head::Fail, vec![Val::Text("timed-out".into())])
    )
);
```

</details>

### Discover targets, fan out dynamically, retry, and clean up

A workflow discovers a runtime list of typed `Target` records, fans out `deploy-one` across every discovered target with `fail-fast`, retries transient failures with polymorphic `std: retry`, and always runs cleanup with `std: with-cleanup` while preserving the exact outcome.

```machine
# rollout.machine
use std: fail-fast, retry, with-cleanup

type Target = (name: Text, region: Text)

# Discovers deployment targets at runtime as JSON.
discover -> @ok([Target]) | @fail(Text)
  list: $ printf '[{"name":"api","region":"us"},{"name":"web","region":"eu"}]\n'
    @ok(TARGETS: [Target], *)   -> ^@ok(TARGETS)
    *                           -> ^@fail(discover)

# Deploys one target, carrying its name in both success and failure outcomes.
deploy-one(RELEASE, T: Target) -> @ok(Text) | @fail(Text)
  work: $ echo "deploy $RELEASE to {{!T.name}} ({{!T.region}})"
    @ok                         -> ^@ok(T.name)
    @fail                       -> ^@fail(T.name)

cleanup = $ echo "cleanup complete"

# Polymorphic combinators compose directly with dynamic `for X in XS` fan-out.
rollout(RELEASE) -> @ok([@ok(Text)]) | @fail(Text)
  find: discover
    @ok(TARGETS)                -> fan(TARGETS)
    @fail(WHY)                  -> ^@fail(WHY)
  fan(TARGETS: [Target]): with-cleanup(
      retry(fail-fast(deploy-one(RELEASE, T) for T in TARGETS), RETRIES = 1),
      cleanup
    )
    @ok(OKS)                    -> ^@ok(OKS)
    @fail(WHO)                  -> ^@fail(WHO)
```

```console
$ machine check --json entry=rollout.machine
[]
$ machine run entry=rollout.machine start=rollout arg.RELEASE=v1.0.0 | tail -n 1
{"ended":"@ok([@ok(api), @ok(web)])"}
```

<details>
<summary>The same in code</summary>

```rust
use std::collections::BTreeMap;

use machine::syntax::Head;
use machine::{At, Program, Val};

let src = r#"
use std: fail-fast, retry, with-cleanup

type Target = (name: Text, region: Text)

discover -> @ok([Target]) | @fail(Text)
  list: {"op": "discover"}
    @ok(TARGETS: [Target])      -> ^@ok(TARGETS)
    *                           -> ^@fail(discover)

deploy-one(RELEASE, T: Target) -> @ok(Text) | @fail(Text)
  work: {"release": "{{RELEASE}}", "target": "{{T.name}}", "region": "{{T.region}}"}
    @ok                         -> ^@ok(T.name)
    *                           -> ^@fail(T.name)

cleanup = {"op": "cleanup"}

rollout(RELEASE) -> @ok([@ok(Text)]) | @fail(Text)
  find: discover
    @ok(TARGETS)                -> fan(TARGETS)
    @fail(WHY)                  -> ^@fail(WHY)
  fan(TARGETS: [Target]): with-cleanup(
      retry(fail-fast(deploy-one(RELEASE, T) for T in TARGETS), RETRIES = 1),
      cleanup
    )
    @ok(OKS)                    -> ^@ok(OKS)
    @fail(WHO)                  -> ^@fail(WHO)
"#;
let program = Program::of(machine::parse(src).unwrap(), &BTreeMap::new()).unwrap();
assert!(program.check_all(&BTreeMap::new()).is_empty());

let args = BTreeMap::from([("RELEASE".into(), Val::Text("v1.0.0".into()))]);
let flat = program.flatten(Some("rollout"), &args).unwrap();
assert!(flat.check().is_empty());

// Finite exploration covers empty, single, multi-element, and early-exit paths.
let explored = flat.explore();
assert!(explored.refused.is_empty());

// Runtime discovery of 2 targets spawns dynamic `0` and `1` instances, then cleans up.
let start = flat.start().unwrap();
let target = |name: &str, region: &str| Val::Record {
    ty: "Target".into(),
    fields: BTreeMap::from([
        ("name".into(), Val::Text(name.into())),
        ("region".into(), Val::Text(region.into())),
    ]),
};
let discovered = Val::outcome(
    Head::Ok,
    vec![Val::List(vec![target("api", "us"), target("web", "eu")])],
);
let p1 = flat.next(&start, "find/discover/list", &discovered).unwrap();
let At::Pending(tasks) = flat.at(&p1) else { panic!("pending") };
assert_eq!(tasks.len(), 2);
let p2 = flat.next(&p1, &tasks[0].state, &Val::ok()).unwrap();
let p3 = flat.next(&p2, &tasks[1].state, &Val::ok()).unwrap();
let At::Pending(clean) = flat.at(&p3) else { panic!("cleanup") };
assert_eq!(clean.len(), 1);
let done = flat.next(&p3, &clean[0].state, &Val::ok()).unwrap();
assert_eq!(
    flat.at(&done),
    At::End(
        "^@ok(OKS)",
        &Val::outcome(
            Head::Ok,
            vec![Val::List(vec![
                Val::outcome(Head::Ok, vec![Val::Text("api".into())]),
                Val::outcome(Head::Ok, vec![Val::Text("web".into())]),
            ])]
        )
    )
);
```

</details>

### Route, fold migrations, deploy with a value-passing DAG, and roll out sequentially

A release pipeline routes on environment and list length with synchronous `match`, threads a schema version through database migrations with a stateful `each ... with` fold, builds and passes a typed image tag across a DAG with an `OR`-triggered failure alert, and performs a rolling sequential `each` rollout that stops before touching later regions on failure.

```machine
# release.machine
use std: fail-fast

# Applies one migration file, advancing the schema version via `@ok(NEXT)`.
migrate-one(FILE, VER: Number) -> @ok(Number) | @fail(Text)
  apply: $ echo "$(($VER + 1))"
    @ok(NEXT: Number, *)        -> ^@ok(NEXT)
    *                           -> ^@fail(FILE)

# Produces an image digest on success.
build -> @ok(Text) | @fail(Text)
  run: $ echo "sha256:abc123"
    @ok(IMG, *)                 -> ^@ok(IMG)
    *                           -> ^@fail(build)

# Publishes the image produced by `build`, and notifies on any failure.
publish(IMG) = ["echo", "publish", "{{IMG}}"]
alert = ["echo", "alert: release failed"]

# Deploys one region at a time.
deploy-region(IMG, REGION) -> @ok(Text) | @fail(Text)
  run: ["echo", "deploy", "{{IMG}}", "to", "{{REGION}}"]
    @ok                         -> ^@ok(REGION)
    *                           -> ^@fail(REGION)

release(ENV, MIGRATIONS: [Text], REGIONS: [Text]) -> @ok(Number) | @fail(Text)
  # Pure synchronous value matching on environment text.
  check-env: match ENV
    "prod" | "staging"          -> check-regions
    * as OTHER                  -> ^@fail(OTHER)
  # Exact list-length matching: `[]` and `[*, ...]` prove exhaustiveness without `*`.
  check-regions: match REGIONS
    []                          -> ^@fail(no-regions)
    [*, ...]                    -> migrate
  # Stateful sequential fold threading `VER` from `0` across `MIGRATIONS`.
  migrate: migrate-one(F, VER) each F in MIGRATIONS with VER = 0
    @ok(FINAL)                  -> ship(FINAL)
    @fail(WHY)                  -> ^@fail(WHY)
  # Value-passing DAG (`< build(@ok(IMG))`) + disjunctive OR alert (`< (build(@fail) | publish(@fail))`).
  ship(VER: Number): build
      & publish(IMG) < build(@ok(IMG))
      & alert < (build(@fail) | publish(@fail))
    [@ok(IMG), @ok, @blocked]   -> roll(IMG, VER)
    [@fail(WHY), @blocked, *]   -> ^@fail(WHY)
    [@ok(*), @fail, *]          -> ^@fail(publish)
  # Rolling sequential `each`: stops before remaining regions as soon as any region fails.
  roll(IMG, VER: Number): fail-fast(deploy-region(IMG, R) each R in REGIONS)
    @ok                         -> ^@ok(VER)
    @fail(WHO)                  -> ^@fail(WHO)
```

```console
$ machine check --json entry=release.machine
[]
$ machine run entry=release.machine start=release arg.ENV=prod 'arg.MIGRATIONS=["001.sql","002.sql"]' 'arg.REGIONS=["us","eu"]' | tail -n 1
{"ended":"@ok(2)"}
```

<details>
<summary>The same in code</summary>

```rust
use std::collections::BTreeMap;

use machine::syntax::Head;
use machine::{At, Doing, Program, SCHEMA_VERSION, Val};

let src = r#"
use std: fail-fast

migrate-one(FILE, VER: Number) -> @ok(Number) | @fail(Text)
  apply: {"migrate": "{{FILE}}", "ver": "{{VER}}"}
    @ok(NEXT: Number)           -> ^@ok(NEXT)
    *                           -> ^@fail(FILE)

build -> @ok(Text) | @fail(Text)
  run: {"op": "build"}
    @ok(IMG: Text)              -> ^@ok(IMG)
    *                           -> ^@fail(build)

publish(IMG) -> @ok | @fail
  run: {"publish": "{{IMG}}"}
    @ok                         -> ^@ok
    *                           -> ^@fail

alert -> @ok
  run: {"op": "alert"}
    *                           -> ^@ok

deploy-region(IMG, REGION) -> @ok(Text) | @fail(Text)
  run: {"deploy": "{{IMG}}", "region": "{{REGION}}"}
    @ok                         -> ^@ok(REGION)
    *                           -> ^@fail(REGION)

release(ENV, MIGRATIONS: [Text], REGIONS: [Text]) -> @ok(Number) | @fail(Text)
  check-env: match ENV
    "prod" | "staging"          -> check-regions
    * as OTHER                  -> ^@fail(OTHER)
  check-regions: match REGIONS
    []                          -> ^@fail(no-regions)
    [*, ...]                    -> migrate
  migrate: migrate-one(F, VER) each F in MIGRATIONS with VER = 0
    @ok(FINAL)                  -> ship(FINAL)
    @fail(WHY)                  -> ^@fail(WHY)
  ship(VER: Number): build
      & publish(IMG) < build(@ok(IMG))
      & alert < (build(@fail) | publish(@fail))
    [@ok(IMG), @ok, @blocked]   -> roll(IMG, VER)
    [@fail(WHY), @blocked, *]   -> ^@fail(WHY)
    [@ok(*), @fail, *]          -> ^@fail(publish)
  roll(IMG, VER: Number): fail-fast(deploy-region(IMG, R) each R in REGIONS)
    @ok                         -> ^@ok(VER)
    @fail(WHO)                  -> ^@fail(WHO)
"#;
let program = Program::of(machine::parse(src).unwrap(), &BTreeMap::new()).unwrap();
assert!(program.check_all(&BTreeMap::new()).is_empty());

let args = BTreeMap::from([
    ("ENV".into(), Val::Text("prod".into())),
    (
        "MIGRATIONS".into(),
        Val::List(vec![Val::Text("001.sql".into()), Val::Text("002.sql".into())]),
    ),
    (
        "REGIONS".into(),
        Val::List(vec![Val::Text("us".into()), Val::Text("eu".into())]),
    ),
]);
let flat = program.flatten(Some("release"), &args).unwrap();
assert!(flat.check().is_empty());
assert_eq!(serde_json::to_value(&flat).unwrap()["schema_version"], SCHEMA_VERSION);

// Synchronous `match` states run on `start()`, landing directly on migration 0.
let p0 = flat.start().unwrap();
let At::Pending(tasks) = flat.at(&p0) else { panic!("pending") };
assert_eq!(tasks.len(), 1);
assert_eq!(tasks[0].doing, Doing::Data(serde_json::json!({"migrate": "001.sql", "ver": 0})));

// Fold threads VER = 0 -> 1 -> 2, then enters the value-passing DAG.
let p1 = flat.next(&p0, &tasks[0].state, &Val::outcome(Head::Ok, vec![Val::Number(1)])).unwrap();
let At::Pending(tasks) = flat.at(&p1) else { panic!("pending") };
assert_eq!(tasks[0].doing, Doing::Data(serde_json::json!({"migrate": "002.sql", "ver": 1})));
let p2 = flat.next(&p1, &tasks[0].state, &Val::outcome(Head::Ok, vec![Val::Number(2)])).unwrap();

// Build finishes with an image tag -> publish receives IMG, alert becomes @blocked.
let p3 = flat.next(&p2, "ship/build/run", &Val::outcome(Head::Ok, vec![Val::Text("sha256:abc".into())])).unwrap();
let At::Pending(tasks) = flat.at(&p3) else { panic!("pending publish") };
assert_eq!(tasks[0].doing, Doing::Data(serde_json::json!({"publish": "sha256:abc"})));
let p4 = flat.next(&p3, &tasks[0].state, &Val::ok()).unwrap();

// Rolling sequential `each`: only "us" starts first; completing "us" starts "eu".
let At::Pending(tasks) = flat.at(&p4) else { panic!("pending us") };
assert_eq!(tasks.len(), 1);
assert_eq!(tasks[0].doing, Doing::Data(serde_json::json!({"deploy": "sha256:abc", "region": "us"})));
let p5 = flat.next(&p4, &tasks[0].state, &Val::ok()).unwrap();
let At::Pending(tasks) = flat.at(&p5) else { panic!("pending eu") };
assert_eq!(tasks.len(), 1);
assert_eq!(tasks[0].doing, Doing::Data(serde_json::json!({"deploy": "sha256:abc", "region": "eu"})));
let done = flat.next(&p5, &tasks[0].state, &Val::ok()).unwrap();
assert_eq!(flat.at(&done), At::End("^@ok(VER)", &Val::outcome(Head::Ok, vec![Val::Number(2)])));
```

</details>
