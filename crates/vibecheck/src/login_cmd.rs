//! Arguments for `login`, `logout`, `whoami` and `token create`.

use vibecheck_core::flow::login::{
    InviteArgs, LoginArgs, Method, ServerArgs, TeamAddArgs, TokenArgs, WatchArgs, WatchCheckArgs,
};

/// The hosted team server, used when `login` is given no `--server`.
const HOSTED_SERVER: &str = "https://vibecheck.help/api";

fn value<'a>(it: &mut std::slice::Iter<'a, String>, flag: &str) -> Result<&'a str, String> {
    it.next()
        .map(String::as_str)
        .ok_or_else(|| format!("{flag} needs a value"))
}

pub fn parse_login(rest: &[String]) -> Result<LoginArgs, String> {
    let mut a = LoginArgs {
        server: HOSTED_SERVER.into(),
        team: None,
        create_team: false,
        method: Method::Device,
    };
    let mut methods = 0;
    let mut it = rest.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--server" => a.server = value(&mut it, arg)?.into(),
            "--team" => a.team = Some(value(&mut it, arg)?.into()),
            "--create-team" => a.create_team = true,
            "--github-actions" => {
                a.method = Method::GithubActions;
                methods += 1;
            }
            "--github-token" => {
                a.method = Method::GithubToken;
                methods += 1;
            }
            other => return Err(format!("login: unexpected argument {other:?}")),
        }
    }
    if methods > 1 {
        return Err("login: choose one of --github-actions and --github-token".into());
    }
    Ok(a)
}

pub fn parse_server(rest: &[String], what: &str) -> Result<ServerArgs, String> {
    let mut a = ServerArgs { server: None };
    let mut it = rest.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--server" => a.server = Some(value(&mut it, arg)?.into()),
            other => return Err(format!("{what}: unexpected argument {other:?}")),
        }
    }
    Ok(a)
}

pub fn parse_team(rest: &[String]) -> Result<TeamAddArgs, String> {
    let Some((sub, rest)) = rest.split_first() else {
        return Err("team needs a subcommand: add".into());
    };
    if sub != "add" {
        return Err(format!("team: unknown subcommand {sub:?}"));
    }
    let mut a = TeamAddArgs {
        server: None,
        login: String::new(),
    };
    let mut it = rest.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--server" => a.server = Some(value(&mut it, arg)?.into()),
            flag if flag.starts_with('-') => {
                return Err(format!("team add: unexpected flag {flag:?}"))
            }
            login if a.login.is_empty() => a.login = login.into(),
            other => return Err(format!("team add: unexpected argument {other:?}")),
        }
    }
    if a.login.is_empty() {
        return Err("team add needs a GitHub login, such as octocat".into());
    }
    Ok(a)
}

pub fn parse_invite(rest: &[String]) -> Result<InviteArgs, String> {
    let mut a = InviteArgs {
        server: None,
        login: String::new(),
    };
    let mut it = rest.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--server" => a.server = Some(value(&mut it, arg)?.into()),
            flag if flag.starts_with('-') => {
                return Err(format!("invite: unexpected flag {flag:?}"))
            }
            login if a.login.is_empty() => a.login = login.into(),
            other => return Err(format!("invite: unexpected argument {other:?}")),
        }
    }
    if a.login.is_empty() {
        return Err("invite needs a GitHub login, such as octocat".into());
    }
    Ok(a)
}

pub fn parse_watch_check(rest: &[String]) -> Result<WatchCheckArgs, String> {
    let mut a = WatchCheckArgs {
        server: None,
        watch: None,
    };
    let mut it = rest.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--server" => a.server = Some(value(&mut it, arg)?.into()),
            flag if flag.starts_with('-') => {
                return Err(format!("watch check: unexpected flag {flag:?}"))
            }
            app if a.watch.is_none() => a.watch = Some(app.into()),
            other => return Err(format!("watch check: unexpected argument {other:?}")),
        }
    }
    Ok(a)
}

pub fn parse_watch(rest: &[String]) -> Result<WatchArgs, String> {
    let mut a = WatchArgs {
        server: None,
        url: String::new(),
        environment: "production".into(),
        git_ref: "main".into(),
        every_minutes: 5,
        export_token_file: None,
    };
    let mut it = rest.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--server" => a.server = Some(value(&mut it, arg)?.into()),
            "--environment" => a.environment = value(&mut it, arg)?.into(),
            "--ref" => a.git_ref = value(&mut it, arg)?.into(),
            "--every" => {
                a.every_minutes = value(&mut it, arg)?
                    .parse()
                    .map_err(|_| "--every needs a number of minutes".to_string())?;
            }
            "--export-token-file" => a.export_token_file = Some(value(&mut it, arg)?.into()),
            flag if flag.starts_with('-') => {
                return Err(format!("watch: unexpected flag {flag:?}"))
            }
            url if a.url.is_empty() => a.url = url.into(),
            other => return Err(format!("watch: unexpected argument {other:?}")),
        }
    }
    if a.url.is_empty() {
        return Err("watch needs the app's evidence export URL".into());
    }
    Ok(a)
}

pub fn parse_token(rest: &[String]) -> Result<TokenArgs, String> {
    let Some((sub, rest)) = rest.split_first() else {
        return Err("token needs a subcommand: create".into());
    };
    if sub != "create" {
        return Err(format!("token: unknown subcommand {sub:?}"));
    }
    let mut a = TokenArgs {
        server: None,
        label: String::new(),
        days: 30,
        read_only: false,
    };
    let mut it = rest.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--server" => a.server = Some(value(&mut it, arg)?.into()),
            "--days" => {
                a.days = value(&mut it, arg)?
                    .parse()
                    .map_err(|_| "--days needs a number".to_string())?;
            }
            "--read-only" => a.read_only = true,
            flag if flag.starts_with('-') => {
                return Err(format!("token create: unexpected flag {flag:?}"))
            }
            label if a.label.is_empty() => a.label = label.into(),
            other => return Err(format!("token create: unexpected argument {other:?}")),
        }
    }
    if a.label.is_empty() {
        return Err("token create needs a label, such as ci".into());
    }
    Ok(a)
}
