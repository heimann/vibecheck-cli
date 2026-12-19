//! `vibecheck`: parses arguments, builds the real implementations of the four
//! traits, runs one command from the core, and exits with its code.

mod adopt_host;
mod card_cmd;
mod claims_cmd;
mod decisions;
mod login_cmd;
mod os;

use std::io::Write as _;
use std::path::PathBuf;

use vibecheck_core::claims::CLAIMS_FILE;
use vibecheck_core::flow::claim_view::CoversArgs;
use vibecheck_core::flow::evidence_add::AddArgs;
use vibecheck_core::flow::evidence_retire::RetireArgs;
use vibecheck_core::flow::lookup::{CheckArgs, HistoryArgs, LogsArgs, LookupArgs};
use vibecheck_core::flow::show::ShowArgs;
use vibecheck_core::flow::submit::SubmitArgs;
use vibecheck_core::flow::validate::ValidateArgs;
use vibecheck_core::flow::verify::VerifyArgs;
use vibecheck_core::flow::{self, Exit, EXIT_USAGE};
use vibecheck_core::limits::MAX_HISTORY_COMMITS;
use vibecheck_core::screen::Style;
use vibecheck_core::traits::World;

/// What `vibecheck help` prints: the commands a new user needs first.
const HELP: &str = "vibecheck runs your repo's checks on a clean copy of each commit and commits a signed record of what passed.

  vibecheck                       check the commit you're on
  vibecheck adopt                 set up vibecheck from your CI
  vibecheck <commit>              did this commit pass?
  vibecheck explain <commit>      why it passed or failed
  vibecheck logs <commit> <check> one check's log
  vibecheck history               every commit on main and whether it passed
  vibecheck decisions             local requests and assumptions by commit
  vibecheck card                  this change's promises, how each was attacked, what isn't shown
  vibecheck claims                every claim and whether it holds
  vibecheck gate                  is this change ready to ship?
  vibecheck login                 sign in to vibecheck.help, in a browser

Every command and option: vibecheck help all
";

const USAGE: &str = "usage:
  vibecheck [--rerun] [--json] [--no-card] [verify flags]   check what you're on (skips the run if this code already passed)
  vibecheck card [<commit|jj change|branch>]   one card: what the change promises, how each promise was attacked, what isn't shown
  vibecheck <commit|jj change|branch> [--base <ref>] [--json] [--offline] [--ledger <url> [--ledger-team <team>]]
  vibecheck explain <commit|jj change|branch> [--claim <id>] [--json] [--offline]
  vibecheck covers <path>... [--at <commit>] [--json]   which claims depend on these files
  vibecheck logs <commit|jj change|branch> <check> [--tail <n>]
  vibecheck history [<branch>] [--since YYYY-MM-DD] [--limit <n>] [--json] [--offline]
  vibecheck decisions [--all] | install | remove <id> [--confirm <token>]
  vibecheck decisions add (--amp current|THREAD:MESSAGE | --issue <number> | --codex YYYY-MM-DD/SESSION:TURN | --account <text>) [--claim <id>]... [--assumed <text> [--claim <id>]...]...
  vibecheck init
  vibecheck --version
  vibecheck verify [--base <ref>] [--head <ref>] [--out <dir>] [--session <id>] [--keep-worktree] [--allow-dirty]
                   [--nothing-to-show <why>]
  vibecheck show <run dir|commit|branch> [--markdown]
  vibecheck validate <run dir> [--commit <ref>] [--trusted-key <file>]...
  vibecheck claims [<commit>] [--base <ref>] [--claims <file>] [--ledger-key <file>]... [--json]   every claim and whether it holds, from the records in the repo
  vibecheck gate [<commit>] [--base <ref>] [--claims <file>] [--require self-signed|countersigned|re-run] [--ledger-key <file>]... [--json]
                   exit 0 only if this exact code passed a run and every claim holds
  vibecheck evidence add <record.json|dir> [--claims <file>]   check a claim record another tool made, then commit it beside the code
  vibecheck evidence retire <dir> --reason <why>             move a committed record to .vibecheck/retired/ and commit; flagged for a person
  vibecheck submit [<run dir>] [--ledger <url>] [--ledger-key <file>]... [--wait <secs>]
                   send the change's run to the team server you signed in to, and wait for its re-run
  vibecheck login [--server <url>] [--team <team> [--create-team]]   sign in, in a browser, to vibecheck.help or your own team server
  vibecheck login [--server <url>] --team <team> --github-actions|--github-token
                   an agent signs in with no human step; gets a token for one team that can only submit and read
  vibecheck logout [--server <url>]
  vibecheck whoami [--server <url>]
  vibecheck token create <label> [--days <n>] [--read-only] [--server <url>]   an agent token for your team
  vibecheck team add <github-login> [--server <url>]   the team's owner adds a teammate as a member
  vibecheck invite <github-login> [--server <url>]     while the team server is invite only, whoever runs it lets someone sign in
  vibecheck watch <export url> [--environment production] [--ref main] [--every <minutes>] [--export-token-file <file>] [--server <url>]
                   the team's owner has the team server check a running app's signed records against the claims
  vibecheck watch check [<app>] [--server <url>]   checks a watched app now: live use and outside checks, on the team server
  vibecheck adopt [--replay <n>] [--replay-commit <sha>]... [--replay-again] [--need <n>] [--runs <n>] [--repo <owner/name>] [--main <branch>]
                  [--matrix <key=value>]... [--gate [--vibecheck-rev <commit>]] [--no-github] [--json]
                   from CI to vibecheck: read .github/workflows, write the checks, compare both, say what can switch off
  vibecheck review [--base <ref>] [--head <ref>] [--session <id>] [--max-mutants <n>]
                   [--reading <file>] [--guide <file.json>] [--packet] [--out <dir>] [--keep-worktree]
