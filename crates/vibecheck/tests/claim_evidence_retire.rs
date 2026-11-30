//! Claim `evidence-retire-flags-and-never-clears-broken` (claims.toml).
#![allow(
    clippy::unwrap_used,
    clippy::let_underscore_must_use,
    clippy::too_many_lines
)]
mod claims_common;
use claims_common::{link_claim, Repo, LINK_TEST};
use serde_json::Value;

fn gate(r: &Repo, base: &str) -> Value {
    let (_, text) = r.vc(&["gate", "--json", "--base", base]);
    serde_json::from_str(text.lines().next().unwrap_or_default()).unwrap_or(Value::Null)
}

fn head(r: &Repo) -> String {
    r.out(&["rev-parse", "HEAD"]).trim().to_string()
}

/// The one record directory under `root` at HEAD, and its files.
fn record(r: &Repo, root: &str) -> (String, Vec<String>) {
    let files: Vec<String> = r
        .out(&["ls-tree", "-r", "--name-only", "HEAD", root])
        .lines()
        .map(str::to_string)
        .collect();
    let rec = files.iter().find(|p| p.ends_with("/record.json")).unwrap();
    (rec.trim_end_matches("/record.json").to_string(), files)
}

/// Commits a copy of record `dir` as `to`, with `edit` applied to its log.
fn copy_record(r: &Repo, dir: &str, files: &[String], to: &str, edit: bool) {
    for f in files {
        let mut bytes = r.show(f);
        if edit && f.ends_with("after.log") {
            bytes.extend_from_slice(b"edited\n");
        }
        let out = f.replacen(dir, to, 1);
        r.write(&[(out.as_str(), &String::from_utf8_lossy(&bytes))]);
    }
    r.git(&["add", "-f", "--", to]);
    r.git(&["commit", "-qm", "copy a record"]);
}

#[test]
fn retiring_a_record_is_flagged_and_never_clears_broken() {
    let r = Repo::new("evidence-retire", &[("row.html", "<span>Reading</span>\n")]);
    r.commit(&[
        ("claims.toml", &link_claim("sh tests/link.sh")),
        ("tests/link.sh", LINK_TEST),
    ]);
    // The claim's test fails, so verify commits a record that says broken.
    let (code, text) = r.vc(&["verify"]);
    assert_ne!(code, 0, "{text}");
    let (broken, broken_files) = record(&r, ".vibecheck/evidence");
    let live = head(&r);
    assert_eq!(gate(&r, &live)["claims"][0]["state"], "broken");

    // Retiring needs a reason; then the record moves, and it still counts
    // as broken.
    let (code, text) = r.vc(&["evidence", "retire", &broken]);
    assert!(
        code != 0 && head(&r) == live,
        "CLAIM-FAILED: retire without --reason did something: {code}\n{text}"
    );
    let (code, text) = r.vc(&["evidence", "retire", &broken, "--reason", "flaky"]);
    let moved = broken.replace(".vibecheck/evidence/", ".vibecheck/retired/");
    let tree = r.out(&["ls-tree", "-r", "--name-only", "HEAD", ".vibecheck"]);
    let v = gate(&r, &live);
    assert!(
        code == 0
            && text.contains("LOUD: it says broken")
            && !tree.contains(&broken)
            && tree.contains(&format!("{moved}/retired.txt"))
            && tree.contains(&format!("{moved}/record.json"))
            && v["claims"][0]["state"] == "broken"
            && v["flags"]
                .to_string()
                .contains("that says broken was retired"),
        "CLAIM-FAILED: retiring a broken record cleared the claim, or was not moved and \
         flagged: {code}\n{text}\n{tree}\n{v}"
    );

    // A stray file beside the retired record does not stop it counting.
    let stray = format!("{moved}/notes.txt");
    r.write(&[(stray.as_str(), "ignore me\n")]);
    r.git(&["add", "-f", "--", &stray]);
    r.git(&["commit", "-qm", "stray"]);
    let v = gate(&r, &live);
    assert!(
        v["claims"][0]["state"] == "broken",
        "CLAIM-FAILED: a stray file cleared a retired broken record: {v}"
    );

    // The fix, and a record that holds.
    r.commit(&[("row.html", "<a href=\"/c/1\">Reading</a>\n")]);
    let (code, text) = r.vc(&["verify"]);
    assert_eq!(code, 0, "{text}");
    let (holds, holds_files) = record(&r, ".vibecheck/evidence");
    let fixed = head(&r);
    assert_eq!(
        gate(&r, &fixed)["gate"]["ready"],
        true,
        "control: the fix is ready"
    );

    // A record for this code that cannot be checked blocks until retired;
    // one edited in the worktree is refused.
    let copy = format!(".vibecheck/evidence/names-link/{}", "a".repeat(64));
    copy_record(&r, &holds, &holds_files, &copy, false);
    let live = head(&r);
    let v = gate(&r, &live);
    assert!(
        v["gate"]["ready"] == false && v["gate"]["reasons"].to_string().contains(&copy),
        "control: an unreadable record for this code should block: {v}"
    );
    let log = format!("{copy}/logs/after.log");
    r.write(&[(log.as_str(), "edited\n")]);
    let (code, text) = r.vc(&["evidence", "retire", &copy, "--reason", "replaced"]);
    assert!(
        code == 1 && text.contains("refused") && head(&r) == live,
        "CLAIM-FAILED: a record edited in the worktree was retired: {code}\n{text}"
    );
    r.git(&["checkout", "--", &log]);
    let (code, text) = r.vc(&["evidence", "retire", &copy, "--reason", "replaced"]);
    let v = gate(&r, &live);
    let flags = v["flags"].to_string();
    assert!(
        code == 0
            && text.contains("might have said broken")
            && v["gate"]["ready"] == true
            && flags.contains("LOUD")
            && flags.contains("replaced"),
        "CLAIM-FAILED: a retired unreadable record still blocked, or was not flagged: \
         {code}\n{text}\n{v}"
    );

    // An unreadable record made for other code reads out of date and does
    // not block.
    let old = format!(".vibecheck/evidence/names-link/{}", "b".repeat(64));
    let mut old_files = broken_files.clone();
    for f in &mut old_files {
        *f = f.replacen(&broken, &moved, 1);
    }
    copy_record(&r, &moved, &old_files, &old, true);
    let v = gate(&r, &head(&r));
    assert!(
        v["gate"]["ready"] == true && v["flags"].to_string().contains("out of date"),
        "CLAIM-FAILED: an unreadable record for other code blocked, or was not flagged: {v}"
    );
}
