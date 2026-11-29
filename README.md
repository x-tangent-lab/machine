# machine

Describe state machines, combine them, check them, explore every path they can take, and run them.

## Scope

- Describe machines in files: each machine has a start state and states. A state does one of five things:
  - work, which ends with an outcome;
  - a wait for an outcome that comes from outside, for as long as a limit allows;
  - a call of machines, one after the other, whose end is its outcome;
  - machines side by side, which run at the same time and are joined once they all have ended;
  - the end of its machine, with the outcome that the machine ends with, whatever its name.

  Or it does nothing yet: it is open, and another file fills it with any of these. Its routes say which outcomes it takes.
- Read a file of the machine language into its syntax tree, which a program can build in code too: its imports, types, machines, states, arms and patterns, with the line of each. What cannot be read is said with its line.
- Route each outcome of a state to a state of the same machine, with work to do on the way if the route says so. Route an outcome for every state of a machine at once, where a state does not route it itself. Route `other` for any outcome that a state does not route: an answer, or a label, that is none of those it expects.
- Give values to work and waits: `{{NAME}}` in the text of a state's work, or of what a wait is about, stands for the value of that name. The description gives values to every state, a state gives its own to what it does and to the machines it runs, and each item of a state that runs its machines once for each item gives its own to that run. Values are filled in when the machines are combined. A name that no value gives stays as it is written: the machine can still be checked, explored and drawn, and no run does it.
- Cap how many times one run may enter a state. Once it has, entering it again takes the outcome `exhausted` instead, which the state routes like any other.
- Combine machines into one flat machine:
  - A call copies each machine it names in, where it is made, one after the other in its order, until one ends with another outcome than `ok`. A call of none passes with `ok`.
  - Machines side by side end with `ok` when they all did, and with the first other outcome, in their order, otherwise.
  - Any machine fits a state that routes each outcome it ends with. The state can give some of them new names, so that a machine fits where its names differ.
  - A state with items runs its machines once for each item, in the order of their names: one after the other for a call, side by side for machines in parallel.
  - A state of a called machine, or of a machine side by side, is named by its place, as `verify/lint/run`, with the item it runs for after the machine's name.
- Refuse what cannot be combined, with the names involved:
  - a machine or a state that is not there;
  - a call that calls itself again;
  - an outcome of a called machine, or of one side by side, that its state does not route;
  - a new name for an outcome that the machine does not end with, or that the state does not route;
  - items on a state that runs no machine;
  - a state that does more than one thing.
- Check the flat machine and each machine side by side:
  - every state can reach an end;
  - a capped state routes `exhausted`, and a wait with a limit routes `timeout`;
  - no loop is left once every cap is used up: past its cap, a state is passed by through its `exhausted` route.

  Every run of a machine that passes ends, whatever the outcomes of its work. An open state counts as one that can end with any outcome that it routes, so a machine can be checked, explored and drawn before anything fills it: filled with machines that pass and fit, it passes too. A state that no run reaches is no error, since a machine that fills an open state may end with only some of the outcomes that it routes. Exploring tells those states.
- Explore the flat machine without doing any work: take each outcome that each state routes in turn, within the caps, and tell for each outcome that the machine can end with how many paths lead to it, the shortest and the longest. Tell also the states that no path reaches and the routes that no path takes. Machines side by side are one move, with each outcome that they can be joined with, and are explored on their own.
- Draw the flat machine as a graph in DOT, the language of Graphviz, which its viewers draw: each state with what it does and its cap, each route with its outcome, and a box for the states of each call and for each machine side by side.
- Run the flat machine, once no state is open or misses a value:
  - step by step: from a position, what it waits for, and the next position once one of them has ended with an outcome, which changes nothing;
  - or a whole run from a position, with the work and the waits done by the caller, those of machines side by side at the same time, to the outcome of the machine. A wait may have no answer yet: once nothing else is left to do, the run stops, at a position from which a run goes on later. A flat machine and a position are data that can be kept.
- Run work as shell commands: a command line, whose exit status is its outcome, `ok` for 0 and `fail` for anything else, unless the work gives an exit status an outcome of its own.
- Answer a wait with a shell command, which writes the outcome, or writes nothing when it asked for an answer that comes later.

## What it does not do

- Know what work means, but for a shell command, or what a wait is for. Both are data that the caller gives a meaning to.
- Let work name a value that it hands on to the next state: values are filled in when the machines are combined, before anything runs.
- Route an outcome back to the state that ended with it in a shared route.
- Limit how long work takes. A wait has a limit.
- Let machines side by side tell each other anything, or join them in another way than on all of them.
- Count the visits of a called machine apart from those of the run that calls it: a cap counts every entry of its state in the run, through every call. Machines side by side each count their own, from the start each time their state is entered.

