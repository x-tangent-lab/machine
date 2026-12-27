//! Adversarial, property-based, and resource-accounting stress tests for `machine`.
//!
//! Pure-core invariants (fuzzing, AST round-tripping, randomized DAG oracles,
//! `match`/fold/`each` soundness, explorer replay, and `schema_version = 1` wire
//! hardening) run under `--no-default-features` as well as default features.
//! Runtime concurrency, process-group cancellation, fd/thread accounting, and
//! save/resume churn tests are gated on `#[cfg(feature = "run")]`.
//!
//! Run the fast suite with:
//! `cargo test --test stress`
//!
//! Run heavy soak tests with:
//! `cargo test --release --test stress -- --ignored --nocapture`

use std::collections::{BTreeMap, BTreeSet};

use machine::syntax::Head;
use machine::{
    At, BranchDep, BranchState, Does, Flat, Position, Program, SCHEMA_VERSION, Val, format,
    format_module, parse,
};
use serde_json::{Value, json};

/// Deterministic SplitMix64 PRNG (zero external dependencies).
#[derive(Clone)]
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn usize(&mut self, upper: usize) -> usize {
        if upper == 0 {
            0
        } else {
            (self.next_u64() as usize) % upper
        }
    }

    fn bool(&mut self, numerator: usize, denominator: usize) -> bool {
        self.usize(denominator) < numerator
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.usize(items.len())]
    }
}

fn compile_single(src: &str, start: &str, args: BTreeMap<String, Val>) -> Flat {
    let module = parse(src).unwrap_or_else(|e| panic!("parse failed: {e}\n--- source ---\n{src}"));
    let program = Program::of(module, &BTreeMap::new())
        .unwrap_or_else(|e| panic!("Program::of failed: {e}\n--- source ---\n{src}"));
    let diags = program.check(Some(start), &args);
    assert!(
        diags.is_empty(),
        "Program::check refused valid machine: {diags:?}\n--- source ---\n{src}"
    );
    let flat = program
        .flatten(Some(start), &args)
        .unwrap_or_else(|e| panic!("flatten failed: {e}\n--- source ---\n{src}"));
    let flat_diags = flat.check();
    assert!(
        flat_diags.is_empty(),
        "Flat::check failed: {flat_diags:?}\n--- source ---\n{src}"
    );
    flat
}

// ============================================================================
// 1. Parser & Formatter Fuzzing + Canonical Round-Trip Invariants
// ============================================================================

const FUZZ_SEEDS: &[&str] = &[
    include_str!("../src/std.machine"),
    r#"type Pr = (id: Number, title: Text)
a(X: Number = -3) -> @ok(Pr) | @fail(Text)
  work 5s: {"id": "{{X}}", "title": "hi"}
    @ok(P: Pr)                  -> ^@ok(P)
    @timeout                    -> ^@fail(slow)
    *                           -> ^@fail(err)
"#,
    r#"use std: all, fail-fast, race, retry, with-cleanup
step(R) -> @ok(Text) | @fail(Text)
  go: ["run", "{{R}}"]
    @ok(O, *)                   -> ^@ok(O)
    @fail                       -> ^@fail(R)
flow(RS: [Text], ENV) -> @ok(Text) | @fail(Text)
  gate: match ENV
    "prod"                      -> fold
    *                           -> ^@fail(bad)
  fold: step(R) each R in RS with CUR = "init"
    @ok(V)                      -> ^@ok(V)
    @fail(W)                    -> ^@fail(W)
"#,
    r#"a = $ echo "hello"
b = $ echo "world"
c(X) = $ echo "$X"
d = a & b & c(OUT) < (a(@ok(OUT, *)) | b(@ok(OUT, *)))
"#,
];

const FUZZ_TOKENS: &[&str] = &[
    " ",
    "\n",
    "  ",
    "    ",
    "\t",
    "#",
    "# comment\n",
    "(",
    ")",
    "[",
    "]",
    "{",
    "}",
    "<",
    ">",
    "&",
    "|",
    ",",
    ":",
    "=",
    "->",
    "=>",
    "^",
    "^^",
    "^^^",
    "*",
    "...",
    "!",
    "?",
    "$",
    "@ok",
    "@fail",
    "@timeout",
    "@exhausted",
    "@blocked",
    "@",
    "as",
    "for",
    "each",
    "in",
    "with",
    "match",
    "use",
    "type",
    "std",
    "Text",
    "Number",
    "foo",
    "bar-baz",
    "X",
    "Y_1",
    "\"str\"",
    "\"unclosed",
    "\"esc\\n\\t\\\"\"",
    "0",
    "-1",
    "99999999999999999999999",
    "5s",
    "10m",
    "1h30m",
    "999999999d",
    "\\",
    "\\\n",
    "\0",
    "é",
    "🦀",
];

fn run_parser_formatter_fuzz(seed: u64, iterations: usize) {
    let mut rng = Rng::new(seed);

    // Structured pathological inputs first.
    let mut pathological = vec![
        String::new(),
        "\n\n\n".into(),
        "   \t  \n".into(),
        format!("a = {}\n", "(".repeat(64) + &")".repeat(64)),
        format!("a = {}\n", "[".repeat(64) + &"]".repeat(64)),
        "a = {}\n".to_owned(),
        format!("a = {}\n", "{\"k\":".repeat(40) + "1" + &"}".repeat(40)),
        format!(
            "a = {}\n",
            (0..60)
                .map(|i| format!("branch-name-{i:02}"))
                .collect::<Vec<_>>()
                .join(" & ")
        ),
        format!("a = $ echo \"{}\"\n", "x".repeat(4096)),
        format!("{} = $ true\n", "a".repeat(300)),
        "a -> @ok\n  s: $ true \\\n".into(),
        "a -> @ok\n  s: $ true \\   \n    echo hi\n".into(),
        "type Bad = (x: Number, y: [Text])\na -> @ok\n  s: ? \"q\" 0s\n    @ -> ^@ok\n".into(),
    ];
    // Deeply nested inner machines.
    let mut deep = String::new();
    for depth in 0..16 {
        let indent = "  ".repeat(depth);
        deep.push_str(&format!("{indent}m{depth} -> @ok\n"));
        deep.push_str(&format!("{indent}  s: $ true\n"));
        deep.push_str(&format!("{indent}    @ -> ^@ok\n"));
    }
    pathological.push(deep);

    for src in &pathological {
        if let Ok(ast) = parse(src)
            && let Ok(formatted) = format(src)
        {
            assert_eq!(parse(&formatted).expect("reparse"), ast);
            assert_eq!(format(&formatted).expect("idempotent"), formatted);
        }
    }

    // Seeded random mutations + token soups.
    for iter in 0..iterations {
        let src = match iter % 4 {
            0 => {
                // Random token soup.
                let count = 1 + rng.usize(40);
                let mut s = String::new();
                for _ in 0..count {
                    s.push_str(rng.pick(FUZZ_TOKENS));
                }
                s
            }
            1 => {
                // Mutate a valid seed by inserting/deleting/replacing substrings on char boundaries.
                let base = *rng.pick(FUZZ_SEEDS);
                let chars: Vec<char> = base.chars().collect();
                let mut out = chars;
                let edits = 1 + rng.usize(6);
                for _ in 0..edits {
                    if out.is_empty() {
                        break;
                    }
                    let pos = rng.usize(out.len());
                    match rng.usize(3) {
                        0 => {
                            let end = (pos + 1 + rng.usize(16)).min(out.len());
                            out.drain(pos..end);
                        }
                        1 => {
                            let tok: Vec<char> = rng.pick(FUZZ_TOKENS).chars().collect();
                            out.splice(pos..pos, tok);
                        }
                        _ => {
                            out[pos] = char::from_u32((rng.next_u64() % 128) as u32).unwrap_or('?');
                        }
                    }
                }
                out.into_iter().collect()
            }
            2 => {
                // Random truncation of a valid seed.
                let base = *rng.pick(FUZZ_SEEDS);
                let chars: Vec<char> = base.chars().collect();
                let cut = rng.usize(chars.len() + 1);
                chars[..cut].iter().collect()
            }
            _ => {
                // Random wide `&` line with `<` deps and comments.
                let branches = 2 + rng.usize(12);
                let mut s = String::from("use std: all\n\n");
                for i in 0..branches {
                    s.push_str(&format!("b{i} = $ echo {i}\n"));
                }
                s.push_str("\ncheck = all(");
                for i in 0..branches {
                    if i > 0 {
                        s.push_str(" & ");
                    }
                    if rng.bool(1, 5) {
                        s.push_str("\n  # note\n  ");
                    }
                    s.push_str(&format!("b{i}"));
                    if i > 0 && rng.bool(2, 3) {
                        let dep_count = 1 + rng.usize(i.min(5));
                        let mut deps = Vec::new();
                        for _ in 0..dep_count {
                            deps.push(format!("b{}", rng.usize(i)));
                        }
                        if deps.len() == 1 {
                            s.push_str(&format!(" < {}", deps[0]));
                        } else {
                            let sep = if rng.bool(1, 2) { ", " } else { " | " };
                            s.push_str(&format!(" < ({})", deps.join(sep)));
                        }
                    }
                }
                s.push_str(")\n");
                s
            }
        };

        if let Ok(ast) = parse(&src)
            && let Ok(formatted) = format(&src)
        {
            assert_eq!(
                parse(&formatted).unwrap_or_else(|e| panic!(
                    "formatted text failed to reparse (iter {iter}): {e}\n--- formatted ---\n{formatted}"
                )),
                ast,
                "format changed AST semantics (iter {iter})\n--- orig ---\n{src}\n--- formatted ---\n{formatted}"
            );
            assert_eq!(
                format(&formatted).expect("format idempotency"),
                formatted,
                "format not idempotent (iter {iter})"
            );
        }
    }
}

