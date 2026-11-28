//! Combining, checking, exploring and running machines, with work that is
//! data: no test here runs a command.

use std::collections::BTreeMap;

use std::sync::Mutex;
use std::time::Duration;

use machine::{At, Description, Does, Flat, Machine, Route, State, Wait};
use serde_json::json;

/// A route to a state.
fn to(state: &str) -> Route {
    Route {
        to: state.to_owned(),
        work: None,
    }
}

/// Routes from outcomes to states.
fn on(routes: &[(&str, &str)]) -> BTreeMap<String, Route> {
    routes
        .iter()
        .map(|(outcome, state)| ((*outcome).to_owned(), to(state)))
        .collect()
}

/// A state with work, and its routes.
fn work(name: &str, routes: &[(&str, &str)]) -> State {
    State {
        work: Some(json!(name)),
        on: on(routes),
        ..State::default()
    }
}

/// A final state.
fn end(outcome: &str) -> State {
    State {
        end: Some(outcome.to_owned()),
        ..State::default()
    }
}

/// A machine from its states, which starts in the first.
fn machine(states: Vec<(&str, State)>) -> Machine {
    let start = states[0].0.to_owned();
    let states = states
        .into_iter()
        .map(|(name, state)| (name.to_owned(), state))
        .collect();
    Machine {
        start,
        states,
        on: BTreeMap::new(),
    }
}

/// A description that starts the first of these machines.
fn description(machines: Vec<(&str, Machine)>) -> Description {
    let start = machines[0].0.to_owned();
    let machines = machines
        .into_iter()
        .map(|(name, machine)| (name.to_owned(), machine))
        .collect();
    Description { start, machines }
}

/// A check that ends with `ok` when it passes, `fail` otherwise.
fn check() -> Machine {
    machine(vec![
        (
            "look",
            work("look", &[("ok", "passed"), ("fail", "failed")]),
        ),
        ("passed", end("ok")),
        ("failed", end("fail")),
    ])
}

/// The outcome that a run takes, and the states whose work it did, one step
/// at a time, when the work of each state ends with the outcome that
/// `outcomes` gives it, or `ok`.
fn run(flat: &Flat, outcomes: &BTreeMap<&str, &str>) -> (String, Vec<String>) {
    let mut done = Vec::new();
    let mut position = flat.start().unwrap();
    loop {
        let task = match flat.at(&position) {
            At::End(outcome) => return (outcome.to_owned(), done),
            At::Pending(tasks) => tasks[0],
        };
        done.push(task.state.to_owned());
        let outcome = outcomes.get(task.state).copied().unwrap_or("ok");
        position = flat.next(&position, task.state, outcome).unwrap();
    }
}

/// A call copies the machine in under the name of its place. A group calls
/// each of its machines in the order of their names, until one ends with
/// another outcome than `ok`, and a group of none passes with `ok`. The
/// work of a route is a state of its own. A cap on a call caps the state it
/// starts in, with the call's route for `exhausted`. Shared routes reach no
/// state of a called machine.
#[test]
fn calls_groups_and_the_work_of_routes_combine_into_one_machine() {
    let mut main = machine(vec![
        (
            "verify",
            State {
                call: Some("checks/*".into()),
                on: on(&[("ok", "skip"), ("fail", "fix"), ("exhausted", "stuck")]),
                visits: Some(2),
                ..State::default()
            },
        ),
        ("fix", work("fix", &[("ok", "verify")])),
        (
            "skip",
            State {
                call: Some("none/*".into()),
                on: on(&[("ok", "done")]),
                ..State::default()
            },
        ),
        ("done", end("ok")),
        ("stuck", end("blocked")),
    ]);
    main.on = on(&[("fail", "stuck")]);
    main.states
        .get_mut("skip")
        .unwrap()
        .on
        .get_mut("ok")
        .unwrap()
        .work = Some(json!("publish"));
    let flat = description(vec![
        ("main", main),
        ("checks/b", check()),
        ("checks/a", check()),
    ])
    .flatten()
    .unwrap();
    assert_eq!(flat.start_state(), "verify/a/look");
    let names: Vec<&str> = flat.states().keys().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            "done",
            "fix",
            "skip/ok",
            "stuck",
            "verify/a/look",
            "verify/b/look"
        ]
    );
    let step = &flat.states()["verify/a/look"];
    let on = &step.on;
    assert_eq!(step.visits, Some(2));
    assert_eq!(on["exhausted"], "stuck");
    // The machine's shared `fail` does not reach the check: it routes its
    // own `fail` to its end, which the call routes to `fix`.
    assert_eq!(on["fail"], "fix");
    assert_eq!(on["ok"], "verify/b/look");
    assert!(flat.check().is_empty(), "{:?}", flat.check());

    let (ended, done) = run(&flat, &BTreeMap::from([("verify/b/look", "fail")]));
    assert_eq!(ended, "blocked");
    let expected = [
        "verify/a/look",
        "verify/b/look",
        "fix",
        "verify/a/look",
        "verify/b/look",
        "fix",
    ];
    assert_eq!(done, expected);
    let (ended, done) = run(&flat, &BTreeMap::new());
    assert_eq!(
        (ended.as_str(), done),
        (
            "ok",
            vec![
                "verify/a/look".into(),
                "verify/b/look".into(),
                "skip/ok".into()
            ]
        )
    );
}

