//! Loading machine files into one flat machine, what loading and `check`
//! refuse, and running what they load, with work that the test does: no
//! test here runs a command.
//!
//! The complete example of the language, in `tests/factory`, is the
//! fixture: each refusal is one change to it.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use machine::syntax::Head;
use machine::{At, Does, Doing, Flat, Program, Ran, Stopped, Val};

/// The folder of the fixture: `factory/` and `shared/`.
fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/factory")
}

/// Copies a folder, with what is under it.
fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// A change to the fixture.
enum Change {
    /// In this file, under `factory/`, these words become those.
    Replace(&'static str, &'static str, &'static str),
    /// A file of its own, from the fixture's folder.
    Add(&'static str, &'static str),
}

/// The fixture with a change, loaded and flattened from `factory`, and
/// what `check` says then: every message.
fn refused_with(name: &str, changes: &[Change], start: Option<&str>) -> Vec<String> {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("language")
        .join(format!("{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&folder);
    copy(&fixture(), &folder);
    for change in changes {
        match change {
            Change::Replace(file, old, new) => {
                let path = folder.join("factory").join(file);
                let text = fs::read_to_string(&path).unwrap();
                assert!(text.contains(old), "{file} holds no `{old}`");
                fs::write(&path, text.replacen(old, new, 1)).unwrap();
            }
            Change::Add(file, text) => fs::write(folder.join(file), text).unwrap(),
        }
    }
    let entry = folder.join("factory/factory.machine");
    let roots = [folder.join("shared")];
    let arguments = BTreeMap::from([("TICKET".to_owned(), Val::Text("LAN-41".into()))]);
    let program = match Program::load(&entry, &roots) {
        Ok(program) => program,
        Err(wrong) => return wrong.0.into_iter().map(|d| d.to_string()).collect(),
    };
    match program.flatten(Some(start.unwrap_or("factory")), &arguments) {
        Ok(flat) => flat.check().into_iter().map(|d| d.to_string()).collect(),
        Err(wrong) => wrong.0.into_iter().map(|d| d.to_string()).collect(),
    }
}

/// The fixture as it is, flattened.
fn factory() -> Flat {
    let entry = fixture().join("factory/factory.machine");
    let program = Program::load(&entry, &[fixture().join("shared")]).unwrap();
    let arguments = BTreeMap::from([("TICKET".to_owned(), Val::Text("LAN-41".into()))]);
    program.flatten(Some("factory"), &arguments).unwrap()
}

/// Every state of a flat machine and of its branches, by its name.
fn names(flat: &Flat, into: &mut Vec<String>) {
    for (name, step) in flat.states() {
        into.push(name.clone());
        if let machine::Does::Parallel(branches) = &step.does {
            for branch in branches {
                names(&branch.flat, into);
            }
        }
    }
}

/// The complete example loads, passes `check`, and names its states as the
/// spec says.
#[test]
fn the_complete_example_loads_checks_and_names_its_states() {
    let flat = factory();
    assert!(flat.check().is_empty());
    assert_eq!(flat.start_state(), "drafting");
    let mut all = Vec::new();
    names(&flat, &mut all);
    for name in [
        "drafting/draft/ask",
        "drafting/draft/write/agent/work",
        "coding/implement/check/all-checks/all/run/rust-checks/quick/all/run/build",
        "coding/implement/check/all-checks/all/run/rust-checks/test/unit/run",
        "coding/implement/check/all-checks/all/run/doc-checks/spelling/run/spell/fr",
        "coding/implement/format",
        "coding/implement/open/open-pr/find",
        "coding/implement/open/open-pr/number",
        "reviewing/review/round/reviewers/all/run/bot/codex/deep/read",
        "reviewing/review/round/reviewers/all/run/cubic/read",
        "reviewing/review/undraft/ready/ci/wait-ci/look",
        "reviewing/review/undraft/ready/ci/wait-ci/pause",
        "merging/merge/seen/head",
        "merging/merge/asking/confirm/ask",
        "closing/clean/sandbox",
        "^@ok",
        "^handed-over",
    ] {
        assert!(all.iter().any(|each| each == name), "no state {name}");
    }
    // Values known when the file loads are filled in: the branch.
    let code = &flat.states()["coding/implement/code/agent/work"];
    let machine::Does::Work(machine::Work::Data(data)) = &code.does else {
        panic!("data")
    };
    let none = BTreeMap::new();
    let bound = machine::Bindings::new();
    let filled = data.fill(&machine::Scope {
        slots: &none,
        bound: &bound,
    });
    assert_eq!(
        filled["prompt"],
        "Do LAN-41 on lane/LAN-41; log it as {{TICKET}}: summary."
    );
}

/// Each refusal of the spec's table: a change to the complete example, and
/// part of what loading or `check` says.
#[test]
fn each_refusal_is_said_with_its_file_and_line() {
    use Change::{Add, Replace};
    let rows: Vec<(&str, Vec<Change>, &str)> = vec![
        // Files and imports.
        (
            "nowhere",
            vec![Replace(
                "factory.machine",
                "use std: all\n",
                "use std: all\nuse lib.nope: x\n",
            )],
            "no module `lib.nope` under the roots",
        ),
        (
            "two-roots",
            vec![Add("factory/bots.machine", "other(N) = $ true\n")],
            "module `bots` is under two roots",
        ),
        (
            "std-root",
            vec![Add("shared/std.machine", "x = $ true\n")],
            "std is the standard library",
        ),
        (
            "no-name",
            vec![Replace(
                "lib/implement.machine",
                "use .github: Pr, open-pr",
                "use .github: Pr, open-pr, close-pr",
            )],
            "has no `close-pr`",
        ),
        (
            "two-things",
            vec![Replace(
                "factory.machine",
                "use bots: bot, other-bot as cubic",
                "use bots: bot, other-bot as bot",
            )],
            "bot names two things: bots.bot and bots.other-bot",
        ),
        (
            "two-modules",
            vec![Replace(
                "factory.machine",
                "use lib.checks.docs as doc",
                "use lib.checks.docs as rust",
            )],
            "rust names two things: rust and docs",
        ),
        (
            "module-twice",
            vec![Replace(
                "factory.machine",
                "use lib.checks.rust\n",
                "use lib.checks.rust\nuse lib.checks.rust\n",
            )],
            "`rust` is imported twice",
        ),
        (
            "unused",
            vec![Replace(
                "lib/task.machine",
                "hand-over: notify(\"{{TICKET}} needs a person.\")",
                "hand-over: $ true",
            )],
            "notify is imported and never used",
        ),
        (
            "folder",
            vec![Replace(
                "factory.machine",
                "use std: all\n",
                "use std: all\nuse lib\n",
            )],
            "lib is a folder, not a module",
        ),
        (
            "same-name",
            vec![Add("factory/lib/checks.machine", "x = $ true\n")],
            "lib/checks/ have the same name",
        ),
        (
            "runs-itself",
            vec![Replace(
                "lib/ci.machine",
                "pause: $ sleep 60",
                "pause: wait-ci(REF)",
            )],
            "wait-ci runs itself: wait-ci, pause, wait-ci",
        ),
        // Types and values.
        (
            "no-type",
            vec![Replace(
                "lib/task.machine",
                "review: (Pr) -> Review",
                "review: (Pull) -> Review",
            )],
            "no type `Pull`",
        ),
        (
            "type-name",
            vec![Replace("lib/github.machine", "type Pr =", "type PR =")],
            "PR is a value's name: a type starts with a capital and holds lowercase, as Pr",
        ),
        (
            "no-field",
            vec![Replace(
                "lib/review.machine",
                "#{{PR.number}}:\\n{{NOTES}}",
                "#{{PR.title}}:\\n{{NOTES}}",
            )],
            "Pr has no field `title`: it has number and url",
        ),
        (
            "record-shell",
            vec![Replace(
                "lib/github.machine",
                "undraft: [\"gh\", \"pr\", \"ready\", \"{{PR.url}}\"]",
                "undraft: $ gh pr ready \"$PR\"",
            )],
            "PR is a record: give its fields, as PR.number or PR.url",
        ),
        (
            "record-text",
            vec![Replace(
                "lib/review.machine",
                "open threads of #{{PR.number}}.",
                "open threads of #{{PR}}.",
            )],
            "{{PR}} is a record: name a field, as {{PR.number}}",
        ),
        (
            "wrong-type",
            vec![Replace(
                "factory.machine",
                "bot(PR.number, BOT",
                "bot(\"108\", BOT",
            )],
            "NUMBER of bot is a Number, and \"108\" is text",
        ),
        (
            "number-as-text",
            vec![Replace(
                "lib/github.machine",
                "ci: wait-ci(PR.url)",
                "ci: wait-ci(PR.number)",
            )],
            "REF of wait-ci is text, and PR.number is a Number",
        ),
        (
            "not-seen",
            vec![Replace(
                "lib/task.machine",
                "\"{{TICKET}} needs a person.\"",
                "\"{{TITLE}} needs a person.\"",
            )],
            "TITLE is no value that hand-over sees",
        ),
        (
            "misspelt",
            vec![Replace(
                "lib/task.machine",
                "\"{{TICKET}} needs a person.\"",
                "\"{{TICKT}} needs a person.\"",
            )],
            "TICKT is no value that hand-over sees",
        ),
        (
            "fill-shell",
            vec![Replace(
                "lib/ci.machine",
                "$ ci-status \"$REF\"",
                "$ ci-status {{REF}}",
            )],
            "{{REF}} in a command line: use \"$REF\", or {{!REF}} to paste it as shell code",
        ),
        (
            "system-name",
            vec![
                Replace(
                    "factory.machine",
                    "clean(DIR) = [\"rm\", \"-rf\", \"{{DIR}}\"]",
                    "clean(PATH) = [\"rm\", \"-rf\", \"{{PATH}}\"]",
                ),
                Replace("factory.machine", "clean(DIR = (", "clean(PATH = ("),
            ],
            "PATH is a name the system uses: values cannot take it",
        ),
        (
            "taken-once",
            vec![Replace(
                "lib/task.machine",
                "coding(TITLE): implement(TITLE)",
                "coding(TICKET): implement(TICKET)",
            )],
            "TICKET is already a parameter of task: values never change, so a name is taken once",
        ),
        (
            "never-used",
            vec![Replace(
                "lib/merge.machine",
                "\"--{{METHOD}}\",",
                "\"--squash\",",
            )],
            "METHOD of merge is never used",
        ),
        // Machines and ends.
        (
            "not-listed",
            vec![Replace(
                "lib/review.machine",
                "    @ok(changes)                -> ^@fail(changes)",
                "    @ok(changes)                -> ^@fail(gone)",
            )],
            "^@fail(gone): ask-human does not list it",
        ),
        (
            "no-end-gives",
            vec![Replace(
                "lib/github.machine",
                "ready(PR: Pr) -> @ok | @fail(red) | @fail(...)",
                "ready(PR: Pr) -> @ok | @fail(red) | @fail(late) | @fail(...)",
            )],
            "ready lists @fail(late), which no end gives",
        ),
        (
            "values-not-listed",
            vec![Replace(
                "lib/github.machine",
                "  undraft: [\"gh\", \"pr\", \"ready\", \"{{PR.url}}\"]\n    @ok                         -> ^@ok",
                "  undraft: [\"gh\", \"pr\", \"ready\", \"{{PR.url}}\"]\n    @ok                         -> ^@ok(PR)",
            )],
            "^@ok(PR): ready does not list it",
        ),
        (
            "cap-leaves",
            vec![Replace(
                "lib/checks/rust.machine",
                "    @exhausted                  -> ^@fail(flaky)\n",
                "",
            )],
            "^F can end test with @exhausted: route it by name",
        ),
        (
            "no-state",
            vec![Replace(
                "lib/implement.machine",
                "    @ok                         -> open",
                "    @ok                         -> comit",
            )],
            "no state `comit` in implement",
        ),
        (
            "needs-parameter",
            vec![Replace(
                "lib/merge.machine",
                "    @ok(SEEN, *)                -> asking(SEEN)",
                "    @ok(SEEN, *)                -> asking",
            )],
            "asking needs SEEN",
        ),
        (
            "first-state",
            vec![Replace(
                "lib/merge.machine",
                "  seen[3]: head(PR.url)",
                "  seen(X)[3]: head(PR.url)",
            )],
            "seen is where merge starts: it takes no parameters",
        ),
        (
            "inside",
            vec![Replace(
                "lib/task.machine",
                "use .merge: merge",
                "use .merge: merge, confirm",
            )],
            "confirm lives inside merge: only merge's states call it",
        ),
        (
            "no-parent",
            vec![Replace(
                "lib/github.machine",
                "  undraft: [\"gh\", \"pr\", \"ready\", \"{{PR.url}}\"]\n    @ok                         -> ^@ok",
                "  undraft: [\"gh\", \"pr\", \"ready\", \"{{PR.url}}\"]\n    @ok                         -> ^^@ok",
            )],
            "ready is inside no machine: ^^ has no parent to end",
        ),
        (
            "parent-lists",
            vec![Replace(
                "lib/merge.machine",
                "      @ok(no)                   -> ^^@fail(declined)",
                "      @ok(no)                   -> ^^handed-over",
            )],
            "^^handed-over: merge does not list it",
        ),
        // Arms and patterns.
        (
            "no-arm",
            vec![Replace(
                "../shared/bots.machine",
                "    @fail(..., ERR)             -> ^@fail(broken, ERR)\n",
                "",
            )],
            "read can end with @fail(Number, Text, Text), which no arm takes",
        ),
        (
            "literals-alone",
            vec![Replace(
                "lib/ci.machine",
                "    @ok                         -> look\n",
                "",
            )],
            "look can end with @ok(Text, Text), which no arm takes",
        ),
        (
            "data-star",
            vec![Replace(
                "../shared/agents.machine",
                "    *                           -> ^@fail\n",
                "",
            )],
            "work is data and can end with anything: it needs a * arm",
        ),
        (
            "never-match",
            vec![
                Replace(
                    "lib/ci.machine",
                    "    @ok(passed, *)              -> ^@ok\n",
                    "",
                ),
                Replace(
                    "lib/ci.machine",
                    "    @ok                         -> look\n",
                    "    @ok                         -> look\n    @ok(passed, *)              -> ^@ok\n",
                ),
            ],
            "@ok(passed, *) can never match: @ok above takes it",
        ),
        (
            "shared-unreached",
            vec![Replace(
                "../shared/agents.machine",
                "agent(ROLE, PROMPT) -> @ok(Text) | @fail(refused, Text) | @fail\n",
                "agent(ROLE, PROMPT) -> @ok(Text) | @fail(refused, Text) | @fail\n  @fail as F                    -> ^F\n\n",
            )],
            "the shared arm @fail as F is reached by no state of agent",
        ),
        (
            "arity",
            vec![Replace(
                "../shared/bots.machine",
                "    @fail(3, NOTES: [Text], *)  -> ^@fail(findings, NOTES)\n    @fail(..., ERR)",
                "    @fail(3, NOTES)             -> ^@fail(findings, NOTES)\n    @fail(..., ERR)",
            )],
            "read ends with @fail(Number, Text, Text), of 3 values: @fail(3, NOTES) names 2",
        ),
        (
            "literal-type",
            vec![Replace(
                "../shared/bots.machine",
                "    @fail(3, NOTES: [Text], *)  -> ^@fail(findings, NOTES)\n    @fail(..., ERR)",
                "    @fail(\"3\", NOTES: [Text], *) -> ^@fail(findings, NOTES)\n    @fail(..., ERR)",
            )],
            "\"3\" is text, and the value it stands for is a Number",
        ),
        (
            "two-rests",
            vec![Replace(
                "lib/checks/rust.machine",
                "    @fail(1, ...)               -> ^@fail(unformatted)",
                "    @fail(..., 1, ...)          -> ^@fail(unformatted)",
            )],
            "one ... in a pattern's parentheses",
        ),
        (
            "taken-twice",
            vec![Replace(
                "lib/checks/docs.machine",
                "    @fail(2, DEAD, *)           -> tell(DEAD)",
                "    @fail(2, DEAD, DEAD)        -> tell(DEAD)",
            )],
            "DEAD is taken twice in one pattern",
        ),
        (
            "alternatives",
            vec![Replace(
                "lib/checks/docs.machine",
                "    @fail(2, DEAD, *)           -> tell(DEAD)",
                "    @fail(2, DEAD, *) | @fail(4, *, *) -> tell(DEAD)",
            )],
            "both sides of | take the same names: DEAD is on one side only",
        ),
        // Calls.
        (
            "positional-after",
            vec![Replace(
                "factory.machine",
                "bot(PR.number, BOT = claude & codex,",
                "bot(BOT = claude & codex, PR.number,",
            )],
            "a positional argument after a named one",
        ),
        (
            "given-twice",
            vec![Replace(
                "lib/task.machine",
                "merging(PR: Pr, BRANCH): merge(PR)",
                "merging(PR: Pr, BRANCH): merge(PR, PR = PR)",
            )],
            "PR of merge is given twice",
        ),
        (
            "no-parameter",
            vec![Replace(
                "lib/task.machine",
                "merging(PR: Pr, BRANCH): merge(PR)",
                "merging(PR: Pr, BRANCH): merge(PR, STYLE = squash)",
            )],
            "merge has no parameter STYLE",
        ),
        (
            "left-out",
            vec![Replace(
                "lib/task.machine",
                "drafting: draft(TICKET)",
                "drafting: draft()",
            )],
            "draft needs TICKET, which this call does not give",
        ),
        (
            "does-not-fit",
            vec![
                Replace(
                    "factory.machine",
                    "review(PR) = review(PR, bots = reviewers),",
                    "review(PR) = review(PR, bots = ask-human),",
                ),
                Replace(
                    "factory.machine",
                    "use lib.review: review",
                    "use lib.review: review, ask-human",
                ),
            ],
            "ask-human can end with handed-over, which bots does not take",
        ),
        (
            "written-values",
            vec![Replace(
                "factory.machine",
                "implement(TITLE) = implement(TICKET, TITLE,",
                "implement(TITLE, X) = implement(TICKET, TITLE,",
            )],
            "implement takes (Text): this machine takes 2 values",
        ),
        (
            "rename-never",
            vec![Replace(
                "factory.machine",
                "doc.links(@fail -> @ok)",
                "doc.links(handed-over -> @ok)",
            )],
            "links never ends with handed-over",
        ),
        (
            "same-items",
            vec![Replace(
                "lib/checks/docs.machine",
                "spell(DICT = en & fr)",
                "spell(DICT = en & en)",
            )],
            "two items en in DICT",
        ),
        (
            "same-states",
            vec![Replace(
                "lib/checks/rust.machine",
                "quick = all(build & clippy)",
                "quick = all(one: build & one: clippy)",
            )],
            "two steps are labeled `one`",
        ),
        (
            "list-in-sequence",
            vec![Replace(
                "factory.machine",
                "    clean(DIR = (build: \"target\", sandbox: \".lane/sandbox\")),",
                "    (clean(DIR = \"target\") & notify(\"Cleaning.\")),",
            )],
            "in a sequence, a list side by side is not a success: join it with all or any",
        ),
        // Caps, loops and the run.
        (
            "unbounded",
            vec![Replace(
                "lib/merge.machine",
                "  seen[3]: head(PR.url)\n    @ok(SEEN, *)                -> asking(SEEN)\n    @exhausted                  -> ^@fail(declined)\n",
                "  seen: head(PR.url)\n    @ok(SEEN, *)                -> asking(SEEN)\n",
            )],
            "can go round for ever: it passes no cap of a machine that keeps running all along it",
        ),
        (
            "cap-zero",
            vec![Replace(
                "lib/merge.machine",
                "    ask[3]: ?",
                "    ask[0]: ?",
            )],
            "[0]: a cap is from 1 to 4294967295",
        ),
        (
            "cap-later",
            vec![Replace(
                "lib/draft.machine",
                "  again(TITLE)[3]: $ sleep 5",
                "  again(TITLE, TRIES: Number)[TRIES]: $ sleep 5",
            )],
            "[TRIES]: a cap takes a parameter of its machine, known when the file loads",
        ),
        (
            "no-kind",
            vec![Replace(
                "lib/ci.machine",
                "    @exhausted                  -> ^@fail(slow)",
                "    @okay                       -> ^@fail(slow)",
            )],
            "`@okay` is no kind: @ok, @fail, @exhausted, @timeout, @blocked or @",
        ),
    ];
    let mut wrong = Vec::new();
    for (name, changes, expected) in rows {
        let said = refused_with(name, &changes, None);
        if !said.iter().any(|message| message.contains(expected)) {
            wrong.push(format!(
                "{name}: expected `{expected}`, and loading said:\n  {}",
                said.join("\n  ")
            ));
        }
    }
    let said = refused_with("no-start", &[], Some("factori"));
    if !said
        .iter()
        .any(|message| message.contains("no machine factori in"))
    {
        wrong.push(format!("no-start: {said:?}"));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A machine of text, loaded from memory, with the standard library.
fn loaded(text: &str, start: &str, arguments: &[(&str, Val)]) -> Flat {
    let module = machine::parse(text).unwrap();
    let program = Program::of(module, &BTreeMap::new()).unwrap();
    let arguments = arguments
        .iter()
        .map(|(name, value)| ((*name).to_owned(), value.clone()))
        .collect();
    let flat = program.flatten(Some(start), &arguments).unwrap();
    assert!(flat.check().is_empty());
    flat
}

/// Runs a machine whose work ends with what `outcomes` gives each state,
/// one after the other, and the states it did, with what each was given.
fn ran(
    flat: &Flat,
    outcomes: impl Fn(&str, &Doing, usize) -> Val + Sync,
) -> (Val, Vec<(String, Doing)>) {
    let done = Mutex::new(Vec::new());
    let ran = flat
        .run(
            flat.start().unwrap(),
            |task| {
                done.lock()
                    .unwrap()
                    .push((task.state.clone(), task.doing.clone()));
                outcomes(&task.state, &task.doing, task.entry as usize - 1)
            },
            |task| {
                done.lock()
                    .unwrap()
                    .push((task.state.clone(), task.doing.clone()));
                Some(outcomes(&task.state, &task.doing, task.entry as usize - 1))
            },
        )
        .unwrap();
    let Ran::Ended(_, outcome) = ran else {
        panic!("the run ends")
    };
    (outcome, done.into_inner().unwrap())
}

fn command(text: &str, code: i64, output: &str) -> Val {
    if code == 0 {
        Val::outcome(
            Head::Ok,
            vec![Val::Text(output.into()), Val::Text(String::new())],
        )
    } else {
        Val::outcome(
            Head::Fail,
            vec![
                Val::Number(code),
                Val::Text(output.into()),
                Val::Text(text.into()),
            ],
        )
    }
}

fn line(doing: &Doing) -> String {
    match doing {
        Doing::Command { line, .. } => line.clone(),
        Doing::Arguments { arguments, .. } => arguments.join(" "),
        Doing::Data(data) => data.to_string(),
        Doing::Wait { about, .. } => about.to_string(),
        _ => String::new(),
    }
}

/// Outcomes carry values: what a failed command printed reaches the state
/// an arm gives it, and an end gives its values to the machine's caller.
#[test]
fn values_reach_states_by_their_arms_and_callers_by_ends() {
    let flat = loaded(
        r#"
fix(LOG) = $ fix "$LOG"

build(TICKET) -> @ok(Text, Text) | @fail(...)
  @fail as F                    -> ^F

  try[3]: $ make "$TICKET"
    @ok(OUT, *)                 -> ^@ok(OUT, "built {{TICKET}}")
    @fail(*, *, ERR)            -> mend(ERR)
    @exhausted                  -> ^@fail(stuck)
  mend(ERR): fix(ERR)
    @ok                         -> try

top -> @ok | @fail(...)
  first: build("LAN-41")
    @ok(OUT, WHAT)              -> say(OUT, WHAT)
    @fail as F                  -> ^F
  say(OUT, WHAT): ["say", "{{OUT}}", "{{WHAT}}"]
    @ok                         -> ^@ok
    @fail as F                  -> ^F
"#,
        "top",
        &[],
    );
    let (outcome, done) = ran(&flat, |state, _, times| match (state, times) {
        ("first/build/try", 0) => command("missing ;", 2, ""),
        ("first/build/try", _) => command("", 0, "a.out"),
        _ => command("", 0, ""),
    });
    assert_eq!(outcome, Val::ok());
    let lines: Vec<String> = done
        .iter()
        .map(|(state, doing)| format!("{state}: {}", line(doing)))
        .collect();
    assert_eq!(
        lines,
        [
            "first/build/try: make \"$TICKET\"",
            "first/build/mend/fix: fix \"$LOG\"",
            "first/build/try: make \"$TICKET\"",
            "say: say a.out built LAN-41",
        ]
    );
    // The command finds its values in its environment.
    let Doing::Command { environment, .. } = &done[1].1 else {
        panic!("a command")
    };
    assert!(environment.contains(&("LOG".into(), "missing ;".into())));
}

/// A cap counts the entries of its state in one call of its machine: a
/// loop that calls the machine anew starts its count again, and the cap of
/// the machine that keeps running bounds the loop.
#[test]
fn caps_count_per_call() {
    let flat = loaded(
        r#"
ask -> @ok | @fail(no)
  again[2]: $ ask
    @ok(yes, *)                 -> ^@ok
    @ok                         -> again
    @exhausted                  -> ^@fail(no)
    @fail                       -> ^@fail(no)

top -> @ok | @fail
  round[3]: ask
    @ok                         -> ^@ok
    @fail(no)                   -> round
    @exhausted                  -> ^@fail
"#,
        "top",
        &[],
    );
    let (outcome, done) = ran(&flat, |_, _, _| command("", 0, "maybe"));
    assert_eq!(outcome, Val::fail());
    // Two asks in each of three rounds.
    assert_eq!(done.len(), 6);
}

/// Machines side by side end with the list of their outcomes; `all` and
/// `any` of the standard library join them, and items run once each.
#[test]
fn side_by_side_gives_a_list_that_all_and_any_join() {
    let text = r#"
use std: all, any

check(NAME) = $ check "$NAME"

every -> @ok | @fail(...)
  run: all(check(NAME = a & b & c))
    @ok                         -> ^@ok
    @fail as F                  -> ^F

some -> @ok(...) | @fail(...)
  run: any(check(NAME = a & b & c))
    @ok as W                    -> ^W
    @fail                       -> ^@fail(none)

both -> @ok | @fail(first)
  run: check(NAME = a & b)
    [@ok, *]                    -> ^@ok
    [@fail, *]                  -> ^@fail(first)
"#;
    let fails_b = |_: &str, doing: &Doing, _: usize| {
        let Doing::Command { environment, .. } = doing else {
            panic!("a command")
        };
        let name = &environment.iter().find(|(key, _)| key == "NAME").unwrap().1;
        if name == "b" {
            command("no", 1, "")
        } else {
            command("", 0, name)
        }
    };
    let every = loaded(text, "every", &[]);
    let (outcome, done) = ran(&every, fails_b);
    assert_eq!(done.len(), 3);
    assert_eq!(
        outcome,
        Val::outcome(
            Head::Fail,
            vec![
                Val::Number(1),
                Val::Text(String::new()),
                Val::Text("no".into())
            ]
        )
    );
    let some = loaded(text, "some", &[]);
    let (outcome, _) = ran(&some, fails_b);
    assert_eq!(
        outcome,
        Val::outcome(
            Head::Ok,
            vec![Val::Text("a".into()), Val::Text(String::new())]
        )
    );
    let both = loaded(text, "both", &[]);
    let (outcome, _) = ran(&both, fails_b);
    assert_eq!(outcome, Val::ok());
    // The branches are named after their items.
    let start = every.start().unwrap();
    let At::Pending(tasks) = every.at(&start) else {
        panic!("work first")
    };
    let mut started: Vec<&str> = tasks.iter().map(|task| task.state.as_str()).collect();
    started.sort();
    assert_eq!(
        started,
        [
            "run/all/run/check/a",
            "run/all/run/check/b",
            "run/all/run/check/c"
        ]
    );
}

/// A wait ends with the answer, which its arms read; new names turn
/// outcomes into others; and a machine inside a machine ends its parent
/// with `^^`.
#[test]
fn waits_new_names_and_ends_of_two_levels() {
    let flat = loaded(
        r#"
tell(TEXT) = $ tell "$TEXT"

merge(PR) -> @ok | @fail(declined)
  asking: confirm
    @ok                         -> land
  land: tell("merged {{PR}}", @ -> @ok)
    @ok                         -> ^@ok

  confirm -> @ok
    ask[3]: ? "Merge {{PR}}?" 1d
      @ok(merge)                -> ^@ok
      @ok(no)                   -> ^^@fail(declined)
      @ok                       -> ask
      @fail                     -> ^^@fail(declined)
"#,
        "merge",
        &[("PR", Val::Text("108".into()))],
    );
    let answers = |answer: &'static str| {
        move |state: &str, _: &Doing, times: usize| -> Val {
            match state {
                "asking/confirm/ask" if times == 0 => {
                    Val::outcome(Head::Ok, vec![Val::Text("later".into())])
                }
                "asking/confirm/ask" => Val::outcome(Head::Ok, vec![Val::Text(answer.into())]),
                _ => command("broken", 1, ""),
            }
        }
    };
    let (outcome, done) = ran(&flat, answers("merge"));
    assert_eq!(outcome, Val::ok());
    assert_eq!(done.len(), 3);
    let Doing::Wait {
        about,
        answers: named,
        ..
    } = &done[0].1
    else {
        panic!("a wait")
    };
    assert_eq!(about, "Merge 108?");
    assert_eq!(named, &["merge", "no"]);
    let (outcome, done) = ran(&flat, answers("no"));
    assert_eq!(
        outcome,
        Val::outcome(Head::Fail, vec![Val::Text("declined".into())])
    );
    assert_eq!(done.len(), 2);
}

/// A run stops at waits without an answer, at a position that is data, and
/// goes on later from it with the values it was given.
#[test]
fn a_run_stops_at_waits_without_an_answer_and_goes_on_later() {
    let flat = loaded(
        r#"
title(TICKET) -> @ok(Text) | @fail
  ask[3]: ? "Title of {{TICKET}}?"
    @ok(TITLE)                  -> confirm(TITLE)
    @fail                       -> ^@fail
  confirm(TITLE): ? "Is {{TITLE}} right?"
    @ok(yes)                    -> ^@ok(TITLE)
    @ok                         -> ask
    @fail                       -> ^@fail
"#,
        "title",
        &[("TICKET", Val::Text("LAN-41".into()))],
    );
    let first = flat
        .run(flat.start().unwrap(), |_| unreachable!("no work"), |_| None)
        .unwrap();
    let Ran::Waiting(position) = first else {
        panic!("it waits")
    };
    let kept = serde_json::to_string(&position).unwrap();
    let position = serde_json::from_str(&kept).unwrap();
    let answered = flat
        .next(
            &position,
            "ask",
            &Val::outcome(Head::Ok, vec![Val::Text("Fix the build".into())]),
        )
        .unwrap();
    let kept = serde_json::to_string(&answered).unwrap();
    let position: machine::Position = serde_json::from_str(&kept).unwrap();
    let At::Pending(tasks) = flat.at(&position) else {
        panic!("a wait")
    };
    assert!(
        matches!(&tasks[0].doing, Doing::Wait { about, .. } if about == "Is Fix the build right?")
    );
    let done = flat
        .next(
            &position,
            "confirm",
            &Val::outcome(Head::Ok, vec![Val::Text("yes".into())]),
        )
        .unwrap();
    assert_eq!(
        flat.at(&done),
        At::End(
            "^@ok(TITLE)",
            &Val::outcome(Head::Ok, vec![Val::Text("Fix the build".into())])
        )
    );
}

/// A one-step machine that misses an argument is refused before running, and
/// a command reading `$FOO_BAR` does not treat `$FOO` as missing.
#[test]
fn missing_values_check_one_step_machines_and_var_boundaries() {
    let one_step = loaded("greet(NAME) = $ echo \"$NAME\"\n", "greet", &[]);
    assert_eq!(
        one_step
            .run(one_step.start().unwrap(), |_| unreachable!(), |_| None)
            .unwrap_err(),
        machine::Stopped::Missing {
            state: "greet".into(),
            value: "NAME".into(),
        }
    );

    let called = loaded(
        "say(NAME) = [\"echo\", \"{{NAME}}\"]\ntop(NAME) -> @ok | @fail(...)\n  run: say(NAME)\n    @ok -> ^@ok\n    @fail as F -> ^F\n",
        "top",
        &[],
    );
    assert_eq!(
        called
            .run(called.start().unwrap(), |_| unreachable!(), |_| None)
            .unwrap_err(),
        machine::Stopped::Missing {
            state: "run/say".into(),
            value: "NAME".into(),
        }
    );

    // `$FOO_BAR` uses `FOO_BAR`, not `FOO`; leaving `FOO` unset must not block
    // a state that only reads `$FOO_BAR` (and uses `FOO` elsewhere).
    let flat = loaded(
        r#"
top(FOO, FOO_BAR) -> @ok | @fail(...)
  @fail as F                    -> ^F
  first: $ echo "$FOO_BAR"
    @ok                         -> ^@ok
  unused-branch: $ echo "$FOO"
    @ok                         -> ^@ok
"#,
        "top",
        &[("FOO_BAR", Val::Text("ok".into()))],
    );
    assert!(flat.states()["first"].missing.is_empty());
    assert!(flat.states()["unused-branch"].missing.contains("FOO"));
}

/// Record types are nominally distinct by defining module and definition, work
/// across import aliases, read nested JSON structures recursively, validate
/// all fields on `Val::Record`, and refuse cyclic type definitions.
#[test]
fn records_keep_nominal_identity_and_nested_readings() {
    let mod_a = machine::parse(
        r#"
type Item = (id: Number)
type Author = (name: Text)
type Commit = (sha: Text, author: Author, scores: [[Number]])

make -> @ok(Item)
  run: ()
    @ok                         -> ^@ok(Item(7))

take-item(X: Item) -> @ok(Number)
  run: ()
    @ok                         -> ^@ok(X.id)
"#,
    )
    .unwrap();
    let mod_b = machine::parse(
        r#"
type Item = (id: Number)

consume(X: Item) -> @ok(Number)
  run: ()
    @ok                         -> ^@ok(X.id)
"#,
    )
    .unwrap();
    let modules = BTreeMap::from([
        (PathBuf::from("a.machine"), mod_a),
        (PathBuf::from("b.machine"), mod_b),
    ]);

    // Passing `a.Item` to `b.consume` expecting `b.Item` must be refused even
    // though both records have the same name and fields.
    let collide = machine::parse(
        r#"
use a: make
use b: consume

top -> @ok(Number)
  first: make
    @ok(X)                      -> use-it(X)
  use-it(X): consume(X)
    @ok(N)                      -> ^@ok(N)
"#,
    )
    .unwrap();
    let wrong = Program::of(collide, &modules)
        .unwrap()
        .flatten(Some("top"), &BTreeMap::new())
        .unwrap_err();
    assert!(
        wrong
            .0
            .iter()
            .any(|d| d.message.contains("X of consume is a Item")),
        "{wrong}"
    );

    // Matching `a.Item` with `b.Item` pattern annotation must be refused.
    let mismatch_pat = machine::parse(
        r#"
use a: make
use b: Item as OtherItem

top -> @ok
  first: make
    @ok(X: OtherItem)           -> ^@ok
    @ok                         -> ^@ok
"#,
    )
    .unwrap();
    let wrong = Program::of(mismatch_pat, &modules)
        .unwrap()
        .flatten(Some("top"), &BTreeMap::new())
        .unwrap_err();
    assert!(
        wrong
            .0
            .iter()
            .any(|d| d.message.contains("can never match")),
        "{wrong}"
    );

    // Renaming a record on import preserves identity with its defining module.
    let aliased = machine::parse(
        r#"
use a: Item as AliasItem, make, take-item

top -> @ok(Number)
  first: make
    @ok(X: AliasItem)           -> second(X)
  second(X: AliasItem): take-item(AliasItem(X.id))
    @ok(N)                      -> ^@ok(N)
"#,
    )
    .unwrap();
    let flat = Program::of(aliased, &modules)
        .unwrap()
        .flatten(Some("top"), &BTreeMap::new())
        .unwrap();
    assert!(flat.check().is_empty());
    let (out, _) = ran(&flat, |_, _, _| unreachable!());
    assert_eq!(out, Val::outcome(Head::Ok, vec![Val::Number(7)]));

    // Nested JSON reading (`[Commit]` referencing `Author` not imported here,
    // plus `[[Number]]`), and rejecting incomplete `Val::Record` on Data.
    let nested = machine::parse(
        r#"
use a: Commit

top -> @ok([Commit]) | @fail(bad)
  fetch: $ fetch-commits
    @ok(CS: [Commit], *)        -> check-data(CS)
    @ok                         -> ^@fail(bad)
    @fail                       -> ^@fail(bad)
  check-data(CS: [Commit]): {"kind": "verify"}
    @ok(C: Commit)              -> ^@ok(CS)
    *                           -> ^@fail(bad)
"#,
    )
    .unwrap();
    let flat = Program::of(nested, &modules)
        .unwrap()
        .flatten(Some("top"), &BTreeMap::new())
        .unwrap();
    assert!(flat.check().is_empty());

    let good_json = r#"[{"sha":"abc","author":{"name":"alice"},"scores":[[1,2]]}]"#;
    let bad_nested_json = r#"[{"sha":"abc","author":{"name":99},"scores":[[1,2]]}]"#;
    let (out, _) = ran(&flat, |state, _, _| match state {
        "fetch" => command("", 0, bad_nested_json),
        _ => unreachable!(),
    });
    assert_eq!(out, Val::outcome(Head::Fail, vec![Val::Text("bad".into())]));

    // Incomplete Val::Record (missing required fields) must not match `C: Commit`.
    let (out, _) = ran(&flat, |state, _, _| match state {
        "fetch" => command("", 0, good_json),
        "check-data" => Val::outcome(
            Head::Ok,
            vec![Val::Record {
                ty: "Commit".into(),
                fields: BTreeMap::new(),
            }],
        ),
        _ => unreachable!(),
    });
    assert_eq!(out, Val::outcome(Head::Fail, vec![Val::Text("bad".into())]));

    // Complete Val::Record with nested valid fields succeeds.
    let complete_commit = Val::Record {
        ty: "Commit".into(),
        fields: BTreeMap::from([
            ("sha".into(), Val::Text("abc".into())),
            (
                "author".into(),
                Val::Record {
                    ty: "Author".into(),
                    fields: BTreeMap::from([("name".into(), Val::Text("alice".into()))]),
                },
            ),
            (
                "scores".into(),
                Val::List(vec![Val::List(vec![Val::Number(1)])]),
            ),
        ]),
    };
    let (out, _) = ran(&flat, |state, _, _| match state {
        "fetch" => command("", 0, good_json),
        "check-data" => Val::outcome(Head::Ok, vec![complete_commit.clone()]),
        _ => unreachable!(),
    });
    assert!(matches!(out, Val::Outcome { head: Head::Ok, .. }));

    // Cyclic type definitions are refused cleanly instead of overflowing.
    for cyclic in [
        "type Node = (next: Node)\ntop(N: Node) -> @ok\n  run: ()\n    @ok -> ^@ok\n",
        "type Tree = (children: [Tree])\ntop -> @ok | @fail\n  run: $ true\n    @ok(T: Tree, *) -> ^@ok\n    @ -> ^@fail\n",
        "type Alpha = (b: Beta)\ntype Beta = (a: Alpha)\ntop -> @ok | @fail\n  run: $ true\n    @ok(X: Alpha, *) -> ^@ok\n    @ -> ^@fail\n",
        "type Rec = @ok | Rec\ntop -> Rec\n  run: ()\n    @ok -> ^@ok\n",
    ] {
        let m = machine::parse(cyclic).unwrap();
        let wrong = Program::of(m, &BTreeMap::new())
            .unwrap()
            .flatten(Some("top"), &BTreeMap::new())
            .unwrap_err();
        assert!(
            wrong
                .0
                .iter()
                .any(|d| d.message.contains("refers to itself")),
            "{cyclic} -> {wrong}"
        );
    }
}

/// Alternatives joined by `|` may bind the same name with compatible types,
/// and refuse incompatible types.
#[test]
fn alternatives_check_bound_names_and_types() {
    let valid = loaded(
        r#"
top -> @ok(Text) | @fail(...)
  run: $ cmd
    @ok(MSG, *)                 -> ^@ok(MSG)
    @fail(2, MSG, *) | @fail(4, *, MSG) -> ^@ok(MSG)
    @fail as F                  -> ^F
"#,
        "top",
        &[],
    );
    let (out, _) = ran(&valid, |_, _, _| command("from-err", 4, "from-out"));
    assert_eq!(
        out,
        Val::outcome(Head::Ok, vec![Val::Text("from-err".into())])
    );

    let incompatible = machine::parse(
        r#"
top -> @ok | @fail(...)
  run: $ cmd
    @ok                         -> ^@ok
    @fail(X, *, *) | @fail(*, X, *) -> use-x(X)
  use-x(X): $ echo "$X"
    @ok                         -> ^@ok
    @fail as F                  -> ^F
"#,
    )
    .unwrap();
    let wrong = Program::of(incompatible, &BTreeMap::new())
        .unwrap()
        .flatten(Some("top"), &BTreeMap::new())
        .unwrap_err();
    assert!(
        wrong
            .0
            .iter()
            .any(|d| d.message.contains("both sides of | give X the same type")),
        "{wrong}"
    );
}

/// Higher-order machines accept stricter subtypes without dead-arm errors
/// inside the callee, propagate specialized outcomes to callers, and allow
/// named machines with defaulted machine parameters.
#[test]
fn higher_order_machines_preserve_subtypes_and_specialize_outcomes() {
    // `all(ok-a & ok-b)` compiles despite infallible branches and needs no `@fail` arm.
    let infallible = loaded(
        r#"
use std: all

ok-a -> @ok
  run: ()
    @ok                         -> ^@ok

ok-b -> @ok
  run: ()
    @ok                         -> ^@ok

top -> @ok
  run: all(ok-a & ok-b)
    @ok                         -> ^@ok
"#,
        "top",
        &[],
    );
    let (out, _) = ran(&infallible, |_, _, _| unreachable!());
    assert_eq!(out, Val::ok());

    // `all(a & b)` specializes its failure outcomes so callers and `fits`
    // see only `@fail(a) | @fail(b)` instead of wide `@fail(...)`.
    let specialized = loaded(
        r#"
use std: all

a -> @ok | @fail(a)
  step: $ true
    @ok                         -> ^@ok
    @fail                       -> ^@fail(a)

b -> @ok | @fail(b)
  step: $ true
    @ok                         -> ^@ok
    @fail                       -> ^@fail(b)

wrap(job: @ok(...) | @fail(a) | @fail(b)) -> @ok | @fail(a) | @fail(b)
  run: job
    @ok                         -> ^@ok
    @fail(a)                    -> ^@fail(a)
    @fail(b)                    -> ^@fail(b)

top -> @ok | @fail(a) | @fail(b)
  run: wrap(all(a & b))
    @ok                         -> ^@ok
    @fail(a)                    -> ^@fail(a)
    @fail(b)                    -> ^@fail(b)
"#,
        "top",
        &[],
    );
    let (out, _) = ran(&specialized, |state, _, _| {
        if state.ends_with("/b/step") {
            command("err", 1, "")
        } else {
            command("", 0, "")
        }
    });
    assert_eq!(out, Val::outcome(Head::Fail, vec![Val::Text("b".into())]));

    // Passing a stricter subtype to a nested higher-order machine using `all`
    // still compiles cleanly.
    let nested_ho = loaded(
        r#"
use std: all

ok-a -> @ok
  run: ()
    @ok                         -> ^@ok

ok-b -> @ok
  run: ()
    @ok                         -> ^@ok

outer(job: @ok | @fail(...)) -> @ok | @fail(...)
  run: all(job & ok-b)
    @ok                         -> ^@ok
    @fail as F                  -> ^F

top -> @ok
  run: outer(ok-a)
    @ok                         -> ^@ok
"#,
        "top",
        &[],
    );
    let (out, _) = ran(&nested_ho, |_, _, _| unreachable!());
    assert_eq!(out, Val::ok());

    // Passing a machine by name to a machine parameter works when its own
    // machine parameters have defaults.
    let defaulted_mp = loaded(
        r#"
inner(X, helper: @ok = ()) -> @ok
  run: helper
    @ok                         -> check
  check: $ echo "$X"
    @ok                         -> ^@ok
    @fail                       -> ^@ok

caller(f: (Text) -> @ok) -> @ok
  run: f("hi")
    @ok                         -> ^@ok

top = caller(inner)
"#,
        "top",
        &[],
    );
    let (out, _) = ran(&defaulted_mp, |_, _, _| command("", 0, ""));
    assert_eq!(out, Val::ok());

    // A genuinely shadowed arm against a parameter's declared type is still
    // refused even when a stricter subtype is passed.
    let dead_arm = machine::parse(
        r#"
ok-only -> @ok
  run: ()
    @ok                         -> ^@ok

bad(job: @ok | @fail(a)) -> @ok | @fail(a)
  run: job
    @ok                         -> ^@ok
    @fail                       -> ^@fail(a)
    @fail(a)                    -> ^@fail(a)

top = bad(ok-only)
"#,
    )
    .unwrap();
    let wrong = Program::of(dead_arm, &BTreeMap::new())
        .unwrap()
        .flatten(Some("top"), &BTreeMap::new())
        .unwrap_err();
    assert!(
        wrong
            .0
            .iter()
            .any(|d| d.message.contains("can never match")),
        "{wrong}"
    );
}

/// Exploring reaches multi-branch parallel outcomes: all-fail in `any`,
/// distinct failures forwarded through `all`, and custom multi-branch list
/// patterns requiring simultaneous non-first outcomes.
#[test]
fn explore_reaches_multi_branch_parallel_arms() {
    // `any(a & b & c)` must reach its all-fail arm and end `^@fail(none)`.
    let any_all_fail = loaded(
        r#"
use std: any

check(NAME) = $ check "$NAME"

some -> @ok(...) | @fail(none)
  run: any(check(NAME = a & b & c))
    @ok as W                    -> ^W
    @fail                       -> ^@fail(none)
"#,
        "some",
        &[],
    );
    let found = any_all_fail.explore();
    assert!(found.ends.contains_key("^W"), "{found:?}");
    assert!(found.ends.contains_key("^@fail(none)"), "{found:?}");
    assert!(found.unreached.is_empty(), "{found:?}");
    assert!(found.untaken.is_empty(), "{found:?}");
    assert!(found.refused.is_empty(), "{found:?}");

    // `all(a & b)` with distinct failure values reaches both caller arms.
    let all_distinct = loaded(
        r#"
use std: all

a -> @ok | @fail(a)
  step: $ true
    @ok                         -> ^@ok
    @fail                       -> ^@fail(a)

b -> @ok | @fail(b)
  step: $ true
    @ok                         -> ^@ok
    @fail                       -> ^@fail(b)

top -> @ok | @fail(a) | @fail(b)
  run: all(a & b)
    @ok                         -> ^@ok
    @fail(a)                    -> ^@fail(a)
    @fail(b)                    -> ^@fail(b)
"#,
        "top",
        &[],
    );
    let found = all_distinct.explore();
    assert!(found.ends.contains_key("^@ok"), "{found:?}");
    assert!(found.ends.contains_key("^@fail(a)"), "{found:?}");
    assert!(found.ends.contains_key("^@fail(b)"), "{found:?}");
    assert!(found.unreached.is_empty(), "{found:?}");
    assert!(found.untaken.is_empty(), "{found:?}");
    assert!(found.refused.is_empty(), "{found:?}");

    // Multi-branch positional pattern requiring simultaneous non-first
    // outcomes plus fallback after overlapping earlier arms.
    let positional = loaded(
        r#"
step(NAME) = $ run "$NAME"

top -> @ok(mixed) | @ok(either) | @fail(both)
  run: step(NAME = a & b & c & d)
    [@ok, @fail, @ok, @fail]    -> ^@ok(mixed)
    [@ok, *, *, *]              -> ^@ok(either)
    [*, @ok, *, *]              -> ^@ok(either)
    [*, *, @ok, *]              -> ^@ok(either)
    [*, *, *, @ok]              -> ^@ok(either)
    [*, *, *, *]                -> ^@fail(both)
"#,
        "top",
        &[],
    );
    let found = positional.explore();
    assert!(found.ends.contains_key("^@ok(mixed)"), "{found:?}");
    assert!(found.ends.contains_key("^@ok(either)"), "{found:?}");
    assert!(found.ends.contains_key("^@fail(both)"), "{found:?}");
    assert!(found.unreached.is_empty(), "{found:?}");
    assert!(found.untaken.is_empty(), "{found:?}");
    assert!(found.refused.is_empty(), "{found:?}");

    // Many parallel branches in `any` must stay fast (no 2^N blowup) while
    // still reaching the all-fail arm.
    let many = loaded(
        r#"
use std: any

job(NAME) = $ run "$NAME"

top -> @ok(...) | @fail(none)
  run: any(job(NAME = a & b & c & d & e & f & g & h & i & j & k & l))
    @ok as W                    -> ^W
    @fail                       -> ^@fail(none)
"#,
        "top",
        &[],
    );
    let many_found = many.explore();
    assert!(many_found.ends.contains_key("^W"), "{many_found:?}");
    assert!(
        many_found.ends.contains_key("^@fail(none)"),
        "{many_found:?}"
    );
    assert!(many_found.unreached.is_empty(), "{many_found:?}");
    assert!(many_found.untaken.is_empty(), "{many_found:?}");
    assert!(many_found.refused.is_empty(), "{many_found:?}");
    assert!(!many_found.cut_short, "{many_found:?}");
}

#[test]
fn sibling_disambiguation_and_explicit_labels_avoid_collisions() {
    // Colliding unnamed siblings in sequences and parallel lists get
    // deterministic `-1`, `-2` suffixes (skipping taken names), anonymous
    // parallel branches get `1`, `2`, and cap resets stay scoped per call.
    let flat = loaded(
        r#"
use std: all

step(NAME) = $ echo "$NAME"
a = $ echo a
b = $ echo b
c = $ echo c
d = $ echo d
step-1 = $ echo literal-one

retry -> @ok | @fail(gave-up)
  try[2]: $ flaky
    @ok                         -> ^@ok
    @exhausted                  -> ^@fail(gave-up)
    @fail                       -> try

pipeline -> @ok | @fail(...)
  @fail as F                    -> ^F

  seq: all(a & b), all(c & d)
    @ok                         -> par-anon
  par-anon: all((a, b) & (c, d) & () & ())
    @ok                         -> par-dup
  par-dup: all(step(x) & step(y) & step-1)
    @ok                         -> labeled
  labeled: first: all(a & b), second: all(c & d)
    @ok                         -> labeled-par
  labeled-par: all(frontend: (a, b) & backend: (a, b))
    @ok                         -> retries
  retries[2]: retry, retry
    @ok                         -> ^@ok
    @exhausted                  -> ^@fail(all-failed)
    @fail                       -> retries
"#,
        "pipeline",
        &[],
    );
    assert!(flat.check().is_empty());

    // Unnamed sequences disambiguate to `all-1` and `all-2`.
    assert!(flat.states().contains_key("seq/all-1"));
    assert!(flat.states().contains_key("seq/all-2"));
    // Explicit labels name their states directly.
    assert!(flat.states().contains_key("labeled/first"));
    assert!(flat.states().contains_key("labeled/second"));
    // Anonymous parallel branches get `1`, `2`, `3`, `4`.
    let Does::Parallel(anon_branches) = &flat.states()["par-anon/all/run"].does else {
        panic!("parallel")
    };
    let anon_names: Vec<&str> = anon_branches.iter().map(|b| b.flat.start_state()).collect();
    assert_eq!(
        anon_names,
        [
            "par-anon/all/run/1/a",
            "par-anon/all/run/2/c",
            "par-anon/all/run/3",
            "par-anon/all/run/4",
        ]
    );
    // Colliding unnamed `step` skips already-taken `step-1` -> `step-2`, `step-3`.
    let Does::Parallel(dup_branches) = &flat.states()["par-dup/all/run"].does else {
        panic!("parallel")
    };
    let dup_names: Vec<&str> = dup_branches.iter().map(|b| b.flat.start_state()).collect();
    assert_eq!(
        dup_names,
        [
            "par-dup/all/run/step-2",
            "par-dup/all/run/step-3",
            "par-dup/all/run/step-1",
        ]
    );
    // Explicit labels inside parallel branches keep exact names.
    let Does::Parallel(labeled_branches) = &flat.states()["labeled-par/all/run"].does else {
        panic!("parallel")
    };
    let labeled_starts: Vec<&str> = labeled_branches
        .iter()
        .map(|b| b.flat.start_state())
        .collect();
    assert_eq!(
        labeled_starts,
        [
            "labeled-par/all/run/frontend/a",
            "labeled-par/all/run/backend/a",
        ]
    );

    // Stepping `retries` verifies independent per-call visit counters and
    // cap resets on `retries/retry-1` and `retries/retry-2`.
    let mut pos = flat.start().unwrap();
    // Skip straight through seq..labeled-par by stepping every pending task with @ok.
    loop {
        match flat.at(&pos) {
            At::End(_, _) => panic!("ended before retries"),
            At::Pending(tasks) => {
                if tasks[0].state.starts_with("retries/") {
                    break;
                }
                for task in tasks {
                    pos = flat.next(&pos, &task.state, &Val::ok()).unwrap();
                }
            }
            _ => panic!("unexpected At variant"),
        }
    }
    // First retry fails once, succeeds on 2nd try; second retry fails twice -> @exhausted -> loops `retries`.
    let At::Pending(tasks) = flat.at(&pos) else {
        panic!("pending")
    };
    assert_eq!(tasks[0].state, "retries/retry-1/try");
    pos = flat
        .next(&pos, "retries/retry-1/try", &Val::fail())
        .unwrap();
    pos = flat.next(&pos, "retries/retry-1/try", &Val::ok()).unwrap();
    let At::Pending(tasks) = flat.at(&pos) else {
        panic!("pending")
    };
    assert_eq!(tasks[0].state, "retries/retry-2/try");
    pos = flat
        .next(&pos, "retries/retry-2/try", &Val::fail())
        .unwrap();
    pos = flat
        .next(&pos, "retries/retry-2/try", &Val::fail())
        .unwrap();
    // Second retry exhausted -> retries loops back to retries/retry-1/try with fresh visits (entry == 1).
    let At::Pending(tasks) = flat.at(&pos) else {
        panic!("pending")
    };
    assert_eq!(tasks[0].state, "retries/retry-1/try");
    assert_eq!(tasks[0].entry, 1);

    // Duplicate explicit labels in a sequence or parallel list are refused,
    // and labeling a bare `&` list is refused.
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("language")
        .join(format!("label-refusals-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let dup_seq = dir.join("dup-seq.machine");
    fs::write(
        &dup_seq,
        "a = $ true\nb = $ true\nc = $ true\nd = $ true\np = one: (a, b), one: (c, d)\n",
    )
    .unwrap();
    let wrong = Program::load(&dup_seq, &[])
        .unwrap()
        .flatten(Some("p"), &BTreeMap::new())
        .unwrap_err();
    assert!(
        wrong
            .0
            .iter()
            .any(|d| d.message.contains("two steps are labeled `one`")),
        "{:?}",
        wrong.0
    );

    let side_lbl = dir.join("side-label.machine");
    fs::write(
        &side_lbl,
        "use std: all\na = $ true\nb = $ true\np = all(both: (a & b))\n",
    )
    .unwrap();
    let wrong = Program::load(&side_lbl, &[])
        .unwrap()
        .flatten(Some("p"), &BTreeMap::new())
        .unwrap_err();
    assert!(
        wrong.0.iter().any(|d| d
            .message
            .contains("a label cannot be placed on a list side by side")),
        "{:?}",
        wrong.0
    );
}

#[test]
fn static_dags_schedule_prune_types_explore_and_draw_correctly() {
    // 1. N-shaped DAG (not series-parallel): `d` starts as soon as `b` ends
    // `@ok` while `a` is still running, whereas `c` waits for both `a` and `b`.
    // Also verify `all(dag)` never leaks `@blocked` into the caller's arms.
    let flat = loaded(
        r#"
use std: all

a -> @ok | @fail(a-err)
  run: $ echo a
    @ok                         -> ^@ok
    @fail                       -> ^@fail(a-err)

b -> @ok | @fail(b-err)
  run: $ echo b
    @ok                         -> ^@ok
    @fail                       -> ^@fail(b-err)

c -> @ok | @fail(c-err)
  run: $ echo c
    @ok                         -> ^@ok
    @fail                       -> ^@fail(c-err)

d -> @ok | @fail(d-err)
  run: $ echo d
    @ok                         -> ^@ok
    @fail                       -> ^@fail(d-err)

top -> @ok | @fail(a-err) | @fail(b-err) | @fail(c-err) | @fail(d-err)
  run: all(a & b & c < (a, b) & d < b)
    @ok                         -> ^@ok
    @fail(a-err)                -> ^@fail(a-err)
    @fail(b-err)                -> ^@fail(b-err)
    @fail(c-err)                -> ^@fail(c-err)
    @fail(d-err)                -> ^@fail(d-err)
"#,
        "top",
        &[],
    );
    assert!(flat.check().is_empty());

    // Step through the N-graph happy path where `b` finishes before `a`:
    // `d` must become active immediately in parallel with `a` while `c` waits.
    let mut pos = flat.start().unwrap();
    let active = |p: &machine::Position| -> Vec<String> {
        let At::Pending(tasks) = flat.at(p) else {
            panic!("expected pending")
        };
        tasks.into_iter().map(|t| t.state).collect()
    };
    assert_eq!(active(&pos), ["run/all/run/a/run", "run/all/run/b/run"]);
    pos = flat.next(&pos, "run/all/run/b/run", &Val::ok()).unwrap();
    assert_eq!(active(&pos), ["run/all/run/a/run", "run/all/run/d/run"]);
    // Mid-run Position round-trips through JSON with Pending/Active states.
    let saved = serde_json::to_string(&pos).unwrap();
    let resumed: machine::Position = serde_json::from_str(&saved).unwrap();
    assert_eq!(resumed, pos);
    pos = flat
        .next(&resumed, "run/all/run/a/run", &Val::ok())
        .unwrap();
    assert_eq!(active(&pos), ["run/all/run/c/run", "run/all/run/d/run"]);
    pos = flat.next(&pos, "run/all/run/d/run", &Val::ok()).unwrap();
    assert_eq!(active(&pos), ["run/all/run/c/run"]);
    pos = flat.next(&pos, "run/all/run/c/run", &Val::ok()).unwrap();
    assert_eq!(flat.at(&pos), At::End("^@ok", &Val::ok()));

    // Failure path: `b` fails while `a` is still running -> `c` and `d` block
    // immediately (never start), `a` finishes cleanly, `all` returns `@fail(b-err)`.
    let mut pos = flat.start().unwrap();
    pos = flat.next(&pos, "run/all/run/b/run", &Val::fail()).unwrap();
    assert_eq!(active(&pos), ["run/all/run/a/run"]);
    pos = flat.next(&pos, "run/all/run/a/run", &Val::ok()).unwrap();
    assert_eq!(
        flat.at(&pos),
        At::End(
            "^@fail(b-err)",
            &Val::outcome(Head::Fail, vec![Val::Text("b-err".into())])
        )
    );

    // Explore reaches every branch's failure and `@ok` with no unreached/untaken/refused.
    let found = flat.explore();
    for end in [
        "^@ok",
        "^@fail(a-err)",
        "^@fail(b-err)",
        "^@fail(c-err)",
        "^@fail(d-err)",
    ] {
        assert!(found.ends.contains_key(end), "missing {end}: {found:?}");
    }
    assert!(found.unreached.is_empty(), "{found:?}");
    assert!(found.untaken.is_empty(), "{found:?}");
    assert!(found.refused.is_empty(), "{found:?}");

    // DOT graph includes `compound=true` and dotted `@ok` dependency edges.
    let dot = flat.graph();
    assert!(dot.contains("compound=true"), "{dot}");
    assert!(dot.contains("style=dotted label=\"@ok\""), "{dot}");

    // JSON for plain `a & b` omits `after`, while DAG emits structured `BranchDep`.
    let flat_json = serde_json::to_string(&flat).unwrap();
    assert!(
        flat_json.contains("\"after\":{\"all\":[{\"on\":{\"branch\":0}},{\"on\":{\"branch\":1}}]}"),
        "{flat_json}"
    );
    let plain = loaded(
        "use std: all\na = $ true\nb = $ true\ntop = all(a & b)\n",
        "top",
        &[],
    );
    let plain_json = serde_json::to_string(&plain).unwrap();
    assert!(!plain_json.contains("\"after\""), "{plain_json}");
    assert!(!plain.graph().contains("compound=true"));

    // 2. Positional DAG arms: exact exhaustiveness & reachability via row pruning.
    let positional = loaded(
        r#"
a = $ echo a
b = $ echo b

top -> @ok | @fail(a-failed) | @fail(b-failed)
  run: a & b < a
    [@ok, @ok]                  -> ^@ok
    [@ok, @fail]                -> ^@fail(b-failed)
    [@fail, @blocked]           -> ^@fail(a-failed)
"#,
        "top",
        &[],
    );
    assert!(positional.check().is_empty());
    let found = positional.explore();
    assert!(found.ends.contains_key("^@ok"), "{found:?}");
    assert!(found.ends.contains_key("^@fail(a-failed)"), "{found:?}");
    assert!(found.ends.contains_key("^@fail(b-failed)"), "{found:?}");
    assert!(found.unreached.is_empty(), "{found:?}");
    assert!(found.untaken.is_empty(), "{found:?}");
    assert!(found.refused.is_empty(), "{found:?}");

    // 3. Semantic refusals for malformed DAGs and impossible positional arms.
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("language")
        .join(format!("dag-refusals-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let cases = [
        (
            "forward.machine",
            "use std: all\na = $ true\nb = $ true\ntop = all(b < a & a)\n",
            "must appear earlier in the list",
        ),
        (
            "self.machine",
            "use std: all\na = $ true\nb = $ true\ntop = all(a < a & b)\n",
            "cannot depend on itself",
        ),
        (
            "unknown.machine",
            "use std: all\na = $ true\nb = $ true\ntop = all(a & b < ghost)\n",
            "no earlier branch named `ghost`",
        ),
        (
            "dup-dep.machine",
            "use std: all\na = $ true\nb = $ true\ntop = all(a & b < (a, a))\n",
            "`a` is listed twice after `<`",
        ),
        (
            "ambiguous.machine",
            "use std: all\nstep(X) = $ echo \"$X\"\ndone = $ true\ntop = all(step(a) & step(b) & done < step)\n",
            "`step` matches more than one earlier branch",
        ),
        (
            "outside-side.machine",
            "a = $ true\nb = $ true\ntop = a < b\n",
            "dependencies with `<` can only appear on branches of a `&` list",
        ),
        (
            "never-ok.machine",
            "use std: all\nfail-only -> @fail\n  run: $ false\n    @ -> ^@fail\nb = $ true\ntop = all(fail-only & b < fail-only)\n",
            "can never start because `fail-only` never ends with `@ok`",
        ),
        (
            "impossible-arm.machine",
            "a = $ true\nb = $ true\ntop -> @ok | @fail\n  run: a & b < a\n    [@ok, @blocked] -> ^@fail\n    [*] -> ^@ok\n",
            "can never match",
        ),
    ];
    for (file, src, expected) in cases {
        let path = dir.join(file);
        fs::write(&path, src).unwrap();
        let wrong = Program::load(&path, &[])
            .unwrap()
            .flatten(Some("top"), &BTreeMap::new())
            .unwrap_err();
        assert!(
            wrong.0.iter().any(|d| d.message.contains(expected)),
            "{file}: expected `{expected}`, got {:?}",
            wrong.0
        );
    }
}

#[test]
fn library_check_all_typed_data_json_negative_numbers_and_record_args() {
    // 1. `Program::check_all` checks every top-level machine and type in a
    // standalone library file (including `std.machine`, multi-machine files,
    // and type-only files with cyclic types).
    let std_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/std.machine");
    let std_prog = Program::load(&std_path, &[]).unwrap();
    assert!(std_prog.check_all(&BTreeMap::new()).is_empty());

    let lib_path = fixture().join("factory/lib/github.machine");
    let lib_prog = Program::load(&lib_path, &[]).unwrap();
    assert!(lib_prog.check_all(&BTreeMap::new()).is_empty());

    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("language")
        .join(format!("check-all-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    // Multi-machine library where the second machine has an unbounded loop.
    let bad_lib = dir.join("bad-lib.machine");
    fs::write(
        &bad_lib,
        r#"
good = $ true

bad -> @ok
  spin: $ true
    @ok                         -> spin
    @fail                       -> ^@ok
"#,
    )
    .unwrap();
    let errs = Program::load(&bad_lib, &[])
        .unwrap()
        .check_all(&BTreeMap::new());
    assert!(
        errs.iter()
            .any(|d| d.message.contains("can go round for ever")),
        "{errs:?}"
    );

    // Type-only library file catches cyclic type definitions.
    let bad_types = dir.join("bad-types.machine");
    fs::write(&bad_types, "type Loop = (next: Loop)\n").unwrap();
    let errs = Program::load(&bad_types, &[])
        .unwrap()
        .check_all(&BTreeMap::new());
    assert!(
        errs.iter().any(|d| d.message.contains("refers to itself")),
        "{errs:?}"
    );

    // 2. Standalone `"{{EXPR}}"` inside `Work::Data` / `Wait` emits native JSON
    // types (number, array, plain record object), while embedded `"PR #{{N}}"`
    // stays a string, negative literals work, and record/list entry args are
    // validated and converted via `Reading`.
    let data_file = dir.join("data.machine");
    fs::write(
        &data_file,
        r#"
type Pr = (number: Number, url: Text)

send(PR: Pr, TAGS: [Text], DELTA: Number = -3) -> @ok
  work: {
      "pr": "{{PR}}",
      "num": "{{PR.number}}",
      "tags": "{{TAGS}}",
      "delta": "{{DELTA}}",
      "title": "PR #{{PR.number}} ({{DELTA}})"
    }
    @ok                         -> ask
    *                           -> ask
  ask: ? {"pr": "{{PR}}", "count": "{{DELTA}}"}
    *                           -> ^@ok
"#,
    )
    .unwrap();
    let prog = Program::load(&data_file, &[]).unwrap();
    let args = BTreeMap::from([
        (
            "PR".to_owned(),
            Val::Text(r#"{"number": 42, "url": "https://example.test/42"}"#.into()),
        ),
        (
            "TAGS".to_owned(),
            Val::List(vec![Val::Text("ci".into()), Val::Text("release".into())]),
        ),
    ]);
    let flat = prog.flatten(Some("send"), &args).unwrap();
    assert!(flat.check().is_empty());
    let mut pos = flat.start().unwrap();
    let At::Pending(tasks) = flat.at(&pos) else {
        panic!("pending")
    };
    assert_eq!(
        tasks[0].doing,
        Doing::Data(serde_json::json!({
            "pr": {"number": 42, "url": "https://example.test/42"},
            "num": 42,
            "tags": ["ci", "release"],
            "delta": -3,
            "title": "PR #42 (-3)",
        }))
    );
    pos = flat.next(&pos, "work", &Val::ok()).unwrap();
    let At::Pending(tasks) = flat.at(&pos) else {
        panic!("pending wait")
    };
    assert_eq!(
        tasks[0].doing,
        Doing::Wait {
            about: serde_json::json!({
                "pr": {"number": 42, "url": "https://example.test/42"},
                "count": -3,
            }),
            limit: None,
            answers: Vec::new(),
        }
    );

    // Invalid record field type in entry argument is refused.
    let bad_args = BTreeMap::from([
        (
            "PR".to_owned(),
            Val::Text(r#"{"number": "nope", "url": "https://example.test/42"}"#.into()),
        ),
        ("TAGS".to_owned(), Val::List(vec![Val::Text("ci".into())])),
    ]);
    assert!(prog.flatten(Some("send"), &bad_args).is_err());
}

#[test]
fn work_step_timeouts_and_variable_limits() {
    // 1. Literal and variable limits on work states and waits resolve into
    // Step.limit / Task.limit, render in DOT, add `@timeout` to exploration,
    // and accept both bare duration defaults (`10m`) and quoted strings.
    let flat = loaded(
        r#"
flow(LIMIT = 2m, WAIT_LIMIT = "45s") -> @ok | @fail(timed-out) | @fail(...)
  @fail as F                    -> ^F

  first[2] LIMIT: $ run-first
    @ok                         -> second
    @timeout                    -> first
    @exhausted                  -> ^@fail(exhausted)
  second 500ms: ["run-second"]
    @ok                         -> ask
    @timeout                    -> ^@fail(timed-out)
  ask: ? "Ship?" WAIT_LIMIT
    @ok(yes)                    -> ^@ok
    @ok                         -> ^@fail(declined)
    @timeout                    -> ^@fail(timed-out)
"#,
        "flow",
        &[],
    );
    assert!(flat.check().is_empty());
    assert_eq!(flat.states()["first"].limit, Some(Duration::from_secs(120)));
    assert_eq!(
        flat.states()["second"].limit,
        Some(Duration::from_millis(500))
    );
    let pos = flat.start().unwrap();
    let At::Pending(tasks) = flat.at(&pos) else {
        panic!("pending")
    };
    assert_eq!(tasks[0].limit, Some(Duration::from_secs(120)));
    let pos = flat.next(&pos, "first", &command("", 0, "")).unwrap();
    let At::Pending(tasks) = flat.at(&pos) else {
        panic!("pending second")
    };
    assert_eq!(tasks[0].limit, Some(Duration::from_millis(500)));
    let pos = flat.next(&pos, "second", &command("", 0, "")).unwrap();
    let At::Pending(tasks) = flat.at(&pos) else {
        panic!("pending ask")
    };
    assert_eq!(tasks[0].limit, Some(Duration::from_secs(45)));
    assert!(matches!(
        tasks[0].doing,
        Doing::Wait {
            limit: Some(d),
            ..
        } if d == Duration::from_secs(45)
    ));
    let dot = flat.graph();
    assert!(dot.contains("limit 2m"), "{dot}");
    assert!(dot.contains("limit 500ms"), "{dot}");
    assert!(dot.contains("limit 45s"), "{dot}");
    let found = flat.explore();
    assert!(found.ends.contains_key("^@fail(timed-out)"), "{found:?}");
    assert!(found.unreached.is_empty(), "{found:?}");
    assert!(found.untaken.is_empty(), "{found:?}");

    // 2. Entry arg overrides variable duration limit; missing limit parameter
    // stays checkable via `check_all` / `check` and is refused by `check_runnable`.
    let overridden = loaded(
        r#"
work(TIMEOUT) -> @ok | @fail(slow) | @fail(...)
  run TIMEOUT: $ true
    @ok                         -> ^@ok
    @timeout                    -> ^@fail(slow)
    @fail as F                  -> ^F
"#,
        "work",
        &[("TIMEOUT", Val::Text("7s".into()))],
    );
    assert_eq!(
        overridden.states()["run"].limit,
        Some(Duration::from_secs(7))
    );
    assert!(overridden.check_runnable().is_ok());

    let module = machine::parse(
        r#"
work(TIMEOUT) -> @ok | @fail(slow) | @fail(...)
  run TIMEOUT: $ true
    @ok                         -> ^@ok
    @timeout                    -> ^@fail(slow)
    @fail as F                  -> ^F
"#,
    )
    .unwrap();
    let prog = Program::of(module, &BTreeMap::new()).unwrap();
    let diags = prog.check_all(&BTreeMap::new());
    assert!(diags.is_empty(), "{diags:?}");
    let flat_missing = prog.flatten(Some("work"), &BTreeMap::new()).unwrap();
    assert!(flat_missing.check().is_empty());
    assert_eq!(
        flat_missing.check_runnable(),
        Err(Stopped::Missing {
            state: "run".into(),
            value: "TIMEOUT".into(),
        })
    );

    // 3. Static refusals for work and wait limits.
    let refuse = |src: &str, needle: &str| {
        let module = machine::parse(src).unwrap();
        let err = Program::of(module, &BTreeMap::new())
            .unwrap()
            .flatten(Some("m"), &BTreeMap::new())
            .unwrap_err();
        assert!(
            err.0.iter().any(|d| d.message.contains(needle)),
            "expected `{needle}` in {err}"
        );
    };

    // Unhandled `@timeout` on a timed work state.
    refuse(
        r#"
m -> @ok | @fail(...)
  run 5s: $ true
    @ok                         -> ^@ok
    @fail as F                  -> ^F
"#,
        "route it by name",
    );
    // Zero literal duration.
    refuse(
        r#"
m -> @ok | @fail(...)
  run 0s: $ true
    @ok                         -> ^@ok
    @timeout                    -> ^@fail(slow)
    @fail as F                  -> ^F
"#,
        "greater than zero",
    );
    // Zero variable duration.
    refuse(
        r#"
m(T = 0s) -> @ok | @fail(...)
  run T: $ true
    @ok                         -> ^@ok
    @timeout                    -> ^@fail(slow)
    @fail as F                  -> ^F
"#,
        "greater than zero",
    );
    // Invalid duration string in variable.
    refuse(
        r#"
m(T = "soon") -> @ok | @fail(...)
  run T: $ true
    @ok                         -> ^@ok
    @timeout                    -> ^@fail(slow)
    @fail as F                  -> ^F
"#,
        "not a length of time",
    );
    // Non-text machine parameter as limit.
    refuse(
        r#"
m(T: Number = 5) -> @ok | @fail(...)
  run T: $ true
    @ok                         -> ^@ok
    @timeout                    -> ^@fail(slow)
    @fail as F                  -> ^F
"#,
        "is a length of time",
    );
    // State parameter as limit (only known at runtime).
    refuse(
        r#"
m -> @ok | @fail(...)
  first: $ echo 5s
    @ok(T, *)                   -> second(T)
    @fail as F                  -> ^F
  second(T) T: $ true
    @ok                         -> ^@ok
    @timeout                    -> ^@fail(slow)
    @fail as F                  -> ^F
"#,
        "parameter of its machine",
    );
    // State header limit on a Wait state.
    refuse(
        r#"
m -> @ok | @fail
  ask 5s: ? "Ready?"
    @ok                         -> ^@ok
    @fail                       -> ^@fail
"#,
        "after `? …`, not on the state header",
    );
    // State header limit on a call / parallel step.
    refuse(
        r#"
step = $ true

m -> @ok | @fail(...)
  run 5s: step
    @ok                         -> ^@ok
    @fail as F                  -> ^F
"#,
        "applies to work states",
    );
}

#[test]
fn early_exit_arms_fail_fast_and_race() {
    // 1. `std: fail-fast` exits immediately when any branch fails (even a
    // later branch while an earlier branch is still pending), and falls
    // through to normal `[...] as OKS` when all branches succeed.
    let ff = loaded(
        r#"
use std: fail-fast

a -> @ok(a) | @fail(a)
  step: $ true
    @ok                         -> ^@ok(a)
    @fail                       -> ^@fail(a)

b -> @ok(b) | @fail(b)
  step: $ true
    @ok                         -> ^@ok(b)
    @fail                       -> ^@fail(b)

top -> @ok | @fail(a) | @fail(b)
  run: fail-fast(a & b)
    @ok                         -> ^@ok
    @fail(a)                    -> ^@fail(a)
    @fail(b)                    -> ^@fail(b)
"#,
        "top",
        &[],
    );
    assert!(ff.check().is_empty());
    let start = ff.start().unwrap();
    let At::Pending(tasks) = ff.at(&start) else {
        panic!("pending")
    };
    assert_eq!(tasks.len(), 2);
    // Second branch (`b`) fails while `a` is still running -> immediate exit!
    let pos = ff
        .next(&start, "run/fail-fast/run/b/step", &command("", 1, ""))
        .unwrap();
    assert_eq!(
        ff.at(&pos),
        At::End(
            "^@fail(b)",
            &Val::outcome(Head::Fail, vec![Val::Text("b".into())])
        )
    );
    // Both succeed -> normal `[...] as OKS` arm fires.
    let pos = ff
        .next(&start, "run/fail-fast/run/a/step", &command("", 0, ""))
        .unwrap();
    assert!(matches!(ff.at(&pos), At::Pending(ref t) if t.len() == 1));
    let pos = ff
        .next(&pos, "run/fail-fast/run/b/step", &command("", 0, ""))
        .unwrap();
    assert_eq!(ff.at(&pos), At::End("^@ok", &Val::ok()));
    // `explore()` reaches BOTH `^@fail(a)` and `^@fail(b)` plus `^@ok`.
    let found = ff.explore();
    assert!(found.ends.contains_key("^@ok"), "{found:?}");
    assert!(found.ends.contains_key("^@fail(a)"), "{found:?}");
    assert!(found.ends.contains_key("^@fail(b)"), "{found:?}");
    assert!(found.unreached.is_empty(), "{found:?}");
    assert!(found.untaken.is_empty(), "{found:?}");

    // 2. `std: race` exits immediately on first `@ok`, including on `Flat::start`
    // when one branch is immediate `()` (which also specializes `race` to `@ok` only).
    let race_unit = loaded(
        r#"
use std: race

slow = $ sleep 10

top -> @ok(...)
  run: race(slow & ())
    @ok as W                    -> ^W
"#,
        "top",
        &[],
    );
    assert!(race_unit.check().is_empty());
    let pos = race_unit.start().unwrap();
    assert_eq!(race_unit.at(&pos), At::End("^W", &Val::ok()));

    let race_two = loaded(
        r#"
use std: race

a -> @ok(a) | @fail(a)
  step: $ true
    @ok                         -> ^@ok(a)
    @fail                       -> ^@fail(a)

b -> @ok(b) | @fail(b)
  step: $ true
    @ok                         -> ^@ok(b)
    @fail                       -> ^@fail(b)

top -> @ok(a) | @ok(b) | @fail(none)
  run: race(a & b)
    @ok(a)                      -> ^@ok(a)
    @ok(b)                      -> ^@ok(b)
    @fail                       -> ^@fail(none)
"#,
        "top",
        &[],
    );
    let start = race_two.start().unwrap();
    let pos = race_two
        .next(&start, "run/race/run/b/step", &command("", 0, ""))
        .unwrap();
    assert_eq!(
        race_two.at(&pos),
        At::End(
            "^@ok(b)",
            &Val::outcome(Head::Ok, vec![Val::Text("b".into())])
        )
    );
    let found = race_two.explore();
    assert!(found.ends.contains_key("^@ok(a)"), "{found:?}");
    assert!(found.ends.contains_key("^@ok(b)"), "{found:?}");
    assert!(found.ends.contains_key("^@fail(none)"), "{found:?}");
    assert!(found.unreached.is_empty(), "{found:?}");
    assert!(found.untaken.is_empty(), "{found:?}");

    // 3. `fail-fast` on a static DAG returns the root failure (never `@blocked`),
    // and its specialized return type excludes `@blocked`.
    let dag_ff = loaded(
        r#"
use std: fail-fast

a -> @ok | @fail(a)
  step: $ true
    @ok                         -> ^@ok
    @fail                       -> ^@fail(a)

b -> @ok | @fail(b)
  step: $ true
    @ok                         -> ^@ok
    @fail                       -> ^@fail(b)

c -> @ok | @fail(c)
  step: $ true
    @ok                         -> ^@ok
    @fail                       -> ^@fail(c)

top -> @ok | @fail(a) | @fail(b) | @fail(c)
  run: fail-fast(a & b < a & c)
    @ok                         -> ^@ok
    @fail(a)                    -> ^@fail(a)
    @fail(b)                    -> ^@fail(b)
    @fail(c)                    -> ^@fail(c)
"#,
        "top",
        &[],
    );
    assert!(dag_ff.check().is_empty());
    let start = dag_ff.start().unwrap();
    // `a` fails while `c` is still running: `b` becomes `@blocked`, and
    // topological left-to-right scanning returns `a`'s root failure `@fail(a)`.
    let pos = dag_ff
        .next(&start, "run/fail-fast/run/a/step", &command("", 1, ""))
        .unwrap();
    assert_eq!(
        dag_ff.at(&pos),
        At::End(
            "^@fail(a)",
            &Val::outcome(Head::Fail, vec![Val::Text("a".into())])
        )
    );

    // 4. Multiple early arms: even when branch 0 always fails with `@fail(a)`,
    // a second early arm for `@fail(b)` remains reachable because branch 1 can
    // finish first at runtime, whereas a shadowed early arm is still refused.
    let multi_early = loaded(
        r#"
always-a -> @fail(a)
  step: $ false
    @                           -> ^@fail(a)

maybe-b -> @ok | @fail(b)
  step: $ true
    @ok                         -> ^@ok
    @fail                       -> ^@fail(b)

top -> @fail(a) | @fail(b)
  run: always-a & maybe-b
    ![..., @fail(a), ...]       -> ^@fail(a)
    ![..., @fail(b), ...]       -> ^@fail(b)
"#,
        "top",
        &[],
    );
    assert!(multi_early.check().is_empty());
    let start = multi_early.start().unwrap();
    let pos = multi_early
        .next(&start, "run/maybe-b/step", &command("", 1, ""))
        .unwrap();
    assert_eq!(
        multi_early.at(&pos),
        At::End(
            "^@fail(b)",
            &Val::outcome(Head::Fail, vec![Val::Text("b".into())])
        )
    );

    // 5. Static refusals for invalid `!` early arms.
    let refuse = |src: &str, needle: &str| {
        let module = machine::parse(src).unwrap();
        let err = Program::of(module, &BTreeMap::new())
            .unwrap()
            .flatten(Some("top"), &BTreeMap::new())
            .unwrap_err();
        assert!(
            err.0.iter().any(|d| d.message.contains(needle)),
            "expected `{needle}` in {err}"
        );
    };

    // `!` on a non-parallel state.
    refuse(
        r#"
top -> @ok | @fail(...)
  run: $ true
    !@fail as F                 -> ^F
    @ok                         -> ^@ok
"#,
        "only appear on a parallel state",
    );
    // `!` as a shared arm.
    refuse(
        r#"
a = $ true
b = $ true

top -> @ok | @fail(...)
  ![..., @fail as F, ...]       -> ^F

  run: a & b
    [...]                       -> ^@ok
"#,
        "not as shared arms",
    );
    // `!` after a normal arm.
    refuse(
        r#"
a = $ true
b = $ true

top -> @ok | @fail(...)
  run: a & b
    [@ok, @ok]                  -> ^@ok
    ![..., @fail as F, ...]     -> ^F
"#,
        "must appear before normal arms",
    );
    // `!` with a non-list pattern.
    refuse(
        r#"
a = $ true
b = $ true

top -> @ok | @fail(...)
  run: a & b
    !*                          -> ^@ok
"#,
        "must match a list pattern",
    );
    // `!` binding the whole list with `as`.
    refuse(
        r#"
a = $ true
b = $ true

top -> @ok(...) | @fail(...)
  run: a & b
    ![..., @fail, ...] as ALL   -> ^@ok(ALL)
    [...]                       -> ^@ok
"#,
        "cannot bind the whole list",
    );
    // `!` matching an all-unfinished tuple (`![...]`).
    refuse(
        r#"
a = $ true
b = $ true

top -> @ok
  run: a & b
    ![...]                      -> ^@ok
"#,
        "at least one finished branch",
    );
    // `!` ending with bare `^`.
    refuse(
        r#"
a = $ true
b = $ true

top -> [@ok(...) | @fail(...)]
  run: a & b
    ![..., @fail, ...]          -> ^
    [...]                       -> ^
"#,
        "must name the outcome it ends with",
    );
    // Shadowed early arm.
    refuse(
        r#"
a = $ true
b = $ true

top -> @ok | @fail(...)
  run: a & b
    ![..., @fail as F, ...]     -> ^F
    ![..., @fail(1, ...), ...]  -> ^@fail(one)
    [...]                       -> ^@ok
"#,
        "can never match",
    );
}

#[test]
fn outcome_polymorphism_and_std_combinators() {
    // 1. Standalone `check_all` on `src/std.machine` itself passes with zero diagnostics.
    let std_module = machine::parse(include_str!("../src/std.machine")).unwrap();
    let std_program = Program::of(std_module, &BTreeMap::new()).unwrap();
    let std_diags = std_program.check_all(&BTreeMap::new());
    assert!(
        std_diags.is_empty(),
        "std.machine diagnostics: {std_diags:?}"
    );

    // 2. `std: retry` retries on `@fail` up to `RETRIES` times, preserves custom
    // non-`@fail` outcomes immediately, and returns the exact last failure on exhaustion.
    let retry_flat = loaded(
        r#"
use std: retry

push -> @ok(Text) | @fail(Number, Text) | skipped
  upload: $ true
    @ok("skip", *)              -> ^skipped
    @ok(URL, *)                 -> ^@ok(URL)
    @fail(CODE, *, ERR)         -> ^@fail(CODE, ERR)

top -> @ok(Text) | @fail(Number, Text) | skipped
  run: retry(push, RETRIES = 2)
    @ok(URL)                    -> ^@ok(URL)
    skipped                     -> ^skipped
    @fail(CODE, ERR)            -> ^@fail(CODE, ERR)
"#,
        "top",
        &[],
    );
    assert!(retry_flat.check().is_empty());

    // Succeeds on 3rd attempt (1 initial try + 2 retries).
    let attempts = std::sync::atomic::AtomicUsize::new(0);
    let (out, visited) = ran(&retry_flat, |_, _, _| {
        let turn = attempts.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        if turn < 3 {
            command("transient", turn as i64, "")
        } else {
            command("", 0, "https://ok.test")
        }
    });
    assert_eq!(visited.len(), 3);
    assert_eq!(
        out,
        Val::outcome(Head::Ok, vec![Val::Text("https://ok.test".into())])
    );

    // Exhausts retries after 3 attempts (1 + 2 retries) and returns the last failure.
    let attempts = std::sync::atomic::AtomicUsize::new(0);
    let (out, visited) = ran(&retry_flat, |_, _, _| {
        let turn = attempts.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        command(&format!("err-{turn}"), 500 + turn as i64, "")
    });
    assert_eq!(visited.len(), 3);
    assert_eq!(
        out,
        Val::outcome(
            Head::Fail,
            vec![Val::Number(503), Val::Text("err-3".into())]
        )
    );

    // Custom non-`@fail` outcome exits immediately without retrying.
    let (out, visited) = ran(&retry_flat, |_, _, _| command("", 0, "skip"));
    assert_eq!(visited.len(), 1);
    assert_eq!(out, Val::outcome(Head::Named("skipped".into()), Vec::new()));

    // 3. `std: fallback` drops the first branch's `@fail` shapes from the result type,
    // and `std: with-cleanup` always runs cleanup and preserves the body's exact outcome.
    let composed = loaded(
        r#"
use std: fallback, with-cleanup

primary -> @ok(Text) | @fail(Number)
  fast: $ true
    @ok(OUT, *)                 -> ^@ok(OUT)
    @fail(CODE, *, *)           -> ^@fail(CODE)

secondary -> @ok(Text) | @fail(Text) | manual
  slow: $ true
    @ok("manual", *)            -> ^manual
    @ok(OUT, *)                 -> ^@ok(OUT)
    @fail(*, *, ERR)            -> ^@fail(ERR)

cleanup = $ true

top -> @ok(Text) | @fail(Text) | manual
  run: with-cleanup(fallback(primary, secondary), cleanup)
    @ok(OUT)                    -> ^@ok(OUT)
    manual                      -> ^manual
    @fail(ERR)                  -> ^@fail(ERR)
"#,
        "top",
        &[],
    );
    assert!(composed.check().is_empty());

    // Primary fails -> secondary returns `manual` -> cleanup STILL runs -> top ends `manual`.
    let (out, visited) = ran(&composed, |state, _, _| {
        if state.ends_with("/fast") {
            command("", 404, "")
        } else if state.ends_with("/slow") {
            command("", 0, "manual")
        } else {
            // Cleanup failing does not replace body's outcome.
            command("ignored", 1, "")
        }
    });
    assert_eq!(out, Val::outcome(Head::Named("manual".into()), Vec::new()));
    assert!(
        visited.iter().any(|(s, _)| s.ends_with("/cleanup")),
        "{visited:?}"
    );

    // Primary succeeds -> secondary never runs -> cleanup runs -> top ends `@ok(fast-ok)`.
    let (out, visited) = ran(&composed, |state, _, _| {
        if state.ends_with("/fast") {
            command("", 0, "fast-ok")
        } else {
            command("", 0, "")
        }
    });
    assert_eq!(
        out,
        Val::outcome(Head::Ok, vec![Val::Text("fast-ok".into())])
    );
    assert!(
        !visited.iter().any(|(s, _)| s.ends_with("/slow")),
        "{visited:?}"
    );
    assert!(
        visited.iter().any(|(s, _)| s.ends_with("/cleanup")),
        "{visited:?}"
    );

    // 4. Higher-order polymorphic composition: a user polymorphic machine calling
    // two other polymorphic machines (`with-cleanup` and `retry`) with its own `Out`.
    let nested_poly = loaded(
        r#"
use std: retry, with-cleanup

retry-clean<Out>(job: Out, cleanup: @ok(...) | @fail(...)) -> Out
  run: with-cleanup(retry(job, RETRIES = 1), cleanup)
    * as R                      -> ^R

work -> @ok(Number) | @fail(Text) | deferred
  step: $ true
    @ok("defer", *)             -> ^deferred
    @ok(*, *)                   -> ^@ok(42)
    @fail(*, *, ERR)            -> ^@fail(ERR)

teardown = $ true

top -> @ok(Number) | @fail(Text) | deferred
  run: retry-clean(work, teardown)
    @ok(N)                      -> ^@ok(N)
    deferred                    -> ^deferred
    @fail(ERR)                  -> ^@fail(ERR)
"#,
        "top",
        &[],
    );
    assert!(nested_poly.check().is_empty());
    let tries = std::sync::atomic::AtomicUsize::new(0);
    let (out, visited) = ran(&nested_poly, |state, _, _| {
        if state.ends_with("/teardown") {
            command("", 0, "")
        } else if tries.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
            command("boom", 1, "")
        } else {
            command("", 0, "ok")
        }
    });
    assert_eq!(
        visited.iter().filter(|(s, _)| s.ends_with("/step")).count(),
        2,
        "{visited:?}"
    );
    assert!(
        visited.iter().any(|(s, _)| s.ends_with("/teardown")),
        "{visited:?}"
    );
    assert_eq!(out, Val::outcome(Head::Ok, vec![Val::Number(42)]));

    // 5. Static refusals for polymorphism edge cases.
    let refuse = |src: &str, start: &str, needle: &str| {
        let module = machine::parse(src).unwrap();
        let err = Program::of(module, &BTreeMap::new())
            .unwrap()
            .flatten(Some(start), &BTreeMap::new())
            .unwrap_err();
        assert!(
            err.0.iter().any(|d| d.message.contains(needle)),
            "expected `{needle}` in {err}"
        );
    };

    // Passing a custom outcome to `all` violates `Ok: @ok(...) | Err: @fail(...)`.
    refuse(
        r#"
use std: all

weird -> @ok | manual
  run: $ true
    @ok                         -> ^@ok
    @fail                       -> ^manual

top -> @ok | @fail(...)
  run: all(weird & ())
    @ok                         -> ^@ok
    @fail as F                  -> ^F
"#,
        "top",
        "manual",
    );

    // Returning a concrete `@ok` where an arbitrary type parameter `Out` is promised.
    refuse(
        r#"
bad<Out>(job: Out) -> Out
  run: job
    *                           -> ^@ok
"#,
        "bad",
        "does not list",
    );

    // Narrowing return type from unbounded `Out` to `@ok`.
    refuse(
        r#"
bad<Out>(job: Out) -> @ok
  run: job
    * as R                      -> ^R
"#,
        "bad",
        "does not list",
    );

    // Dead arm matching `@fail` on a variable bounded by `@ok(...)`.
    refuse(
        r#"
bad<Ok: @ok(...)>(job: Ok) -> Ok
  run: job
    @ok as W                    -> ^W
    @fail                       -> ^@ok
"#,
        "bad",
        "can never match",
    );

    // Duplicate, shadowed, built-in, and unused type parameters.
    refuse(
        r#"
bad<Out, Out>(job: Out) -> Out
  run: job
    * as R                      -> ^R
"#,
        "bad",
        "already a type parameter",
    );
    refuse(
        r#"
bad<Text>(job: @ok) -> @ok
  run: job
    @ok                         -> ^@ok
"#,
        "bad",
        "built-in type",
    );
    refuse(
        r#"
type Foo = @ok

bad<Foo>(job: Foo) -> Foo
  run: job
    * as R                      -> ^R
"#,
        "bad",
        "already a type in this file",
    );
    refuse(
        r#"
bad<Unused>(job: @ok) -> @ok
  run: job
    @ok                         -> ^@ok
"#,
        "bad",
        "is never used",
    );

    // Parse refusals: empty `<>` and uppercase value name `<O>`.
    assert!(machine::parse("bad<>(job: @ok) -> @ok\n  run: job\n    @ok -> ^@ok\n").is_err());
    assert!(machine::parse("bad<O>(job: O) -> O\n  run: job\n    * as R -> ^R\n").is_err());
}

#[test]
fn modular_typecheck_is_linear_and_matches_flatten() {
    // 1. A 25-level binary call tree (`m0..m25`, 2^25 = 33.5M flat states)
    // checks in linear time via `Program::check_all` and `Program::check`.
    let mut src = String::from("use std: all\n\nm0 = $ true\n");
    for i in 1..=25 {
        src.push_str(&format!("m{i} = all(m{} & m{})\n", i - 1, i - 1));
    }
    let module = machine::parse(&src).unwrap();
    let program = Program::of(module, &BTreeMap::new()).unwrap();
    let started = std::time::Instant::now();
    assert!(program.check_all(&BTreeMap::new()).is_empty());
    assert!(program.check(Some("m25"), &BTreeMap::new()).is_empty());
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "modular check of 2^25 call tree took too long: {:?}",
        started.elapsed()
    );

    // 2. The full multi-file `tests/factory` fixture passes modular `check`
    // and `check_all` with zero diagnostics.
    let root = fixture();
    let entry = root.join("factory/factory.machine");
    let shared = root.join("shared");
    let factory = Program::load(&entry, &[shared]).unwrap();
    assert!(factory.check_all(&BTreeMap::new()).is_empty());
    assert!(factory.check(Some("factory"), &BTreeMap::new()).is_empty());

    // 3. Modular checking validates cap parameters without a default, cross-call
    // invalid caps/limits, duplicate labels inside `all`, impossible DAG deps,
    // and errors inside transitively imported library helpers.
    let unpassed_cap = machine::parse(
        r#"
loop-n(N: Number) -> @ok | @fail
  step[N]: $ true
    @ok                         -> ^@ok
    @exhausted                  -> ^@fail
    @fail                       -> step
"#,
    )
    .unwrap();
    let prog = Program::of(unpassed_cap, &BTreeMap::new()).unwrap();
    let diags = prog.check_all(&BTreeMap::new());
    assert!(diags.is_empty(), "{diags:?}");

    let check_refuse = |src: &str, mods: &[(&str, &str)], start: Option<&str>, needle: &str| {
        let entry = machine::parse(src).unwrap();
        let mut modules = BTreeMap::new();
        for (path, text) in mods {
            modules.insert(PathBuf::from(path), machine::parse(text).unwrap());
        }
        let program = Program::of(entry, &modules).unwrap();
        let diags = program.check(start, &BTreeMap::new());
        assert!(
            diags.iter().any(|d| d.message.contains(needle)),
            "expected `{needle}` in {diags:?}"
        );
    };

    // Invalid concrete cap (`0`) passed across a call boundary.
    check_refuse(
        r#"
use lib: loop-n

top = loop-n(0)
"#,
        &[(
            "lib.machine",
            r#"
loop-n(N: Number) -> @ok | @fail
  step[N]: $ true
    @ok                         -> ^@ok
    @exhausted                  -> ^@fail
    @fail                       -> step
"#,
        )],
        Some("top"),
        "a cap is a number from 1",
    );

    // Invalid concrete limit (`0s`) passed across a call boundary.
    check_refuse(
        r#"
use lib: timed

top = timed("0s")
"#,
        &[(
            "lib.machine",
            r#"
timed(LIMIT) -> @ok | @fail(...)
  run LIMIT: $ true
    @ok                         -> ^@ok
    @timeout                    -> ^@fail(slow)
    @fail as F                  -> ^F
"#,
        )],
        Some("top"),
        "greater than zero",
    );

    // Duplicate explicit labels inside `all(...)`.
    check_refuse(
        r#"
use std: all

a = $ true
b = $ true
top = all(one: a & one: b)
"#,
        &[],
        Some("top"),
        "two steps are labeled `one`",
    );

    // Impossible DAG dependency inside `all(...)`.
    check_refuse(
        r#"
use std: all

always-fail -> @fail(bad)
  run: $ true
    @                           -> ^@fail(bad)

b = $ true
top = all(always-fail & b < always-fail)
"#,
        &[],
        Some("top"),
        "can never start",
    );

    // Error inside a transitively called imported helper machine.
    check_refuse(
        r#"
use lib: broken

top = broken
"#,
        &[(
            "lib.machine",
            r#"
broken -> @ok
  run: $ true
    @ok                         -> ^@ok
"#,
        )],
        Some("top"),
        "no arm takes",
    );
}

#[test]
fn dynamic_fan_out_for_in_composes_explores_draws_and_refuses() {
    // 1. Runtime-discovered `[Target]` fan-out with `[]` empty-list arm,
    //    single-element, multi-element, and failure paths.
    let deploy_src = r#"
type Target = (name: Text, region: Text)

discover -> @ok([Target]) | @fail(Text)
  list: {"op": "discover"}
    @ok(TARGETS: [Target])      -> ^@ok(TARGETS)
    *                           -> ^@fail(discover)

deploy-one(RELEASE, TARGET: Target) -> @ok(Text) | @fail(Text)
  work: {"release": "{{RELEASE}}", "target": "{{TARGET.name}}", "region": "{{TARGET.region}}"}
    @ok                         -> ^@ok(TARGET.name)
    *                           -> ^@fail(TARGET.name)

rollout(RELEASE) -> @ok([@ok(Text)]) | no-targets | @fail(Text)
  find: discover
    @ok(TARGETS)                -> fan-out(TARGETS)
    @fail(WHY)                  -> ^@fail(WHY)
  fan-out(TARGETS: [Target]): deploy-one(RELEASE, T) for T in TARGETS
    []                          -> ^no-targets
    [..., @fail as F, ...]      -> ^F
    [...] as OKS                -> ^@ok(OKS)
"#;
    let flat = loaded(
        deploy_src,
        "rollout",
        &[("RELEASE", Val::Text("v2".into()))],
    );
    assert!(flat.check().is_empty());
    // Modular `Program::check` also passes cleanly.
    let prog = Program::of(machine::parse(deploy_src).unwrap(), &BTreeMap::new()).unwrap();
    let diags = prog.check_all(&BTreeMap::new());
    assert!(diags.is_empty(), "{diags:?}");
    assert!(
        prog.check(
            Some("rollout"),
            &BTreeMap::from([("RELEASE".into(), Val::Text("v2".into()))])
        )
        .is_empty()
    );

    // 1a. Empty list discovered at runtime -> `[]` arm -> `^no-targets`.
    let start = flat.start().unwrap();
    let empty = Val::outcome(Head::Ok, vec![Val::List(Vec::new())]);
    let pos = flat.next(&start, "find/discover/list", &empty).unwrap();
    assert_eq!(
        flat.at(&pos),
        At::End(
            "^no-targets",
            &Val::outcome(Head::Named("no-targets".into()), Vec::new())
        )
    );

    // 1b. Two targets discovered at runtime -> dynamic `fan-out/0/...` & `fan-out/1/...`.
    let target = |name: &str, region: &str| Val::Record {
        ty: "Target".into(),
        fields: BTreeMap::from([
            ("name".into(), Val::Text(name.into())),
            ("region".into(), Val::Text(region.into())),
        ]),
    };
    let two = Val::outcome(
        Head::Ok,
        vec![Val::List(vec![target("api", "us"), target("web", "eu")])],
    );
    let pos = flat.next(&start, "find/discover/list", &two).unwrap();
    let At::Pending(tasks) = flat.at(&pos) else {
        panic!("expected pending fan-out tasks");
    };
    assert_eq!(tasks.len(), 2);
    assert_eq!(tasks[0].state, "fan-out/0/deploy-one/work");
    assert_eq!(tasks[1].state, "fan-out/1/deploy-one/work");
    assert_eq!(
        tasks[0].doing,
        Doing::Data(serde_json::json!({"release": "v2", "target": "api", "region": "us"}))
    );
    assert_eq!(
        tasks[1].doing,
        Doing::Data(serde_json::json!({"release": "v2", "target": "web", "region": "eu"}))
    );
    // Out-of-order completion still yields outcomes in element order.
    let pos1 = flat
        .next(&pos, "fan-out/1/deploy-one/work", &Val::ok())
        .unwrap();
    let pos2 = flat
        .next(&pos1, "fan-out/0/deploy-one/work", &Val::ok())
        .unwrap();
    assert_eq!(
        flat.at(&pos2),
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
    // Element 1 fails -> `[..., @fail as F, ...]` returns `@fail("web")`.
    let pos_ok = flat
        .next(&pos, "fan-out/0/deploy-one/work", &Val::ok())
        .unwrap();
    let pos_fail = flat
        .next(
            &pos_ok,
            "fan-out/1/deploy-one/work",
            &Val::outcome(Head::Fail, Vec::new()),
        )
        .unwrap();
    assert_eq!(
        flat.at(&pos_fail),
        At::End(
            "^F",
            &Val::outcome(Head::Fail, vec![Val::Text("web".into())])
        )
    );

    // Explore reaches `^no-targets`, `^@ok(OKS)`, `^F`, and `^@fail(WHY)` finitely!
    let found = flat.explore();
    assert!(found.ends.contains_key("^no-targets"), "{found:?}");
    assert!(found.ends.contains_key("^@ok(OKS)"), "{found:?}");
    assert!(found.ends.contains_key("^F"), "{found:?}");
    assert!(found.ends.contains_key("^@fail(WHY)"), "{found:?}");
    assert!(found.unreached.is_empty(), "{found:?}");
    assert!(found.untaken.is_empty(), "{found:?}");
    assert!(found.refused.is_empty(), "{found:?}");
    assert!(!found.cut_short, "{found:?}");

    // DOT graph includes the dashed cluster for `for T in {{TARGETS}}`.
    let dot = flat.graph();
    assert!(dot.contains("for T in {{TARGETS}}: deploy-one"), "{dot}");

    // `shell_check` recurses into `Does::ForEach` bodies to catch `Work::Data`.
    let shell_err = flat.shell_check();
    assert!(
        shell_err.iter().any(|m| m.contains("deploy-one/work")),
        "{shell_err:?}"
    );

    // 2. Direct composition with `std: all`, `any`, `fail-fast`, `race`,
    //    `retry`, `fallback`, `with-cleanup`, plus empty-list behavior.
    let std_src = r#"
use std: all, any, fail-fast, race, retry, fallback, with-cleanup

check(ITEM) -> @ok(Text) | @fail(Text)
  work: {"item": "{{ITEM}}"}
    @ok                         -> ^@ok(ITEM)
    *                           -> ^@fail(ITEM)

backup -> @ok(Text) | @fail(Text)
  run: {"backup": true}
    @ok                         -> ^@ok(fallback)
    *                           -> ^@fail(backup)

clean = {"clean": true}

run-ff(TARGETS: [Text]) -> @ok([@ok(Text)]) | @fail(Text)
  run: fail-fast(check(T) for T in TARGETS)
    @ok(OKS)                    -> ^@ok(OKS)
    @fail(WHO)                  -> ^@fail(WHO)

run-race(MIRRORS: [Text]) -> @ok(Text) | @fail([@fail(Text)])
  run: race(check(M) for M in MIRRORS)
    @ok(WIN)                    -> ^@ok(WIN)
    @fail(ALL)                  -> ^@fail(ALL)

run-combo(TARGETS: [Text]) -> @ok([@ok(Text)]) | @ok(Text) | @fail(Text)
  run: with-cleanup(
      fallback(
        retry(fail-fast(check(T) for T in TARGETS), RETRIES = 1),
        backup
      ),
      clean
    )
    @ok(OKS: [@ok(Text)])       -> ^@ok(OKS)
    @ok(FB: Text)               -> ^@ok(FB)
    @fail(WHO)                  -> ^@fail(WHO)

run-all(TARGETS: [Text]) = all(check(T) for T in TARGETS)
run-any(TARGETS: [Text]) = any(check(T) for T in TARGETS)
"#;
    let std_prog = Program::of(machine::parse(std_src).unwrap(), &BTreeMap::new()).unwrap();
    let diags = std_prog.check_all(&BTreeMap::new());
    assert!(diags.is_empty(), "{diags:?}");

    // 2a. `fail-fast` exits early when element 1 fails while element 0 is still pending!
    let ff = std_prog
        .flatten(
            Some("run-ff"),
            &BTreeMap::from([(
                "TARGETS".into(),
                Val::List(vec![Val::Text("a".into()), Val::Text("b".into())]),
            )]),
        )
        .unwrap();
    let start = ff.start().unwrap();
    let At::Pending(tasks) = ff.at(&start) else {
        panic!("pending");
    };
    assert_eq!(tasks.len(), 2);
    let pos = ff
        .next(
            &start,
            "run/fail-fast/run/1/check/work",
            &Val::outcome(Head::Fail, Vec::new()),
        )
        .unwrap();
    assert_eq!(
        ff.at(&pos),
        At::End(
            "^@fail(WHO)",
            &Val::outcome(Head::Fail, vec![Val::Text("b".into())])
        )
    );
    // `fail-fast` on empty list ends immediately with `@ok([])`.
    let ff_empty = std_prog
        .flatten(
            Some("run-ff"),
            &BTreeMap::from([("TARGETS".into(), Val::List(Vec::new()))]),
        )
        .unwrap();
    let pos = ff_empty.start().unwrap();
    assert_eq!(
        ff_empty.at(&pos),
        At::End(
            "^@ok(OKS)",
            &Val::outcome(Head::Ok, vec![Val::List(Vec::new())])
        )
    );
    // `explore()` works even when `TARGETS` is NOT passed (missing entry arg).
    let ff_missing = std_prog.flatten(Some("run-ff"), &BTreeMap::new()).unwrap();
    assert!(matches!(
        ff_missing.check_runnable(),
        Err(Stopped::Missing { ref value, .. }) if value == "TARGETS"
    ));
    let found = ff_missing.explore();
    assert!(found.ends.contains_key("^@ok(OKS)"), "{found:?}");
    assert!(found.ends.contains_key("^@fail(WHO)"), "{found:?}");
    assert!(found.unreached.is_empty(), "{found:?}");
    assert!(found.untaken.is_empty(), "{found:?}");
    assert!(found.refused.is_empty(), "{found:?}");

    // 2b. `race` exits early on first `@ok`, and returns `@fail([])` on empty list.
    let rc = std_prog
        .flatten(
            Some("run-race"),
            &BTreeMap::from([(
                "MIRRORS".into(),
                Val::List(vec![Val::Text("m1".into()), Val::Text("m2".into())]),
            )]),
        )
        .unwrap();
    let start = rc.start().unwrap();
    let pos = rc
        .next(&start, "run/race/run/1/check/work", &Val::ok())
        .unwrap();
    assert_eq!(
        rc.at(&pos),
        At::End(
            "^@ok(WIN)",
            &Val::outcome(Head::Ok, vec![Val::Text("m2".into())])
        )
    );
    let rc_empty = std_prog
        .flatten(
            Some("run-race"),
            &BTreeMap::from([("MIRRORS".into(), Val::List(Vec::new()))]),
        )
        .unwrap();
    let pos = rc_empty.start().unwrap();
    assert_eq!(
        rc_empty.at(&pos),
        At::End(
            "^@fail(ALL)",
            &Val::outcome(Head::Fail, vec![Val::List(Vec::new())])
        )
    );

    // 2c. `with-cleanup(fallback(retry(fail-fast(...))))` checks and explores cleanly.
    let combo = std_prog
        .flatten(
            Some("run-combo"),
            &BTreeMap::from([("TARGETS".into(), Val::List(vec![Val::Text("x".into())]))]),
        )
        .unwrap();
    assert!(combo.check().is_empty());
    let combo_found = combo.explore();
    assert!(combo_found.refused.is_empty(), "{combo_found:?}");

    // 3. Jagged nested 2D fan-out (`for S in E.services` inside `for E in ENVS`),
    //    sequence inside `for`, one-step wrapper, DAG `< dep`, and contextual `for`/`in`.
    let nested_src = r#"
use std: all

type Env = (name: Text, services: [Text])

deploy(ENV, SVC) -> @ok(Text) | @fail(Text)
  work: {"env": "{{ENV}}", "svc": "{{SVC}}"}
    @ok                         -> ^@ok("{{ENV}}:{{SVC}}")
    *                           -> ^@fail("{{ENV}}:{{SVC}}")

grid(ENVS: [Env]) -> @ok([@ok([@ok(Text)])]) | @fail(Text)
  run: all(all(deploy(E.name, S) for S in E.services) for E in ENVS)
    @ok(RES)                    -> ^@ok(RES)
    @fail(WHY)                  -> ^@fail(WHY)
"#;
    let env_val = |name: &str, svcs: &[&str]| Val::Record {
        ty: "Env".into(),
        fields: BTreeMap::from([
            ("name".into(), Val::Text(name.into())),
            (
                "services".into(),
                Val::List(svcs.iter().map(|s| Val::Text((*s).into())).collect()),
            ),
        ]),
    };
    let grid = loaded(
        nested_src,
        "grid",
        &[(
            "ENVS",
            Val::List(vec![
                env_val("staging", &["api", "web"]),
                env_val("prod", &[]),
            ]),
        )],
    );
    assert!(grid.check().is_empty());
    let start = grid.start().unwrap();
    // `prod` had `services: []`, so it already ended `@ok([])`; only `staging`'s 2 tasks are pending!
    let At::Pending(tasks) = grid.at(&start) else {
        panic!("expected pending 2D tasks");
    };
    assert_eq!(tasks.len(), 2);
    assert_eq!(
        tasks[0].doing,
        Doing::Data(serde_json::json!({"env": "staging", "svc": "api"}))
    );
    assert_eq!(
        tasks[1].doing,
        Doing::Data(serde_json::json!({"env": "staging", "svc": "web"}))
    );
    let p1 = grid.next(&start, &tasks[0].state, &Val::ok()).unwrap();
    let p2 = grid.next(&p1, &tasks[1].state, &Val::ok()).unwrap();
    assert_eq!(
        grid.at(&p2),
        At::End(
            "^@ok(RES)",
            &Val::outcome(
                Head::Ok,
                vec![Val::List(vec![
                    Val::outcome(
                        Head::Ok,
                        vec![Val::List(vec![
                            Val::outcome(Head::Ok, vec![Val::Text("staging:api".into())]),
                            Val::outcome(Head::Ok, vec![Val::Text("staging:web".into())]),
                        ])]
                    ),
                    Val::outcome(Head::Ok, vec![Val::List(Vec::new())]),
                ])]
            )
        )
    );

    // 4. Sequence inside `for`, DAG `< dep`, one-step wrapper, and mid-fan-out wait JSON round-trip.
    let composed_src = r#"
use std: all

fetch(T) -> @ok | @fail(Text)
  run: {"fetch": "{{T}}"}
    @ok                         -> ^@ok
    *                           -> ^@fail(T)

ask(T) -> @ok(Text) | @fail(Text)
  wait: ? "Approve {{T}}?"
    @ok(ANS)                    -> ^@ok(ANS)
    *                           -> ^@fail(T)

build -> @ok | @fail(Text)
  run: {"build": true}
    @ok                         -> ^@ok
    *                           -> ^@fail(build)

notify -> @ok | @fail(Text)
  run: {"notify": true}
    @ok                         -> ^@ok
    *                           -> ^@fail(notify)

fan(TARGETS: [Text]) = (fetch(T), ask(T)) for T in TARGETS

pipeline(TARGETS: [Text]) -> @ok | @fail(Text)
  run: all(build & rollout: all(fan(TARGETS)) < build & notify < rollout)
    @ok                         -> ^@ok
    @fail(WHY)                  -> ^@fail(WHY)
"#;
    let pipe = loaded(
        composed_src,
        "pipeline",
        &[(
            "TARGETS",
            Val::List(vec![Val::Text("eu".into()), Val::Text("us".into())]),
        )],
    );
    assert!(pipe.check().is_empty());
    // JSON round-trip of `Flat` containing `Does::ForEach`.
    let flat_json = serde_json::to_string(&pipe).unwrap();
    let pipe_roundtrip: Flat = serde_json::from_str(&flat_json).unwrap();
    assert_eq!(pipe, pipe_roundtrip);

    let p0 = pipe.start().unwrap();
    let At::Pending(t0) = pipe.at(&p0) else {
        panic!("pending");
    };
    assert_eq!(t0.len(), 1);
    assert_eq!(t0[0].doing, Doing::Data(serde_json::json!({"build": true})));
    // Finish `build` -> `rollout` fans out `fetch(eu)` & `fetch(us)`.
    let p1 = pipe.next(&p0, &t0[0].state, &Val::ok()).unwrap();
    let At::Pending(t1) = pipe.at(&p1) else {
        panic!("pending");
    };
    assert_eq!(t1.len(), 2);
    // Finish both `fetch`es -> both move to `ask` waits.
    let p2 = pipe.next(&p1, &t1[0].state, &Val::ok()).unwrap();
    let p3 = pipe.next(&p2, &t1[1].state, &Val::ok()).unwrap();
    let At::Pending(t3) = pipe.at(&p3) else {
        panic!("pending");
    };
    assert_eq!(t3.len(), 2);
    assert!(matches!(t3[0].doing, Doing::Wait { .. }));
    assert!(matches!(t3[1].doing, Doing::Wait { .. }));
    // Answer branch 0, serialize `Position` to JSON and deserialize back (save/resume).
    let p4 = pipe
        .next(
            &p3,
            &t3[0].state,
            &Val::outcome(Head::Ok, vec![Val::Text("yes".into())]),
        )
        .unwrap();
    let pos_json = serde_json::to_string(&p4).unwrap();
    let p4_restored: machine::Position = serde_json::from_str(&pos_json).unwrap();
    assert_eq!(p4, p4_restored);
    let At::Pending(t4) = pipe_roundtrip.at(&p4_restored) else {
        panic!("pending");
    };
    assert_eq!(t4.len(), 1);
    assert_eq!(t4[0].state, t3[1].state);
    // Answer branch 1 -> `notify` starts -> ends `@ok`.
    let p5 = pipe_roundtrip
        .next(
            &p4_restored,
            &t4[0].state,
            &Val::outcome(Head::Ok, vec![Val::Text("yes".into())]),
        )
        .unwrap();
    let At::Pending(t5) = pipe_roundtrip.at(&p5) else {
        panic!("pending");
    };
    assert_eq!(t5.len(), 1);
    assert_eq!(
        t5[0].doing,
        Doing::Data(serde_json::json!({"notify": true}))
    );
    let p6 = pipe_roundtrip.next(&p5, &t5[0].state, &Val::ok()).unwrap();
    assert_eq!(pipe_roundtrip.at(&p6), At::End("^@ok", &Val::ok()));

    // 5. Contextual `for` and `in` remain valid as machine, state, and field names.
    let contextual_src = r#"
type Bag = (in: [Text])

for(ITEM) -> @ok | @fail
  in: {"item": "{{ITEM}}"}
    @ok                         -> ^@ok
    *                           -> ^@fail

top(BAG: Bag) -> @ok | @fail
  for: for(T) for T in BAG.in
    [..., @fail, ...]           -> ^@fail
    [...]                       -> ^@ok
"#;
    let ctx = loaded(
        contextual_src,
        "top",
        &[(
            "BAG",
            Val::Record {
                ty: "Bag".into(),
                fields: BTreeMap::from([("in".into(), Val::List(vec![Val::Text("x".into())]))]),
            },
        )],
    );
    assert!(ctx.check().is_empty());

    // 6. Positional 3-element arm and always-fail + `[]` exhaustiveness.
    let positional_src = r#"
work(T) -> @ok | @fail
  run: {"t": "{{T}}"}
    @ok                         -> ^@ok
    *                           -> ^@fail

always-fail(T) -> @fail(bad)
  run: {"t": "{{T}}"}
    *                           -> ^@fail(bad)

top(TARGETS: [Text]) -> @ok | @fail
  run: work(T) for T in TARGETS
    []                          -> ^@ok
    [@ok, @ok, @ok]             -> ^@ok
    [..., @fail, ...]           -> ^@fail
    [...]                       -> ^@ok

only-fail(TARGETS: [Text]) -> @ok | @fail
  run: always-fail(T) for T in TARGETS
    [..., @fail, ...]           -> ^@fail
    []                          -> ^@ok
"#;
    let pos_prog = Program::of(machine::parse(positional_src).unwrap(), &BTreeMap::new()).unwrap();
    assert!(pos_prog.check_all(&BTreeMap::new()).is_empty());
    let pos_flat = pos_prog.flatten(Some("top"), &BTreeMap::new()).unwrap();
    let pos_found = pos_flat.explore();
    assert!(pos_found.untaken.is_empty(), "{pos_found:?}");
    assert!(pos_found.unreached.is_empty(), "{pos_found:?}");

    // 7. Refusals (verified in BOTH modular `Program::check` and `Program::flatten`).
    let refuse_both = |src: &str, needle: &str| {
        let module = machine::parse(src).unwrap();
        let program = Program::of(module, &BTreeMap::new()).unwrap();
        let mod_diags = program.check(Some("top"), &BTreeMap::new());
        assert!(
            mod_diags.iter().any(|d| d.message.contains(needle)),
            "modular check expected `{needle}` in {mod_diags:?}"
        );
        let flat_err = program.flatten(Some("top"), &BTreeMap::new()).unwrap_err();
        assert!(
            flat_err.0.iter().any(|d| d.message.contains(needle)),
            "flatten expected `{needle}` in {flat_err}"
        );
    };

    // Non-list after `in`.
    refuse_both(
        r#"
work(T) = $ echo "$T"
top(ONE: Text) -> @ok
  run: work(T) for T in ONE
    [...]                       -> ^@ok
"#,
        "`for` needs a list",
    );
    // Shadowed loop variable.
    refuse_both(
        r#"
work(T) = $ echo "$T"
top(T: Text, XS: [Text]) -> @ok
  run: work(T) for T in XS
    [...]                       -> ^@ok
"#,
        "already a value",
    );
    // System-named loop variable.
    refuse_both(
        r#"
work(T) = $ echo "$T"
top(XS: [Text]) -> @ok
  run: work(PATH) for PATH in XS
    [...]                       -> ^@ok
"#,
        "name the system uses",
    );
    // Unused loop variable.
    refuse_both(
        r#"
work = $ true
top(XS: [Text]) -> @ok
  run: work for T in XS
    [...]                       -> ^@ok
"#,
        "is never used",
    );
    // `for` directly inside a sequence.
    refuse_both(
        r#"
a = $ true
work(T) = $ echo "$T"
top(XS: [Text]) -> @ok | @fail(...)
  run: a, work(T) for T in XS
    *                           -> ^@ok
"#,
        "a `for` list is not a success",
    );
    // Recursive call inside `for`.
    refuse_both(
        r#"
top(XS: [Text]) = top(XS) for X in XS
"#,
        "top runs itself",
    );
    // Missing `[]` arm after `[..., @fail, ...]` on always-fail body.
    refuse_both(
        r#"
always-fail(T) -> @fail(bad)
  run: {"t": "{{T}}"}
    *                           -> ^@fail(bad)

top(XS: [Text]) -> @fail
  run: always-fail(T) for T in XS
    [..., @fail, ...]           -> ^@fail
"#,
        "can end with [], which no arm takes",
    );
    // Body outcome does not fit `all`.
    refuse_both(
        r#"
use std: all
odd(T) -> handed-over
  run: {"t": "{{T}}"}
    *                           -> ^handed-over
top(XS: [Text]) -> @ok | @fail(...)
  run: all(odd(T) for T in XS)
    *                           -> ^@ok
"#,
        "handed-over",
    );

    // 8. Parse refusals for malformed `for`.
    assert!(
        machine::parse("top(XS: [Text]) = work(t) for t in XS\n")
            .unwrap_err()
            .message
            .contains("capitals")
    );
    assert!(
        machine::parse("top(XS: [Text]) = work(T) for T XS\n")
            .unwrap_err()
            .message
            .contains("expected `in`")
    );
}

#[test]
fn unpassed_cap_parameters_flatten_check_graph_and_block_run() {
    let src = r#"
poll(TRIES: Number) -> @ok | @fail(done)
  check[TRIES]: $ ./check-status
    @ok                         -> ^@ok
    @exhausted                  -> ^@fail(done)
    @fail                       -> check
"#;
    let prog = Program::of(machine::parse(src).unwrap(), &BTreeMap::new()).unwrap();
    let diags = prog.check_all(&BTreeMap::new());
    assert!(diags.is_empty(), "{diags:?}");

    // Without TRIES: `flatten`, `check`, `graph`, and `explore` all succeed;
    // `check_runnable` refuses until TRIES is provided.
    let unpassed = prog.flatten(Some("poll"), &BTreeMap::new()).unwrap();
    assert!(unpassed.check().is_empty());
    assert!(unpassed.graph().contains("check"));
    let explored = unpassed.explore();
    assert!(explored.ends.contains_key("^@ok"), "{explored:?}");
    assert!(explored.ends.contains_key("^@fail(done)"), "{explored:?}");
    assert_eq!(
        unpassed.check_runnable(),
        Err(Stopped::Missing {
            state: "check".into(),
            value: "TRIES".into(),
        })
    );

    // With concrete TRIES = 3: runnable and explores 3 retries.
    let concrete = prog
        .flatten(
            Some("poll"),
            &BTreeMap::from([("TRIES".into(), Val::Number(3))]),
        )
        .unwrap();
    assert!(concrete.check().is_empty());
    assert_eq!(concrete.check_runnable(), Ok(()));
    assert_eq!(concrete.states()["check"].visits, Some(3));

    // Overflowing i64 cap (> u32::MAX) is cleanly refused.
    let huge = prog
        .flatten(
            Some("poll"),
            &BTreeMap::from([("TRIES".into(), Val::Number(i64::from(u32::MAX) + 1))]),
        )
        .unwrap_err();
    assert!(
        huge.0.iter().any(|d| d.message.contains("1 to 4294967295")),
        "{huge}"
    );
}

#[test]
fn filtered_and_or_dag_edges_schedule_typecheck_explore_and_refuse() {
    // 1. Mixed hard + soft + always-run + OR triggers in one concurrent DAG:
    //    probe -> @ok | skipped | @fail
    //    other -> @ok | @fail
    //    report < probe                                 (hard @ok)
    //    summary < (probe(@ok | skipped), other)        (soft on probe, hard on other)
    //    alert < (probe(@fail) | other(@fail))          (OR trigger, starts immediately!)
    //    collect < (report(*), summary(*))              (always-run barrier, never blocks)
    let src = r#"
probe -> @ok | skipped | @fail
  p: $ echo probe
    @ok(skip, *)                -> ^skipped
    @ok                         -> ^@ok
    @fail                       -> ^@fail

other -> @ok | @fail
  o: $ echo other
    @ok                         -> ^@ok
    @fail                       -> ^@fail

report = $ echo report
summary = $ echo summary
alert = $ echo alert
collect = $ echo collect

flow -> @ok(ran) | @ok(skipped) | @fail(failed)
  run: (
    probe
    & other
    & report < probe
    & summary < (probe(@ok | skipped), other)
    & alert < (probe(@fail) | other(@fail))
    & collect < (report(*), summary(*))
  )
    [@ok, @ok, @ok, @ok, @blocked, @ok]             -> ^@ok(ran)
    [skipped, @ok, @blocked, @ok, @blocked, @ok]    -> ^@ok(skipped)
    *                                               -> ^@fail(failed)
"#;
    let prog = Program::of(machine::parse(src).unwrap(), &BTreeMap::new()).unwrap();
    let diags = prog.check_all(&BTreeMap::new());
    assert!(diags.is_empty(), "{diags:?}");
    let flat = prog.flatten(Some("flow"), &BTreeMap::new()).unwrap();
    assert!(flat.check().is_empty());

    // Formatter round-trip (both `format` and `format_module`).
    let formatted = machine::format(src).unwrap();
    assert_eq!(machine::format(&formatted).unwrap(), formatted);
    assert!(formatted.contains("summary < (probe(@ok | skipped), other)"));
    assert!(formatted.contains("alert < (probe(@fail) | other(@fail))"));
    assert!(formatted.contains("collect < (report(*), summary(*))"));
    let parsed_fmt = machine::parse(&formatted).unwrap();
    let reprinted = machine::format_module(&parsed_fmt).unwrap();
    assert_eq!(machine::parse(&reprinted).unwrap(), parsed_fmt);

    // DOT graph prints filtered and OR edge labels.
    let dot = flat.graph();
    assert!(dot.contains("label=\"@ok | skipped\""), "{dot}");
    assert!(dot.contains("style=dashed label=\"| @fail\""), "{dot}");
    assert!(dot.contains("label=\"*\""), "{dot}");

    // Exploration reaches every end with zero unreached/untaken/refused.
    let exp = flat.explore();
    assert!(exp.ends.contains_key("^@ok(ran)"), "{exp:?}");
    assert!(exp.ends.contains_key("^@ok(skipped)"), "{exp:?}");
    assert!(exp.ends.contains_key("^@fail(failed)"), "{exp:?}");
    assert!(exp.unreached.is_empty(), "{exp:?}");
    assert!(exp.untaken.is_empty(), "{exp:?}");
    assert!(exp.refused.is_empty(), "{exp:?}");

    // Runtime trace A (probe = skipped): report blocks immediately; summary
    // still runs once other succeeds; alert blocks once both probe & other
    // finish non-@fail; collect runs after report(@blocked) and summary(@ok)!
    let pending_names = |pos: &machine::Position| -> Vec<String> {
        let At::Pending(tasks) = flat.at(pos) else {
            panic!("expected pending");
        };
        tasks.into_iter().map(|t| t.state).collect()
    };
    let pos = flat.start().unwrap();
    assert_eq!(pending_names(&pos), vec!["run/probe/p", "run/other/o"]);

    let pos = flat
        .next(
            &pos,
            "run/probe/p",
            &Val::outcome(
                Head::Ok,
                vec![Val::Text("skip".into()), Val::Text("".into())],
            ),
        )
        .unwrap();
    // report is already @blocked, summary still waits for other, alert still waits for other.
    assert_eq!(pending_names(&pos), vec!["run/other/o"]);

    let pos = flat.next(&pos, "run/other/o", &Val::ok()).unwrap();
    // summary starts now; alert becomes @blocked (both probe=skipped and other=@ok).
    assert_eq!(pending_names(&pos), vec!["run/summary"]);

    let pos = flat.next(&pos, "run/summary", &Val::ok()).unwrap();
    // collect starts now (report=@blocked matches *, summary=@ok matches *).
    assert_eq!(pending_names(&pos), vec!["run/collect"]);

    let pos = flat.next(&pos, "run/collect", &Val::ok()).unwrap();
    assert_eq!(
        flat.at(&pos),
        At::End(
            "^@ok(skipped)",
            &Val::outcome(Head::Ok, vec![Val::Text("skipped".into())])
        )
    );

    // Runtime trace B (OR immediate trigger + always-run barrier): probe fails
    // while other is STILL running -> report and summary block immediately, so
    // BOTH alert (via OR) and collect (via *) start immediately alongside other;
    // when other also fails later, alert does NOT re-run!
    let pos = flat.start().unwrap();
    let pos = flat.next(&pos, "run/probe/p", &Val::fail()).unwrap();
    assert_eq!(
        pending_names(&pos),
        vec!["run/other/o", "run/alert", "run/collect"]
    );
    // Finish alert first, then fail other -> alert stays done (never re-runs!).
    let pos = flat.next(&pos, "run/alert", &Val::ok()).unwrap();
    assert_eq!(pending_names(&pos), vec!["run/other/o", "run/collect"]);
    let pos = flat.next(&pos, "run/other/o", &Val::fail()).unwrap();
    assert_eq!(pending_names(&pos), vec!["run/collect"]);
    let pos = flat.next(&pos, "run/collect", &Val::ok()).unwrap();
    assert_eq!(
        flat.at(&pos),
        At::End(
            "^@fail(failed)",
            &Val::outcome(Head::Fail, vec![Val::Text("failed".into())])
        )
    );

    // 3. Tautological OR diamond: b < a(@ok), c < a(@fail), d < (b | c) where
    //    b and c always end @ok when run -> prune_dag_row proves d NEVER blocks!
    let taut_src = r#"
a -> @ok | @fail
  s: $ true
    @ok                         -> ^@ok
    @fail                       -> ^@fail

ok-step -> @ok
  s: $ true
    @ok                         -> ^@ok
    @fail                       -> ^@ok

taut -> @ok
  run: (
    a
    & b: ok-step < a(@ok)
    & c: ok-step < a(@fail)
    & d: ok-step < (b | c)
  )
    [@ok, @ok, @blocked, @ok]   -> ^@ok
    [@fail, @blocked, @ok, @ok] -> ^@ok
"#;
    let taut_prog = Program::of(machine::parse(taut_src).unwrap(), &BTreeMap::new()).unwrap();
    assert!(taut_prog.check_all(&BTreeMap::new()).is_empty());
    let taut_flat = taut_prog.flatten(Some("taut"), &BTreeMap::new()).unwrap();
    assert!(taut_flat.check().is_empty());
    let taut_exp = taut_flat.explore();
    assert!(taut_exp.unreached.is_empty(), "{taut_exp:?}");
    assert!(taut_exp.untaken.is_empty(), "{taut_exp:?}");

    // 4. Overlapping diamond: a -> @ok | skipped, b < a(@ok | skipped), c < a(@ok), d < (b, c).
    //    d IS reachable (when a = @ok) and explore synthesizes the exact witness!
    let diamond_src = r#"
a -> @ok | skipped
  s: $ true
    @ok                         -> ^@ok
    @fail                       -> ^skipped

ok-step -> @ok
  s: $ true
    @ok                         -> ^@ok
    @fail                       -> ^@ok

diamond -> @ok(both) | @ok(partial)
  run: (
    a
    & b: ok-step < a(@ok | skipped)
    & c: ok-step < a(@ok)
    & d: ok-step < (b, c)
  )
    [@ok, @ok, @ok, @ok]             -> ^@ok(both)
    [skipped, @ok, @blocked, @blocked] -> ^@ok(partial)
"#;
    let d_prog = Program::of(machine::parse(diamond_src).unwrap(), &BTreeMap::new()).unwrap();
    assert!(d_prog.check_all(&BTreeMap::new()).is_empty());
    let d_flat = d_prog.flatten(Some("diamond"), &BTreeMap::new()).unwrap();
    let d_exp = d_flat.explore();
    assert!(d_exp.ends.contains_key("^@ok(both)"), "{d_exp:?}");
    assert!(d_exp.ends.contains_key("^@ok(partial)"), "{d_exp:?}");
    assert!(d_exp.unreached.is_empty(), "{d_exp:?}");
    assert!(d_exp.untaken.is_empty(), "{d_exp:?}");

    // 5. Static refusals (both modular `check_all` and `flatten` agree):
    // 5a. Contradictory diamond: b < a(@ok), c < a(@fail), d < (b, c).
    let contra = r#"
a -> @ok | @fail
  s: $ true
    @ok                         -> ^@ok
    @fail                       -> ^@fail

ok-step -> @ok
  s: $ true
    @ok                         -> ^@ok
    @fail                       -> ^@ok

bad -> @ok
  run: a & b: ok-step < a(@ok) & c: ok-step < a(@fail) & d: ok-step < (b, c)
    *                           -> ^@ok
"#;
    let c_prog = Program::of(machine::parse(contra).unwrap(), &BTreeMap::new()).unwrap();
    let c_check = c_prog.check_all(&BTreeMap::new());
    let c_flat = c_prog.flatten(Some("bad"), &BTreeMap::new()).unwrap_err();
    assert!(
        c_check
            .iter()
            .any(|d| d.message.contains("can never start")),
        "{c_check:?}"
    );
    assert!(
        c_flat
            .0
            .iter()
            .any(|d| d.message.contains("can never start")),
        "{c_flat}"
    );

    // 5b. Impossible edge pattern & redundant edge pattern.
    let bad_pat = r#"
a -> @ok | @fail
  s: $ true
    @ok                         -> ^@ok
    @fail                       -> ^@fail

b = $ true

bad -> @ok
  run: a & b < a(@ok | nope | @ok)
    *                           -> ^@ok
"#;
    let bp_prog = Program::of(machine::parse(bad_pat).unwrap(), &BTreeMap::new()).unwrap();
    let bp_check = bp_prog.check_all(&BTreeMap::new());
    let bp_flat = bp_prog.flatten(Some("bad"), &BTreeMap::new()).unwrap_err();
    assert!(
        bp_check
            .iter()
            .any(|d| d.message.contains("`nope` can never match")),
        "{bp_check:?}"
    );
    assert!(
        bp_check
            .iter()
            .any(|d| d.message.contains("already covered by an earlier pattern")),
        "{bp_check:?}"
    );
    assert!(
        bp_flat
            .0
            .iter()
            .any(|d| d.message.contains("`nope` can never match")),
        "{bp_flat}"
    );
    assert!(
        bp_flat
            .0
            .iter()
            .any(|d| d.message.contains("already covered by an earlier pattern")),
        "{bp_flat}"
    );

    // 5c. Dead OR branch (`a` never ends `@ok`).
    let dead_or = r#"
a -> @fail
  s: $ true
    @ok                         -> ^@fail
    @fail                       -> ^@fail

b = $ true
c = $ true

bad -> @ok
  run: a & b & c < (a | b)
    *                           -> ^@ok
"#;
    let do_prog = Program::of(machine::parse(dead_or).unwrap(), &BTreeMap::new()).unwrap();
    let do_check = do_prog.check_all(&BTreeMap::new());
    let do_flat = do_prog.flatten(Some("bad"), &BTreeMap::new()).unwrap_err();
    assert!(
        do_check
            .iter()
            .any(|d| d.message.contains("`@ok` can never match")),
        "{do_check:?}"
    );
    assert!(
        do_flat
            .0
            .iter()
            .any(|d| d.message.contains("`@ok` can never match")),
        "{do_flat}"
    );

    // 5d. Duplicate predecessor inside `< (...)`.
    let dup_dep = r#"
a -> @ok | skipped
  s: $ true
    @ok                         -> ^@ok
    @fail                       -> ^skipped

b = $ true

bad -> @ok
  run: a & b < (a(@ok) | a(skipped))
    *                           -> ^@ok
"#;
    let dd_prog = Program::of(machine::parse(dup_dep).unwrap(), &BTreeMap::new()).unwrap();
    let dd_err = dd_prog.flatten(Some("bad"), &BTreeMap::new()).unwrap_err();
    assert!(
        dd_err.0.iter().any(|d| d.message.contains("listed twice")),
        "{dd_err}"
    );
}

#[test]
fn dag_value_passing_bindings_types_records_and_refusals() {
    // 1. Chained value passing (probe -> build(SHA) -> deploy(IMG, TOK)) plus
    //    OR binding (alert(ERR) < (build(@fail(ERR)) | deploy(@fail(ERR)))).
    let src = r#"
probe -> @ok(Text) | skipped | @fail(Text)
  p: {"op": "probe"}
    @ok(skip)                   -> ^skipped
    @ok(SHA: Text)              -> ^@ok(SHA)
    *                           -> ^@fail(probe-err)

auth -> @ok(Text) | @fail(Text)
  a: {"op": "auth"}
    @ok(TOK: Text)              -> ^@ok(TOK)
    *                           -> ^@fail(auth-err)

build-image(SHA) -> @ok(Text) | @fail(Text)
  b: {"op": "build", "sha": "{{SHA}}"}
    @ok(IMG: Text)              -> ^@ok(IMG)
    *                           -> ^@fail(build-err)

push-prod(IMG, TOK) -> @ok(Text) | @fail(Text)
  d: {"op": "deploy", "img": "{{IMG}}", "tok": "{{TOK}}"}
    @ok(URL: Text)              -> ^@ok(URL)
    *                           -> ^@fail(deploy-err)

page-oncall(ERR) -> @ok
  n: {"op": "alert", "err": "{{ERR}}"}
    @ok                         -> ^@ok
    *                           -> ^@ok

release -> @ok(Text) | @fail(Text)
  run: (
    probe
    & auth
    & build: build-image(SHA) < probe(@ok(SHA))
    & deploy: push-prod(IMG, TOK) < (build(@ok(IMG)), auth(@ok(TOK)))
    & alert: page-oncall(ERR) < (build(@fail(ERR)) | deploy(@fail(ERR)))
  )
    [*, *, *, @ok(URL), @blocked]          -> ^@ok(URL)
    [skipped, @ok(*), @blocked, @blocked, @blocked] -> ^@ok("no-op")
    [..., @fail(WHY), ...]                 -> ^@fail(WHY)
"#;
    let prog = Program::of(machine::parse(src).unwrap(), &BTreeMap::new()).unwrap();
    let diags = prog.check_all(&BTreeMap::new());
    assert!(diags.is_empty(), "{diags:?}");
    let flat = prog.flatten(Some("release"), &BTreeMap::new()).unwrap();
    assert!(flat.check().is_empty());

    // Formatter round-trip preserves bindings on DAG edges.
    let formatted = machine::format(src).unwrap();
    assert_eq!(machine::format(&formatted).unwrap(), formatted);
    assert!(formatted.contains("build: build-image(SHA) < probe(@ok(SHA))"));
    assert!(formatted.contains("deploy: push-prod(IMG, TOK) < (build(@ok(IMG)), auth(@ok(TOK)))"));
    assert!(
        formatted.contains("alert: page-oncall(ERR) < (build(@fail(ERR)) | deploy(@fail(ERR)))")
    );

    // Exploration reaches all ends cleanly.
    let exp = flat.explore();
    assert!(exp.ends.contains_key("^@ok(URL)"), "{exp:?}");
    assert!(exp.ends.contains_key("^@ok(\"no-op\")"), "{exp:?}");
    assert!(exp.ends.contains_key("^@fail(WHY)"), "{exp:?}");
    assert!(exp.unreached.is_empty(), "{exp:?}");
    assert!(exp.refused.is_empty(), "{exp:?}");

    // Trace A: happy path propagates SHA -> IMG + TOK -> URL.
    let pos = flat.start().unwrap();
    let pos = flat
        .next(
            &pos,
            "run/probe/p",
            &Val::outcome(Head::Ok, vec![Val::Text("sha-123".into())]),
        )
        .unwrap();
    let At::Pending(tasks) = flat.at(&pos) else {
        panic!("expected pending");
    };
    let build_task = tasks.iter().find(|t| t.state == "run/build/b").unwrap();
    assert_eq!(
        build_task.doing,
        Doing::Data(serde_json::json!({"op": "build", "sha": "sha-123"}))
    );

    let pos = flat
        .next(
            &pos,
            "run/auth/a",
            &Val::outcome(Head::Ok, vec![Val::Text("tok-xyz".into())]),
        )
        .unwrap();
    let pos = flat
        .next(
            &pos,
            "run/build/b",
            &Val::outcome(Head::Ok, vec![Val::Text("img:v9".into())]),
        )
        .unwrap();
    let At::Pending(tasks) = flat.at(&pos) else {
        panic!("expected pending");
    };
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].state, "run/deploy/d");
    assert_eq!(
        tasks[0].doing,
        Doing::Data(serde_json::json!({"op": "deploy", "img": "img:v9", "tok": "tok-xyz"}))
    );

    let pos = flat
        .next(
            &pos,
            "run/deploy/d",
            &Val::outcome(Head::Ok, vec![Val::Text("https://prod.test".into())]),
        )
        .unwrap();
    assert_eq!(
        flat.at(&pos),
        At::End(
            "^@ok(URL)",
            &Val::outcome(Head::Ok, vec![Val::Text("https://prod.test".into())])
        )
    );

    // Trace B: build fails -> OR trigger fires alert IMMEDIATELY with ERR="build-err"!
    let pos = flat.start().unwrap();
    let pos = flat
        .next(
            &pos,
            "run/probe/p",
            &Val::outcome(Head::Ok, vec![Val::Text("sha-123".into())]),
        )
        .unwrap();
    let pos = flat.next(&pos, "run/build/b", &Val::fail()).unwrap();
    let At::Pending(tasks) = flat.at(&pos) else {
        panic!("expected pending");
    };
    let alert_task = tasks.iter().find(|t| t.state == "run/alert/n").unwrap();
    assert_eq!(
        alert_task.doing,
        Doing::Data(serde_json::json!({"op": "alert", "err": "build-err"}))
    );
    let pos = flat.next(&pos, "run/alert/n", &Val::ok()).unwrap();
    let pos = flat
        .next(
            &pos,
            "run/auth/a",
            &Val::outcome(Head::Ok, vec![Val::Text("tok-xyz".into())]),
        )
        .unwrap();
    assert_eq!(
        flat.at(&pos),
        At::End(
            "^@fail(WHY)",
            &Val::outcome(Head::Fail, vec![Val::Text("build-err".into())])
        )
    );

    // 2. Typed JSON record reading directly on a DAG edge, with type imported
    //    from another module (verifying load.rs tracks imported type usage).
    let types_mod = machine::parse("type Pr = (number: Number, url: Text)\n").unwrap();
    let main_src = r#"
use types: Pr

fetch -> @ok(Text) | @fail
  f: {"op": "fetch"}
    @ok(RAW: Text)              -> ^@ok(RAW)
    *                           -> ^@fail

review(PR: Pr) -> @ok(Number)
  r: {"op": "review", "num": "{{PR.number}}", "url": "{{PR.url}}"}
    @ok                         -> ^@ok(PR.number)
    *                           -> ^@ok(PR.number)

flow -> @ok(Number) | @fail(bad)
  run: fetch & review(PR) < fetch(@ok(PR: Pr))
    [@ok(*), @ok(N)]            -> ^@ok(N)
    *                           -> ^@fail(bad)
"#;
    let rec_prog = Program::of(
        machine::parse(main_src).unwrap(),
        &BTreeMap::from([("types.machine".into(), types_mod)]),
    )
    .unwrap();
    assert!(rec_prog.check_all(&BTreeMap::new()).is_empty());
    let rec_flat = rec_prog.flatten(Some("flow"), &BTreeMap::new()).unwrap();

    // Valid JSON parses into Pr and runs review with PR.number = 42.
    let pos = rec_flat.start().unwrap();
    let pos = rec_flat
        .next(
            &pos,
            "run/fetch/f",
            &Val::outcome(
                Head::Ok,
                vec![Val::Text(
                    r#"{"number": 42, "url": "https://example.test/42"}"#.into(),
                )],
            ),
        )
        .unwrap();
    let At::Pending(tasks) = rec_flat.at(&pos) else {
        panic!("expected pending");
    };
    assert_eq!(
        tasks[0].doing,
        Doing::Data(
            serde_json::json!({"op": "review", "num": 42, "url": "https://example.test/42"})
        )
    );
    let pos = rec_flat.next(&pos, "run/review/r", &Val::ok()).unwrap();
    assert_eq!(
        rec_flat.at(&pos),
        At::End("^@ok(N)", &Val::outcome(Head::Ok, vec![Val::Number(42)]))
    );

    // Invalid JSON fails the reading on the edge -> review becomes @blocked!
    let pos = rec_flat.start().unwrap();
    let pos = rec_flat
        .next(
            &pos,
            "run/fetch/f",
            &Val::outcome(Head::Ok, vec![Val::Text("not-json".into())]),
        )
        .unwrap();
    assert_eq!(
        rec_flat.at(&pos),
        At::End(
            "^@fail(bad)",
            &Val::outcome(Head::Fail, vec![Val::Text("bad".into())])
        )
    );

    // 3. Static refusals (both `check_all` and `flatten` agree):
    let assert_refused = |bad_src: &str, needle: &str| {
        let p = Program::of(machine::parse(bad_src).unwrap(), &BTreeMap::new()).unwrap();
        let chk = p.check_all(&BTreeMap::new());
        let flt = p.flatten(Some("bad"), &BTreeMap::new()).unwrap_err();
        assert!(
            chk.iter().any(|d| d.message.contains(needle)),
            "expected `{needle}` in check_all: {chk:?}"
        );
        assert!(
            flt.0.iter().any(|d| d.message.contains(needle)),
            "expected `{needle}` in flatten: {flt}"
        );
    };

    // 3a. Name on only one side of `|` inside dep(...)
    assert_refused(
        r#"
a -> @ok(Text) | skipped
  s: $ true
    @ok(X, *)                   -> ^@ok(X)
    @fail                       -> ^skipped
use-x(X) = $ echo "{{X}}"
bad -> @ok
  run: a & use-x(X) < a(@ok(X) | skipped)
    *                           -> ^@ok
"#,
        "both sides of | take the same names",
    );

    // 3b. Name on only one side of `OR`
    assert_refused(
        r#"
a -> @ok(Text)
  s: $ true
    @ok(X, *)                   -> ^@ok(X)
    @fail                       -> ^@ok("f")
b -> @ok(Text)
  s: $ true
    @ok(Y, *)                   -> ^@ok(Y)
    @fail                       -> ^@ok("f")
use-x(X) = $ echo "{{X}}"
bad -> @ok
  run: a & b & use-x(X) < (a(@ok(X)) | b(@ok(Y)))
    *                           -> ^@ok
"#,
        "both sides of | take the same names",
    );

    // 3c. Incompatible types across `OR`
    assert_refused(
        r#"
a -> @ok(Number)
  s: $ true
    @ok                         -> ^@ok(1)
    @fail                       -> ^@ok(2)
b -> @ok(Text)
  s: $ true
    @ok                         -> ^@ok("hi")
    @fail                       -> ^@ok("lo")
use-x(X) = $ echo "{{X}}"
bad -> @ok
  run: a & b & use-x(X) < (a(@ok(X)) | b(@ok(X)))
    *                           -> ^@ok
"#,
        "same type",
    );

    // 3d. Duplicate binding name across `,` (`AND`)
    assert_refused(
        r#"
a -> @ok(Text)
  s: $ true
    @ok                         -> ^@ok("a")
    @fail                       -> ^@ok("a")
b -> @ok(Text)
  s: $ true
    @ok                         -> ^@ok("b")
    @fail                       -> ^@ok("b")
use-x(X) = $ echo "{{X}}"
bad -> @ok
  run: a & b & use-x(X) < (a(@ok(X)), b(@ok(X)))
    *                           -> ^@ok
"#,
        "bound twice",
    );

    // 3e. Shadowing an outer parameter
    assert_refused(
        r#"
a -> @ok(Text)
  s: $ true
    @ok                         -> ^@ok("a")
    @fail                       -> ^@ok("a")
use-x(X) = $ echo "{{X}}"
bad(X = "outer") -> @ok
  run: a & use-x(X) < a(@ok(X))
    *                           -> ^@ok
"#,
        "already a value",
    );

    // 3f. Unused DAG edge binding
    assert_refused(
        r#"
a -> @ok(Text)
  s: $ true
    @ok                         -> ^@ok("a")
    @fail                       -> ^@ok("a")
b = $ true
bad -> @ok
  run: a & b < a(@ok(X))
    *                           -> ^@ok
"#,
        "is never used",
    );

    // 3g. Type mismatch passing bound Text to Number parameter
    assert_refused(
        r#"
a -> @ok(Text)
  s: $ true
    @ok                         -> ^@ok("a")
    @fail                       -> ^@ok("a")
take-num(N: Number) = $ echo "{{N}}"
bad -> @ok
  run: a & take-num(X) < a(@ok(X))
    *                           -> ^@ok
"#,
        "Number",
    );

    // 3h. Binding from multi-branch item-expanded predecessor
    assert_refused(
        r#"
bot(B) -> @ok(Text)
  s: $ echo "{{B}}"
    @ok                         -> ^@ok(B)
    @fail                       -> ^@ok(B)
use-x(X) = $ echo "{{X}}"
bad -> @ok
  run: bot(a & b) & use-x(X) < bot(@ok(X))
    *                           -> ^@ok
"#,
        "expands to multiple branches",
    );
}

#[test]
fn sequential_each_and_stateful_fold_run_compose_explore_draw_and_refuse() {
    // 1. Sequential `each` with `std: fail-fast` (rolling deploy): only one
    //    region runs at a time, and an early failure prevents later regions
    //    from ever starting.
    let rolling_src = r#"
use std: fail-fast

deploy(REGION) -> @ok(Text) | @fail(Text)
  run: {"deploy": "{{REGION}}"}
    @ok                         -> ^@ok(REGION)
    *                           -> ^@fail(REGION)

rollout(REGIONS: [Text]) -> @ok([@ok(Text)]) | @fail(Text)
  step: fail-fast(deploy(R) each R in REGIONS)
    @ok(OKS)                    -> ^@ok(OKS)
    @fail(WHO)                  -> ^@fail(WHO)
"#;
    let rolling_mod = machine::parse(rolling_src).unwrap();
    let formatted = machine::format(rolling_src).unwrap();
    assert_eq!(machine::parse(&formatted).unwrap(), rolling_mod);
    let printed = machine::format_module(&rolling_mod).unwrap();
    assert_eq!(machine::parse(&printed).unwrap(), rolling_mod);

    let rolling_prog = Program::of(rolling_mod, &BTreeMap::new()).unwrap();
    assert!(rolling_prog.check_all(&BTreeMap::new()).is_empty());

    let args_three = BTreeMap::from([(
        "REGIONS".into(),
        Val::List(vec![
            Val::Text("us".into()),
            Val::Text("eu".into()),
            Val::Text("ap".into()),
        ]),
    )]);
    let flat = rolling_prog.flatten(Some("rollout"), &args_three).unwrap();
    assert!(flat.check().is_empty());
    let dot = flat.graph();
    assert!(dot.contains("each R in"), "expected `each` in DOT:\n{dot}");

    // Only index 0 ("us") starts first.
    let pos = flat.start().unwrap();
    let At::Pending(tasks) = flat.at(&pos) else {
        panic!("expected pending");
    };
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].state, "step/fail-fast/run/0/deploy/run");
    assert_eq!(
        tasks[0].doing,
        Doing::Data(serde_json::json!({"deploy": "us"}))
    );

    // Complete "us" with @ok -> only index 1 ("eu") starts next.
    let pos1 = flat
        .next(&pos, "step/fail-fast/run/0/deploy/run", &Val::ok())
        .unwrap();
    // Round-trip Position JSON mid-iteration (Active + Active + Pending).
    let pos1_json = serde_json::to_string(&pos1).unwrap();
    let pos1: machine::Position = serde_json::from_str(&pos1_json).unwrap();
    let At::Pending(tasks) = flat.at(&pos1) else {
        panic!("expected pending");
    };
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].state, "step/fail-fast/run/1/deploy/run");
    assert_eq!(
        tasks[0].doing,
        Doing::Data(serde_json::json!({"deploy": "eu"}))
    );

    // Failure at index 1 ("eu") exits immediately via `!` without starting "ap".
    let failed = flat
        .next(&pos1, "step/fail-fast/run/1/deploy/run", &Val::fail())
        .unwrap();
    assert_eq!(
        flat.at(&failed),
        At::End(
            "^@fail(WHO)",
            &Val::outcome(Head::Fail, vec![Val::Text("eu".into())])
        )
    );

    // Full success path: complete "eu" -> "ap" starts -> ends @ok([@ok(us), @ok(eu), @ok(ap)]).
    let pos2 = flat
        .next(&pos1, "step/fail-fast/run/1/deploy/run", &Val::ok())
        .unwrap();
    let At::Pending(tasks) = flat.at(&pos2) else {
        panic!("expected pending");
    };
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].state, "step/fail-fast/run/2/deploy/run");
    let done = flat
        .next(&pos2, "step/fail-fast/run/2/deploy/run", &Val::ok())
        .unwrap();
    assert_eq!(
        flat.at(&done),
        At::End(
            "^@ok(OKS)",
            &Val::outcome(
                Head::Ok,
                vec![Val::List(vec![
                    Val::outcome(Head::Ok, vec![Val::Text("us".into())]),
                    Val::outcome(Head::Ok, vec![Val::Text("eu".into())]),
                    Val::outcome(Head::Ok, vec![Val::Text("ap".into())]),
                ])]
            )
        )
    );

    // Empty list ends immediately with @ok([]).
    let args_empty = BTreeMap::from([("REGIONS".into(), Val::List(Vec::new()))]);
    let flat_empty = rolling_prog.flatten(Some("rollout"), &args_empty).unwrap();
    let ended_empty = flat_empty.start().unwrap();
    assert_eq!(
        flat_empty.at(&ended_empty),
        At::End(
            "^@ok(OKS)",
            &Val::outcome(Head::Ok, vec![Val::List(Vec::new())])
        )
    );

    // Explore covers both outcomes cleanly.
    let exp = flat.explore();
    assert!(exp.unreached.is_empty(), "{exp:?}");
    assert!(exp.untaken.is_empty(), "{exp:?}");
    assert!(exp.refused.is_empty(), "{exp:?}");
    assert!(!exp.cut_short);
    assert!(exp.ends.contains_key("^@ok(OKS)"));
    assert!(exp.ends.contains_key("^@fail(WHO)"));

    // 2. Sequential `each` with `std: race` (dynamic sequential fallback) +
    //    synchronous `()` body.
    let fallback_src = r#"
use std: race

probe(M) -> @ok(Text) | @fail(Text)
  run: {"mirror": "{{M}}"}
    @ok                         -> ^@ok(M)
    *                           -> ^@fail(M)

fetch(MIRRORS: [Text]) -> @ok(Text) | @fail([@fail(Text)])
  try-each: race(probe(M) each M in MIRRORS)
    @ok(HIT)                    -> ^@ok(HIT)
    @fail(ERRS)                 -> ^@fail(ERRS)
"#;
    let fb_prog = Program::of(machine::parse(fallback_src).unwrap(), &BTreeMap::new()).unwrap();
    let fb_flat = fb_prog
        .flatten(
            Some("fetch"),
            &BTreeMap::from([(
                "MIRRORS".into(),
                Val::List(vec![
                    Val::Text("m1".into()),
                    Val::Text("m2".into()),
                    Val::Text("m3".into()),
                ]),
            )]),
        )
        .unwrap();
    let p0 = fb_flat.start().unwrap();
    let p1 = fb_flat
        .next(&p0, "try-each/race/run/0/probe/run", &Val::fail())
        .unwrap();
    let At::Pending(tasks) = fb_flat.at(&p1) else {
        panic!("expected m2 pending");
    };
    assert_eq!(tasks.len(), 1);
    assert_eq!(
        tasks[0].doing,
        Doing::Data(serde_json::json!({"mirror": "m2"}))
    );
    // m2 succeeds -> immediately ends with @ok("m2"), never tries m3.
    let hit = fb_flat
        .next(&p1, "try-each/race/run/1/probe/run", &Val::ok())
        .unwrap();
    assert_eq!(
        fb_flat.at(&hit),
        At::End(
            "^@ok(HIT)",
            &Val::outcome(Head::Ok, vec![Val::Text("m2".into())])
        )
    );
    // All fail -> @fail([@fail("m1"), @fail("m2"), @fail("m3")]).
    let p2 = fb_flat
        .next(&p1, "try-each/race/run/1/probe/run", &Val::fail())
        .unwrap();
    let all_failed = fb_flat
        .next(&p2, "try-each/race/run/2/probe/run", &Val::fail())
        .unwrap();
    assert_eq!(
        fb_flat.at(&all_failed),
        At::End(
            "^@fail(ERRS)",
            &Val::outcome(
                Head::Fail,
                vec![Val::List(vec![
                    Val::outcome(Head::Fail, vec![Val::Text("m1".into())]),
                    Val::outcome(Head::Fail, vec![Val::Text("m2".into())]),
                    Val::outcome(Head::Fail, vec![Val::Text("m3".into())]),
                ])]
            )
        )
    );

    // Synchronous body inside sequential `each` finishes in a single `start()`.
    let sync_src = r#"
noop(X) -> @ok(Text)
  step: ()
    @ok                         -> ^@ok(X)

all-sync(XS: [Text]) -> @ok([@ok(Text)])
  run: noop(X) each X in XS
    [...] as OKS                -> ^@ok(OKS)
"#;
    let sync_flat = Program::of(machine::parse(sync_src).unwrap(), &BTreeMap::new())
        .unwrap()
        .flatten(
            Some("all-sync"),
            &BTreeMap::from([(
                "XS".into(),
                Val::List(vec![Val::Text("a".into()), Val::Text("b".into())]),
            )]),
        )
        .unwrap();
    let sync_end = sync_flat.start().unwrap();
    assert_eq!(
        sync_flat.at(&sync_end),
        At::End(
            "^@ok(OKS)",
            &Val::outcome(
                Head::Ok,
                vec![Val::List(vec![
                    Val::outcome(Head::Ok, vec![Val::Text("a".into())]),
                    Val::outcome(Head::Ok, vec![Val::Text("b".into())]),
                ])]
            )
        )
    );

    // 3. Stateful fold (`each ... with`) with a nominal Record accumulator,
    //    custom early-stop outcome, empty list, sequence & DAG composition,
    //    `with-cleanup`, `explore`, `graph`, and JSON round-trip.
    let fold_src = r#"
use std: with-cleanup

type Acc = (count: Number, last: Text)

apply(FILE, CUR: Acc) -> @ok(Acc) | conflict(Text) | @fail(Text)
  step: {"file": "{{FILE}}", "count": "{{CUR.count}}", "last": "{{CUR.last}}"}
    @ok(NEXT: Acc)              -> ^@ok(NEXT)
    conflict(WHO: Text)         -> ^conflict(WHO)
    *                           -> ^@fail(FILE)

teardown = {"op": "cleanup"}

migrate(FILES: [Text], BASE: Acc) -> @ok(Acc) | conflict(Text) | @fail(Text)
  run: with-cleanup(apply(F, CUR) each F in FILES with CUR = BASE, teardown)
    @ok(FINAL)                  -> ^@ok(FINAL)
    conflict(WHO)               -> ^conflict(WHO)
    @fail(WHY)                  -> ^@fail(WHY)
"#;
    let fold_mod = machine::parse(fold_src).unwrap();
    let fold_fmt = machine::format(fold_src).unwrap();
    assert_eq!(machine::parse(&fold_fmt).unwrap(), fold_mod);
    let fold_printed = machine::format_module(&fold_mod).unwrap();
    assert_eq!(machine::parse(&fold_printed).unwrap(), fold_mod);

    let fold_prog = Program::of(fold_mod, &BTreeMap::new()).unwrap();
    assert!(fold_prog.check_all(&BTreeMap::new()).is_empty());

    let base_rec = Val::Record {
        ty: "Acc".into(),
        fields: BTreeMap::from([
            ("count".into(), Val::Number(0)),
            ("last".into(), Val::Text("init".into())),
        ]),
    };
    let fold_flat = fold_prog
        .flatten(
            Some("migrate"),
            &BTreeMap::from([
                (
                    "FILES".into(),
                    Val::List(vec![
                        Val::Text("001.sql".into()),
                        Val::Text("002.sql".into()),
                    ]),
                ),
                ("BASE".into(), base_rec.clone()),
            ]),
        )
        .unwrap();
    assert!(fold_flat.check().is_empty());
    // Flat JSON round-trip (`schema_version = 2`).
    let flat_json = serde_json::to_string(&fold_flat).unwrap();
    let fold_flat: machine::Flat = serde_json::from_str(&flat_json).unwrap();
    assert!(fold_flat.graph().contains("each F in"));
    assert!(fold_flat.graph().contains("with CUR ="));

    // Step through both files threading Acc(0, "init") -> Acc(1, "001.sql") -> Acc(2, "002.sql").
    let fp0 = fold_flat.start().unwrap();
    let At::Pending(tasks) = fold_flat.at(&fp0) else {
        panic!("expected file 0");
    };
    assert_eq!(tasks.len(), 1);
    assert_eq!(
        tasks[0].doing,
        Doing::Data(serde_json::json!({"file": "001.sql", "count": 0, "last": "init"}))
    );
    let acc1 = Val::Record {
        ty: "Acc".into(),
        fields: BTreeMap::from([
            ("count".into(), Val::Number(1)),
            ("last".into(), Val::Text("001.sql".into())),
        ]),
    };
    let fp1 = fold_flat
        .next(&fp0, &tasks[0].state, &Val::outcome(Head::Ok, vec![acc1]))
        .unwrap();
    let At::Pending(tasks) = fold_flat.at(&fp1) else {
        panic!("expected file 1");
    };
    assert_eq!(tasks.len(), 1);
    assert_eq!(
        tasks[0].doing,
        Doing::Data(serde_json::json!({"file": "002.sql", "count": 1, "last": "001.sql"}))
    );
    let acc2 = Val::Record {
        ty: "Acc".into(),
        fields: BTreeMap::from([
            ("count".into(), Val::Number(2)),
            ("last".into(), Val::Text("002.sql".into())),
        ]),
    };
    let fp2 = fold_flat
        .next(
            &fp1,
            &tasks[0].state,
            &Val::outcome(Head::Ok, vec![acc2.clone()]),
        )
        .unwrap();
    // Now `with-cleanup`'s teardown runs.
    let At::Pending(tasks) = fold_flat.at(&fp2) else {
        panic!("expected teardown");
    };
    assert_eq!(
        tasks[0].doing,
        Doing::Data(serde_json::json!({"op": "cleanup"}))
    );
    let fp_done = fold_flat.next(&fp2, &tasks[0].state, &Val::ok()).unwrap();
    assert_eq!(
        fold_flat.at(&fp_done),
        At::End("^@ok(FINAL)", &Val::outcome(Head::Ok, vec![acc2]))
    );

    // Non-@ok outcome (`conflict`) stops fold immediately on file 0 without running file 1!
    let fp_conflict = fold_flat
        .next(
            &fp0,
            "run/with-cleanup/run/0/apply/step",
            &Val::outcome(
                Head::Named("conflict".into()),
                vec![Val::Text("001.sql".into())],
            ),
        )
        .unwrap();
    let At::Pending(tasks) = fold_flat.at(&fp_conflict) else {
        panic!("expected teardown after conflict");
    };
    assert_eq!(
        tasks[0].doing,
        Doing::Data(serde_json::json!({"op": "cleanup"}))
    );
    let fp_conflict_end = fold_flat
        .next(&fp_conflict, &tasks[0].state, &Val::ok())
        .unwrap();
    assert_eq!(
        fold_flat.at(&fp_conflict_end),
        At::End(
            "^conflict(WHO)",
            &Val::outcome(
                Head::Named("conflict".into()),
                vec![Val::Text("001.sql".into())]
            )
        )
    );

    // Empty list immediately produces @ok(BASE) and runs teardown.
    let fold_empty_flat = fold_prog
        .flatten(
            Some("migrate"),
            &BTreeMap::from([
                ("FILES".into(), Val::List(Vec::new())),
                ("BASE".into(), base_rec.clone()),
            ]),
        )
        .unwrap();
    let fe0 = fold_empty_flat.start().unwrap();
    let At::Pending(tasks) = fold_empty_flat.at(&fe0) else {
        panic!("expected immediate teardown for empty fold");
    };
    assert_eq!(
        tasks[0].doing,
        Doing::Data(serde_json::json!({"op": "cleanup"}))
    );
    let fe_done = fold_empty_flat
        .next(&fe0, &tasks[0].state, &Val::ok())
        .unwrap();
    assert_eq!(
        fold_empty_flat.at(&fe_done),
        At::End("^@ok(FINAL)", &Val::outcome(Head::Ok, vec![base_rec]))
    );

    // Explore covers all three ends (@ok, conflict, @fail) cleanly.
    let fold_exp = fold_flat.explore();
    assert!(fold_exp.unreached.is_empty(), "{fold_exp:?}");
    assert!(fold_exp.untaken.is_empty(), "{fold_exp:?}");
    assert!(fold_exp.refused.is_empty(), "{fold_exp:?}");
    assert!(!fold_exp.cut_short);
    assert!(fold_exp.ends.contains_key("^@ok(FINAL)"));
    assert!(fold_exp.ends.contains_key("^conflict(WHO)"));
    assert!(fold_exp.ends.contains_key("^@fail(WHY)"));

    // 4. Fold composition inside sequences (including two folds sharing loop
    //    variable name `F`) and inside `&` DAG with downstream value passing.
    let compose_src = r#"
bump(ITEM, ACC: Number) -> @ok(Number) | @fail(Text)
  s: {"item": "{{ITEM}}", "acc": "{{ACC}}"}
    @ok(N: Number)              -> ^@ok(N)
    *                           -> ^@fail(ITEM)

report(TOTAL: Number) -> @ok(Number)
  s: {"total": "{{TOTAL}}"}
    *                           -> ^@ok(TOTAL)

seq-and-dag(A: [Text], B: [Text]) -> @ok(Number) | @fail(Text)
  seq: (bump(F, X) each F in A with X = 0, bump(F, Y) each F in B with Y = 10)
    @ok(*)                      -> dag
    @fail(E)                    -> ^@fail(E)
  dag: sum: (bump(F, S) each F in A with S = 0) & report(N) < sum(@ok(N))
    [@ok(*), @ok(N)]            -> ^@ok(N)
    [@fail(E), @blocked]        -> ^@fail(E)
"#;
    let comp_prog = Program::of(machine::parse(compose_src).unwrap(), &BTreeMap::new()).unwrap();
    assert!(comp_prog.check_all(&BTreeMap::new()).is_empty());
    let comp_flat = comp_prog
        .flatten(
            Some("seq-and-dag"),
            &BTreeMap::from([
                ("A".into(), Val::List(vec![Val::Text("x".into())])),
                ("B".into(), Val::List(vec![Val::Text("y".into())])),
            ]),
        )
        .unwrap();
    assert!(comp_flat.check().is_empty());
    let cp = comp_flat.start().unwrap();
    let At::Pending(t) = comp_flat.at(&cp) else {
        panic!("pending");
    };
    let cp = comp_flat
        .next(
            &cp,
            &t[0].state,
            &Val::outcome(Head::Ok, vec![Val::Number(1)]),
        )
        .unwrap();
    let At::Pending(t) = comp_flat.at(&cp) else {
        panic!("pending");
    };
    let cp = comp_flat
        .next(
            &cp,
            &t[0].state,
            &Val::outcome(Head::Ok, vec![Val::Number(11)]),
        )
        .unwrap();
    let At::Pending(t) = comp_flat.at(&cp) else {
        panic!("pending");
    };
    let cp = comp_flat
        .next(
            &cp,
            &t[0].state,
            &Val::outcome(Head::Ok, vec![Val::Number(42)]),
        )
        .unwrap();
    let At::Pending(t) = comp_flat.at(&cp) else {
        panic!("pending report");
    };
    assert_eq!(t[0].doing, Doing::Data(serde_json::json!({"total": 42})));
    let cp = comp_flat.next(&cp, &t[0].state, &Val::ok()).unwrap();
    assert_eq!(
        comp_flat.at(&cp),
        At::End("^@ok(N)", &Val::outcome(Head::Ok, vec![Val::Number(42)]))
    );

    // 5. Explore with literal empty-list accumulator `0` takes `@ok(0)` arm too.
    let lit_fold_src = r#"
add(X, ACC: Number) -> @ok(Number)
  s: {"x": "{{X}}", "acc": "{{ACC}}"}
    @ok(N: Number)              -> ^@ok(N)
    *                           -> ^@ok(1)

sum(XS: [Text]) -> @ok(empty) | @ok(Number)
  run: add(X, CUR) each X in XS with CUR = 0
    @ok(0)                      -> ^@ok(empty)
    @ok(N)                      -> ^@ok(N)
"#;
    let lit_flat = Program::of(machine::parse(lit_fold_src).unwrap(), &BTreeMap::new())
        .unwrap()
        .flatten(Some("sum"), &BTreeMap::new())
        .unwrap();
    let lit_exp = lit_flat.explore();
    assert!(lit_exp.unreached.is_empty(), "{lit_exp:?}");
    assert!(lit_exp.untaken.is_empty(), "{lit_exp:?}");
    assert!(lit_exp.refused.is_empty(), "{lit_exp:?}");
    assert!(lit_exp.ends.contains_key("^@ok(empty)"));
    assert!(lit_exp.ends.contains_key("^@ok(N)"));

    // 6. Static refusals (both `check_all` and `flatten` agree):
    let assert_refused = |bad_src: &str, needle: &str| {
        let p = Program::of(machine::parse(bad_src).unwrap(), &BTreeMap::new()).unwrap();
        let chk = p.check_all(&BTreeMap::new());
        let flt = p.flatten(Some("bad"), &BTreeMap::new()).unwrap_err();
        assert!(
            chk.iter().any(|d| d.message.contains(needle)),
            "expected `{needle}` in check_all: {chk:?}"
        );
        assert!(
            flt.0.iter().any(|d| d.message.contains(needle)),
            "expected `{needle}` in flatten: {flt}"
        );
    };

    // 6a. Non-list expression in `each`.
    assert_refused(
        r#"
work(X) = ["echo", "{{X}}"]
bad(NOTLIST: Text) -> @ok
  run: work(X) each X in NOTLIST
    *                           -> ^@ok
"#,
        "`each` needs a list",
    );

    // 6b. Unused loop item in `each`.
    assert_refused(
        r#"
work = $ true
bad(XS: [Text]) -> @ok
  run: work each X in XS
    *                           -> ^@ok
"#,
        "is never used",
    );

    // 6c. Unused accumulator in `each ... with`.
    assert_refused(
        r#"
step(X) -> @ok(Number)
  s: ["echo", "{{X}}"]
    @ok                         -> ^@ok(1)
    @fail                       -> ^@ok(2)
bad(XS: [Text]) -> @ok(Number)
  run: step(X) each X in XS with CUR = 0
    @ok(N)                      -> ^@ok(N)
"#,
        "CUR in `with CUR = 0` is never used",
    );

    // 6d. Same name for item and accumulator.
    assert_refused(
        r#"
step(X) -> @ok(Text)
  s: ["echo", "{{X}}"]
    @ok                         -> ^@ok(X)
    @fail                       -> ^@ok(X)
bad(XS: [Text]) -> @ok(Text)
  run: step(X) each X in XS with X = "init"
    @ok(N)                      -> ^@ok(N)
"#,
        "both the item and the accumulator",
    );

    // 6e. Accumulator shadowing outer value.
    assert_refused(
        r#"
step(X, CUR: Number) -> @ok(Number)
  s: ["echo", "{{X}}", "{{CUR}}"]
    @ok                         -> ^@ok(CUR)
    @fail                       -> ^@ok(CUR)
bad(XS: [Text], CUR: Number = 0) -> @ok(Number)
  run: step(X, CUR) each X in XS with CUR = CUR
    @ok(N)                      -> ^@ok(N)
"#,
        "already a value",
    );

    // 6f. Fold body returns bare `@ok` (0 fields).
    assert_refused(
        r#"
step(X, CUR: Number) -> @ok
  s: ["echo", "{{X}}", "{{CUR}}"]
    @                           -> ^@ok
bad(XS: [Text]) -> @ok(Number)
  run: step(X, CUR) each X in XS with CUR = 0
    @ok(N)                      -> ^@ok(N)
"#,
        "CUR needs @ok(Number)",
    );

    // 6g. Fold body returns 2-field `@ok(Text, Text)` (raw command).
    assert_refused(
        r#"
step(X, CUR) = ["echo", "{{X}}", "{{CUR}}"]
bad(XS: [Text]) -> @ok(Text) | @fail(...)
  run: step(X, CUR) each X in XS with CUR = "init"
    @ok(N)                      -> ^@ok(N)
    @fail as F                  -> ^F
"#,
        "CUR needs @ok(Text)",
    );

    // 6h. Fold body returns wrong `@ok` payload type (`Text` instead of `Number`).
    assert_refused(
        r#"
step(X, CUR: Number) -> @ok(Text)
  s: ["echo", "{{X}}", "{{CUR}}"]
    @                           -> ^@ok("oops")
bad(XS: [Text]) -> @ok(Number)
  run: step(X, CUR) each X in XS with CUR = 0
    @ok(N)                      -> ^@ok(N)
"#,
        "CUR needs @ok(Number)",
    );

    // 6i. Fold body returns nominal record mismatch (`RecB` instead of `RecA`).
    assert_refused(
        r#"
type RecA = (n: Number)
type RecB = (n: Number)
step(X, CUR: RecA) -> @ok(RecB)
  s: ["echo", "{{X}}", "{{CUR.n}}"]
    @                           -> ^@ok(RecB(1))
bad(XS: [Text], INIT: RecA) -> @ok(RecA)
  run: step(X, CUR) each X in XS with CUR = INIT
    @ok(N)                      -> ^@ok(N)
"#,
        "CUR needs @ok(RecA)",
    );

    // 6j. Fold body returns `@ok(...)` (`Fields::Any`).
    assert_refused(
        r#"
step(X, CUR: Number) -> @ok(...)
  s: ["echo", "{{X}}", "{{CUR}}"]
    @                           -> ^@ok(1)
bad(XS: [Text]) -> @ok(Number)
  run: step(X, CUR) each X in XS with CUR = 0
    @ok(N)                      -> ^@ok(N)
"#,
        "CUR needs @ok(Number)",
    );

    // 6k. Fold body never ends with `@ok`.
    assert_refused(
        r#"
step(X, CUR: Number) -> @fail(Text)
  s: ["echo", "{{X}}", "{{CUR}}"]
    @                           -> ^@fail(X)
bad(XS: [Text]) -> @ok(Number) | @fail(Text)
  run: step(X, CUR) each X in XS with CUR = 0
    @ok(N)                      -> ^@ok(N)
    @fail(E)                    -> ^@fail(E)
"#,
        "never ends with @ok(Number)",
    );

    // 6l. Early (`!`) arm on a fold state is refused.
    assert_refused(
        r#"
step(X, CUR: Number) -> @ok(Number) | @fail(Text)
  s: ["echo", "{{X}}", "{{CUR}}"]
    @ok                         -> ^@ok(CUR)
    @fail                       -> ^@fail(X)
bad(XS: [Text]) -> @ok(Number) | @fail(Text)
  run: step(X, CUR) each X in XS with CUR = 0
    ![..., @fail(E), ...]       -> ^@fail(E)
    @ok(N)                      -> ^@ok(N)
    @fail(E)                    -> ^@fail(E)
"#,
        "early arms (`!`) can only appear on a parallel state",
    );

    // 6m. List-returning `each` inside a sequence is refused.
    assert_refused(
        r#"
step(X) = ["echo", "{{X}}"]
bad(XS: [Text]) -> @ok
  run: ((), step(X) each X in XS)
    *                           -> ^@ok
"#,
        "in a sequence, a `each` list is not a success",
    );
}

#[test]
fn pure_value_and_outcome_match_runs_checks_explores_draws_and_refuses() {
    // 1. Multi-module match on Text, Record field, Number (incl. negative),
    //    List (`[]`, `[ONLY]`, `["us", ...]`, `[FIRST, ...]`), typed JSON
    //    reading (`PR: Pr`), bound outcome (`match RES`), and capped cycle.
    let types_src = r#"
type Pr = (number: Number, env: Text)
type Outcome = @ok(Text) | @fail(Text) | skipped
"#;
    let main_src = r#"
use types: Pr, Outcome

route(PR: Pr, CODE: Number, REGIONS: [Text], RAW: Text) -> @ok(Text) | @ok(Number) | @fail(Text)
  env: match PR.env
    "prod"                      -> code
    "staging" | "qa"            -> list
    * as OTHER                  -> ^@fail(OTHER)
  code: match CODE
    0                           -> list
    -1 | 2                      -> ^@fail(retryable)
    N                           -> ^@ok(N)
  list: match REGIONS
    []                          -> ^@fail(empty)
    [ONLY]                      -> ^@ok(ONLY)
    ["us", ...]                 -> decode
    [FIRST, ...]                -> ^@ok(FIRST)
  decode: match RAW
    DECODED: Pr                 -> ^@ok(DECODED.number)
    *                           -> ^@fail(invalid)

inspect(RES: Outcome) -> Outcome
  check: match RES
    @ok(VAL)                    -> ^@ok(VAL)
    skipped                     -> ^skipped
    @fail                       -> ^

spin(MODE) -> @ok | @fail(capped)
  loop[3]: match MODE
    "again"                     -> loop
    @exhausted                  -> ^@fail(capped)
    *                           -> ^@ok
"#;
    let main_mod = machine::parse(main_src).unwrap();
    let formatted = machine::format(main_src).unwrap();
    assert_eq!(machine::parse(&formatted).unwrap(), main_mod);
    let printed = machine::format_module(&main_mod).unwrap();
    assert_eq!(machine::parse(&printed).unwrap(), main_mod);

    let prog = Program::of(
        main_mod,
        &BTreeMap::from([("types.machine".into(), machine::parse(types_src).unwrap())]),
    )
    .unwrap();
    assert!(prog.check_all(&BTreeMap::new()).is_empty());

    // 1a. Missing values -> check, explore, and graph all succeed; check_runnable refuses.
    let open_flat = prog.flatten(Some("route"), &BTreeMap::new()).unwrap();
    assert!(open_flat.check().is_empty());
    assert!(matches!(
        open_flat.check_runnable(),
        Err(machine::Stopped::Missing { .. })
    ));
    let dot = open_flat.graph();
    assert!(
        dot.contains("shape=diamond"),
        "expected diamond in DOT:\n{dot}"
    );
    assert!(
        dot.contains("match "),
        "expected match tooltip in DOT:\n{dot}"
    );
    let exp = open_flat.explore();
    assert!(exp.unreached.is_empty(), "{exp:?}");
    assert!(exp.untaken.is_empty(), "{exp:?}");
    assert!(exp.refused.is_empty(), "{exp:?}");
    assert!(!exp.cut_short);

    // 1b. Synchronous execution across every branch without creating any pending task.
    let run_route = |env: &str, code: i64, regions: &[&str], raw: &str| -> Val {
        let pr = Val::Record {
            ty: "Pr".into(),
            fields: BTreeMap::from([
                ("number".into(), Val::Number(7)),
                ("env".into(), Val::Text(env.into())),
            ]),
        };
        let flat = prog
            .flatten(
                Some("route"),
                &BTreeMap::from([
                    ("PR".into(), pr),
                    ("CODE".into(), Val::Number(code)),
                    (
                        "REGIONS".into(),
                        Val::List(regions.iter().map(|r| Val::Text((*r).into())).collect()),
                    ),
                    ("RAW".into(), Val::Text(raw.into())),
                ]),
            )
            .unwrap();
        // Flat JSON round-trip (`schema_version = 2`).
        let flat: machine::Flat =
            serde_json::from_str(&serde_json::to_string(&flat).unwrap()).unwrap();
        let pos = flat.start().unwrap();
        match flat.at(&pos) {
            At::End(_, out) => out.clone(),
            other => panic!("expected synchronous End, got {other:?}"),
        }
    };
    assert_eq!(
        run_route("dev", 0, &[], ""),
        Val::outcome(Head::Fail, vec![Val::Text("dev".into())])
    );
    assert_eq!(
        run_route("prod", -1, &[], ""),
        Val::outcome(Head::Fail, vec![Val::Text("retryable".into())])
    );
    assert_eq!(
        run_route("prod", 404, &[], ""),
        Val::outcome(Head::Ok, vec![Val::Number(404)])
    );
    assert_eq!(
        run_route("staging", 99, &[], ""),
        Val::outcome(Head::Fail, vec![Val::Text("empty".into())])
    );
    assert_eq!(
        run_route("qa", 99, &["eu"], ""),
        Val::outcome(Head::Ok, vec![Val::Text("eu".into())])
    );
    assert_eq!(
        run_route("prod", 0, &["ap", "eu"], ""),
        Val::outcome(Head::Ok, vec![Val::Text("ap".into())])
    );
    assert_eq!(
        run_route("prod", 0, &["us", "eu"], r#"{"number": 42, "env": "prod"}"#),
        Val::outcome(Head::Ok, vec![Val::Number(42)])
    );
    assert_eq!(
        run_route("prod", 0, &["us", "eu"], "not-json"),
        Val::outcome(Head::Fail, vec![Val::Text("invalid".into())])
    );

    // 1c. Bound outcome matching (`inspect`) with bare `^` passthrough and explore.
    let inspect_flat = prog.flatten(Some("inspect"), &BTreeMap::new()).unwrap();
    assert!(inspect_flat.check().is_empty());
    let iexp = inspect_flat.explore();
    assert!(iexp.unreached.is_empty(), "{iexp:?}");
    assert!(iexp.untaken.is_empty(), "{iexp:?}");
    assert!(iexp.refused.is_empty(), "{iexp:?}");

    // 1d. Capped `match` cycle terminates via `@exhausted` at runtime and in `explore`.
    let spin_again = prog
        .flatten(
            Some("spin"),
            &BTreeMap::from([("MODE".into(), Val::Text("again".into()))]),
        )
        .unwrap();
    assert!(spin_again.check().is_empty());
    let end_capped = spin_again.start().unwrap();
    assert_eq!(
        spin_again.at(&end_capped),
        At::End(
            "^@fail(capped)",
            &Val::outcome(Head::Fail, vec![Val::Text("capped".into())])
        )
    );
    assert_eq!(end_capped.visits.get("loop"), Some(&3));
    let sexp = spin_again.explore();
    assert!(sexp.unreached.is_empty(), "{sexp:?}");
    assert!(sexp.untaken.is_empty(), "{sexp:?}");
    assert!(sexp.refused.is_empty(), "{sexp:?}");

    // 2. Advanced list matching: out-of-order exact lengths, record list field
    //    preservation, and `* as REST` keeping `[Text]` type across split shapes.
    let lists_src = r#"
type Item = (id: Number)

order(XS: [Text]) -> @ok(Number)
  pick: match XS
    [A, B]                      -> ^@ok(2)
    []                          -> ^@ok(0)
    [ONLY]                      -> ^@ok(1)
    [A, B, C, ...]              -> ^@ok(3)

head-id(ITEMS: [Item]) -> @ok(Number) | @fail(empty)
  pick: match ITEMS
    []                          -> ^@fail(empty)
    [FIRST, ...]                -> ^@ok(FIRST.id)

keep-list(XS: [Text]) -> @ok([Text])
  pick: match XS
    [ONLY]                      -> ^@ok(XS)
    * as REST                   -> ^@ok(REST)

template-match(A, B) -> @ok(both) | @ok(other)
  pick: match "{{A}}:{{B}}"
    "x:y"                       -> ^@ok(both)
    *                           -> ^@ok(other)
"#;
    let lists_prog = Program::of(machine::parse(lists_src).unwrap(), &BTreeMap::new()).unwrap();
    assert!(lists_prog.check_all(&BTreeMap::new()).is_empty());
    for entry in ["order", "head-id", "keep-list", "template-match"] {
        let f = lists_prog.flatten(Some(entry), &BTreeMap::new()).unwrap();
        assert!(f.check().is_empty());
        let e = f.explore();
        assert!(e.unreached.is_empty(), "{entry}: {e:?}");
        assert!(e.untaken.is_empty(), "{entry}: {e:?}");
        assert!(e.refused.is_empty(), "{entry}: {e:?}");
    }
    let tm = lists_prog
        .flatten(
            Some("template-match"),
            &BTreeMap::from([
                ("A".into(), Val::Text("x".into())),
                ("B".into(), Val::Text("y".into())),
            ]),
        )
        .unwrap();
    assert_eq!(
        tm.at(&tm.start().unwrap()),
        At::End(
            "^@ok(both)",
            &Val::outcome(Head::Ok, vec![Val::Text("both".into())])
        )
    );

    // 3. Matching a bound outcome from a preceding state (zero extra shell/work).
    let chained_src = r#"
probe -> @ok(Text) | @fail(Text) | skipped
  s: {"op": "probe"}
    @ok(V: Text)                -> ^@ok(V)
    skipped                     -> ^skipped
    *                           -> ^@fail(err)

flow -> @ok(Text) | @fail(Text) | skipped
  run: probe
    * as RES                    -> decide(RES)
  decide(RES: @ok(Text) | @fail(Text) | skipped): match RES
    @ok(V)                      -> ^@ok(V)
    skipped                     -> ^skipped
    @fail(E)                    -> ^@fail(E)
"#;
    let chained_flat = Program::of(machine::parse(chained_src).unwrap(), &BTreeMap::new())
        .unwrap()
        .flatten(Some("flow"), &BTreeMap::new())
        .unwrap();
    assert!(chained_flat.check().is_empty());
    let p = chained_flat.start().unwrap();
    let p = chained_flat
        .next(
            &p,
            "run/probe/s",
            &Val::outcome(Head::Named("skipped".into()), Vec::new()),
        )
        .unwrap();
    assert_eq!(
        chained_flat.at(&p),
        At::End(
            "^skipped",
            &Val::outcome(Head::Named("skipped".into()), Vec::new())
        )
    );

    // 4. Static refusals (both `check_all` and `flatten` agree):
    let assert_refused = |bad_src: &str, needle: &str| {
        let p = Program::of(machine::parse(bad_src).unwrap(), &BTreeMap::new()).unwrap();
        let chk = p.check_all(&BTreeMap::new());
        let flt = p.flatten(Some("bad"), &BTreeMap::new()).unwrap_err();
        assert!(
            chk.iter().any(|d| d.message.contains(needle)),
            "expected `{needle}` in check_all: {chk:?}"
        );
        assert!(
            flt.0.iter().any(|d| d.message.contains(needle)),
            "expected `{needle}` in flatten: {flt}"
        );
    };

    // 4a. Non-exhaustive Text match (missing catch-all).
    assert_refused(
        r#"
bad(ENV) -> @ok
  pick: match ENV
    "prod"                      -> ^@ok
"#,
        "can end with Text, which no arm takes",
    );

    // 4b. Duplicate Text literal.
    assert_refused(
        r#"
bad(ENV) -> @ok
  pick: match ENV
    "prod"                      -> ^@ok
    "prod"                      -> ^@ok
    *                           -> ^@ok
"#,
        "\"prod\" can never match",
    );

    // 4c. Duplicate Number literal across `|`.
    assert_refused(
        r#"
bad(N: Number) -> @ok
  pick: match N
    0 | 1                       -> ^@ok
    1                           -> ^@ok
    *                           -> ^@ok
"#,
        "1 can never match",
    );

    // 4d. Wrong literal type (Number on Text, Text on Number).
    assert_refused(
        r#"
bad(ENV) -> @ok
  pick: match ENV
    0                           -> ^@ok
    *                           -> ^@ok
"#,
        "0 is a number, and the value it stands for is text",
    );
    assert_refused(
        r#"
bad(N: Number) -> @ok
  pick: match N
    "0"                         -> ^@ok
    *                           -> ^@ok
"#,
        "\"0\" is text, and the value it stands for is a Number",
    );

    // 4e. Bare word outcome pattern on Text suggests quoting.
    assert_refused(
        r#"
bad(ENV) -> @ok
  pick: match ENV
    prod                        -> ^@ok
    *                           -> ^@ok
"#,
        "quote it as \"prod\"",
    );

    // 4f. Duplicate `[]` arm on list.
    assert_refused(
        r#"
bad(XS: [Text]) -> @ok
  pick: match XS
    []                          -> ^@ok
    []                          -> ^@ok
    [FIRST, ...]                -> ^@ok
"#,
        "[] can never match",
    );

    // 4g. Unreachable `[ONLY]` after `[FIRST, ...]`.
    assert_refused(
        r#"
bad(XS: [Text]) -> @ok
  pick: match XS
    [FIRST, ...]                -> ^@ok
    [ONLY]                      -> ^@ok
    []                          -> ^@ok
"#,
        "[ONLY] can never match",
    );

    // 4h. Duplicate `["us"]` arm on list.
    assert_refused(
        r#"
bad(XS: [Text]) -> @ok
  pick: match XS
    ["us"]                      -> ^@ok
    ["us"]                      -> ^@ok
    *                           -> ^@ok
"#,
        "[\"us\"] can never match",
    );

    // 4i. Non-exhaustive list (`[]` + `[ONLY]`, missing length >= 2).
    assert_refused(
        r#"
bad(XS: [Text]) -> @ok
  pick: match XS
    []                          -> ^@ok
    [ONLY]                      -> ^@ok
"#,
        "[Text, Text, ...]",
    );

    // 4j. Bare `^` on `match ENV` (raw Text is not an outcome).
    assert_refused(
        r#"
bad(ENV) -> @ok
  pick: match ENV
    *                           -> ^
"#,
        "does not list",
    );

    // 4k. `match` as a one-step machine body (no arms).
    assert_refused("bad(ENV) = match ENV\n", "needs arms");

    // 4l. Time limit on a `match` state.
    assert_refused(
        r#"
bad(ENV) -> @ok
  pick 5s: match ENV
    *                           -> ^@ok
"#,
        "time limit applies to work states",
    );

    // 4m. Early (`!`) arm on `match REGIONS`.
    assert_refused(
        r#"
bad(XS: [Text]) -> @ok
  pick: match XS
    ![..., "us", ...]           -> ^@ok
    *                           -> ^@ok
"#,
        "early arms (`!`) can only appear on a parallel state",
    );

    // 4n. Unreachable `*` after exact record type match, and nominal record mismatch.
    assert_refused(
        r#"
type RecA = (n: Number)
bad(A: RecA) -> @ok(Number)
  pick: match A
    X: RecA                     -> ^@ok(X.n)
    *                           -> ^@ok(0)
"#,
        "* can never match",
    );
    assert_refused(
        r#"
type RecA = (n: Number)
type RecB = (n: Number)
bad(A: RecA) -> @ok
  pick: match A
    X: RecB                     -> ^@ok
    *                           -> ^@ok
"#,
        "can never match",
    );

    // 4o. Uncapped loop through a `match` state is caught by `Flat::check`.
    let uncapped = Program::of(
        machine::parse(
            r#"
bad(MODE) -> @ok
  spin: match MODE
    "again"                     -> spin
    *                           -> ^@ok
"#,
        )
        .unwrap(),
        &BTreeMap::new(),
    )
    .unwrap();
    let diags = uncapped.check(Some("bad"), &BTreeMap::new());
    assert!(
        diags
            .iter()
            .any(|d| d.message.contains("go round for ever")),
        "{diags:?}"
    );
    let flat_uncapped = uncapped.flatten(Some("bad"), &BTreeMap::new()).unwrap();
    assert!(
        flat_uncapped
            .check()
            .iter()
            .any(|d| d.message.contains("go round for ever"))
    );
}

#[test]
fn large_chained_and_dense_diamond_dags_check_and_flatten_cleanly() {
    // 1. 160-branch chained DAG (`s0 & s1 < s0 & ... & s159 < s158`).
    let mut chain_lines = vec!["use std: all".to_owned()];
    for i in 0..160 {
        chain_lines.push(format!("s{i} = $ true"));
    }
    let chain_branches: Vec<String> = (0..160)
        .map(|i| {
            if i == 0 {
                "s0".into()
            } else {
                format!("s{i} < s{}", i - 1)
            }
        })
        .collect();
    chain_lines.push(format!("check = all({})", chain_branches.join(" & ")));
    let chain_src = chain_lines.join("\n") + "\n";
    let chain_program = Program::of(machine::parse(&chain_src).unwrap(), &BTreeMap::new()).unwrap();
    assert!(
        chain_program
            .check(Some("check"), &BTreeMap::new())
            .is_empty()
    );
    let chain_flat = chain_program
        .flatten(Some("check"), &BTreeMap::new())
        .unwrap();
    assert!(chain_flat.check().is_empty());
    let chain_branches_compiled = chain_flat
        .states()
        .values()
        .find_map(|step| match &step.does {
            Does::Parallel(branches) => Some(branches.len()),
            _ => None,
        });
    assert_eq!(chain_branches_compiled, Some(160));

    // 2. 168-branch dense-diamond DAG with value-passing `|` gates.
    let mut diamond_lines = vec![
        "run-all<Out>(jobs: [Out]) -> @ok | @fail(failed)".to_owned(),
        "  run: jobs".to_owned(),
        "    [..., @fail(*, ...), ...]  -> ^@fail(failed)".to_owned(),
        "    [...]                      -> ^@ok".to_owned(),
        "leaf -> @ok(Text, Text) | skipped | @fail(Number, Text, Text)".to_owned(),
        "  guard: $ true".to_owned(),
        "    @fail(1, *, *)  -> ^skipped".to_owned(),
        "    @ok             -> work".to_owned(),
        "    @fail as F      -> ^F".to_owned(),
        "  work: $ true".to_owned(),
        "    @ok as O        -> ^O".to_owned(),
        "    @fail as F      -> ^F".to_owned(),
        "mid1(G0: @ok(...) | skipped) -> @ok(Text, Text) | skipped | @fail(Number, Text, Text)"
            .to_owned(),
        "  g0: match G0".to_owned(),
        "    skipped         -> ^skipped".to_owned(),
        "    @ok             -> work".to_owned(),
        "  work: $ true".to_owned(),
        "    @ok as O        -> ^O".to_owned(),
        "    @fail as F      -> ^F".to_owned(),
        "mid2(G0: @ok(...) | skipped, G1: @ok(...) | skipped) -> @ok(Text, Text) | skipped | @fail(Number, Text, Text)"
            .to_owned(),
        "  g0: match G0".to_owned(),
        "    skipped         -> ^skipped".to_owned(),
        "    @ok             -> g1".to_owned(),
        "  g1: match G1".to_owned(),
        "    skipped         -> ^skipped".to_owned(),
        "    @ok             -> work".to_owned(),
        "  work: $ true".to_owned(),
        "    @ok as O        -> ^O".to_owned(),
        "    @fail as F      -> ^F".to_owned(),
    ];
    let mut diamond_branches = vec!["p0: leaf".to_owned()];
    for i in 1..168usize {
        if i < 3 {
            diamond_branches.push(format!("p{i}: mid1(G0) < p0(@ok as G0 | skipped as G0)"));
        } else {
            let d1 = i / 3;
            let d2 = (i / 2) - 1;
            if d1 == d2 {
                diamond_branches.push(format!("p{i}: mid1(G0) < p{d1}(@ok as G0 | skipped as G0)"));
            } else {
                let (lo, hi) = if d1 < d2 { (d1, d2) } else { (d2, d1) };
                diamond_branches.push(format!(
                    "p{i}: mid2(G0, G1) < (p{lo}(@ok as G0 | skipped as G0), p{hi}(@ok as G1 | skipped as G1))"
                ));
            }
        }
    }
    diamond_lines.push(format!("check = run-all({})", diamond_branches.join(" & ")));
    let diamond_src = diamond_lines.join("\n") + "\n";
    let diamond_program =
        Program::of(machine::parse(&diamond_src).unwrap(), &BTreeMap::new()).unwrap();
    assert!(diamond_program.check_all(&BTreeMap::new()).is_empty());
    let diamond_flat = diamond_program
        .flatten(Some("check"), &BTreeMap::new())
        .unwrap();
    assert!(diamond_flat.check().is_empty());
    let diamond_count = diamond_flat
        .states()
        .values()
        .find_map(|step| match &step.does {
            Does::Parallel(branches) => Some(branches.len()),
            _ => None,
        });
    assert_eq!(diamond_count, Some(168));
}
