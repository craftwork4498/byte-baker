use std::io::Write;
use std::process::{Command, Output, Stdio};

fn bytebaker(args: &[&str], stdin: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_bytebaker"))
        .args(args)
        .env_remove("BYTEBAKER_APP_URL")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Feed stdin from another thread while this one reads the output, so a
    // big input and a big output can't block each other. bytebaker may exit before
    // reading it all (-m, stop), so a closed pipe is fine.
    let mut pipe = child.stdin.take().unwrap();
    let data = stdin.to_vec();
    let feeder = std::thread::spawn(move || match pipe.write_all(&data) {
        Err(e) if e.kind() != std::io::ErrorKind::BrokenPipe => panic!("writing stdin: {e}"),
        _ => {}
    });
    let out = child.wait_with_output().unwrap();
    feeder.join().unwrap();
    out
}

fn stdout(o: &Output) -> String {
    String::from_utf8(o.stdout.clone()).unwrap()
}

#[test]
fn inline_stdin() {
    let o = bytebaker(&["run", "-e", "from_base64 | upper"], b"aGVsbG8=\n");
    assert!(o.status.success());
    assert_eq!(o.stdout, b"HELLO\n");
}

/// A leading `where contains(..)` skips non-matching lines without running
/// them; line numbers and indexes must still count every line, across the
/// reader's buffer boundaries, with or without threads.
#[test]
fn where_contains_skips_but_counts_lines() {
    let mut input = Vec::new();
    let mut want = String::new();
    for i in 1..=50_000 {
        let hit = i % 997 == 0 || i == 50_000;
        input.extend_from_slice(format!("line {i}{}\r\n", if hit { " HIT" } else { "" }).as_bytes());
        if hit {
            want.push_str(&format!("{i} {i}: line {i} HIT\n"));
        }
    }
    input.extend_from_slice(b"tail HIT"); // no final newline
    want.push_str("50001 50001: tail HIT\n");
    for t in ["1", "4"] {
        let o = bytebaker(
            &["run", "-t", t, "-l", "-e", r#"where contains("HIT") | format("{$line} {$index}: {}")"#],
            &input,
        );
        assert_eq!(stdout(&o), want, "-t {t}");
    }
}

/// A leading `where matches(..)` searches the buffer too, but must still
/// run (and report) lines that aren't UTF-8, and anchored patterns must
/// still see each line on its own.
#[test]
fn where_matches_skips_but_reports_bad_lines() {
    let mut input = Vec::new();
    for i in 1..=30_000 {
        input.extend_from_slice(format!("n{i} ").as_bytes());
        input.extend_from_slice(if i % 5000 == 0 { b"\xff\n" } else { b"x\n" });
    }
    for pattern in [r"^n2999[0-9] ", r"\bn2999[0-9] "] {
        let recipe = format!(r#"where matches(r"{pattern}") | format("{{$line}}")"#);
        let o = bytebaker(&["run", "-t", "1", "-l", "-k", "-e", &recipe], &input);
        assert_eq!(stdout(&o), "29990\n29991\n29992\n29993\n29994\n29995\n29996\n29997\n29998\n29999\n");
        let errors = String::from_utf8_lossy(&o.stderr);
        assert_eq!(errors.lines().count(), 6, "{pattern}: {errors}");
        assert!(errors.contains(":5000: matches"), "{pattern}: {errors}");
    }
}

#[test]
fn bytes_output_is_raw() {
    let o = bytebaker(&["run", "-e", "from_hex"], b"00ff");
    assert_eq!(o.stdout, [0x00, 0xff]);
}

#[test]
fn lines_mode() {
    let o = bytebaker(&["run", "--lines", "-e", "to_hex"], b"a\nbc\n");
    assert_eq!(stdout(&o), "61\n6263\n");
}

#[test]
fn example_recipe_file() {
    let recipe = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/decode.bbk");
    let o = bytebaker(&["run", recipe, "--lines"], b"eyJhIjoxfQ==\n/w==\n");
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(stdout(&o), "{\n  \"a\": 1\n}\nff\n");
}

#[test]
fn all_examples_parse_and_pass_their_tests() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples");
    let mut tested = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let o = bytebaker(&["check", path.to_str().unwrap()], b"");
        assert!(o.status.success(), "{}: {}", path.display(), String::from_utf8_lossy(&o.stderr));
        if std::fs::read_to_string(&path).unwrap().contains("# expect:") {
            let o = bytebaker(&["check", "--test", path.to_str().unwrap()], b"");
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
            tested += 1;
        }
    }
    assert!(tested >= 5, "only {tested} examples have tests");
}

