//! The words `vibecheck adopt` puts in a repo for its agents: a section of
//! AGENTS.md, a starter claims.toml, and the merge-gate workflow.

use crate::translate::JobPlan;

pub const START: &str =
    "<!-- vibecheck adopt: start. `vibecheck adopt` rewrites this section; edit outside it. -->";
pub const END: &str = "<!-- vibecheck adopt: end -->";
pub const GATE_MARK: &str = "# Written by `vibecheck adopt --gate`.";

/// A claim test example in the repo's own test language.
struct Example {
    lang: &'static str,
    run: &'static str,
    file: &'static str,
    fails_with: &'static str,
}

/// A marker the claim's test prints in its own assertion message.
const OWN_MARKER: &str = "CLAIM-FAILED";

const EXAMPLES: &[(&str, Example)] = &[
    (
        "mix test",
        Example {
            lang: "Elixir",
            run: "mix test test/my_app/archive_test.exs",
            file: "test/my_app/archive_test.exs",
            // ExUnit prints "Assertion with" only for an assert without a
            // message of its own; the test's own message always prints.
            fails_with: OWN_MARKER,
        },
    ),
    (
        "cargo test",
        Example {
            lang: "Rust",
            run: "cargo test --test archive_keeps_collections",
            file: "tests/archive_keeps_collections.rs",
            fails_with: OWN_MARKER,
        },
    ),
    (
        "go test",
        Example {
            lang: "Go",
            run: "go test ./archive -run TestArchiveKeepsCollections",
            file: "archive/archive_keeps_collections_test.go",
            fails_with: "--- FAIL: TestArchiveKeepsCollections",
        },
    ),
    (
        "pytest",
        Example {
            lang: "Python",
            run: "python3 -m pytest tests/test_archive_keeps_collections.py",
            file: "tests/test_archive_keeps_collections.py",
            fails_with: "AssertionError",
        },
    ),
    (
        "unittest",
        Example {
            lang: "Python",
            run: "python3 -m unittest tests/test_archive_keeps_collections.py",
            file: "tests/test_archive_keeps_collections.py",
            fails_with: "AssertionError",
        },
    ),
    (
        "vitest",
        Example {
            lang: "TypeScript",
            run: "npx vitest run test/archive-keeps-collections.test.ts",
            file: "test/archive-keeps-collections.test.ts",
            fails_with: "AssertionError",
        },
    ),
    (
        "npm",
        Example {
            lang: "JavaScript",
            run: "node --test test/archive-keeps-collections.test.js",
            file: "test/archive-keeps-collections.test.js",
            fails_with: "AssertionError",
        },
    ),
];

const FALLBACK: Example = Example {
    lang: "your test runner",
    run: "<the command that runs just this test>",
    file: "<the test file>",
    fails_with: "<text the old code's failure prints, such as AssertionError>",
};

fn example_of(plans: &[JobPlan]) -> Option<&'static (&'static str, Example)> {
    let scripts: Vec<&str> = plans
        .iter()
        .flat_map(|p| p.translated().map(|(_, t)| t.script.as_str()))
        .collect();
    EXAMPLES
        .iter()
        .find(|(word, _)| scripts.iter().any(|s| s.contains(word)))
}

fn example(plans: &[JobPlan]) -> &'static Example {
    example_of(plans).map_or(&FALLBACK, |(_, e)| e)
}

/// The vibecheck.toml command that runs the repo's tests, such as
/// `mise exec -- mix test --cover`: a claim's test needs the same
/// wrapper, variables and services.
pub fn test_command(plans: &[JobPlan], commands: &[String]) -> Option<String> {
    let (word, _) = example_of(plans)?;
    commands
        .iter()
        .find(|c| c.contains(word))
        .map(|c| whole_run(c))
}

/// Variables that pick one part of a test run CI splits across machines.
const PART_VARS: [&str; 4] = [
    "MIX_TEST_PARTITION=",
    "CI_NODE_INDEX=",
    "CI_NODE_TOTAL=",
    "CIRCLE_NODE_INDEX=",
];