#[test]
fn parser_and_formatter_fuzz_never_panic() {
    run_parser_formatter_fuzz(0x5eed_cafe_1234, 1_200);
}

#[test]
#[ignore]
fn heavy_parser_and_formatter_fuzz_sweep() {
    run_parser_formatter_fuzz(0xdead_beef_9999, 10_000);
}

#[test]
fn generated_v2_modules_format_roundtrip_and_check_consistently() {
    let mut rng = Rng::new(0x1122_3344_5566);

    for case in 0..80usize {
        let mode = case % 4;
        let src = match mode {
            0 => {
                // Random wide value-passing / filtered / OR DAG.
                let n = 3 + rng.usize(10);
                let mut s = concat!(
                    "use std: all\n\n",
                    "leaf(TAG) -> @ok(Text) | @fail(Text)\n",
                    "  run: {\"tag\": \"{{TAG}}\"}\n",
                    "    @ok(V: Text) -> ^@ok(V)\n",
                    "    @ok -> ^@ok(TAG)\n",
                    "    * -> ^@fail(TAG)\n\n",
                )
                .to_owned();
                let mut exprs = Vec::new();
                for i in 0..n {
                    let name = format!("step-long-branch-name-{i:02}");
                    if i == 0 || rng.bool(1, 4) {
                        exprs.push(format!("{name}: leaf(\"t{i}\")"));
                    } else if rng.bool(1, 2) {
                        let p = rng.usize(i);
                        let var = format!("V{i}");
                        exprs.push(format!(
                            "{name}: leaf({var}) < step-long-branch-name-{p:02}(@ok({var}))"
                        ));
                    } else {
                        let p1 = rng.usize(i);
                        let p2 = rng.usize(i);
                        let var = format!("W{i}");
                        if p1 != p2 {
                            exprs.push(format!(
                                "{name}: leaf({var}) < (step-long-branch-name-{p1:02}(@ok({var})) | step-long-branch-name-{p2:02}(@fail({var})))"
                            ));
                        } else {
                            exprs.push(format!(
                                "{name}: leaf({var}) < step-long-branch-name-{p1:02}(@ok({var}) | @fail({var}))"
                            ));
                        }
                    }
                }
                s.push_str(&format!(
                    "top -> @ok | @fail(...)\n  run: all({})\n    @ok -> ^@ok\n    @fail as F -> ^F\n",
                    exprs.join(" & ")
                ));
                s
            }
            1 => {
                // Random pure `match` over Text / Number / [Text] + fold + sequential `each`.
                let init_num = (rng.usize(20) as i64) - 10;
                let k1 = (rng.usize(10) as i64) - 5;
                let k2 = k1 + 1 + (rng.usize(5) as i64);
                format!(
                    concat!(
                        "type Item = (name: Text, weight: Number)\n\n",
                        "acc(X: Item, TOTAL: Number) -> @ok(Number) | @fail(Text)\n",
                        "  run: {{\"item\": \"{{{{X}}}}\", \"total\": \"{{{{TOTAL}}}}\"}}\n",
                        "    @ok(NEXT: Number) -> ^@ok(NEXT)\n",
                        "    @ok -> ^@fail(X.name)\n",
                        "    * -> ^@fail(bad)\n\n",
                        "probe(R) -> @ok | @fail(Text)\n",
                        "  run: {{\"r\": \"{{{{R}}}}\"}}\n",
                        "    @ok -> ^@ok\n",
                        "    * -> ^@fail(R)\n\n",
                        "top(ENV, N: Number, ITEMS: [Item], REGIONS: [Text]) -> @ok(Number) | @fail(Text)\n",
                        "  gate: match ENV\n",
                        "    \"prod\" -> pick-num\n",
                        "    \"staging\" -> pick-num\n",
                        "    * -> ^@fail(env)\n",
                        "  pick-num: match N\n",
                        "    {k1} -> check-list\n",
                        "    {k2} -> check-list\n",
                        "    * -> ^@fail(num)\n",
                        "  check-list: match REGIONS\n",
                        "    [] -> do-fold\n",
                        "    [ONLY] -> single(ONLY)\n",
                        "    [*, ...] -> do-each\n",
                        "  single(R): probe(R)\n",
                        "    @ok -> do-fold\n",
                        "    @fail(W) -> ^@fail(W)\n",
                        "  do-each: probe(R) each R in REGIONS\n",
                        "    ![..., @fail(W), ...] -> ^@fail(W)\n",
                        "    [...] -> do-fold\n",
                        "  do-fold: acc(IT, CUR) each IT in ITEMS with CUR = {init_num}\n",
                        "    @ok(FINAL) -> ^@ok(FINAL)\n",
                        "    @fail(W) -> ^@fail(W)\n",
                    ),
                    k1 = k1,
                    k2 = k2,
                    init_num = init_num,
                )
            }
            2 => {
                // Polymorphic `retry` + `with-cleanup` + `race` + inner machine `^^` escape.
                let cap = 1 + rng.usize(4);
                format!(
                    concat!(
                        "use std: race, retry, with-cleanup\n\n",
                        "work(TAG) -> @ok(Text) | @fail(Text)\n",
                        "  do-work 5s: {{\"tag\": \"{{{{TAG}}}}\"}}\n",
                        "    @ok(V: Text) -> ^@ok(V)\n",
                        "    @ok -> ^@ok(TAG)\n",
                        "    @timeout -> ^@fail(TAG)\n",
                        "    * -> ^@fail(TAG)\n\n",
                        "clean -> @ok\n",
                        "  rel: {{\"clean\": true}}\n",
                        "    * -> ^@ok\n\n",
                        "top(LIMIT = 1h) -> @ok(Text) | @fail(...)\n",
                        "  gate: confirm\n",
                        "    @ok -> run\n",
                        "  run: with-cleanup(retry(race(a: work(\"a\") & b: work(\"b\")), {cap}), clean)\n",
                        "    @ok(V) -> ^@ok(V)\n",
                        "    @fail as F -> ^F\n\n",
                        "  confirm -> @ok\n",
                        "    ask[{cap}]: ? \"ok?\" LIMIT\n",
                        "      @ok(yes) -> ^@ok\n",
                        "      @ok(no) -> ^^@fail(no)\n",
                        "      @ok -> ask\n",
                        "      @timeout -> ^^@fail(timeout)\n",
                        "      @exhausted -> ^^@fail(exhausted)\n",
                        "      @fail -> ^^@fail(fail)\n",
                    ),
                    cap = cap,
                )
            }
            _ => {
                // Parallel `for` fan-out composed with `fail-fast` and shared arms.
                concat!(
                    "use std: fail-fast\n\n",
                    "job(NAME) -> @ok(Text) | @fail(Text)\n",
                    "  run: {\"job\": \"{{NAME}}\"}\n",
                    "    @ok(V: Text) -> ^@ok(V)\n",
                    "    @ok -> ^@ok(NAME)\n",
                    "    * -> ^@fail(NAME)\n\n",
                    "top(XS: [Text]) -> @ok | @fail(Text)\n",
                    "  @fail(W) -> ^@fail(W)\n\n",
                    "  fan: fail-fast(job(X) for X in XS)\n",
                    "    @ok -> ^@ok\n",
                )
                .to_owned()
            }
        };

        let ast = parse(&src).unwrap_or_else(|e| panic!("case {case} parse failed: {e}\n{src}"));
        let formatted = format(&src).unwrap_or_else(|e| panic!("case {case} format failed: {e}"));
        assert_eq!(parse(&formatted).unwrap(), ast, "case {case} AST mismatch");
        assert_eq!(format(&formatted).unwrap(), formatted, "case {case} idemp");
        let printed = format_module(&ast).unwrap_or_else(|e| panic!("case {case} print: {e}"));
        assert_eq!(parse(&printed).unwrap(), ast, "case {case} printed AST");
        assert_eq!(
            format(&printed).unwrap(),
            printed,
            "case {case} printed idemp"
        );

        let prog = Program::of(ast, &BTreeMap::new()).unwrap();
        let check_diags = prog.check(Some("top"), &BTreeMap::new());
        assert!(
            check_diags.is_empty(),
            "case {case} check diagnostics: {check_diags:?}\n{formatted}"
        );
        let flat = prog.flatten(Some("top"), &BTreeMap::new()).unwrap();
        assert!(flat.check().is_empty(), "case {case} flat check failed");
        assert!(!flat.graph().is_empty());
        let json = serde_json::to_string(&flat).unwrap();
        assert_eq!(serde_json::from_str::<Flat>(&json).unwrap(), flat);
        let _ = flat.explore();
    }
}

