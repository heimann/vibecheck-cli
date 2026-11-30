//! Findings: what the review found, each with a stable id and how it was
//! resolved. They go in the review report (`vibecheck/review-report/v0`),
//! which people read and the gate does not count. Nothing here can raise a
//! claim's strength; only the evidence records can, by the contract's rule.

use serde::{Deserialize, Serialize};
use vibecheck_core::digest::sha256_hex;

use crate::limits::{MAX_ANSWERS, MAX_ANSWER_BYTES, MAX_REVIEW_TOML_BYTES};

pub const REPORT_SCHEMA: &str = "vibecheck/review-report/v0";
pub const REPORT_FILE: &str = "report.json";
/// Where the author answers findings, at the repo root, committed with the code.
pub const ANSWERS_FILE: &str = "review-answers.toml";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// A deliberate break got past a claim's test.
    WeakTest,
    /// Changed code that no claim with a runnable test depends on. A note,
    /// never blocking: the gate lists it and does not count it.
    UncoveredChange,
    /// Changed code the reviewer could not break or did not get to.
    UnprobedChange,
    /// Breaks whose runs could not be judged either way.
    Unjudged,
    /// A claim this change adds or rewords that has no test to break.
    NoTest,
    /// A claim's test did not pass cleanly at this commit, so no break can be judged.
    BaselineFailed,
    /// A second reader judged that the test does not check the sentence.
    ReadingMismatch,
    /// The reviewer could not show it is a different session from the author.
    SelfReview,
    /// The change edited the test of a claim whose sentence it kept, so the
    /// reviewer gives no "reviewed" from the edited test.
    EditedTest,
    /// That claim's test, as it was at the base, did not pass on the change.
    BaseTestFails,
}

impl Kind {
    /// Blocking findings make `vibecheck review` exit 1 while open.
    pub fn blocking(self) -> bool {
        matches!(
            self,
            Kind::WeakTest
                | Kind::BaselineFailed
                | Kind::ReadingMismatch
                | Kind::SelfReview
                | Kind::BaseTestFails
        )
    }