## A description

A description is a chain of TOML files and operations, which the `cli-support` crate reads.

- `start` is the name of the machine to start.
- `values.<NAME>` is a value that every state is given: text, a number or a boolean.
- `[machines.<name>]` is a machine.
- `start` of a machine is its start state, and `[machines.<name>.states.<state>]` is one of its states, with one of these, or none for an open state:
  - `work`: any value, which the caller reads. The command runs a command line, or a table with the `command` and its `codes`, which give exit statuses an outcome each, as `{ 2 = "changes" }`;
  - `wait`: a table with `about`, any value, and `limit`, a length of time such as `"1h"`, both of which can be left out;
  - `call`: a list of machines, each its name, or `{ machine = "<name>", rename = { <outcome> = "<new name>" } }`;
  - `parallel`: a list of machines, in the same way;
  - `end`: the outcome of the machine.
- `on.<outcome>` of a state is the state that the outcome leads to: its name, or `{ to = "<state>", work = … }` for work on the way. That work goes on to the state with `ok`, and its other outcomes go where the machine's shared routes say. `on.other` takes each outcome that has no route of its own.
- `visits` of a state caps how many times one run enters it. A cap on a call counts the entries of the call.
- `values.<NAME>` of a state is a value for what it does, the work of its routes and the machines it runs, over the one that it is given.
- `each.<item>.<NAME>` of a state that calls machines, or runs them side by side, is an item with its values: the state runs its machines once for each.
- `on.<outcome>` of a machine is a shared route, for each of its states that does not route that outcome itself. It reaches no state of a machine that it calls.

## The command

```text
machine check flow.toml
machine explore flow.toml
machine flatten flow.toml
machine graph flow.toml
machine run flow.toml start=other
machine run flow.toml save=run.json
machine resume run.json
```

Each combines the description first, and says what cannot be combined.

- `check` says what is wrong with the flat machine, one thing on each line of the standard error.
- `explore` prints a line of JSON for each outcome that the machine can end with: how many paths lead to it, the shortest and the longest, each as its moves. A move is a state and its outcome, as `build:ok`, and the end state is last. Then come the states that no path reaches, the routes that no path takes, and `"cut-short"` when there were too many paths to see them all.
- `flatten` prints the flat machine as JSON.
- `graph` prints the flat machine as a graph in DOT. A state's full name, and its work or what it waits for, show when the pointer is on it.
- `run` runs the machine, once it passes every check, with each work as a shell command. An open state is refused, a state that misses a value too, and so is a state whose command can end with an outcome that it does not route: `fail`, `ok` unless a code gives 0 another outcome, and those of its codes.
  - It prints a line of JSON when a state starts, when it waits and what for, when it ends and with which outcome, and with the outcome of the machine. What the commands write goes to the standard error.
  - It reads the answers to its waits on its input, one on each line: the state that waits, a space, and the outcome. An answer can come before its state waits. Once the input has ended, a wait ends with `timeout`.
  - `answer` is a command line that is asked first, each time a state waits. It finds the state in `MACHINE_STATE`, what the wait is about in `MACHINE_ABOUT`, as text or JSON, and its limit in `MACHINE_LIMIT`. The first line that it writes is the outcome; when it writes nothing, it has asked elsewhere, and the answer comes on the input. It ends the wait with `fail` when it fails, which each wait must route, and with `timeout` when the limit passes while it runs.
  - `save` is a file where the run keeps itself: it waits for no answer that is not there. It reads its input first, but from a terminal, and once nothing is left to do but waits without an answer, it writes the file and ends with 75. The file holds the flat machine, `answer`, where the run is, and since when each wait waits, and until when.
- `resume` takes such a file alone, and goes on with its run in the same way, with the answers on its input. A wait whose limit has passed ends with `timeout`. It writes the file again, with how the run ended once it has; a run that has ended says so again. A lock, in the file's name with `.lock`, keeps two resumes from going on with the same run at once.

The command ends with 0 when it found nothing wrong, or when the machine it ran ended with `ok`, with 1 otherwise, with 75 when the run saved itself to go on later, and with 125 when it cannot read what it is given.

## Requirements

`/bin/sh`, for work that is a shell command.

## Examples

`cargo test` runs these examples, and the same in code below the first.

### Write, check, fix, and publish

A note is written, then checked, and fixed until the checks pass, three times at most. It is published on the way to its end. Any failure that a state does not route itself gives up. The state that checks is left open in `flow.toml`, and `checks.toml` fills it.