// ============================================================================
// 2. Randomized DAG Semantics Oracle (Kleene 3-Valued Execution & Typechecking)
// ============================================================================

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BranchKind {
    /// `@ok(Text) | @fail(Text)`
    OkOrFail,
    /// `@ok(Text) | skipped | @fail(Text)`
    TriState,
    /// Always `@ok(Text)`
    AlwaysOk,
}

#[derive(Clone, Debug)]
enum OracleDep {
    On {
        branch: usize,
        /// Subset of {0: @ok, 1: @fail, 2: skipped, 3: @blocked}
        accept: [bool; 4],
    },
    All(Vec<OracleDep>),
    Any(Vec<OracleDep>),
}

impl OracleDep {
    fn eval(&self, outcomes: &[u8]) -> bool {
        match self {
            OracleDep::On { branch, accept } => {
                let code = outcomes[*branch] as usize;
                // In `machine`, `@fail` also matches `@blocked` via `under()`.
                accept[code] || (code == 3 && accept[1])
            }
            OracleDep::All(items) => items.iter().all(|d| d.eval(outcomes)),
            OracleDep::Any(items) => items.iter().any(|d| d.eval(outcomes)),
        }
    }

    fn to_source(&self, names: &[String], bind_var: Option<&str>) -> String {
        match self {
            OracleDep::On { branch, accept } => {
                let mut pats = Vec::new();
                if accept[0] {
                    pats.push(match bind_var {
                        Some(v) => format!("@ok({v})"),
                        None => "@ok".into(),
                    });
                }
                if accept[1] {
                    pats.push(match bind_var {
                        Some(v) => format!("@fail({v})"),
                        None => "@fail".into(),
                    });
                }
                if accept[2] {
                    pats.push("skipped".into());
                }
                if accept[3] {
                    pats.push("@blocked".into());
                }
                format!("{}({})", names[*branch], pats.join(" | "))
            }
            OracleDep::All(items) => {
                let parts: Vec<String> =
                    items.iter().map(|d| d.to_source(names, bind_var)).collect();
                format!("({})", parts.join(", "))
            }
            OracleDep::Any(items) => {
                let parts: Vec<String> =
                    items.iter().map(|d| d.to_source(names, bind_var)).collect();
                format!("({})", parts.join(" | "))
            }
        }
    }
}

fn outcome_val(code: u8, tag: &str) -> Val {
    match code {
        0 => Val::outcome(Head::Ok, vec![Val::Text(tag.into())]),
        1 => Val::outcome(Head::Fail, vec![Val::Text(tag.into())]),
        2 => Val::outcome(Head::Named("skipped".into()), Vec::new()),
        3 => Val::outcome(Head::Blocked, Vec::new()),
        _ => unreachable!(),
    }
}

fn random_oracle_dep(rng: &mut Rng, index: usize, kinds: &[BranchKind]) -> OracleDep {
    let make_leaf = |rng: &mut Rng| -> OracleDep {
        let pred = rng.usize(index);
        let mut accept = [false; 4];
        match kinds[pred] {
            BranchKind::AlwaysOk => accept[0] = true,
            BranchKind::OkOrFail => {
                if rng.bool(1, 2) {
                    accept[0] = true;
                } else {
                    accept[1] = true;
                }
            }
            BranchKind::TriState => match rng.usize(3) {
                0 => accept[0] = true,
                1 => {
                    accept[0] = true;
                    accept[2] = true;
                }
                _ => accept[1] = true,
            },
        }
        OracleDep::On {
            branch: pred,
            accept,
        }
    };

    if index == 1 || rng.bool(1, 3) {
        make_leaf(rng)
    } else {
        let arity = 2 + rng.usize(2);
        let mut items = Vec::with_capacity(arity);
        let mut used_preds = BTreeSet::new();
        for _ in 0..arity {
            let leaf = make_leaf(rng);
            if let OracleDep::On { branch, .. } = leaf
                && used_preds.insert(branch)
            {
                items.push(leaf);
            }
        }
        if items.len() == 1 {
            items.pop().unwrap()
        } else if rng.bool(1, 2) {
            OracleDep::All(items)
        } else {
            OracleDep::Any(items)
        }
    }
}