/// The command without what runs only part of the tests, such as
/// `MIX_TEST_PARTITION=2 mix test --partitions 2` or `--shard=1/3`: a
/// claim's test runs its whole file.
fn whole_run(command: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    let mut words = command.split_whitespace();
    while let Some(w) = words.next() {
        if w == "--partitions" || w == "--shard" {
            words.next();
            continue;
        }
        if w.starts_with("--partitions=")
            || w.starts_with("--shard=")
            || PART_VARS.iter().any(|v| w.starts_with(v))
        {
            continue;
        }
        // `export` left with no variables, and the `&&` after it.
        if w == "&&" && out.last() == Some(&"export") {
            out.pop();
            continue;
        }
        out.push(w);
    }
    out.join(" ")
}

fn claim_toml(e: &Example, comment: &str) -> String {
    let c = comment;
    format!(
        "{c}[[claim]]\n{c}id = \"archive-keeps-collections\"\n\
         {c}says = \"Archiving an entry removes it from the inbox but not from its collections.\"\n\
         {c}depends_on = [\"<the files the behavior lives in>\"]   # optional: the default is the whole repo\n\
         {c}required_strength = \"shown\"\n{c}\n{c}[claim.test]\n{c}run = \"{}\"\n{c}files = [\"{}\"]\n\
         {c}fails_with = \"{}\"\n{}",
        e.run,
        e.file,
        e.fails_with,
        if e.fails_with == OWN_MARKER {
            format!("{c}# start the test's assert message with {OWN_MARKER}, so every failure prints it\n")
        } else {
            String::new()
        }
    )
}

/// A claims.toml with no claims yet, and one commented example.
pub fn claims_starter(plans: &[JobPlan]) -> String {
    let e = example(plans);
    let text = format!(
        "version = 0\n\n\
         # What this repo promises, one claim per behavior, each with evidence.\n\
         # A change that does something new adds a claim here whose test, in its\n\
         # own file, fails on the old code with the `fails_with` text and passes\n\
         # on the new. `vibecheck verify` runs that test on both, and every claim\n\
         # here again on every later change. An example in {}:\n#\n{}",
        e.lang,
        claim_toml(e, "# ")
    );
    // No line ends in a space: repos' own whitespace checks would fail it.
    let mut out: String = text
        .lines()
        .map(|l| format!("{}\n", l.trim_end()))
        .collect();
    if out.is_empty() {
        out.push('\n');
    }
    out
}

