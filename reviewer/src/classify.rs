//! What one run of a claim's test with a break in place shows. The rule lives
//! in `vibecheck_core::verdict`, so the checker that reads a review record
//! recomputes each break's result the same way the reviewer labelled it.

pub use vibecheck_core::evidence::MutantResult as RunVerdict;
pub use vibecheck_core::verdict::{clean_run_usable, names_a_failure, verdict, Ended};