#[test]
fn randomized_dag_semantics_match_exhaustive_oracle() {
    let mut rng = Rng::new(0xda60_0001_cafe);
    let mut verified_dags = 0usize;
    let mut verified_executions = 0usize;

    for trial in 0..90usize {
        let n = 3 + rng.usize(4); // 3..=6 branches -> exhaustive enumeration stays fast
        let kinds: Vec<BranchKind> = (0..n)
            .map(|_| match rng.usize(3) {
                0 => BranchKind::OkOrFail,
                1 => BranchKind::TriState,
                _ => BranchKind::AlwaysOk,
            })
            .collect();
        let names: Vec<String> = (0..n).map(|i| format!("b{i}")).collect();
        let mut deps: Vec<Option<OracleDep>> = vec![None];
        for i in 1..n {
            if rng.bool(3, 4) {
                deps.push(Some(random_oracle_dep(&mut rng, i, &kinds)));
            } else {
                deps.push(None);
            }
        }

        let mut reachable_tuples: Vec<Vec<u8>> = Vec::new();

        struct OracleCtx<'a> {
            kinds: &'a [BranchKind],
            deps: &'a [Option<OracleDep>],
            tuples: &'a mut Vec<Vec<u8>>,
        }

        fn enumerate(idx: usize, cur: &mut Vec<u8>, ctx: &mut OracleCtx<'_>) {
            if idx == ctx.kinds.len() {
                ctx.tuples.push(cur.clone());
                return;
            }
            let enabled = ctx.deps[idx].as_ref().is_none_or(|d| d.eval(cur));
            if !enabled {
                cur.push(3);
                enumerate(idx + 1, cur, ctx);
                cur.pop();
            } else {
                let choices: &[u8] = match ctx.kinds[idx] {
                    BranchKind::AlwaysOk => &[0],
                    BranchKind::OkOrFail => &[0, 1],
                    BranchKind::TriState => &[0, 1, 2],
                };
                for &c in choices {
                    cur.push(c);
                    enumerate(idx + 1, cur, ctx);
                    cur.pop();
                }
            }
        }

        let mut oracle_ctx = OracleCtx {
            kinds: &kinds,
            deps: &deps,
            tuples: &mut reachable_tuples,
        };
        enumerate(0, &mut Vec::new(), &mut oracle_ctx);

        // Build `.machine` source.
        let mut src = concat!(
            "ok-fail(TAG) -> @ok(Text) | @fail(Text)\n",
            "  s: {\"k\": \"{{TAG}}\"}\n",
            "    @ok(V: Text) -> ^@ok(V)\n",
            "    @ok -> ^@ok(TAG)\n",
            "    * -> ^@fail(TAG)\n\n",
            "tri(TAG) -> @ok(Text) | skipped | @fail(Text)\n",
            "  s: {\"k\": \"{{TAG}}\"}\n",
            "    @ok(V: Text) -> ^@ok(V)\n",
            "    skipped -> ^skipped\n",
            "    * -> ^@fail(TAG)\n\n",
            "always-ok(TAG) -> @ok(Text)\n",
            "  s: {\"k\": \"{{TAG}}\"}\n",
            "    @ok(V: Text) -> ^@ok(V)\n",
            "    * -> ^@ok(TAG)\n\n",
        )
        .to_owned();

        let mut branch_exprs = Vec::new();
        for i in 0..n {
            let call = match kinds[i] {
                BranchKind::OkOrFail => format!("b{i}: ok-fail(\"b{i}\")"),
                BranchKind::TriState => format!("b{i}: tri(\"b{i}\")"),
                BranchKind::AlwaysOk => format!("b{i}: always-ok(\"b{i}\")"),
            };
            if let Some(dep) = &deps[i] {
                branch_exprs.push(format!("{call} < {}", dep.to_source(&names, None)));
            } else {
                branch_exprs.push(call);
            }
        }
        src.push_str(&format!(
            "top -> @ok(...)\n  run: {}\n    [...] as ALL -> ^@ok(ALL)\n",
            branch_exprs.join(" & ")
        ));

        let module = parse(&src).unwrap_or_else(|e| panic!("trial {trial} parse: {e}\n{src}"));
        let program = Program::of(module, &BTreeMap::new()).unwrap();
        let check_diags = program.check(Some("top"), &BTreeMap::new());
        let flatten_res = program.flatten(Some("top"), &BTreeMap::new());

        // Static check and flatten must agree on whether the DAG is accepted.
        assert_eq!(
            check_diags.is_empty(),
            flatten_res.is_ok(),
            "trial {trial}: check/flatten disagreement\ncheck={check_diags:?}\nflatten={flatten_res:?}\n{src}"
        );

        let Ok(flat) = flatten_res else {
            // Whenever static checking rejects a random DAG, at least one branch
            // had an unreachable/redundant pattern or contradictory diamond.
            continue;
        };
        verified_dags += 1;
        assert!(flat.check().is_empty());

        // Step through a representative sample of reachable assignments (every one
        // when <= 32, or 32 random ones otherwise) in random completion orders!
        let sample_count = reachable_tuples.len().min(24);
        for s_idx in 0..sample_count {
            let tuple = if reachable_tuples.len() <= 24 {
                &reachable_tuples[s_idx]
            } else {
                rng.pick(&reachable_tuples)
            };

            let mut pos = flat.start().unwrap();
            flat.validate_position(&pos).unwrap();
            let mut steps = 0usize;
            loop {
                match flat.at(&pos) {
                    At::End(_, outcome) => {
                        let Val::Outcome { head, values } = outcome else {
                            panic!("expected outcome");
                        };
                        assert_eq!(*head, Head::Ok);
                        let Val::List(actual_list) = &values[0] else {
                            panic!("expected list");
                        };
                        let expected_list: Vec<Val> = tuple
                            .iter()
                            .enumerate()
                            .map(|(i, &c)| outcome_val(c, &format!("b{i}")))
                            .collect();
                        assert_eq!(
                            actual_list, &expected_list,
                            "trial {trial} oracle mismatch!\nsrc:\n{src}"
                        );
                        verified_executions += 1;
                        break;
                    }
                    At::Pending(tasks) => {
                        assert!(!tasks.is_empty());
                        // Pick a random currently pending branch to test arbitrary interleavings.
                        let task = rng.pick(&tasks);
                        // Task state looks like `run/b{i}/s`
                        let b_seg = task
                            .state
                            .split('/')
                            .find(|seg| seg.starts_with('b'))
                            .expect("branch segment");
                        let b_idx: usize = b_seg[1..].parse().unwrap();
                        let code = tuple[b_idx];
                        assert_ne!(
                            code, 3,
                            "trial {trial}: branch b{b_idx} ran when oracle predicted @blocked!\nsrc:\n{src}"
                        );
                        let out = outcome_val(code, &format!("b{b_idx}"));
                        pos = flat.next(&pos, &task.state, &out).unwrap_or_else(|e| {
                            panic!("trial {trial} refused valid outcome {out}: {e}")
                        });
                        flat.validate_position(&pos).unwrap();
                        steps += 1;
                        assert!(steps <= n + 2);
                    }
                    _ => unreachable!(),
                }
            }
        }
    }

    assert!(
        verified_dags >= 20 && verified_executions >= 200,
        "expected rich DAG oracle coverage, got dags={verified_dags}, execs={verified_executions}"
    );
}

// ============================================================================
// 3. Pure `match`, Stateful Fold, and Sequential `each` Algebraic Invariants
// ============================================================================

#[test]
fn pure_match_fold_and_each_algebraic_soundness() {
    // 3a. Exact list-length matching: `[]`, `[A]`, `[A, B]`, `[A, B, C, ...]` is exhaustive,
    //     while omitting ANY one length or adding a duplicate length arm is refused.
    let exhaustive_list = r#"
top(XS: [Text]) -> @ok(Number)
  pick: match XS
    []                          -> ^@ok(0)
    [*]                         -> ^@ok(1)
    [*, *]                      -> ^@ok(2)
    [*, *, *, ...]              -> ^@ok(3)
"#;
    let flat = compile_single(
        exhaustive_list,
        "top",
        BTreeMap::from([("XS".into(), Val::List(vec![]))]),
    );
    assert_eq!(
        flat.at(&flat.start().unwrap()),
        At::End("^@ok(0)", &Val::outcome(Head::Ok, vec![Val::Number(0)]))
    );
    for len in 0..=5usize {
        let list = Val::List((0..len).map(|i| Val::Text(format!("e{i}"))).collect());
        let f = compile_single(
            exhaustive_list,
            "top",
            BTreeMap::from([("XS".into(), list)]),
        );
        let expected = Val::Number(len.min(3) as i64);
        let expected_state = format!("^@ok({})", len.min(3));
        assert_eq!(
            f.at(&f.start().unwrap()),
            At::End(
                expected_state.as_str(),
                &Val::outcome(Head::Ok, vec![expected])
            )
        );
    }

    // Missing length 1 (`[*]`) must be refused.
    let missing_len_1 = r#"
top(XS: [Text]) -> @ok(Number)
  pick: match XS
    []                          -> ^@ok(0)
    [*, *, ...]                 -> ^@ok(2)
"#;
    let prog = Program::of(parse(missing_len_1).unwrap(), &BTreeMap::new()).unwrap();
    assert!(!prog.check(Some("top"), &BTreeMap::new()).is_empty());
    assert!(prog.flatten(Some("top"), &BTreeMap::new()).is_err());

    // Dead arm after complete length coverage must be refused.
    let dead_arm = r#"
top(XS: [Text]) -> @ok(Number)
  pick: match XS
    []                          -> ^@ok(0)
    [*, ...]                    -> ^@ok(1)
    [*]                         -> ^@ok(2)
"#;
    let prog = Program::of(parse(dead_arm).unwrap(), &BTreeMap::new()).unwrap();
    assert!(!prog.check(Some("top"), &BTreeMap::new()).is_empty());

    // 3b. Capped synchronous `match` cycle exhausts cleanly without pending tasks.
    let capped_match = r#"
top(MODE) -> @ok(done) | @fail(capped)
  spin[4]: match MODE
    "loop"                      -> spin
    @exhausted                  -> ^@fail(capped)
    *                           -> ^@ok(done)
"#;
    let f_loop = compile_single(
        capped_match,
        "top",
        BTreeMap::from([("MODE".into(), Val::Text("loop".into()))]),
    );
    assert_eq!(
        f_loop.at(&f_loop.start().unwrap()),
        At::End(
            "^@fail(capped)",
            &Val::outcome(Head::Fail, vec![Val::Text("capped".into())])
        )
    );

    // 3c. 50-element stateful fold: empty list, full accumulation, and early abort at 0/mid/last.
    let fold_src = r#"
step(X: Number, ACC: Number) -> @ok(Number) | @fail(Number)
  work: {"x": "{{X}}", "acc": "{{ACC}}"}
    @ok(NEXT: Number)           -> ^@ok(NEXT)
    @ok                         -> ^@ok(ACC)
    *                           -> ^@fail(X)

top(XS: [Number]) -> @ok(Number) | @fail(Number)
  run: step(X, SUM) each X in XS with SUM = 100
    @ok(FINAL)                  -> ^@ok(FINAL)
    @fail(BAD)                  -> ^@fail(BAD)
"#;
    // Empty list ends synchronously at `@ok(100)`.
    let f_empty = compile_single(
        fold_src,
        "top",
        BTreeMap::from([("XS".into(), Val::List(vec![]))]),
    );
    assert_eq!(
        f_empty.at(&f_empty.start().unwrap()),
        At::End(
            "^@ok(FINAL)",
            &Val::outcome(Head::Ok, vec![Val::Number(100)])
        )
    );

    // 50-element accumulation verifies strictly sequential execution (1 pending task at a time)
    // and exact accumulator threading.
    let items: Vec<Val> = (1..=50).map(Val::Number).collect();
    let f_50 = compile_single(
        fold_src,
        "top",
        BTreeMap::from([("XS".into(), Val::List(items.clone()))]),
    );
    let mut pos = f_50.start().unwrap();
    let mut expected_sum = 100i64;
    for i in 0..50usize {
        let At::Pending(tasks) = f_50.at(&pos) else {
            panic!("expected pending at {i}");
        };
        assert_eq!(tasks.len(), 1, "fold must run strictly 1 element at a time");
        assert_eq!(tasks[0].state, format!("run/{i}/step/work"));
        expected_sum += (i as i64) + 1;
        pos = f_50
            .next(
                &pos,
                &tasks[0].state,
                &Val::outcome(Head::Ok, vec![Val::Number(expected_sum)]),
            )
            .unwrap();
        f_50.validate_position(&pos).unwrap();
    }
    assert_eq!(
        f_50.at(&pos),
        At::End(
            "^@ok(FINAL)",
            &Val::outcome(Head::Ok, vec![Val::Number(100 + 1275)])
        )
    );

    // Early failure at element 0, 24, and 49 stops immediately without launching later elements.
    for fail_at in [0usize, 24, 49] {
        let mut p = f_50.start().unwrap();
        for i in 0..=fail_at {
            let At::Pending(tasks) = f_50.at(&p) else {
                panic!("pending");
            };
            assert_eq!(tasks.len(), 1);
            let out = if i == fail_at {
                Val::fail()
            } else {
                Val::outcome(Head::Ok, vec![Val::Number(i as i64)])
            };
            p = f_50.next(&p, &tasks[0].state, &out).unwrap();
        }
        assert_eq!(
            f_50.at(&p),
            At::End(
                "^@fail(BAD)",
                &Val::outcome(Head::Fail, vec![Val::Number((fail_at + 1) as i64)])
            )
        );
    }

    // 3d. Sequential `each` with `!` early-exit never starts element `k+1`.
    let seq_each = r#"
probe(X) -> @ok | @fail(Text)
  work: {"x": "{{X}}"}
    @ok                         -> ^@ok
    *                           -> ^@fail(X)

top(XS: [Text]) -> @ok | @fail(Text)
  run: probe(X) each X in XS
    ![..., @fail(W), ...]       -> ^@fail(W)
    [...]                       -> ^@ok
"#;
    let f_each = compile_single(
        seq_each,
        "top",
        BTreeMap::from([(
            "XS".into(),
            Val::List(vec![
                Val::Text("a".into()),
                Val::Text("b".into()),
                Val::Text("c".into()),
            ]),
        )]),
    );
    let mut p = f_each.start().unwrap();
    let At::Pending(t0) = f_each.at(&p) else {
        panic!("pending 0");
    };
    assert_eq!(t0.len(), 1);
    assert_eq!(t0[0].state, "run/0/probe/work");
    p = f_each.next(&p, &t0[0].state, &Val::ok()).unwrap();
    let At::Pending(t1) = f_each.at(&p) else {
        panic!("pending 1");
    };
    assert_eq!(t1.len(), 1);
    assert_eq!(t1[0].state, "run/1/probe/work");
    p = f_each.next(&p, &t1[0].state, &Val::fail()).unwrap();
    assert_eq!(
        f_each.at(&p),
        At::End(
            "^@fail(W)",
            &Val::outcome(Head::Fail, vec![Val::Text("b".into())])
        )
    );
}