/// The AGENTS.md section, between `START` and `END`.
pub fn agents_section(plans: &[JobPlan], base: &str, test_command: Option<&str>) -> String {
    let e = example(plans);
    let how = test_command.map_or(String::new(), |c| {
        format!(
            "This repo runs its tests as `{}` (in `vibecheck.toml`). Run a claim's\n\
test the same way, with that wrapper and those variables, on its own file;\n\
the example's bare command is only its shape.\n\n",
            c.replace('`', "'")
        )
    });
    let source = if plans.is_empty() {
        "the project's own test and lint commands (it has no CI to copy them from)"
    } else {
        "copied from the project's CI"
    };
    let compare = if plans.is_empty() {
        String::new()
    } else {
        "\n`vibecheck adopt` shows, job by job, where CI and vibecheck agree on the same\n\
code, and when a CI job is safe to switch off.\n"
            .to_string()
    };
    format!(
        "{START}\n## Checking changes with vibecheck\n\n\
This repo uses [vibecheck](https://github.com/heimann/vibecheck-cli) as the shared\n\
record of what holds. Every agent and person works from the same two files:\n\n\
- `vibecheck.toml`: the checks every change must pass, {source};\n\
- `claims.toml`: what the code promises, one plain sentence per behavior, each\n\
  with a test. Every claim is checked again on every change.\n\n\
vibecheck runs them on a clean copy of the commit and commits a signed record of\n\
what ran beside the code, so anyone can re-check it instead of taking it on\n\
trust. A false pass is the worst outcome.\n\n\
Before you push:\n\n\
1. Commit your change. vibecheck checks commits, not files on disk.\n\
2. If the change makes the code do something new or different, add a claim to\n\
   `claims.toml`: one plain sentence, and a test in its own file that fails on\n\
   the old code and passes on the new (example below).\n\
3. Run `vibecheck`. It runs every check, your new claim's test on the old code\n\
   and the new, and every earlier claim again, and commits its record as a\n\
   `vibecheck: pass for ...` commit (or `fail for`); push it with your change.\n\
   It compares with the first of main, origin/main, origin/HEAD, master and\n\
   origin/master that is not your change, and says which; to name the base\n\
   yourself, run `vibecheck verify --base {base}`.\n\
   If there is truly nothing to show, such as a pure refactor or a docs change,\n\
   say why instead of adding a claim: `vibecheck --nothing-to-show \"<why>\"`.\n\
4. If it fails, `vibecheck explain HEAD` gives one reason per line, and\n\
   `vibecheck logs HEAD <check>` prints a check's log. Fix the code, commit, and\n\
   run it again. A failed run's record stays in history; leave it there.\n\n\
Never:\n\n\
- edit `vibecheck.toml` to make a check pass (say so to a person instead);\n\
- delete or weaken a claim, or its test, to get a pass;\n\
- write or edit anything under `.vibecheck/` by hand.\n\n\
A claim, in {}:\n\n```toml\n{}```\n\n{how}\
Good claims say what a user or caller can observe (\"archiving keeps\n\
collections\"), not how the code does it. The test must check the sentence: a\n\
test that fails on the old code only because it imports something new shows\n\
nothing, and vibecheck prints how the old code failed so a reader can tell.\n{compare}{END}\n",
        e.lang,
        claim_toml(e, "")
    )
}

/// What adopt's section tells agents, each with the words that show a
/// repo's own instructions already say it, and the line adopt adds when
/// they do not. A needle's `&`-separated words must all be on one line,
/// in any case, so a rule is said, not only its file named. `BASE` stands
/// for the branch to compare with.
const TOPICS: [(&str, &[&str], &str); 7] = [
    (
        "how to run vibecheck",
        &["vibecheck verify", "run `vibecheck`"],
        "Before you push, commit your change and run `vibecheck verify --base BASE`;\n  \
push the `vibecheck: pass for ...` commit it adds with your change.",
    ),
    (
        "claims",
        &["claims.toml"],
        "If the change makes the code do something new or different, add a claim to\n  \
`claims.toml`: one plain sentence, and a test in its own file.",
    ),
    (
        "that a claim's test fails on the old code",
        &["old code"],
        "A claim's test must fail on the old code and pass on the new.",
    ),
    (
        "changes with nothing to show",
        &["--nothing-to-show"],
        "If there is truly nothing to show, such as a pure refactor, say why instead:\n  \
`vibecheck --nothing-to-show \"<why>\"`.",
    ),
    (
        "never editing vibecheck.toml",
        &[
            "vibecheck.toml&never",
            "vibecheck.toml&do not",
            "vibecheck.toml&don't",
        ],
        "Never edit `vibecheck.toml` to make a check pass; say so to a person instead.",
    ),
    (
        "never weakening a claim",
        &["weaken"],
        "Never delete or weaken a claim, or its test, to get a pass.",
    ),
    (
        "never editing .vibecheck/",
        &[
            ".vibecheck/&never",
            ".vibecheck/&do not",
            ".vibecheck/&don't",
            ".vibecheck/&by hand",
        ],
        "Never write or edit anything under `.vibecheck/` by hand.",
    ),
];

/// AGENTS.md without adopt's own section.
pub fn outside_section(text: &str) -> String {
    match (text.find(START), text.find(END)) {
        (Some(s), Some(e)) if e > s => format!("{}{}", &text[..s], &text[e + END.len()..]),
        _ => text.to_string(),
    }
}