```toml
# flow.toml
start = "change"

[machines.change]
start = "write"
# A shared route: where `fail` leads from every state of `change` that does
# not route it itself.
on.fail = "given-up"

[machines.change.states.write]
work = "printf 'hello\\nTODO: say goodbye\\n' > note.txt"
on.ok = "verify"

[machines.change.states.verify]
# An open state: it does nothing yet, and another file fills it. Its routes
# say which outcomes it takes.
# A cap, and where it leads once it is reached.
visits = 3
on.exhausted = "given-up"
# Work on the way to a state.
on.ok = { to = "done", work = "cp note.txt published.txt" }
on.fail = "fix"

[machines.change.states.fix]
work = "grep -v TODO note.txt > fixed.txt; mv fixed.txt note.txt"
on.ok = "verify"

[machines.change.states.done]
end = "ok"

[machines.change.states.given-up]
end = "fail"
```

```toml
# checks.toml
# Fills `verify` with two machines, one after the other.
[machines.change.states.verify]
call = ["empty", "todo"]
# A new name: `empty` ends with `blank` for an empty note, which `verify`
# takes as `fail`.
rename.empty.blank = "fail"

[machines.empty]
start = "look"
states.look = { work = "test -s note.txt", on = { ok = "written", fail = "nothing" } }
states.written = { end = "ok" }
states.nothing = { end = "blank" }

[machines.todo]
start = "look"
states.look = { work = "! grep -q TODO note.txt", on = { ok = "passed", fail = "failed" } }
states.passed = { end = "ok" }
states.failed = { end = "fail" }
```

Open, it passes the checks already, and exploring it tells every way it can end, before anything fills it. The open state takes each outcome that it routes:

```console
$ machine check flow.toml
$ machine explore flow.toml
{"end":"fail","paths":8,"shortest":["write:fail","given-up"],"longest":["write:ok","verify:fail","fix:ok","verify:fail","fix:ok","verify:fail","fix:fail","given-up"]}
{"end":"ok","paths":3,"shortest":["write:ok","verify:ok","verify/ok:ok","done"],"longest":["write:ok","verify:fail","fix:ok","verify:fail","fix:ok","verify:ok","verify/ok:ok","done"]}
```

It cannot run open:

```console
$ machine run flow.toml
machine: the state `verify` is open: nothing fills it
```

Filled, it passes the checks too. The calls are copied in where they are made, as `verify/todo/look`, and the work on the way to `done` is the state `verify/ok`:

```console
$ machine check flow.toml checks.toml
$ machine explore flow.toml checks.toml
{"end":"fail","paths":30,"shortest":["write:fail","given-up"],"longest":["write:ok","verify/empty/look:ok","verify/todo/look:fail","fix:ok","verify/empty/look:ok","verify/todo/look:fail","fix:ok","verify/empty/look:ok","verify/todo/look:fail","fix:fail","given-up"]}
{"end":"ok","paths":7,"shortest":["write:ok","verify/empty/look:ok","verify/todo/look:ok","verify/ok:ok","done"],"longest":["write:ok","verify/empty/look:ok","verify/todo/look:fail","fix:ok","verify/empty/look:ok","verify/todo/look:fail","fix:ok","verify/empty/look:ok","verify/todo/look:ok","verify/ok:ok","done"]}
```

Its graph, which a viewer of DOT draws, holds each check in a box of the call that copied it in. The call has a cap, so it stays a state of its own, a circle that counts its entries:

```console
$ machine graph flow.toml checks.toml
digraph {
9 [shape=point]
1 [label="ok" shape=doublecircle tooltip="done"]
2 [label="fix" shape=box tooltip="fix\ngrep -v TODO note.txt > fixed.txt; mv fixed.txt note.txt"]
3 [label="fail" shape=doublecircle tooltip="given-up"]
4 [label="verify\nvisits 3" shape=circle tooltip="verify"]
6 [label="verify/ok" shape=box tooltip="verify/ok\ncp note.txt published.txt"]
8 [label="write" shape=box tooltip="write\nprintf 'hello\\nTODO: say goodbye\\n' > note.txt"]
subgraph cluster_10 {
label="verify: empty" style=rounded
5 [label="look" shape=box tooltip="verify/empty/look\ntest -s note.txt"]
}
subgraph cluster_11 {
label="verify: todo" style=rounded
7 [label="look" shape=box tooltip="verify/todo/look\n! grep -q TODO note.txt"]
}
9 -> 8
2 -> 3 [label="fail"]
2 -> 4 [label="ok"]
4 -> 3 [label="exhausted" style=dashed]
4 -> 5 [label="ok"]
5 -> 2 [label="fail"]
5 -> 7 [label="ok"]
6 -> 3 [label="fail"]
6 -> 1 [label="ok"]
7 -> 2 [label="fail"]
7 -> 6 [label="ok"]
8 -> 3 [label="fail"]
8 -> 4 [label="ok"]
}
```

