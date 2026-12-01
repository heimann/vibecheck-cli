//! A clean PostgreSQL for each replay. Replays run old code one after
//! another on this machine; sharing its test database, old code meets
//! tables newer code shaped, and a failure there says nothing about the
//! code. When vibecheck.toml already passes the checks where PostgreSQL is
//! (`PGHOST`/`PGPORT`, or a `DATABASE_URL`), each replay gets an empty
//! server of its own, started with this machine's PostgreSQL programs,
//! and those variables point at it. Nothing else changes: the checks, the
//! commit and vibecheck.toml are the same, and the record names the same
//! variables.

use vibecheck_core::traits::{Fallible, Job, ProcessRunner, RunOutcome, RunRequest, SeenProcess};

/// How a replay's checks find PostgreSQL, from the variables vibecheck.toml
/// passes them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reach {
    /// libpq's own variables: the superuser is `PGUSER`'s, else `postgres`.
    Libpq { user: String, host: bool },
    /// A `postgres://` URL in this variable, with its user.
    Url {
        name: String,
        value: String,
        user: String,
    },
}

/// Where the checks find PostgreSQL, or `None` when vibecheck.toml passes
/// them nothing that says, as when the repo's test config names its own
/// host and port.
pub fn reach(passed: &[String], env: &dyn Fn(&str) -> Option<String>) -> Option<Reach> {
    let has = |n: &str| passed.iter().any(|p| p == n);
    if has("PGPORT") || has("PGHOST") {
        let user = has("PGUSER")
            .then(|| env("PGUSER"))
            .flatten()
            .filter(|u| !u.is_empty())
            .unwrap_or_else(|| "postgres".into());
        return Some(Reach::Libpq {
            user,
            host: has("PGHOST"),
        });
    }
    passed.iter().find_map(|name| {
        let value = env(name)?;
        let user = url_user(&value)?;
        Some(Reach::Url {
            name: name.clone(),
            value,
            user,
        })
    })
}

/// The user of a `postgres://user[:password]@host[:port]/db` URL.
fn url_user(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("postgres://")
        .or_else(|| url.strip_prefix("postgresql://"))?;
    let (auth, _) = rest.split_once('@')?;
    let user = auth.split(':').next()?;
    (!user.is_empty()).then(|| user.to_string())
}

impl Reach {
    /// The superusers a replay's server gets: the one the checks name,
    /// and the ones a repo's test config falls back to when they name
    /// none (`postgres`, and the account vibecheck runs as).
    pub fn users(&self, me: Option<String>) -> Vec<String> {
        let first = match self {
            Reach::Libpq { user, .. } | Reach::Url { user, .. } => user.clone(),
        };
        let mut all = vec![first];
        for u in std::iter::once("postgres".to_string()).chain(me) {
            if !u.is_empty()
                && !all.contains(&u)
                && u.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            {
                all.push(u);
            }
        }
        all
    }

    /// The variables that point the checks at a server on localhost:`port`.
    pub fn env(&self, port: u16) -> Vec<(String, String)> {
        match self {
            Reach::Libpq { host, .. } => {
                let mut env = vec![("PGPORT".to_string(), port.to_string())];
                if *host {
                    env.push(("PGHOST".into(), "localhost".into()));
                }
                env
            }
            Reach::Url { name, value, .. } => {
                // Keep the scheme, credentials, database and options; swap
                // the host and port.
                let (scheme, rest) = value.split_once("://").unwrap_or(("postgres", value));
                let (auth, after) = rest.split_once('@').unwrap_or(("", rest));
                let tail = after.find(['/', '?']).map_or("", |i| &after[i..]);
                vec![(
                    name.clone(),
                    format!("{scheme}://{auth}@localhost:{port}{tail}"),
                )]
            }
        }
    }
}