#[test]
fn errors_and_keep_going() {
    let o = bytebaker(&["run", "--lines", "-e", "from_hex"], b"zz\n41\n");
    assert_eq!(o.status.code(), Some(1));
    let o = bytebaker(&["run", "--lines", "-k", "-e", "from_hex"], b"zz\n41\n");
    assert_eq!(o.status.code(), Some(2));
    assert_eq!(o.stdout, b"A\n");
    assert!(String::from_utf8_lossy(&o.stderr).contains("<stdin>:1"));
}

#[test]
fn jsonl() {
    let o = bytebaker(&["run", "--lines", "--jsonl", "-e", "length"], b"abc\n");
    assert_eq!(stdout(&o), "{\"input\":\"abc\",\"line\":1,\"output\":3,\"source\":\"<stdin>\"}\n");
}

#[test]
fn parse_error_has_position() {
    let o = bytebaker(&["run", "-e", "trim\nto_hexx"], b"");
    assert!(!o.status.success());
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("-e:2:1: unknown operation `to_hexx` (did you mean `to_hex`?)"), "{err}");
}

#[test]
fn no_net() {
    let o = bytebaker(&["run", "--no-net", "-e", "dns_lookup"], b"example.com");
    assert!(String::from_utf8_lossy(&o.stderr).contains("network operations are disabled"));
}

