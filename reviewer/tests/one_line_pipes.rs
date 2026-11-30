//! Claim `review-breaks-one-line-pipes` (claims.toml). Kept in its own file so
//! vibecheck can copy it onto the old code and see it fail there.
#![allow(clippy::unwrap_used)]

use vibecheck_reviewer::mutate::{line_mutants, Lang};

fn dropped(line: &str) -> Vec<String> {
    let mut got: Vec<String> = line_mutants(Lang::Elixir, line)
        .into_iter()
        .filter(|(op, _)| *op == "drop-pipe-step")
        .map(|(_, after)| after)
        .collect();
    got.sort();
    got
}

#[test]
fn each_step_of_a_one_line_pipeline_is_dropped() {
    // From links: a dropped sort passed its test there.
    let line = "    keys = job.args |> Map.keys() |> Enum.sort()";
    assert_eq!(
        dropped(line),
        [
            "    keys = job.args |> Enum.sort()",
            "    keys = job.args |> Map.keys()",
        ],
        "CLAIM-FAILED: the steps of a one-line pipeline were not each dropped"
    );
    let nested = "    Enum.join(xs |> Enum.map(&to_string(&1)), \",\")";
    assert_eq!(
        dropped(nested),
        ["    Enum.join(xs, \",\")"],
        "CLAIM-FAILED: a step whose call nests parentheses was not dropped whole"
    );
    // The line itself, in an email heredoc: `#{...}` is code there.
    assert_eq!(
        dropped("    Arg keys: #{inspect(job.args |> Map.keys() |> Enum.sort())}"),
        [
            "    Arg keys: #{inspect(job.args |> Enum.sort())}",
            "    Arg keys: #{inspect(job.args |> Map.keys())}",
        ],
        "CLAIM-FAILED: a one-line pipeline inside #{{...}} was not broken"
    );
    assert!(
        dropped("    # keys: #{a |> Map.keys()}").is_empty(),
        "CLAIM-FAILED: a pipe in a comment was broken"
    );
    assert!(
        dropped("    msg = \"a |> b()\" <> name").is_empty(),
        "CLAIM-FAILED: a pipe inside a string was broken"
    );
}
