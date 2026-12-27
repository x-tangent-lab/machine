# machine

Describe state machines in a language of their own, load their files into one flat machine, check it, explore every path it can take, draw it, run it, and write the files in one layout.

This describes the crate as it is on `main` (`schema_version = 1`). For the formal mathematical semantics see [reference/model.md](reference/model.md); for a progressive tutorial and cookbook see [guide.md](guide.md); for the JSON wire format see [reference/ir.md](reference/ir.md); for architectural rationale see [adr/](adr/).

## Scope

- Read machines written in files of the machine language: modules and imports, types, machines with their headers, states, arms and patterns.
- Load the files into one flat machine, every call copied in where it is made, and refuse what is wrong with its file and line.
- Check the flat machine: every state can reach an end, and no loop is left once the caps that bound it are used up.
- Explore the flat machine without doing any work, draw it as a graph in DOT, and print it as JSON.
- Run the flat machine: step by step, from positions that are data, or as a whole run, with the work and the waits done by the caller.
- Run work as commands, and answer a wait with a shell command.
- Write a machine file in one layout, which changes nothing it means.
- Let a program build machines in code: the syntax tree of a file is public.
- It does not know what data means, or what a wait is for. Both are for the caller.
- It does not build arbitrary new machines during a run. Every state graph and arm is known and verified when the files load (dynamic `for`/`each` and stateful folds instantiate a statically checked body over a runtime list).
- A work state (`$`, `[…]`, `{…}`) or a wait (`?`) may carry a time limit, as a duration literal (`10m`) or a machine parameter holding a duration (`TIMEOUT`); work commands that exceed their limit have their process group terminated and end with `@timeout`.
- It does not let independent concurrent branches communicate mid-flight (downstream DAG branches receive outcomes and typed values from earlier branches once they finish).

## Rules

The README holds the examples, and the tests run those that are in code. The machine text shown below is copied from the README, from `src/std.machine` and from the machines of `tests/factory`.

### A first look

Two files of the README: a note is written, checked, and fixed until the checks pass, three times at most.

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

- `use checks: empty, todo` imports two machines of the file `checks.machine`.
- `change -> @ok | @fail(...)` is a header: the machine `change` takes no parameter, and ends with a success that carries no value, or with a failure that carries any values.
- `@fail as F -> ^F`, before the first state, is a shared arm: it takes any failure whole, as `F`, and ends the machine with it.
- `write` is the first state, where a run starts. `$` gives the rest of its line to the shell.
- `verify[3]: empty, todo` runs two machines one after the other. Its cap is 3: the fourth time a run enters it, it takes its `@exhausted` arm instead.
- `@fail(found, LINES) -> fix(LINES)` takes a failure of two values whose first is the text `found`. The second is taken as `LINES` and given to the state `fix`.
- `fix(LINES)` is a state with a parameter. Its command finds the value in its environment, as `"$LINES"`.
- The step of `publish` is an argument list, run with no shell.
- `^@ok` ends the machine with a success.
- `empty` is a machine of one step.
- `@ok(LINES, *)` takes a command that succeeded: its output is taken as `LINES`, and its errors are not looked at.
- `@fail(1, ...)` takes a command that ended with exit status 1, whatever it wrote.

### Files, modules and imports

- A machine file is a text whose name ends with `.machine`. A file is a module, and a folder is a namespace.
- A file holds its imports first, then its definitions: types and machines, in any order.
- A file sees its own definitions and what it imports. Nothing else is in sight.
- An import is the word `use` and the path of a module, on a line of its own. It takes one of four forms:

| Written | What the file sees |
| --- | --- |
| `use lib.checks.rust` | the module whole, under the last name of its path: `rust.quick` |
| `use lib.checks.docs as doc` | the module whole, under another name: `doc.links` |
| `use .github: Pr, open-pr` | the type `Pr` and the machine `open-pr` that the module defines |
| `use bots: bot, other-bot as cubic` | the machine `bot`, and the machine `other-bot` under the name `cubic` |

- A module is imported whole, with `as` or without, or by the names of what it defines. An import that does both is refused.
- A type that an import renames takes a type's name.
- The path of a module is names joined by dots. The last name is the file, without `.machine`, and the names before it are folders: `lib.checks.rust` is the file `lib/checks/rust.machine`.
- A path that starts with no dot starts at a root. The roots are the folder of the entry file, then the roots that the caller gives, in their order.
- A path that starts with one dot starts at the folder of the importing file. Each dot more goes one folder up: `use ..tools: notify`.
- A module that is found under two roots is refused. The same folder given twice counts as two roots.
- A module that is found under no root is refused, with the roots that were tried. When a folder has its name, the message says that a folder is not a module.
- A module file and a folder of the same name, side by side on the path of an import, are refused.
- The module `std` is the standard library. It ships inside the library and is always found: `use std: all`. When a file imports it, a root that holds a file `std.machine` is refused.
- Each module is loaded once, however many files import it. Files may import each other.
- A machine written inside another machine cannot be imported.
- A name of a file stands for one thing. Two definitions of one name are refused, and so is a module imported whole under the name of a definition, and a name that an import gives to a second thing.
- An import that the file never uses is refused.

### Types

- Every value has a type, which is known when the files load.

| Type | Holds | Written as a value |
| --- | --- | --- |
| `Text` | text | a lowercase word, as `squash`, or quoted text, as `"--lib"` |
| `Number` | a whole number | `3` |
| `[Text]`, or a list of any other type | a list | read from JSON by a pattern, or taken from machines side by side |
| a record, as `Pr` | named fields, each with its type | `Pr(NUMBER, URL)`, or read from JSON by a pattern |
| an outcome, or a list of outcomes | a kind or a name, with the values it carries | taken whole by a pattern with `as` |

- A value is also written as a name in capitals, which is a value that the place sees, or as one field of a record: `PR.number`.
- A word and quoted text are always `Text`, and a number is always `Number`. A `Number` given where `Text` is expected is refused, and so is text given where a `Number` is expected.
- A record is defined in a file and imported like a machine: `type Pr = (number: Number, url: Text)`. The names of its fields are lowercase.
- Two record types with the same fields are two types. A record fits its own type only.
- A record is made by its type's name and its fields between parentheses, by position or by name: `Pr(NUMBER, URL)`. Every field is given, each with a value of its type.
- A type of outcomes lists outcomes, joined by `|`: `@ok(created, Pr) | @ok(exists, Pr) | @fail(...)`.
- An outcome of a type is a kind, `@ok`, `@fail`, `@exhausted`, `@timeout` or `@blocked`, or a lowercase name of a machine's own, as `handed-over`. Between its parentheses, each value is a type, or a literal: a lowercase word, a number, or quoted text.
- In a type, an outcome without parentheses carries no value: `@ok` is a success with no value.
- In a type, `...` between the parentheses means any values, whatever else stands there: `@fail(...)` is a failure with any values.
- `[@ok(...) | @fail(...)]`, with one type between the brackets, is a list of any number of such outcomes. Several types separated by commas are a list of exactly those, in that order.
- A type of outcomes can have a name: `type Review = @ok | handed-over | @fail(...)`.
- The type of a machine is the types of the values it is given, between parentheses, then `->` and its outcomes: `(Pr) -> Review`. A machine that is given no value writes its outcomes alone.
- An outcome fits a type when one outcome of the type has its kind or name and takes its values: as many, each of a type that fits, each literal equal.
- `@fail(...)` in a type does not take `@exhausted` or `@timeout`: in a type, only their own names do. `@blocked` fits `@fail` and `@fail(...)` so DAG branches pass into combinators such as `all` and `any`.
- A value whose type only the run knows, as what data ends with or a value that `...` stands for, fits any type.

### Machines and their headers

- A machine is a function. Its header names it, then optional outcome type parameters between angle brackets (`<Out>`, `<Ok: @ok(...), Err: @fail(...)>`), then its parameters between parentheses, then `->` and every outcome it ends with.
- An outcome type parameter starts with a capital letter and holds lowercase, like a type name. It may declare an upper bound after `:` (`Ok: @ok(...)`); omitting the bound allows any outcome (`*`). A type parameter cannot be `Text`, `Number`, a type defined or imported in the same file, or already in sight, and one that nothing uses is refused. At a call site, each type parameter is inferred from the arguments' outcomes (defaulting to empty when no argument produces a matching outcome) and substituted into the machine's return outcomes.
- After the header comes `=` and one step, on the same line, or states, on the lines under it.
- A machine with no parameter leaves the parentheses out.
- A value parameter is a name in capitals. It is `Text` unless it says its type: `PR: Pr`, `NUMBER: Number`.
- A machine parameter is a lowercase name, `:`, and the type of the machine: `bots: (Pr) -> @ok(...) | @fail(findings, [Text]) | @fail(...)`.
- A parameter may have a default, after `=`: `METHOD = squash`, `human: (Pr) -> @ok | @fail(changes) | handed-over = ask-human`. A parameter with a default can be left out of a call.
- A default is read where its machine is written, and sees the parameters written before it.
- A header may go over several lines between its parentheses.
- A machine of one step is its name, `=` and its step, with nothing under it: `build = $ cargo build --quiet`, `quick = all(build & clippy)`. It ends with what its step ends with.
- A machine of one step may write its outcomes before `=`. When its step is a command line, an argument list, data or a wait, and another machine calls it, its step may end only with what the header lists, and the caller sees what the header lists.
- A machine with states writes its outcomes. One that does not is refused.
- Under the header of a machine with states come its shared arms, then its states, then the machines written inside it. It has at least one state.
- Every end of a machine with states gives an outcome that its header lists, and every outcome that its header lists is given by one of its ends.
- No machine runs itself, through any chain of calls. One that does is refused when the files load.

A machine with typed parameters, a default, states with parameters, a cap, a machine inside it and a wait, from `tests/factory`:

```machine
# Merges once a person said so, and only at the head that person saw.
merge(PR: Pr, METHOD = squash) -> @ok | @fail(declined) | @fail(...)
  @fail as F                    -> ^F

  # Three moves of the head while the person decides: give up.
  seen[3]: head(PR.url)
    @ok(SEEN, *)                -> asking(SEEN)
    @exhausted                  -> ^@fail(declined)
  asking(SEEN): confirm(SEEN)
    @ok                         -> now(SEEN)
  # A pull request closed meanwhile has no head.
  now(SEEN): head(PR.url)
    @ok(NOW, *)                 -> same(SEEN, NOW)
    @fail                       -> ^@fail(declined)
  # The head moved since the question: ask again.
  same(SEEN, NOW): $ test "$SEEN" = "$NOW"
    @ok                         -> land(NOW)
    @fail                       -> seen
  land(NOW): ["gh", "pr", "merge", "{{PR.url}}", "--{{METHOD}}", "--match-head-commit", "{{NOW}}"]
    @ok                         -> ^@ok

  # Asks the person, three times at most. A no ends the merge itself, and
  # so does no answer: a day passed, or the answering command failed.
  confirm(SEEN) -> @ok
    ask[3]: ? "Merge #{{PR.number}} at {{SEEN}}? Answer \"merge\" or \"no\"." 1d
      @ok(merge)                -> ^@ok
      @ok(no)                   -> ^^@fail(declined)
      @ok                       -> ask
      @fail                     -> ^^@fail(declined)
```

### States

- A state is a function too. It is written as its name, its parameters if it has any, its cap if it has one, its time limit if it has one, `:` and its step. Its arms follow, each on a line, indented deeper.
- The first state of a machine is where a run of it starts. It takes no parameter.
- The parameters of a state are values only. Each is `Text` unless it says its type, and may have a default.
- An arm that leads to a state gives it its parameters: `asking(SEEN)`.
- A state with parameters, a cap and a time limit writes them in that order: `ask(TITLE)[5] 10m:` or `run[MAX] TIMEOUT:`.
- A state time limit applies to work states (`$`, `[…]`, `{…}`) only; wait limits stay after `? …`, and calls or parallel lists take none. A time limit is a positive length of time (`10m`) or a machine `Text` parameter holding a length of time (resolved when the files load; bare duration literals such as `TIMEOUT = 10m` also evaluate as `Text`). Adding a time limit adds `@timeout` to what the state can end with.

### Machines inside a machine

- A machine can be written inside a machine with states: after the parent's states, at their indentation, with a header and states of its own, deeper.
- Only the states of the machine it is written in call it.
- It sees the parameters of its parent, values and machines. It does not see the parameters of the state that calls it: what it needs of them is given, as `confirm(SEEN)`.
- `^` ends it, and the state that called it takes the outcome. Its header lists what its `^` gives.
- `^^` ends it and its parent, with an outcome that the parent's header lists.
- A machine may be written inside a machine that is itself inside another. Each `^` more ends one machine more.
- An end with more `^` than there are machines to end is refused.

### What each part sees

| Part | Sees |
| --- | --- |
| A state | the parameters of its machine, and its own |
| An arm | what its state sees, and the values its pattern takes |
| A machine inside a machine | its own parameters, and those of every machine around it |
| A machine written in place, as an argument | the values where it is written, and its own parameters |