";

const MAX_ARGS: usize = 64;

enum Command {
    /// Plain `vibecheck`, and whether to attack its promises and show the card.
    Check(CheckArgs, bool),
    Card(card_cmd::CardArgs),
    Lookup(LookupArgs),
    Explain(LookupArgs),
    Logs(LogsArgs),
    History(HistoryArgs),
    Decisions(Vec<String>),
    Covers(CoversArgs),
    Init,
    Verify(VerifyArgs),
    Show(ShowArgs),
    Validate(ValidateArgs),
    Submit(SubmitArgs),
    EvidenceAdd(AddArgs),
    EvidenceRetire(RetireArgs),
    Claims(claims_cmd::ClaimsArgs),
    Adopt(vibecheck_adopt::run::AdoptArgs),
    Review(vibecheck_reviewer::plan::ReviewArgs),
    Login(vibecheck_core::flow::login::LoginArgs),
    Logout(vibecheck_core::flow::login::ServerArgs),
    Whoami(vibecheck_core::flow::login::ServerArgs),
    TokenCreate(vibecheck_core::flow::login::TokenArgs),
    TeamAdd(vibecheck_core::flow::login::TeamAddArgs),
    Invite(vibecheck_core::flow::login::InviteArgs),
    Watch(vibecheck_core::flow::login::WatchArgs),
    WatchCheck(vibecheck_core::flow::login::WatchCheckArgs),
    Version,
    Help(&'static str),
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(e) = os::install_interrupt_handler() {
        eprintln!("vibecheck: {e}");
        std::process::exit(flow::EXIT_INTERNAL);
    }
    let exit = match parse(&args) {
        Ok(command) => run(&command),
        Err(message) => {
            eprintln!("vibecheck: {message}\nvibecheck help lists the commands.");
            Exit {
                code: EXIT_USAGE,
                stdout: String::new(),
            }
        }
    };
    let mut stdout = std::io::stdout().lock();
    if stdout
        .write_all(exit.stdout.as_bytes())
        .and_then(|()| stdout.flush())
        .is_err()
    {
        std::process::exit(flow::EXIT_INTERNAL);
    }
    std::process::exit(exit.code);
}

fn run(command: &Command) -> Exit {
    let clock = os::RealClock::new();
    let runner = os::RealRunner::default();
    let world = World {
        clock: &clock,
        fs: &os::RealFs,
        git: &os::RealGit,
        proc: &runner,
        jj: &os::RealJj,
    };
    match command {
        Command::Check(a, card) => {
            let exit = flow::lookup::run_check(&world, a);
            if *card && exit.code == flow::EXIT_PASS && !a.json {
                card_cmd::after_check(&world, exit, a.verify.style)
            } else {
                exit
            }
        }
        Command::Card(a) => card_cmd::run(&world, a),
        Command::Lookup(a) => flow::lookup::run_lookup(&world, a),
        Command::Explain(a) => flow::lookup::run_explain(&world, a),
        Command::Logs(a) => flow::lookup::run_logs(&world, a),
        Command::History(a) => flow::lookup::run_history(&world, a),
        Command::Decisions(a) => decisions::run(&world, a),
        Command::Covers(a) => flow::claim_view::run_covers(&world, a),
        Command::Init => flow::init::run(&world),
        Command::Verify(a) => flow::verify::run(&world, a),
        Command::Show(a) => flow::show::run(&world, a),
        Command::Validate(a) => flow::validate::run(&world, a),
        Command::Submit(a) => flow::submit::run(&world, a),
        Command::EvidenceAdd(a) => flow::evidence_add::run(&world, a),
        Command::EvidenceRetire(a) => flow::evidence_retire::run(&world, a),
        Command::Claims(a) => claims_cmd::run(&world, a),
        Command::Adopt(a) => vibecheck_adopt::run::run(&world, &adopt_host::RealHost, a),
        Command::Review(a) => vibecheck_reviewer::review::run(&world, a),
        Command::Login(a) => flow::login::run_login(&world, a),
        Command::Logout(a) => flow::login::run_logout(&world, a),
        Command::Whoami(a) => flow::login::run_whoami(&world, a),
        Command::TokenCreate(a) => flow::login::run_token_create(&world, a),
        Command::TeamAdd(a) => flow::login::run_team_add(&world, a),
        Command::Invite(a) => flow::login::run_invite(&world, a),
        Command::Help(text) => Exit {
            code: flow::EXIT_PASS,
            stdout: (*text).to_string(),
        },
        Command::Watch(a) => flow::login::run_watch(&world, a),
        Command::WatchCheck(a) => flow::login::run_watch_check(&world, a),
        Command::Version => Exit {
            code: flow::EXIT_PASS,
            stdout: version_line(),
        },
    }
}

fn parse(args: &[String]) -> Result<Command, String> {
    if args.len() > MAX_ARGS {
        return Err(format!("more than {MAX_ARGS} arguments"));
    }
    let Some((name, rest)) = args.split_first() else {
        return parse_check(args).map(|a| Command::Check(a, true));
    };
    match name.as_str() {
        "--version" | "-V" if rest.is_empty() => Ok(Command::Version),
        flag if flag.starts_with('-') && !matches!(flag, "-h" | "--help") => {
            let card = !args.iter().any(|a| a == "--no-card");
            let rest: Vec<String> = args.iter().filter(|a| *a != "--no-card").cloned().collect();
            parse_check(&rest).map(|a| Command::Check(a, card))
        }
        "card" => parse_card(rest).map(Command::Card),
        "explain" => parse_lookup(rest, "explain").map(Command::Explain),
        "logs" => parse_logs(rest).map(Command::Logs),
        "history" => parse_history(rest).map(Command::History),
        "decisions" => Ok(Command::Decisions(rest.to_vec())),
        "covers" => parse_covers(rest).map(Command::Covers),
        "init" if rest.is_empty() => Ok(Command::Init),
        "init" => Err("init takes no arguments".into()),
        "verify" => parse_verify(rest).map(Command::Verify),
        "show" => parse_show_or_lookup(rest),
        "validate" => parse_validate(rest).map(Command::Validate),
        "submit" => parse_submit(rest).map(Command::Submit),
        "evidence" => parse_evidence(rest),
        "claims" => parse_claims(rest, false).map(Command::Claims),
        "gate" => parse_claims(rest, true).map(Command::Claims),
        "adopt" => parse_adopt(rest).map(Command::Adopt),
        "review" => vibecheck_reviewer::plan::parse_args(rest).map(Command::Review),
        "login" => login_cmd::parse_login(rest).map(Command::Login),
        "logout" => login_cmd::parse_server(rest, "logout").map(Command::Logout),
        "whoami" => login_cmd::parse_server(rest, "whoami").map(Command::Whoami),
        "token" => login_cmd::parse_token(rest).map(Command::TokenCreate),
        "team" => login_cmd::parse_team(rest).map(Command::TeamAdd),
        "invite" => login_cmd::parse_invite(rest).map(Command::Invite),
        "watch" if rest.first().is_some_and(|a| a == "check") => {
            login_cmd::parse_watch_check(&rest[1..]).map(Command::WatchCheck)
        }
        "watch" => login_cmd::parse_watch(rest).map(Command::Watch),
        "-h" | "--help" | "help" => match rest {
            [] => Ok(Command::Help(HELP)),
            [all] if all == "all" => Ok(Command::Help(USAGE)),
            _ => Err(format!("{name} takes nothing, or all")),
        },
        _ => parse_lookup(args, "lookup").map(Command::Lookup),
    }
}

/// `vibecheck 0.1.0 (built from 1a2b3c4d5e6f)`, or without the commit when
/// the build had no git.
fn version_line() -> String {
    let version = env!("CARGO_PKG_VERSION");
    match env!("VIBECHECK_BUILD_COMMIT") {
        "" => format!("vibecheck {version}\n"),
        commit => format!("vibecheck {version} (built from {commit})\n"),
    }
}

/// Colour only on a terminal, and never with `NO_COLOR` set
/// (https://no-color.org) or a dumb terminal.
fn style() -> Style {
    use std::io::IsTerminal as _;
    let dumb = std::env::var("TERM").is_ok_and(|t| t == "dumb");
    let no_color = std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty());
    if !std::io::stdout().is_terminal() || dumb || no_color {
        return Style::Plain;
    }
    Style::Color
}

