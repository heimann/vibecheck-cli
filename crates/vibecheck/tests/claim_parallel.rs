//! Claim `claim-tests-run-side-by-side` (claims.toml).
#![allow(clippy::unwrap_used, clippy::let_underscore_must_use)]
mod claims_common;
use claims_common::Repo;

/// Four kept claims whose tests can tell how they ran: a and b each wait for
/// the other's mark, so they pass only side by side; x and y share a lock by
/// their test files, and each fails if the other is running.
#[test]
fn claim_tests_run_together_but_never_two_sharing_a_lock() {
    let r = Repo::new("parallel-claims", &[("b.txt", "b\n")]);
    let marks = std::env::temp_dir().join(format!("vibecheck-claim-marks-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&marks);
    std::fs::create_dir_all(&marks).unwrap();
    let m = marks.display();
    let wait_for = |me: &str, other: &str| {
        format!("touch {m}/{me}; for i in $(seq 100); do [ -e {m}/{other} ] && exit 0; sleep 0.1; done; echo CLAIM-FAILED; exit 1\n")
    };
    let alone = |me: &str, other: &str| {
        format!(
            "touch {m}/in-{me}; sleep 1; [ ! -e {m}/in-{other} ]; r=$?; rm {m}/in-{me}; exit $r\n"
        )
    };
    let claim = |id: &str, file: &str| {
        format!(
            "[[claim]]\nid = \"{id}\"\nsays = \"{id} holds.\"\nrequired_strength = \"shown\"\n\
             [claim.test]\nrun = \"sh {file}\"\nfiles = [\"{file}\"]\nfails_with = \"CLAIM-FAILED\"\n"
        )
    };
    let claims = format!(
        "version = 0\n{}{}{}{}",
        claim("a", "tests/a.sh"),
        claim("b", "tests/b.sh"),
        claim("x", "locked/x.sh"),
        claim("y", "locked/y.sh")
    );
    let config = "version = 0\n[env]\npass = [\"PATH\"]\n[[check]]\nid = \"ok\"\n\
                  kind = \"test\"\nrun = \"echo ok\"\nrequired = true\n\
                  [claims]\nparallel = 4\nlocks = [{ lock = \"db\", files = [\"locked/**\"] }]\n";
    r.git(&["checkout", "-q", "main"]);
    r.commit(&[
        ("vibecheck.toml", config),
        ("claims.toml", &claims),
        ("tests/a.sh", &wait_for("a", "b")),
        ("tests/b.sh", &wait_for("b", "a")),
        ("locked/x.sh", &alone("x", "y")),
        ("locked/y.sh", &alone("y", "x")),
    ]);
    r.git(&["checkout", "-q", "feature"]);
    r.git(&["merge", "-q", "--ff-only", "main"]);
    r.commit(&[("a.txt", "b\n")]);
    let (code, text) = r.vc(&["verify", "--base", "main", "--nothing-to-show", "a typo"]);
    let _ = std::fs::remove_dir_all(&marks);
    assert!(
        code == 0,
        "CLAIM-FAILED: claim tests did not run side by side, or two sharing a lock overlapped (exit {code}):\n{text}"
    );
    let head = r.out(&["rev-parse", "HEAD^"]);
    let bundle = r.read(&format!(".vibecheck/out/{}/attestation.json", head.trim()));
    let order: Vec<Option<usize>> = ["a", "b", "x", "y"]
        .iter()
        .map(|id| bundle.find(&format!("logs/claims/after/{id}.log")))
        .collect();
    assert!(
        order.iter().all(Option::is_some) && order.windows(2).all(|w| w[0] < w[1]),
        "CLAIM-FAILED: the bundle does not list the claim tests in claims.toml order:\n{bundle}"
    );
    let dir = format!(".vibecheck/out/{}", head.trim());
    let (valid, out) = r.vc(&["validate", &dir]);
    assert_eq!(
        valid, 0,
        "CLAIM-FAILED: the bundle does not validate:\n{out}"
    );
}
