//! Claim `screens-never-say-ready-after-a-run` (claims.toml).
use vibecheck_core::screen::{screen, Style};

#[test]
fn a_framed_failed_run_never_says_ready() {
    let text = "vibecheck: FAILED\n  tests  exit 1\n";
    for style in [Style::Mono, Style::Ansi16, Style::TrueColor] {
        let out = screen(style, "VIBECHECK", text);
        assert!(
            !out.contains("READY") && out.contains("FAILED"),
            "CLAIM-FAILED: a framed failed run printed:\n{out}"
        );
    }
}