    fn prefix(self) -> &'static str {
        match self {
            Kind::WeakTest => "weak",
            Kind::UncoveredChange => "uncovered",
            Kind::UnprobedChange => "unprobed",
            Kind::Unjudged => "unjudged",
            Kind::NoTest => "notest",
            Kind::BaselineFailed => "baseline",
            Kind::ReadingMismatch => "reading",
            Kind::SelfReview => "self",
            Kind::EditedTest => "edited",
            Kind::BaseTestFails => "basefail",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Open,
    /// An earlier review found it; this run tried the same break and the
    /// test noticed it. `evidence` points at this run's log.
    Fixed,
    /// The author wrote a reason in `review-answers.toml`. Not shown.
    Explained,
    /// An earlier review found it, but the break can no longer be made: no
    /// line of its file at this commit gives it. Nothing is shown either way.
    Gone,
}

impl Status {
    pub fn plain(self) -> &'static str {
        match self {
            Status::Open => "open",
            Status::Fixed => "fixed (this review's run shows the break is now noticed)",
            Status::Explained => "explained by the author, not shown",
            Status::Gone => "gone (the code it broke is not at this commit), not shown",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Finding {
    pub id: String,
    pub kind: Kind,
    pub status: Status,
    pub blocking: bool,
    /// One plain sentence.
    pub says: String,
    pub claim: Option<String>,
    pub path: Option<String>,
    /// Paths, relative to the report, of logs that back the finding.
    pub evidence: Vec<String>,
    /// The author's reason, quoted, when `explained`.
    pub answer: Option<String>,
    /// The commit whose review first raised it, when an earlier one did.
    pub first_seen: Option<String>,
}

/// A stable id from the parts that identify the finding, never from line
/// numbers, so the same break on a moved line keeps its id.
pub fn finding_id(kind: Kind, parts: &[&str]) -> String {
    let joined = parts.join("\u{0}");
    format!("{}-{}", kind.prefix(), &sha256_hex(joined.as_bytes())[..10])
}

pub fn finding(kind: Kind, id_parts: &[&str], says: String) -> Finding {
    Finding {
        id: finding_id(kind, id_parts),
        kind,
        status: Status::Open,
        blocking: kind.blocking(),
        says,
        claim: None,
        path: None,
        evidence: Vec::new(),
        answer: None,
        first_seen: None,
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAnswers {
    version: i64,
    #[serde(default)]
    answer: Vec<Answer>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    pub finding: String,
    pub because: String,
}

pub fn parse_answers(bytes: &[u8]) -> Result<Vec<Answer>, String> {
    if bytes.len() as u64 > MAX_REVIEW_TOML_BYTES {
        return Err(format!(
            "{ANSWERS_FILE} is larger than {MAX_REVIEW_TOML_BYTES} bytes"
        ));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| format!("{ANSWERS_FILE} is not UTF-8"))?;
    let raw: RawAnswers = toml::from_str(text).map_err(|e| format!("{ANSWERS_FILE}: {e}"))?;
    if raw.version != 0 {
        return Err(format!("{ANSWERS_FILE}: version must be 0"));
    }
    if raw.answer.len() > MAX_ANSWERS {
        return Err(format!("{ANSWERS_FILE}: more than {MAX_ANSWERS} answers"));
    }
    for a in &raw.answer {
        let because = a.because.trim();
        if because.len() < 10 || a.because.len() > MAX_ANSWER_BYTES {
            return Err(format!(
                "{ANSWERS_FILE}: the answer to {} needs a reason of 10 to {MAX_ANSWER_BYTES} bytes",
                a.finding
            ));
        }
    }
    Ok(raw.answer)
}

/// Applies the author's answers. An answer explains an open finding; it can
/// never turn one into `fixed`, and answering a finding that does not exist
/// is reported so a stale answer does not sit there looking meaningful.
pub fn apply_answers(findings: &mut [Finding], answers: &[Answer]) -> Vec<String> {
    let mut unused = Vec::new();
    for a in answers {
        let mut used = false;
        for f in findings.iter_mut().filter(|f| f.id == a.finding) {
            used = true;
            if f.status == Status::Open {
                f.status = Status::Explained;
                f.answer = Some(a.because.trim().to_string());
            }
        }
        if !used {
            unused.push(a.finding.clone());
        }
    }
    unused
}

/// A second reader's judgment of whether a claim's test checks its sentence,
/// given with `--reading`. Self-reported: a match is only a note and never
/// raises anything; a mismatch is a blocking finding.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reading {
    pub claim: String,
    pub matches: bool,
    pub why: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawReadings {
    version: i64,
    #[serde(default)]
    reading: Vec<Reading>,
}

pub fn parse_readings(bytes: &[u8]) -> Result<Vec<Reading>, String> {
    if bytes.len() as u64 > MAX_REVIEW_TOML_BYTES {
        return Err(format!(
            "the reading file is larger than {MAX_REVIEW_TOML_BYTES} bytes"
        ));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "the reading file is not UTF-8")?;
    let raw: RawReadings = toml::from_str(text).map_err(|e| format!("reading file: {e}"))?;
    if raw.version != 0 || raw.reading.len() > MAX_ANSWERS {
        return Err(format!(
            "reading file: version must be 0, at most {MAX_ANSWERS} readings"
        ));
    }
    for r in &raw.reading {
        if r.why.trim().len() < 10 || r.why.len() > MAX_ANSWER_BYTES {
            return Err(format!(
                "reading file: the reading of {} needs a why of 10 to {MAX_ANSWER_BYTES} bytes",
                r.claim
            ));
        }
    }
    Ok(raw.reading)
}

/// A weak-test finding from an earlier review, read from its report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Earlier {
    pub id: String,
    pub commit: String,
    pub says: String,
    pub claim: Option<String>,
    pub path: Option<String>,
}

/// Open weak-test findings from an earlier report's JSON. Earlier reports
/// only carry findings forward; they never count as evidence of anything.
pub fn earlier_findings(report: &serde_json::Value) -> Vec<Earlier> {
    let commit = report["subject"]["commit"].as_str().unwrap_or_default();
    let Some(list) = report["findings"].as_array() else {
        return Vec::new();
    };
    list.iter()
        .filter(|f| f["kind"] == "weak-test" && f["status"] != "fixed" && f["status"] != "gone")
        .filter_map(|f| {
            Some(Earlier {
                id: f["id"].as_str()?.to_string(),
                commit: f["first_seen"].as_str().unwrap_or(commit).to_string(),
                says: f["says"].as_str()?.to_string(),
                claim: f["claim"].as_str().map(str::to_string),
                path: f["path"].as_str().map(str::to_string),
            })
        })
        .collect()
}

/// Merges earlier findings into this run's. One this run raised again keeps
/// its first-seen commit. One this run tried and the test noticed becomes
/// `fixed`, citing `killed[id]`. One whose break `makeable` says can no
/// longer be made at this commit is `gone` and blocks nothing. Any other
/// this run did not re-try stays open.
pub fn carry_forward(
    findings: &mut Vec<Finding>,
    earlier: &[Earlier],
    killed: &dyn Fn(&str) -> Option<String>,
    makeable: &dyn Fn(&Earlier) -> bool,
) {
    for e in earlier {
        if let Some(f) = findings.iter_mut().find(|f| f.id == e.id) {
            if f.first_seen.is_none() {
                f.first_seen = Some(e.commit.clone());
            }
            continue;
        }
        let (status, evidence, says) = match killed(&e.id) {
            Some(log) => (Status::Fixed, vec![log], e.says.clone()),
            None if !makeable(e) => (
                Status::Gone,
                Vec::new(),
                format!(
                    "{} (gone: no line of that file at this commit gives that break)",
                    e.says
                ),
            ),
            None => (
                Status::Open,
                Vec::new(),
                format!(
                    "{} (not re-checked: this review did not try that break again)",
                    e.says
                ),
            ),
        };
        findings.push(Finding {
            id: e.id.clone(),
            kind: Kind::WeakTest,
            status,
            blocking: status != Status::Gone,
            says,
            claim: e.claim.clone(),
            path: e.path.clone(),
            evidence,
            answer: None,
            first_seen: Some(e.commit.clone()),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_ignore_line_numbers_and_answers_only_explain() {
        let a = finding_id(Kind::WeakTest, &["claim", "src/a.rs", "x < y", "x >= y"]);
        assert_eq!(
            a,
            finding_id(Kind::WeakTest, &["claim", "src/a.rs", "x < y", "x >= y"])
        );
        assert!(a.starts_with("weak-"));
        let mut fs = vec![finding(Kind::WeakTest, &["c"], "s".into())];
        let id = fs[0].id.clone();
        let answers = parse_answers(
            format!("version = 0\n[[answer]]\nfinding = \"{id}\"\nbecause = \"equivalent mutant: both branches return 0\"\n[[answer]]\nfinding = \"weak-nothere\"\nbecause = \"left over from before\"\n").as_bytes(),
        )
        .unwrap();
        let unused = apply_answers(&mut fs, &answers);
        assert_eq!(fs[0].status, Status::Explained);
        assert_eq!(unused, vec!["weak-nothere".to_string()]);
        assert!(
            parse_answers(b"version = 0\n[[answer]]\nfinding = \"x\"\nbecause = \"ok\"\n").is_err()
        );
    }

    #[test]
    fn earlier_findings_become_fixed_only_with_a_kill_from_this_run() {
        let report = serde_json::json!({
            "subject": {"commit": "c1"},
            "findings": [
                {"id": "weak-a", "kind": "weak-test", "status": "open", "says": "A got past", "claim": "k", "path": "a.rs"},
                {"id": "weak-b", "kind": "weak-test", "status": "explained", "says": "B got past"},
                {"id": "uncovered-c", "kind": "uncovered-change", "status": "open", "says": "C"}
            ]
        });
        let earlier = earlier_findings(&report);
        assert_eq!(earlier.len(), 2);
        let mut now = Vec::new();
        carry_forward(
            &mut now,
            &earlier,
            &|id| (id == "weak-a").then(|| "log".to_string()),
            &|_| true,
        );
        assert_eq!(now[0].status, Status::Fixed);
        assert_eq!(now[0].evidence, vec!["log"]);
        assert_eq!(now[1].status, Status::Open);
        assert!(now[1].says.contains("not re-checked"));
        assert_eq!(now[1].first_seen.as_deref(), Some("c1"));
    }
}
