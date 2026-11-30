//! Claims as the vibecheck core defines them. The gate never parses or
//! hashes a claim its own way: if it did, its `claim_sha256` or
//! `deps_sha256` could drift from the core's, and real evidence would never
//! match. This module only adds what the gate needs on top.

pub use vibecheck_core::claims::{deps_sha256, path_matches, Claim, CLAIMS_FILE};

use crate::traits::Entry;

/// A claim with its identity computed once.
#[derive(Clone, Debug)]
pub struct Defined {
    pub def: Claim,
    pub claim_sha256: String,
}

impl Defined {
    pub fn id(&self) -> &str {
        &self.def.id
    }

    /// Whether the claim depends on this tracked path, exactly as the
    /// core's `deps_sha256` decides it.
    pub fn covers(&self, path: &str) -> bool {
        !path.starts_with(".vibecheck/")
            && (self
                .def
                .depends_on
                .iter()
                .any(|d| d == "**" || path_matches(d, path))
                || self.def.files().iter().any(|f| f == path))
    }

    pub fn deps_sha256(&self, files: &[Entry]) -> String {
        deps_sha256(&self.def, files)
    }
}

/// Parses `claims.toml` with the core's parser and checks what the gate
/// relies on: every `needs` names another claim here.
pub fn parse(bytes: &[u8]) -> Result<Vec<Defined>, String> {
    let claims = vibecheck_core::claims::parse(bytes)?;
    let mut out = Vec::with_capacity(claims.len());
    for c in &claims {
        for n in &c.needs {
            if n == &c.id || !claims.iter().any(|o| &o.id == n) {
                return Err(format!(
                    "{CLAIMS_FILE}: claim {} needs {n:?}, which is not another claim here",
                    c.id
                ));
            }
        }
        out.push(Defined {
            claim_sha256: c.sha256()?,
            def: c.clone(),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: &str = "version = 0\n[[claim]]\nid = \"links\"\nsays = \"Each name links.\"\ndepends_on = [\"src/row.ts\"]\n[claim.test]\nrun = \"node --test t.js\"\nfiles = [\"t.js\"]\nfails_with = \"AssertionError\"\n";

    #[test]
    fn coverage_agrees_with_the_core_dependency_hash() {
        let c = &parse(ONE.as_bytes()).unwrap()[0];
        let e = |p: &str, o: &str| Entry {
            mode: "100644".into(),
            oid: o.repeat(40),
            path: p.into(),
        };
        let files = vec![e("other.ts", "3"), e("src/row.ts", "1"), e("t.js", "2")];
        // Changing a file the claim covers changes its hash; any other does not.
        for (i, f) in files.iter().enumerate() {
            let mut changed = files.clone();
            changed[i].oid = "9".repeat(40);
            let moved = c.deps_sha256(&files) != c.deps_sha256(&changed);
            assert_eq!(moved, c.covers(&f.path), "{}", f.path);
        }
        let bad = ONE.replace("[claim.test]", "needs = [\"nope\"]\n[claim.test]");
        assert!(parse(bad.as_bytes()).is_err());
    }
}
