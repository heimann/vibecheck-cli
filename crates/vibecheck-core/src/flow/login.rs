//! `vibecheck login`, `logout`, `whoami` and `token create`: sign in to a
//! vibecheck server and keep its token for `submit` and other server calls.
//!
//! A login is saved in `credentials.json` in the config dir (mode 0600,
//! written atomically), one per server. It holds only server tokens: login
//! never reads the signing key or any policy file, and a token never decides a
//! verdict; it only lets `submit` and these commands talk to a server.
//!
//! People sign in in a browser (`login`, a device login). Agents sign in with
//! no human step and get an agent token, which the server limits to one team
//! and to submitting and reading: `--github-actions` (the job's own OIDC
//! identity) or `--github-token` (an existing GitHub sign-in, such as `gh`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ed25519_dalek::SigningKey;

use serde_json::{json, Map, Value};

use crate::bundle::canonical_bytes;
use crate::flow::http::{self, base_url, safe_url};
use crate::flow::submit::TOKEN_VAR;
use crate::flow::{
    cache_dir, config_dir, internal, random_suffix, read_text, stopped, Exit, Stop, EXIT_FAIL,
    EXIT_PASS,
};
use crate::keys::{
    decode_public_key, decode_signing_key, encode_public_key, encode_signing_key,
    parse_trusted_keys, signing_key_from_seed,
};
use crate::limits::{
    LEDGER_TIMEOUT_SECS, LOGIN_POLL_SECS, MAX_CONFIG_BYTES, MAX_CREDENTIALS_BYTES,
    MAX_ID_TOKEN_BYTES, MAX_KEY_FILE_BYTES, MAX_LOGIN_RESPONSE_BYTES, MAX_LOGIN_WAIT_SECS,
    MAX_SAVED_LOGINS, MAX_TOKEN_BYTES, MAX_TOKEN_DAYS,
};
use crate::receipt::LEDGER_KEYS_FILE;
use crate::session::{self, Statement};
use crate::traits::{RunRequest, World};

