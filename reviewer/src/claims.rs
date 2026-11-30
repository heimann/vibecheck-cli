//! Claims come from the core's reader, so the reviewer hashes them exactly as
//! `verify` and the claim graph do.

pub use vibecheck_core::claims::*;

/// Whether a claim depends on `path`, by its `depends_on` patterns.
pub fn covers(claim: &Claim, path: &str) -> bool {
    claim
        .depends_on
        .iter()
        .any(|d| d == "**" || path_matches(d, path))
}

/// Whether the reviewer may break `path` for this claim: the claim depends
/// on it, and `[claim.review] mutate`, when present, lists it too. That table
/// is part of the claim's definition, so narrowing it is flagged for a person.
pub fn may_break(claim: &Claim, path: &str) -> bool {
    let listed = claim
        .review
        .as_ref()
        .is_none_or(|r| r.mutate.iter().any(|m| path_matches(m, path)));
    covers(claim, path) && listed
}
