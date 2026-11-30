//! `vibecheck review --packet`: what a second reader, in a session of its
//! own, needs to judge whether each claim's test checks its sentence. The
//! reader answers in a file passed back with `--reading`.

use vibecheck_core::flow::Stop;
use vibecheck_core::traits::World;

use crate::limits::MAX_PACKET_SOURCE_BYTES;
use crate::plan::{show, Plan};
use crate::work::Scratch;

pub fn render(w: &World, s: &mut Scratch, plan: &Plan) -> Result<String, Stop> {
    let mut out = format!(
        "# Review packet for {}\n\n\
         You are reviewing someone else's change. For each claim below, read the sentence and \
         its test, and judge one thing: if the test passes, does that show the sentence is true? \
         Look for a test that checks something nearby but not the sentence, checks only one case \
         of an \"each\" or \"every\", or would pass with the feature missing. Do not trust the \
         author's comments. Then write a file like this and run \
         `vibecheck review --reading <file> --session <your own session id>`:\n\n\
         ```toml\nversion = 0\n\n[[reading]]\nclaim = \"<id>\"\nmatches = false\n\
         why = \"<one or two sentences>\"\n```\n\n",
        plan.head
    );
    let targets = plan.targets();
    if targets.is_empty() {
        out.push_str(
            "This change adds or rewords no claims and touches no code a claim depends on.\n",
        );
    }
    for c in targets {
        out.push_str(&format!("## {}\n\nSays: {}\n\n", c.id, c.says));
        out.push_str(&format!("Depends on: {}\n\n", c.depends_on.join(", ")));
        let Some(test) = &c.test else {
            out.push_str("No test.\n\n");
            continue;
        };
        out.push_str(&format!("Test command: `{}`\n\n", test.run));
        for f in &test.files {
            let text = show(w, s, &plan.repo, &plan.head, f)?
                .map(|b| String::from_utf8_lossy(&b).into_owned())
                .unwrap_or_else(|| "(missing at this commit)".into());
            let shown = match text.char_indices().nth(MAX_PACKET_SOURCE_BYTES) {
                Some((at, _)) => format!(
                    "{}\n… (cut at {MAX_PACKET_SOURCE_BYTES} characters)",
                    &text[..at]
                ),
                None => text,
            };
            out.push_str(&format!("### {f}\n\n```\n{shown}\n```\n\n"));
        }
    }
    out.push_str("## Files this change touches\n\n");
    for f in &plan.files {
        out.push_str(&format!(
            "- {} (+{} -{})\n",
            f.path,
            f.added.len(),
            f.removed
        ));
    }
    Ok(out)
}
