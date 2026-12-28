# machine

[![CI](https://github.com/x-tangent-lab/machine/actions/workflows/ci.yml/badge.svg)](https://github.com/x-tangent-lab/machine/actions/workflows/ci.yml)
[![Crates.io](https://img.shields.io/crates/v/x-tangent-lab-machine)](https://crates.io/crates/x-tangent-lab-machine)
[![docs.rs](https://img.shields.io/docsrs/x-tangent-lab-machine)](https://docs.rs/x-tangent-lab-machine)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-0f766e)](https://github.com/x-tangent-lab/machine/blob/main/LICENSE-MIT)

Describe state machines in a small typed language, verify every arm, type, DAG gate, and loop cap before anything runs, explore every path, draw them as DOT graphs, and run them — as a Rust library or the `machine` CLI.

![machine architecture](https://raw.githubusercontent.com/x-tangent-lab/machine/main/docs/architecture.svg)

## Install

```toml
[dependencies]
machine = { package = "x-tangent-lab-machine", version = "0.1.0" }
```

```bash
cargo install x-tangent-lab-machine
```

Prebuilt Linux (`x86_64-unknown-linux-musl`) and macOS (`aarch64-apple-darwin`) binaries are attached to [GitHub Releases](https://github.com/x-tangent-lab/machine/releases).

## Quick Start

Save a state machine in `release.machine`:

```machine
type Artifact = (digest: Text, size: Number)

# Produces a typed record from command output with a 30s time limit.
build -> @ok(Artifact) | @fail(...)
  run 30s: $ printf '{"digest":"sha256:9f86d0","size":42}\n'
    @ok(ART: Artifact, *)       -> ^@ok(ART)
    @timeout                    -> ^@fail(timed-out)
    @fail as F                  -> ^F
    *                           -> ^@fail(bad-json)

smoke(ART: Artifact) = ["echo", "smoke", "{{ART.digest}}"]

ship(VERSION) -> @ok(Artifact) | @fail(declined) | @fail(...)
  @fail as F                    -> ^F

  # Value-passing DAG with early-exit cancellation on any failure.
  stage: build & smoke(ART) < build(@ok(ART))
    ![..., @fail as F, ...]     -> ^F
    [@ok(ART), @ok]             -> approve(ART)
  # External wait with a 1h limit and bounded retries on unexpected answers.
  approve(ART: Artifact)[3]: ? "Ship {{ART.digest}} ({{VERSION}})?" 1h
    @ok(yes)                    -> ^@ok(ART)
    @ok(no)                     -> ^@fail(declined)
    @ok                         -> approve(ART)
    @exhausted                  -> ^@fail(declined)
    @timeout                    -> ^@fail(declined)
```

Verify statically, explore all paths without executing work, and run with an approval answer:

```text
$ machine check entry=release.machine start=ship
$ machine explore entry=release.machine start=ship arg.VERSION=v0.1.0
{"end":"^@fail(declined)","paths":7,"shortest":["stage:[@ok(ART), @ok]","approve:@ok(no)","^@fail(declined)"],"longest":["stage:[@ok(ART), @ok]","approve:@ok","approve:@ok","approve:@ok(no)","^@fail(declined)"]}
{"end":"^@ok(ART)","paths":3,"shortest":["stage:[@ok(ART), @ok]","approve:@ok(yes)","^@ok(ART)"],"longest":["stage:[@ok(ART), @ok]","approve:@ok","approve:@ok","approve:@ok(yes)","^@ok(ART)"]}
{"end":"^F","paths":6,"shortest":["stage:![..., @fail as F, ...]","^F"],"longest":["stage:[@ok(ART), @ok]","approve:@ok","approve:@ok","approve:@fail as F","^F"]}

$ echo 'approve yes' | machine run entry=release.machine start=ship arg.VERSION=v0.1.0 --no-show
{"start":"stage/build/run"}
{"state":"stage/build/run","outcome":"@ok(\"{\\\"digest\\\":\\\"sha256:9f86d0\\\",\\\"size\\\":42}\", \"\")"}
{"start":"stage/smoke"}
{"state":"stage/smoke","outcome":"@ok(\"smoke sha256:9f86d0\", \"\")"}
{"wait":"approve","about":"Ship sha256:9f86d0 (v0.1.0)?"}
{"state":"approve","outcome":"@ok(yes)"}
{"ended":"@ok(Artifact(digest = \"sha256:9f86d0\", size = 42))"}
```

Unbounded loops and unhandled outcomes are refused before any command executes:

```text
$ machine check entry=looping.machine
machine: a loop through `run` can go round for ever: it passes no cap of a machine that keeps running all along it
```

### Driving the Pure Core in Rust

The pure core compiles, verifies, explores, serializes versioned JSON IR (`schema_version = 1`), and steps immutable `Position` snapshots with zero OS or shell dependencies:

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
    api-build: step("cargo build -p api", LIMIT)
    & web-build: step("cargo build -p web", LIMIT)
    & e2e: step("cargo test --test e2e", LIMIT) < (api-build, web-build)
  )
    @ok                         -> ^@ok
    @fail(WHY)                  -> ^@fail(WHY)
"#;

let program = Program::of(machine::parse(src).unwrap(), &BTreeMap::new()).unwrap();
assert!(program.check_all(&BTreeMap::new()).is_empty());

// Flatten with an argument override and round-trip the versioned JSON IR.
let args = BTreeMap::from([("LIMIT".into(), Val::Text("30s".into()))]);
let flat = program.flatten(Some("ci"), &args).unwrap();
assert!(flat.check().is_empty());
let ir = serde_json::to_value(&flat).unwrap();
assert_eq!(ir["schema_version"], SCHEMA_VERSION);
let flat: Flat = serde_json::from_value(ir).unwrap();

// Only the two root builds are pending; a timeout in `api-build` blocks `e2e`
// and short-circuits `fail-fast` immediately without waiting on `web-build`.
let start = flat.start().unwrap();
let At::Pending(tasks) = flat.at(&start) else { panic!("expected pending tasks") };
let ready: Vec<&str> = tasks.iter().map(|t| t.state.as_str()).collect();
assert_eq!(
    ready,
    ["run/fail-fast/run/api-build/run", "run/fail-fast/run/web-build/run"]
);

let ended = flat
    .next(&start, ready[0], &Val::outcome(Head::Timeout, Vec::new()))
    .unwrap();
assert_eq!(
    flat.at(&ended),
    At::End(
        "^@fail(WHY)",
        &Val::outcome(Head::Fail, vec![Val::Text("timed-out".into())]),
    )
);
```

## Scope

- **Explicit, typed control flow:** modular `.machine` files with nominal records, named outcome types, lists, `Text`, 64-bit `Number`, bounded outcome polymorphism (`std: all`, `any`, `fail-fast`, `race`, `retry`, `fallback`, `with-cleanup`), exhaustive pattern matching, and JSON readings.
- **Structured concurrency & loops:** static `&` DAGs with outcome-filtered, disjunctive (`|`), and value-passing `<` gates (Kleene 3-valued logic), `!` early-exit cancellation, dynamic parallel `for` / sequential `each`, stateful `each ... with` folds, and synchronous `match`.
- **Static verification before work runs:** refuses missing/unreachable arms, type mismatches, unsatisfiable DAG diamonds, recursive calls, and loops missing a per-call visit cap (`state[N]:`).
- **Portable JSON IR & execution:** pure `wasm32`-ready core (`Flat`, `Position`, `SCHEMA_VERSION = 1`), finite path exploration, Graphviz DOT rendering, canonical formatting (`machine fmt`), multi-threaded execution with `concurrency`/`Cancel` and Unix process-group cleanup, and `save`/`resume` checkpointing.

## Cargo Features

| Feature | Default | Purpose |
|---|---|---|
| `--no-default-features` | — | Pure `wasm32`-ready core (`parse`, `syntax`, `Program::of`, `check`, `flatten`, `explore`, `graph`, `start`/`at`/`next`, `format`, `Val`) with zero OS/thread/shell dependencies |
| `run` | Via `command` | Filesystem module loading (`Program::load`), multi-threaded `Flat::run` / `Flat::run_with`, and shell work/wait runners (`Running`, `answer`) |
| `command` | On | `machine` CLI binary (implies `run`) |

## CLI Subcommands

| Command | Purpose |
|---|---|
| `machine check [--json]` | Validate modules, types, arms, DAGs, and caps before running |
| `machine explore` | Enumerate end outcomes, path counts, shortest/longest traces, and untaken arms |
| `machine flatten` | Emit compiled `Flat` JSON IR (`schema_version = 1`) |
| `machine graph` | Emit a Graphviz DOT graph of the flattened machine |
| `machine run` | Execute commands and waits, streaming NDJSON events (supports `--save` / `SIGINT` checkpointing) |
| `machine resume <file>` | Resume a saved run with wait deadlines and lock-file protection |
| `machine fmt [--check]` | Format `.machine` files or directories in canonical layout |

## Documentation

- **Documentation index & guide:** [`docs/README.md`](https://github.com/x-tangent-lab/machine/blob/main/docs/README.md), [`docs/guide.md`](https://github.com/x-tangent-lab/machine/blob/main/docs/guide.md)
- **Normative specification & ADRs:** [`docs/spec.md`](https://github.com/x-tangent-lab/machine/blob/main/docs/spec.md), [`docs/adr/`](https://github.com/x-tangent-lab/machine/blob/main/docs/adr)
- **Formal model & JSON IR reference:** [`docs/reference/model.md`](https://github.com/x-tangent-lab/machine/blob/main/docs/reference/model.md), [`docs/reference/ir.md`](https://github.com/x-tangent-lab/machine/blob/main/docs/reference/ir.md)
- **Golden conformance suite:** [`conformance/README.md`](https://github.com/x-tangent-lab/machine/blob/main/conformance/README.md)
- **Agent-readable documentation:** [`llms.txt`](https://github.com/x-tangent-lab/machine/blob/main/llms.txt) and [`llms-full.txt`](https://github.com/x-tangent-lab/machine/blob/main/llms-full.txt)
- **Changelog & security:** [`CHANGELOG.md`](https://github.com/x-tangent-lab/machine/blob/main/CHANGELOG.md), [`SECURITY.md`](https://github.com/x-tangent-lab/machine/blob/main/SECURITY.md)

## Contributing & License

`machine` welcomes bug reports and feature requests via GitHub Issues and does not accept external pull requests (see [`CONTRIBUTING.md`](https://github.com/x-tangent-lab/machine/blob/main/CONTRIBUTING.md)). Dual-licensed under [`MIT`](https://github.com/x-tangent-lab/machine/blob/main/LICENSE-MIT) or [`Apache-2.0`](https://github.com/x-tangent-lab/machine/blob/main/LICENSE-APACHE).