- A value is set once and never changes.
- A name is taken once: a parameter of a state, a name that a pattern takes, or a parameter of a machine written in place cannot be a name that is already in sight there.
- A value that a part does not see is refused where it is written.
- A parameter that nothing uses is refused. A command line uses a value when it reads `$NAME` or `${NAME}`.
- A parameter cannot take a name that the system uses: `PATH`, `HOME`, `SHELL`, `USER`, `PWD`, `IFS`, `LANG`, `TERM`, `TMPDIR`, `TZ`, `CDPATH`, and any name that starts with `LC_` or `MACHINE_`.

### Arms

- An arm is patterns, `->`, and where it leads. A state's arms say where each outcome of its step goes.
- Nothing goes on by itself: a success has an arm, as every other outcome has.
- The first arm that matches takes the outcome: the state's own arms, top to bottom, then the shared arms of its machine, top to bottom.
- The kinds sit in one hierarchy:
  - `*` takes anything;
  - `@` takes any success or failure: `@ok`, `@fail`, `@exhausted`, `@timeout` and `@blocked`;
  - `@fail` takes every failure, `@exhausted`, `@timeout` and `@blocked` included;
  - a name of a machine's own, as `handed-over`, is neither a success nor a failure: only its own name and `*` take it.
- The arms of a state take every outcome that its step can end with. An outcome that no arm takes is refused when the files load.
- Every arm can match. One that cannot is refused: because the arms above it take all that it could, or because the step never ends with what it names.
- What reaches an arm is what the arms above it left. A name that its pattern takes has the type of what is left there.
- Text that comes from outside, as what a command wrote or the answer to a wait, is never all taken by literals: an arm with a name, `*`, `...` or no parentheses takes the rest.
- A state whose step is data has a `*` arm, since data can end with anything.
- The arms of a state that runs a machine are checked against what that machine can end with where it is used. When the step invokes a machine parameter, reachability and exhaustiveness are checked against the parameter's declared outcomes so stricter machines fit without breaking the callee, while the call itself returns the specialized outcomes produced for its arguments.
- An arm runs no work. A command between two states is a state of its own.

Where an arm leads:

| Written after `->` | Where it leads |
| --- | --- |
| `publish` | the state `publish` of the same machine |
| `fix(LINES)` | the state `fix`, given its parameters |
| `^@ok`, `^handed-over` | the end of the machine, with that outcome |
| `^@ok(PR, BRANCH)`, `^@fail(findings, NOTES)` | the end, with values that the arm sees |
| `^F` | the end, with an outcome that the pattern took whole, as it is |
| `^` | the end, with the outcome that the arm took, as it is |
| `^^@fail(declined)` | the end of the machine and of the machine it is written in |

- A state is given its parameters as a call gives arguments: by position, then by name, and a parameter with a default can be left out.
- The values of an end are values that the arm sees: a word, a number, quoted text, a name in capitals, a field, or a record made there, as in `^@ok(created, Pr(NUMBER, URL))`.
- A word or a number written in an end is that literal: `^@fail(given-up)` gives what a header lists as `@fail(given-up)`. Quoted text and names in capitals are values of their type.
- `@exhausted` and `@timeout` never end a machine with states. An end that could give one of them, as `^F` where `F` may be `@exhausted`, is refused: an arm takes them by name first, and leads to a state or to an outcome that the header lists.
- A shared arm is written before the first state. Every state of the machine tries the shared arms after its own.
- A shared arm that no state can reach is refused. One that only some states reach is not.
- Shared arms do not reach the states of a machine that a state calls.
- An arm on a parallel state (or on a state running a list-typed machine parameter) may be prefixed with `!` to make it an early-exit arm, as `![..., @fail as F, ...] -> ^F`. Early arms must appear before normal arms, cannot be shared arms, must use list patterns with no whole-list `as` binding and at least one non-`...` field, and cannot end with bare `^`. While branches are still running, each completion (and entry, if an immediate branch such as `()` completes) tests early arms against the partial list of finished branch outcomes: `...` skips unfinished branches, while concrete patterns require a finished outcome. When an early arm matches, the parallel state exits immediately without waiting for the remaining branches, and `Flat::run_with` cancels obsolete branch tasks.

### Patterns

- A pattern is matched against an outcome, against a list of outcomes or values, or against a runtime value in a `match` state.

| Pattern | Matches |
| --- | --- |
| `@ok` | any success, whatever it carries |
| `@ok(yes)` | a success whose one value is the text `yes` |
| `@ok(passed, *)` | a success of two values, the first the text `passed` |
| `@fail(3, NOTES, *)` | a failure of three values: the number 3, one taken as `NOTES`, and any |
| `@fail(124, ...)` | a failure whose first value is 124 |
| `@fail(..., ERR)` | a failure whose last value is taken as `ERR` |
| `@fail(*, ..., ERR: Text)` | a failure of two values or more, the last a text, taken as `ERR` |
| `@ok(PR: Pr, *)` | a success of two values, the first of which reads as a `Pr`, taken as `PR` |
| `handed-over` | that outcome |
| `@` | any success or failure |
| `*` | anything |
| `@fail as F` | any failure, taken whole as `F` |
| `@timeout \| @exhausted` | either |
| `[@ok, *]` | a list of two outcomes, the first a success |
| `[..., @fail as F, ...]` | a list that holds a failure: the first one is taken as `F` |
| `[...] as OKS` | any list, taken whole as `OKS` |
| `"prod"`, `0`, `-1` | a literal text or number value (in `match` or inside lists/outcomes) |
| `PR: Pr`, `N: Number`, `X` | a value read/checked as a type, or bound whole as `X` |
| `[]`, `[ONLY]`, `[FIRST, ...]` | an empty, singleton, or non-empty list of values or outcomes |

- A kind or a name without parentheses matches whatever values the outcome carries. With parentheses, the values are matched by position, and there are as many values as places, unless `...` stands among them.
- A place of an outcome's parentheses holds one of these:
  - a literal: a lowercase word or quoted text, which matches that text, or a number, which matches that number. `3` does not match the text `3`;
  - a name in capitals, which takes the value;
  - a name in capitals with a type, as `NOTES: [Text]`, which takes the value when it reads as that type;
  - `*`, any one value;
  - `...`, any number of values, none included, at the start, in the middle or at the end;
  - a pattern that starts with a kind, `@` or `[`, for a value that is an outcome or a list.
- A name with a type reads text as JSON, unless the type is `Text`: a whole number for `Number`, an array for a list, an object for a record. An object needs every field of the record, each of its type, and may hold more.
- A name with a type takes a value that is not text when the value is of that type already.
- When a value does not read as the type, the pattern does not match, and the next arm is tried. So a name with a type other than `Text` never takes all text: an arm after it takes the rest.
- A list is matched place by place: `[@ok, *]` takes a list of exactly two. In a list, a lowercase word is the name of an outcome, not a literal.
- `...` stands once between the parentheses or brackets of a pattern. `[..., P, ...]` is the one form with two: it matches when an element matches `P`, and takes the first that does.
- `as` and a name in capitals, after a pattern, takes the whole outcome or the whole list.
- Patterns joined by `|` match when one of them does. Each of them takes the same names.
- A name is taken once in a pattern.
- A literal matches the whole value: the whole of what a command wrote, without its last line break.

### Steps

A step is what a state does, or the one step of a machine. Each ends with an outcome whose type is known when the files load.

| Step | Written | Ends with |
| --- | --- | --- |
| A command line | `$ cargo build --quiet` | `@ok(Text, Text) \| @fail(Number, Text, Text)`: its output and errors, or its exit status, output and errors |
| An argument list | `["cp", "note.txt", "published.txt"]` | the same |
| Data | a JSON object | anything: only the run knows |
| A wait | `? "Release {{VERSION}}?" 1h` | `@ok(Text)`, the answer; `@fail`, with no value; or `@timeout` |
| A call | `head(PR.url)` | what the header of the machine lists, after the new names of the call |
| Machines side by side | `rust-checks & doc-checks` | the list of their outcomes, in the order written |
| Dynamic fan-out | `deploy(T) for T in TARGETS` | `[Out]`: the list of outcomes of running the body once per element of the runtime list side by side (`[]` when empty) |
| Sequential iteration | `deploy(R) each R in REGIONS` | `[Out]`: the list of outcomes of running the body once per element of the runtime list one after another (`[]` when empty) |
| Stateful fold | `apply(F, CUR) each F in FILES with CUR = BASE` | `@ok(T) \| Rest`: threads `CUR` from `BASE` through each `@ok(NEXT)` of the body, stopping early on any non-`@ok` (`@ok(BASE)` when empty) |
| Value / outcome match | `match PR.env`, `match REGIONS`, `match RES` | synchronous dispatch of a value (`Text`, `Number`, `[T]`, record, or bound outcome) against the state's arms with full exhaustiveness and reachability checking |
| Machines one after the other | `empty, todo` | the outcome of the last one that ran |
| `()` | `()` | `@ok` |

- A state with a cap can also end with `@exhausted`. A work state with a time limit can also end with `@timeout`.
- A command line is `$` and the rest of the line, which the shell runs as it is written. A line that ends with `\` goes on with the next line.
- An argument list is quoted texts between brackets, separated by commas. Its first text is the program, and the others are its arguments. It is run with no shell, and may go over several lines.
- Exit status 0 is `@ok`. Any other is `@fail`, with the status as its first value.
- What a command writes as output and as errors comes back as text, each without its last line break.
- Data is a JSON object, over several lines when needed. The program that runs the machine does it, and gives the outcome it ended with.
- A wait is `?`, then what it is about, as quoted text or as a JSON object, then its limit, if it has one: a positive length of time (`1h`, `7d`, `1h30m`) or a machine parameter holding one (`TIMEOUT`).
- A wait ends with `@ok` and the answer, as text. Its arms say what each answer means: `@ok(no)` takes the answer `no`.
- A wait ends with `@fail`, with no value, when the command that answers it fails, and with `@timeout` when its limit passes.
- A wait with no limit waits for as long as it takes.
- Machines joined by `&` run side by side. A branch may gate its start on earlier branches with `< Dep`, where `Dep` is a predecessor `name` (defaulting to `@ok`), an outcome-filtered predecessor `name(P1 | P2)` (matching non-list outcome patterns such as `@ok | skipped`, `*`, `@fail`, or `@ok(ready, *)`), a conjunction `(d1, d2)` (wait for every sub-dependency), or a disjunction `(d1 | d2)` (start as soon as any sub-dependency matches; mixing `,` and `|` requires parentheses). Patterns inside `name(...)` may bind values (including typed JSON readings `PR: Pr` and `as NAME`), bringing those names into scope for the branch term on the left of `<`; alternatives joined by `|` inside `name(...)` or across `Dep::Any` must bind the same names with compatible types, duplicate names across `,` (`Dep::All`) or shadowing outer values or unused bindings are refused, and multi-branch item-expanded predecessors cannot bind scalar names. Predecessors must appear earlier in the `&` list (enforcing topological order and acyclicity), edge patterns must be reachable and non-redundant, and branches whose gate cannot be satisfied in any consistent run (including contradictory diamonds) are refused. At runtime, gates evaluate in Kleene 3-valued logic: a branch starts as soon as its gate becomes `True` (receiving any matched bindings as `@dag:<NAME>` slots) and becomes `@blocked` without starting as soon as its gate becomes `False`. The step ends once every branch has ended or been blocked, with the list of their outcomes in the order written.
- When a pattern `[..., P, ...]` searches a DAG outcome list left-to-right (as `std: all` does with `[..., @fail as F, ...]`), `@blocked` is never reachable as the first match when every falsifying path of the branch's dependency gate guarantees an earlier branch already matched `P`; positional patterns also prune DAG-inconsistent combinations (`[@ok, @blocked]`, `[@fail, @ok]`, and contradictory or tautological diamonds).
- Machines separated by commas run one after the other, while each ends with `@ok`. The step ends with the outcome of the last one that ran: the first that is not a success, or that of the last machine.
- `&` and `,` are not mixed without parentheses. A list inside a list of the same kind is taken into it: `all-checks = all(rust-checks & doc-checks)` gives `all` one list.
- In a sequence, a list of machines side by side or a list-returning `for`/`each` loop is refused, since a list is not a success: `all`, `any`, `fail-fast` or `race` of the standard library joins it first. A stateful fold (`each ... with`) ends with a single outcome (`@ok(T) | Rest`) and composes directly inside sequences, `&` / `<` DAGs, `retry`, and `with-cleanup`.
- `term for ITEM in LIST` runs `term` side by side once for each element of `LIST` evaluated at runtime (`[T]` or a list of outcomes), binding each element to `ITEM` (which cannot shadow an outer value, take a system name, or go unused). It ends with `[Out]` in element order, or `[]` when `LIST` is empty. `for` and `in` are parsed contextually and are not reserved keywords. It composes directly with `all`, `any`, `fail-fast`, `race`, `!` early-exit arms, waits, `save`/`resume`, nested `for`, and `&` / `<` DAGs.
- `term each ITEM in LIST` is the sequential counterpart to `for`: it runs `term` one element at a time in list order and ends with `[Out]` (`[]` when empty). Early-exit (`!`) arms (and `std: fail-fast` / `race`) are checked after each element finishes, stopping before later elements are started. `each` and `with` are parsed contextually and are not reserved keywords.
- `term each ITEM in LIST with ACC = INIT` threads a typed accumulator `ACC` starting at `INIT` (of type `T`) sequentially across `LIST`. Both `ITEM` and `ACC` are bound in `term` (`ITEM != ACC`, neither shadows an outer value or takes a system name, and both must be used). Every `@ok` outcome that `term` can end with must carry a single value fitting `T`, and `term` must be able to end with `@ok(T)`. At runtime, `@ok(NEXT)` advances `ACC` into the next element, any non-`@ok` outcome stops iteration immediately with that outcome, and an empty list ends immediately with `@ok(INIT)`. Its static outcome space is `@ok(T) | Rest` (where `Rest` is every non-`@ok` outcome of `term`). `!` early-exit arms do not apply to folds.
- `match EXPR` (in a state of a machine with states) evaluates a value expression (`Text`, `Number`, `[T]`, record, record field, template string, or bound outcome) synchronously on entry without creating a pending task, and dispatches directly against the state's arms. `match` is parsed contextually when followed by a value expression (a value name, field access, text literal, number literal, or record constructor) and is not a reserved keyword. Arms receive full exhaustiveness and reachability checking (including duplicate literal detection, list-length coverage across `[]` / `[ONLY]` / `[FIRST, ...]`, typed JSON readings such as `PR: Pr`, and exact outcome spaces for bound outcomes). `match` states respect visit caps on cycles, take no time limit or `!` early-exit arms, and cannot end a machine with bare `^` unless matching an outcome value.
- `()` does nothing and ends with `@ok`.

A machine whose step is data, from `tests/factory`. What data ends with is known only during the run, so each value is read with its type, and `*` takes the rest:

```machine
agent(ROLE, PROMPT) -> @ok(Text) | @fail(refused, Text) | @fail
  work: {
      "role": "{{ROLE}}",
      "prompt": "{{PROMPT}}",
      "sandbox": true
    }
    @ok(SUMMARY: Text)          -> ^@ok(SUMMARY)
    @fail(refused, WHY: Text)   -> ^@fail(refused, WHY)
    *                           -> ^@fail
