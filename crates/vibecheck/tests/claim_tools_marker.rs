//! Claim `old-path-tool-versions-are-not-given-out` (claims.toml). Kept in
//! its own file so vibecheck can copy it onto the old code and see it fail
//! there.

#![allow(clippy::unwrap_used)]
use vibecheck_core::bundle::Environment;

fn environment(tools: &str) -> String {
    format!(
        "{{\"caches_shared\":[],\"clean_worktree\":true,\"config_sha256\":\"{}\",\"dirty\":false,\
         \"env_passed\":[\"PATH\"],\"platform\":\"linux-x86_64\",\"vibecheck_version\":\"0.1.0\"{tools}}}",
        "0".repeat(64)
    )
}

/// Records written with `tools` held, from 47e550f2 up to 74f3282a, what
/// vibecheck's own PATH gave, which can differ from what the checks ran. Such a record still
/// reads, but gives out no versions; one with `tools_ran`, the versions seen
/// in the checks, gives them, and a new record is written that way only.
#[test]
fn versions_from_vibechecks_own_path_are_read_but_never_given_out() {
    let old: Result<Environment, _> =
        serde_json::from_str(&environment(",\"tools\":{\"elixir\":\"Elixir 1.20.5\"}"));
    let old = old.unwrap_or_else(|e| {
        panic!("CLAIM-FAILED: a record from the PATH window no longer reads: {e}")
    });
    assert!(
        old.tools.is_empty(),
        "CLAIM-FAILED: versions from vibecheck's own PATH are given out as the run's: {:?}",
        old.tools
    );

    let new: Result<Environment, _> = serde_json::from_str(&environment(
        ",\"tools_ran\":{\"elixir\":\"Elixir 1.20.4\"}",
    ));
    let new = new.unwrap_or_else(|e| {
        panic!("CLAIM-FAILED: a record of versions seen in the checks does not read: {e}")
    });
    assert!(
        new.tools.get("elixir").map(String::as_str) == Some("Elixir 1.20.4"),
        "CLAIM-FAILED: versions seen in the checks are not given out: {:?}",
        new.tools
    );
    let written = serde_json::to_string(&new).unwrap();
    assert!(
        written.contains("\"tools_ran\"") && !written.contains("\"tools\""),
        "CLAIM-FAILED: a new record is not written as tools_ran only: {written}"
    );
}