fn tmpdir() -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("bb-cli-test-{}-{:?}", std::process::id(), std::thread::current().id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn grep_like_with_vars() {
    let d = tmpdir();
    let a = d.join("a.log");
    let b = d.join("b.log");
    std::fs::write(&a, "ok\nERROR x\n").unwrap();
    std::fs::write(&b, "ERROR y\n").unwrap();
    let o = bytebaker(
        &[
            "run",
            "-le",
            r#"where contains("ERROR") | format("{$name}:{$line}:{}")"#,
            a.to_str().unwrap(),
            b.to_str().unwrap(),
        ],
        b"",
    );
    assert_eq!(stdout(&o), "a.log:2:ERROR x\nb.log:1:ERROR y\n");
}

#[test]
fn lists_print_one_per_line() {
    let o = bytebaker(&["run", "-le", r"regex_extract(r'\d+')".replace('\'', "\"").as_str()], b"a1b22\nnone\n");
    assert_eq!(stdout(&o), "1\n22\n\n");
    let o = bytebaker(&["run", "--json", "-le", "fields"], b"a b\n");
    assert_eq!(stdout(&o), "[\"a\",\"b\"]\n");
}

#[test]
fn slurp_aggregates() {
    let o = bytebaker(&["run", "-sle", r#"map { fields | get("1") } | sum"#], b"a 1\nb 2.5\n");
    assert_eq!(stdout(&o), "3.5\n");
}

#[test]
fn null_separated_and_files_from() {
    let d = tmpdir();
    let f = d.join("x.txt");
    std::fs::write(&f, "hello").unwrap();
    let list = format!("{}\0", f.display());
    let o = bytebaker(&["run", "-0", "-f", "-", "-e", "upper"], list.as_bytes());
    assert_eq!(o.stdout, b"HELLO\0");
}

#[test]
fn in_place_edit() {
    let d = tmpdir();
    let f = d.join("edit.txt");
    std::fs::write(&f, "foo\nkeep\nfoo bar\n").unwrap();
    let o = bytebaker(
        &[
            "run",
            "-i",
            "--backup",
            ".orig",
            "-le",
            r#"where not equals("keep") | replace("foo", with="X")"#,
            f.to_str().unwrap(),
        ],
        b"",
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "X\nX bar\n");
    assert_eq!(std::fs::read_to_string(d.join("edit.txt.orig")).unwrap(), "foo\nkeep\nfoo bar\n");
    // a failing record leaves the file untouched
    let o = bytebaker(&["run", "-i", "-k", "-le", "from_hex", f.to_str().unwrap()], b"");
    assert_eq!(o.status.code(), Some(2));
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "X\nX bar\n");
}

#[test]
fn exec_requires_flag() {
    let o = bytebaker(&["run", "-le", r#"exec("echo [{}]")"#], b"a\n");
    assert!(!o.status.success());
    let o = bytebaker(&["run", "--allow-exec", "-le", r#"exec("echo [{}]")"#], b"a\nb\n");
    assert_eq!(stdout(&o), "[a]\n[b]\n");
}

#[test]
fn map_with_exec_is_bounded_by_jobs() {
    // Each item marks itself running, waits, then reports how many items are running.
    let dir = std::env::temp_dir().join(format!("bb-map-jobs-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let d = dir.display();
    let cmd = format!(r#"touch {d}/$1; sleep 0.2; ls {d} | wc -l; rm {d}/$1"#);
    let recipe = format!(r#"lines | map {{ exec("{cmd}", shell=true) }} | join(",")"#);
    let o = bytebaker(&["run", "--allow-exec", "-j", "2", "-e", &recipe], b"a\nb\nc\nd\ne\nf");
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let counts: Vec<usize> = stdout(&o).trim().split(',').map(|n| n.trim().parse().unwrap()).collect();
    assert_eq!(counts.len(), 6);
    assert!(counts.iter().all(|&n| n <= 2), "{counts:?}");
    assert!(counts.contains(&2), "items should overlap: {counts:?}");
}

#[test]
fn collect_runs_the_rest_once_on_all_results() {
    let input: String = (1..=5000).map(|i| format!("k{} {i}\n", i % 3)).collect();
    let recipe = r#"fields | where not (get("0") | equals("k0")) | collect
        | aggregate(by="0", value="1") | map { format("{key}={value}") }"#;
    let want = "k1=4167500\nk2=4169167\n";
    for t in ["1", "4"] {
        let o = bytebaker(&["run", "-l", "-t", t, "-e", recipe], input.as_bytes());
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        assert_eq!(stdout(&o), want, "-t {t}");
    }
    // Same answer as --slurp with the per-record part in a map.
    let slurp = r#"map { fields | where not (get("0") | equals("k0")) }
        | aggregate(by="0", value="1") | map { format("{key}={value}") }"#;
    assert_eq!(stdout(&bytebaker(&["run", "-sl", "-e", slurp], input.as_bytes())), want);
}

#[test]
fn collect_over_files_and_single_values() {
    let dir = std::env::temp_dir().join(format!("bb-collect-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (a, b) = (dir.join("a.txt"), dir.join("b.txt"));
    std::fs::write(&a, "x").unwrap();
    std::fs::write(&b, "yz").unwrap();
    let (a, b) = (a.to_str().unwrap(), b.to_str().unwrap());
    // Each file is a record; after collect, $files lists the inputs.
    let o = bytebaker(&["run", "-e", r#"length | collect | sum | format("{} bytes in {$files}")"#, a, b], b"");
    assert_eq!(stdout(&o), format!("3 bytes in [\"{a}\",\"{b}\"]\n"));
    // A single value becomes a one-item list.
    let o = bytebaker(&["run", "-e", "upper | collect | count"], b"hi");
    assert_eq!(stdout(&o), "1\n");
    // Dropped records are left out.
    let o = bytebaker(&["run", "-le", "where contains(\"a\") | collect | count"], b"a\nb\nca\n");
    assert_eq!(stdout(&o), "2\n");
    // Options that don't fit are refused.
    let o = bytebaker(&["run", "-sle", "collect"], b"a\n");
    assert!(!o.status.success());
    let o = bytebaker(&["run", "-i", "-e", "collect", a], b"");
    assert!(!o.status.success());
    assert_eq!(std::fs::read_to_string(a).unwrap(), "x");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn collect_with_failing_records() {
    // Without -k the run stops at the first failure and prints nothing.
    let o = bytebaker(&["run", "-le", "from_hex | collect | count"], b"61\nzz\n62\n");
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(stdout(&o), "");
    // With -k the rest still runs on the records that succeeded.
    let o = bytebaker(&["run", "-k", "-le", "from_hex | collect | count"], b"61\nzz\n62\n");
    assert_eq!(o.status.code(), Some(2));
    assert_eq!(stdout(&o), "2\n");
}

#[test]
fn stop_ends_the_run_after_the_record() {
    let input: String = (1..=100_000).map(|i| format!("{i}\n")).collect();
    let want: String = (1..=50_000).map(|i| format!("{i}\n")).collect();
    for t in ["1", "4"] {
        // Kept: like sed 50q.
        let o = bytebaker(&["run", "-t", t, "-le", r#"if ($line | compare(">=", 50000)) { stop }"#], input.as_bytes());
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        assert_eq!(stdout(&o), want, "-t {t}");
        // Dropped too: like sed 50001Q.
        let o = bytebaker(
            &["run", "-t", t, "-le", r#"if ($line | compare(">", 50000)) { stop | skip }"#],
            input.as_bytes(),
        );
        assert_eq!(stdout(&o), want, "-t {t}");
    }
    // Inside map, and before collect: the rest still runs on what was gathered.
    let o = bytebaker(
        &["run", "-le", r#"lines | map { if equals("3") { stop } } | first | collect | count"#],
        input.as_bytes(),
    );
    assert_eq!(stdout(&o), "3\n");
}

#[test]
fn max_count_stops_after_n_outputs() {
    let input: String = (1..=100_000).map(|i| format!("{i}\n")).collect();
    for t in ["1", "4"] {
        let o = bytebaker(&["run", "-t", t, "-m", "3", "-le", r#"where ends_with("7")"#], input.as_bytes());
        assert_eq!(stdout(&o), "7\n17\n27\n", "-t {t}");
        // Records, not lines: a record printing a list counts once.
        let o = bytebaker(&["run", "-t", t, "-m", "2", "-le", r#"const("a\nb")"#], input.as_bytes());
        assert_eq!(stdout(&o), "a\nb\na\nb\n", "-t {t}");
    }
    let o = bytebaker(&["run", "-m", "1000", "-le", "collect | count"], input.as_bytes());
    assert_eq!(stdout(&o), "1000\n");
    assert!(!bytebaker(&["run", "-m", "0", "-le", "upper"], b"a\n").status.success());
}

#[test]
fn early_exit_does_not_wait_for_the_rest_of_the_input() {
    // stdin stays open, like `tail -f`: bytebaker must exit on its own.
    for args in [&["-m", "2"][..], &["-e", r#"if ($line | compare(">=", 2)) { stop }"#][..]] {
        for t in ["1", "4"] {
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_bytebaker"));
            cmd.args(["run", "-l", "-t", t]).args(args);
            if !args.contains(&"-e") {
                cmd.args(["-e", "upper"]);
            }
            let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
            let mut stdin = child.stdin.take().unwrap();
            stdin.write_all(b"a\nb\nc\n").unwrap();
            stdin.flush().unwrap();
            let start = std::time::Instant::now();
            while child.try_wait().unwrap().is_none() {
                assert!(start.elapsed() < std::time::Duration::from_secs(10), "bytebaker {args:?} -t {t} kept reading");
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            let o = child.wait_with_output().unwrap();
            assert!(o.status.success());
            assert_eq!(o.stdout.len(), 4, "{:?}", String::from_utf8_lossy(&o.stdout));
            drop(stdin);
        }
    }
}

#[test]
fn stop_with_in_place_leaves_unread_files_alone() {
    let dir = std::env::temp_dir().join(format!("bb-stop-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let files: Vec<_> = ["a", "b", "c"].iter().map(|n| dir.join(format!("{n}.txt"))).collect();
    for f in &files {
        std::fs::write(f, "x\ny\n").unwrap();
    }
    let mut args = vec!["run", "-i", "-t", "1", "-le", r#"upper | if ($name | equals("b.txt")) { stop }"#];
    args.extend(files.iter().map(|f| f.to_str().unwrap()));
    assert!(bytebaker(&args, b"").status.success());
    let read = |i: usize| std::fs::read_to_string(&files[i]).unwrap();
    // a fully, b up to the stop (like sed -i 1q), c never read.
    assert_eq!((read(0).as_str(), read(1).as_str(), read(2).as_str()), ("X\nY\n", "X\n", "x\ny\n"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn closed_pipe_is_not_an_error() {
    let input: Vec<u8> = (0..200_000).map(|i| format!("{i}\n")).collect::<String>().into_bytes();
    let mut child = Command::new(env!("CARGO_BIN_EXE_bytebaker"))
        .args(["run", "-le", "upper"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(&input);
    });
    drop(child.stdout.take()); // close the read end immediately
    let o = child.wait_with_output().unwrap();
    let _ = writer.join();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}

#[test]
fn markdown_reference_matches_book_summary() {
    let d = tmpdir().join("ops-md");
    let o = bytebaker(&["ops", "--markdown", d.to_str().unwrap()], b"");
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let summary =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/book/src/SUMMARY.md")).unwrap();
    let mut pages: Vec<_> =
        std::fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    pages.sort();
    for page in &pages {
        assert!(summary.contains(&format!("(ops/{page})")), "docs/book/src/SUMMARY.md is missing ops/{page}");
    }
    let index = std::fs::read_to_string(d.join("index.md")).unwrap();
    assert!(index.contains("[`from_base64`](encoding.md#from_base64)"));
    assert!(!std::fs::read_to_string(d.join("math.md")).unwrap().contains("<op>"));
}

#[test]
fn build_rejects_bad_recipe_before_cargo() {
    let dir = tmpdir();
    let recipe = dir.join("bad.bbk");
    std::fs::write(&recipe, "upper\n| no_such_op\n").unwrap();
    let o = bytebaker(&["build", recipe.to_str().unwrap()], b"");
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("bad.bbk:2:3: unknown operation"));
}

/// Compiles a real program with cargo: slow, so run with `--ignored`.
#[test]
#[ignore]
fn build_standalone_program() {
    let dir = tmpdir();
    let recipe = dir.join("shout.bbk");
    std::fs::write(&recipe, "#!/usr/bin/env -S bytebaker run --lines\n# Shout each line.\nupper | format(\"{}!\")\n")
        .unwrap();
    let exe = dir.join("shout");
    let o = bytebaker(&["build", "--debug", "-q", recipe.to_str().unwrap(), "-o", exe.to_str().unwrap()], b"");
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));

    let mut child = Command::new(&exe).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(b"a\nb\n").unwrap();
    assert_eq!(child.wait_with_output().unwrap().stdout, b"A!\nB!\n");
    let help = Command::new(&exe).arg("--help").output().unwrap();
    assert!(stdout(&help).contains("Shout each line."));
    let src = Command::new(&exe).arg("--print-recipe").output().unwrap();
    assert_eq!(stdout(&src), std::fs::read_to_string(&recipe).unwrap());
}

/// The mdbook's highlight.js language hard-codes the DSL keywords.
#[test]
fn book_highlighter_knows_all_keywords() {
    let js = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/book/highlight-bbk.js")).unwrap();
    let line = js.lines().find(|l| l.contains("var KEYWORDS")).unwrap();
    let words: Vec<&str> = line.split('\'').nth(1).unwrap().split(' ').collect();
    let mut expected: Vec<&str> = bb_core::dsl::KEYWORDS.to_vec();
    expected.push("not");
    assert_eq!(words, expected);
}

#[test]
fn jq_filters_jsonl_records() {
    let input = b"{\"lvl\":\"error\",\"msg\":\"disk\"}\n{\"lvl\":\"info\",\"msg\":\"ok\"}\n{\"lvl\":\"error\",\"msg\":\"oom\"}\n";
    let o =
        bytebaker(&["run", "-l", "-e", r##"where jq(r#".lvl == "error""#) | jq(r#""\($line): \(.msg)""#)"##], input);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(stdout(&o), "1: disk\n3: oom\n");
    // Several results print one per line; a map's lists combine with `add`.
    let o = bytebaker(&["run", "-e", r#"jq("add")"#], br#"{"a":[1,2],"b":[3]}"#);
    assert_eq!(stdout(&o), "1\n2\n3\n");
}

/// Internal dependencies are pinned with `=VERSION`; bumping the workspace
/// version must bump them too, or publishing fails.
#[test]
fn internal_dependency_versions_match_workspace() {
    let toml = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.toml")).unwrap();
    let pinned: Vec<&str> = toml.lines().filter(|l| l.contains("package = \"byte-baker")).collect();
    assert!(!pinned.is_empty());
    for line in pinned {
        assert!(line.contains(&format!("version = \"={}\"", env!("CARGO_PKG_VERSION"))), "out of date: {line}");
    }
}

#[test]
fn threads_match_single_threaded_output() {
    // Enough lines for many batches, with failing records spread through.
    let mut input = String::new();
    for i in 0..30_000 {
        input.push_str(&if i % 7919 == 0 { "not hex\n".to_string() } else { format!("{i:04x}\n") });
    }
    let dir = tmpdir();
    let (a, b) = (dir.join("a.txt"), dir.join("b.txt"));
    std::fs::write(&a, &input).unwrap();
    std::fs::write(&b, "61\n62\n").unwrap();
    let (a, b) = (a.to_str().unwrap(), b.to_str().unwrap());
    let recipe = r#"from_hex | to_text | format("{$file}:{$line}:{$index}: {}")"#;
    for args in [
        vec!["--lines", "-k", "-e", recipe, a, b],
        vec!["--lines", "-k", "--jsonl", "-e", recipe, a, b],
        vec!["--lines", "-e", recipe, b, a, b],
        vec!["-e", "sha256", a, b, a],
    ] {
        let run = |threads: &str| {
            let mut full = vec!["run", "-t", threads];
            full.extend(&args);
            bytebaker(&full, b"")
        };
        let one = run("1");
        assert!(!one.stdout.is_empty(), "{args:?}");
        for threads in ["2", "8"] {
            let many = run(threads);
            assert_eq!(many.status.code(), one.status.code(), "{args:?} with {threads} threads");
            assert!(many.stdout == one.stdout, "{args:?}: output differs with {threads} threads");
            assert_eq!(String::from_utf8_lossy(&many.stderr), String::from_utf8_lossy(&one.stderr), "{args:?}");
        }
    }
}

#[test]
fn threads_stream_records_as_they_arrive() {
    // Batching must not hold back a record while the input is idle.
    use std::io::BufRead;
    let mut child = Command::new(env!("CARGO_BIN_EXE_bytebaker"))
        .args(["run", "-t", "4", "--line-buffered", "--lines", "-e", "upper"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(b"first\n").unwrap();
    stdin.flush().unwrap();
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::BufReader::new(stdout).lines() {
            let _ = tx.send(line.unwrap());
        }
    });
    let first = rx.recv_timeout(std::time::Duration::from_secs(10));
    drop(stdin);
    child.wait().unwrap();
    assert_eq!(first.as_deref(), Ok("FIRST"), "the first record waited for more input");
}

#[test]
fn state_carries_across_records_in_order() {
    // Enough lines that a parallel run would split them between threads.
    let input: String = (1..=50_000).map(|i| format!("{}\n", i % 7)).collect();
    for t in ["0", "4"] {
        // A running total: the last line is the sum of all.
        let o = bytebaker(&["run", "-l", "-t", t, "-e", "acc_add(\"s\")"], input.as_bytes());
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let totals: Vec<i64> = stdout(&o).lines().map(|l| l.parse().unwrap()).collect();
        assert_eq!(totals.len(), 50_000);
        assert!(totals.windows(2).all(|w| w[1] >= w[0]), "totals out of order with -t {t}");
        assert_eq!(*totals.last().unwrap(), (1..=50_000).map(|i| i % 7).sum::<i64>());
        // First sightings in input order.
        assert_eq!(
            stdout(&bytebaker(&["run", "-l", "-t", t, "-e", "where first_time"], input.as_bytes())),
            "1\n2\n3\n4\n5\n6\n0\n"
        );
    }
}

#[test]
fn ranges_uniq_headers_and_totals_after_collect() {
    let log = "x\nSTART\na\na\nb\nSTOP\ny\nSTART\nc\n";
    assert_eq!(
        stdout(&bytebaker(&["run", "-le", "where between(\"^START\", \"^STOP\")"], log.as_bytes())),
        "START\na\na\nb\nSTOP\nSTART\nc\n"
    );
    assert_eq!(stdout(&bytebaker(&["run", "-le", "where changed"], b"a\na\nb\nb\na\n")), "a\nb\na\n");
    assert_eq!(stdout(&bytebaker(&["run", "-le", "if once { prepend(\"n\\n\") }"], b"1\n2\n")), "n\n1\n2\n");
    // A total kept per record is visible after collect.
    let o =
        bytebaker(&["run", "-le", "length | acc_add(\"bytes\") | skip | collect | acc_get(\"bytes\")"], b"ab\ncde\n");
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(stdout(&o), "5\n");
}

fn bytebaker_with_recipes(dir: &std::path::Path, args: &[&str], stdin: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_bytebaker"))
        .args(args)
        .env("BYTEBAKER_RECIPES", dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(stdin).unwrap();
    child.wait_with_output().unwrap()
}

fn recipes_dir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("bb-cli-recipes-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn saved_recipe_by_name_applies_shebang_flags_and_vars() {
    let d = recipes_dir("run");
    std::fs::write(
        d.join("greet.bbk"),
        "#!/usr/bin/env -S bytebaker run --lines -m 2\n# var who=world\nformat(\"{} {$who}\")\n",
    )
    .unwrap();
    let o = bytebaker_with_recipes(&d, &["run", "@greet"], b"a\nb\nc\n");
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(stdout(&o), "a world\nb world\n");
    // The user's own flags and variables win.
    let o = bytebaker_with_recipes(&d, &["run", "-m", "3", "@greet", "-v", "who=you"], b"a\nb\nc\n");
    assert_eq!(stdout(&o), "a you\nb you\nc you\n");
    // Header vars also apply when the file is run by path.
    let path = d.join("greet.bbk");
    let o = bytebaker_with_recipes(&d, &["run", path.to_str().unwrap()], b"x");
    assert_eq!(stdout(&o), "x world\n");
    let o = bytebaker_with_recipes(&d, &["run", "@nope"], b"");
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("no saved recipe \"nope\""));
}

#[test]
fn recipes_list_show_and_import() {
    let d = recipes_dir("list");
    let o = bytebaker_with_recipes(&d, &["recipes"], b"");
    assert!(stdout(&o).starts_with("No saved recipes"));
    let bundle = d.join("export.json");
    std::fs::write(&bundle, r#"{"byte-baker":"recipes","version":1,"recipes":[{"name":"Up it","recipe":"upper\n","per_line":true,"vars":[]}]}"#).unwrap();
    let o = bytebaker_with_recipes(&d, &["recipes", "--import", bundle.to_str().unwrap()], b"");
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(String::from_utf8_lossy(&o.stderr), "@Up-it: added\n");
    assert_eq!(stdout(&bytebaker_with_recipes(&d, &["recipes"], b"")), "@Up-it  [--lines] upper\n");
    assert_eq!(
        stdout(&bytebaker_with_recipes(&d, &["recipes", "Up it"], b"")),
        "#!/usr/bin/env -S bytebaker run --lines\nupper\n"
    );
    assert_eq!(stdout(&bytebaker_with_recipes(&d, &["run", "@Up it"], b"a\nb\n")), "A\nB\n");
    assert_eq!(stdout(&bytebaker_with_recipes(&d, &["recipes", "--dir"], b"")), format!("{}\n", d.display()));
}

/// What a printed share link restores.
fn shared(o: &Output) -> bb_core::share::Shared {
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let link = stdout(o);
    bb_core::share::decode(link.trim_end().split_once("#z=").unwrap().1).unwrap()
}

#[test]
fn share_prints_a_link() {
    use bb_core::share::{Input, Shared};
    let d = tmpdir();
    let r = d.join("share.bbk");
    std::fs::write(&r, "#!/usr/bin/env -S bytebaker run --lines -v b=2\n# var a=1\n# var b=1\nupper|trim\n").unwrap();
    let r = r.to_str().unwrap();
    let vars = |v: &[(&str, &str)]| v.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>();

    let o = bytebaker(&["share", r], b"");
    // The site depends on SITE_URL when this was built.
    assert!(stdout(&o).contains("/app/#z="), "{}", stdout(&o));
    let want =
        Shared { recipe: "upper\ntrim\n".into(), per_line: true, vars: vars(&[("a", "1"), ("b", "2")]), input: None };
    assert_eq!(shared(&o), want);

    let o = bytebaker(&["share", r, "-v", "a=x", "-i", "-", "--url", "http://localhost:8080/#old"], b"h\xc3\xa9\n");
    assert!(stdout(&o).starts_with("http://localhost:8080/#z="), "{}", stdout(&o));
    let got = shared(&o);
    assert_eq!(got.vars, vars(&[("a", "x"), ("b", "2")]));
    assert_eq!(got.input, Some(Input::Text("h\u{e9}\n".into())));

    let got = shared(&bytebaker(&["share", "-e", "upper", "-i", "-"], b"\xff\x00"));
    assert_eq!(got.input, Some(Input::File { name: "stdin".into(), bytes: vec![0xff, 0] }));
    assert!(!got.per_line);

    assert!(!bytebaker(&["share", "-e", "upper", "-i", "-"], &vec![b'a'; (1 << 20) + 1]).status.success());
    assert!(!bytebaker(&["share", "-e", "nope"], b"").status.success());
    assert!(!bytebaker(&["share"], b"").status.success());
}

#[test]
fn share_includes_the_example_input() {
    use bb_core::share::Input;
    let d = tmpdir();
    let write = |name: &str, src: &str| {
        let f = d.join(name);
        std::fs::write(&f, src).unwrap();
        f.to_str().unwrap().to_string()
    };
    let text = |s: &str| Some(Input::Text(s.into()));
    let both = write("both.bbk", "# input: \"a\\nb\"\n# expect: x => X\nupper\n");
    assert_eq!(shared(&bytebaker(&["share", &both], b"")).input, text("a\nb"));
    assert_eq!(shared(&bytebaker(&["share", &both, "--example"], b"")).input, text("a\nb"));
    assert_eq!(shared(&bytebaker(&["share", &both, "--no-input"], b"")).input, None);
    assert_eq!(shared(&bytebaker(&["share", &both, "-i", "-"], b"mine")).input, text("mine"));
    // Test inputs only go in when asked for.
    let tests = write("tests.bbk", "# expect: x => X\nupper\n");
    assert_eq!(shared(&bytebaker(&["share", &tests], b"")).input, None);
    assert_eq!(shared(&bytebaker(&["share", &tests, "--example"], b"")).input, text("x"));
    let none = write("none.bbk", "upper\n");
    assert!(!bytebaker(&["share", &none, "--example"], b"").status.success());
    let bad = write("bad.bbk", "# about\n# input: \"a\" b\nupper\n");
    let o = bytebaker(&["share", &bad], b"");
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(!o.status.success() && err.contains("bad.bbk: 2:1: the example input"), "{err}");
    assert!(bytebaker(&["share", &bad, "--no-input"], b"").status.success());
}

/// `check --test` on a recipe with this source: exit code and messages.
fn check_test(name: &str, src: &str, flags: &[&str]) -> (Option<i32>, String) {
    let f = tmpdir().join(name);
    std::fs::write(&f, src).unwrap();
    let args = [&["check", "--test", f.to_str().unwrap()], flags].concat();
    let o = bytebaker(&args, b"");
    assert_eq!(stdout(&o), "", "results go to stderr");
    (o.status.code(), String::from_utf8(o.stderr).unwrap())
}

#[test]
fn check_test_runs_expectations_as_run_would() {
    // Per line, with variables from the header and the #! line, dropped records and collect.
    let (code, err) = check_test(
        "lines.bbk",
        "#!/usr/bin/env -S bytebaker run --lines -v b=2\n# var a=1\n# expect: \"x\\n\\ny\" => \"x12\\ny12\"\n# expect: \"\" =>\nwhere length\nformat(\"{}{$a}{$b}\")\n",
        &[],
    );
    assert_eq!(code, Some(0), "{err}");
    assert!(err.contains("2 of 2 tests passed"), "{err}");
    let (code, err) =
        check_test("sum.bbk", "#!/usr/bin/env -S bytebaker run -l\n# expect: \"1\\n2\" => 3\ncollect\nsum\n", &[]);
    assert_eq!(code, Some(0), "{err}");
    let (code, err) =
        check_test("null.bbk", "#!/usr/bin/env -S bytebaker run -0\n# expect: \"a\\0b\" => \"A\\0B\"\nupper\n", &[]);
    assert_eq!(code, Some(0), "{err}");
    let (code, err) =
        check_test("slurp.bbk", "#!/usr/bin/env -S bytebaker run -sl\n# expect: \"a\\nb\" => 2\ncount\n", &[]);
    assert_eq!(code, Some(0), "{err}");
}

#[test]
fn check_test_reports_failures() {
    let (code, err) =
        check_test("bad.bbk", "# expect: ab => AB\n# expect: ab => \"a\\nb\"\n# expect: ab =>\nupper\n", &[]);
    assert_eq!(code, Some(1));
    assert!(err.contains("bad.bbk:2: FAILED\n  input:    \"ab\"\n  expected: \"a\\nb\"\n  got:      \"AB\""), "{err}");
    assert!(err.contains("bad.bbk:3: FAILED\n  input:    \"ab\"\n  expected: no output\n"), "{err}");
    assert!(err.contains("1 of 3 tests passed"), "{err}");
    let (code, err) = check_test("err.bbk", "# expect: zz => a\n# expect: ff => a\nfrom_hex\n", &[]);
    assert_eq!(code, Some(1));
    assert!(err.contains("  error:    <stdin>: from_hex"), "{err}");
    assert!(err.contains("  got:      1 bytes that aren't text: ff"), "{err}");
    // Nothing to test, or a line that would be missed, isn't a pass.
    assert_eq!(check_test("none.bbk", "upper\n", &[]).0, Some(1));
    let (code, err) = check_test("late.bbk", "# expect: a => A\nupper\n# expect: a => b\n", &[]);
    assert_eq!(code, Some(1));
    assert!(err.contains("late.bbk:3:1: `# expect:` lines belong"), "{err}");
}

#[test]
fn check_test_is_sandboxed() {
    // Neither exec nor the network, nor files named on the #! line.
    let d = tmpdir();
    let out = d.join("sandbox-out");
    let src = format!(
        "#!/usr/bin/env -S bytebaker run --allow-exec -o {}\n# expect: a => a\nexec(\"echo {{}}\")\n",
        out.display()
    );
    let (code, err) = check_test("exec.bbk", &src, &[]);
    assert_eq!(code, Some(1));
    assert!(err.contains("allow-exec"), "{err}");
    assert!(!out.exists());
    let (code, err) = check_test("exec.bbk", &src, &["--allow-exec"]);
    assert_eq!(code, Some(0), "{err}");
    assert!(!out.exists());
    let (code, err) = check_test("net.bbk", "# expect: example.com => x\ndns_lookup\n", &[]);
    assert_eq!(code, Some(1));
    assert!(err.contains("network operations are disabled"), "{err}");
}

#[test]
fn check_write_keeps_expectations() {
    let f = tmpdir().join("write.bbk");
    std::fs::write(&f, "# expect: a => A\nupper|trim\n").unwrap();
    assert!(bytebaker(&["check", "--write", f.to_str().unwrap()], b"").status.success());
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "# expect: a => A\nupper\ntrim\n");
}
