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
