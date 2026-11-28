# machine

Describe state machines, combine them, check them, explore every path they can take, and run them.

## Scope

- Describe machines in files: each machine has a start state and states. A state does one of three things: work, which ends with an outcome; a call of another machine, whose end is its outcome; or the end of its machine, with the outcome that the machine ends with, whatever its name.
- Route each outcome of a state to a state of the same machine, with work to do on the way if the route says so. Route an outcome for every state of a machine at once, where a state does not route it itself.
- Cap how many times one run may enter a state. Once it has, entering it again takes the outcome `exhausted` instead, which the state routes like any other.
- Combine machines into one flat machine: a call copies the machine it names in, where it is made, and a group, as `checks/*`, copies each machine under that name, one after the other in the order of their names, until one ends with another outcome than `ok`. A group of none passes with `ok`. A state of a called machine is named by its place, as `verify/lint/run`.
- Refuse what cannot be combined, with the names involved: a machine or a state that is not there, a call that calls itself again, an outcome of a called machine that its call does not route, a state that does not do exactly one thing.
- Check the flat machine: every state can be reached and can reach an end, a capped state routes `exhausted`, and every loop passes a cap that leads out of it. A machine that passes every run of which ends, whatever the outcomes of its work.
- Explore the flat machine without doing any work: take each outcome that each state routes in turn, within the caps, and tell for each outcome that the machine can end with how many paths lead to it, the shortest and the longest, with the states that no path reaches and the routes that no path takes.
- Run the flat machine: from a position, the next one once the work of its state has ended with an outcome, which changes nothing; or a whole run, with the work of each state done by the caller, to the outcome of the machine.
- Run work as shell commands: a command line, whose exit status is its outcome, `ok` for 0 and `fail` for anything else.

## What it does not do

- Know what work means, but for a shell command. Work is data that the caller gives a meaning to.
- Pass values to a called machine, or let work name what it hands on to the next state.
- Route an outcome back to the state that ended with it in a shared route, or give a command other outcomes than `ok` and `fail`.
- Limit how long work takes, or wait for something to happen outside.
- Do two things at once. A run is in one state at a time.
- Count the visits of a called machine apart from those of the run: a cap counts every entry of its state in the run, through every call.

## A description

A description is a chain of TOML files and operations, which the `cli-support` crate reads.

- `start` is the name of the machine to start.
- `[machines.<name>]` is a machine. A name can hold slashes, as `"checks/lint"`, which a group of `checks/*` takes.
- `start` of a machine is its start state, and `[machines.<name>.states.<state>]` is one of its states, with one of:
  - `work`: any value, which the caller reads, and the command runs as a command line;
  - `call`: the name of a machine, or a group;
  - `end`: the outcome of the machine.
- `on.<outcome>` of a state is the state that the outcome leads to: its name, or `{ to = "<state>", work = … }` for work on the way. That work goes on to the state with `ok`, and its other outcomes go where the machine's shared routes say.
- `visits` of a state caps how many times one run enters it. A cap on a call caps the state that the call starts in.
- `on.<outcome>` of a machine is a shared route, for each of its states that does not route that outcome itself. It reaches no state of a machine that it calls.

## The command

```text
machine check flow.toml
machine explore flow.toml
machine flatten flow.toml
machine run flow.toml start=other
```

Each combines the description first, and says what cannot be combined.

- `check` says what is wrong with the flat machine, one thing on each line of the standard error.
- `explore` prints a line of JSON for each outcome that the machine can end with: how many paths lead to it, the shortest and the longest, each as its moves. A move is a state and the outcome of its work, as `build:ok`, and the end state is last. Then come the states that no path reaches, the routes that no path takes, and `"cut-short"` when there were too many paths to see them all.
- `flatten` prints the flat machine as JSON.
- `run` runs the machine, with each work as a shell command, once it passes every check: one that does not route both `ok` and `fail` from a state with work is refused too. It prints a line of JSON when a state starts, with the outcome of its work, and with the outcome of the machine. What the commands write goes to the standard error.

The command ends with 0 when it found nothing wrong, or when the machine it ran ended with `ok`, with 1 otherwise, and with 125 when it cannot read what it is given.

## Requirements

`/bin/sh`, for work that is a shell command.

## Examples

`cargo test` runs this example, and the same in code below it.

### Write, check, fix, and publish