/// Whether the repo's checks seem to use PostgreSQL, from vibecheck.toml
/// and CI's job: then a replay sharing this machine's database is worth
/// saying.
/// A repo whose checks drop and recreate their own database (as `mix
/// ecto.drop` or `dropdb` before the tests do) needs nothing.
pub fn uses_postgres(texts: &[&str]) -> bool {
    let all = texts.join("\n").to_lowercase();
    let resets = ["ecto.drop", "ecto.reset", "dropdb", "drop database"]
        .iter()
        .any(|w| all.contains(w));
    !resets
        && ["postgres", "pghost", "pgport", "database_url", "ecto"]
            .iter()
            .any(|w| all.contains(w))
}

/// The machine's process runner, with some variables of vibecheck's own
/// environment replaced, so a replay's checks see them.
pub struct WithEnv<'a> {
    pub inner: &'a dyn ProcessRunner,
    pub env: Vec<(String, String)>,
}

impl ProcessRunner for WithEnv<'_> {
    fn run(&self, request: &RunRequest) -> Fallible<RunOutcome> {
        self.inner.run(request)
    }
    fn start(&self, request: &RunRequest) -> Fallible<Job> {
        self.inner.start(request)
    }
    fn wait_any(&self) -> Fallible<(Job, RunOutcome)> {
        self.inner.wait_any()
    }
    fn stop_all(&self) {
        self.inner.stop_all();
    }
    fn interrupted(&self) -> bool {
        self.inner.interrupted()
    }
    fn env_var(&self, name: &str) -> Option<String> {
        match self.env.iter().find(|(k, _)| k == name) {
            Some((_, v)) => Some(v.clone()),
            None => self.inner.env_var(name),
        }
    }
    fn env_vars(&self) -> Vec<(String, String)> {
        let mut all: Vec<(String, String)> = self
            .inner
            .env_vars()
            .into_iter()
            .filter(|(k, _)| !self.env.iter().any(|(o, _)| o == k))
            .collect();
        all.extend(self.env.iter().cloned());
        all
    }
    fn stderr_line(&self, line: &str) {
        self.inner.stderr_line(line);
    }
    fn take_seen(&self) -> Vec<SeenProcess> {
        self.inner.take_seen()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn libpq_variables_and_urls_point_at_the_replays_server() {
        let env = |n: &str| match n {
            "PGUSER" => Some("pg".to_string()),
            "DATABASE_URL" => {
                Some("postgres://app:secret@db.internal:5433/app_test?ssl=false".into())
            }
            _ => None,
        };
        let pg = reach(
            &[
                "PATH".into(),
                "PGHOST".into(),
                "PGPORT".into(),
                "PGUSER".into(),
            ],
            &env,
        )
        .unwrap();
        assert_eq!(pg.users(Some("me".into())), ["pg", "postgres", "me"]);
        assert_eq!(
            pg.env(6001),
            [
                ("PGPORT".to_string(), "6001".to_string()),
                ("PGHOST".into(), "localhost".into())
            ]
        );
        // PGUSER not passed: the checks connect as libpq's default here.
        let port_only = reach(&["PGPORT".into()], &env).unwrap();
        assert_eq!(port_only.users(None), ["postgres"]);
        assert_eq!(port_only.env(6001).len(), 1);
        let url = reach(&["DATABASE_URL".into()], &env).unwrap();
        assert_eq!(url.users(Some("postgres".into())), ["app", "postgres"]);
        assert_eq!(
            url.env(6001),
            [(
                "DATABASE_URL".to_string(),
                "postgres://app:secret@localhost:6001/app_test?ssl=false".to_string()
            )]
        );
        assert!(uses_postgres(&["run = \"mix ecto.migrate && mix test\""]));
        assert!(!uses_postgres(&[
            "run = \"mix ecto.drop --force-drop && mix test\""
        ]));
        // Nothing passed that says where PostgreSQL is.
        assert_eq!(reach(&["PATH".into(), "DB_PORT".into()], &env), None);
    }
}
