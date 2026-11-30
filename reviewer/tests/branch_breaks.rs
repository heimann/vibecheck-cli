//! Claim `review-breaks-branches-and-boundaries` (claims.toml). Kept in its
//! own file so vibecheck can copy it onto the old code and see it fail there.
#![allow(clippy::unwrap_used)]

use vibecheck_reviewer::mutate::{line_mutants, Lang};

/// Every break of one line, as (kind, new line), sorted.
fn breaks(lang: Lang, line: &str) -> Vec<(String, String)> {
    let mut all: Vec<(String, String)> = line_mutants(lang, line)
        .into_iter()
        .map(|(op, after)| (op.to_string(), after))
        .collect();
    all.sort();
    all
}

fn expect(lang: Lang, line: &str, want: &[(&str, &str)]) {
    let mut want: Vec<(String, String)> = want
        .iter()
        .map(|(o, a)| (o.to_string(), a.to_string()))
        .collect();
    want.sort();
    let got = breaks(lang, line);
    assert!(
        got == want,
        "CLAIM-FAILED: breaks of {line:?}: got {got:?}, want {want:?}"
    );
}

#[test]
fn conditions_are_forced_both_ways_and_edges_move_by_one() {
    expect(
        Lang::Script,
        "  if (total >= 100) {",
        &[
            ("drop-branch", "  if (false) {"),
            ("force-branch", "  if (true) {"),
            ("comparison", "  if (total < 100) {"),
            ("boundary", "  if (total > 100) {"),
            ("number", "  if (total >= 101) {"),
            ("number", "  if (total >= 99) {"),
        ],
    );
    expect(
        Lang::Rust,
        "    } else if n < 3 {",
        &[
            ("drop-branch", "    } else if false {"),
            ("force-branch", "    } else if true {"),
            ("comparison", "    } else if n >= 3 {"),
            ("boundary", "    } else if n <= 3 {"),
            ("number", "    } else if n < 4 {"),
            ("number", "    } else if n < 2 {"),
        ],
    );
    expect(
        Lang::Elixir,
        "    if total >= 100 do",
        &[
            ("drop-branch", "    if false do"),
            ("force-branch", "    if true do"),
            ("comparison", "    if total < 100 do"),
            ("boundary", "    if total > 100 do"),
            ("number", "    if total >= 101 do"),
            ("number", "    if total >= 99 do"),
        ],
    );
    expect(
        Lang::Python,
        "    elif n < 0:",
        &[
            ("drop-branch", "    elif False:"),
            ("force-branch", "    elif True:"),
            ("comparison", "    elif n >= 0:"),
            ("boundary", "    elif n <= 0:"),
            ("number", "    elif n < 1:"),
        ],
    );
    expect(
        Lang::Script,
        "      {count > 0 && (",
        &[
            ("drop-branch", "      {false && ("),
            ("comparison", "      {count <= 0 && ("),
            ("boundary", "      {count >= 0 && ("),
            ("logic", "      {count > 0 || ("),
            ("number", "      {count > 1 && ("),
        ],
    );
    // A pattern binding is not a condition, and a string is not code.
    expect(Lang::Rust, "    if let Some(x) = y {", &[]);
    expect(
        Lang::Script,
        "  if (\"x\") {",
        &[("string", "  if (\"\") {")],
    );
}

#[test]
fn a_python_if_is_forced_both_ways_and_its_edge_moves_by_one() {
    expect(
        Lang::Python,
        "    if total >= 100:",
        &[
            ("drop-branch", "    if False:"),
            ("force-branch", "    if True:"),
            ("comparison", "    if total < 100:"),
            ("boundary", "    if total > 100:"),
            ("number", "    if total >= 101:"),
            ("number", "    if total >= 99:"),
        ],
    );
}