/// What cannot be combined is refused, with the names involved.
#[test]
fn what_cannot_be_combined_is_refused_with_its_names() {
    let refused = |machines| description(machines).flatten().unwrap_err();
    let calls = |called: &str| {
        let state = State {
            call: Some(called.into()),
            on: on(&[("ok", "done")]),
            ..State::default()
        };
        machine(vec![("go", state), ("done", end("ok"))])
    };
    assert_eq!(
        refused(vec![("main", calls("loop"))]),
        ["the state `go` calls `loop`, which is not there"]
    );
    let wrong = refused(vec![("main", calls("loop")), ("loop", calls("main"))]);
    assert_eq!(
        wrong,
        ["`main` calls `loop` calls `main`, which calls itself again"]
    );
    // The call routes `ok`, and not `fail`.
    let wrong = refused(vec![("main", calls("check")), ("check", check())]);
    assert!(
        wrong.contains(
            &"the outcome `fail` of `check` has no route from `go`, which calls it".to_owned()
        ),
        "{wrong:?}"
    );
    let two = State {
        work: Some(json!("x")),
        end: Some("ok".into()),
        ..State::default()
    };
    let wrong = refused(vec![("main", machine(vec![("both", two)]))]);
    assert_eq!(
        wrong,
        [
            "the state `both` of `main` must have one of `work`, `wait`, `call`, `parallel` and `end`"
        ]
    );
}

/// A loop that passes no cap, or whose cap leads back into it, is refused:
/// it could go round for ever.
#[test]
fn a_loop_needs_a_cap_that_leads_out_of_it() {
    let looping = |cap: Option<u32>, exhausted: &str| {
        let mut try_again = work(
            "try",
            &[("ok", "done"), ("fail", "wait"), ("exhausted", exhausted)],
        );
        try_again.visits = cap;
        let flat = description(vec![(
            "main",
            machine(vec![
                ("try", try_again),
                ("wait", work("wait", &[("ok", "try")])),
                ("done", end("ok")),
            ]),
        )]);
        flat.flatten().unwrap().check()
    };
    assert_eq!(looping(Some(3), "done"), Vec::<String>::new());
    assert_eq!(
        looping(None, "done"),
        ["a loop through `try` passes no state with a cap of visits"]
    );
    assert_eq!(
        looping(Some(3), "wait"),
        ["the cap of `try` leads back into its loop, through `wait`"]
    );
}

/// A little generator of numbers that a seed decides.
struct Dice(u64);

impl Dice {
    fn below(&mut self, bound: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % bound as u64) as usize
    }
}

/// A machine of a few states, each with work that routes some of three
/// outcomes to any state, or an end, and some of them with a cap.
fn random(dice: &mut Dice) -> Description {
    let count = 2 + dice.below(6);
    let name = |number: usize| format!("s{number}");
    let mut states = Vec::new();
    for number in 0..count {
        let state = if number > 0 && dice.below(4) == 0 {
            end(["ok", "fail"][dice.below(2)])
        } else {
            let mut state = State {
                work: Some(json!(number)),
                ..State::default()
            };
            for outcome in ["ok", "fail", "again"] {
                if outcome == "ok" || dice.below(2) == 0 {
                    state
                        .on
                        .insert(outcome.into(), to(&name(dice.below(count))));
                }
            }
            if dice.below(2) == 0 {
                state.visits = Some(1 + dice.below(3) as u32);
                state
                    .on
                    .insert("exhausted".into(), to(&name(dice.below(count))));
            }
            state
        };
        states.push((name(number), state));
    }
    let states: Vec<(&str, State)> = states
        .iter()
        .map(|(name, state)| (name.as_str(), state.clone()))
        .collect();
    description(vec![("main", machine(states))])
}

