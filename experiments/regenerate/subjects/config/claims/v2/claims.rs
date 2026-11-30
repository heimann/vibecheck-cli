use subject::*;

const SPEC_EXAMPLE: &str = r#"
version = 0

[env]
pass = ["PATH", "HOME", "CARGO_HOME"]  # everything else is scrubbed
cache_dirs = ["target"]                 # linked in from the main checkout

[[setup]]
run = "cargo fetch --locked"

[[check]]
id = "tests"
kind = "test"
run = "cargo test --locked"
required = true
timeout_secs = 900

[[check]]
id = "lint"
kind = "static-analysis"
run = "cargo clippy --all-targets -- -D warnings"
required = true

[[check]]
id = "audit"
kind = "security"
run = "cargo audit"
required = false
"#;

fn rejects(text: &str) -> bool {
    parse(text.as_bytes()).is_err()
}

#[test]
fn parses_spec_example() {
    let c = parse(SPEC_EXAMPLE.as_bytes()).unwrap();
    assert_eq!(c.env_pass, ["PATH", "HOME", "CARGO_HOME"]);
    assert_eq!(c.setup[0].id, "setup-1");
    assert_eq!(c.setup[0].log_path, "logs/setup/1.log");
    let ids: Vec<_> = c
        .checks
        .iter()
        .map(|s| (s.id.as_str(), s.required))
        .collect();
    assert_eq!(ids, [("tests", true), ("lint", true), ("audit", false)]);
    assert_eq!(c.checks[1].timeout_ms, 900 * 1000);
    assert_eq!(c.checks[0].log_path, "logs/tests.log");
}

#[test]
fn unknown_keys_rejected() {
    let typo = SPEC_EXAMPLE.replace("required = true\ntimeout", "requird = true\ntimeout");
    assert!(rejects(&typo), "unknown key must be an error");
}

#[test]
fn needs_a_required_check() {
    assert!(rejects(&SPEC_EXAMPLE.replace("required = true", "required = false")));
}

#[test]
fn check_ids_unique_and_safe() {
    assert!(rejects(&SPEC_EXAMPLE.replace("id = \"lint\"", "id = \"tests\"")));
    assert!(rejects(&SPEC_EXAMPLE.replace("id = \"lint\"", "id = \"../x\"")));
}

#[test]
fn cache_dirs_stay_inside() {
    assert!(rejects(&SPEC_EXAMPLE.replace("[\"target\"]", "[\"../target\"]")));
}

#[test]
fn version_zero() {
    assert!(rejects(&SPEC_EXAMPLE.replace("version = 0", "version = 1")));
}

#[test]
fn timeouts_bounded() {
    assert!(rejects(&SPEC_EXAMPLE.replace("timeout_secs = 900", "timeout_secs = 3601")));
    // 3600 + 900 (lint default) + 900 (setup default) = 5400 s fits; 3 x 3600 does not.
    let near = SPEC_EXAMPLE.replace("timeout_secs = 900", "timeout_secs = 3600");
    assert!(parse(near.as_bytes()).is_ok());
    let total = near.replace(
        "required = true\n\n",
        "required = true\ntimeout_secs = 3600\n\n",
    );
    assert!(rejects(&total), "total run time is bounded");
}

#[test]
fn parallel_bounded() {
    assert_eq!(parse(SPEC_EXAMPLE.as_bytes()).unwrap().parallel, 1);
    let together = SPEC_EXAMPLE.replace("version = 0\n", "version = 0\nparallel = 4\n");
    assert_eq!(parse(together.as_bytes()).unwrap().parallel, 4);
    for n in ["0", "17", "-1"] {
        let bad = SPEC_EXAMPLE.replace("version = 0\n", &format!("version = 0\nparallel = {n}\n"));
        assert!(rejects(&bad), "parallel = {n}");
    }
}

#[test]
fn locks_valid() {
    let locked = SPEC_EXAMPLE.replace("timeout_secs = 900", "timeout_secs = 900\nlocks = [\"db\"]");
    assert_eq!(parse(locked.as_bytes()).unwrap().checks[0].locks, ["db"]);
    for bad in [r#"[""]"#, r#"["DB"]"#, r#"["db", "db"]"#, r#"["a/b"]"#] {
        let text = SPEC_EXAMPLE.replace(
            "timeout_secs = 900",
            &format!("timeout_secs = 900\nlocks = {bad}"),
        );
        assert!(rejects(&text), "locks = {bad}");
    }
}