Running it does the work. The second check fails once, the fix removes the line it found, and the checks pass the second time:

```console
$ machine run flow.toml checks.toml
{"start":"write"}
{"state":"write","outcome":"ok"}
{"start":"verify/empty/look"}
{"state":"verify/empty/look","outcome":"ok"}
{"start":"verify/todo/look"}
{"state":"verify/todo/look","outcome":"fail"}
{"start":"fix"}
{"state":"fix","outcome":"ok"}
{"start":"verify/empty/look"}
{"state":"verify/empty/look","outcome":"ok"}
{"start":"verify/todo/look"}
{"state":"verify/todo/look","outcome":"ok"}
{"start":"verify/ok"}
{"state":"verify/ok","outcome":"ok"}
{"ended":"ok"}
$ cat published.txt
hello
```

A new name must be one that the state routes, for an outcome that the machine ends with:

```console
$ machine check flow.toml checks.toml machines.change.states.verify.rename.empty.blank=changes
machine: the state `verify` renames `blank` of `empty` to `changes`, which it does not route
```

A loop with no cap could go round for ever, and is refused, filled or not:

```console
$ machine check flow.toml -machines.change.states.verify.visits -machines.change.states.verify.on.exhausted
machine: a loop through `fix` can go round for ever: it passes no cap that leads out of it
```

<details>
<summary>The same in code</summary>

The work here is data that the caller reads: each state says the outcome it ends with, and the second check fails once.

```rust
use std::sync::Mutex;

use machine::{At, Description, Flat, Ran, Stopped};
use serde_json::{Value, json};

fn main() {
    let mut written = json!({
        "start": "change",
        "machines": {
            "change": {
                "start": "write",
                "on": {"fail": "given-up"},
                "states": {
                    "write": {"work": "write", "on": {"ok": "verify"}},
                    "verify": {
                        "visits": 3,
                        "on": {
                            "exhausted": "given-up",
                            "ok": {"to": "done", "work": "publish"},
                            "fail": "fix",
                        },
                    },
                    "fix": {"work": "fix", "on": {"ok": "verify"}},
                    "done": {"end": "ok"},
                    "given-up": {"end": "fail"},
                },
            },
        },
    });
    let flatten = |written: &Value| -> Flat {
        let description: Description = serde_json::from_value(written.clone()).unwrap();
        description.flatten().unwrap()
    };

    // Open, it passes the checks, and cannot run.
    let open = flatten(&written);
    assert!(open.check().is_empty());
    let ran = open.run(open.start().unwrap(), |_, _| unreachable!(), |_, _| unreachable!());
    assert_eq!(ran, Err(Stopped::Open("verify".to_owned())));

    // Filled with two checks, the first with a new name for its outcome.
    let check = |work: &str, failed: &str| {
        json!({"start": "look", "states": {
            "look": {"work": work, "on": {"ok": "passed", "fail": "failed"}},
            "passed": {"end": "ok"},
            "failed": {"end": failed},
        }})
    };
    written["machines"]["empty"] = check("look for text", "blank");
    written["machines"]["todo"] = check("look for a TODO", "fail");
    let verify = &mut written["machines"]["change"]["states"]["verify"];
    verify["call"] = json!(["empty", "todo"]);
    verify["rename"] = json!({"empty": {"blank": "fail"}});
    let flat = flatten(&written);
    assert!(flat.check().is_empty());

    // Exploring finds both ends.
    let found = flat.explore();
    assert_eq!(found.ends["ok"].paths, 7);
    assert_eq!(found.ends["fail"].paths, 30);

    // Its graph in DOT, with each check in a box.
    assert!(flat.graph().contains("label=\"verify: todo\""));

    // A whole run, with the work done here. It has no wait.
    let done = Mutex::new(Vec::new());
    let ended = flat.run(
        flat.start().unwrap(),
        |state, work| {
            let mut done = done.lock().unwrap();
            done.push(state.to_owned());
            let first_look = work == "look for a TODO" && !done[..done.len() - 1].contains(&state.to_owned());
            if first_look { "fail" } else { "ok" }.to_owned()
        },
        |_, _| unreachable!("nothing waits"),
    );
    assert_eq!(ended.unwrap(), Ran::Ended("ok".into()));
    assert_eq!(done.into_inner().unwrap().len(), 7);

    // Or one step at a time, from positions that change nothing.
    let start = flat.start().unwrap();
    let At::Pending(tasks) = flat.at(&start) else { panic!("work first") };
    assert_eq!(tasks[0].state, "write");
    let failed = flat.next(&start, "write", "fail").unwrap();
    assert_eq!(flat.at(&failed), At::End("fail"));
    // An outcome that the state does not route is refused.
    assert!(flat.next(&start, "write", "maybe").is_err());
}
```

