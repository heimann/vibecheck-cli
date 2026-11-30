//! Claims `review-budget-shared-across-files` and `review-skips-rust-test-modules`
//! (claims.toml). Kept in its own file so vibecheck can copy it onto the old
//! code and see it fail there.
#![allow(clippy::unwrap_used)]

use vibecheck_reviewer::mutate::{is_test_path, sample, Mutant};

fn m(file: &str, line: u32) -> Mutant {
    Mutant {
        file: file.into(),
        line,
        operator: "number",
        before: String::new(),
        after: String::new(),
    }
}

#[test]
fn a_large_file_does_not_use_up_the_budget() {
    // 50 changed lines in one file, then one line in each of two others.
    let mut all: Vec<Mutant> = (1..=50).map(|l| m("big.py", l)).collect();
    all.push(m("small.rs", 1));
    all.push(m("other.ex", 1));
    let files: Vec<String> = sample(&all, 3).into_iter().map(|m| m.file).collect();
    assert!(
        files == ["big.py", "small.rs", "other.ex"],
        "CLAIM-FAILED: three breaks went to {files:?}"
    );
}

#[test]
fn rust_test_modules_are_test_code() {
    assert!(
        is_test_path("crates/vibecheck-core/src/sim/tests.rs"),
        "CLAIM-FAILED: src/sim/tests.rs was treated as code to break"
    );
    assert!(
        is_test_path("src/tests.rs"),
        "CLAIM-FAILED: src/tests.rs was treated as code to break"
    );
    // Only a file named exactly tests.rs: other code is still broken.
    assert!(
        !is_test_path("src/contests.rs") && !is_test_path("src/tests_util.rs"),
        "CLAIM-FAILED: code whose name only contains tests.rs was skipped"
    );
}