/// Whatever the machine, once it passes the checks: every run ends, is
/// never refused, and is no longer than the longest path that exploring
/// finds, whatever the outcome that each work ends with.
#[test]
fn every_run_of_a_checked_machine_ends_within_what_exploring_finds() {
    let mut dice = Dice(0x9e37_79b9_7f4a_7c15);
    let mut checked = 0;
    for _ in 0..20_000 {
        let flat = random(&mut dice).flatten().unwrap();
        if !flat.check().is_empty() {
            continue;
        }
        checked += 1;
        let found = flat.explore();
        assert!(!found.cut_short && found.refused.is_empty(), "{flat:?}");
        let longest = found
            .ends
            .values()
            .map(|ending| ending.longest.len() - 1)
            .max()
            .unwrap();
        for _ in 0..20 {
            let mut moves = 0;
            let mut position = flat.start().unwrap();
            let ended = loop {
                let task = match flat.at(&position) {
                    At::End(outcome) => break outcome,
                    At::Pending(tasks) => tasks[0],
                };
                moves += 1;
                assert!(moves <= longest, "{flat:?}");
                let on = &flat.states()[task.state].on;
                let outcomes: Vec<&String> = on
                    .keys()
                    .filter(|outcome| *outcome != "exhausted")
                    .collect();
                let outcome = outcomes[dice.below(outcomes.len())];
                position = flat.next(&position, task.state, outcome).unwrap();
            };
            assert!(found.ends.contains_key(ended), "{flat:?}");
        }
    }
    // The generator makes enough machines that pass to say something.
    assert!(checked > 400, "{checked}");
}

/// A machine that ends with `outcome`, after work named after it.
fn ending(name: &str, outcome: &str) -> Machine {
    machine(vec![
        ("do", work(name, &[("ok", "done"), ("fail", "done")])),
        ("done", end(outcome)),
    ])
}

/// The branches of a parallel state run at the same time: the run waits on
/// all of them at once, and joins them once they have all ended, with `ok`
/// when they all did, and otherwise with the first other outcome, in their
/// order. Each outcome that a branch can end with needs a route.
#[test]
fn parallel_branches_run_together_and_join_on_the_first_other_outcome() {
    let both = |outcomes: &[(&str, &str)]| {
        let state = State {
            parallel: Some(vec!["build".into(), "lint".into()]),
            on: on(outcomes),
            ..State::default()
        };
        description(vec![
            (
                "main",
                machine(vec![
                    ("both", state),
                    ("done", end("ok")),
                    ("broken", end("fail")),
                    ("asked", end("changes")),
                ]),
            ),
            ("build", ending("build", "fail")),
            ("lint", ending("lint", "changes")),
        ])
    };
    let routes = [("ok", "done"), ("fail", "broken"), ("changes", "asked")];
    let flat = both(&routes).flatten().unwrap();
    assert!(flat.check().is_empty(), "{:?}", flat.check());
    let position = flat.start().unwrap();
    let At::Pending(tasks) = flat.at(&position) else {
        panic!("both work")
    };
    let pending: Vec<&str> = tasks.iter().map(|task| task.state).collect();
    assert_eq!(pending, ["both/build/do", "both/lint/do"]);
    // One branch ending leaves the run in the other.
    let position = flat.next(&position, "both/lint/do", "ok").unwrap();
    assert!(matches!(flat.at(&position), At::Pending(tasks) if tasks.len() == 1));
    let position = flat.next(&position, "both/build/do", "ok").unwrap();
    assert_eq!(flat.at(&position), At::End("fail"));
    // A state that the run is not in cannot end.
    assert!(flat.next(&position, "both/build/do", "ok").is_err());
    // Exploring knows the outcomes that the branches can join with: the
    // first branch always fails, so the run never gets past it.
    let found = flat.explore();
    let ends: Vec<&String> = found.ends.keys().collect();
    assert_eq!(ends, ["fail"]);
    assert_eq!(
        found.untaken,
        [
            ("both".to_owned(), "changes".to_owned()),
            ("both".to_owned(), "ok".to_owned())
        ]
    );

    // A run does the work of both branches at the same time.
    let started = Mutex::new(Vec::new());
    let ended = flat.run(
        |state, _| {
            started.lock().unwrap().push(state.to_owned());
            "ok".to_owned()
        },
        |_, _| unreachable!("nothing waits"),
    );
    assert_eq!(ended.unwrap(), "fail");
    let mut started = started.into_inner().unwrap();
    started.sort();
    assert_eq!(started, ["both/build/do", "both/lint/do"]);

    let wrong = both(&[("ok", "done"), ("fail", "broken")])
        .flatten()
        .unwrap_err();
    assert_eq!(
        wrong,
        ["the state `both` runs a machine that can end with `changes`, and has no route for it"]
    );
}