</details>

### Check side by side, then ask

The same check runs twice at the same time, once for each of its items, with a command of its own, and the release waits for an answer once both have passed. The check has an outcome of its own for one exit status, which stops the release. An answer that is none of those the release expects asks again, three times at most. The question names the version, a value that the command line can change.

```toml
# release.toml
start = "release"
# A value, which `{{VERSION}}` stands for. It is a default, which a later
# file or the command line can replace.
values.VERSION = "1.2"

[machines.release]
start = "checks"
on.fail = "stopped"

[machines.release.states.checks]
# Side by side: the machine `check` once for each item, with its values.
parallel = ["check"]
each.build.COMMAND = "sleep 0.2"
each.style.COMMAND = "sleep 0.1"
on.ok = "approve"
on.changes = "stopped"

[machines.release.states.approve]
# An outcome that comes from outside, which `machine run` reads on its
# input, and `timeout` after an hour.
wait = { about = "Release {{VERSION}}?", limit = "1h" }
visits = 3
on.exhausted = "stopped"
on.yes = "done"
on.no = "stopped"
on.timeout = "stopped"
# Any other answer.
on.other = "approve"

[machines.release.states.done]
end = "ok"

[machines.release.states.stopped]
end = "fail"

[machines.check]
start = "run"
# An exit status of 2 has an outcome of its own.
states.run = { work = { command = "{{COMMAND}}", codes = { 2 = "changes" } }, on = { ok = "passed", fail = "failed", changes = "asked" } }
states.passed = { end = "ok" }
states.failed = { end = "fail" }
states.asked = { end = "changes" }
```

Both checks start before either ends, in an order that varies, sorted here. The answer, typed here too, is read once the release waits for it:

```console
$ echo 'approve yes' | machine run release.toml | sed -n 1,2p | sort
{"start":"checks/check/build/run"}
{"start":"checks/check/style/run"}
$ echo 'approve yes' | machine run release.toml | tail -n 3
{"wait":"approve","about":"Release 1.2?"}
{"state":"approve","outcome":"yes"}
{"ended":"ok"}
$ echo 'approve no' | machine run release.toml | tail -n 1
{"ended":"fail"}
$ printf 'approve maybe\napprove yes\n' | machine run release.toml | tail -n 5
{"wait":"approve","about":"Release 1.2?"}
{"state":"approve","outcome":"maybe"}
{"wait":"approve","about":"Release 1.2?"}
{"state":"approve","outcome":"yes"}
{"ended":"ok"}
```

A value on the command line replaces the one of the file. A machine that misses a value still passes its checks, and no run does it:

```console
$ echo 'approve yes' | machine run release.toml values.VERSION=1.3 | grep wait
{"wait":"approve","about":"Release 1.3?"}
$ machine check release.toml -values.VERSION
$ machine run release.toml -values.VERSION
machine: the state `approve` uses `{{VERSION}}`, which no value gives
```

The same release can ask elsewhere, and go on later. The command that answers writes the question down, as a page would show it, and writes no answer: the run saves itself instead of waiting, and the answer, once it comes, resumes it:

```console
$ machine run release.toml save=run.json 'answer=echo "$MACHINE_STATE: $MACHINE_ABOUT" >> asked.txt' | tail -n 1
{"wait":"approve","about":"Release 1.2?"}
$ cat asked.txt
approve: Release 1.2?
$ echo 'approve yes' | machine resume run.json | tail -n 2
{"state":"approve","outcome":"yes"}
{"ended":"ok"}
$ machine resume run.json
{"ended":"ok"}
```

A wait whose limit passes while the run is kept ends with `timeout` when the run resumes:

```console
$ machine run release.toml save=late.json machines.release.states.approve.wait.limit=1s | tail -n 1
{"wait":"approve","about":"Release 1.2?"}
$ sleep 2; machine resume late.json | tail -n 2
{"state":"approve","outcome":"timeout"}
{"ended":"fail"}
```