/// Splits `--flag value` pairs, boolean flags, and positional arguments.
fn take_value<'a>(it: &mut std::slice::Iter<'a, String>, flag: &str) -> Result<&'a str, String> {
    it.next()
        .map(String::as_str)
        .ok_or_else(|| format!("{flag} needs a value"))
}

fn default_verify() -> VerifyArgs {
    VerifyArgs {
        base: "main".into(),
        head: "HEAD".into(),
        out: None,
        session: None,
        keep_worktree: false,
        allow_dirty: false,
        nothing_to_show: None,
        style: style(),
        platform: format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
        version: env!("CARGO_PKG_VERSION").into(),
        jj: false,
    }
}

fn parse_verify(rest: &[String]) -> Result<VerifyArgs, String> {
    let mut a = default_verify();
    let mut it = rest.iter();
    while let Some(arg) = it.next() {
        if !verify_flag(&mut a, arg, &mut it)? {
            return Err(format!("verify: unexpected argument {arg:?}"));
        }
    }
    Ok(a)
}

/// Applies one of verify's flags; false when `arg` is not one.
fn verify_flag(
    a: &mut VerifyArgs,
    arg: &str,
    it: &mut std::slice::Iter<'_, String>,
) -> Result<bool, String> {
    match arg {
        "--base" => a.base = take_value(it, arg)?.into(),
        "--head" => a.head = take_value(it, arg)?.into(),
        "--out" => a.out = Some(PathBuf::from(take_value(it, arg)?)),
        "--session" => a.session = Some(take_value(it, arg)?.into()),
        "--keep-worktree" => a.keep_worktree = true,
        "--allow-dirty" => a.allow_dirty = true,
        "--nothing-to-show" => a.nothing_to_show = Some(take_value(it, arg)?.into()),
        _ => return Ok(false),
    }
    Ok(true)
}