/// A wait ends with an outcome that comes from outside, through the step
/// or the run's own waiting. One that waits for a while routes `timeout`.
#[test]
fn a_wait_ends_with_what_comes_from_outside() {
    let approve = |limit: Option<Duration>, routes: &[(&str, &str)]| {
        let wait = Wait {
            about: Some(json!("release?")),
            limit,
        };
        let state = State {
            wait: Some(wait),
            on: on(routes),
            ..State::default()
        };
        let states = vec![
            ("approve", state),
            ("done", end("ok")),
            ("stopped", end("fail")),
        ];
        description(vec![("main", machine(states))])
            .flatten()
            .unwrap()
    };
    let hour = Some(Duration::from_secs(3600));
    let flat = approve(
        hour,
        &[
            ("approved", "done"),
            ("denied", "stopped"),
            ("timeout", "stopped"),
        ],
    );
    assert!(flat.check().is_empty(), "{:?}", flat.check());
    let position = flat.start().unwrap();
    let At::Pending(tasks) = flat.at(&position) else {
        panic!("it waits")
    };
    let Does::Wait(wait) = tasks[0].does else {
        panic!("a wait")
    };
    assert_eq!(
        (wait.about.clone(), wait.limit),
        (Some(json!("release?")), hour)
    );
    let approved = flat.next(&position, "approve", "approved").unwrap();
    assert_eq!(flat.at(&approved), At::End("ok"));
    let ended = flat.run(
        |_, _| unreachable!("no work"),
        |state, _| format!("{}d", if state == "approve" { "denie" } else { "" }),
    );
    assert_eq!(ended.unwrap(), "fail");

    let unrouted = approve(hour, &[("approved", "done"), ("denied", "stopped")]);
    assert_eq!(
        unrouted.check(),
        ["the state `approve` waits for a while and has no route for `timeout`"]
    );
    assert!(
        approve(None, &[("approved", "done"), ("denied", "stopped")])
            .check()
            .is_empty()
    );
}

/// The graph draws each state inside the boxes of the calls that copied it
/// in, a call inside a call too, and a parallel state as a box that holds a
/// box for each of its machines, with their own calls inside.
#[test]
fn a_graph_draws_each_state_in_the_boxes_of_its_calls() {
    let call = |called: &str, ok: &str| State {
        call: Some(called.to_owned()),
        on: on(&[("ok", ok)]),
        ..State::default()
    };
    let side = State {
        parallel: Some(vec!["side/*".into()]),
        on: on(&[("ok", "end")]),
        ..State::default()
    };
    let flat = description(vec![
        (
            "main",
            machine(vec![
                ("a", call("outer", "b")),
                ("b", side),
                ("end", end("ok")),
            ]),
        ),
        (
            "outer",
            machine(vec![
                ("x", call("inner", "y")),
                ("y", work("y", &[("ok", "done")])),
                ("done", end("ok")),
            ]),
        ),
        (
            "inner",
            machine(vec![
                ("z", work("z", &[("ok", "done")])),
                ("done", end("ok")),
            ]),
        ),
        (
            "side/one",
            machine(vec![("w", call("inner", "done")), ("done", end("ok"))]),
        ),
        (
            "side/two",
            machine(vec![
                ("v", work("v", &[("ok", "done")])),
                ("done", end("ok")),
            ]),
        ),
    ])
    .flatten()
    .unwrap();
    // The labels of the boxes around each state, read from the nesting of
    // the text, below the graph itself; a state's tooltip starts with its
    // full name.
    let mut boxes: Vec<String> = Vec::new();
    let mut around = BTreeMap::new();
    for line in flat.graph().lines() {
        if line == "digraph {" || line.starts_with("subgraph cluster_") {
            boxes.push(String::new());
        } else if line == "}" {
            boxes.pop();
        } else if let Some(label) = line.strip_prefix("label=\"") {
            *boxes.last_mut().unwrap() = label.split('"').next().unwrap().to_owned();
        } else if let Some((_, tooltip)) = line.split_once("tooltip=\"") {
            let name = tooltip.split(['\\', '"']).next().unwrap();
            assert!(
                around
                    .insert(name.to_owned(), boxes[1..].to_vec())
                    .is_none()
            );
        }
    }
    let expected: BTreeMap<String, Vec<String>> = [
        ("a/outer/x/inner/z", &["a: outer", "x: inner"][..]),
        ("a/outer/y", &["a: outer"]),
        ("b", &[""]),
        ("b/one/w/inner/z", &["", "side/one", "w: inner"]),
        ("b/one/done", &["", "side/one"]),
        ("b/two/v", &["", "side/two"]),
        ("b/two/done", &["", "side/two"]),
        ("end", &[]),
    ]
    .into_iter()
    .map(|(name, boxes)| {
        (
            name.to_owned(),
            boxes.iter().map(|b| b.to_string()).collect(),
        )
    })
    .collect();
    assert_eq!(around, expected);
    assert!(boxes.is_empty(), "every box and the graph are closed");
}
