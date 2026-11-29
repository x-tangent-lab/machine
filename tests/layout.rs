//! The layout of machine files: the files of the example and the standard
//! library are laid out already, and come back to it from another
//! indentation and from arrows out of their column; comments stay where
//! they stand, in lines that break or join.

use std::fs;
use std::path::PathBuf;

use machine::format;

/// The machine files of the example, and the standard library.
fn files() -> Vec<(PathBuf, String)> {
    let mut files = Vec::new();
    let mut folders = vec![PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/factory"
    ))];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else if path
                .extension()
                .is_some_and(|extension| extension == "machine")
            {
                let text = fs::read_to_string(&path).unwrap();
                files.push((path, text));
            }
        }
    }
    let std = include_str!("../src/std.machine");
    files.push(("std.machine".into(), std.to_owned()));
    files.sort();
    files
}

/// Each line twice as deep, but those that go on with a command line, which
/// are its own.
fn deeper(text: &str) -> String {
    let mut deeper = String::new();
    let mut command = false;
    for line in text.lines() {
        if command {
            deeper.push_str(line);
        } else {
            let indent = line.len() - line.trim_start().len();
            deeper.push_str(&" ".repeat(indent * 2));
            deeper.push_str(line.trim_start());
        }
        deeper.push('\n');
        command = line.ends_with('\\');
    }
    deeper
}

/// Each arrow of an arm right after its pattern.
fn unaligned(text: &str) -> String {
    let mut unaligned = String::new();
    for line in text.lines() {
        match line.find("  -> ") {
            Some(at) => {
                unaligned.push_str(line[..at].trim_end());
                unaligned.push_str(&line[at + 1..]);
            }
            None => unaligned.push_str(line),
        }
        unaligned.push('\n');
    }
    unaligned
}

#[test]
fn files_come_back_to_their_layout() {
    for (path, text) in files() {
        for (how, written) in [
            ("as it is", text.clone()),
            ("deeper", deeper(&text)),
            ("with unaligned arrows", unaligned(&text)),
        ] {
            let laid =
                format(&written).unwrap_or_else(|wrong| panic!("{}: {wrong}", path.display()));
            assert_eq!(laid, text, "{} {how}", path.display());
        }
    }
}

#[test]
fn comments_stay_where_they_stand() {
    let cases = [
        // Comments in a header that fits on one line keep it broken, one
        // parameter a line.
        (
            "publish(NOTE,  # the file\n        # Who reads it.\n        READER = \"team\") -> @ok  # done\n  send: $ true\n    @ok -> ^@ok\n",
            "publish(\n  NOTE,  # the file\n  # Who reads it.\n  READER = \"team\"\n) -> @ok  # done\n  send: $ true\n    @ok                         -> ^@ok\n",
        ),
        // A comment after a list of machines that joins goes with the
        // machine it followed, each on its line.
        (
            "checks = build  # the first\n  & test\n",
            "checks = build  # the first\n  & test\n",
        ),
        // A comment where no line can break is kept, at the end of the line.
        (
            "x -> @ok  # why\n  | @fail\n  send: $ true\n    @ -> ^@ok\n",
            "x -> @ok | @fail  # why\n  send: $ true\n    @                           -> ^@ok\n",
        ),
        // A command line takes the rest of its line: a comment that would
        // follow one goes before it.
        ("x =  # why\n  $ true\n", "# why\nx = $ true\n"),
        // A comment after the last line of a machine stays in it, and one
        // before a machine goes with it, after the blank line.
        (
            "x -> @ok\n  send: $ true\n    @ -> ^@ok\n  # more states here\n# The next one.\ny = $ true\n",
            "x -> @ok\n  send: $ true\n    @                           -> ^@ok\n  # more states here\n\n# The next one.\ny = $ true\n",
        ),
    ];
    for (written, laid) in cases {
        assert_eq!(format(written).unwrap(), laid, "{written}");
        assert_eq!(format(laid).unwrap(), laid, "{laid}");
    }
}