/// Plain `vibecheck`: verify's flags, plus `--rerun` and `--json`.
fn parse_check(args: &[String]) -> Result<CheckArgs, String> {
    let mut a = CheckArgs {
        verify: default_verify(),
        base_given: false,
        rerun: false,
        json: false,
    };
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--rerun" => a.rerun = true,
            "--json" => a.json = true,
            "--base" => {
                a.verify.base = take_value(&mut it, arg)?.into();
                a.base_given = true;
            }
            other if verify_flag(&mut a.verify, other, &mut it)? => {}
            other => return Err(format!("unexpected argument {other:?}")),
        }
    }
    Ok(a)
}

fn parse_card(rest: &[String]) -> Result<card_cmd::CardArgs, String> {
    match rest {
        [] => Ok(card_cmd::CardArgs {
            rev: "HEAD".into(),
            style: style(),
        }),
        [rev] if !rev.starts_with('-') => Ok(card_cmd::CardArgs {
            rev: rev.clone(),
            style: style(),
        }),
        _ => Err("usage: vibecheck card [<commit|jj change|branch>]".into()),
    }
}

fn parse_lookup(rest: &[String], what: &str) -> Result<LookupArgs, String> {
    let mut a = LookupArgs {
        name: String::new(),
        base: "main".into(),
        json: false,
        offline: false,
        claim: None,
        ledger: None,
        ledger_team: None,
        markdown: false,
        style: style(),
    };
    let mut it = rest.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--base" => a.base = take_value(&mut it, arg)?.into(),
            "--claim" if what == "explain" => a.claim = Some(take_value(&mut it, arg)?.into()),
            "--json" => a.json = true,
            "--offline" => a.offline = true,
            "--markdown" if what == "show" => a.markdown = true,
            "--ledger" if what == "lookup" => a.ledger = Some(take_value(&mut it, arg)?.into()),
            "--ledger-team" if what == "lookup" => {
                a.ledger_team = Some(take_value(&mut it, arg)?.into())
            }
            flag if flag.starts_with('-') => {
                return Err(format!("{what}: unexpected flag {flag:?}"))
            }
            name if a.name.is_empty() => a.name = name.into(),
            other => return Err(format!("{what}: unexpected argument {other:?}")),
        }
    }
    if a.name.is_empty() {
        return Err(format!("{what} needs a commit, jj change, or branch"));
    }
    if a.ledger_team.is_some() && a.ledger.is_none() {
        return Err("--ledger-team needs --ledger <url>".into());
    }
    Ok(a)
}

