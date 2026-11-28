//! Combining, checking, exploring and running machines, with work that is
//! data: no test here runs a command.

use std::collections::BTreeMap;

use std::sync::Mutex;
use std::time::Duration;

use machine::{
    At, Description, Does, Flat, Machine, Position, Ran, Route, State, Stopped, Values, Wait,
};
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
    Description {
        start,
        machines,
        values: Values::default(),
    }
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

/// A call copies each of its machines in under the name of its place, one
/// after the other in its order, until one ends with another outcome than
/// `ok`, and a call of none passes with `ok`. The work of a route is a state
/// of its own. A call with a cap stays a state, which counts the entries of
/// the call. Shared routes reach no state of a called machine.
#[test]
fn calls_and_the_work_of_routes_combine_into_one_machine() {
    let mut main = machine(vec![
        (
            "verify",
            State {
                call: Some(vec!["b".into(), "a".into()]),
                on: on(&[("ok", "skip"), ("fail", "fix"), ("exhausted", "stuck")]),
                visits: Some(2),
                ..State::default()
            },
        ),
        ("fix", work("fix", &[("ok", "verify")])),
        (
            "skip",
            State {
                call: Some(Vec::new()),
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
    let flat = description(vec![("main", main), ("a", check()), ("b", check())])
        .flatten()
        .unwrap();
    assert_eq!(flat.start_state(), "verify");
    let names: Vec<&str> = flat.states().keys().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            "done",
            "fix",
            "skip/ok",
            "stuck",
            "verify",
            "verify/a/look",
            "verify/b/look"
        ]
    );
    let call = &flat.states()["verify"];
    assert_eq!((&call.does, call.visits), (&Does::Call {}, Some(2)));
    let routes = [("exhausted", "stuck"), ("ok", "verify/b/look")];
    let routes = routes.map(|(outcome, to)| (outcome.to_owned(), to.to_owned()));
    assert_eq!(call.on, BTreeMap::from(routes));
    let on = &flat.states()["verify/b/look"].on;
    // The machine's shared `fail` does not reach the check: it routes its
    // own `fail` to its end, which the call routes to `fix`.
    assert_eq!(on["fail"], "fix");
    assert_eq!(on["ok"], "verify/a/look");
    assert!(flat.check().is_empty(), "{:?}", flat.check());

    let (ended, done) = run(&flat, &BTreeMap::from([("verify/a/look", "fail")]));
    assert_eq!(ended, "blocked");
    let expected = [
        "verify/b/look",
        "verify/a/look",
        "fix",
        "verify/b/look",
        "verify/a/look",
        "fix",
    ];
    assert_eq!(done, expected);
    let (ended, done) = run(&flat, &BTreeMap::new());
    assert_eq!(
        (ended.as_str(), done),
        (
            "ok",
            vec![
                "verify/b/look".into(),
                "verify/a/look".into(),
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
            call: Some(vec![called.into()]),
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
            "the state `both` of `main` has more than one of `work`, `wait`, `call`, `parallel` and `end`"
        ]
    );
    // A new name for an outcome that the machine does not end with, for
    // one that the state does not route, and for a machine it does not run.
    let renames = |renames: &[(&str, &str, &str)]| {
        let mut main = calls("check");
        let go = main.states.get_mut("go").unwrap();
        go.on = on(&[("ok", "done"), ("fail", "done")]);
        for (machine, outcome, renamed) in renames {
            let machine = go.rename.entry((*machine).into()).or_default();
            machine.insert((*outcome).into(), (*renamed).into());
        }
        refused(vec![("main", main), ("check", check())])
    };
    assert_eq!(
        renames(&[("check", "passed", "ok")]),
        ["the state `go` renames `passed`, which `check` does not end with"]
    );
    assert_eq!(
        renames(&[("check", "fail", "changes")]),
        ["the state `go` renames `fail` of `check` to `changes`, which it does not route"]
    );
    assert_eq!(
        renames(&[("lint", "fail", "ok")]),
        ["the state `go` renames outcomes of `lint`, which it does not run"]
    );
}

/// A loop is refused when it is left once every cap is used up: once a cap
/// is, its state is passed by through its `exhausted` route, and the loop
/// could go round for ever. A cap that leads back into its loop is fine
/// when another cap on the loop leads out of it.
#[test]
fn a_loop_needs_a_cap_that_leads_out_of_it() {
    let looping = |tried: (Option<u32>, &str), waited: (Option<u32>, &str)| {
        let mut try_again = work(
            "try",
            &[("ok", "done"), ("fail", "wait"), ("exhausted", tried.1)],
        );
        try_again.visits = tried.0;
        let mut wait = work("wait", &[("ok", "try"), ("exhausted", waited.1)]);
        wait.visits = waited.0;
        let flat = description(vec![(
            "main",
            machine(vec![
                ("try", try_again),
                ("wait", wait),
                ("done", end("ok")),
            ]),
        )]);
        flat.flatten().unwrap().check()
    };
    let none = Vec::<String>::new();
    assert_eq!(looping((Some(3), "done"), (None, "done")), none);
    assert_eq!(
        looping((None, "done"), (None, "done")),
        ["a loop through `try` can go round for ever: it passes no cap that leads out of it"]
    );
    assert_eq!(
        looping((Some(3), "wait"), (None, "done")),
        ["a loop through `wait` can go round for ever: it passes no cap that leads out of it"]
    );
    assert_eq!(looping((Some(3), "wait"), (Some(2), "done")), none);
    assert_eq!(
        looping((Some(3), "wait"), (Some(2), "try")),
        [
            "the cap of `try` leads round to capped states only, through their `exhausted` routes",
            "the cap of `wait` leads round to capped states only, through their `exhausted` routes"
        ]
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
/// outcomes to any state, or an end with one of `ends`, and some of them
/// with a cap. Some of the states that would work are open, when `open`
/// says so.
fn random_machine(dice: &mut Dice, ends: &[&str], open: bool) -> Machine {
    let count = 2 + dice.below(6);
    let name = |number: usize| format!("s{number}");
    let mut states = Vec::new();
    for number in 0..count {
        let state = if number > 0 && dice.below(4) == 0 {
            end(ends[dice.below(ends.len())])
        } else {
            let works = !open || dice.below(3) != 0;
            let mut state = State {
                work: works.then(|| json!(number)),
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
    machine(states)
}

/// A description of one machine that `random_machine` makes, without open
/// states.
fn random(dice: &mut Dice) -> Description {
    description(vec![("main", random_machine(dice, &["ok", "fail"], false))])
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
        flat.start().unwrap(),
        |state, _| {
            started.lock().unwrap().push(state.to_owned());
            "ok".to_owned()
        },
        |_, _| unreachable!("nothing waits"),
    );
    assert_eq!(ended.unwrap(), Ran::Ended("fail".into()));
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
        flat.start().unwrap(),
        |_, _| unreachable!("no work"),
        |state, _| {
            Some(format!(
                "{}d",
                if state == "approve" { "denie" } else { "" }
            ))
        },
    );
    assert_eq!(ended.unwrap(), Ran::Ended("fail".into()));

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
        call: Some(vec![called.to_owned()]),
        on: on(&[("ok", ok)]),
        ..State::default()
    };
    let side = State {
        parallel: Some(vec!["side/one".into(), "side/two".into()]),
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

/// An open state does nothing yet: it passes the checks, and exploring takes
/// each outcome that it routes. No run does it, in a branch neither.
#[test]
fn an_open_state_is_checked_and_explored_and_not_run() {
    let open = State {
        on: on(&[("ok", "done"), ("fail", "stopped")]),
        ..State::default()
    };
    let main = machine(vec![
        ("fill", open),
        ("done", end("ok")),
        ("stopped", end("fail")),
    ]);
    let flat = description(vec![("main", main.clone())]).flatten().unwrap();
    assert_eq!(flat.states()["fill"].does, Does::Open {});
    assert!(flat.check().is_empty(), "{:?}", flat.check());
    let ends: Vec<String> = flat.explore().ends.into_keys().collect();
    assert_eq!(ends, ["fail", "ok"]);
    let ran = flat.run(
        flat.start().unwrap(),
        |_, _| unreachable!(),
        |_, _| unreachable!(),
    );
    assert_eq!(ran, Err(Stopped::Open("fill".into())));

    let side = State {
        parallel: Some(vec!["main".into()]),
        on: on(&[("ok", "done"), ("fail", "done")]),
        ..State::default()
    };
    let outer = machine(vec![("side", side), ("done", end("ok"))]);
    let flat = description(vec![("outer", outer), ("main", main)])
        .flatten()
        .unwrap();
    assert!(flat.check().is_empty(), "{:?}", flat.check());
    let ran = flat.run(
        flat.start().unwrap(),
        |_, _| unreachable!(),
        |_, _| unreachable!(),
    );
    assert_eq!(ran, Err(Stopped::Open("side/main/fill".into())));
}

/// New names let a machine fit where its outcomes differ. In a call, a
/// renamed outcome takes the route of its new name, and a new `ok` goes on
/// to the next machine; side by side, the join takes the new names.
#[test]
fn renamed_outcomes_take_the_routes_of_their_new_names() {
    let look = machine(vec![
        ("look", work("look", &[("ok", "clean"), ("fail", "found")])),
        ("clean", end("clean")),
        ("found", end("found")),
    ]);
    for parallel in [false, true] {
        let mut verify = State {
            on: on(&[("ok", "done"), ("fail", "stopped")]),
            ..State::default()
        };
        let machines = Some(vec!["look".to_owned(), "after".to_owned()]);
        if parallel {
            verify.parallel = machines;
        } else {
            verify.call = machines;
        }
        let renamed = [("clean", "ok"), ("found", "fail")];
        let renamed = renamed.map(|(outcome, to)| (outcome.to_owned(), to.to_owned()));
        verify.rename.insert("look".into(), BTreeMap::from(renamed));
        let main = machine(vec![
            ("verify", verify),
            ("done", end("ok")),
            ("stopped", end("fail")),
        ]);
        let flat = description(vec![
            ("main", main),
            ("look", look.clone()),
            ("after", check()),
        ])
        .flatten()
        .unwrap();
        assert!(flat.check().is_empty(), "{parallel}: {:?}", flat.check());
        let (ended, done) = run(&flat, &BTreeMap::new());
        assert_eq!(ended, "ok", "{parallel}");
        assert_eq!(
            done,
            ["verify/look/look", "verify/after/look"],
            "{parallel}"
        );
        let found = BTreeMap::from([("verify/look/look", "fail")]);
        let (ended, done) = run(&flat, &found);
        assert_eq!(ended, "fail", "{parallel}");
        // In a call, the next machine does not start.
        assert_eq!(done.len(), if parallel { 2 } else { 1 }, "{parallel}");
    }
}

/// `other` takes each outcome that a state does not route itself: in a run,
/// for an outcome of a called machine, and for a cap. Exploring takes it as
/// one outcome.
#[test]
fn other_takes_each_outcome_that_has_no_route_of_its_own() {
    let label = work("label", &[("yes", "done"), ("other", "asked")]);
    let main = machine(vec![
        ("label", label),
        ("done", end("ok")),
        ("asked", end("asked")),
    ]);
    let flat = description(vec![("main", main)]).flatten().unwrap();
    assert!(flat.check().is_empty(), "{:?}", flat.check());
    let start = flat.start().unwrap();
    for (outcome, ended) in [("yes", "ok"), ("maybe", "asked"), ("ok", "asked")] {
        let next = flat.next(&start, "label", outcome).unwrap();
        assert_eq!(flat.at(&next), At::End(ended), "{outcome}");
    }
    let ends: Vec<String> = flat.explore().ends.into_keys().collect();
    assert_eq!(ends, ["asked", "ok"]);

    let go = State {
        call: Some(vec!["check".into()]),
        on: on(&[("ok", "done"), ("other", "asked")]),
        visits: Some(1),
        ..State::default()
    };
    let main = machine(vec![
        ("go", go),
        ("done", end("ok")),
        ("asked", end("asked")),
    ]);
    let flat = description(vec![("main", main), ("check", check())])
        .flatten()
        .unwrap();
    assert!(flat.check().is_empty(), "{:?}", flat.check());
    let (ended, _) = run(&flat, &BTreeMap::from([("go/check/look", "fail")]));
    assert_eq!(ended, "asked");
}

/// A machine that passes its checks with open states passes them too once
/// each is filled with a machine that passes its own, and that ends only
/// with outcomes that the state routes, called or side by side: a machine
/// can be checked before anything fills it.
#[test]
fn filling_open_states_with_machines_that_fit_keeps_the_checks_passing() {
    let mut dice = Dice(0x2545_f491_4f6c_dd1d);
    let mut filled = 0;
    for _ in 0..20_000 {
        let mut main = random_machine(&mut dice, &["ok", "fail"], true);
        let open = description(vec![("main", main.clone())]).flatten().unwrap();
        if !open.check().is_empty() {
            continue;
        }
        let mut fills = Vec::new();
        let mut fit = true;
        for (name, state) in &mut main.states {
            if state.work.is_some() || state.end.is_some() {
                continue;
            }
            let routed = state.on.keys().map(String::as_str);
            let routed: Vec<&str> = routed.filter(|outcome| *outcome != "exhausted").collect();
            let named = format!("fill-{name}");
            // A few tries at a machine that passes its own checks.
            let passes = |fill: &Machine| {
                let alone = description(vec![(named.as_str(), fill.clone())]);
                alone.flatten().unwrap().check().is_empty()
            };
            let tries = (0..20).map(|_| random_machine(&mut dice, &routed, false));
            let Some(fill) = tries.into_iter().find(passes) else {
                fit = false;
                break;
            };
            let machines = Some(vec![named.clone()]);
            if dice.below(2) == 0 {
                state.call = machines;
            } else {
                state.parallel = machines;
            }
            fills.push((named, fill));
        }
        if !fit || fills.is_empty() {
            continue;
        }
        filled += 1;
        let mut machines = vec![("main", main)];
        machines.extend(
            fills
                .iter()
                .map(|(name, fill)| (name.as_str(), fill.clone())),
        );
        let all = description(machines).flatten().unwrap();
        assert!(all.check().is_empty(), "{:?}\n{all:?}", all.check());
    }
    // The generator fills enough machines to say something.
    assert!(filled > 1_000, "{filled}");
}

/// `{{NAME}}` in any text of work, of the work of a route, or of what a
/// wait is about, stands for its value: the description's, under a state's
/// own, under an item's. Anything else between braces stays as it is, and
/// so does a name that no value gives: the machine passes its checks, and
/// no run does it.
#[test]
fn values_fill_the_text_of_work_and_waits() {
    let written = |values: serde_json::Value| {
        let description: Description = serde_json::from_value(json!({
            "start": "main",
            "values": values,
            "machines": {
                "main": {"start": "go", "states": {
                    "go": {
                        "call": ["inner"],
                        "values": {"WHO": "the state"},
                        "on": {"ok": {"to": "ask", "work": "publish {{PR}}"}},
                    },
                    "ask": {
                        "wait": {"about": {"text": "Merge #{{PR}}?", "for": ["{{WHO}}"]}},
                        "on": {"yes": "done"},
                    },
                    "done": {"end": "ok"},
                }},
                "inner": {"start": "run", "states": {
                    "run": {
                        "work": {"command": "gh pr ready {{PR}} {{WHO}}", "codes": {"2": "{{.Id}} {{ PR }} {PR} {{PR} {{"}},
                        "on": {"ok": "done", "fail": "done"},
                    },
                    "done": {"end": "ok"},
                }},
            },
        }))
        .unwrap();
        description.flatten()
    };
    let flat = written(json!({"PR": 108, "WHO": "the description"})).unwrap();
    let states = flat.states();
    let work = json!({"command": "gh pr ready 108 the state", "codes": {"2": "{{.Id}} {{ PR }} {PR} {{PR} {{"}});
    assert_eq!(states["go/inner/run"].does, Does::Work(work));
    assert_eq!(states["go/ok"].does, Does::Work(json!("publish 108")));
    let Does::Wait(wait) = &states["ask"].does else {
        panic!("a wait")
    };
    // The state's own value is for what it runs, and the wait is given
    // the description's.
    let about = json!({"text": "Merge #108?", "for": ["the description"]});
    assert_eq!(wait.about, Some(about));
    let flat = written(json!({"WHO": true})).unwrap();
    let missing = |state: &str| {
        flat.states()[state]
            .missing
            .iter()
            .cloned()
            .collect::<Vec<_>>()
    };
    for state in ["ask", "go/ok", "go/inner/run"] {
        assert_eq!(missing(state), ["PR"], "{state}");
    }
    assert!(missing("done").is_empty());
    let Does::Work(work) = &flat.states()["go/inner/run"].does else {
        panic!("work")
    };
    assert_eq!(work["command"], "gh pr ready {{PR}} the state");
    assert!(flat.check().is_empty(), "{:?}", flat.check());
    let ran = flat.run(
        flat.start().unwrap(),
        |_, _| unreachable!(),
        |_, _| unreachable!(),
    );
    let missing = Stopped::Missing {
        state: "ask".into(),
        value: "PR".into(),
    };
    assert_eq!(ran, Err(missing));
}

/// A state with items runs its machines once for each, in the order of
/// their names, with the item's values: one after the other in a call,
/// side by side in parallel, each in a box of its own in the graph. Items
/// of none run nothing, and items on a state that runs no machine are
/// refused.
#[test]
fn items_run_the_machines_of_a_state_once_for_each() {
    let flatten = |go: serde_json::Value| {
        let description: Description = serde_json::from_value(json!({
            "start": "main",
            "machines": {
                "main": {"start": "go", "states": {
                    "go": go,
                    "done": {"end": "ok"},
                    "stopped": {"end": "fail"},
                }},
                "bot": {"start": "look", "states": {
                    "look": {"work": "review as {{BOT}}", "on": {"ok": "done", "fail": "failed"}},
                    "done": {"end": "ok"},
                    "failed": {"end": "fail"},
                }},
            },
        }))
        .unwrap();
        description.flatten()
    };
    let each = json!({"two": {"BOT": "codex"}, "one": {"BOT": "claude"}});
    let on = json!({"ok": "done", "fail": "stopped"});
    let call = flatten(json!({"call": ["bot"], "each": each, "on": on})).unwrap();
    let (ended, done) = run(&call, &BTreeMap::new());
    assert_eq!(ended, "ok");
    assert_eq!(done, ["go/bot/one/look", "go/bot/two/look"]);
    let work = &call.states()["go/bot/two/look"].does;
    assert_eq!(work, &Does::Work(json!("review as codex")));
    assert!(call.graph().contains("label=\"go: bot (one)\""));

    let parallel = flatten(json!({"parallel": ["bot"], "each": each, "on": on})).unwrap();
    let Does::Parallel(branches) = &parallel.states()["go"].does else {
        panic!("side by side")
    };
    assert_eq!(branches.len(), 2);
    let position = parallel.start().unwrap();
    let At::Pending(tasks) = parallel.at(&position) else {
        panic!("both look")
    };
    let states: Vec<&str> = tasks.iter().map(|task| task.state).collect();
    assert_eq!(states, ["go/bot/one/look", "go/bot/two/look"]);
    assert!(parallel.graph().contains("label=\"bot (two)\""));

    let none = flatten(json!({"call": ["bot"], "each": {}, "on": on})).unwrap();
    assert_eq!(run(&none, &BTreeMap::new()), ("ok".into(), Vec::new()));
    assert_eq!(
        flatten(json!({"work": "x", "each": each, "on": on})).unwrap_err(),
        ["the state `go` has items, and runs no machine"]
    );
}

/// A run stops once nothing is left to do but waits that have no answer
/// yet, after the work beside them, and gives its position. The machine and
/// the position are written and read as data, and a run goes on from them.
#[test]
fn a_run_stops_at_waits_without_an_answer_and_goes_on_later() {
    let approve = State {
        wait: Some(Wait::default()),
        on: on(&[("yes", "done"), ("no", "done")]),
        ..State::default()
    };
    let asking = machine(vec![("ask", approve), ("done", end("ok"))]);
    let both = State {
        parallel: Some(vec!["asking".into(), "building".into()]),
        on: on(&[("ok", "published"), ("fail", "stopped")]),
        ..State::default()
    };
    let main = machine(vec![
        ("both", both),
        ("published", end("ok")),
        ("stopped", end("fail")),
    ]);
    let building = machine(vec![
        ("build", work("build", &[("ok", "done")])),
        ("done", end("ok")),
    ]);
    let flat = description(vec![
        ("main", main),
        ("asking", asking),
        ("building", building),
    ])
    .flatten()
    .unwrap();
    let built = Mutex::new(false);
    let ran = flat.run(
        flat.start().unwrap(),
        |_, _| {
            *built.lock().unwrap() = true;
            "ok".to_owned()
        },
        |_, _| None,
    );
    let Ok(Ran::Waiting(position)) = ran else {
        panic!("it waits: {ran:?}")
    };
    assert!(
        *built.lock().unwrap(),
        "the work beside the wait is done first"
    );
    let At::Pending(tasks) = flat.at(&position) else {
        panic!("a wait is left")
    };
    let left: Vec<&str> = tasks.iter().map(|task| task.state).collect();
    assert_eq!(left, ["both/asking/ask"]);

    let kept = serde_json::to_string(&(&flat, &position)).unwrap();
    let (flat, position): (Flat, Position) = serde_json::from_str(&kept).unwrap();
    let ran = flat.run(
        position,
        |_, _| unreachable!("the work is done"),
        |state, _| (state == "both/asking/ask").then(|| "yes".to_owned()),
    );
    assert_eq!(ran.unwrap(), Ran::Ended("ok".into()));
}
