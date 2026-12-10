//! Release-mode throughput, latency, scaling, and resource benchmarks for `machine`.
//!
//! Run with:
//! `cargo test --locked --release --test bench -- --ignored --nocapture --test-threads=1`
//!
//! Optionally set `MACHINE_BENCH_JSON=/path/to/metrics.ndjson` to append one
//! machine-readable JSON object per recorded benchmark metric.

use std::collections::BTreeMap;
use std::env;
use std::fs::OpenOptions;
use std::hint::black_box;
use std::io::Write;
use std::time::Instant;

use machine::syntax::Head;
use machine::{At, Flat, Position, Program, Val, format, format_module, parse};

#[cfg(target_os = "linux")]
fn rss_kib() -> u64 {
    let Ok(status) = std::fs::read_to_string("/proc/self/status") else {
        return 0;
    };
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

#[cfg(not(target_os = "linux"))]
fn rss_kib() -> u64 {
    0
}

fn record_json(name: &str, fields: &[(&str, String)]) {
    let Ok(path) = env::var("MACHINE_BENCH_JSON") else {
        return;
    };
    if path.is_empty() {
        return;
    }
    let mut line = format!(r#"{{"bench":"{name}""#);
    for (k, v) in fields {
        line.push_str(&format!(r#","{k}":{v}"#));
    }
    line.push_str("}\n");
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .unwrap_or_else(|e| panic!("failed to open MACHINE_BENCH_JSON `{path}`: {e}"));
    file.write_all(line.as_bytes()).unwrap();
}

/// Returns `(p50_us, p95_us, p99_us)` from nanosecond samples.
fn percentiles_us(samples_ns: &mut [u64]) -> (f64, f64, f64) {
    assert!(!samples_ns.is_empty());
    samples_ns.sort_unstable();
    let pick = |num: usize, den: usize| -> f64 {
        let idx = ((samples_ns.len() - 1) * num) / den;
        samples_ns[idx] as f64 / 1000.0
    };
    (pick(50, 100), pick(95, 100), pick(99, 100))
}

fn measure_us<T>(warmup: usize, iters: usize, mut f: impl FnMut() -> T) -> (f64, f64, f64) {
    for _ in 0..warmup {
        black_box(f());
    }
    let mut samples = Vec::with_capacity(iters);
    for _ in 0..iters {
        let t0 = Instant::now();
        black_box(f());
        samples.push(t0.elapsed().as_nanos() as u64);
    }
    percentiles_us(&mut samples)
}

fn gen_independent_dag(n: usize) -> String {
    let mut lines = Vec::with_capacity(n + 2);
    lines.push("use std: all".to_owned());
    for i in 0..n {
        lines.push(format!("s{i} = $ true"));
    }
    let branches: Vec<String> = (0..n).map(|i| format!("s{i}")).collect();
    lines.push(format!("check = all({})", branches.join(" & ")));
    lines.join("\n") + "\n"
}

fn gen_chained_dag(n: usize) -> String {
    let mut lines = Vec::with_capacity(n + 2);
    lines.push("use std: all".to_owned());
    for i in 0..n {
        lines.push(format!("s{i} = $ true"));
    }
    let branches: Vec<String> = (0..n)
        .map(|i| {
            if i == 0 {
                "s0".to_owned()
            } else {
                format!("s{i} < s{}", i - 1)
            }
        })
        .collect();
    lines.push(format!("check = all({})", branches.join(" & ")));
    lines.join("\n") + "\n"
}

fn gen_dense_diamond_dag(n: usize) -> String {
    let mut lines = Vec::with_capacity(n + 2);
    lines.push("use std: all".to_owned());
    for i in 0..n {
        lines.push(format!("p{i} = $ true"));
    }
    let mut branches = vec!["p0".to_owned()];
    for i in 1..n {
        let d1 = i / 3;
        let d2 = (i / 2).saturating_sub(1);
        if d1 == d2 {
            branches.push(format!("p{i} < p{d1}"));
        } else {
            let (lo, hi) = if d1 < d2 { (d1, d2) } else { (d2, d1) };
            branches.push(format!("p{i} < (p{lo}, p{hi})"));
        }
    }
    lines.push(format!("check = all({})", branches.join(" & ")));
    lines.join("\n") + "\n"
}

fn gen_v2_gated_diamond_dag(n: usize) -> String {
    let mut lines = vec![
        "run-all<Out>(jobs: [Out]) -> @ok | @fail(failed)".to_owned(),
        "  run: jobs".to_owned(),
        "    [..., @fail(*, ...), ...]   -> ^@fail(failed)".to_owned(),
        "    [...]                       -> ^@ok".to_owned(),
        String::new(),
        "leaf -> @ok(Text, Text) | skipped | @fail(Number, Text, Text)".to_owned(),
        "  guard: $ true".to_owned(),
        "    @fail(1, *, *)              -> ^skipped".to_owned(),
        "    @ok                         -> work".to_owned(),
        "    @fail as F                  -> ^F".to_owned(),
        "  work: $ true".to_owned(),
        "    @ok as O                    -> ^O".to_owned(),
        "    @fail as F                  -> ^F".to_owned(),
        String::new(),
        "mid1(G0: @ok(...) | skipped) -> @ok(Text, Text) | skipped | @fail(Number, Text, Text)"
            .to_owned(),
        "  g0: match G0".to_owned(),
        "    skipped                     -> ^skipped".to_owned(),
        "    @ok                         -> work".to_owned(),
        "  work: $ true".to_owned(),
        "    @ok as O                    -> ^O".to_owned(),
        "    @fail as F                  -> ^F".to_owned(),
        String::new(),
        "mid2(G0: @ok(...) | skipped, G1: @ok(...) | skipped) -> @ok(Text, Text) | skipped | @fail(Number, Text, Text)"
            .to_owned(),
        "  g0: match G0".to_owned(),
        "    skipped                     -> ^skipped".to_owned(),
        "    @ok                         -> g1".to_owned(),
        "  g1: match G1".to_owned(),
        "    skipped                     -> ^skipped".to_owned(),
        "    @ok                         -> work".to_owned(),
        "  work: $ true".to_owned(),
        "    @ok as O                    -> ^O".to_owned(),
        "    @fail as F                  -> ^F".to_owned(),
        String::new(),
    ];
    let mut branches = vec!["p0: leaf".to_owned()];
    for i in 1..n {
        if i < 3 {
            branches.push(format!("p{i}: mid1(G0) < p0(@ok as G0 | skipped as G0)"));
        } else {
            let d1 = i / 3;
            let d2 = (i / 2).saturating_sub(1);
            if d1 == d2 {
                branches.push(format!("p{i}: mid1(G0) < p{d1}(@ok as G0 | skipped as G0)"));
            } else {
                let (lo, hi) = if d1 < d2 { (d1, d2) } else { (d2, d1) };
                branches.push(format!(
                    "p{i}: mid2(G0, G1) < (p{lo}(@ok as G0 | skipped as G0), p{hi}(@ok as G1 | skipped as G1))"
                ));
            }
        }
    }
    lines.push(format!("check = run-all({})", branches.join(" & ")));
    lines.join("\n") + "\n"
}

fn gen_deep_modular_call_dag(depth: usize) -> String {
    let mut lines = vec![
        "m0 -> @ok | @fail(...)".to_owned(),
        "  work: $ true".to_owned(),
        "    @ok                         -> ^@ok".to_owned(),
        "    @fail as F                  -> ^F".to_owned(),
    ];
    for i in 1..depth {
        lines.push(format!("m{i} -> @ok | @fail(...)"));
        lines.push(format!("  a: m{}", i - 1));
        lines.push("    @ok                         -> b".to_owned());
        lines.push("    @fail as F                  -> ^F".to_owned());
        lines.push(format!("  b: m{}", i - 1));
        lines.push("    @ok                         -> ^@ok".to_owned());
        lines.push("    @fail as F                  -> ^F".to_owned());
    }
    lines.join("\n") + "\n"
}

const MEDIUM_V2_WORKFLOW: &str = r#"type Pr = (number: Number, env: Text)

bump(STEP, VER: Number) -> @ok(Number) | @fail(Text)
  apply 30s: ["migrate", "{{STEP}}", "{{VER}}"]
    @ok(NEXT: Number, *)        -> ^@ok(NEXT)
    @ok                         -> ^@fail(bad-number)
    @timeout                    -> ^@fail(STEP)
    @fail                       -> ^@fail(STEP)

build(VER: Number) -> @ok(Text) | @fail(Text)
  compile: ["build", "--ver", "{{VER}}"]
    @ok(IMG, *)                 -> ^@ok(IMG)
    @fail                       -> ^@fail(build-failed)

publish(IMG) -> @ok | @fail(Text)
  push: ["publish", "{{IMG}}"]
    @ok                         -> ^@ok
    @fail                       -> ^@fail(publish-failed)

alert(WHY) -> @ok
  send: ["alert", "{{WHY}}"]
    @ok                         -> ^@ok
    @fail                       -> ^@ok

smoke(REGION) -> @ok | @fail(Text)
  probe: ["smoke", "{{REGION}}"]
    @ok                         -> ^@ok
    @fail                       -> ^@fail(REGION)

release(PR: Pr, MIGRATIONS: [Text], REGIONS: [Text]) -> @ok(Number) | @fail(Text)
  gate: match PR.env
    "prod"                      -> plan
    "staging"                   -> plan
    *                           -> ^@fail(unknown-env)
  plan: match MIGRATIONS
    []                          -> pipeline(0)
    [*, ...]                    -> migrate
  migrate: bump(M, VER) each M in MIGRATIONS with VER = 0
    @ok(FINAL)                  -> pipeline(FINAL)
    @fail(WHY)                  -> ^@fail(WHY)
  pipeline(VER: Number): (
    build: build(VER)
    & publish: publish(IMG) < build(@ok(IMG))
    & alert: alert(WHY) < (build(@fail(WHY)) | publish(@fail(WHY)))
  )
    [@ok, @ok, @blocked]        -> rollout(VER)
    [@fail(WHY), @blocked, *]   -> ^@fail(WHY)
    [@ok, @fail(WHY), *]        -> ^@fail(WHY)
  rollout(VER: Number): smoke(R) each R in REGIONS
    ![..., @fail(WHY), ...]     -> ^@fail(WHY)
    [...]                       -> ^@ok(VER)
"#;

// ============================================================================
// 1. Frontend Throughput: parse, format, format_module
// ============================================================================

#[test]
#[ignore]
fn bench_frontend_parse_format_and_print() {
    let std_src = include_str!("../src/std.machine");
    let large_wide_raw = gen_v2_gated_diamond_dag(168);
    let large_wide_fmt = format(&large_wide_raw).unwrap();

    let inputs: &[(&str, &str, usize)] = &[
        ("std_machine", std_src, 200),
        ("medium_v2_workflow", MEDIUM_V2_WORKFLOW, 200),
        ("large_168_v2_dag", &large_wide_fmt, 25),
    ];

    println!("\n=== Frontend Throughput (parse / format / format_module) ===");
    for &(name, src, iters) in inputs {
        let bytes = src.len();
        let lines = src.lines().count();
        let ast = parse(src).unwrap();

        let (p50_p, p95_p, p99_p) = measure_us(3, iters, || parse(src).unwrap());
        let (p50_f, p95_f, p99_f) = measure_us(3, iters, || format(src).unwrap());
        let (p50_m, _, p99_m) = measure_us(3, iters, || format_module(&ast).unwrap());

        let parse_mb_s = (bytes as f64 / (1024.0 * 1024.0)) / (p50_p / 1_000_000.0);
        let fmt_mb_s = (bytes as f64 / (1024.0 * 1024.0)) / (p50_f / 1_000_000.0);

        println!(
            "  {name:20} ({lines:4} lines, {bytes:6} B): \
             parse p50={p50_p:7.1}us p95={p95_p:7.1}us ({parse_mb_s:5.1} MB/s) | \
             fmt p50={p50_f:8.1}us p95={p95_f:8.1}us ({fmt_mb_s:4.1} MB/s) | \
             print p50={p50_m:8.1}us"
        );
        record_json(
            &format!("frontend_{name}"),
            &[
                ("bytes", bytes.to_string()),
                ("parse_p50_us", format!("{p50_p:.2}")),
                ("parse_p99_us", format!("{p99_p:.2}")),
                ("format_p50_us", format!("{p50_f:.2}")),
                ("format_p99_us", format!("{p99_f:.2}")),
                ("format_module_p50_us", format!("{p50_m:.2}")),
                ("format_module_p99_us", format!("{p99_m:.2}")),
            ],
        );
    }
}

// ============================================================================
// 2. Compiler & DAG Scaling (N = 20..320 + Deep Modular Call Graph)
// ============================================================================

#[test]
#[ignore]
fn bench_compiler_and_dag_scaling() {
    println!("\n=== Compiler & DAG Scaling (Program::check / Program::flatten) ===");
    let sizes = [20usize, 40, 80, 160, 320];

    type DagGen = (&'static str, fn(usize) -> String);
    let generators: &[DagGen] = &[
        ("independent", gen_independent_dag),
        ("chained", gen_chained_dag),
        ("dense_diamond", gen_dense_diamond_dag),
        ("v2_gated_diamond", gen_v2_gated_diamond_dag),
    ];

    for &(kind, make) in generators {
        let mut p50_flatten_by_n = BTreeMap::new();
        for &n in &sizes {
            let src = make(n);
            let module = parse(&src).unwrap();
            let program = Program::of(module, &BTreeMap::new()).unwrap();
            let args = BTreeMap::new();
            let iters = if n >= 320 { 10 } else { 25 };

            let (c50, c95, _) = measure_us(2, iters, || {
                let diags = program.check(Some("check"), &args);
                assert!(diags.is_empty());
                diags
            });
            let (f50, f95, _) =
                measure_us(2, iters, || program.flatten(Some("check"), &args).unwrap());
            p50_flatten_by_n.insert(n, f50);

            println!(
                "  {kind:18} N={n:3}: check p50={c50:8.1}us p95={c95:8.1}us | \
                 flatten p50={f50:8.1}us p95={f95:8.1}us"
            );
            record_json(
                &format!("dag_{kind}_n{n}"),
                &[
                    ("n", n.to_string()),
                    ("check_p50_us", format!("{c50:.2}")),
                    ("flatten_p50_us", format!("{f50:.2}")),
                ],
            );
        }

        // Guard against any future O(N^3) regression: 4x N (80 -> 320) must stay
        // far below 4^3 = 64x (actual scaling is ~4x-8x).
        let ratio = p50_flatten_by_n[&320] / p50_flatten_by_n[&80].max(1.0);
        println!("  -> {kind:18} scaling ratio (N=320 / N=80): {ratio:.2}x");
        assert!(
            ratio < 20.0,
            "{kind} scaling regressed to super-quadratic: N=320/N=80 ratio = {ratio:.2}x"
        );
    }

    // Deep exponential-call-tree modular check (`m_i` calls `m_{i-1}` twice -> 2^depth paths,
    // yet modular `Program::check` must stay strictly linear in `depth`).
    let mut check_depth = BTreeMap::new();
    for depth in [16usize, 32, 64, 128] {
        let src = gen_deep_modular_call_dag(depth);
        let program = Program::of(parse(&src).unwrap(), &BTreeMap::new()).unwrap();
        let entry = format!("m{}", depth - 1);
        let (c50, c95, _) = measure_us(2, 20, || {
            let d = program.check(Some(&entry), &BTreeMap::new());
            assert!(d.is_empty());
            d
        });
        check_depth.insert(depth, c50);
        println!("  modular_dag        D={depth:3}: check p50={c50:8.1}us p95={c95:8.1}us");
        record_json(
            &format!("modular_check_d{depth}"),
            &[
                ("depth", depth.to_string()),
                ("check_p50_us", format!("{c50:.2}")),
            ],
        );
    }
    let mod_ratio = check_depth[&128] / check_depth[&32].max(1.0);
    println!("  -> modular_dag        scaling ratio (D=128 / D=32): {mod_ratio:.2}x");
    assert!(
        mod_ratio < 16.0,
        "modular check failed linear scaling: D=128/D=32 = {mod_ratio:.2}x"
    );
}

// ============================================================================
// 3. IR Analysis & Wire Format (Flat::check / explore / graph / serde_json)
// ============================================================================

#[test]
#[ignore]
fn bench_ir_check_explore_graph_and_serde() {
    println!("\n=== IR Analysis & Serde (check / explore / graph / JSON) ===");

    let pr_val = Val::Record {
        ty: "Pr".into(),
        fields: BTreeMap::from([
            ("number".into(), Val::Number(42)),
            ("env".into(), Val::Text("prod".into())),
        ]),
    };
    let med_args = BTreeMap::from([
        ("PR".into(), pr_val),
        (
            "MIGRATIONS".into(),
            Val::List(vec![Val::Text("001".into()), Val::Text("002".into())]),
        ),
        (
            "REGIONS".into(),
            Val::List(vec![Val::Text("us".into()), Val::Text("eu".into())]),
        ),
    ]);
    let med_flat = Program::of(parse(MEDIUM_V2_WORKFLOW).unwrap(), &BTreeMap::new())
        .unwrap()
        .flatten(Some("release"), &med_args)
        .unwrap();

    let big_src = gen_dense_diamond_dag(168);
    let big_flat = Program::of(parse(&big_src).unwrap(), &BTreeMap::new())
        .unwrap()
        .flatten(Some("check"), &BTreeMap::new())
        .unwrap();

    for (label, flat, run_explore, iters) in [
        ("medium_v2_workflow", &med_flat, true, 100usize),
        ("dense_diamond_168", &big_flat, false, 30usize),
    ] {
        let json_bytes = serde_json::to_vec(flat).unwrap();
        let (chk50, _, _) = measure_us(2, iters, || flat.check());
        let (gr50, _, _) = measure_us(2, iters, || flat.graph());
        let (ser50, _, _) = measure_us(2, iters, || serde_json::to_vec(flat).unwrap());
        let (de50, _, _) = measure_us(2, iters, || {
            serde_json::from_slice::<Flat>(&json_bytes).unwrap()
        });
        let exp50 = if run_explore {
            measure_us(2, iters, || flat.explore()).0
        } else {
            0.0
        };
        let rss = rss_kib();
        let de_mb_s = (json_bytes.len() as f64 / (1024.0 * 1024.0)) / (de50 / 1_000_000.0);

        println!(
            "  {label:20} ({:6} B JSON, rss={rss} KiB): \
             check={chk50:6.1}us | graph={gr50:7.1}us | explore={exp50:7.1}us | \
             ser={ser50:6.1}us | de={de50:7.1}us ({de_mb_s:5.1} MB/s)",
            json_bytes.len()
        );
        record_json(
            &format!("ir_{label}"),
            &[
                ("json_bytes", json_bytes.len().to_string()),
                ("check_p50_us", format!("{chk50:.2}")),
                ("graph_p50_us", format!("{gr50:.2}")),
                ("explore_p50_us", format!("{exp50:.2}")),
                ("serde_ser_p50_us", format!("{ser50:.2}")),
                ("serde_de_p50_us", format!("{de50:.2}")),
                ("rss_kib", rss.to_string()),
            ],
        );
    }
}

// ============================================================================
// 4. Pure Step Engine Latency (match chain, 100-item fold/each, 168-branch DAG)
// ============================================================================

#[test]
#[ignore]
fn bench_pure_step_engine_latency() {
    println!("\n=== Pure Stepping Engine (Flat::start / Flat::next) ===");

    // 4a. 20-stage synchronous `match` dispatch chain (executed in one `start()`).
    let mut match_src = String::from("top(N: Number) -> @ok(Number)\n");
    for i in 0..20usize {
        let next = if i + 1 == 20 {
            "^@ok(N)".to_owned()
        } else {
            format!("s{}", i + 1)
        };
        match_src.push_str(&format!(
            "  s{i}: match N\n    {i} -> ^@ok({i})\n    * -> {next}\n"
        ));
    }
    let f_match = Program::of(parse(&match_src).unwrap(), &BTreeMap::new())
        .unwrap()
        .flatten(
            Some("top"),
            &BTreeMap::from([("N".into(), Val::Number(99))]),
        )
        .unwrap();
    let (m50, m95, m99) = measure_us(10, 1_000, || {
        let pos = f_match.start().unwrap();
        assert!(matches!(f_match.at(&pos), At::End(_, _)));
        pos
    });
    println!(
        "  sync_match_chain_20 : p50={m50:6.2}us p95={m95:6.2}us p99={m99:6.2}us ({:.2}us/match)",
        m50 / 20.0
    );
    record_json(
        "step_sync_match_chain_20",
        &[
            ("p50_us", format!("{m50:.2}")),
            ("p99_us", format!("{m99:.2}")),
        ],
    );

    // 4b. 100-item stateful `each ... with` fold.
    let fold_src = r#"
step(X: Number, ACC: Number) -> @ok(Number) | @fail
  w: {"x": "{{X}}", "acc": "{{ACC}}"}
    @ok(NEXT: Number) -> ^@ok(NEXT)
    *                 -> ^@fail
top(XS: [Number]) -> @ok(Number) | @fail
  run: step(X, S) each X in XS with S = 0
    @ok(V) -> ^@ok(V)
    @fail  -> ^@fail
"#;
    let items: Vec<Val> = (0..100).map(Val::Number).collect();
    let f_fold = Program::of(parse(fold_src).unwrap(), &BTreeMap::new())
        .unwrap()
        .flatten(
            Some("top"),
            &BTreeMap::from([("XS".into(), Val::List(items))]),
        )
        .unwrap();
    let mut step_ns = Vec::with_capacity(500);
    for _ in 0..5 {
        let mut pos = f_fold.start().unwrap();
        for i in 0..100i64 {
            let At::Pending(tasks) = f_fold.at(&pos) else {
                panic!("pending");
            };
            let out = Val::outcome(Head::Ok, vec![Val::Number(i + 1)]);
            let t0 = Instant::now();
            pos = f_fold.next(&pos, &tasks[0].state, &out).unwrap();
            step_ns.push(t0.elapsed().as_nanos() as u64);
        }
        assert!(matches!(f_fold.at(&pos), At::End(_, _)));
    }
    let (fp50, fp95, fp99) = percentiles_us(&mut step_ns);
    println!("  fold_100_next       : p50={fp50:6.2}us p95={fp95:6.2}us p99={fp99:6.2}us / step");
    record_json(
        "step_fold_100",
        &[
            ("p50_us", format!("{fp50:.2}")),
            ("p99_us", format!("{fp99:.2}")),
        ],
    );

    // 4c. 168-branch dense-diamond DAG stepping (full @ok traversal + root failure @blocked cascade).
    let dag_src = gen_dense_diamond_dag(168);
    let f_dag = Program::of(parse(&dag_src).unwrap(), &BTreeMap::new())
        .unwrap()
        .flatten(Some("check"), &BTreeMap::new())
        .unwrap();
    let ok_cmd = Val::outcome(
        Head::Ok,
        vec![Val::Text(String::new()), Val::Text(String::new())],
    );
    let fail_cmd = Val::outcome(
        Head::Fail,
        vec![
            Val::Number(1),
            Val::Text(String::new()),
            Val::Text(String::new()),
        ],
    );
    let mut dag_step_ns = Vec::with_capacity(168 * 3);
    for _ in 0..3 {
        let mut pos = f_dag.start().unwrap();
        while let At::Pending(tasks) = f_dag.at(&pos) {
            let t0 = Instant::now();
            pos = f_dag.next(&pos, &tasks[0].state, &ok_cmd).unwrap();
            dag_step_ns.push(t0.elapsed().as_nanos() as u64);
        }
        assert!(matches!(f_dag.at(&pos), At::End(_, _)));
    }
    let (dp50, dp95, dp99) = percentiles_us(&mut dag_step_ns);
    let (casc50, _, _) = measure_us(3, 50, || {
        let pos = f_dag.start().unwrap();
        let At::Pending(tasks) = f_dag.at(&pos) else {
            panic!("pending");
        };
        let end = f_dag.next(&pos, &tasks[0].state, &fail_cmd).unwrap();
        assert!(matches!(f_dag.at(&end), At::End(_, _)));
        end
    });
    // Also benchmark Position JSON round-trip mid-DAG.
    let mid_pos: Position = {
        let mut p = f_dag.start().unwrap();
        for _ in 0..40 {
            if let At::Pending(tasks) = f_dag.at(&p) {
                p = f_dag.next(&p, &tasks[0].state, &ok_cmd).unwrap();
            }
        }
        p
    };
    let pos_bytes = serde_json::to_vec(&mid_pos).unwrap();
    let (pos_de50, _, _) = measure_us(5, 100, || {
        serde_json::from_slice::<Position>(&pos_bytes).unwrap()
    });
    println!(
        "  dag_168_next        : p50={dp50:6.2}us p95={dp95:6.2}us p99={dp99:6.2}us / step | \
         168-branch @blocked cascade={casc50:6.1}us | mid-Position JSON ({} B) de={pos_de50:5.1}us",
        pos_bytes.len()
    );
    record_json(
        "step_dag_168",
        &[
            ("next_p50_us", format!("{dp50:.2}")),
            ("next_p99_us", format!("{dp99:.2}")),
            ("blocked_cascade_p50_us", format!("{casc50:.2}")),
            ("position_json_bytes", pos_bytes.len().to_string()),
            ("position_de_p50_us", format!("{pos_de50:.2}")),
        ],
    );
}

// ============================================================================
// 5. Runtime Scheduler & Shell Execution Overhead (`run` feature)
// ============================================================================

#[cfg(feature = "run")]
#[test]
#[ignore]
fn bench_runtime_scheduler_and_shell_overhead() {
    use machine::{Ran, RunOptions, Running, ShellOptions};

    println!("\n=== Runtime Scheduler & Shell Overhead (`Flat::run_with`) ===");

    // 5a. In-memory callback scheduling throughput across 168-branch dense-diamond DAG.
    let dag_src = gen_dense_diamond_dag(168);
    let f_dag = Program::of(parse(&dag_src).unwrap(), &BTreeMap::new())
        .unwrap()
        .flatten(Some("check"), &BTreeMap::new())
        .unwrap();
    let ok_cmd = Val::outcome(
        Head::Ok,
        vec![Val::Text(String::new()), Val::Text(String::new())],
    );

    for cap in [Some(1usize), Some(4), Some(16), None] {
        let mut opts = RunOptions::default();
        if let Some(c) = cap {
            opts = opts.concurrency(c);
        }
        let (p50, p95, _) = measure_us(2, 15, || {
            let ran = f_dag
                .run_with(
                    f_dag.start().unwrap(),
                    &opts,
                    |_, _| ok_cmd.clone(),
                    |_, _| None,
                )
                .unwrap();
            assert!(matches!(ran, Ran::Ended(_, _)));
            ran
        });
        let tasks_per_sec = 168.0 / (p50 / 1_000_000.0);
        let label = match cap {
            Some(c) => format!("concurrency={c:<2}"),
            None => "unbounded     ".to_owned(),
        };
        println!(
            "  in_mem_dag_168  {label}: p50={p50:8.1}us p95={p95:8.1}us ({tasks_per_sec:8.0} tasks/s)"
        );
        record_json(
            &format!("runtime_in_mem_dag_168_{}", cap.unwrap_or(0)),
            &[
                ("concurrency", cap.unwrap_or(0).to_string()),
                ("p50_us", format!("{p50:.2}")),
                ("tasks_per_sec", format!("{tasks_per_sec:.1}")),
            ],
        );
    }

    // 5b. Real shell process dispatch across 32 parallel `true` tasks.
    let shell_src = gen_independent_dag(32);
    let f_shell = Program::of(parse(&shell_src).unwrap(), &BTreeMap::new())
        .unwrap()
        .flatten(Some("check"), &BTreeMap::new())
        .unwrap();
    let running = Running {
        show: false,
        ..Running::default()
    };
    for cap in [1usize, 4, 16] {
        let opts = RunOptions::default().concurrency(cap);
        let (p50, p95, _) = measure_us(1, 5, || {
            let ran = f_shell
                .run_with(
                    f_shell.start().unwrap(),
                    &opts,
                    |task, ctx| {
                        running.shell_with(task, &ShellOptions::default().cancel(&ctx.cancel))
                    },
                    |_, _| None,
                )
                .unwrap();
            assert!(matches!(ran, Ran::Ended(_, _)));
            ran
        });
        let tasks_per_sec = 32.0 / (p50 / 1_000_000.0);
        println!(
            "  shell_32_tasks  concurrency={cap:<2}: p50={:6.2}ms p95={:6.2}ms ({tasks_per_sec:6.0} proc/s)",
            p50 / 1000.0,
            p95 / 1000.0
        );
        record_json(
            &format!("runtime_shell_32_c{cap}"),
            &[
                ("concurrency", cap.to_string()),
                ("p50_us", format!("{p50:.2}")),
                ("procs_per_sec", format!("{tasks_per_sec:.1}")),
            ],
        );
    }
}