fn parse_covers(rest: &[String]) -> Result<CoversArgs, String> {
    let mut a = CoversArgs {
        paths: Vec::new(),
        at: None,
        json: false,
        style: style(),
    };
    let mut it = rest.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--at" => a.at = Some(take_value(&mut it, arg)?.into()),
            "--json" => a.json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("covers: unexpected flag {flag:?}"))
            }
            path => a.paths.push(path.into()),
        }
    }
    if a.paths.is_empty() {
        return Err("covers needs at least one path".into());
    }
    Ok(a)
}

fn parse_logs(rest: &[String]) -> Result<LogsArgs, String> {
    let mut names = Vec::new();
    let mut tail = None;
    let mut it = rest.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--tail" => {
                let n = take_value(&mut it, arg)?;
                tail = Some(
                    n.parse()
                        .map_err(|_| format!("--tail {n:?} is not a number"))?,
                );
            }
            flag if flag.starts_with('-') => return Err(format!("logs: unexpected flag {flag:?}")),
            name => names.push(name.to_string()),
        }
    }
    let [name, check] = <[String; 2]>::try_from(names)
        .map_err(|_| "logs needs a commit, jj change, or branch, and a check id".to_string())?;
    Ok(LogsArgs { name, check, tail })
}

fn parse_history(rest: &[String]) -> Result<HistoryArgs, String> {
    let mut a = HistoryArgs {
        branch: String::new(),
        since: None,
        limit: 200,
        json: false,
        offline: false,
        style: style(),
    };
    let mut it = rest.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--since" => a.since = Some(take_value(&mut it, arg)?.into()),
            "--limit" => {
                let n = take_value(&mut it, arg)?;
                a.limit = n
                    .parse()
                    .map_err(|_| format!("--limit {n:?} is not a number"))?;
                if a.limit == 0 || a.limit > MAX_HISTORY_COMMITS {
                    return Err(format!("--limit must be 1 to {MAX_HISTORY_COMMITS}"));
                }
            }
            "--json" => a.json = true,
            "--offline" => a.offline = true,
            flag if flag.starts_with('-') => {
                return Err(format!("history: unexpected flag {flag:?}"))
            }
            name if a.branch.is_empty() => a.branch = name.into(),
            other => return Err(format!("history: unexpected argument {other:?}")),
        }
    }
    if a.branch.is_empty() {
        a.branch = "main".into();
    }
    Ok(a)
}