A note is written, then checked by every machine under `checks`, and fixed until the checks pass, three times at most. It is published on the way to its end. Any failure that a state does not route itself gives up.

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
# A group: each machine under `checks`, in the order of their names.
call = "checks/*"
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

[machines."checks/empty"]
start = "look"
states.look = { work = "test -s note.txt", on = { ok = "passed", fail = "failed" } }
states.passed = { end = "ok" }
states.failed = { end = "fail" }

[machines."checks/todo"]
start = "look"
states.look = { work = "! grep -q TODO note.txt", on = { ok = "passed", fail = "failed" } }
states.passed = { end = "ok" }
states.failed = { end = "fail" }
```

It passes the checks, and exploring it tells every way it can end, before anything runs. The calls are copied in where they are made, as `verify/todo/look`, and the work on the way to `done` is the state `verify/ok`:

```console
$ machine check flow.toml
$ machine explore flow.toml
{"end":"fail","paths":30,"shortest":["write:fail","given-up"],"longest":["write:ok","verify/empty/look:ok","verify/todo/look:fail","fix:ok","verify/empty/look:ok","verify/todo/look:fail","fix:ok","verify/empty/look:ok","verify/todo/look:fail","fix:fail","given-up"]}
{"end":"ok","paths":7,"shortest":["write:ok","verify/empty/look:ok","verify/todo/look:ok","verify/ok:ok","done"],"longest":["write:ok","verify/empty/look:ok","verify/todo/look:fail","fix:ok","verify/empty/look:ok","verify/todo/look:fail","fix:ok","verify/empty/look:ok","verify/todo/look:ok","verify/ok:ok","done"]}
```

Running it does the work. The second check fails once, the fix removes the line it found, and the checks pass the second time:

```console
$ machine run flow.toml
{"state":"write"}
{"outcome":"ok"}
{"state":"verify/empty/look"}
{"outcome":"ok"}
{"state":"verify/todo/look"}
{"outcome":"fail"}
{"state":"fix"}
{"outcome":"ok"}
{"state":"verify/empty/look"}
{"outcome":"ok"}
{"state":"verify/todo/look"}
{"outcome":"ok"}
{"state":"verify/ok"}
{"outcome":"ok"}
{"ended":"ok"}
$ cat published.txt
hello
```

A loop with no cap could go round for ever, and is refused:

```console
$ machine check flow.toml -machines.change.states.verify.visits -machines.change.states.verify.on.exhausted
machine: a loop through `fix` passes no state with a cap of visits
```

<details>
<summary>The same in code</summary>

The work here is data that the caller reads: each state says the outcome it ends with, and the second check fails once.

```rust
use machine::{At, Description};
use serde_json::json;

fn main() {
    let check = |work: &str| {
        json!({"start": "look", "states": {
            "look": {"work": work, "on": {"ok": "passed", "fail": "failed"}},
            "passed": {"end": "ok"},
            "failed": {"end": "fail"},
        }})
    };
    let written = json!({
        "start": "change",
        "machines": {
            "change": {
                "start": "write",
                "on": {"fail": "given-up"},
                "states": {
                    "write": {"work": "write", "on": {"ok": "verify"}},
                    "verify": {
                        "call": "checks/*",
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
            "checks/empty": check("look for text"),
            "checks/todo": check("look for a TODO"),
        },
    });
    let description: Description = serde_json::from_value(written).unwrap();
    let flat = description.flatten().unwrap();
    assert!(flat.check().is_empty());

    // Exploring finds both ends.
    let found = flat.explore();
    assert_eq!(found.ends["ok"].paths, 7);
    assert_eq!(found.ends["fail"].paths, 30);

    // A whole run, with the work done here.
    let mut done = Vec::new();
    let mut found_todo = false;
    let ended = flat.run(|state, work| {
        done.push(state.to_owned());
        let fails = work == "look for a TODO" && !found_todo;
        found_todo |= fails;
        if fails { "fail" } else { "ok" }.to_owned()
    });
    assert_eq!(ended.unwrap(), "ok");
    assert_eq!(done.len(), 7);

    // Or one step at a time, from positions that change nothing.
    let start = flat.start().unwrap();
    let At::Work { state, .. } = flat.at(&start) else { panic!("work first") };
    assert_eq!(state, "write");
    let failed = flat.next(&start, "fail").unwrap();
    assert_eq!(flat.at(&failed), At::End("fail"));
    // An outcome that the state does not route is refused.
    assert!(flat.next(&start, "maybe").is_err());
}
```

</details>
