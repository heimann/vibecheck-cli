//! Arguments for `login`, `logout`, `whoami` and `token create`.

use vibecheck_core::flow::login::{LoginArgs, Method, ServerArgs, TeamAddArgs, TokenArgs};

fn value<'a>(it: &mut std::slice::Iter<'a, String>, flag: &str) -> Result<&'a str, String> {
    it.next()
        .map(String::as_str)
        .ok_or_else(|| format!("{flag} needs a value"))
}

pub fn parse_login(rest: &[String]) -> Result<LoginArgs, String> {
    let mut a = LoginArgs {
        server: String::new(),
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
    if a.server.is_empty() {
        return Err("login needs --server <url>".into());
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
