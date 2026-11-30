//! Claim `strengthened-test-shown-from-its-bundle` (claims.toml). Kept in its
//! own file so vibecheck can copy it onto the old code and see it fail there.
#![allow(clippy::unwrap_used, clippy::expect_used)]
mod claims_common;
use claims_common::{link_claim, Repo, LINK_TEST};

/// Edits the merged bundle's directory, given the repo and that directory.
type Spoil<'a> = &'a dyn Fn(&Repo, &std::path::Path);

/// The link test, stronger: the link must go to collection 1.
const STRONGER: &str =
    "grep -q 'href=\"/c/1\"' row.html || { echo 'AssertionError: no link to /c/1'; exit 1; }\n";

/// names-link, requiring shown, added and merged, with its evidence records
/// taken out, as for a claim shown before verify wrote records: only the
/// bundle that showed it is left. `spoil` then edits that bundle's
/// directory on main. Returns the repo on branch `next`.
fn merged(name: &str, spoil: Spoil) -> Repo {
    let r = Repo::new(name, &[("row.html", "<span>Reading</span>\n")]);
    let claim = link_claim("sh tests/link.sh").replace(
        "[claim.test]",
        "depends_on = [\"row.html\"]\nrequired_strength = \"shown\"\n[claim.test]",
    );
    r.commit(&[
        ("row.html", "<a href=\"/c/1\">Reading</a>\n"),
        ("claims.toml", &claim),
        ("tests/link.sh", LINK_TEST),
    ]);
    let (code, text) = r.vc(&["verify"]);
    assert_eq!(code, 0, "{text}");
    r.git(&["checkout", "-q", "main"]);
    r.git(&["merge", "-q", "--ff-only", "feature"]);
    r.git(&["rm", "-rq", ".vibecheck/evidence"]);
    let bundles = r.out(&["ls-files", ".vibecheck/out"]);
    let bundle = bundles
        .lines()
        .find(|f| f.ends_with("attestation.json"))
        .expect("verify committed its bundle");
    let dir = std::path::Path::new(bundle).parent().unwrap();
    spoil(&r, dir);
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "an older era"]);
    r.git(&["checkout", "-qb", "next"]);
    r
}

fn strengthen(r: &Repo) -> (i32, String) {
    r.commit(&[("tests/link.sh", STRONGER)]);
    r.vc(&["verify", "--nothing-to-show", "stronger test"])
}

#[test]
fn a_claim_shown_only_in_its_bundle_is_shown_again_by_a_stronger_test() {
    let r = merged("bundle-origin", &|_, _| {});
    let (code, text) = strengthen(&r);
    assert!(
        code == 0 && text.contains("SHOWN AGAIN") && text.contains("before the behavior"),
        "CLAIM-FAILED: a claim shown only in its bundle was not shown again: {code}\n{text}"
    );
}

#[test]
fn a_bundle_that_does_not_check_out_or_match_shows_nothing() {
    let edit = |r: &Repo, path: &str| {
        let mut text = r.read(path);
        text.insert(text.len() - 1, ' ');
        r.write(&[(path, &text)]);
    };
    // The claim as main has it now differs from the one the bundle showed.
    let reword = |r: &Repo, from: &str, to: &str| {
        let text = r.read("claims.toml");
        assert!(text.contains(from), "claims.toml has no {from:?}");
        r.write(&[("claims.toml", &text.replacen(from, to, 1))]);
    };
    let spoils: [(&str, Spoil); 5] = [
        ("an edited bundle", &|r, d| {
            edit(r, &format!("{}/attestation.json", d.display()));
        }),
        ("an edited old-code log", &|r, d| {
            let logs = r.out(&["ls-files", &d.display().to_string()]);
            let log = logs
                .lines()
                .find(|f| f.contains("before") && f.ends_with(".log"))
                .expect("the bundle keeps its old-code log");
            edit(r, log);
        }),
        ("a bundle for an earlier wording of the claim", &|r, _| {
            reword(r, "says = \"", "says = \"Still: ");
        }),
        ("a bundle for another test command", &|r, _| {
            reword(r, "sh tests/link.sh", "sh ./tests/link.sh");
        }),
        ("no bundle", &|r, d| {
            r.git(&["rm", "-rq", &d.display().to_string()]);
        }),
    ];
    for (i, (what, spoil)) in spoils.iter().enumerate() {
        let r = merged(&format!("bundle-spoiled-{i}"), *spoil);
        let (code, text) = strengthen(&r);
        assert!(
            code == 0 && !text.contains("SHOWN AGAIN"),
            "CLAIM-FAILED: {what} still showed the claim again: {code}\n{text}"
        );
    }
}