```

### Calls

A call names a machine and gives it its arguments between parentheses. From `tests/factory`:

```machine
rust-checks = rust.quick
  & rust.fmt(@fail(unformatted) -> @fail(changes))
  & rust.test(FLAGS = unit: "--lib" & doctests: "--doc")
doc-checks = doc.links(@fail -> @ok) & doc.spelling
all-checks = all(rust-checks & doc-checks)

# The bots that review a pull request: two of them in two modes, and
# another vendor's. A broken bot blocks nothing.
reviewers(PR: Pr) = all(
  bot(PR.number, BOT = claude & codex, MODE = fast & deep, @fail(broken, ...) -> @ok)
  & cubic(PR.number)
)
```

- A call with no argument leaves the parentheses out: `rust.quick`.
- A name with a dot is a machine of a module that the file imports whole: `rust.quick`.
- A name alone is, in this order: a machine parameter in sight, a machine written inside the machines around, or a machine that the file defines or imports.
- Arguments follow Python's rules. Those by position come first, in the order of the header. Those by name follow, in any order. A parameter with a default can be left out.
- A positional argument after a named one, a parameter given twice, a name that the header does not have, more arguments than parameters, and a parameter with no default that is left out are each refused.
- The parameter says what an argument is. Given to a value parameter, `claude & codex` are items and `squash` is a text. Given to a machine parameter, `build & clippy` is a list of machines and `ask-human` is a machine.
- A value parameter is given a value of its type: a word, quoted text, a number, a name in capitals, a field as `PR.number`, or a record made there. Or it is given items.
- Names in an argument are those of the file where the argument is written, and its values are those in sight there.

Machines as arguments:

| Written | Gives the parameter |
| --- | --- |
| `bots = reviewers`, `checks = all-checks` | a machine, by its name |
| `all(quick & test)`, `all(rust-checks & doc-checks)` | a call, or a list of machines |
| `()` | nothing to do, which succeeds |
| `review(PR) = review(PR, bots = reviewers)` | a machine written in place, with its own parameters |

- When a parameter is called with values, a machine given to it by its name takes them, in their order, as its first parameters. Its other parameters, values or machines, have defaults, and the name is not itself a parameter.
- A call or a list of machines takes no value: when the parameter is called with values, it is refused. `()` is accepted for any machine parameter (including ones that take values), doing nothing and ending with `@ok`.
- A machine written in place is the name of the parameter, its own parameters in capitals between parentheses, `=`, and what it runs. It has as many parameters as the type of the parameter names values, in their order. What it runs sees them, and the values where it is written.
- In `review(PR) = review(PR, bots = reviewers)`, the name before `=` is the parameter that is given, and the name after it is the machine that the file imports.
- A machine fits its parameter when each outcome it can end with, after its new names, fits the parameter's outcomes. One that does not is refused where it is given.
- A machine parameter is called with values by position only, as many as its type names, each of its type.
- A machine parameter of the machine that a run starts takes its default. One that has none stays open: it can end with any outcome of its type, the machine can be checked, explored and drawn, and no run does it.

### Items

- Items given to a value parameter make one call run several times, once for each item, with the item as the value. Every run is known when the files load.
- An item is a lowercase word, which is its own text, or a name and its text: `unit: "--lib"`.
- Items joined by `&` run side by side, and the step ends with the list of their outcomes: `spell(DICT = en & fr)`.
- Items between parentheses, separated by commas, run one after the other, as machines separated by commas do.
- Two arguments with items run every combination, the first argument changing slowest: `BOT = claude & codex, MODE = fast & deep` is four runs. They are all side by side, or all one after the other.
- Each run is named after its items, as `bot/codex/deep`. Two items of one name in one argument are refused.
- Each run takes the new names of the call.
- Nothing is filled into the text of an item.

### New names for outcomes

- A call can give new names to the outcomes of what it calls. Each is written between the parentheses of the call, as an arm: patterns, `->`, and an outcome.
- `rust.fmt(@fail(unformatted) -> @fail(changes))` turns one failure into another. `doc.links(@fail -> @ok)` turns every failure into a success.
- The right side is an outcome made of values, which may use what the pattern took, or a name that the pattern took whole.
- The first new name that matches is applied. An outcome that none matches stays as it is.
- A new name that can never match is refused.
- The arms of the calling state, and what fits a parameter, see the outcomes after their new names.
- New names are not given to a machine of one step that runs machines: they are given where it calls.

### Values in work

- A command finds in its environment every value in sight where it is written, under the value's name: `"$BRANCH"`. Records and outcomes stay out.
- In the environment and in text, a number is written in decimal, and a list one element a line.
- `{{!NAME}}` pastes a value into a command line, as shell code, on purpose. It is written in a command line only.
- `{{NAME}}` alone is refused in a command line.
- `{{NAME}}`, and `{{PR.number}}` for a field, are filled in quoted text given as a value, in the texts of an argument list, in the texts of data, and in what a wait is about.
- In an argument list, a text that is one `{{NAME}}` alone, where the value is a list, gives one argument for each element.
- In data or a wait's JSON payload, a JSON string that is solely `"{{NAME}}"` or `"{{PR.field}}"` emits the value's native JSON representation (`Number` as a JSON number, `[T]` as a JSON array, a record as a plain JSON object of its fields, `Text` as a JSON string). Any string with surrounding text (such as `"PR #{{COUNT}}"`) stays a formatted string.
- Outside standalone JSON data slots, a record is never filled in whole, and never read whole by a command line: one of its fields is named.
- `{{{{` writes `{{`. Braces that hold no value's name are left as they are.
- A file is read before any value is filled in, and a filled value is never read again: no value adds a state, an arm or a `{{NAME}}`.
- A value that is known when the files load is filled in then, so that checking, exploring and drawing show it. A value that the run gives is filled in when the state that uses it starts.

A machine that pastes a value into its command line, and takes a limit from `timeout`, from `tests/factory`:

```machine
# FLAGS is pasted into the line, to add options. Tests that time out run
# once more; twice, they are flaky.
test(FLAGS = "") -> @ok | @fail(flaky) | @fail(...)
  run[2]: $ timeout 10m cargo test --quiet {{!FLAGS}}
    @ok                         -> ^@ok
    @fail(124, ...)             -> run
    @exhausted                  -> ^@fail(flaky)
    @fail as F                  -> ^F
```

A machine that reads JSON into a record, makes a record, and has a command line that goes on, from `tests/factory`:

```machine
# Finds the pull request of a branch, or opens one as a draft.
open-pr(BRANCH, TITLE) -> @ok(created, Pr) | @ok(exists, Pr) | @fail(...)
  @fail as F                    -> ^F

  # `.[0]` is null when the branch has none, which is no `Pr`.
  find: $ gh pr list --head "$BRANCH" --json number,url --jq '.[0]'
    @ok(PR: Pr, *)              -> ^@ok(exists, PR)
    @ok                         -> create
  # `gh pr create` prints the address of the pull request it opened.
  create: $ gh pr create --draft --head "$BRANCH" --title "$TITLE" \
      --body "Opened by the factory."
    @ok(URL, *)                 -> number(URL)
  number(URL): $ basename "$URL"
    @ok(NUMBER: Number, *)      -> ^@ok(created, Pr(NUMBER, URL))
    @ok(OUT, *)                 -> ^@fail(no-number, OUT)
```

### Caps, and why every run ends

- A cap is a number between brackets after the name and the parameters of a state: `verify[3]`. It says how many times one call of the machine may enter the state.
- Once the state has been entered that many times, entering it again does not run its step: the state ends with `@exhausted`, which its arms take.
- `@exhausted` is a failure: a `@fail` arm takes it, unless an arm for it comes first.
- A cap counts the entries of its state in one call of its machine. Each call of a machine starts its counts from nothing, and so does a machine inside a machine.
- Side by side, each machine counts its own entries.
- A cap is from 1 to 4294967295.
- A cap can be a name in capitals between the brackets: a `Number` that the state sees and that is known when the files load, as a number written in a call, a default, or an argument of the run. A value that only an arm gives during the run is refused, and so is an argument that the run does not give.
- A cap bounds a loop only when its machine keeps running all along the loop. In `merge` above, the loop through `seen`, `asking`, `now` and `same` calls `confirm` anew each time, so the cap of `ask` starts again: the cap of `seen` is what bounds the loop.
- A loop that passes no such cap is refused. So is a cap whose `@exhausted` arm leads round to capped states only.
- Every run ends because no machine runs itself, so the calls nest to a fixed depth, and because a cap bounds every loop of each call.
- Two things are not proved: that a command ends, and that a wait with no limit is answered.

### The standard library

The module `std` holds seven machines, written in the language itself using bounded outcome polymorphism. This is the whole of `src/std.machine`:

```machine
# std.machine, shipped with the command

# Runs `jobs`, machines side by side. Succeeds with the list of their
# outcomes when every one succeeds; otherwise ends with the first failure
# in the order written, as it is.
all<Ok: @ok(...), Err: @fail(...)>(jobs: [Ok | Err]) -> @ok([Ok]) | Err
  run: jobs
    [..., @fail as F, ...]      -> ^F
    [...] as OKS                -> ^@ok(OKS)

# Runs `jobs` side by side. Ends with the first success in the order
# written, as it is; fails with the list of every failure when none
# succeeds.
any<Ok: @ok(...), Err: @fail(...)>(jobs: [Ok | Err]) -> Ok | @fail([Err])
  run: jobs
    [..., @ok as W, ...]        -> ^W
    [...] as FAILS              -> ^@fail(FAILS)

# Runs `jobs` side by side, cancelling the remaining branches as soon as any
# branch fails. Succeeds with the list of their outcomes when every one
# succeeds.
fail-fast<Ok: @ok(...), Err: @fail(...)>(jobs: [Ok | Err]) -> @ok([Ok]) | Err
  run: jobs
    ![..., @fail as F, ...]     -> ^F
    [...] as OKS                -> ^@ok(OKS)

# Runs `jobs` side by side, cancelling the remaining branches as soon as any
# branch succeeds. Fails with the list of every failure when none succeeds.
race<Ok: @ok(...), Err: @fail(...)>(jobs: [Ok | Err]) -> Ok | @fail([Err])
  run: jobs
    ![..., @ok as W, ...]       -> ^W
    [...] as FAILS              -> ^@fail(FAILS)

# Runs `job`, retrying on `@fail` up to `RETRIES` times (1 initial try plus
# `RETRIES` retries). Preserves the exact non-`@fail` outcome or the last
# failure once retries are exhausted.
retry<Out>(job: Out, RETRIES: Number = 2) -> Out
  try: job
    @fail as F                  -> again(F)
    * as R                      -> ^R
  again(LAST: Out)[RETRIES]: ()
    @ok                         -> try
    @exhausted                  -> ^LAST

# Runs `first`; if it fails, runs `second` instead. Preserves the exact
# success outcomes of both and the non-success outcomes of `second`.
fallback<Ok: @ok(...), Rest>(first: Ok | @fail(...), second: Ok | Rest) -> Ok | Rest
  first: first
    @ok as W                    -> ^W
    @fail                       -> second
  second: second
    * as R                      -> ^R

# Runs `body`, then always runs `cleanup` regardless of how `body` ended,
# returning `body`'s exact outcome.
with-cleanup<Out, Clean>(body: Out, cleanup: Clean) -> Out
  run: body
    * as R                      -> clean(R)
  clean(RESULT: Out): cleanup
    *                           -> ^RESULT
```

- Nothing in the language is made specifically for them: they use outcome type parameters, outcomes as values, list patterns with `...`, `!` early-exit arms, `as` for a whole outcome, caps, and machine parameters.
- They are imported like any machine: `use std: all, fail-fast, race, retry, fallback, with-cleanup`.
- `all` and `any` wait for every branch and pick the first failure or success in source order; `fail-fast` and `race` exit as soon as any branch fails or succeeds and cancel the remaining branches.
- `retry` retries `@fail` up to `RETRIES` times while returning non-`@fail` outcomes immediately and the last failure on exhaustion; `fallback` runs `second` when `first` fails and drops `first`'s failures from the return type; `with-cleanup` always runs `cleanup` and returns `body`'s exact outcome.
- At each call, type parameters are inferred from the arguments (and further refined for fixed parallel tuples/DAGs), so callers match the exact instantiated outcomes.

### Lexical rules

| Thing | Written | Rule |
| --- | --- | --- |
| A comment | `# …` | from a `#` at the start of a line or after a space, to the end of the line; never inside quoted text or a command line |
| A value's name | `PR`, `MAX_ROUNDS` | a capital first, then capitals, digits and `_` |
| A type's name | `Pr`, `Review`, `Text` | a capital first, then letters and digits, with a lowercase letter among them and no `_` |
| A lowercase name: a machine, a state, a module, a field, an item, an outcome of a machine's own, a word | `open-pr`, `handed-over` | a lowercase letter first, then lowercase letters, digits and `-` |
| A kind | `@ok`, `@fail`, `@exhausted`, `@timeout`, `@blocked`, `@` | these six only |
| A number | `3`, `-1`, `108` | optional `-` followed by digits: a signed 64-bit whole number |
| Quoted text | `"Dead links in the docs:\n{{DEAD}}"` | between double quotes, on one line; `\"`, `\\` and `\n` are the only escapes |
| A length of time | `1h`, `7d`, `1h30m` | numbers, each followed by its unit, written together: `s`, `m`, `h` and `d`, and the other units that the `humantime` crate reads |
| A command line | `$ cargo fmt` | `$` between spaces, outside brackets, then the rest of the line as it is |
| Data | a JSON object | JSON, from `{` to the `}` that closes it |
| Words of the language | `use`, `as`, `type` | no name is one of them |
| Symbols | `->` `^` `\|` `&` `<` `>` `,` `:` `=` `.` `*` `...` `?` `!` `(` `)` `[` `]` | |

- A lowercase name followed at once by a capital or `_` is refused: a name is lowercase, and a value's name is capitals.
- What a place holds is told by its case: at the head of a pattern or of an end, a lowercase name is an outcome of a machine's own; between the parentheses of an outcome, it is a literal.

### Lines and indentation

- A line that holds nothing, or a comment only, says nothing.
- Indentation is made of spaces. A tab is refused.
- Imports and definitions start at the margin.
- Under the header of a machine with states, the first line sets the indentation of its shared arms, of its states and of the machines inside it. The arms of a state are indented deeper than the state.
- A line goes on with the next one:
  - inside `(`, `[` or `{`, until the bracket closes;
  - when it ends with `&`, `,`, `|`, `=`, `->` or `<`;
  - when the next line starts with one of those and is indented deeper;
  - when it is a command line that ends with `\`.
- A command line goes on in no other way, and quoted text ends on its line.
- Blank lines and comments between the lines that go on are passed by.

### Grammar

`NL` ends a line, as the section above reads lines. `VALUE`, `Type`, `name`, `NUMBER`, `STRING` and `DURATION` are a value's name, a type's name, a lowercase name, a number, quoted text and a length of time. `LINE` is the rest of a line, and `OBJECT` a JSON object.

```
file     = { use } { typedef | machine }
use      = "use" path [ "as" name ] NL
         | "use" path ":" import { "," import } NL
path     = { "." } name { "." name }
import   = name [ "as" name ] | Type [ "as" Type ]

typedef  = "type" Type "=" ( record | outcomes ) NL
record   = "(" name ":" type { "," name ":" type } ")"

machine  = header "=" step NL
         | header NL { arm } state { state } { machine }
header   = name [ tparams ] [ params ] [ "->" outcomes ]
tparams  = "<" tparam { "," tparam } ">"
tparam   = Type [ ":" outcomes ]
params   = "(" [ param { "," param } ] ")"
param    = VALUE [ ":" outcomes ] [ "=" given ]
         | name ":" [ "(" [ type { "," type } ] ")" "->" ] outcomes [ "=" given ]
state    = name [ params ] [ "[" ( NUMBER | VALUE ) "]" ] [ DURATION | VALUE ] ":" step NL { arm }

outcomes = type { "|" type }
type     = "Text" | "Number" | Type
         | ( kind | name ) [ "(" [ tfield { "," tfield } ] ")" ]
         | "[" outcomes { "," outcomes } "]"
tfield   = "..." | name | NUMBER | STRING | outcomes
kind     = "@ok" | "@fail" | "@exhausted" | "@timeout" | "@blocked"

step     = "$" LINE
         | "[" STRING { "," STRING } "]"
         | OBJECT
         | "?" ( STRING | OBJECT ) [ DURATION | VALUE ]
         | expr
expr     = branch { "&" branch } | branch { "," branch }
given    = branch { "&" branch }
branch   = term { "for" VALUE "in" term } [ "<" ( name | "(" name { "," name } ")" ) ]
term     = "(" ")" | "(" expr ")"
         | name ":" STRING
         | name ":" term
         | [ name "." ] name [ args ]
         | VALUE [ "." name ]
         | Type args
         | STRING | NUMBER | DURATION
args     = "(" [ arg { "," arg } ] ")"
arg      = alts "->" ending
         | ( VALUE | name ) "=" given
         | name "(" [ VALUE { "," VALUE } ] ")" "=" given
         | given

arm      = [ "!" ] alts "->" target NL
alts     = pattern { "|" pattern }
pattern  = ( ( kind | name ) [ "(" [ pfield { "," pfield } ] ")" ]
           | "@" | "*" | "[" [ lfield { "," lfield } ] "]" ) [ "as" VALUE ]
pfield   = "..." | "*" | name | NUMBER | STRING | VALUE [ ":" type ] | pattern
lfield   = "..." | "*" | NUMBER | STRING | VALUE [ ":" type ] | pattern
target   = name [ args ] | "^" { "^" } [ ending ]
ending   = ( kind | name ) [ "(" [ term { "," term } ] ")" ] | VALUE
```

- The grammar reads the words, and loading says what they are: whether a `given` is a value, items or machines depends on the parameter it goes to.
- In `tfield` and `pfield`, a `name` is a literal word. In `pfield`, a `pattern` starts with a kind, `@` or `[`.
- A new name, the first form of `arg`, is read at any place among the arguments of a call. The layout and the examples put new names last.
- The parameters of a state are of the first form of `param` only.
- A machine written inside a machine is a `machine` at the indentation of the states, after them.

### The flat machine

- Loading starts from one machine of the entry file: the one that the caller names, or the entry's only machine.
- The flat machine is that machine with every call copied in where it is made. It holds states only, each under a name that says its place.
- A state of the machine that starts keeps its name: `verify`.
- A state that a call copied in is named after the state that calls, the machine that is called, and its own name, joined by `/`: `verify/todo/look`.
- A machine of one step that is work or a wait is one state, named after the state that calls and the machine: `verify/empty`.
- A machine of one step that runs machines adds its name before theirs.
- A call with items adds each item after the name of the machine: `checks/all/run/check/build/run`.
- A machine parameter adds nothing: the machine that it was given is named. A machine written in place adds nothing either.
- A state that calls stays a state of the flat machine: it starts what it calls, and takes the outcome that the end of what it called gives. A machine with states that is copied in has such a state too, under the name of the call, as `checks/all`.
- An expression in a sequence or a parallel list may take an explicit lowercase label, as `first: all(a & b)` or `frontend: (build, test)`, naming its states under that label (`first/run`, `frontend/build`). Items (`unit: "--lib"`) remain distinct because their right-hand side is quoted text.
- Unnamed siblings that would share a name in a sequence or a parallel list are disambiguated in source order with `-1`, `-2`, … (skipping any name already taken by another sibling); anonymous sequences or `()` in a parallel list take `1`, `2`, …. Non-colliding sibling names are unchanged.
- An end of the machine that starts is named `^` and what its arm writes after it: `^@ok`, `^@fail(given-up)`, `^F`.
- Each machine that runs side by side is a flat machine of its own, held by the state that runs them. Its end is named after it, with `/^`.
- A dynamic `for` state holds one body flat machine (`for-each`), its runtime list expression, and the slot key (`@for:<ITEM>`) bound per element. At runtime, tasks of element `i` (`0..N`) are named `<state>/<i>/<body-state>`.
- Duplicate explicit labels in one sequence or parallel list, or two states that would still come to one name, are refused.
- The values that a state is given are kept under the name of the state, `:` and the name of the value.
- A state of the flat machine does one of these: work, which is a command line, an argument list or data; a wait; flat machines side by side; a dynamic `for` fan-out; the start of what it calls; an end; or nothing yet, for a machine that the run was not given.
- With what it does, a state holds the new names of its outcomes, its arms as they are written (marking early-exit arms with `early`), its cap, its optional work time `limit`, the calls that copied it in, the values that it uses and that no run gives, and one outcome for each way its arms can go, which exploring takes.
- A flat machine is data: it is written and read as versioned JSON (`schema_version = 1`), specified in [`reference/ir.md`](reference/ir.md).

### The arguments of a run

- The caller gives values to the parameters of the machine that starts, by their names.
- A `Number` parameter that is given text takes the number that the text reads as. A `Text` parameter that is given a number takes its text. Any other value is of the type of its parameter, or it is refused.
- A parameter that the run does not give takes its default.
- A value parameter with no default that the run does not give leaves the machine checkable: it can be checked, explored and drawn, and no run does it. A run is refused, before anything runs, when a state uses such a value: "the state `approve` uses `VERSION`, which the run does not give".
- An argument that the machine does not have is passed over.

### What is refused, and when

- Loading reads the entry and every module that it imports, itself or through other modules. An entry whose text is wrong is said alone, with the first thing wrong in it.
- Otherwise loading says everything wrong with the names and the imports of the files. An imported file whose text is wrong is said with the first thing wrong in it, after the file and the line of the import.
- It says the imports that are never used only when nothing else is wrong.
- Then the flat machine is made. A machine that runs itself is said first, for every file that was loaded, and nothing else is said then.
- Then everything else is said at once, for what the machine that starts reaches. A machine that it never calls is read, and is not checked.
- Each thing is said once, with its file and its line, as in `uncovered.machine:5: look can end with @fail(...), which no arm takes`. The file is shown from the working folder.
- `check` then looks at the flat machine. It names states, and no file.
- The last refusals come when a run starts.
- A step is reached only when the steps before it said nothing.

In the tables below, the names in the messages are examples, and `…` stands for what the message goes on to name.

The text of a file:

| What is said | When |
| --- | --- |
| "indentation is made of spaces, not tabs" | a tab indents a line |
| "text that does not end on its line: a `"` is missing" | quoted text is not closed on its line |
| "`\t` in text: only `\"`, `\\` and `\n` are written so" | quoted text holds another escape |
| "a bracket that is never closed" | a `(`, `[` or `{` is open when the file ends |
| "data whose braces are never closed", "data that is not JSON: …" | what follows a `{` is not JSON |
| "`@okay` is no kind: @ok, @fail, @exhausted, @timeout, @blocked or @" | `@` is followed by another word |
| "`buildX…` mixes cases: a name is lowercase, a value's name capitals" | a lowercase name runs into a capital or `_` |
| "`Max_rounds` mixes cases: a type is a capital, then lowercase" | a word has a capital first, a lowercase letter, and `_` |
| "`3x` is neither a number nor a length of time" | digits run into letters that are no length of time |
| "`…` is too large a number" | a number is over 9223372036854775807 |
| "`-` has no meaning here" | a character or a word stands where the language has no use for it |
| "a `$` with no command line after it" | `$` ends its line |
| "spaces after `\` at the end of a command line: …" | a command line ends with `\` followed by whitespace |
| "a command line that ends with `\` has nothing on the next line" | a command line ends with `\` at the end of the file or before a blank line |
| "an argument list holds quoted text only, and `]` stands here" | a step between brackets holds anything else, or nothing |
| "a wait says what it is about, as text or a JSON object, and … stands here" | `?` is followed by anything else |
| "`Pr` is a type: a record is made with its fields, as `Pr(…)`" | a type's name stands alone where a value or a machine is expected |
| "this line is indented, under no machine" | an indented line belongs to no machine |
| "imports come first, before definitions" | a `use` follows a definition |
| "a module is imported whole, with `as`, or by its names, not both" | an import has `as` and names |
| "a type takes a type's name, as `Pull`" | an import gives a type a lowercase name |
| "PR is a value's name: a type starts with a capital and holds lowercase, as Pr" | `type` is followed by a name in capitals |
| "`build` is a machine of one step, with nothing under it" | lines are indented under a machine of one step |
| "`change` has neither `=` and a step, nor states under it" | a header stands alone |
| "`change` has no state: a state is a name, `:` and a step" | a header has shared arms and no state |
| "an arm at the indent of the states, after them: shared arms come before the first state" | a shared arm follows a state |
| "this line is indented as nothing above it" | the indentation of a line is that of no level |
| "a state takes values only, and `checks` is a machine" | a state has a machine parameter |
| "a cap is a number, or a parameter of the machine" | the brackets after a state hold anything else |
| "… is expected, and … stands here" | anything else stands where the grammar expects one thing, as in "a parameter is expected, and `Ab` stands here" |
| "… is more than the line can say" | a line goes on after it is complete |

Modules and names:

| What is said | When |
| --- | --- |
| "no module `lib.nope` under the roots: …" | no root holds the module |
| "lib is a folder, not a module: no lib.machine" | the path of an import ends at a folder |
| "lib/checks.machine and lib/checks/ have the same name" | a file and a folder of one name are on the path of an import |
| "module `tools` is under two roots: … and …" | two roots hold the module |
| "std is the standard library: … cannot hold std.machine" | a root holds a file `std.machine`, and a file imports `std` |
| "two definitions are named `build`" | a file defines a name twice |
| "`rust` names a module and a definition" | a module imported whole has the name of a definition |
| "notify names two things: … and …", "`rust` is imported twice" | an import gives a name that the file has already |
| "lib/github.machine has no `open`" | an import names what its module does not define |
| "confirm lives inside merge: only merge's states call it" | an import names a machine written inside another |
| "rust is imported and never used" | nothing in the file uses the import |

The machine that starts:

| What is said | When |
| --- | --- |
| "flow.machine: holds several machines, and nothing says which to start" | the entry holds several machines, and none is named |
| "no machine release in flow.machine" | the entry does not have the machine that is named |
| "N is a Number, and the run gives x" | an argument of the run is not of the type of its parameter |
| "wait-ci runs itself: wait-ci, pause, wait-ci" | a machine calls itself, through the states and machines that the message lists |

Types and values:

| What is said | When |
| --- | --- |
| "no type `Pull`" | a type's name is not in sight |
| "`Node` refers to itself" | a named record or outcome type refers to itself directly or indirectly |
| "`Pr` is no type of outcomes" | a record's name stands where outcomes are expected |
| "a value's type stands where outcomes are expected" | `Text` or `Number` stands where outcomes are expected |
| "LINES is no value that fix sees" | a name in capitals is not in sight |
| "URL is no record: it has no field number" | a field is asked of a value that is no record |
| "Pr has no field `title`: it has number and url" | a record's type has no such field |
| "Pr has 2 fields", "Pr has no field `title`", "Pr needs url" | a record is made with too many values, with a name that it does not have, or without one of its fields |
| "number of Pr is a Number, and this is a Text" | a record is made with a value of another type |
| "a record takes values: Pr(…)" | the parentheses of a record hold anything else |
| "the item unit stands where one value is expected", "a value is expected here" | an item, a call or a list stands where one value is expected |
| "PATH is a name the system uses: values cannot take it" | a parameter takes a name of the system |
| "LINES of fix is never used" | nothing uses a parameter of a machine or of a state |

Text and command lines:

| What is said | When |
| --- | --- |
| "{{BRANCH}} in a command line: use "$BRANCH", or {{!BRANCH}} to paste it as shell code" | a command line holds `{{NAME}}` |
| "{{!FLAGS}} pastes into a command line only" | `{{!NAME}}` stands anywhere else |
| "{{PR}} is a record: name a field, as {{PR.number}}" | text is filled with a record whole |
| "PR is a record: give its fields, as PR.number or PR.url" | a command line reads a record whole from its environment |

Calls:

| What is said | When |
| --- | --- |
| "no machine `comit`", "lib/ci.machine has no machine `comit`" | the name of a call is not in sight, or not in its module |
| "ci is no module that this file imports" | the name before the dot is no module imported whole |
| "`Pr` is a type, not a machine" | a type's name stands where a machine is called |
| "`rust` is a module: name one of its machines, as rust.…" | a module's name stands alone where a machine is called |
| "text stands where a machine is expected" | text, a number, a value, an item or a record stands where a machine is expected |
| "a positional argument after a named one" | an argument by position follows one by name |
| "merge takes 2 arguments" | a call gives more arguments than the machine has parameters |
| "merge has no parameter HOW" | a call names a parameter that the machine does not have |
| "METHOD of merge is given twice" | a call gives a parameter twice |
| "merge needs PR, which this call does not give" | a parameter with no default is left out |
| "METHOD of merge is text, and 3 is a Number" | an argument is not of the type of its parameter |
| "METHOD of merge is a value, and is given a machine" | a value parameter is given a machine written in place |
| "PR is already a value that confirm sees" | a parameter of a machine inside a machine has the name of a value of the machine around it |
| "two items unit in FLAGS" | an argument has two items of one name |
| "items side by side and items one after the other, in one call" | a call has items joined by `&` and items separated by commas |
| "new names for all-checks, a machine of one step that runs machines: give them where it calls" | a call gives new names to such a machine |
| "todo never ends with @timeout" | a new name of a call can never match |

Machine parameters:

| What is said | When |
| --- | --- |
| "bots takes values by position only" | a parameter is called with an argument by name |
| "bots takes 1 values, and is given 2" | a parameter is called with more or fewer values than its type names |
| "bots takes a Pr, and is given text" | a parameter is called with a value of another type |
| "bots is given values, and what it stands for takes none" | a parameter that stands for a call, a list or `()` is called with values |
| "bots takes (Pr): this machine takes 2 values", "bots takes 1 values: this machine takes 2" | a machine written in place has more or fewer parameters than the type names values |
| "PR is already a value that this machine sees" | a machine written in place takes a name that is in sight where it is written |
| "reviewers needs MODE" | a machine given by its name has a parameter that the values do not reach, with no default |
| "NUMBER of reviewers is a Number, and is given text" | a machine given by its name takes a value of another type |
| "checks of review is a machine, which a parameter does not give" | a machine given by its name, and called with values, has a machine parameter |
| "bots is a parameter, given to a parameter" | a parameter that is called with values was given the name of another parameter |
| "… can end with @fail(b), which bots does not take" | a machine can end with an outcome that its parameter's type does not list |

Lists:

| What is said | When |
| --- | --- |
| "in a sequence, a list side by side is not a success: join it with all or any" | machines side by side stand in a sequence |
| "in a sequence, a `for` list is not a success: join it with all or any" | a `for` fan-out stands directly in a sequence |
| "ONE is text, and `for` needs a list" | the expression after `in` is not a list |
| "T in `for T in XS` is never used" | a `for` loop variable is never referenced in its body |
| "a list side by side stands where one machine is expected: join it with all or any" | machines side by side stand where one machine is expected |
| "a label cannot be placed on another label" | a label wraps another label directly |
| "a label cannot be placed on a list side by side: label each machine or join them with all or any" | a label wraps a `&` list directly |
| "two steps are labeled `first`" | two siblings in one sequence or parallel list share an explicit label |
| "two states would be named `verify/todo`" | two states come to one name |
| "dependencies with `<` can only appear on branches of a `&` list" | `< dep` stands outside a `&` parallel list |
| "`a` cannot depend on itself" | a DAG branch lists its own name after `<` |
| "`a` is listed twice after `<`" | a DAG branch repeats a predecessor name |
| "`b` must appear earlier in the list to be depended on" | a DAG branch depends on a later branch |
| "no earlier branch named `x` in this list" | a DAG branch names an unknown predecessor |
| "`build` matches more than one earlier branch: give each a label" | a DAG branch depends on an ambiguous repeated name |
| "branch `b` can never start because `a` never ends with `@ok`" | a DAG predecessor cannot produce `@ok` |

States and caps:

| What is said | When |
| --- | --- |
| "`change` has states, and its header says no outcomes" | a machine with states writes no outcomes |
| "write is where change starts: it takes no parameters" | the first state has parameters |
| "LINES is already a parameter of change: values never change, so a name is taken once" | a state takes the name of a parameter of its machine |
| "[0]: a cap is from 1 to 4294967295" | a cap is 0, or too large |
| "[TRIES]: a cap takes a parameter of its machine, known when the file loads" | a cap names a parameter of its state, or a name that is not in sight |
| "[TRIES]: a cap is a number from 1" | a cap names a value that is not a positive number (an unpassed `Number` entry parameter leaves the machine checkable/explorable/drawable and records `TRIES` in `step.missing` so running is refused until supplied) |
| "a time limit must be greater than zero", "TIMEOUT: a time limit must be greater than zero" | a state or wait limit is `0s` |
| "TIMEOUT: `nope` is not a length of time" | a machine parameter used as a time limit does not parse as a duration |
| "TIMEOUT: a time limit takes a parameter of its machine, known when the file loads" | a time limit names a state parameter or a name not in sight |
| "TIMEOUT: a time limit is a length of time, as \"10m\"" | a time limit names a non-text machine parameter |
| "put a wait's time limit after `? …`, not on the state header" | a wait state puts a time limit before `:` |
| "a time limit applies to work states (`$`, `[…]`, `{…}`), not calls or parallel lists" | a call or parallel state puts a time limit before `:` |

Arms and patterns:

| What is said | When |
| --- | --- |
| "look can end with @fail(...), which no arm takes" | no arm takes an outcome of the step |
| "work is data and can end with anything: it needs a * arm" | a state whose step is data has no `*` arm |
| "@fail(1, ...) can never match: @fail as F above takes it" | the arms above take all that the arm could |
| "@timeout can never match: look never ends with it" | the step never ends with what the arm names |
| "look ends with @ok(Text, Text), of 2 values: @ok(LINES) names 1" | a pattern names more or fewer values than the outcome carries |
| ""3" is text, and the value it stands for is a Number", "3 is a number, and the value it stands for is text" | a literal is not of the type of the value at its place |
| "the shared arm @timeout is reached by no state of change" | no state of the machine can reach a shared arm |
| "both sides of \| take the same names: LINES is on one side only" | the patterns of an arm take different names |
| "both sides of \| give X the same type: Number and Text" | the patterns of an arm take a name with incompatible types |
| "LINES is already a value that fix sees: values never change, so a name is taken once" | a pattern takes a name that is in sight |
| "LINES is taken twice in one pattern" | a pattern takes a name twice |
| "one ... in a pattern's parentheses" | `...` stands twice, in any form but `[..., P, ...]` |
| "early arms (`!`) belong on a parallel state, not as shared arms" | a shared arm starts with `!` |
| "early arms (`!`) can only appear on a parallel state" | an arm on a non-parallel state starts with `!` |
| "early arms (`!`) must appear before normal arms" | a `!` arm follows a normal arm |
| "an early arm must match a list pattern" | a `!` arm uses a non-list pattern |
| "an early arm cannot bind the whole list with `as`: unfinished branches have no outcome" | a `!` arm binds the whole list with `as` |
| "an early arm must match at least one finished branch" | a `!` arm has only `...` (or empty `[]`) |
| "an early arm must name the outcome it ends with: unfinished branches have no whole list" | a `!` arm ends with bare `^` |

Where arms lead:

| What is said | When |
| --- | --- |
| "no state `comit` in implement" | an arm leads to a state that its machine does not have |
| "fix takes 1 values", "LINES of fix is given twice", "fix needs LINES" | a state is given too many values, one twice, or not one that has no default |
| "LINES of fix is a Number, and is given text" | a state is given a value of another type |
| "a state takes values: fix(…)" | the parentheses after a state hold anything else |
| "F is no outcome that this arm took" | an end names a value that the pattern did not take whole |
| "^@fail(stuck): change does not list it" | an end gives an outcome that the header does not list |
| "^F can end change with @fail(b), which change does not list" | an end can give an outcome that the header does not list |
| "^F can end change with @exhausted: route it by name" | an end can give `@exhausted` or `@timeout` |
| "change lists @fail(stuck), which no end gives" | no end gives an outcome that the header lists |
| "todo can end with @fail(Number, Text, Text), which its header does not list" | the step of a machine of one step that is called can end with what its header does not list |
| "todo is inside no machine: ^^ has no parent to end" | an end has more `^` than there are machines to end |

### What `check` refuses

| What is said | When |
| --- | --- |
| "no run ends from the state `look`" | no path leads from the state to an end |
| "a loop through `look` can go round for ever: it passes no cap of a machine that keeps running all along it" | a loop passes no cap that bounds it |
| "the cap of `look` leads round to capped states only, through their `@exhausted` arms" | once its cap is used up, a state leads back to itself through states that are used up too |

- The machines that run side by side are checked too, each on its own.
- A cap bounds a loop when the loop does not enter again the call that copied the capped state in: entering it again starts its counts from nothing.

### A run, step by step

- A position says where a run is: the state it is in, how many times it entered each state of the calls under way, the values that its states were given, where each machine side by side is, and the outcome it ended with, once it has.
- A run starts in the first state, entered once.
- At a position, a run waits for the work or the wait of the state it is in, with its values filled in. In a state that runs machines side by side, it waits for one of each machine that has not ended.
- At a position that has ended, there is the state of the end and the outcome.
- Once the work or the wait of a state has ended with an outcome, the run goes to its next position. That changes nothing: the next position is a new one.
- The outcome first takes its new name, from the first that matches. Then the first arm that matches is followed: to a state, which is given its values, or to an end.
- An outcome that no arm takes is refused, and so is the outcome of a state that the run is not in: "the run cannot take the outcome `…` of the state `…`".
- Entering a state counts. When its cap is used up, the state does not run: its arms take `@exhausted`, and its new names are not tried.
- Entering a call forgets the counts of every state under it.
- A state that runs machines side by side starts each ready branch, with the values in sight. A dynamic `for` state evaluates its list expression; if empty it immediately feeds `[]` to its arms, otherwise it spawns one active instance of its body flat machine per element with `slot` bound to that element (naming tasks `<state>/<i>/<body-state>`). As branches finish (or on entry when an immediate branch finishes), any `!` early-exit arms are checked against the partial list of finished outcomes; if one matches, the state transitions immediately without waiting for remaining branches. Otherwise, once all branches have ended or been blocked, it ends with the list of their outcomes, in their order.

### A whole run

- A whole run goes from a position, such as the start, to the end of the machine. The caller does the work of each state and gives the outcome it ended with, and the caller answers each wait.
- Machines side by side have their work and their waits done at the same time. `run_with` accepts `RunOptions` with an optional work-only `concurrency` bound (`Wait` tasks are never queued behind it) and a `Cancel` handle. When an early-exit `!` arm exits or restarts a parallel state, `run_with` cancels obsolete sibling tasks via their task-local child `Cancel` handles and discards their late completions.
- Before anything runs, a run is refused when a state is a machine that the run was not given, or uses a value that the run does not give (`Flat::check_runnable` exposes the same check to step-by-step callers).
- When cancelled via `Cancel`, no new tasks start, tracked child process groups are terminated (`SIGTERM`, brief grace, then `SIGKILL`), and `run_with` returns `Stopped::Cancelled(position)` at the last consistent position.
- A wait may have no answer yet. The run goes on with what else there is to do. Once nothing is left but waits without an answer, it stops, at a position from which a run goes on later.
- An outcome that no arm takes stops the run, and is said.
- Only a wait pauses a run.

### Work as commands

- A command line runs as `/bin/sh -c` and the line. An argument list runs its program with its arguments, and no shell. On Unix, each command and answer command runs in its own process group (`process_group(0)`) so timeouts and cancellation terminate the entire process tree.
- A command has the environment of the run, any base `env` on `Running`, and the values that its state sees (taking precedence), and runs in `dir` when set.
- A command reads nothing: its input is empty.
- What a command writes is always kept, as the values of its outcome: `@ok(output, errors)` for exit status 0, and `@fail(status, output, errors)` otherwise. Bytes that are not text are replaced. When the task carries a time `limit` and the command does not finish before it expires, its process group is terminated (`SIGTERM`, brief grace, then `SIGKILL`) and the task returns `@timeout`.
- A program that a signal ended has the status that a shell gives it: 128 and the number of the signal.
- A program that cannot start fails with 127, an empty output, and why as its errors.
- Showing: unless it is turned off, what commands write, output and errors, goes to the standard error as it comes. Single-task steps stay byte-transparent; when more than one work task runs concurrently, lines are automatically prefixed with `[<state>] `. `Running::shell_with` also supports a line-buffered `on_output` hook receiving `(state, Stream, line)` (flushing partial trailing lines on EOF).
- Logs: with a folder of logs, each run of each state's command writes its output and its errors in `<logs>/<state>/<number>.out` and `.err`, as `logs/verify/todo/look/1.out`. The number is the first one that is free in the folder of the state, from 1.
- Logs that cannot be written are said, and the command runs.
- A prefix is an argument list put before every command of a state. With `["time", "-p"]`, a command line runs as `time -p /bin/sh -c '…'`, and an argument list as `time -p` and its arguments. Nothing is pasted into shell code.
- A command line can run before the work or the wait of each state, and another once it has ended. Each runs with `/bin/sh -c`.
- These two find the state in `MACHINE_STATE`, and what it does in `MACHINE_WORK`: a command line as it is, an argument list or data as JSON, and for a wait what it is about.
- The one that runs after finds the outcome in `MACHINE_OUTCOME`, as JSON: `{"kind":"@ok","values":["",""]}`.
- They watch and change nothing: the outcome of the state is not theirs. One that fails is said on the standard error, and the run goes on.
- What they write is shown as a command's is. With logs, what they write around work is kept as `<number>.before.out`, `<number>.after.out` and the same with `.err`. What they write around a wait is not kept.
- The prefix is not put before these two, or before the command that answers waits.

### Answers to waits

- The command that runs a machine reads the answers on its input, one on each line: the state that waits, a space, and the answer.
- An answer can come before its state waits. It is kept, and each time the state waits it takes the first one that is left.
- A line with no space is said on the standard error, and passed over.
- An answer command, when there is one, is asked each time a state waits and has no answer yet. It runs with `/bin/sh -c`, and reads nothing.
- It finds the state in `MACHINE_STATE`, what the wait is about in `MACHINE_ABOUT`, text as it is and anything else as JSON, the limit in `MACHINE_LIMIT` when the wait has one, and the answers that the arms of the state name, separated by spaces, in `MACHINE_ANSWERS`.
- The answers that the arms name are the literals of the arms that take a success of one literal: `yes` and `no` for `@ok(yes)` and `@ok(no)`.
- The first line that it writes and that is not empty, without the spaces around it, is the answer, and the wait ends with `@ok` and that text.
- When it writes nothing, it has asked elsewhere, and the answer comes later.
- When it fails or cannot start, the wait ends with `@fail`.
- When the limit passes while it runs, it is stopped, and the wait ends with `@timeout`.
- A wait takes, in this order: an answer that came before it; `@timeout`, when its limit has passed already; what the answer command says; then the answer on the input.
- A wait for the input ends with `@timeout` when its limit passes, or once the input has ended.
- The command before a state runs when its wait starts, and the command after once the wait has its outcome.

### A run that saves itself

- A run that is given a file to save itself in waits for no answer that is not there.
- It reads all its input first, unless the input is a terminal. Then it runs, and each wait takes an answer that was read, or what the answer command says.
- Once nothing is left to do but waits without an answer, it writes the file and stops. A run that ends writes the file too.
- The file is JSON. It holds the flat machine, the answer command, how commands run, and where the run is: its position with its values, and since when each wait waits, and until when.
- Once the run has ended, the file holds the state and the outcome it ended with instead.
- The file is written under another name, with `.new`, and then renamed, so that it is replaced in one step.
- A run does not start over a file that is there: "… holds a run already: resume it, or remove it".
- A resume takes such a file and goes on with its run in the same way, with the machine, the answer command and the way commands run that the file holds, and the answers on its input.
- A wait that a resume goes on with keeps its limit from when it started: one whose limit has passed ends with `@timeout`. The command before it does not run again.
- A resume writes the file again: where the run waits now, or how it ended.
- A resume of a run that has ended says how it ended again.
- A lock, in a file of the same name with `.lock`, keeps two runs from going on with one file at once: the second waits for the first.

### Exploring

- Exploring takes the paths that a run can take, and does no work. For each state it tries one outcome for each arm, and for each kind or name of outcome that reaches the arm, within the caps.
- It tells, for each end of the machine, how many paths lead to it, the shortest and the longest.
- A path is its moves. A move is a state and the arm that its outcome took, as it is written: `look:@ok(LINES, *)`. The end is last.
- States that work, wait or run machines side by side make moves. A state that only starts what it calls makes none.
- A state that runs machines side by side is one move. Each of its machines is explored on its own, and the state is tried with lists of the outcomes they can end with: first structural combinations (all-first, single-branch deviations, and all-same-head tuples), then arm-guided witness synthesis for any arm still uncovered, plus single-branch partial completions for `!` early-exit arms so every branch that can trigger an early exit is explored. One list is kept per arm (and per distinct forwarded outcome when an arm passes a bound outcome through whole, up to the cap). A dynamic `for` state explores its body once and synthesizes finite representative joins over lengths `0` (`[]`), `1`, `2` (uniform and mixed pairs), any larger positional arity required by an arm, and partial tuples for `!` early-exit arms.
- It tells the states and the ends that no path reaches, those of machines side by side included.
- It tells the arms that no path takes, each as its state and how the arm is written. An arm that takes `@exhausted` only is never told: entering takes it, and no outcome does.
- It tells the outcomes that no run can take, each as its state and the outcome.
- When it stops before it has seen every path, it says that it was cut short.
- A state that is open is tried in the same way, with outcomes of its type.

### Drawing

- The graph is in DOT, the language of Graphviz.
- A point leads to the state where the machine starts.
- A state that works is a box, showing `limit <dur>` when it has a time limit. A state that waits is a rounded box, with its limit, as `limit 1h`.
- A state with a cap shows it, as `visits 3`.
- An end is a double circle.
- A state that starts what it calls is a circle, with a bold arrow to what it starts.
- The states that a call copied in are in a rounded box of their own, labelled with the state that calls, the machine, and its item between parentheses: `verify: todo`.
- A state that runs machines side by side is a bold box. It stands in a box that holds one dashed box for each of its machines, labelled with the machine and its item: `check (build)`. A dynamic `for` state likewise stands in a box holding one dashed box for its body, labelled `for <ITEM> in <LIST>: <machine>`.
- A state that is open is a dashed box that says `open`.
- An arm is an arrow, labelled with its pattern as written. The arrows of `*` and of patterns that start with `@exhausted` or `@timeout` are dashed.
- The tooltip of a state holds its full name, then its work as written, with its values by their names, or what its wait is about.

### The layout

- A machine file has one layout. Writing a file in its layout changes nothing that it means, and doing it twice changes nothing more.
- Two spaces for each level.
- The `->` of all the arms of a machine, those of the machines inside it included, are in one column: 32 columns in, or one space after the longest pattern when one is longer.
- One space around `->`, `|`, `=` and `&`, and after `,` and `:`.
- A header or a call stays on one line when it fits in 100 columns. Otherwise it has one parameter or argument a line, one level deeper, and its closing parenthesis on a line of its own.
- A list of machines that does not fit has one machine a line, each `&` at the start of a line.
- An argument list that does not fit has one text a line, and its closing bracket on a line of its own.
- The lines on which a step goes on are one level deeper than its machine of one step, or one level deeper than the arms of its state.
- A blank line stands after the imports, around a machine with states, after the shared arms, and before a machine inside a machine. Elsewhere a blank line stays where the file has one, several become one, and none stays at the start of a level.
- Comments stay where they stand. One alone on its line stays before the line that follows it, at the level of that line unless it is written deeper.
- A comment after code stays at the end of its line, after two spaces. When that line would end with a command line, the comment goes on the line above.
- A comment in a header or a call keeps it broken, one parameter or argument a line.
- Commands, texts, numbers and lengths of time stay as written. Data stays on the lines it is written on, each indented by how deep in the data it is.
- Spaces at the end of a line are removed.
- A text that does not parse is refused, with its line.
- A text whose layout would not parse to the same file is refused, and left as it is: "the layout would make this file mean something else: it is left as it is".

A file in another layout, and the same file once `fmt` has written it, from the README:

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

```machine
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
```

## The library

- `parse` reads the text of a machine file into its syntax tree, or gives the first thing wrong in it, with its line, as a `ParseError`.
- The module `syntax` holds the syntax tree, so that a program builds machines in code: a `Module` with its `Use` lines and its `Definition`s, a `MachineDefinition` with its `Parameter`s and its `StateDefinition`s, each with its `Step` and its `Arm`s, and the `Pattern`, `Target`, `Term`, `Argument`, `TypeExpression` and `Head` that they are made of. Nothing in the tree is checked.
- Two trees are equal when they say the same, whatever the lines they were written on.
- `Program::load` loads an entry file and the modules that it imports, from the folder of the entry, then from each root that it is given, in their order.
- `Program::of` loads a program that is built in code: its entry, and the modules that it may import, under the paths that their files would have from the folder of the entry, as `checks.machine`.
- `Program::flatten` gives the flat machine of a machine of the entry, named or the only one, with the values that the run gives its parameters, by name.
- `Program::check_all` flattens and checks every top-level machine (and every top-level type) in the entry file, returning all `Diagnostic`s from loading/flattening and `Flat::check` so standalone `.machine` library files can be validated without a dummy entry wrapper.
- Loading and flattening give `Refusals` when anything is wrong: a list of structured `Diagnostic` values (`file`, `line`, `state`, `message`), each formatting as `file:line: message` (or `message`) and serializing cleanly to JSON.
- `Flat` is the flat machine. It is versioned JSON data (`SCHEMA_VERSION = 1`, see [`reference/ir.md`](reference/ir.md)). It gives its source machine name with `machine`, its branch item with `item`, its start state with `start_state`, and its states by their names with `states`: each is a `Step`, which holds what it `Does`, its `Work` or what it is `Asking`, its new names and its arms as `Rule`s that lead `To` a state or an end, and the `Call`s that copied it in.
- `check` gives the list of `Diagnostic`s for what is wrong with the flat machine (each naming its `state`), which is empty when nothing is. It also validates structural integrity of deserialized `Flat` graphs (missing `start` state, dangling `To` targets, and recursive branch/`for-each` integrity).
- `explore` gives an `Exploration`: an `Ending` for each end, with its number of paths, the shortest and the longest; the states that no path reaches; the arms that no path takes; the outcomes that no run can take; and whether it was cut short.
- `graph` gives the graph in DOT, as text.
- A run goes step by step with `start`, which gives the first `Position`; `at`, which gives what there is to do `At` a position, as a `Task` for each state with what it is `Doing`, filled in, its entry count, and its optional `limit`, or the end; `validate_position`, which verifies that a deserialized `Position` matches the flat machine's states and branches; and `next`, which gives the position once a state has ended with an outcome, or says that it is `Refused`. A position is data too.
- Public IR/runtime/syntax enums and forward-evolving options/output structs (`RunOptions`, `ShellOptions`, `Context`, `Diagnostic`, `ParseError`, `Exploration`, `Ending`, `Task`, `Step`, `Rule`, `Call`, `Branch`, `ForEach`, `Asking`, `Position`, `Refused`) are `#[non_exhaustive]`; `RunOptions`, `ShellOptions`, and `Task` provide builder constructors, while `syntax` AST structs and `Running` remain directly constructible.
- `run` does a whole run from a position, and `run_with` adds `RunOptions` (work-only `concurrency` and `Cancel`) while passing a `Context` (`cancel`, `concurrent`) to each task. `check_runnable` runs the same pre-run open/missing validation for custom step-by-step callers.
- `run` does the tasks of machines side by side at the same time, each on a thread of its own. A task that panics makes the run panic.
- `shell_check` gives what keeps a flat machine from running with commands as its work: the states whose work is data.
- `Running` says how work is done as commands: `show`, `logs`, `prefix`, `before`, `after`, `dir`, and `env`. Its `shell` and `shell_with` (taking `ShellOptions` with `cancel`, `tag`, and line-buffered `on_output` receiving `Stream`) do the work of a task as a command, between the commands before and after. Its `before` and `after` run those two around a wait. `Running` is data too.
- `answer` and `answer_with` ask a shell command for the answer to a state that waits, for as long as a limit allows, terminating the command's process group on timeout or cancellation.
- `format` gives the text of a machine file in its layout, or a `ParseError`. `format_module` lays out a `syntax::Module` directly by the same rules, verifying that re-parsing yields an equal tree.
- `Val` is a value: text, a number, a list, a record or an outcome. `Val::outcome`, `Val::ok` and `Val::fail` make outcomes. `to_json` and `from_json` write and read a value as JSON, where an outcome is `{"kind": "@fail", "values": […]}` and a record `{"record": "Pr", "fields": {…}}`. `text` gives a value as the text that a command finds.
- The flat machine is made of public parts that a program can read: `Pat` and `PatField` for patterns, `Reading` for a type that a pattern reads, `Bindings` for what a pattern took, `Expr`, `Piece` and `Scope` for the values that are worked out during a run, and `Data` for data with values to fill in.
- The crate has two features:
  - With no features (`default-features = false`), it builds the pure, platform-independent core (`parse`, `syntax`, `Program::of`, `Program::check`, `Program::check_all`, `flatten`, `Flat`, `check`, `check_runnable`, `shell_check`, `explore`, `graph`, `start`/`at`/`next`, `format`, `format_module`, and `Val`), with zero OS, filesystem, thread, or shell dependencies; it compiles cleanly on `wasm32-unknown-unknown`.
  - `run` adds filesystem module loading (`Program::load`), multi-threaded execution (`Flat::run`, `Flat::run_with`, `RunOptions`, `Context`, `Cancel`, `Ran`), and shell command work/wait execution (`Running`, `ShellOptions`, `Stream`, `OutputHook`, `answer`, `answer_with`).
  - `command` (on by default, implies `run`) builds the `machine` command and brings in the `clic` crate.

## The command

`machine`, then a subcommand (`check`, `explore`, `flatten`, `graph`, `run`, `resume`, `fmt`), then its options and arguments, read by `clic` (`x-tangent-lab-clic`). `check`, `explore`, `flatten`, `graph` and `run` accept TOML or JSON config files via `-c` / `--config` (repeatable, merged in order), POSIX `--flag` options, bare `key=value` overrides (`overrides = "both"`), and `--unset <path>` to clear inherited keys. `fmt` and `resume` take positional file paths. Built-in flags include `--help`, `--version`, `--print-config [toml|json]`, `--print-default-config [toml|json]`, and `--completions <bash|zsh|fish>`. Automatic `MACHINE_*` CLI environment binding is disabled (`no_env`) so hook variables (`MACHINE_STATE`, `MACHINE_WORK`, …) and `MACHINE_PATH` never collide with CLI options.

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

The configuration keys:

| Key | Type | When it is left out | What it says |
| --- | --- | --- | --- |
| `entry` | a path | it is an error | the file of the machine to start |
| `start` | text | the entry's only machine starts (`check` checks every top-level machine and type in the entry file) | the machine of the entry to start |
| `library` | a list of paths | no root is added | roots of module paths, after the folder of the entry |
| `arg.<NAME>` | number, text, list, or table | the parameter takes its default, or misses its value | an argument of the machine that starts, by name |
| `answer` | text | waits take their answers on the input | a command line that answers each wait |
| `save` | a path | the run waits for its answers | a file where a run keeps itself |
| `show` | `true` or `false` | `true` | whether what commands write goes to the standard error as it comes (`--no-show` sets `false`) |
| `logs` | a path | nothing is kept in files | a folder where each run of each state's command keeps what it writes |
| `prefix` | a list of texts | commands run as they are | an argument list put before every command of a state |
| `before` | text | nothing runs before | a command line run before the work or the wait of each state |
| `after` | text | nothing runs after | a command line run once that work or wait has ended |
| `dir` | a path | the working folder | working directory for commands and before/after hooks |
| `env.<NAME>` | text | no extra environment | base environment variables applied before state values |
| `concurrency` | a positive integer (`>= 1`) | unbounded | maximum number of concurrent work tasks (`Wait` tasks are never bounded) |

- A key that is none of these is an error.
- A path with no root starts at the folder of the config file that names it, or at the working folder when passed on the command line.
- The variable `MACHINE_PATH` of the environment gives more roots, separated by `:`, after those of `library`.
- An `arg` that is a whole number is given as a number, text as text, a list as a list (recursively), and a table as JSON text that typed record parameters read and validate field-by-field into records.
- CLI overrides (`--arg.VERSION=1.3` or `arg.VERSION=1.3`) replace what a config file says, and `--unset arg.VERSION` removes an inherited key.
- The five machine subcommands share the same config keys so one config file works across all five. `check`, `explore`, `flatten` and `graph` use `entry`, `start`, `library` and `arg` only.
- These five load the files of the machine and flatten it first. What is wrong is said on the standard error, one thing on each line, after `machine: `, and the command ends with 1.

The command ends with standard `clic::exit` codes (plus `75` for saved runs):

| Code | When |
| --- | --- |
| 0 | Nothing is wrong, the machine that ran ended with a success, `--help`/`--version`/meta-actions succeeded, or `fmt` changed nothing. |
| 1 | Something is wrong with the machine, config syntax/I/O/validation failed, the run was refused or stopped, the machine that ran ended with anything but a success, a `save`/`resume` file error occurred, or `fmt` changed a file or could not read/lay out a file. |
| 2 | CLI usage error: missing or unknown subcommand, unknown flag, missing required `entry`, or missing positional file arguments for `resume`/`fmt`. |
| 75 | The run saved itself, to go on later. |

### `check`

- It says what is wrong with the machine, one thing on each line of the standard error.
- It prints nothing, and ends with 0, when nothing is wrong.
- With `--json`, it prints the diagnostics as a JSON array on standard output (`[]` with exit 0 when clean, non-empty array of `Diagnostic` objects with exit 1 when errors are found).

### `explore`

- It prints a line of JSON for each end of the machine, with `end`, `paths`, `shortest` and `longest`: the name of the end, how many paths lead to it, and the shortest and the longest, each as its moves.
- Then it prints `{"unreached": […]}`, the states and ends that no path reaches; `{"untaken": […]}`, the arms that no path takes, each as `state:arm`; and `{"refused": […]}`, the outcomes that no run can take, each as `state:outcome`. A line whose list is empty is left out.
- It prints `"cut-short"` last when there were too many paths to see them all.
- It does not run `check` first, and ends with 0.

### `flatten`

- It prints the flat machine as JSON, and ends with 0.

### `graph`

- It prints the flat machine as a graph in DOT, and ends with 0.

### `run`

- It runs the machine from its start, once it passes `check`, with each work as a command.
- It refuses a machine with a state whose work is data: "… is data, which machine run does not do: a program that uses the library does".
- It prints a line of JSON when the work of a state starts, as `{"start":"write"}`; when a state waits and what for, as `{"wait":"approve","about":"Release 1.2?"}`; when a state ends and with which outcome, as `{"state":"approve","outcome":"@ok(yes)"}`; and with the outcome of the machine, as `{"ended":"@ok"}`.
- An outcome is printed as it is written in the language. A text that is a lowercase word is bare, and any other is between quotes: `@ok("TODO: say goodbye", "")`.
- What the commands write goes to the standard error, unless `show` is `false`, and to `logs`.
- It reads the answers to its waits on its input, and asks `answer` when there is one.
- With `save`, it writes the file once nothing is left to do but waits without an answer, and ends with 75. If interrupted by `SIGINT` or `SIGTERM` while `save` is set, it persists the last consistent `Position` and active wait deadlines to the save file before exiting with `128 + signal`, so `machine resume` can continue from that checkpoint.
- It ends with 0 when the machine ended with a success, and with 1 when it ended with anything else, when the run was refused, or when it stopped on an outcome that no arm takes.

### `resume`

- It takes the file that a run saved, alone, in place of a chain.
- It goes on with the run as `run` does, prints the same lines, and writes the file again.
- For a run that has ended, it prints how it ended again, and ends as that run did.

### `fmt`

- It takes machine files and folders in place of a chain, and writes each file in its layout (or with `--check`, verifies layout without rewriting files).
- A folder gives the files whose name ends with `.machine`, in it and in the folders that it holds, in the order of their names. A link to a folder is not followed.
- It prints the name of each file that it changed (or would change under `--check`).
- Each file is laid out before any is written.
- It does not load the program: a file that parses is laid out even when it would not load.
- A file that cannot be read or laid out is left as it is, and a folder that holds no machine file is wrong. Each is said on the standard error, the other files are written (unless `--check` is set), and the command ends with 1.
- Otherwise it ends with 1 when it changed (or would change) a file, so that a check can tell a file out of its layout, and with 0 when it changed none.

## Requirements and limits

- `/bin/sh`, for work that is a command line, for the command that answers waits, and for the commands before and after a state.
- A Unix system: the status of a program that a signal ended is read as Unix gives it.
- A number is a signed 64-bit integer from `-9223372036854775808` to `9223372036854775807`.
- One step of a run makes 100000 moves at most, through calls and ends. More is refused as a circle of calls and ends, which no machine that passed `check` comes near.
- Exploring makes 1000000 moves at most, follows a path for 2000 moves at most, and tries a state that runs machines side by side with 256 lists at most.
- Exploring can tell as not reached a state or an end that a run reaches, when an outcome that is passed on whole is told apart further on by its values.
- The command gives whole numbers, text, lists and tables (validated into typed records) as arguments via `arg.<NAME>`.
- The header of a machine of one step is not checked when its step runs machines, or when it is the machine that starts. An outcome that such a header lists and that nothing gives is not refused.
- A machine of one step that runs machines side by side cannot be the machine that starts: `check` says that no run ends from it.
- A state that is given a value under a name that it does not have is not refused: the value is passed over.
- An answer on the input for a state that never waits is kept and never used.

## Files

- `README.md`: public overview, install snippets, architecture diagram, quick start, feature tiers, and documentation links.
- `docs/spec.md`, `docs/guide.md`, `docs/reference/model.md`, `docs/reference/ir.md`, `docs/adr/`: normative specification, user guide, formal mathematical model, versioned JSON IR specification (`schema_version = 1`), and architecture decision records.
- `crates/machine/src/lib.rs`: the flat machine as data, its states, a position, and a run step by step. Its documentation is the README.
- `crates/machine/src/syntax.rs`: the syntax tree of a machine file: what a file says, as the parser reads it, or as a program builds it in code.
- `crates/machine/src/parse.rs`: parsing: the text of a machine file into its syntax tree, or the first thing wrong in it, with its line.
- `crates/machine/src/load.rs`: loading: the entry file, every module it imports, found under the roots, and the standard library, each read once; and the names that each file sees, with what is wrong in them.
- `crates/machine/src/typecheck.rs`: modular static checking (`Program::check`, `Program::check_all`): checks types, call-graph acyclicity, and each reachable machine once in post-order against callee signatures without inlining call trees.
- `crates/machine/src/expand/mod.rs`: expanding: entry lowering, call-cycle detection, type and value resolution, templating, and shared expansion state.
- `crates/machine/src/expand/plan.rs`: call planning: resolving machine names, binding arguments and items, checking machine-parameter fit, and deriving declared and specialized outcome spaces.
- `crates/machine/src/expand/compile.rs`: compiling: turning planned calls, sequences, parallel lists, states, patterns, arms, renames and targets into states of a flat machine.
- `crates/machine/src/types.rs`: types: of values and of outcomes, what fits what, and what a pattern can match, takes surely, and leaves to the arms after it.
- `crates/machine/src/value.rs`: values during a run: what outcomes carry and states are given, the patterns that arms match them against, and the expressions that make new values.
- `crates/machine/src/check.rs`: what a flat machine must be before it runs: every state can reach an end, and no loop is left once every cap that bounds it is used up.
- `crates/machine/src/explore.rs`: exploring a flat machine without running anything, and generating sample outcomes for its states.
- `crates/machine/src/graph.rs`: drawing: the graph of a flat machine in DOT.
- `crates/machine/src/layout.rs`: formatting: the text of a machine file in its one layout, with its comments where they stand, and what it means unchanged.
- `crates/machine/src/print.rs`: printing: syntax trees as machine text, for canonical formatting of programmatic modules (`format_module`) and for diagnostics, graphs and exploration.
- `crates/machine/src/run.rs`: running a flat machine from a position, with its work and its waits done by the caller; work as a command; and the answer to a wait from a shell command.
- `crates/machine/src/main.rs`: the `machine` command.
- `crates/machine/src/std.machine`: the standard library, `all`, `any`, `fail-fast`, `race`, `retry`, `fallback` and `with-cleanup`.
- `conformance/`: language-neutral golden conformance vectors (`format/`, `check/`, `step/`, `explore/`) against `docs/spec.md` and `docs/reference/ir.md`, executed by `crates/machine/tests/conformance.rs` under both default features and `--no-default-features`.
- `crates/machine/tests/factory/`: the complete example of the language, which uses every part of it: thirteen machine files in two folders, and the description of a run.

## Tests

- The examples in code of the README run as the documentation of the library. Nothing runs the files and the commands that the README shows.
- Parsing, in `tests/parse.rs`: every file of the complete example and the standard library is read; the tree holds the states, the caps, the arms and the machines inside a machine; patterns are read with every kind of place; headers, types and parameters are read with their types and defaults; calls are read with their arguments, items, machines written in place and new names, on lines that go on; and what cannot be read is said with its line.
- The language, in `tests/language.rs`, where the work is done by the test and no command runs:
  - the complete example loads, passes `check`, names its states by their place, and has the values that are known filled in;
  - each refusal is one change to the example, and is said with its file and line;
  - values reach states through arms, and callers through ends;
  - a cap counts for each call, and the cap of the machine that keeps running bounds a loop;
  - machines side by side give a list that `all` and `any` join, and items run once each;
  - a wait ends with the answer that its arms read, new names turn outcomes into others, and a machine inside a machine ends its parent with `^^`;
  - a run stops at waits without an answer, at a position that is data, and goes on later from it with the values it was given;
  - nominal record identity across modules and aliases, nested JSON readings, `|` alternative type checking, higher-order machine typing, missing values on one-step machines, and multi-branch parallel exploration.
- The layout, in `tests/layout.rs`: the files of the example and the standard library are in their layout already, and come back to it from another indentation and from arrows out of their column; comments stay where they stand, in lines that break or join; laying out twice changes nothing; and `format_module` round-trips every file and programmatic tree while refusing invalid trees.
- Running and the command, in `tests/run.rs`: `Running::shell` outcomes, signals, missing binaries, `prefix`, `before`/`after` hooks, numbered `logs`, and work step timeouts killing process groups; `answer` replies, empty answers, failures, and timeouts; `fail-fast`/`race` sibling cancellation and post-exit continuation; and `machine run`/`resume` with parallel waits, save/resume deadlines, consecutive stdin answers, and `race` against an unanswered wait.
- Conformance, in `tests/conformance.rs`: executes all golden vectors under `conformance/` (`format`, `check`, `step` with `Flat` IR equality and per-step `Position` round-trips, and `explore`) using only the pure core.

## Decisions

- The crate is frozen. On 26 November 2026 the owner wrote: "those libraries should be stable from now on. do not make a change to those libraries without my approval (bug fixing, adding feature, etc)". Nothing in it changes without the owner's yes: what is wrong or missing is said, with what the change would be.
- Explicit is a hard limit. On 28 November 2026 a proposal let a success go on to the next state by itself, and the owner answered: "no, I don't like it. I told you it needs to be explicit." Every arm and every outcome is on the page: no arm that is not written, no failure that goes up by itself, no end that follows from the order of the states. What the notation is stays the owner's call, case by case.
- A change is never judged by the lines it saves. On 28 November 2026 the owner said: "shortening the code for the sake of shortening is not your goal, so stop this." A change is judged by what machines can do with it, and by how clearly they read.
- A language of its own, 28 November 2026. The owner found machines described in TOML hard to read and hard to combine: "loading the implement machine has to have an implement defined somewhere".
- The owner's yes to build it, 28 November 2026: "build all of it, don't stop until you're done with building machine, the loader and machine fmt".
- Symbols, not English words (28 November 2026).
- Everything is known before a run: no machine is built during a run (28 November 2026).
- "What we need is a good type system and good match mechanism" (the owner, 28 November 2026). From it:
  - types as in Rust: records, each a type of its own, named outcome types, `Text`, `Number` and lists;
  - outcomes are typed values, and the header of a machine lists them;
  - a command, or an argument list, is a machine of type `@ok(Text, Text) | @fail(Number, Text, Text)`;
  - labels are values: in a pattern a lowercase word is that text, a name in capitals takes the value, `*` is one value, `...` is any number of values at any place, and `@ok` alone takes any success;
  - arms are match arms: the first that matches wins, an arm that can never be reached is refused, and the arms of a state cover all that it can end with;
  - `@exhausted` and `@timeout` sit under `@fail`, and `@fail` alone takes them;
  - a pattern reads JSON into a type, as `@ok(PR: Pr, *)`, and the next arm is tried when it does not fit;
  - a command sees only text: the fields of a record are given one by one.
- `*` takes any other outcome, and `@` any standard one. Both are allowed in new names (28 November 2026).
- The standard outcomes are marked, `@ok`, `@fail`, `@exhausted` and `@timeout`, and are spelt so in every output (28 November 2026).
- States are functions: an arm gives a state its values. States, and machines inside a machine, see the parameters of the machine around them, since values never change once set. The owner first said no to this, and reversed it (28 November 2026).
- A machine can be written inside a machine, `^` ends it and `^^` ends its parent too, in the same file. One level is the advice, and more is allowed (28 November 2026).
- Calls take Python's rules: arguments by position, then by name, and a parameter with a default can be left out (28 November 2026).
- Machines side by side give the list of their outcomes. `all` and `any` are written in the language itself, and are not built in (28 November 2026).
- Even `@ok` has its arm. One kind of definition. Items are joined by `&` and `,`. Lists nest. A machine given as an argument has no hidden value (28 November 2026).
- Namespaces come from folders, as in Python, and an import can change a name. The four forms of import stay (28 November 2026).
- The roots come from the folder of the entry, from `library`, and from `MACHINE_PATH` (28 November 2026).
- The name of a machine file ends with `.machine` (28 November 2026).
- An import that is never used, a parameter that is never used, and an outcome that a header lists and nothing gives are errors (28 November 2026).
- A command may be an argument list, run with no shell. The command line for the shell stays the default (28 November 2026).
- Values reach a command line through its environment. `{{!NAME}}` pastes on purpose and is kept, `{{NAME}}` alone is refused in a command line, a file is parsed first and filled once, and the names of the system are refused (28 November 2026).
- A line goes on where it can, after or before an operator, and never inside quoted text (28 November 2026). The decision also said that a line that goes on is indented deeper, and that a command line never goes on. As built, a line that ends with an operator goes on at any indentation, and a command line goes on when it ends with `\`.
- A cap counts for each call, each call from nothing, and only the caps of a machine that the loop keeps running bound it (28 November 2026).
- A cap can be given as an argument, known when the files load (28 November 2026).
- Two arguments with items run every combination (28 November 2026).
- `^` alone is kept, next to `as` (28 November 2026).
- An arm runs no work: a command between two states is a state of its own (28 November 2026).
- Data is data: what it is for is not a question for the language (28 November 2026).
- The standard library holds `all` and `any` only, for now (28 November 2026). On 6 December 2026 the owner approved Phase 2 extensions (sibling auto-disambiguation and explicit labels, static DAGs with `<` and `@blocked`, `run_with` concurrency/cancellation/streaming/PGID cleanup, `Program::check_all` and typed JSON interpolation, per-step work timeouts with variable duration limits, and `!` early-exit arms with `std: fail-fast` and `std: race`) and Phase 3 standardization (pure `wasm32`-ready core behind `run`/`command` features, strict `SCHEMA_VERSION = 1` JSON IR specified in `IR.md`, golden conformance suite in `conformance/`, and MIT licensing). On 7 December 2026 the owner approved Phase 4 (upper-bounded outcome polymorphism with `std: retry`, `fallback`, and `with-cleanup`; separating modular type-checking from flattening while keeping `Flat` inlined and `SCHEMA_VERSION = 1` additive; and comprehension dynamic fan-out `term for X in XS`).
- The arguments of a run stay in the chain, as `arg.PR = 108`, and never in a machine file (28 November 2026). The chain is the owner's design of 26 November 2026: arguments are "just a list of strings, multiple toml / override can be chained", and a path is "relative to the file it is in (or the working dir when passed as argument)". On 7–8 December 2026 the owner upgraded the CLI to `clic v2.0.0` with `overrides = "both"` (POSIX `--flag` and bare `key=value`, TOML and JSON config files via `-c`/`--config`, `--unset`), `no_env` (avoiding collisions with `MACHINE_PATH` and hook env vars), standard `clic::exit` codes (`0`/`1`/`2`, plus `75` for saved runs), `fmt --check`, `check --json`, and `SIGINT`/`SIGTERM` checkpointing into `save`.
- The library keeps a model that a program can build in code (28 November 2026).
- The tests have one complete example of the language as their fixture, and each refusal is a change to it (28 November 2026).
- How commands run, `show`, `logs`, `prefix`, `before` and `after`, is the owner's request. The owner said "ok" to their form, with a prefix that is an argument list and two commands that watch and change nothing (28 November 2026).
- The formatter is wanted with the language, and aligns the `->` of arms (28 November 2026).
- `fmt` takes files, and not a chain: "fmt should be able to format multiple files" (29 November 2026). It takes folders too: the owner's "yes" (29 November 2026).
- What the crate says names no other component: its README, its comments, its messages and its examples (the owner, 25 and 29 November 2026).
- A repository of its own, and no `test-support`. On 5 December 2026 the owner wrote of the libraries: "I'm thinking about moving the libraries to their own individual repo, to make sure they are developped independently, with their initial spec." On 6 December 2026: "move machine (with its spec and proposal) to a new repo. remove all test-support dependencies (it might be ok to remove what depends on it)". `test-support` is a crate of the repository that this crate came from. One test used it: it typed the commands that the README shows, with the command of the crate, and compared what they print. That test is removed, and nothing takes its place.
- v1.0.0 sign-off (8 December 2026). The owner confirmed the v1.0.0 contract: lexical same-file nesting for inner machines (`^`/`^^`/`^^^`); `library` as a list of paths alongside `:`-separated `MACHINE_PATH`; next-free integer log numbering from `1`; strict `Number`/`Text` typing inside `.machine` files; `()` accepted as a no-op for parameterized machine parameters; unpassed `Number` cap parameters accepted in `flatten` as checkable/unrunnable via `step.missing`; `#[non_exhaustive]` public API enums and options/output structs with panic-free validation of deserialized `Flat` and `Position` JSON; and all remaining Nov 28 baseline language, type, pattern, arm, command, wait, and formatter rules (`@ok` meaning 0 fields in types and any `@ok` in patterns, `@exhausted`/`@timeout` never escaping a machine, no value shadowing, shared arm reachability, and canonical `fmt` layout).
- v2.0.0 roadmap (9 December 2026). The owner approved moving to `v2.0.0` (`SCHEMA_VERSION = 2`) to close the remaining statically-checkable flow gaps in five milestones: outcome-filtered and disjunctive (`|`) DAG edges (`BranchDep`), value-passing DAG edges, sequential dynamic iteration (`each`) and stateful fold (`each ... with`), and pure value/outcome matching (`match`).

## Not built

None for `0.1.0`.

## Open

None for `0.1.0`.
