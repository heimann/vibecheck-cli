//! Explicit upper bounds (TigerStyle). Exceeding any of them is an error that
//! stops the run or fails the step, never a silent truncation.

pub const MAX_CONFIG_BYTES: u64 = 64 * 1024;
pub const MAX_DECISIONS_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_DECISION_BYTES: usize = 256 * 1024;
pub const MAX_SETUP_STEPS: usize = 16;
pub const MAX_CHECKS: usize = 64;
pub const MAX_COMMAND_BYTES: usize = 4096;
pub const MAX_ID_BYTES: usize = 64;
pub const MAX_KIND_BYTES: usize = 64;
pub const DEFAULT_TIMEOUT_SECS: u64 = 900;
pub const MAX_TIMEOUT_SECS: u64 = 3600;
/// The whole run: the configured timeouts must add up to at most this, and a
/// step's timeout is cut to what is left of it, so a run ends within it.
pub const MAX_RUN_SECS: u64 = 7200;
/// How many checks may run at once.
pub const MAX_PARALLEL: u64 = 16;
pub const MAX_LOCKS: usize = 8;
pub const MAX_ENV_PASS: usize = 64;
pub const MAX_ENV_VALUE_BYTES: usize = 64 * 1024;
pub const MAX_CACHE_DIRS: usize = 16;
/// Toolchains a run records the version of, and each version line's length.
pub const MAX_TOOLS: usize = 16;
pub const MAX_TOOL_VERSION_BYTES: usize = 200;
/// A check whose log grows past this is killed and fails.
pub const MAX_LOG_BYTES: u64 = 64 * 1024 * 1024;
/// Logs can overshoot `MAX_LOG_BYTES` a little before the kill lands.
pub const MAX_LOG_READ_BYTES: u64 = 2 * MAX_LOG_BYTES;
pub const MAX_CHANGED_PATHS: usize = 10_000;
pub const MAX_PATH_BYTES: usize = 4096;
pub const MAX_BUNDLE_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_JSON_NODES: usize = 1_000_000;
pub const MAX_GIT_OUTPUT_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_TRUSTED_KEYS: usize = 256;
pub const MAX_KEY_FILE_BYTES: u64 = 64 * 1024;
pub const MAX_SESSION_BYTES: usize = 256;
pub const MAX_RUNS_LOG_LINE_BYTES: usize = 32 * 1024;
/// The largest `runs.jsonl` that is published whole.
pub const MAX_RUNS_LOG_BYTES: u64 = 16 * 1024 * 1024;
pub const PUBLISH_TIMEOUT_SECS: u64 = 60;
pub const MAX_CLAIMS_BYTES: u64 = 256 * 1024;
pub const MAX_CLAIMS: usize = 256;
/// Paths and globs one claim may depend on.
pub const MAX_DEPENDS_ON: usize = 64;
/// Test files one promise may list, copied into the base copy.
pub const MAX_PROMISE_FILES: usize = 16;
/// The largest test file copied into the base copy.
pub const MAX_PROMISE_FILE_BYTES: u64 = 4 * 1024 * 1024;
pub const MAX_SAYS_BYTES: usize = 500;
/// The most observations a runtime claim may require.
pub const MAX_MIN_OBSERVATIONS: u64 = 1_000_000_000;
/// Touched files a bundle names per kept claim; the rest are counted.
pub const MAX_TOUCHED_LISTED: usize = 20;
pub const MAX_REASON_BYTES: usize = 500;
/// A failure text shorter than this would match nearly any log.
pub const MIN_FAILS_WITH_BYTES: usize = 6;
pub const MAX_FAILS_WITH_BYTES: usize = 200;
pub const DEFAULT_PROMISE_TIMEOUT_SECS: u64 = 300;
/// Committed bundles `vibecheck promises` reads to find each promise's history.
pub const MAX_BUNDLES_READ: usize = 4096;
/// All new promises' test files together, held in memory to copy.
pub const MAX_PROMISE_COPY_BYTES: u64 = 32 * 1024 * 1024;
/// The old-code log line kept in the bundle as the failure.
pub const MAX_MATCHED_LINE_BYTES: usize = 1000;
/// A ledger receipt (`receipt.json`).
pub const MAX_RECEIPT_BYTES: u64 = 1024 * 1024;
/// An inclusion proof's hashes: enough for a log of 2^64 entries.
pub const MAX_PROOF_HASHES: usize = 64;
/// Ledger log entries a reader rebuilds a root from in one call.
pub const MAX_LOG_ENTRIES: usize = 1 << 20;
pub const MAX_LEDGER_URL_BYTES: usize = 2048;
/// Each request `vibecheck submit` makes to a ledger.
pub const LEDGER_TIMEOUT_SECS: u64 = 60;
/// `credentials.json`, the saved logins.
pub const MAX_CREDENTIALS_BYTES: u64 = 64 * 1024;
/// Servers one `credentials.json` keeps a login for.
pub const MAX_SAVED_LOGINS: usize = 32;
/// Repos a team server may list as ones it re-runs, and each one's length;
/// a longer answer reads as unknown.
pub const MAX_RERUN_REPOS: usize = 256;
pub const MAX_RERUN_REPO_BYTES: usize = 2048;
/// A server token, or a GitHub token sent to exchange for one.
pub const MAX_TOKEN_BYTES: usize = 4096;
/// A GitHub Actions ID token (a JWT).
pub const MAX_ID_TOKEN_BYTES: usize = 16 * 1024;
/// A server's answer to a login request.
pub const MAX_LOGIN_RESPONSE_BYTES: u64 = 64 * 1024;
/// The longest `vibecheck login` waits for the person to sign in.
pub const MAX_LOGIN_WAIT_SECS: u64 = 900;
/// How long one device-login poll asks the server to hold the request.
pub const LOGIN_POLL_SECS: u64 = 20;
/// The longest life `vibecheck token create` asks for.
pub const MAX_TOKEN_DAYS: u64 = 365;
/// The longest `vibecheck submit --wait` waits for the ledger's re-run.
pub const MAX_RERUN_WAIT_SECS: u64 = 3600;
/// Lookups: commits that share one attested tree through proof commits.
pub const MAX_TREE_ALIASES: usize = 16;
/// Lookups: commits in history that wrote one bundle path (one per run).
pub const MAX_RUNS_PER_COMMIT: usize = 64;
/// Lookups: run-log files read from the published runs branch.
pub const MAX_RUNS_FILES: usize = 1024;
/// Branch view and history: commits listed.
pub const MAX_HISTORY_COMMITS: usize = 2000;
/// jj: earlier versions of a change that are looked up.
pub const MAX_EARLIER_VERSIONS: usize = 8;
/// `explain`: lines of each failing log shown.
pub const EXPLAIN_TAIL_LINES: usize = 20;