/// `show` keeps working with a bundle path; anything that is not a path on
/// disk is looked up as a commit, jj change, or branch.
fn parse_show_or_lookup(rest: &[String]) -> Result<Command, String> {
    let target = rest.iter().find(|a| !a.starts_with('-'));
    match target {
        Some(t) if !std::path::Path::new(t).exists() => {
            parse_lookup(rest, "show").map(Command::Lookup)
        }
        _ => parse_show(rest).map(Command::Show),
    }
}

fn parse_show(rest: &[String]) -> Result<ShowArgs, String> {
    let mut bundle = None;
    let mut markdown = false;
    for arg in rest {
        match arg.as_str() {
            "--markdown" => markdown = true,
            flag if flag.starts_with('-') => return Err(format!("show: unexpected flag {flag:?}")),
            path if bundle.is_none() => bundle = Some(PathBuf::from(path)),
            other => return Err(format!("show: unexpected argument {other:?}")),
        }
    }
    Ok(ShowArgs {
        bundle: bundle.ok_or("show needs a commit or a run directory")?,
        // Markdown is for pasting, so it stays plain.
        style: if markdown { Style::Plain } else { style() },
        markdown,
    })
}

fn parse_validate(rest: &[String]) -> Result<ValidateArgs, String> {
    let mut bundle = None;
    let mut commit = "HEAD".to_string();
    let mut trusted_key_files = Vec::new();
    let mut it = rest.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--commit" => commit = take_value(&mut it, arg)?.into(),
            "--trusted-key" => trusted_key_files.push(PathBuf::from(take_value(&mut it, arg)?)),
            flag if flag.starts_with('-') => {
                return Err(format!("validate: unexpected flag {flag:?}"))
            }
            path if bundle.is_none() => bundle = Some(PathBuf::from(path)),
            other => return Err(format!("validate: unexpected argument {other:?}")),
        }
    }
    Ok(ValidateArgs {
        bundle: bundle.ok_or("validate needs a run directory")?,
        commit,
        trusted_key_files,
    })
}

fn parse_claims(rest: &[String], gate: bool) -> Result<claims_cmd::ClaimsArgs, String> {
    let what = if gate { "gate" } else { "claims" };
    let mut a = claims_cmd::ClaimsArgs {
        gate,
        rev: "HEAD".into(),
        base: None,
        require: None,
        ledger_key_files: Vec::new(),
        json: false,
        claims_file: CLAIMS_FILE.into(),
    };
    let mut rev = None;
    let mut it = rest.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--json" => a.json = true,
            "--base" => a.base = Some(take_value(&mut it, arg)?.into()),
            "--claims" => a.claims_file = claims_path(take_value(&mut it, arg)?)?,
            "--require" if gate => a.require = Some(take_value(&mut it, arg)?.into()),
            // A reader names the ledger keys it pins, so `claims` can count
            // the ledger's own probe records too; never read from the repo.
            "--ledger-key" => {
                a.ledger_key_files
                    .push(PathBuf::from(take_value(&mut it, arg)?));
            }
            flag if flag.starts_with('-') => {
                return Err(format!("{what}: unexpected flag {flag:?}"))
            }
            r if rev.is_none() => rev = Some(r.to_string()),
            other => return Err(format!("{what}: unexpected argument {other:?}")),
        }
    }
    if let Some(r) = rev {
        a.rev = r;
    }
    Ok(a)
}