const MINIMAL: &str = "version = 0\n\n[[check]]\nid = \"t\"\nkind = \"test\"\nrun = \"make\"\nrequired = true\n";

fn with_top(extra: &str) -> String {
    MINIMAL.replace("version = 0\n", &format!("version = 0\n{extra}\n"))
}

fn with_env(env: &str) -> String {
    format!("{MINIMAL}\n[env]\n{env}\n")
}

fn with_runs(runs: &str) -> String {
    format!("{MINIMAL}\n[runs]\n{runs}\n")
}

fn with_check_line(line: &str) -> String {
    format!("{MINIMAL}{line}\n")
}

/// A TOML basic string, escaping control characters the way TOML does.
fn t(s: &str) -> String {
    let mut out = String::from("\"");
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 || c == '\u{7f}' => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn quoted(items: &[&str]) -> String {
    let parts: Vec<String> = items.iter().map(|s| t(s)).collect();
    format!("[{}]", parts.join(", "))
}

#[test]
fn runs_full_results_is_a_choice() {
    let c = parse(with_runs("remote = \"origin\"\nbranch = \"runs\"\nfull_results = false").as_bytes()).unwrap();
    let runs = c.runs.unwrap();
    assert_eq!((runs.remote.as_str(), runs.branch.as_str(), runs.full_results), ("origin", "runs", false));
    assert!(parse(with_runs("remote = \"origin\"\nbranch = \"runs\"\nfull_results = true").as_bytes()).unwrap().runs.unwrap().full_results);
    assert!(rejects(&with_runs("remote = \"origin\"\nbranch = \"runs\"")));
    assert!(rejects(&with_runs("branch = \"runs\"\nfull_results = true")));
    assert!(rejects(&with_runs("remote = \"origin\"\nfull_results = true")));
    assert!(rejects(&with_runs("remote = \"origin\"\nbranch = \"runs\"\nfull_results = true\npush = true")));
    assert!(parse(MINIMAL.as_bytes()).unwrap().runs.is_none());
}

#[test]
fn runs_names_are_plain() {
    let n64 = "n".repeat(64);
    for good in ["origin", "team/runs", "a.b", "a-b_c", "x.locks", "A1", &n64] {
        let good_t = t(good);
        for field in ["remote", "branch"] {
            let other = if field == "remote" { "branch" } else { "remote" };
            let text = with_runs(&format!("{field} = {good_t}\n{other} = \"ok\"\nfull_results = true"));
            assert!(parse(text.as_bytes()).is_ok(), "{field} = {good_t}");
        }
    }
    let n65 = "n".repeat(65);
    for bad in [
        "", "-x", "/x", ".x", "x/", "x.", "a..b", "a//b", "a.lock", "a b", "é", "a~1", "a^", "a:b", "a@{1}", "@", "a\\b",
        "a*", "a?", "a[", &n65,
    ] {
        let bad_t = t(bad);
        for field in ["remote", "branch"] {
            let other = if field == "remote" { "branch" } else { "remote" };
            let text = with_runs(&format!("{field} = {bad_t}\n{other} = \"ok\"\nfull_results = true"));
            assert!(rejects(&text), "{field} = {bad_t}");
        }
    }
}

#[test]
fn cache_dirs_shape() {
    let d64 = "d".repeat(64);
    let ok = ["target", "a/b", "a-b.c_d", ".hidden", "x/.gitx", "A", &d64];
    let c = parse(with_env(&format!("cache_dirs = {}", quoted(&ok))).as_bytes()).unwrap();
    assert_eq!(c.cache_dirs, ok);
    let d65 = "d".repeat(65);
    for bad in ["", "/abs", "./x", "x/.", "../t", "a/..", "a//b", "a/", ".git", "x/.git", "x/.git/y", "x y", "é", "a\\b", &d65] {
        let bad_t = t(bad);
        assert!(rejects(&with_env(&format!("cache_dirs = {}", quoted(&[bad])))), "cache dir {bad_t}");
    }
    assert!(rejects(&with_env("cache_dirs = [\"a\", \"a\"]")));
    let sixteen: Vec<String> = (0..16).map(|i| format!("c{i}")).collect();
    let refs: Vec<&str> = sixteen.iter().map(String::as_str).collect();
    assert!(parse(with_env(&format!("cache_dirs = {}", quoted(&refs))).as_bytes()).is_ok());
    let mut seventeen = refs.clone();
    seventeen.push("c16");
    assert!(rejects(&with_env(&format!("cache_dirs = {}", quoted(&seventeen)))));
}

#[test]
fn cache_dirs_not_nested() {
    for pair in [["a", "a/b"], ["a/b", "a"], ["a/b", "a/b/c"], ["a", "a/b/c"]] {
        assert!(rejects(&with_env(&format!("cache_dirs = {}", quoted(&pair)))), "{pair:?}");
    }
    assert!(parse(with_env("cache_dirs = [\"a\", \"ab\", \"b/a\"]").as_bytes()).is_ok());
}

#[test]
fn check_id_alphabet() {
    let i64 = "i".repeat(64);
    for good in ["a", "9x", "a_b-1", "setup", "setupx", "setup_1", &i64] {
        let good_t = t(good);
        let text = MINIMAL.replace("id = \"t\"", &format!("id = {good_t}"));
        assert_eq!(parse(text.as_bytes()).unwrap().checks[0].id, good);
    }
    let i65 = "i".repeat(65);
    for bad in ["", "Tests", "-x", "_x", "a.b", "a/b", "é", "setup-", "setup-1", "a b", &i65] {
        let bad_t = t(bad);
        let text = MINIMAL.replace("id = \"t\"", &format!("id = {bad_t}"));
        assert!(rejects(&text), "id {bad_t}");
        assert!(check_id(bad).is_err(), "check_id({bad_t})");
    }
    assert!(check_id("a_b-1").is_ok());
}

#[test]
fn env_pass_names() {
    let a64 = "A".repeat(64);
    let ok = ["PATH", "_X", "A1", "lower", "_", &a64];
    assert_eq!(parse(with_env(&format!("pass = {}", quoted(&ok))).as_bytes()).unwrap().env_pass, ok);
    let a65 = "A".repeat(65);
    for bad in ["", "1A", "a-b", "A B", "é", "PATH=", "A.B", &a65] {
        let bad_t = t(bad);
        assert!(rejects(&with_env(&format!("pass = {}", quoted(&[bad])))), "pass {bad_t}");
    }
    assert!(rejects(&with_env("pass = [\"PATH\", \"PATH\"]")));
    let names: Vec<String> = (0..65).map(|i| format!("V{i}")).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    assert!(parse(with_env(&format!("pass = {}", quoted(&refs[..64]))).as_bytes()).is_ok());
    assert!(rejects(&with_env(&format!("pass = {}", quoted(&refs)))));
}

#[test]
fn check_fields_required() {
    for field in ["id = \"t\"\n", "kind = \"test\"\n", "run = \"make\"\n", "required = true\n"] {
        assert!(rejects(&MINIMAL.replace(field, "")), "without {field:?}");
    }
}

#[test]
fn kinds_and_commands() {
    let k64 = "k".repeat(64);
    for good in ["test", "Static Analysis", "é", &k64] {
        let good_t = t(good);
        let text = MINIMAL.replace("kind = \"test\"", &format!("kind = {good_t}"));
        assert_eq!(parse(text.as_bytes()).unwrap().checks[0].kind, good);
    }
    let k65 = "k".repeat(65);
    for bad in ["", "a\tb", "a\u{7f}", "a\nb", &k65] {
        let bad_t = t(bad);
        let text = MINIMAL.replace("kind = \"test\"", &format!("kind = {bad_t}"));
        assert!(rejects(&text), "kind {bad_t}");
    }
    let r4096 = "x".repeat(4096);
    for good in ["make", " make ", "line1\nline2", &r4096] {
        let good_t = t(good);
        let text = MINIMAL.replace("run = \"make\"", &format!("run = {good_t}"));
        assert_eq!(parse(text.as_bytes()).unwrap().checks[0].run, good);
        let setup = format!("{MINIMAL}\n[[setup]]\nrun = {good_t}\n");
        assert_eq!(parse(setup.as_bytes()).unwrap().setup[0].run, good);
    }
    let r4097 = "x".repeat(4097);
    for bad in ["", "   ", "\t\n", "a\u{0}b", &r4097] {
        let bad_t = t(bad);
        let text = MINIMAL.replace("run = \"make\"", &format!("run = {bad_t}"));
        assert!(rejects(&text), "run {bad_t}");
        assert!(rejects(&format!("{MINIMAL}\n[[setup]]\nrun = {bad_t}\n")), "setup run {bad_t}");
    }
}

#[test]
fn counts_bounded() {
    let setups = |n: usize| "\n[[setup]]\nrun = \"s\"\ntimeout_secs = 1\n".repeat(n);
    assert_eq!(parse(format!("{MINIMAL}{}", setups(16)).as_bytes()).unwrap().setup.len(), 16);
    assert!(rejects(&format!("{MINIMAL}{}", setups(17))));
    let checks = |n: usize| {
        (0..n)
            .map(|i| format!("\n[[check]]\nid = \"c{i}\"\nkind = \"k\"\nrun = \"r\"\nrequired = true\ntimeout_secs = 1\n"))
            .collect::<String>()
    };
    assert_eq!(parse(format!("version = 0\n{}", checks(64)).as_bytes()).unwrap().checks.len(), 64);
    assert!(rejects(&format!("version = 0\n{}", checks(65))));
    assert!(rejects("version = 0\n"));
    assert!(rejects("version = 0\ncheck = []\n"));
    let locks: Vec<String> = (0..9).map(|i| format!("l{i}")).collect();
    let refs: Vec<&str> = locks.iter().map(String::as_str).collect();
    assert_eq!(parse(with_check_line(&format!("locks = {}", quoted(&refs[..8]))).as_bytes()).unwrap().checks[0].locks.len(), 8);
    assert!(rejects(&with_check_line(&format!("locks = {}", quoted(&refs)))));
}

#[test]
fn timeout_at_least_one() {
    assert!(rejects(&with_check_line("timeout_secs = 0")));
    assert!(rejects(&format!("{MINIMAL}\n[[setup]]\nrun = \"s\"\ntimeout_secs = 0\n")));
    assert_eq!(parse(with_check_line("timeout_secs = 1").as_bytes()).unwrap().checks[0].timeout_ms, 1000);
    assert!(rejects(&with_check_line("timeout_secs = -5")));
}

#[test]
fn setup_steps_are_plain() {
    let c = parse(format!("{MINIMAL}\n[[setup]]\nrun = \"a\"\n\n[[setup]]\nrun = \"b\"\ntimeout_secs = 5\n").as_bytes()).unwrap();
    let s = &c.setup[1];
    assert_eq!(
        (s.id.as_str(), s.kind.as_str(), s.run.as_str(), s.required, s.timeout_ms, s.log_path.as_str()),
        ("setup-2", "setup", "b", true, 5000, "logs/setup/2.log")
    );
    assert!(s.locks.is_empty());
    assert_eq!(setup_id(0), "setup-1");
    assert_eq!(setup_log_path(4), "logs/setup/5.log");
    assert_eq!(check_log_path("lint"), "logs/lint.log");
    for extra in ["required = true", "id = \"x\"", "kind = \"k\"", "locks = []"] {
        assert!(rejects(&format!("{MINIMAL}\n[[setup]]\nrun = \"a\"\n{extra}\n")), "setup with {extra}");
    }
    let order: Vec<String> = c.steps().map(|s| s.id.clone()).collect();
    assert_eq!(order, ["setup-1", "setup-2", "t"]);
}

#[test]
fn file_is_bounded_utf8() {
    let pad = 64 * 1024 - MINIMAL.len() - 2;
    let fits = format!("{MINIMAL}#{}\n", " ".repeat(pad));
    assert_eq!(fits.len(), 64 * 1024);
    assert!(parse(fits.as_bytes()).is_ok());
    let over = format!("{MINIMAL}#{}\n", " ".repeat(pad + 1));
    assert!(rejects(&over));
    let mut bytes = MINIMAL.as_bytes().to_vec();
    bytes.extend_from_slice(b"# \xff\n");
    assert!(parse(&bytes).is_err());
}

#[test]
fn types_are_exact() {
    for bad in [
        MINIMAL.replace("version = 0", "version = \"0\""),
        MINIMAL.replace("version = 0", "version = 0.0"),
        MINIMAL.replace("required = true", "required = \"true\""),
        MINIMAL.replace("required = true", "required = 1"),
        with_top("parallel = 2.0"),
        with_top("parallel = \"2\""),
        with_check_line("timeout_secs = 1.5"),
        with_check_line("timeout_secs = \"10\""),
        with_check_line("locks = \"db\""),
        with_env("pass = \"PATH\""),
    ] {
        assert!(rejects(&bad), "{bad}");
    }
}
