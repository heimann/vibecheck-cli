//! The two effect traits. The gate shell implements them with git and the
//! gate's state directory; the simulator implements them in memory.

pub type Fallible<T> = Result<T, String>;

/// One file in a git tree: the core's type, so dependency hashes agree.
pub use vibecheck_core::claims::TreeEntry as Entry;

/// Read-only access to the repository being gated.
pub trait Repo {
    /// The commit `rev` names, or `None` if it names none.
    fn resolve(&self, rev: &str) -> Fallible<Option<String>>;
    /// Every file in the tree of `rev` (a commit or tree id), recursively,
    /// sorted by path, `.vibecheck/` included.
    fn files(&self, rev: &str) -> Fallible<Vec<Entry>>;
    /// A blob's bytes, failing if it is larger than `max_bytes`.
    fn blob(&self, oid: &str, max_bytes: u64) -> Fallible<Vec<u8>>;
    /// The tree of `rev` without its top-level `.vibecheck` entry: the tree
    /// bundles and evidence attest.
    fn attested_tree(&self, rev: &str) -> Fallible<String>;
    /// True if `ancestor` is `descendant` or one of its ancestors.
    fn is_ancestor(&self, ancestor: &str, descendant: &str) -> Fallible<bool>;
}

/// The gate's own state: its policy, what is live, its log, and the evidence
/// it was handed outside the repo. It lives where the authoring agent cannot
/// write. Names are relative paths with `/`. The caller holds the state lock
/// for the whole of any flow that writes.
pub trait Store {
    fn read(&self, name: &str, max_bytes: u64) -> Fallible<Option<Vec<u8>>>;
    fn write_atomic(&self, name: &str, bytes: &[u8]) -> Fallible<()>;
    /// Appends one line and makes it durable.
    fn append_line(&self, name: &str, line: &str) -> Fallible<()>;
    /// Names directly inside `dir`, sorted; empty if it does not exist.
    fn list(&self, dir: &str) -> Fallible<Vec<String>>;
}