fn count(it: &mut std::slice::Iter<'_, String>, flag: &str, max: usize) -> Result<usize, String> {
    let v = take_value(it, flag)?;
    match v.parse::<usize>() {
        Ok(n) if n <= max => Ok(n),
        _ => Err(format!("{flag} takes a number from 0 to {max}")),
    }
}

/// A `--replay-commit` value: a commit id of 7 to 40 hex digits; adopt
/// finds the full id of a short one in this clone.
fn full_commit(it: &mut std::slice::Iter<'_, String>, have: usize) -> Result<String, String> {
    let c = take_value(it, "--replay-commit")?;
    if !(7..=40).contains(&c.len()) || !c.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("adopt: --replay-commit takes a commit id of 7 to 40 hex digits".into());
    }
    if have == vibecheck_adopt::limits::MAX_REPLAYS {
        return Err(format!(
            "adopt: at most {} --replay-commit",
            vibecheck_adopt::limits::MAX_REPLAYS
        ));
    }
    Ok(c.to_ascii_lowercase())
}

fn parse_adopt(rest: &[String]) -> Result<vibecheck_adopt::run::AdoptArgs, String> {
    use vibecheck_adopt::limits::{DEFAULT_NEED, DEFAULT_RUNS, MAX_NEED, MAX_REPLAYS, MAX_RUNS};
    let mut a = vibecheck_adopt::run::AdoptArgs {
        repo: None,
        replay: 0,
        commits: Vec::new(),
        again: false,
        need: DEFAULT_NEED,
        runs: DEFAULT_RUNS,
        gate: false,
        matrix: Vec::new(),
        vibecheck_rev: None,
        github: true,
        main: None,
        json: false,
        style: style(),
        platform: format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
        version: env!("CARGO_PKG_VERSION").into(),
    };
    let mut it = rest.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--replay" => a.replay = count(&mut it, arg, MAX_REPLAYS)?,
            "--replay-commit" => a.commits.push(full_commit(&mut it, a.commits.len())?),
            "--replay-again" => a.again = true,
            "--need" => a.need = count(&mut it, arg, MAX_NEED)?.max(1),
            "--runs" => a.runs = count(&mut it, arg, MAX_RUNS)?.max(1),
            "--repo" => a.repo = Some(take_value(&mut it, arg)?.into()),
            "--main" => a.main = Some(take_value(&mut it, arg)?.into()),
            "--gate" => a.gate = true,
            "--matrix" => {
                let v = take_value(&mut it, arg)?;
                let (k, val) = v
                    .split_once('=')
                    .ok_or("adopt: --matrix takes key=value, such as node-version=24.x")?;
                a.matrix.push((k.to_string(), val.to_string()));
            }
            "--vibecheck-rev" => a.vibecheck_rev = Some(take_value(&mut it, arg)?.into()),
            "--no-github" => a.github = false,
            "--json" => {
                a.json = true;
                a.style = Style::Plain;
            }
            other => return Err(format!("adopt: unexpected argument {other:?}")),
        }
    }
    let plain = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_./".contains(&b))
    };
    if a.repo
        .as_deref()
        .is_some_and(|r| !plain(r) || r.split('/').count() != 2)
    {
        return Err("adopt: --repo takes owner/name".into());
    }
    if a.main.as_deref().is_some_and(|m| !plain(m))
        || a.vibecheck_rev.as_deref().is_some_and(|r| !plain(r))
    {
        return Err("adopt: --main and --vibecheck-rev take a plain branch or commit name".into());
    }
    if a.again && a.commits.is_empty() {
        return Err(
            "adopt: --replay-again goes with --replay-commit, naming the replays to redo".into(),
        );
    }
    if a.vibecheck_rev.is_some() && !a.gate {
        return Err("adopt: --vibecheck-rev goes with --gate".into());
    }
    Ok(a)
}

