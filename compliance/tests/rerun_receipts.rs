//! The pack's offline checker reads ledger re-run receipts: it confirms the
//! ledger's real "agrees" and "disagrees" receipts, and refuses a receipt
//! that lists `re_ran` for a re-run that disagreed. Needs python3.

#![allow(clippy::unwrap_used, clippy::expect_used)]
use std::path::Path;
use std::process::Command;

const SCRIPT: &str = r#"
import base64, hashlib, json, sys
sys.path.insert(0, sys.argv[1])
import verify as V
d = sys.argv[2]
def load(n): return open(d + n + ".receipt.json", "rb").read(), open(d + n + ".json", "rb").read()
try:
    for name, want in (("rerun-agrees", ("agrees", True)), ("rerun-forged", ("disagrees", False))):
        _, checked, rerun = V.check_receipt(*load(name))
        assert (rerun["outcome"], "re_ran" in checked) == want, name
    # Claiming re_ran for the forged run must fail before the signature is even reached.
    r, doc = load("rerun-forged")
    e = json.loads(r)["entry"]
    e["not_checked"].remove("re_ran"); e["ledger_checked"].append("re_ran")
    try:
        V.check_rerun(e, json.loads(doc)); print("CLAIM-FAILED: re_ran accepted for a disagreeing re-run")
    except V.Failure:
        print("ok")
except Exception as x:
    print("CLAIM-FAILED:", type(x).__name__, x)
"#;

#[test]
fn verify_py_reads_rerun_receipts() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let out = Command::new("python3")
        .arg("-I")
        .arg("-c")
        .arg(SCRIPT)
        .arg(root.join("verify"))
        .arg(root.join("../crates/vibecheck-core/testdata/receipt/"))
        .output()
        .expect("python3 is needed to run the offline checker");
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert_eq!(text.trim(), "ok", "{text}");
}