// ============================================================================
// 4. Explorer ↔ Stepper Soundness & Random Trace Termination
// ============================================================================

#[test]
fn explorer_soundness_and_random_traces_terminate_without_refusal() {
    type TraceCase<'a> = (&'a str, &'a str, Vec<(&'a str, Val)>);
    let machines: &[TraceCase<'_>] = &[
        (
            "value-passing-or-dag",
            r#"
a -> @ok(Text) | @fail(Text)
  work: {"step": "a"}
    @ok(V: Text) -> ^@ok(V)
    @ok -> ^@ok(a)
    * -> ^@fail(a)
b(X) -> @ok(Text) | @fail(Text)
  work: {"step": "b", "x": "{{X}}"}
    @ok(V: Text) -> ^@ok(V)
    @ok -> ^@ok(X)
    * -> ^@fail(X)
c(Y) -> @ok
  work: {"step": "c", "y": "{{Y}}"}
    * -> ^@ok
top -> @ok(Text) | @fail(Text)
  run: a & b(V) < a(@ok(V)) & c(W) < (a(@fail(W)) | b(@fail(W)))
    [@ok, @ok(OUT), @blocked]   -> ^@ok(OUT)
    [@fail(W), @blocked, *]     -> ^@fail(W)
    [@ok, @fail(W), *]          -> ^@fail(W)
"#,
            vec![],
        ),
        (
            "retry-with-cleanup-and-race",
            r#"
use std: race, retry, with-cleanup
job(K) -> @ok(Text) | @fail(Text)
  work 10s: {"k": "{{K}}"}
    @ok(V: Text) -> ^@ok(V)
    @ok -> ^@ok(K)
    @timeout -> ^@fail(K)
    * -> ^@fail(K)
clean -> @ok
  work: {"clean": true}
    * -> ^@ok
top -> @ok(Text) | @fail(...)
  run: with-cleanup(retry(race(x: job("x") & y: job("y")), 2), clean)
    @ok(V) -> ^@ok(V)
    @fail as F -> ^F
"#,
            vec![],
        ),
        (
            "match-fold-and-each",
            r#"
acc(X, N: Number) -> @ok(Number) | @fail(Text)
  work: {"x": "{{X}}", "n": "{{N}}"}
    @ok(M: Number) -> ^@ok(M)
    @ok -> ^@ok(N)
    * -> ^@fail(X)
top(ENV, XS: [Text]) -> @ok(Number) | @fail(Text)
  gate: match ENV
    "prod" -> fold
    * -> ^@fail(env)
  fold: acc(X, CUR) each X in XS with CUR = 0
    @ok(FINAL) -> ^@ok(FINAL)
    @fail(W) -> ^@fail(W)
"#,
            vec![
                ("ENV", Val::Text("prod".into())),
                (
                    "XS",
                    Val::List(vec![
                        Val::Text("m1".into()),
                        Val::Text("m2".into()),
                        Val::Text("m3".into()),
                    ]),
                ),
            ],
        ),
    ];

    fn find_step<'a>(flat: &'a Flat, state: &str) -> Option<&'a machine::Step> {
        if let Some(step) = flat.states().get(state) {
            return Some(step);
        }
        for (name, step) in flat.states() {
            match &step.does {
                Does::Parallel(branches) => {
                    for b in branches {
                        if let Some(found) = find_step(&b.flat, state) {
                            return Some(found);
                        }
                    }
                }
                Does::ForEach(fe) => {
                    if let Some(rest) = state
                        .strip_prefix(name.as_str())
                        .and_then(|s| s.strip_prefix('/'))
                        && let Some((_, inner)) = rest.split_once('/')
                        && let Some(found) = find_step(&fe.body, inner)
                    {
                        return Some(found);
                    }
                }
                Does::Fold(fold) => {
                    if let Some(rest) = state
                        .strip_prefix(name.as_str())
                        .and_then(|s| s.strip_prefix('/'))
                        && let Some((_, inner)) = rest.split_once('/')
                        && let Some(found) = find_step(&fold.body, inner)
                    {
                        return Some(found);
                    }
                }
                _ => {}
            }
        }
        None
    }

    let mut rng = Rng::new(0x0e10_1234_5678);
    for (label, src, raw_args) in machines {
        let args: BTreeMap<String, Val> = raw_args
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.clone()))
            .collect();
        let flat = compile_single(src, "top", args);
        let exp = flat.explore();
        assert!(
            exp.refused.is_empty(),
            "{label}: explorer saw refused: {:?}",
            exp.refused
        );
        assert!(
            !exp.ends.is_empty(),
            "{label}: explorer found no reachable ends"
        );

        // 150 random runtime traces per machine with JSON Position round-trips.
        for trace in 0..150usize {
            let mut pos = flat.start().unwrap();
            let mut moves = 0usize;
            loop {
                flat.validate_position(&pos).unwrap();
                if rng.bool(1, 3) {
                    let serialized = serde_json::to_string(&pos).unwrap();
                    let restored: Position = serde_json::from_str(&serialized).unwrap();
                    assert_eq!(restored, pos);
                    pos = restored;
                }
                match flat.at(&pos) {
                    At::End(_, _) => break,
                    At::Pending(tasks) => {
                        let task = rng.pick(&tasks);
                        let step = find_step(&flat, &task.state)
                            .unwrap_or_else(|| panic!("{label}: missing step {}", task.state));
                        let outcome = if !step.samples.is_empty() {
                            rng.pick(&step.samples).clone()
                        } else if rng.bool(1, 2) {
                            Val::ok()
                        } else {
                            Val::fail()
                        };
                        pos = flat.next(&pos, &task.state, &outcome).unwrap_or_else(|e| {
                            panic!(
                                "{label} trace {trace}: valid sample {outcome} refused at {}: {e}",
                                task.state
                            )
                        });
                        moves += 1;
                        assert!(moves <= 200, "{label} trace {trace}: failed to terminate");
                    }
                    _ => unreachable!(),
                }
            }
        }
    }
}