fn parse_evidence(rest: &[String]) -> Result<Command, String> {
    match rest.split_first().map(|(s, r)| (s.as_str(), r)) {
        Some(("add", rest)) => parse_evidence_add(rest).map(Command::EvidenceAdd),
        Some(("retire", rest)) => parse_evidence_retire(rest).map(Command::EvidenceRetire),
        _ => Err(
            "evidence: the subcommands are add <record> and retire <record> --reason <why>".into(),
        ),
    }
}

fn parse_evidence_retire(rest: &[String]) -> Result<RetireArgs, String> {
    let mut record = None;
    let mut reason = None;
    let mut it = rest.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--reason" => reason = Some(take_value(&mut it, arg)?.to_string()),
            flag if flag.starts_with('-') => {
                return Err(format!("evidence retire: unexpected flag {flag:?}"))
            }
            r if record.is_none() => record = Some(PathBuf::from(r)),
            _ => return Err("evidence retire takes one record directory".into()),
        }
    }
    Ok(RetireArgs {
        record: record.ok_or("evidence retire takes one record directory")?,
        reason: reason.ok_or("evidence retire needs --reason \"<why>\"")?,
    })
}

fn parse_evidence_add(rest: &[String]) -> Result<AddArgs, String> {
    let mut record = None;
    let mut claims_file = CLAIMS_FILE.to_string();
    let mut it = rest.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--claims" => claims_file = claims_path(take_value(&mut it, arg)?)?,
            flag if flag.starts_with('-') => {
                return Err(format!("evidence add: unexpected flag {flag:?}"))
            }
            r if record.is_none() => record = Some(PathBuf::from(r)),
            _ => return Err("evidence add takes one record path".into()),
        }
    }
    Ok(AddArgs {
        record: record.ok_or("evidence add takes one record path")?,
        claims_file,
    })
}

/// A claims file is named by its path from the repo root, since it is read
/// from git at a commit, never from the working directory.
fn claims_path(file: &str) -> Result<String, String> {
    if !vibecheck_core::claims::is_plain_path(file, false) || !file.ends_with(".toml") {
        return Err(format!(
            "--claims {file:?}: give a .toml file's path from the repo root, such as \
             examples/health/claims.toml"
        ));
    }
    Ok(file.to_string())
}

fn parse_submit(rest: &[String]) -> Result<SubmitArgs, String> {
    let mut bundle = None;
    let mut ledger = None;
    let mut ledger_key_files = Vec::new();
    let mut wait_secs = None;
    let mut it = rest.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--ledger" => ledger = Some(take_value(&mut it, arg)?.to_string()),
            "--ledger-key" => ledger_key_files.push(PathBuf::from(take_value(&mut it, arg)?)),
            "--wait" => {
                let secs: u64 = take_value(&mut it, arg)?
                    .parse()
                    .map_err(|_| "--wait needs a number of seconds".to_string())?;
                if secs == 0 || secs > vibecheck_core::limits::MAX_RERUN_WAIT_SECS {
                    return Err(format!(
                        "--wait must be 1 to {} seconds",
                        vibecheck_core::limits::MAX_RERUN_WAIT_SECS
                    ));
                }
                wait_secs = Some(secs);
            }
            flag if flag.starts_with('-') => {
                return Err(format!("submit: unexpected flag {flag:?}"))
            }
            path if bundle.is_none() => bundle = Some(PathBuf::from(path)),
            other => return Err(format!("submit: unexpected argument {other:?}")),
        }
    }
    Ok(SubmitArgs {
        bundle,
        ledger,
        ledger_key_files,
        wait_secs,
    })
}
