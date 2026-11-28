//! Combining, checking, exploring and running machines, with work that is
//! data: no test here runs a command.

use std::collections::BTreeMap;

use machine::{Description, Flat, Machine, Route, State, Step};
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

/// The outcome that a run takes, and the work it did, when each work ends
/// with the outcome that `outcomes` gives it.
fn run(flat: &Flat, outcomes: &BTreeMap<&str, &str>) -> (String, Vec<String>) {
    let mut done = Vec::new();
    let ended = flat.run(|state, _| {
        done.push(state.to_owned());
        outcomes.get(state).copied().unwrap_or("ok").to_owned()
    });
    (ended.unwrap(), done)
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
    let Step::Work { on, visits, .. } = &flat.states()["verify/a/look"] else {
        panic!()
    };
    assert_eq!(*visits, Some(2));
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
        ["the state `both` of `main` must have one of `work`, `call` and `end`"]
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
            let ended = flat.run(|state, _| {
                moves += 1;
                assert!(moves <= longest, "{flat:?}");
                let Step::Work { on, .. } = &flat.states()[state] else {
                    unreachable!()
                };
                let outcomes: Vec<&String> = on
                    .keys()
                    .filter(|outcome| *outcome != "exhausted")
                    .collect();
                outcomes[dice.below(outcomes.len())].clone()
            });
            let ended = ended.unwrap();
            assert!(found.ends.contains_key(&ended), "{flat:?}");
        }
    }
    // The generator makes enough machines that pass to say something.
    assert!(checked > 400, "{checked}");
}
