//! Re-derives a `runtime` evidence record from the app's signed files kept
//! as its logs, for `vibecheck evidence add` and any second reader. A record
//! is accepted only if every source is signed by a key the runtime claims
//! list for its environment and the counts and outcome follow from them.

use serde_json::Value;

use crate::claims::ClaimsFile;
use crate::evidence::{self, Observation};
use crate::judge::{judge_where, Standing};

/// `logs` maps each `logs[].path` of the record to its bytes. `claims` must
/// be the runtime claims at the record's `subject.commit`.
pub fn check_record(
    record: &Value,
    logs: &[(String, Vec<u8>)],
    claims: &ClaimsFile,
) -> Result<(), String> {
    let field = |path: &[&str]| -> Result<&Value, String> {
        path.iter()
            .try_fold(record, |v, k| v.get(*k))
            .ok_or_else(|| format!("record has no {}", path.join(".")))
    };
    let text = |path: &[&str]| -> Result<String, String> {
        field(path)?
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| format!("{} is not text", path.join(".")))
    };
    if text(&["kind"])? != "runtime" {
        return Err("not a runtime record".into());
    }
    let id = text(&["claim", "id"])?;
    let says = text(&["claim", "says"])?;
    let env = text(&["body", "environment"])?;
    let commit = text(&["body", "deployed_commit"])?;
    if text(&["subject", "commit"])? != commit {
        return Err("deployed_commit differs from subject.commit".into());
    }
    let claim = claims
        .claims
        .iter()
        .find(|c| c.id == id)
        .ok_or("claim not in runtime claims")?;
    if claim.says != says {
        return Err("record words the claim differently".into());
    }
    let files = signed_sources(record, logs, claims)?;
    let include = |o: &Observation| o.environment == env && o.release == commit && !o.source_dirty;
    let report = judge_where(claims, &files, &include);
    if !report.problems.is_empty() {
        return Err(report.problems.join("; "));
    }
    let result = report
        .claims
        .iter()
        .find(|c| c.id == id)
        .ok_or("claim vanished")?;
    let seen = result
        .environments
        .get(&env)
        .ok_or("sources hold nothing for this commit")?;
    let outcome = match result.standing {
        Standing::Holding => "holds",
        Standing::Contradicted => "broken",
        Standing::NotEnough => "inconclusive",
        Standing::NotObserved => return Err("sources hold nothing for this claim".into()),
    };
    let expect = [
        (&["outcome"][..], Value::from(outcome)),
        (&["body", "observations"], Value::from(seen.checked)),
        (&["body", "violations"], Value::from(seen.violated)),
        (
            &["body", "observed_as_worded"],
            Value::from(seen.checked_as_worded),
        ),
        (&["body", "min_observations"], Value::from(claim.min_checks)),
    ];
    for (path, want) in expect {
        if *field(path)? != want {
            return Err(format!(
                "{} is {}, but the sources give {want}",
                path.join("."),
                field(path)?
            ));
        }
    }
    Ok(())
}

/// Each source log, checked against the key the runtime claims list.
fn signed_sources(
    record: &Value,
    logs: &[(String, Vec<u8>)],
    claims: &ClaimsFile,
) -> Result<Vec<(String, Vec<u8>)>, String> {
    let sources = record
        .get("body")
        .and_then(|b| b.get("sources"))
        .and_then(Value::as_array)
        .ok_or("body.sources is not a list")?;
    let mut files = Vec::new();
    for s in sources {
        let path = s
            .get("log_path")
            .and_then(Value::as_str)
            .ok_or("source without log_path")?;
        let (_, bytes) = logs
            .iter()
            .find(|(p, _)| p == path)
            .ok_or_else(|| format!("log {path} missing"))?;
        let v = evidence::verify(claims, bytes).map_err(|e| format!("{path}: {e}"))?;
        if s.get("key_id").and_then(Value::as_str) != Some(v.key_id.as_str()) {
            return Err(format!(
                "{path}: signed by a different key than the record says"
            ));
        }
        files.push((path.to_string(), bytes.clone()));
    }
    Ok(files)
}
