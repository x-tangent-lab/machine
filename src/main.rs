//! The `machine` command: combines the machines that its chain of files and
//! operations describes into one flat machine, and checks it, explores it,
//! prints it or runs it, with a shell command as the work of each state.

use std::env;
use std::error::Error;
use std::io::{self, Write};
use std::process::ExitCode;

use machine::{Description, Ending, Flat};
use serde::Serialize;
use serde_json::json;

fn main() -> ExitCode {
    let verbs = ["check", "explore", "flatten", "run"];
    let chain = cli_support::chain("machine", &verbs, env::args_os().skip(1));
    let status = chain.map_err(Into::into).and_then(|(verb, chain)| {
        let description: Description = cli_support::described(&chain)?;
        Ok(match description.flatten() {
            Ok(flat) => act(verb, &flat)?,
            Err(wrong) => said(&wrong),
        })
    });
    ExitCode::from(status.unwrap_or_else(|error: Box<dyn Error>| {
        eprintln!("machine: {error}");
        cli_support::FAILED
    }))
}

/// Does what the verb says with a flat machine, and returns the status to
/// end with.
fn act(verb: &str, flat: &Flat) -> Result<u8, Box<dyn Error>> {
    match verb {
        "check" => Ok(said(&flat.check())),
        "explore" => {
            let found = flat.explore();
            #[derive(Serialize)]
            struct Paths<'a> {
                end: &'a str,
                #[serde(flatten)]
                ending: &'a Ending,
            }
            for (end, ending) in &found.ends {
                print(&Paths { end, ending })?;
            }
            let pairs = |pairs: &[(String, String)]| -> Vec<String> {
                pairs
                    .iter()
                    .map(|(state, outcome)| format!("{state}:{outcome}"))
                    .collect()
            };
            let lists = [
                ("unreached", found.unreached.clone()),
                ("untaken", pairs(&found.untaken)),
                ("refused", pairs(&found.refused)),
            ];
            for (name, list) in lists.into_iter().filter(|(_, list)| !list.is_empty()) {
                print(&json!({ name: list }))?;
            }
            if found.cut_short {
                print(&json!("cut-short"))?;
            }
            Ok(0)
        }
        "flatten" => {
            let mut printed = io::stdout().lock();
            serde_json::to_writer_pretty(&mut printed, flat)?;
            writeln!(printed)?;
            Ok(0)
        }
        _ => run(flat),
    }
}

/// Runs a machine whose work is shell commands, once it has passed every
/// check, and prints each state as it starts, the outcome of its work, and
/// the outcome of the machine. Ends with 0 when that is `ok`.
fn run(flat: &Flat) -> Result<u8, Box<dyn Error>> {
    let mut wrong = flat.check();
    wrong.extend(flat.shell_check());
    if !wrong.is_empty() {
        return Ok(said(&wrong));
    }
    let mut failed = None;
    let ended = flat.run(|state, work| {
        let outcome = print(&json!({ "state": state }))
            .map(|()| machine::shell(work))
            .and_then(|outcome| print(&json!({ "outcome": outcome })).map(|()| outcome));
        outcome.unwrap_or_else(|error| {
            failed = Some(error);
            "fail".to_owned()
        })
    })?;
    if let Some(error) = failed {
        return Err(error.into());
    }
    print(&json!({ "ended": ended }))?;
    Ok(if ended == "ok" { 0 } else { 1 })
}

/// Prints one line of JSON, at once, so that it comes before what the next
/// command writes.
fn print(line: &impl Serialize) -> io::Result<()> {
    let mut printed = io::stdout().lock();
    serde_json::to_writer(&mut printed, line)?;
    writeln!(printed)?;
    printed.flush()
}

/// Says each thing that is wrong, and returns the status to end with: 1
/// when there is any.
fn said(wrong: &[String]) -> u8 {
    for wrong in wrong {
        eprintln!("machine: {wrong}");
    }
    u8::from(!wrong.is_empty())
}