/// The topics a repo's own agent instructions leave out, or `None` when
/// they say none of them, so adopt's whole section is wanted.
pub fn missing_topics(own: &str) -> Option<Vec<&'static str>> {
    let lines: Vec<String> = own.lines().map(str::to_lowercase).collect();
    let says = |needles: &[&str]| {
        needles
            .iter()
            .any(|n| lines.iter().any(|l| n.split('&').all(|w| l.contains(w))))
    };
    if !TOPICS.iter().any(|(_, n, _)| says(n)) {
        return None;
    }
    Some(
        TOPICS
            .iter()
            .filter(|(_, n, _)| !says(n))
            .map(|(name, _, _)| *name)
            .collect(),
    )
}

/// The section for a repo whose own instructions already cover the rest:
/// only the lines for the topics they leave out.
pub fn short_section(missing: &[&str], base: &str) -> String {
    let lines: String = TOPICS
        .iter()
        .filter(|(name, _, _)| missing.contains(name))
        .map(|(_, _, line)| format!("- {}\n", line.replace("BASE", base)))
        .collect();
    format!(
        "{START}\n## vibecheck: what the instructions above leave out\n\n\
This repo checks changes with [vibecheck](https://github.com/heimann/vibecheck-cli).\n\
Its own instructions cover the rest.\n\n{lines}{END}\n"
    )
}

/// AGENTS.md with the section added at the end, or put in place of the old one.
pub fn upsert(existing: Option<&str>, section: &str) -> Result<String, String> {
    let Some(text) = existing else {
        return Ok(format!("# Agent instructions\n\n{section}"));
    };
    match (text.find(START), text.find(END)) {
        (Some(s), Some(e)) if e > s => Ok(format!(
            "{}{section}{}",
            &text[..s],
            text[e + END.len()..].trim_start_matches('\n')
        )),
        (None, None) => {
            let sep = if text.ends_with("\n\n") {
                ""
            } else if text.ends_with('\n') {
                "\n"
            } else {
                "\n\n"
            };
            Ok(format!("{text}{sep}{section}"))
        }
        _ => Err(
            "AGENTS.md has only one of vibecheck adopt's two section markers; fix it by hand"
                .into(),
        ),
    }
}