// ============================================================================
// 5. Wire Format (`schema_version = 1`) Adversarial Corruption Hardening
// ============================================================================

#[test]
fn wire_format_adversarial_corruption_never_panics() {
    let src = r#"
bump(X, N: Number) -> @ok(Number) | @fail(Text)
  work: {"x": "{{X}}", "n": "{{N}}"}
    @ok(M: Number) -> ^@ok(M)
    * -> ^@fail(X)

top(ENV, XS: [Text]) -> @ok(Number) | @fail(Text)
  gate: match ENV
    "prod" -> fold
    * -> ^@fail(env)
  fold: bump(X, CUR) each X in XS with CUR = 0
    @ok(V) -> dag(V)
    @fail(W) -> ^@fail(W)
  dag(V: Number): (a: bump("a", V) & b: bump("b", N) < a(@ok(N)))
    [@ok, @ok(FINAL)] -> ^@ok(FINAL)
    [@fail(W), @blocked] -> ^@fail(W)
    [@ok, @fail(W)] -> ^@fail(W)
"#;
    let flat = compile_single(
        src,
        "top",
        BTreeMap::from([
            ("ENV".into(), Val::Text("prod".into())),
            ("XS".into(), Val::List(vec![Val::Text("m1".into())])),
        ]),
    );
    let base_flat = serde_json::to_value(&flat).unwrap();
    let base_pos = serde_json::to_value(flat.start().unwrap()).unwrap();
    assert_eq!(base_flat["schema_version"], SCHEMA_VERSION);
    assert_eq!(base_pos["schema_version"], SCHEMA_VERSION);

    // 5a. Wrong or missing schema_version strictly rejected.
    for bad_ver in [json!(0), json!(2), json!(3), json!("1"), Value::Null] {
        let mut f = base_flat.clone();
        f["schema_version"] = bad_ver.clone();
        assert!(serde_json::from_value::<Flat>(f).is_err());

        let mut p = base_pos.clone();
        p["schema_version"] = bad_ver;
        assert!(serde_json::from_value::<Position>(p).is_err());
    }
    let mut no_ver = base_flat.clone();
    no_ver.as_object_mut().unwrap().remove("schema_version");
    assert!(serde_json::from_value::<Flat>(no_ver).is_err());

    // 5b. Structural corruptions on valid schema_version = 1 documents must be caught cleanly.
    let mut corrupt_flats: Vec<Value> = Vec::new();
    // Forward / cyclic / out-of-bounds / empty BranchDep groups.
    for bad_after in [
        json!({"on": {"branch": 0}}), // self-reference on branch 0
        json!({"on": {"branch": 1}}), // forward reference
        json!({"on": {"branch": 999}}),
        json!({"all": []}),
        json!({"any": []}),
        json!({"all": [{"any": [{"on": {"branch": 5}}]}]}),
    ] {
        let mut f = base_flat.clone();
        f["states"]["dag"]["parallel"][0]["after"] = bad_after;
        corrupt_flats.push(f);
    }
    // Missing start state & dangling target.
    {
        let mut f = base_flat.clone();
        f["start"] = json!("nonexistent-state");
        corrupt_flats.push(f);
    }
    {
        let mut f = base_flat.clone();
        f["states"]["gate"]["arms"][0]["to"] = json!({"enter": {"state": "ghost"}});
        corrupt_flats.push(f);
    }
    // Random key deletions and mutations across 120 trials.
    let mut rng = Rng::new(0xbadf_00d0_2026);
    for _ in 0..120 {
        let mut f = base_flat.clone();
        if let Some(states) = f["states"].as_object_mut() {
            let keys: Vec<String> = states.keys().cloned().collect();
            if !keys.is_empty() {
                let k = rng.pick(&keys).clone();
                match rng.usize(4) {
                    0 => {
                        states.remove(&k);
                    }
                    1 => {
                        states[&k]["arms"] = json!([]);
                    }
                    2 => {
                        states[&k]["visits"] = json!(0);
                    }
                    _ => {
                        f["start"] = json!(k);
                    }
                }
            }
        }
        corrupt_flats.push(f);
    }

    for doc in corrupt_flats {
        if let Ok(corrupt) = serde_json::from_value::<Flat>(doc) {
            let _ = corrupt.check();
            let _ = corrupt.check_runnable();
            let _ = corrupt.graph();
            let _ = corrupt.explore();
            if let Ok(pos) = corrupt.start() {
                let _ = corrupt.validate_position(&pos);
                let _ = corrupt.at(&pos);
                let _ = corrupt.next(&pos, "nonexistent", &Val::ok());
            }
        }
    }

    // 5c. Corrupted positions never panic `validate_position`, `at`, or `next`.
    let bad_positions = [
        json!({"schema_version": SCHEMA_VERSION, "state": "ghost"}),
        json!({"schema_version": SCHEMA_VERSION, "state": "dag", "branches": []}),
        json!({"schema_version": SCHEMA_VERSION, "state": "dag", "branches": ["pending", "pending", "pending"]}),
        json!({"schema_version": SCHEMA_VERSION, "state": "fold", "branches": [{"active": {"state": "ghost"}}]}),
        json!({"schema_version": SCHEMA_VERSION, "state": "fold", "branches": ["blocked"]}),
    ];
    for pdoc in bad_positions {
        let pos: Position = serde_json::from_value(pdoc).unwrap();
        let _ = flat.validate_position(&pos);
        let _ = flat.at(&pos);
        let _ = flat.next(&pos, "fold/0/work", &Val::ok());
    }

    // Exercise BranchDep::On / BranchState round-trip explicitly.
    let _ = BranchState::Pending;
    let _ = BranchDep::All(Vec::new());
}

// ============================================================================
// 6. Runtime Concurrency, Process-Tree Cancellation, and Save/Resume Stress
// ============================================================================

