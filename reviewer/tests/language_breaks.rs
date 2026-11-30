//! Claim `review-breaks-library-calls` (claims.toml). Kept in its own file so
//! vibecheck can copy it onto the old code and see it fail there.
#![allow(clippy::unwrap_used)]

use vibecheck_reviewer::mutate::{line_mutants, Lang};

fn expect(lang: Lang, line: &str, want: &[(&str, &str)]) {
    let mut got: Vec<(String, String)> = line_mutants(lang, line)
        .into_iter()
        .map(|(op, after)| (op.to_string(), after))
        .collect();
    got.sort();
    let mut want: Vec<(String, String)> = want
        .iter()
        .map(|(o, a)| (o.to_string(), a.to_string()))
        .collect();
    want.sort();
    assert!(
        got == want,
        "CLAIM-FAILED: breaks of {line:?}: got {got:?}, want {want:?}"
    );
}

#[test]
fn library_calls_swap_and_pipeline_steps_drop() {
    expect(
        Lang::Elixir,
        "    |> Enum.filter(&shown?/1)",
        &[
            ("drop-pipe-step", "    "),
            ("call", "    |> Enum.reject(&shown?/1)"),
            ("number", "    |> Enum.filter(&shown?/2)"),
            ("number", "    |> Enum.filter(&shown?/0)"),
        ],
    );
    expect(
        Lang::Elixir,
        "    {:ok, entry}",
        &[("call", "    {:error, entry}")],
    );
    expect(
        Lang::Script,
        "  return xs.some((x) => x.ok);",
        &[
            ("return-value", "  return null;"),
            ("call", "  return xs.every((x) => x.ok);"),
        ],
    );
    expect(
        Lang::Script,
        "      .filter((s) => s.name)",
        &[("drop-chain-step", "      ")],
    );
    expect(
        Lang::Rust,
        "    v.iter().any(|x| *x)",
        &[("call", "    v.iter().all(|x| *x)")],
    );
    // The swap goes both ways.
    expect(
        Lang::Rust,
        "    v.iter().all(|x| *x)",
        &[("call", "    v.iter().any(|x| *x)")],
    );
    expect(
        Lang::Script,
        "  return xs.every((x) => x.ok);",
        &[
            ("return-value", "  return null;"),
            ("call", "  return xs.some((x) => x.ok);"),
        ],
    );
    // A method of the code's own named like a library call is left alone,
    // and so is a step whose call goes on past the line.
    expect(Lang::Script, "  const m = box.min(a);", &[]);
    expect(Lang::Script, "      .map((s, i) => (", &[]);
}