// Evidence records (`crate::evidence`).
pub const MAX_RECORD_BYTES: u64 = 1024 * 1024;
/// A review lists a log and a patch per mutant, plus its clean run.
pub const MAX_LOGS_PER_RECORD: usize = 2 * MAX_MUTANTS + 1;
pub const MAX_NOT_PROVEN: usize = 64;
pub const MAX_TEXT_BYTES: usize = 4096;
pub const MAX_MUTANTS: usize = 1024;
/// A review mutant's line number. The reviewer reads at most 4 MiB of a
/// source file, so no line it breaks is past this.
pub const MAX_MUTANT_LINE: u64 = 4 * 1024 * 1024;
/// A review's guide (`evidence::Guide`), the reviewer's reading of the
/// change: its summary, its stops, and each stop's title, why and claims.
/// Text bounds count characters (Unicode scalar values), not bytes.
pub const MAX_GUIDE_SUMMARY_CHARS: usize = 400;
pub const MAX_GUIDE_STOPS: usize = 8;
pub const MAX_GUIDE_TITLE_CHARS: usize = 80;
pub const MAX_GUIDE_WHY_CHARS: usize = 600;
pub const MAX_GUIDE_STOP_CLAIMS: usize = 16;
pub const MAX_DIFFERENCES: usize = 100_000;
pub const MAX_SAMPLES: usize = 20;
/// Checks one probe transcript may make.
pub const MAX_PROBE_CHECKS: usize = 1024;