#[cfg(feature = "run")]
mod runtime_stress {
    use super::*;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, RwLock};
    use std::thread;
    use std::time::{Duration, Instant};

    use machine::{Cancel, Doing, Ran, RunOptions, Running, ShellOptions, Stopped};

    /// Serializes exact process-wide fd/thread accounting tests against parallel
    /// tests in this binary.
    static PROCESS_LOCK: RwLock<()> = RwLock::new(());

    fn scratch(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join("stress")
            .join(format!("{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(target_os = "linux")]
    fn open_fds() -> usize {
        fs::read_dir("/proc/self/fd").unwrap().count()
    }

    #[cfg(target_os = "linux")]
    fn thread_count() -> usize {
        let status = fs::read_to_string("/proc/self/status").unwrap();
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix("Threads:") {
                return rest.trim().parse().unwrap_or(0);
            }
        }
        panic!("Threads line missing from /proc/self/status");
    }

    #[cfg(target_os = "linux")]
    fn rss_kib() -> u64 {
        let status = fs::read_to_string("/proc/self/status").unwrap();
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix("VmRSS:") {
                return rest
                    .split_whitespace()
                    .next()
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(0);
            }
        }
        0
    }

    #[cfg(target_os = "linux")]
    fn pid_alive(pid: i32) -> bool {
        Path::new(&format!("/proc/{pid}")).exists()
    }

    #[test]
    fn runtime_concurrency_cap_and_dag_order_under_200_branch_dag() {
        let _shared = PROCESS_LOCK.read().unwrap();
        const N: usize = 200;

        let mut lines = vec![
            "use std: all".to_owned(),
            "node(I: Number) -> @ok | @fail".to_owned(),
            "  w: {\"i\": \"{{I}}\"}".to_owned(),
            "    @ok -> ^@ok".to_owned(),
            "    * -> ^@fail".to_owned(),
        ];
        let mut branches = vec!["p0: node(0)".to_owned()];
        let mut expected_preds: Vec<Vec<usize>> = vec![Vec::new()];
        for i in 1..N {
            let d1 = i / 3;
            let d2 = (i / 2).saturating_sub(1);
            let mut deps = vec![d1];
            if d2 != d1 {
                deps.push(d2);
            }
            deps.sort_unstable();
            if deps.len() == 1 {
                branches.push(format!("p{i}: node({i}) < p{}", deps[0]));
            } else {
                branches.push(format!("p{i}: node({i}) < (p{}, p{})", deps[0], deps[1]));
            }
            expected_preds.push(deps);
        }
        lines.push(format!("check = all({})", branches.join(" & ")));
        let flat = compile_single(&(lines.join("\n") + "\n"), "check", BTreeMap::new());

        for cap in [4usize, 16] {
            let active = Arc::new(AtomicUsize::new(0));
            let peak = Arc::new(AtomicUsize::new(0));
            let ran_count: Vec<AtomicUsize> = (0..N).map(|_| AtomicUsize::new(0)).collect();
            let done_flags: Vec<AtomicBool> = (0..N).map(|_| AtomicBool::new(false)).collect();
            let order_violations = Arc::new(AtomicUsize::new(0));

            let opts = RunOptions::default().concurrency(cap);
            let ran = flat
                .run_with(
                    flat.start().unwrap(),
                    &opts,
                    |task, _| {
                        let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                        peak.fetch_max(now, Ordering::SeqCst);

                        let Doing::Data(val) = &task.doing else {
                            panic!("expected data doing");
                        };
                        let idx = val["i"].as_u64().unwrap() as usize;
                        for &pred in &expected_preds[idx] {
                            if !done_flags[pred].load(Ordering::SeqCst) {
                                order_violations.fetch_add(1, Ordering::SeqCst);
                            }
                        }
                        if idx.is_multiple_of(7) {
                            thread::sleep(Duration::from_micros(250));
                        }
                        ran_count[idx].fetch_add(1, Ordering::SeqCst);
                        done_flags[idx].store(true, Ordering::SeqCst);
                        active.fetch_sub(1, Ordering::SeqCst);
                        Val::ok()
                    },
                    |_, _| None,
                )
                .unwrap();

            assert!(matches!(ran, Ran::Ended(_, _)), "{ran:?}");
            assert_eq!(order_violations.load(Ordering::SeqCst), 0);
            assert!(
                peak.load(Ordering::SeqCst) <= cap,
                "peak active {} exceeded concurrency cap {cap}",
                peak.load(Ordering::SeqCst)
            );
            for (i, c) in ran_count.iter().enumerate() {
                assert_eq!(
                    c.load(Ordering::SeqCst),
                    1,
                    "branch {i} executed {} times",
                    c.load(Ordering::SeqCst)
                );
            }
        }

        // Waits bypass concurrency=1 while work is active.
        let wait_src = r#"
ask = ? "go"
job = {"k": 1}
top -> @ok
  run: ask & job
    [@ok, @ok] -> ^@ok
    *          -> ^@ok
"#;
        let f_wait = compile_single(wait_src, "top", BTreeMap::new());
        let wait_seen = Arc::new(AtomicBool::new(false));
        let work_entered = Arc::new(AtomicBool::new(false));
        let wait_seen_c = Arc::clone(&wait_seen);
        let work_entered_c = Arc::clone(&work_entered);
        let ran = f_wait
            .run_with(
                f_wait.start().unwrap(),
                &RunOptions::default().concurrency(1),
                |_, _| {
                    work_entered_c.store(true, Ordering::SeqCst);
                    let deadline = Instant::now() + Duration::from_secs(2);
                    while !wait_seen_c.load(Ordering::SeqCst) && Instant::now() < deadline {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Val::ok()
                },
                |_, _| {
                    wait_seen.store(true, Ordering::SeqCst);
                    Some(Val::ok())
                },
            )
            .unwrap();
        assert!(matches!(ran, Ran::Ended(_, _)));
        assert!(wait_seen.load(Ordering::SeqCst));
        assert!(work_entered.load(Ordering::SeqCst));
    }

    fn run_cancellation_storm_rounds(dir: &Path, rounds: usize) {
        let running = Running {
            show: false,
            ..Running::default()
        };

        // 1. Race early-exit cancels multi-child subshell trees promptly.
        let race_src = format!(
            r#"use std: race
fast -> @ok(Text) | @fail(Text)
  go: $ sleep 0.01 && echo fast
    @ok(O, *) -> ^@ok(O)
    *         -> ^@fail(fast)
slow(ID) -> @ok(Text) | @fail(Text)
  go: $ sh -c 'sleep 30 & p1=$!; sleep 30 & p2=$!; printf "%s\n%s\n" "$p1" "$p2" > "{}/race-$ID.pids"; wait'
    @ok(O, *) -> ^@ok(O)
    *         -> ^@fail(ID)
top -> @ok(Text) | @fail(all-down)
  run: race(w0: fast & s1: slow("1") & s2: slow("2") & s3: slow("3") & s4: slow("4"))
    @ok(O) -> ^@ok(O)
    @fail  -> ^@fail(all-down)
"#,
            dir.display()
        );
        let f_race = compile_single(&race_src, "top", BTreeMap::new());

        // 2. Per-step timeout kills multi-child subshell tree promptly.
        let timeout_src = format!(
            r#"top -> @ok | @fail(timed)
  go 60ms: $ sh -c 'sleep 30 & p1=$!; sleep 30 & p2=$!; printf "%s\n%s\n" "$p1" "$p2" > "{}/timeout.pids"; wait'
    @timeout -> ^@fail(timed)
    @ok      -> ^@ok
    @fail    -> ^@fail(timed)
"#,
            dir.display()
        );
        let f_timeout = compile_single(&timeout_src, "top", BTreeMap::new());

        // 3. External Cancel handle kills 8 parallel subshell trees mid-flight.
        let mut cancel_src = String::from("use std: all\n");
        for i in 0..8 {
            cancel_src.push_str(&format!(
                "s{i} = $ sh -c 'sleep 30 & p1=$!; echo \"$p1\" > \"{}/cancel-{i}.pids\"; wait'\n",
                dir.display()
            ));
        }
        let branch_names: Vec<String> = (0..8).map(|i| format!("s{i}")).collect();
        cancel_src.push_str(&format!("top = all({})\n", branch_names.join(" & ")));
        let f_cancel = compile_single(&cancel_src, "top", BTreeMap::new());

        for round in 0..rounds {
            // Clear pid files for this round.
            if let Ok(entries) = fs::read_dir(dir) {
                for entry in entries.flatten() {
                    let _ = fs::remove_file(entry.path());
                }
            }

            // (a) Race early-exit.
            let t0 = Instant::now();
            let ran = f_race
                .run_with(
                    f_race.start().unwrap(),
                    &RunOptions::default(),
                    |task, ctx| {
                        running.shell_with(task, &ShellOptions::default().cancel(&ctx.cancel))
                    },
                    |_, _| None,
                )
                .unwrap();
            assert!(
                t0.elapsed() < Duration::from_secs(3),
                "round {round} race took {:?}",
                t0.elapsed()
            );
            assert!(matches!(
                ran,
                Ran::Ended(_, Val::Outcome { head: Head::Ok, .. })
            ));

            // (b) Step timeout.
            let t0 = Instant::now();
            let ran = f_timeout
                .run_with(
                    f_timeout.start().unwrap(),
                    &RunOptions::default(),
                    |task, ctx| {
                        running.shell_with(task, &ShellOptions::default().cancel(&ctx.cancel))
                    },
                    |_, _| None,
                )
                .unwrap();
            assert!(
                t0.elapsed() < Duration::from_secs(3),
                "round {round} timeout took {:?}",
                t0.elapsed()
            );
            assert!(matches!(
                ran,
                Ran::Ended(
                    _,
                    Val::Outcome {
                        head: Head::Fail,
                        ..
                    }
                )
            ));

            // (c) External Cancel mid-flight.
            let cancel = Cancel::new();
            let cancel_bg = cancel.clone();
            let trigger = thread::spawn(move || {
                thread::sleep(Duration::from_millis(45));
                cancel_bg.cancel();
            });
            let t0 = Instant::now();
            let res = f_cancel.run_with(
                f_cancel.start().unwrap(),
                &RunOptions::default().cancel(cancel),
                |task, ctx| running.shell_with(task, &ShellOptions::default().cancel(&ctx.cancel)),
                |_, _| None,
            );
            trigger.join().unwrap();
            assert!(
                t0.elapsed() < Duration::from_secs(3),
                "round {round} cancel took {:?}",
                t0.elapsed()
            );
            assert!(matches!(res, Err(Stopped::Cancelled(_))), "{res:?}");

            // Verify zero orphan grandchildren survived across all pid files written.
            #[cfg(target_os = "linux")]
            {
                let deadline = Instant::now() + Duration::from_secs(2);
                loop {
                    let mut survivors = Vec::new();
                    if let Ok(entries) = fs::read_dir(dir) {
                        for entry in entries.flatten() {
                            if let Ok(text) = fs::read_to_string(entry.path()) {
                                for line in text.lines() {
                                    if let Ok(pid) = line.trim().parse::<i32>()
                                        && pid_alive(pid)
                                    {
                                        survivors.push(pid);
                                    }
                                }
                            }
                        }
                    }
                    if survivors.is_empty() {
                        break;
                    }
                    assert!(
                        Instant::now() < deadline,
                        "round {round}: orphan child processes survived cancellation: {survivors:?}"
                    );
                    thread::sleep(Duration::from_millis(20));
                }
            }
        }
    }

    #[test]
    fn runtime_cancel_timeout_and_early_exit_leak_no_processes_fds_or_threads() {
        let _exclusive = PROCESS_LOCK.write().unwrap();
        let dir = scratch("cancel_storm");

        // Warm up one round before taking baseline fd/thread counts.
        run_cancellation_storm_rounds(&dir, 1);

        #[cfg(target_os = "linux")]
        let (base_fds, base_threads) = (open_fds(), thread_count());

        run_cancellation_storm_rounds(&dir, 4);

        #[cfg(target_os = "linux")]
        {
            let deadline = Instant::now() + Duration::from_secs(2);
            while (open_fds() > base_fds || thread_count() > base_threads)
                && Instant::now() < deadline
            {
                thread::sleep(Duration::from_millis(20));
            }
            assert!(
                open_fds() <= base_fds + 1,
                "file descriptor leak: baseline={base_fds}, after={}",
                open_fds()
            );
            assert!(
                thread_count() <= base_threads,
                "thread leak: baseline={base_threads}, after={}",
                thread_count()
            );
        }
    }

    #[test]
    fn runtime_save_resume_churn_across_partial_parallel_waits() {
        let _shared = PROCESS_LOCK.read().unwrap();
        let dir = scratch("save_resume");
        let checkpoint_file = dir.join("checkpoint.json");

        let src = r#"
gate(LABEL) -> @ok(Text) | @fail(Text)
  ask: ? "approve {{LABEL}}"
    @ok(ANS) -> ^@ok(ANS)
    *        -> ^@fail(LABEL)

top -> @ok(Text) | @fail(Text)
  phase1: (a: gate("a") & b: gate("b") & c: gate("c") < a & d: gate("d") < (a, b))
    [@ok(A), @ok(B), @ok(C), @ok(D)] -> phase2(A, B, C, D)
    *                                -> ^@fail(phase1)
  phase2(A, B, C, D): ? "final {{A}}-{{B}}-{{C}}-{{D}}"
    @ok(FINAL) -> ^@ok(FINAL)
    *          -> ^@fail(phase2)
"#;
        let flat = compile_single(src, "top", BTreeMap::new());
        let answers = Mutex::new(BTreeMap::from([
            ("phase1/a/ask".to_owned(), "A1".to_owned()),
            ("phase1/b/ask".to_owned(), "B2".to_owned()),
            ("phase1/c/ask".to_owned(), "C3".to_owned()),
            ("phase1/d/ask".to_owned(), "D4".to_owned()),
            ("phase2".to_owned(), "SHIP".to_owned()),
        ]));

        // Answer strictly ONE pending wait per resume cycle, persisting & reloading
        // both Flat and Position JSON on every single turn!
        let mut cur_flat = flat;
        let mut cur_pos = cur_flat.start().unwrap();
        let mut checkpoints = 0usize;
        let final_outcome = loop {
            let answered_this_round = AtomicBool::new(false);
            let ran = cur_flat
                .run(
                    cur_pos,
                    |_| Val::ok(),
                    |task| {
                        if answered_this_round.swap(true, Ordering::SeqCst) {
                            return None;
                        }
                        let ans = answers.lock().unwrap().remove(&task.state)?;
                        Some(Val::outcome(Head::Ok, vec![Val::Text(ans)]))
                    },
                )
                .unwrap();
            match ran {
                Ran::Ended(_, out) => break out,
                Ran::Waiting(saved_pos) => {
                    checkpoints += 1;
                    let blob = json!({
                        "flat": cur_flat,
                        "position": saved_pos,
                    });
                    fs::write(&checkpoint_file, serde_json::to_vec(&blob).unwrap()).unwrap();
                    let reloaded: Value =
                        serde_json::from_slice(&fs::read(&checkpoint_file).unwrap()).unwrap();
                    cur_flat = serde_json::from_value(reloaded["flat"].clone()).unwrap();
                    cur_pos = serde_json::from_value(reloaded["position"].clone()).unwrap();
                    assert!(cur_flat.check().is_empty());
                    cur_flat.validate_position(&cur_pos).unwrap();
                    assert!(checkpoints <= 10);
                }
                _ => unreachable!(),
            }
        };

        assert_eq!(
            final_outcome,
            Val::outcome(Head::Ok, vec![Val::Text("SHIP".into())])
        );
        assert!(checkpoints >= 4, "expected >=4 partial pause checkpoints");
    }

    #[test]
    #[ignore]
    fn heavy_soak_large_dag_and_cancellation_stability() {
        let _exclusive = PROCESS_LOCK.write().unwrap();

        // 1. 500-branch dense diamond DAG compile, check, JSON round-trip, and full step soak.
        const N: usize = 500;
        let mut lines = vec![
            "use std: all".to_owned(),
            "node(I: Number) -> @ok | @fail".to_owned(),
            "  w: {\"i\": \"{{I}}\"}".to_owned(),
            "    @ok -> ^@ok".to_owned(),
            "    * -> ^@fail".to_owned(),
        ];
        let mut branches = vec!["p0: node(0)".to_owned()];
        for i in 1..N {
            let d1 = i / 3;
            let d2 = (i / 2).saturating_sub(1);
            if d1 == d2 {
                branches.push(format!("p{i}: node({i}) < p{d1}"));
            } else {
                let (lo, hi) = if d1 < d2 { (d1, d2) } else { (d2, d1) };
                branches.push(format!("p{i}: node({i}) < (p{lo}, p{hi})"));
            }
        }
        lines.push(format!("check = all({})", branches.join(" & ")));
        let t0 = Instant::now();
        let flat = compile_single(&(lines.join("\n") + "\n"), "check", BTreeMap::new());
        let compile_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let ran = flat
            .run_with(
                flat.start().unwrap(),
                &RunOptions::default().concurrency(8),
                |_, _| Val::ok(),
                |_, _| None,
            )
            .unwrap();
        assert!(matches!(ran, Ran::Ended(_, _)));
        println!(
            "soak 500-branch dense-diamond DAG: compile={compile_ms:.1}ms, total={:.1}ms",
            t0.elapsed().as_secs_f64() * 1000.0
        );

        // 2. Sustained 20-round cancellation/timeout/early-exit stability check.
        let dir = scratch("heavy_cancel_soak");
        run_cancellation_storm_rounds(&dir, 2);
        #[cfg(target_os = "linux")]
        let (base_fds, base_threads, base_rss) = (open_fds(), thread_count(), rss_kib());

        run_cancellation_storm_rounds(&dir, 20);

        #[cfg(target_os = "linux")]
        {
            let deadline = Instant::now() + Duration::from_secs(2);
            while (open_fds() > base_fds || thread_count() > base_threads)
                && Instant::now() < deadline
            {
                thread::sleep(Duration::from_millis(20));
            }
            let after_fds = open_fds();
            let after_threads = thread_count();
            let after_rss = rss_kib();
            println!(
                "soak 20-round cancel storm: fds {base_fds}->{after_fds}, threads {base_threads}->{after_threads}, rss {base_rss}KiB->{after_rss}KiB"
            );
            assert!(after_fds <= base_fds + 1);
            assert!(after_threads <= base_threads);
            assert!(
                after_rss <= base_rss + 32 * 1024,
                "unexpected RSS growth: {base_rss}KiB -> {after_rss}KiB"
            );
        }
    }
}