/// The workflow that gates merges on vibecheck's evidence instead of
/// running the checks again.
pub fn gate_workflow(main: &str, vibecheck_rev: Option<&str>, claims: bool) -> String {
    let rev_step = match vibecheck_rev {
        Some(r) => format!("echo \"rev={r}\" >> \"$GITHUB_OUTPUT\""),
        None => "echo \"rev=$(git ls-remote https://github.com/heimann/vibecheck-cli refs/heads/main | cut -f1)\" >> \"$GITHUB_OUTPUT\"".into(),
    };
    let claims_step = if claims {
        "\n      # Once claims.toml has a claim, every claim must hold, with evidence for this exact code.\n      - name: Do its claims hold?\n        run: |\n          if grep -q '^\\[\\[claim\\]\\]' claims.toml; then vibecheck gate \"$SHA\"; fi\n        env:\n          SHA: ${{ github.event.pull_request.head.sha || github.sha }}\n"
    } else {
        ""
    };
    format!(
        "{GATE_MARK} It runs no tests. It passes only when a
# vibecheck run that passed, signed by a key in the repository variable
# VIBECHECK_TRUSTED_KEYS, covers this exact code. Require the \"vibecheck\"
# check in branch protection or a ruleset, and for the merge queue.
#
# The code checked is the pull request's own commit, and in a merge queue the
# queue's commit. Without a merge queue, also require branches to be up to
# date before merging, so the code that lands is the code vibecheck ran on.
# In a merge queue, a pull request that is not already on top of main, or a
# group of several, is code nobody ran: it fails here, and the author rebases
# and runs vibecheck again.
name: vibecheck

on:
  pull_request:
  merge_group:
  push:
    branches: [{main}]

permissions:
  contents: read

jobs:
  vibecheck:
    name: vibecheck
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0
          ref: ${{{{ github.event.pull_request.head.sha || github.sha }}}}
      - id: rev
        run: {rev_step}
      - uses: actions/cache@v4
        with:
          path: ~/.cargo/bin/vibecheck
          key: vibecheck-${{{{ runner.os }}}}-${{{{ steps.rev.outputs.rev }}}}
      - name: Install vibecheck
        run: command -v vibecheck || cargo install --quiet --locked --git https://github.com/heimann/vibecheck-cli --rev \"${{{{ steps.rev.outputs.rev }}}}\" vibecheck
      - name: Trust only the keys that sign this repo's runs
        env:
          KEYS: ${{{{ vars.VIBECHECK_TRUSTED_KEYS }}}}
        run: |
          if [ -z \"$KEYS\" ]; then
            echo \"Set the repository variable VIBECHECK_TRUSTED_KEYS to the public keys that sign runs (vibecheck init prints yours).\"
            exit 1
          fi
          mkdir -p ~/.config/vibecheck
          printf '%s\\n' \"$KEYS\" > ~/.config/vibecheck/trusted_keys
      # Exit 0 only for PASSED: a passing run of this exact code whose
      # record checks out here.
      - name: Is this exact code proven?
        run: vibecheck \"$SHA\" --offline
        env:
          SHA: ${{{{ github.event.pull_request.head.sha || github.sha }}}}
{claims_step}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_section_is_added_once_and_replaced_in_place() {
        let s1 = agents_section(&[], "origin/main", None);
        let a = upsert(Some("# Mine\n\nkeep this\n"), &s1).unwrap();
        assert!(a.starts_with("# Mine\n\nkeep this\n\n<!-- vibecheck adopt: start"));
        let s2 = s1.replace("Before you push", "Before you land");
        let b = upsert(Some(&format!("{a}\nafter\n")), &s2).unwrap();
        assert_eq!(b.matches(START).count(), 1);
        assert!(b.contains("Before you land") && !b.contains("Before you push"));
        assert!(
            b.starts_with("# Mine\n\nkeep this\n") && b.ends_with("after\n"),
            "{b}"
        );
        assert!(upsert(Some(START), &s1).is_err());
    }

    #[test]
    fn a_claim_test_runs_the_whole_file_not_a_part() {
        assert_eq!(
            whole_run("cd web && MIX_ENV=test MIX_TEST_PARTITION=2 mix test --partitions 2"),
            "cd web && MIX_ENV=test mix test"
        );
        assert_eq!(
            whole_run("export MIX_TEST_PARTITION=1 && npx jest --shard=1/3 --ci"),
            "npx jest --ci"
        );
    }

    #[test]
    fn own_instructions_get_only_what_they_leave_out() {
        // A file with no vibecheck guidance gets adopt's whole section.
        assert_eq!(missing_topics("# Mine\n\nRun npm test.\n"), None);
        let own = "Add a claim to `claims.toml` whose test fails on the old code.\n\
Then run `vibecheck verify --base origin/main`.\n";
        let missing = missing_topics(own).unwrap();
        assert_eq!(
            missing,
            [
                "changes with nothing to show",
                "never editing vibecheck.toml",
                "never weakening a claim",
                "never editing .vibecheck/"
            ]
        );
        let short = short_section(&missing, "origin/main");
        assert!(short.contains("--nothing-to-show") && !short.contains("claims.toml"));
        assert_eq!(missing_topics(&format!("{own}{short}")), Some(vec![]));
        let with = upsert(Some(own), &short).unwrap();
        assert_eq!(outside_section(&with).trim_end(), own.trim_end());
    }

    #[test]
    fn the_starter_claims_file_parses_with_no_claims() {
        let text = claims_starter(&[]);
        let parsed = vibecheck_core::claims::parse(text.as_bytes()).unwrap();
        assert!(parsed.is_empty());
        for (_, e) in EXAMPLES {
            let example: String = claim_toml(e, "")
                .lines()
                .filter(|l| !l.contains("<the files"))
                .map(|l| format!("{l}\n"))
                .collect();
            let file = format!("version = 0\n{example}");
            assert!(
                vibecheck_core::claims::parse(file.as_bytes()).is_ok(),
                "{file}"
            );
        }
    }
}