pub const CREDENTIALS_FILE: &str = "credentials.json";
pub const CREDENTIALS_SCHEMA: &str = "vibecheck/credentials/v0";
/// GitHub Actions sets these in a job with `permissions: id-token: write`.
const ACTIONS_URL_VAR: &str = "ACTIONS_ID_TOKEN_REQUEST_URL";
const ACTIONS_TOKEN_VAR: &str = "ACTIONS_ID_TOKEN_REQUEST_TOKEN";
/// Where `--github-token` looks first, in order, before asking `gh`.
const GITHUB_TOKEN_VARS: [&str; 2] = ["GH_TOKEN", "GITHUB_TOKEN"];
const MAX_TEAM_BYTES: usize = 64;
const MAX_LABEL_BYTES: usize = 64;
/// Where an app's evidence keys are listed, beside claims.toml.
const RUNTIME_KEYS_FILE: &str = "runtime-keys.toml";
/// The longest gap `vibecheck watch --every` takes: a day.
const MAX_WATCH_MINUTES: u64 = 24 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    /// A person, in a browser.
    Device,
    /// An agent in a GitHub Actions job, by the job's OIDC token.
    GithubActions,
    /// An agent with a GitHub sign-in ($GH_TOKEN, $GITHUB_TOKEN or `gh`).
    GithubToken,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginArgs {
    pub server: String,
    pub team: Option<String>,
    /// Device login only: make `team`, with this person as its owner.
    pub create_team: bool,
    pub method: Method,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerArgs {
    /// Default: the only saved login.
    pub server: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamAddArgs {
    pub server: Option<String>,
    /// A GitHub login, without `@`.
    pub login: String,
}

/// `vibecheck invite`: the same shape as `team add`.
pub type InviteArgs = TeamAddArgs;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchCheckArgs {
    pub server: Option<String>,
    /// The app's name or the watch's id; needed when the team watches more
    /// than one app.
    pub watch: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchArgs {
    pub server: Option<String>,
    /// The app's signed evidence export.
    pub url: String,
    pub environment: String,
    /// The branch the team server reads claims.toml and runtime-keys.toml at.
    pub git_ref: String,
    pub every_minutes: u64,
    /// A file holding the export's bearer token, if it needs one.
    pub export_token_file: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenArgs {
    pub server: Option<String>,
    pub label: String,
    pub days: u64,
    pub read_only: bool,
}

/// One saved login.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    pub token: String,
    pub token_id: String,
    pub kind: String,
    pub team: String,
    pub member: Option<String>,
    pub scopes: Vec<String>,
    pub expires_at: Option<String>,
    /// The repos the team server said at login it re-runs (`GET /v1/rerun`),
    /// exactly as runs name them; empty when it re-runs none. `None` when
    /// unknown, which keeps the gate requiring re-run.
    pub reruns: Option<Vec<String>>,
}

pub fn run_login(w: &World, args: &LoginArgs) -> Exit {
    finish(w, login(w, args))
}

pub fn run_logout(w: &World, args: &ServerArgs) -> Exit {
    finish(w, logout(w, args))
}

pub fn run_whoami(w: &World, args: &ServerArgs) -> Exit {
    finish(w, whoami(w, args))
}

pub fn run_token_create(w: &World, args: &TokenArgs) -> Exit {
    finish(w, token_create(w, args))
}

pub fn run_watch(w: &World, args: &WatchArgs) -> Exit {
    finish(w, watch(w, args))
}

pub fn run_watch_check(w: &World, args: &WatchCheckArgs) -> Exit {
    finish(w, watch_check(w, args))
}

pub fn run_team_add(w: &World, args: &TeamAddArgs) -> Exit {
    finish(w, team_add(w, args))
}

pub fn run_invite(w: &World, args: &InviteArgs) -> Exit {
    finish(w, invite(w, args))
}

fn finish(w: &World, result: Result<Exit, Stop>) -> Exit {
    result.unwrap_or_else(|stop| stopped(w, &stop))
}

/// The token `submit` sends to `url`: `$VIBECHECK_LEDGER_TOKEN` when set,
/// else the saved login for that server.
pub fn token_for(w: &World, url: &str) -> Result<String, Stop> {
    if let Some(t) = w.proc.env_var(TOKEN_VAR).filter(|t| !t.is_empty()) {
        return check_token(&t).map_err(|e| Stop::Usage(format!("{TOKEN_VAR}: {e}")));
    }
    let saved = load(w)?;
    saved.get(url).map(|s| s.token.clone()).ok_or_else(|| {
        Stop::Usage(format!(
            "no token for {url}: run `vibecheck login --server {url}`, or set {TOKEN_VAR}"
        ))
    })
}

// ---- commands --------------------------------------------------------------

fn login(w: &World, args: &LoginArgs) -> Result<Exit, Stop> {
    let url = base_url(&args.server, "--server")?;
    let team = args.team.as_deref().map(check_team).transpose()?;
    if args.method != Method::Device && team.is_none() {
        return Err(Stop::Usage(
            "an agent login needs --team <team>: an agent token is limited to one team".into(),
        ));
    }
    if args.create_team && (args.method != Method::Device || team.is_none()) {
        return Err(Stop::Usage(
            "--create-team needs --team <name> and a browser login".into(),
        ));
    }
    // An agent gets a session key of its own; only its public half is sent.
    let session_key = match args.method {
        Method::Device => None,
        _ => Some(fresh_key(w)?),
    };
    let session_public = session_key
        .as_ref()
        .map(|k| encode_public_key(&k.verifying_key()).trim_end().to_string());
    let got = with_work(w, None, |s| match args.method {
        Method::Device => device(w, s, &url, team, args.create_team),
        Method::GithubActions => github_actions(
            w,
            s,
            &url,
            team.unwrap_or_default(),
            session_public.as_deref().unwrap_or_default(),
        ),
        Method::GithubToken => github_token(
            w,
            s,
            &url,
            team.unwrap_or_default(),
            session_public.as_deref().unwrap_or_default(),
        ),
    })?;
    let (mut saved, statement) = match got {
        Ok(got) => got,
        Err(refused) => return Ok(refused),
    };
    if args.method != Method::Device && (saved.kind != "agent" || has(&saved, "owner")) {
        return Ok(fail(format!(
            "REFUSED: the server gave this agent login a {} token with scopes {}; an agent \
             login must get an agent token without owner rights, so it was not saved\n",
            saved.kind,
            saved.scopes.join(", ")
        )));
    }
    saved.reruns = fetch_reruns(w, &url);
    let mut all = load(w)?;
    all.insert(url.clone(), saved.clone());
    save(w, &all)?;
    let mut out = format!("Signed in to {url} as {}.\n", describe(&saved));
    if saved.reruns.as_ref().is_some_and(Vec::is_empty) {
        out.push_str(&format!(
            "Team server {} does not re-run checks, so runs it countersigns count as \
             countersigned, not re-run.\n",
            saved.team
        ));
    }
    if let Some(key) = &session_key {
        out.push_str(&keep_session(w, key, statement.as_ref(), &saved)?);
    }
    out.push_str(&keep_server_key(w, &url, &saved.team, statement.as_ref())?);
    Ok(pass(out))
}

/// Which repos the team server at `url` re-runs, from its public
/// `GET /v1/rerun` (`{enabled, repos}`): empty when re-runs are off. Any
/// failure, odd answer or answer over the limits is `None`, unknown, never
/// "does not re-run".
pub fn fetch_reruns(w: &World, url: &str) -> Option<Vec<String>> {
    let (status, body) = with_work(w, None, |s| {
        call(w, s, "rerun", "GET", &format!("{url}/v1/rerun"), None)
    })
    .ok()?;
    if status != 200 {
        return None;
    }
    let v = json_of(&body).ok()?;
    let repos = v["repos"].as_array()?;
    if repos.len() > crate::limits::MAX_RERUN_REPOS {
        return None;
    }
    let repos = repos
        .iter()
        .map(|r| {
            r.as_str()
                .filter(|r| r.len() <= crate::limits::MAX_RERUN_REPO_BYTES)
                .map(str::to_string)
        })
        .collect::<Option<Vec<_>>>()?;
    match v["enabled"].as_bool()? {
        false => Some(Vec::new()),
        true => Some(repos),
    }
}

/// Saves the team server's public key to the shared `ledger_keys` file, so
/// its countersignatures count for `submit`, `gate` and lookups with no step
/// by hand. The key is taken on trust from the server just signed in to, as
/// the login itself is; an agent login's session statement must be signed
/// by the same key, or nothing is saved. A failure never undoes the login.
fn keep_server_key(
    w: &World,
    url: &str,
    team: &str,
    statement: Option<&Value>,
) -> Result<String, Stop> {
    let got = with_work(w, None, |s| {
        call(w, s, "key", "GET", &format!("{url}/v1/key"), None)
    })?;
    let key = match got {
        (200, body) => json_of(&body).and_then(|v| {
            let text = text(&v, "public_key", 256)?;
            let key = decode_public_key(&text).map_err(Stop::Internal)?;
            if v["key_id"].as_str() != Some(key.key_id.as_str()) {
                return Err(Stop::Internal(
                    "its key_id is not the SHA-256 of its public key".into(),
                ));
            }
            Ok(key)
        }),
        (status, _) => Err(Stop::Internal(format!("it answered HTTP {status}"))),
    };
    let key = match key {
        Ok(k) => k,
        Err(e) => {
            return Ok(format!(
                "warning: the team server's key was not saved ({}); its countersignatures \
                 will not count here until it is\n",
                e.message()
            ))
        }
    };
    if let Some(ledger) = statement.and_then(|st| st["ledger_id"].as_str()) {
        if ledger != key.key_id {
            return Ok(
                "warning: the team server's key was not saved: it is not the key that signed \
                 this login's session\n"
                    .into(),
            );
        }
    }
    let file = config_dir(w)?.join(LEDGER_KEYS_FILE);
    let before = if w.fs.exists(&file).map_err(internal)? {
        read_text(w, &file, MAX_KEY_FILE_BYTES)?
    } else {
        String::new()
    };
    let known =
        parse_trusted_keys(&before).map_err(|e| Stop::Usage(format!("{}: {e}", file.display())))?;
    if known.iter().any(|k| k.key_id == key.key_id) {
        return Ok(format!(
            "Already trusting team server {team}'s signatures.\n"
        ));
    }
    let mut text = before;
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(&format!("# team server {url}\n"));
    text.push_str(encode_public_key(&key.key).trim_end());
    text.push('\n');
    w.fs.create_dir_all(&config_dir(w)?).map_err(internal)?;
    w.fs.write_atomic(&file, text.as_bytes(), false)
        .map_err(internal)?;
    Ok(format!(
        "Trusting team server {team}'s signatures from now on.\n"
    ))
}

fn logout(w: &World, args: &ServerArgs) -> Result<Exit, Stop> {
    let mut all = load(w)?;
    if all.is_empty() && args.server.is_none() {
        return Ok(pass("Not signed in.\n".to_string()));
    }
    let url = pick_server(&all, args.server.as_deref())?;
    let Some(saved) = all.remove(&url) else {
        return Err(Stop::Usage(format!("not signed in to {url}")));
    };
    let answer = with_work(w, Some(&saved.token), |s| {
        call(
            w,
            s,
            "logout",
            "DELETE",
            &format!("{url}/v1/tokens/self"),
            None,
        )
    });
    save(w, &all)?;
    let mut out = format!("removed the saved login for {url}\n");
    match answer {
        Ok((200 | 204, _)) => out.push_str("the team server revoked the token\n"),
        Ok((401, _)) => out.push_str("the team server no longer accepted the token\n"),
        Ok((status, body)) => out.push_str(&format!(
            "warning: the server did not revoke the token (HTTP {status}: {})\n",
            reason(&body)
        )),
        Err(stop) => out.push_str(&format!(
            "warning: the server was not told; the token stays valid until it expires: {}\n",
            stop.message()
        )),
    }
    Ok(pass(out))
}

fn whoami(w: &World, args: &ServerArgs) -> Result<Exit, Stop> {
    let all = load(w)?;
    let url = pick_server(&all, args.server.as_deref())?;
    let token = token_for(w, &url)?;
    let (status, body) = with_work(w, Some(&token), |s| {
        call(w, s, "me", "GET", &format!("{url}/v1/me"), None)
    })?;
    if status != 200 {
        return Ok(refused("the token", status, &body));
    }
    let me = parse_token_info(&json_of(&body)?, false)?;
    Ok(pass(format!("{url}: {}\n", describe(&me))))
}

fn token_create(w: &World, args: &TokenArgs) -> Result<Exit, Stop> {
    let all = load(w)?;
    let url = pick_server(&all, args.server.as_deref())?;
    let label = check_label(&args.label)?;
    if args.days == 0 || args.days > MAX_TOKEN_DAYS {
        return Err(Stop::Usage(format!(
            "--days must be from 1 to {MAX_TOKEN_DAYS}"
        )));
    }
    let token = token_for(w, &url)?;
    let scopes: &[&str] = if args.read_only {
        &["read"]
    } else {
        &["read", "submit"]
    };
    let result = with_work(w, Some(&token), |s| {
        let (status, body) = call(w, s, "me", "GET", &format!("{url}/v1/me"), None)?;
        if status != 200 {
            return Ok(Err(refused("the token", status, &body)));
        }
        let me = parse_token_info(&json_of(&body)?, false)?;
        let request = json!({"label": label, "scopes": scopes, "expires_in_days": args.days});
        let target = format!("{url}/v1/teams/{}/agent-tokens", me.team);
        let (status, body) = call(w, s, "create", "POST", &target, Some(&request))?;
        if status != 200 && status != 201 {
            return Ok(Err(refused("to make the token", status, &body)));
        }
        Ok(Ok(parse_token_info(&json_of(&body)?, true)?))
    })?;
    match result {
        Ok(made) => {
            w.proc.stderr_line(&format!(
                "vibecheck: made an agent token for {url}: {}; it is shown only once",
                describe(&made)
            ));
            Ok(pass(format!("{}\n", made.token)))
        }
        Err(exit) => Ok(exit),
    }
}

/// Adds a GitHub login to the saved login's team as a member. The server
/// lets only the team's owner do it. Someone already in the team is left as
/// they are, since the same request would also change their role.
fn team_add(w: &World, args: &TeamAddArgs) -> Result<Exit, Stop> {
    let all = load(w)?;
    let url = pick_server(&all, args.server.as_deref())?;
    let login = check_login(&args.login)?;
    let token = token_for(w, &url)?;
    with_work(w, Some(&token), |s| {
        let (status, body) = call(w, s, "me", "GET", &format!("{url}/v1/me"), None)?;
        if status != 200 {
            return Ok(refused("the token", status, &body));
        }
        let team = parse_token_info(&json_of(&body)?, false)?.team;
        let (status, body) = call(w, s, "team", "GET", &format!("{url}/v1/teams/{team}"), None)?;
        if status != 200 {
            return Ok(refused("to show the team", status, &body));
        }
        if let Some(role) = json_of(&body)?["members"][&login]["role"].as_str() {
            return Ok(pass(format!(
                "@{login} is already in team {team} on {url}, as {role}; nothing changed\n"
            )));
        }
        let target = format!("{url}/v1/teams/{team}/members/{login}");
        let request = json!({"role": "member"});
        let (status, body) = call(w, s, "add", "PUT", &target, Some(&request))?;
        if !(200..300).contains(&status) {
            return Ok(refused(
                &format!("to add @{login} to team {team}"),
                status,
                &body,
            ));
        }
        Ok(pass(format!(
            "added @{login} to team {team} on {url} as a member; they join by running \
             `vibecheck login --server {url} --team {team}`\n"
        )))
    })
}

/// While a team server is invite only, the people who run it invite others
/// by GitHub login; the server refuses anyone else.
fn invite(w: &World, args: &InviteArgs) -> Result<Exit, Stop> {
    let all = load(w)?;
    let url = pick_server(&all, args.server.as_deref())?;
    let login = check_login(&args.login)?;
    let token = token_for(w, &url)?;
    with_work(w, Some(&token), |s| {
        let request = json!({ "login": login });
        let target = format!("{url}/v1/invites");
        let (status, body) = call(w, s, "invite", "POST", &target, Some(&request))?;
        if !(200..300).contains(&status) {
            return Ok(refused(&format!("to invite @{login}"), status, &body));
        }
        if json_of(&body)?["already"] == true {
            return Ok(pass(format!(
                "@{login} was already invited to {url}; nothing changed\n"
            )));
        }
        Ok(pass(format!(
            "invited @{login} to {url}; they sign in with GitHub on the web app, or by \
             running `vibecheck login --server {url}`\n"
        )))
    })
}

/// Asks the team server to watch a running app: it fetches the app's signed
/// export on a schedule and checks it against the claims at `git_ref`. The
/// key it will accept is the one runtime-keys.toml lists for the environment
/// as committed at that branch, never the working copy, and the team server
/// pins it, so a later edit to the repo cannot make another key count.
fn watch(w: &World, args: &WatchArgs) -> Result<Exit, Stop> {
    let all = load(w)?;
    let server = pick_server(&all, args.server.as_deref())?;
    let app_url = base_url(&args.url, "the app's export URL")?;
    if args.every_minutes == 0 || args.every_minutes > MAX_WATCH_MINUTES {
        return Err(Stop::Usage(format!(
            "--every takes minutes from 1 to {MAX_WATCH_MINUTES}"
        )));
    }
    let (app, request) = watch_request(w, args, &app_url)?;
    let token = token_for(w, &server)?;
    with_work(w, Some(&token), |s| {
        let target = format!("{server}/v1/watches");
        let (status, body) = call(w, s, "watch", "POST", &target, Some(&request))?;
        if status != 200 && status != 201 {
            return Ok(refused(&format!("to watch {app_url}"), status, &body));
        }
        let every = match args.every_minutes {
            1 => "minute".to_string(),
            n => format!("{n} minutes"),
        };
        Ok(pass(format!(
            "watching {app} ({}) every {every}: the team server checks {app_url} \
             against the claims on {}, and accepts only the key {RUNTIME_KEYS_FILE} lists there now\n",
            args.environment, args.git_ref
        )))
    })
}

/// The app's name and the watch request, from what is committed at
/// `args.git_ref` and the origin remote, credentials removed.
fn watch_request(w: &World, args: &WatchArgs, app_url: &str) -> Result<(String, Value), Stop> {
    let cwd = w.fs.current_dir().map_err(internal)?;
    let repo = w.git.repo_root(&cwd).map_err(Stop::Usage)?;
    let commit = [
        format!("refs/heads/{}", args.git_ref),
        format!("refs/remotes/origin/{}", args.git_ref),
    ]
    .iter()
    .find_map(|r| w.git.resolve_commit(&repo, r).ok().flatten())
    .ok_or_else(|| {
        Stop::Usage(format!(
            "no branch {} here; pass --ref <branch>",
            args.git_ref
        ))
    })?;
    let keys = w
        .git
        .read_file_at(&repo, &commit, RUNTIME_KEYS_FILE, MAX_CONFIG_BYTES)
        .map_err(internal)?
        .ok_or_else(|| {
            Stop::Usage(format!(
                "{} has no {RUNTIME_KEYS_FILE}, which names the key the app signs its export with",
                args.git_ref
            ))
        })?;
    let (app, public_key) = runtime_key(&keys, &args.environment)
        .map_err(|e| Stop::Usage(format!("{RUNTIME_KEYS_FILE} at {}: {e}", args.git_ref)))?;
    let app = app.unwrap_or_else(|| {
        repo.file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default()
    });
    let origin = w
        .git
        .remote_url(&repo)
        .map_err(internal)?
        .map(|u| crate::flow::verify::strip_credentials(&u))
        .filter(|u| !u.is_empty())
        .ok_or_else(|| {
            Stop::Usage(
                "this repo has no origin remote for the team server to read its claims from".into(),
            )
        })?;
    let mut request = json!({
        "app": app,
        "url": app_url,
        "environment": args.environment,
        "public_key": public_key,
        "definitions": {"repo": origin, "ref": args.git_ref,
                        "defs_file": "claims.toml", "keys_file": RUNTIME_KEYS_FILE},
        "interval_secs": args.every_minutes * 60,
        "hours": 24,
    });
    if let Some(f) = &args.export_token_file {
        let t = read_text(w, f, MAX_TOKEN_BYTES as u64)?;
        request["token"] =
            json!(check_token(t.trim()).map_err(|e| Stop::Usage(format!("{}: {e}", f.display())))?);
    }
    Ok((app, request))
}

/// The app's name, if given, and the public key listed for `environment`.
fn runtime_key(bytes: &[u8], environment: &str) -> Result<(Option<String>, String), String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "not UTF-8".to_string())?;
    let v: toml::Value = toml::from_str(text).map_err(|e| e.to_string())?;
    let app = v.get("app").and_then(|a| a.as_str()).map(str::to_string);
    let listed: Vec<&str> = v
        .get("evidence_key")
        .and_then(|k| k.as_array())
        .into_iter()
        .flatten()
        .filter(|k| k.get("environment").and_then(|e| e.as_str()) == Some(environment))
        .filter_map(|k| k.get("public_key").and_then(|p| p.as_str()))
        .collect();
    match listed.as_slice() {
        [one] => {
            decode_public_key(one)?;
            Ok((app, (*one).to_string()))
        }
        [] => Err(format!(
            "no [[evidence_key]] for environment {environment:?}"
        )),
        _ => Err(format!(
            "more than one [[evidence_key]] for environment {environment:?}"
        )),
    }
}

/// Seconds the team server may spend on a live-use check, inside the time
/// one request to it may take.
const WATCH_CHECK_WAIT_SECS: u64 = 50;

/// Asks the team server to check a watched app now: its live-use check of
/// the app's signed export, then every outside check the team server's
/// operator set up for it. Prints one plain line per claim, as the team
/// server reports it, and fails when any claim is broken or a check could
/// not run.
fn watch_check(w: &World, args: &WatchCheckArgs) -> Result<Exit, Stop> {
    let all = load(w)?;
    let server = pick_server(&all, args.server.as_deref())?;
    let token = token_for(w, &server)?;
    with_work(w, Some(&token), |s| {
        let (status, body) = call(
            w,
            s,
            "watches",
            "GET",
            &format!("{server}/v1/watches"),
            None,
        )?;
        if status != 200 {
            return Ok(refused("to list the team's watches", status, &body));
        }
        let watch = pick_watch(&json_of(&body)?, args.watch.as_deref()).map_err(Stop::Usage)?;
        let id = watch["id"].as_str().unwrap_or_default();
        let app = watch["app"].as_str().unwrap_or(id);
        let env = watch["pinned_key"]["environment"]
            .as_str()
            .unwrap_or("production");
        let mut out = format!("Live use of {app} ({env}), checked by the team server now:\n");
        let mut ok = live_use(w, s, &server, id, &mut out)?;
        let target = format!("{server}/v1/watches/{id}/probes/run");
        let (status, body) = call(w, s, "probes", "POST", &target, None)?;
        if status == 200 {
            ok &= outside_checks(&json_of(&body)?, &mut out);
        } else {
            out.push_str(&format!(
                "Outside checks did not run (HTTP {status}): {}\n",
                reason(&body)
            ));
            ok = false;
        }
        Ok(if ok { pass(out) } else { fail(out) })
    })
}

/// The active watch named `given` (its app or id), or the only one.
fn pick_watch(list: &Value, given: Option<&str>) -> Result<Value, String> {
    let active: Vec<&Value> = list["watches"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|w| w["active"] != json!(false))
        .filter(|w| {
            w["id"]
                .as_str()
                .is_some_and(|i| !i.is_empty() && i.bytes().all(|b| b.is_ascii_alphanumeric()))
        })
        .collect();
    let named: Vec<&&Value> = active
        .iter()
        .filter(|w| given.is_none_or(|g| w["id"] == json!(g) || w["app"] == json!(g)))
        .collect();
    match (named.as_slice(), given) {
        ([one], _) => Ok((**one).clone()),
        ([], Some(g)) => Err(format!("the team server watches no app called {g:?}")),
        ([], None) => Err(
            "the team server watches no app yet: vibecheck watch <export url> starts one".into(),
        ),
        (_, _) => Err(format!(
            "the team server watches more than one app; name one: {}",
            active
                .iter()
                .filter_map(|w| w["app"].as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

/// Runs the live-use check and adds its lines; false when it found a
/// broken claim or could not finish.
fn live_use(w: &World, s: &Work, server: &str, id: &str, out: &mut String) -> Result<bool, Stop> {
    let target = format!("{server}/v1/watches/{id}/check?wait_secs={WATCH_CHECK_WAIT_SECS}");
    let (status, body) = call(w, s, "check", "POST", &target, None)?;
    if status == 504 {
        out.push_str(&format!(
            "  the check took longer than {WATCH_CHECK_WAIT_SECS} seconds; the team server still records it\n"
        ));
        return Ok(false);
    }
    if status != 200 {
        out.push_str(&format!(
            "  the check did not run (HTTP {status}): {}\n",
            reason(&body)
        ));
        return Ok(false);
    }
    let sha = json_of(&body)?["entry"]["document_sha256"]
        .as_str()
        .filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_string)
        .ok_or_else(|| Stop::Internal("the team server's answer names no record".into()))?;
    let (status, body) = call(
        w,
        s,
        "record",
        "GET",
        &format!("{server}/v1/records/{sha}"),
        None,
    )?;
    if status != 200 {
        out.push_str(&format!(
            "  its record could not be read (HTTP {status}): {}\n",
            reason(&body)
        ));
        return Ok(false);
    }
    Ok(live_lines(&json_of(&body)?, out))
}

/// One line per claim of a signed live-use record, with how much it saw
/// when the record says; false unless nothing is broken and the check ran.
fn live_lines(doc: &Value, out: &mut String) -> bool {
    let outcome = doc["outcome"].as_str().unwrap_or_default();
    let mut ok = outcome == "no_contradiction";
    if !matches!(outcome, "no_contradiction" | "contradicted") {
        let reason = doc["reason"].as_str().unwrap_or("no reason given");
        out.push_str(&format!("  the check could not finish: {reason}\n"));
    }
    let claims: Vec<&Value> = doc["claims"].as_array().into_iter().flatten().collect();
    if claims.is_empty() {
        out.push_str("  no claims were checked\n");
        ok = false;
    }
    for c in claims {
        let id = c["id"].as_str().unwrap_or("?");
        let state = match c["standing"].as_str().unwrap_or_default() {
            "holding" => "holds in live use".to_string(),
            "contradicted" => {
                ok = false;
                "is BROKEN in live use".to_string()
            }
            "not_enough" => "is not shown yet: too few checks so far".to_string(),
            "not_observed" => "has not been seen in live use yet".to_string(),
            other => format!("is {}", other.replace('_', " ")),
        };
        out.push_str(&format!("  {id} {state}{}\n", seen_words(&c["seen"])));
    }
    ok
}

/// ": 24 checks, none failed (20 needed)", or nothing for a record made
/// before records said how much they saw.
fn seen_words(seen: &Value) -> String {
    let (Some(checked), Some(failed), Some(needed)) = (
        seen["checked"].as_u64(),
        seen["failed"].as_u64(),
        seen["needed"].as_u64(),
    ) else {
        return String::new();
    };
    let checks = if checked == 1 {
        "1 check".to_string()
    } else {
        format!("{checked} checks")
    };
    let failed = if failed == 0 {
        "none".to_string()
    } else {
        failed.to_string()
    };
    format!(": {checks}, {failed} failed ({needed} needed)")
}

/// One line per outside check the team server ran; false when one found
/// its claim broken or did not run.
fn outside_checks(answer: &Value, out: &mut String) -> bool {
    let results: Vec<&Value> = answer["results"].as_array().into_iter().flatten().collect();
    if results.is_empty() {
        out.push_str("No outside checks are set up for this app.\n");
        return true;
    }
    out.push_str("Outside checks, run by the team server now:\n");
    let mut ok = true;
    for r in results {
        let claim = r["claim"].as_str().unwrap_or("?");
        let line = match (r["outcome"].as_str(), r["error"].as_str()) {
            (Some("holds"), _) => format!("{claim} holds"),
            (Some("broken"), _) => {
                ok = false;
                format!("{claim} is BROKEN")
            }
            (Some("inconclusive"), _) => {
                ok = false;
                format!("{claim} is not shown: the check could not tell")
            }
            (Some(other), _) => {
                ok = false;
                format!("{claim}: {}", other.replace('_', " "))
            }
            (None, e) => {
                ok = false;
                format!("{claim}: did not run: {}", e.unwrap_or("no reason given"))
            }
        };
        out.push_str(&format!("  {line}\n"));
    }
    ok
}

/// A GitHub login as the server keeps it: 1 to 39 letters, digits and
/// single hyphens, lowercase. A leading `@` is dropped.
fn check_login(given: &str) -> Result<String, Stop> {
    let login = given
        .strip_prefix('@')
        .unwrap_or(given)
        .to_ascii_lowercase();
    let b = login.as_bytes();
    let ok = (1..=39).contains(&b.len())
        && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'-')
        && b.first() != Some(&b'-')
        && b.last() != Some(&b'-')
        && !login.contains("--");
    if ok {
        Ok(login)
    } else {
        Err(Stop::Usage(format!("{given:?} is not a GitHub login")))
    }
}

// ---- the three ways in ------------------------------------------------------

type Got = Result<(Saved, Option<Value>), Exit>;

fn device(
    w: &World,
    s: &Work,
    url: &str,
    team: Option<&str>,
    create_team: bool,
) -> Result<Got, Stop> {
    let (status, body) = call(
        w,
        s,
        "device",
        "POST",
        &format!("{url}/v1/login/device"),
        Some(&json!({})),
    )?;
    if status != 200 && status != 201 {
        return Ok(Err(refused("a browser login", status, &body)));
    }
    let start = json_of(&body)?;
    let code = text(&start, "device_code", MAX_TOKEN_BYTES)?;
    let user_code = text(&start, "user_code", 64)?;
    let page = text(&start, "verification_uri_complete", 2048)?;
    let expires = start["expires_in"]
        .as_u64()
        .unwrap_or(600)
        .min(MAX_LOGIN_WAIT_SECS);
    w.proc.stderr_line(&format!(
        "vibecheck: open this page and sign in with GitHub:\n  {page}\nCheck that the page shows {user_code}, then sign in. Waiting up to {} minutes.",
        expires.div_ceil(60)
    ));
    let mut request = Map::new();
    request.insert("device_code".into(), json!(code));
    request.insert("wait_secs".into(), json!(LOGIN_POLL_SECS));
    if let Some(t) = team {
        request.insert("team".into(), json!(t));
        request.insert("create_team".into(), json!(create_team));
    }
    let request = Value::Object(request);
    let deadline = w.clock.monotonic_ms() + expires * 1000;
    let polls = MAX_LOGIN_WAIT_SECS / LOGIN_POLL_SECS + 2;
    for i in 0..polls {
        if w.proc.interrupted() {
            return Err(Stop::Interrupted);
        }
        let target = format!("{url}/v1/login/device/token");
        // Each poll gets its own files: a request's log must not exist yet.
        let name = format!("poll-{i}");
        let (status, body) = call(w, s, &name, "POST", &target, Some(&request))?;
        match status {
            200 | 201 => return Ok(Ok((parse_token_info(&json_of(&body)?, true)?, None))),
            202 if w.clock.monotonic_ms() < deadline => continue,
            202 => break,
            _ => return Ok(Err(refused("the login", status, &body))),
        }
    }
    Ok(Err(fail(format!(
        "REFUSED: nobody signed in at {page} in time; run vibecheck login again\n"
    ))))
}

fn github_actions(
    w: &World,
    s: &Work,
    url: &str,
    team: &str,
    session_public: &str,
) -> Result<Got, Stop> {
    let (Some(ask), Some(ask_token)) = (
        w.proc.env_var(ACTIONS_URL_VAR).filter(|v| !v.is_empty()),
        w.proc.env_var(ACTIONS_TOKEN_VAR).filter(|v| !v.is_empty()),
    ) else {
        return Err(Stop::Usage(format!(
            "--github-actions needs {ACTIONS_URL_VAR} and {ACTIONS_TOKEN_VAR}: run it in a \
             GitHub Actions job with `permissions: id-token: write`"
        )));
    };
    let ask_token =
        check_token(&ask_token).map_err(|e| Stop::Usage(format!("{ACTIONS_TOKEN_VAR}: {e}")))?;
    let (status, body) = call(w, s, "methods", "GET", &format!("{url}/v1/login"), None)?;
    if status != 200 {
        return Ok(Err(refused("to list its logins", status, &body)));
    }
    let audience = json_of(&body)?["github_actions_audience"]
        .as_str()
        .filter(|a| {
            !a.is_empty()
                && a.len() <= 256
                && a.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-._:/".contains(&b))
        })
        .map(str::to_string);
    let Some(audience) = audience else {
        return Ok(Err(fail(format!(
            "REFUSED: GitHub Actions sign-in is off on {url}: it has no Actions audience yet, which is set when it is deployed; use --github-token instead\n"
        ))));
    };
    let sep = if ask.contains('?') { '&' } else { '?' };
    let ask = format!("{ask}{sep}audience={audience}");
    if !safe_url(&ask) {
        return Err(Stop::Usage(format!(
            "{ACTIONS_URL_VAR} is not an http(s) URL"
        )));
    }
    let header = s.dir.join("actions.header");
    w.fs.write_atomic(
        &header,
        format!("Authorization: bearer {ask_token}\n").as_bytes(),
        true,
    )
    .map_err(internal)?;
    let (status, body) = http::request(
        w,
        &http::Request {
            work: &s.dir,
            name: "oidc",
            method: "GET",
            url: &ask,
            header: Some(&header),
            body: None,
            max_secs: LEDGER_TIMEOUT_SECS,
            max_response: MAX_LOGIN_RESPONSE_BYTES,
        },
    )?;
    if status != 200 {
        return Ok(Err(fail(format!(
            "REFUSED: GitHub Actions did not give an ID token (HTTP {status}): {}\n",
            reason(&body)
        ))));
    }
    let id_token = text(&json_of(&body)?, "value", MAX_ID_TOKEN_BYTES)?;
    let request = json!({"id_token": id_token, "team": team, "session_public_key": session_public});
    let target = format!("{url}/v1/login/github-actions");
    exchange(w, s, &target, &request)
}

fn github_token(
    w: &World,
    s: &Work,
    url: &str,
    team: &str,
    session_public: &str,
) -> Result<Got, Stop> {
    let found = GITHUB_TOKEN_VARS
        .iter()
        .find_map(|v| w.proc.env_var(v).filter(|t| !t.trim().is_empty()));
    let gh = match found {
        Some(t) => t.trim().to_string(),
        None => gh_auth_token(w, s)?,
    };
    let gh = check_token(&gh).map_err(|e| Stop::Usage(format!("the GitHub token: {e}")))?;
    let request = json!({"github_token": gh, "team": team, "session_public_key": session_public});
    exchange(w, s, &format!("{url}/v1/login/github"), &request)
}

/// Asks `gh` for its token, into a private file rather than a log.
fn gh_auth_token(w: &World, s: &Work) -> Result<String, Stop> {
    let file = s.dir.join("gh-token");
    let outcome = w
        .proc
        .run(&RunRequest {
            command: format!("umask 077; gh auth token > {}", http::quote(&file)),
            cwd: s.dir.clone(),
            env: Vec::new(),
            inherit_env: true,
            log_path: s.dir.join("gh.log"),
            timeout_ms: LEDGER_TIMEOUT_SECS * 1000,
            log_limit_bytes: 64 * 1024,
        })
        .map_err(internal)?;
    let token = if outcome.exit_code == Some(0) && w.fs.exists(&file).map_err(internal)? {
        let bytes =
            w.fs.read(&file, MAX_TOKEN_BYTES as u64 + 2)
                .map_err(internal)?;
        String::from_utf8_lossy(&bytes).trim().to_string()
    } else {
        String::new()
    };
    if token.is_empty() {
        return Err(Stop::Usage(
            "--github-token needs a GitHub sign-in: set GH_TOKEN or GITHUB_TOKEN, or run `gh auth login`"
                .into(),
        ));
    }
    Ok(token)
}

fn exchange(w: &World, s: &Work, target: &str, request: &Value) -> Result<Got, Stop> {
    let (status, body) = call(w, s, "exchange", "POST", target, Some(request))?;
    if status != 200 && status != 201 {
        return Ok(Err(refused("the login", status, &body)));
    }
    let v = json_of(&body)?;
    let statement = v.get("session").filter(|s| !s.is_null()).cloned();
    Ok(Ok((parse_token_info(&v, true)?, statement)))
}

// ---- sessions ------------------------------------------------------------------

/// The agent's session key (mode 0600) and the ledger's statement for it.
/// Verify and records sign with them; nothing else reads them, and a check
/// that prints the key gets no committed proof (`leaked_variables`).
pub const SESSION_KEY_FILE: &str = "session_key";
pub const SESSION_FILE: &str = "session.json";

fn fresh_key(w: &World) -> Result<SigningKey, Stop> {
    let bytes =
        w.fs.read_exact(Path::new("/dev/urandom"), 32)
            .map_err(internal)?;
    let seed: [u8; 32] = bytes
        .try_into()
        .map_err(|_| Stop::Internal("short read from /dev/urandom".into()))?;
    Ok(signing_key_from_seed(seed))
}

/// Saves the session when the server's statement checks out for this key,
/// team and an agent token; otherwise removes any older session, so nothing
/// is signed with a session the ledger did not vouch for. Returns what to say.
fn keep_session(
    w: &World,
    key: &SigningKey,
    statement: Option<&Value>,
    saved: &Saved,
) -> Result<String, Stop> {
    let dir = config_dir(w)?;
    let (key_file, file) = (dir.join(SESSION_KEY_FILE), dir.join(SESSION_FILE));
    let checked = statement
        .map(|v| check_statement(v, key, saved))
        .transpose();
    let st = match checked {
        Ok(Some(st)) => st,
        Ok(None) | Err(_) => {
            for f in [&file, &key_file] {
                if w.fs.exists(f).map_err(internal)? {
                    w.fs.remove_file(f).map_err(internal)?;
                }
            }
            let why = checked
                .err()
                .unwrap_or_else(|| "the server sent none".into());
            return Ok(format!(
                "note: no session proof was saved ({why}); records made now cannot show which session made them\n"
            ));
        }
    };
    w.fs.write_atomic(&key_file, encode_signing_key(key).as_bytes(), true)
        .map_err(internal)?;
    let mut bytes =
        canonical_bytes(&serde_json::to_value(&st).map_err(|e| internal(e.to_string()))?)
            .map_err(Stop::Internal)?;
    bytes.push(b'\n');
    w.fs.write_atomic(&file, &bytes, true).map_err(internal)?;
    Ok(format!(
        "Runs made here until {} are marked as made in this signed-in session.\n",
        st.expires_at.get(..10).unwrap_or(&st.expires_at)
    ))
}

fn check_statement(v: &Value, key: &SigningKey, saved: &Saved) -> Result<Statement, String> {
    let st: Statement = serde_json::from_value(v.clone())
        .map_err(|e| format!("its statement is malformed: {e}"))?;
    // Signs a throwaway document, which runs every check a reader runs.
    let probe = serde_json::json!({"schema": "probe", "signature": {}});
    let block = session::sign_block(&probe, &st, key)?;
    let mut doc = probe;
    doc["session"] = serde_json::to_value(block).map_err(|e| e.to_string())?;
    session::check_block(&doc, "")?;
    if st.team != saved.team || st.kind != "agent" {
        return Err("its statement is not for this team's agent token".into());
    }
    Ok(st)
}

/// The saved session, when there is one and the local clock says it has
/// not expired. Read only by verify and records, to sign what they make.
pub fn current_session(w: &World, now: &str) -> Result<Option<(Statement, SigningKey)>, Stop> {
    let dir = config_dir(w)?;
    let (key_file, file) = (dir.join(SESSION_KEY_FILE), dir.join(SESSION_FILE));
    if !w.fs.exists(&file).map_err(internal)? || !w.fs.exists(&key_file).map_err(internal)? {
        return Ok(None);
    }
    let key = decode_signing_key(&read_text(w, &key_file, MAX_CREDENTIALS_BYTES)?)
        .map_err(|e| Stop::Usage(format!("{}: {e}", key_file.display())))?;
    let st: Statement = serde_json::from_str(&read_text(w, &file, MAX_CREDENTIALS_BYTES)?)
        .map_err(|e| Stop::Usage(format!("{}: {e}", file.display())))?;
    Ok((now < st.expires_at.as_str()).then_some((st, key)))
}

/// The session key's text, for the leak scan. Never printed.
pub fn session_key_text(w: &World) -> Result<Option<String>, Stop> {
    let file = config_dir(w)?.join(SESSION_KEY_FILE);
    if !w.fs.exists(&file).map_err(internal)? {
        return Ok(None);
    }
    Ok(Some(
        read_text(w, &file, MAX_CREDENTIALS_BYTES)?
            .trim()
            .to_string(),
    ))
}

// ---- requests ----------------------------------------------------------------

/// A private scratch directory for one command's requests; `header` holds the
/// bearer token, if any.
struct Work {
    dir: PathBuf,
    header: Option<PathBuf>,
}

fn with_work<T>(
    w: &World,
    token: Option<&str>,
    f: impl FnOnce(&Work) -> Result<T, Stop>,
) -> Result<T, Stop> {
    let dir = cache_dir(w)?.join(format!("login-{}", random_suffix(w)?));
    w.fs.create_dir_all(&dir).map_err(internal)?;
    let header = token.map(|_| dir.join("header"));
    let result = match (&header, token) {
        (Some(h), Some(t)) => {
            w.fs.write_atomic(h, format!("Authorization: Bearer {t}\n").as_bytes(), true)
                .map_err(internal)
        }
        _ => Ok(()),
    }
    .and_then(|()| {
        f(&Work {
            dir: dir.clone(),
            header,
        })
    });
    if let Err(e) = w.fs.remove_dir_all(&dir) {
        w.proc.stderr_line(&format!(
            "vibecheck: warning: cannot remove {}: {e}",
            dir.display()
        ));
    }
    result
}

fn call(
    w: &World,
    s: &Work,
    name: &str,
    method: &str,
    url: &str,
    body: Option<&Value>,
) -> Result<(u16, Vec<u8>), Stop> {
    let file = s.dir.join(format!("{name}.json"));
    if let Some(v) = body {
        let bytes = serde_json::to_vec(v).map_err(|e| internal(e.to_string()))?;
        w.fs.write_atomic(&file, &bytes, true).map_err(internal)?;
    }
    let max_secs = if name.starts_with("poll") {
        LOGIN_POLL_SECS + LEDGER_TIMEOUT_SECS
    } else {
        LEDGER_TIMEOUT_SECS
    };
    http::request(
        w,
        &http::Request {
            work: &s.dir,
            name,
            method,
            url,
            header: s.header.as_deref(),
            body: body.map(|_| (file.as_path(), "application/json")),
            max_secs,
            max_response: MAX_LOGIN_RESPONSE_BYTES,
        },
    )
}

// ---- credentials.json -----------------------------------------------------------

fn credentials_file(w: &World) -> Result<PathBuf, Stop> {
    Ok(config_dir(w)?.join(CREDENTIALS_FILE))
}

/// Every saved login, by server URL. No file means none.
pub fn load(w: &World) -> Result<BTreeMap<String, Saved>, Stop> {
    let file = credentials_file(w)?;
    if !w.fs.exists(&file).map_err(internal)? {
        return Ok(BTreeMap::new());
    }
    let text = read_text(w, &file, MAX_CREDENTIALS_BYTES)?;
    parse_credentials(&text).map_err(|e| Stop::Usage(format!("{}: {e}", file.display())))
}

pub fn parse_credentials(text: &str) -> Result<BTreeMap<String, Saved>, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("not JSON: {e}"))?;
    if v["schema"] != CREDENTIALS_SCHEMA {
        return Err(format!("schema is not {CREDENTIALS_SCHEMA}"));
    }
    let servers = v["servers"].as_object().ok_or("servers is not an object")?;
    if servers.len() > MAX_SAVED_LOGINS {
        return Err(format!("more than {MAX_SAVED_LOGINS} saved logins"));
    }
    let mut out = BTreeMap::new();
    for (url, entry) in servers {
        if !safe_url(url) {
            return Err(format!("{url:?} is not an http(s) URL"));
        }
        let saved = parse_token_info(entry, true).map_err(|e| format!("{url}: {}", e.message()))?;
        out.insert(url.clone(), saved);
    }
    Ok(out)
}

fn save(w: &World, all: &BTreeMap<String, Saved>) -> Result<PathBuf, Stop> {
    let servers: Map<String, Value> = all
        .iter()
        .map(|(url, s)| {
            (
                url.clone(),
                json!({
                    "expires_at": s.expires_at,
                    "kind": s.kind,
                    "member": s.member,
                    "reruns": s.reruns,
                    "scopes": s.scopes,
                    "team": s.team,
                    "token": s.token,
                    "token_id": s.token_id,
                }),
            )
        })
        .collect();
    let doc = json!({"schema": CREDENTIALS_SCHEMA, "servers": servers});
    let mut bytes = canonical_bytes(&doc).map_err(Stop::Internal)?;
    bytes.push(b'\n');
    let dir = config_dir(w)?;
    w.fs.create_dir_all(&dir).map_err(internal)?;
    let file = dir.join(CREDENTIALS_FILE);
    w.fs.write_atomic(&file, &bytes, true).map_err(internal)?;
    Ok(file)
}

/// The one team server this machine is signed in to.
pub fn signed_in_server(w: &World) -> Result<String, Stop> {
    pick_server(&load(w)?, None)
}

fn pick_server(all: &BTreeMap<String, Saved>, given: Option<&str>) -> Result<String, Stop> {
    if let Some(g) = given {
        return base_url(g, "--server");
    }
    let mut urls = all.keys();
    match (urls.next(), urls.next()) {
        (Some(only), None) => Ok(only.clone()),
        (None, _) => Err(Stop::Usage(
            "not signed in. Sign in with vibecheck login --server <your team server's address>"
                .into(),
        )),
        _ => Err(Stop::Usage(format!(
            "signed in to several servers; say which with --server ({})",
            all.keys().cloned().collect::<Vec<_>>().join(", ")
        ))),
    }
}

// ---- parsing ---------------------------------------------------------------------

/// A token's description, from the server or `credentials.json`. `with_token`
/// requires the token itself, which `/v1/me` does not repeat.
fn parse_token_info(v: &Value, with_token: bool) -> Result<Saved, Stop> {
    let token = if with_token {
        check_token(&text(v, "token", MAX_TOKEN_BYTES)?)
            .map_err(|e| Stop::Internal(format!("token: {e}")))?
    } else {
        String::new()
    };
    let scopes = v["scopes"]
        .as_array()
        .ok_or_else(|| Stop::Internal("scopes is not a list".into()))?
        .iter()
        .map(|s| {
            s.as_str()
                .filter(|s| matches!(*s, "read" | "submit" | "owner"))
                .map(str::to_string)
                .ok_or_else(|| Stop::Internal(format!("unknown scope {s}")))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let optional = |name: &str| -> Result<Option<String>, Stop> {
        match &v[name] {
            Value::Null => Ok(None),
            _ => text(v, name, 256).map(Some),
        }
    };
    let reruns = match &v["reruns"] {
        Value::Array(list) if list.len() <= crate::limits::MAX_RERUN_REPOS => list
            .iter()
            .map(|r| r.as_str().map(str::to_string))
            .collect::<Option<Vec<_>>>(),
        _ => None,
    };
    Ok(Saved {
        token,
        token_id: text(v, "token_id", 128)?,
        kind: text(v, "kind", 32)?,
        team: check_team(&text(v, "team", MAX_TEAM_BYTES)?)?.to_string(),
        member: optional("member")?,
        scopes,
        expires_at: optional("expires_at")?,
        reruns,
    })
}

fn text(v: &Value, name: &str, max: usize) -> Result<String, Stop> {
    v[name]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= max)
        .map(str::to_string)
        .ok_or_else(|| Stop::Internal(format!("the server's answer has no valid {name}")))
}

fn json_of(body: &[u8]) -> Result<Value, Stop> {
    serde_json::from_slice(body)
        .map_err(|e| Stop::Internal(format!("the server's answer is not JSON: {e}")))
}

fn check_token(t: &str) -> Result<String, String> {
    if t.is_empty() || t.len() > MAX_TOKEN_BYTES || !t.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(format!(
            "a token is 1 to {MAX_TOKEN_BYTES} printable ASCII characters"
        ));
    }
    Ok(t.to_string())
}

/// Team names as the ledger allows them: `[a-z0-9][a-z0-9_-]{0,63}`.
fn check_team(t: &str) -> Result<&str, Stop> {
    let ok = t.len() <= MAX_TEAM_BYTES
        && t.bytes()
            .next()
            .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && t.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-');
    if ok {
        Ok(t)
    } else {
        Err(Stop::Usage(format!(
            "{t:?} is not a team name (lowercase letters, digits, - and _, at most 64)"
        )))
    }
}

fn check_label(l: &str) -> Result<&str, Stop> {
    if l.is_empty()
        || l.len() > MAX_LABEL_BYTES
        || !l
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    {
        return Err(Stop::Usage(format!(
            "{l:?} is not a token label (letters, digits, - _ ., at most {MAX_LABEL_BYTES})"
        )));
    }
    Ok(l)
}

fn has(s: &Saved, scope: &str) -> bool {
    s.scopes.iter().any(|x| x == scope)
}

/// Who a token signs in as, in plain words: `@maya, owner of team acme
/// until 2026-12-30`. The token's id and scopes stay in credentials.json.
fn describe(s: &Saved) -> String {
    let who = s.member.as_deref().map(|m| format!("@{m}"));
    let team = &s.team;
    let mut out = match (s.kind.as_str(), who) {
        ("agent", Some(w)) => format!("an agent for {w} on team {team}"),
        ("agent", None) => format!("an agent on team {team}"),
        (_, Some(w)) if has(s, "owner") => format!("{w}, owner of team {team}"),
        (_, Some(w)) => format!("{w}, member of team {team}"),
        (_, None) => format!("a token for team {team}"),
    };
    if !has(s, "submit") {
        out.push_str(", read only");
    }
    if let Some(e) = &s.expires_at {
        out.push_str(&format!(" until {}", e.get(..10).unwrap_or(e)));
    }
    out
}

fn reason(body: &[u8]) -> String {
    serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|v| v["error"].as_str().map(str::to_string))
        .unwrap_or_else(|| String::from_utf8_lossy(body).chars().take(500).collect())
}

fn refused(what: &str, status: u16, body: &[u8]) -> Exit {
    fail(format!(
        "REFUSED: the server refused {what} (HTTP {status}): {}\n",
        reason(body)
    ))
}

fn pass(stdout: String) -> Exit {
    Exit {
        code: EXIT_PASS,
        stdout,
    }
}

fn fail(stdout: String) -> Exit {
    Exit {
        code: EXIT_FAIL,
        stdout,
    }
}
