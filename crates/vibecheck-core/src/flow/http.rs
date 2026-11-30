//! One HTTP request through `curl`, run by the ProcessRunner, so vibecheck
//! needs no HTTP or TLS library. Secrets (a bearer token, a request body
//! holding one) reach curl only in private files, never on a command line.

use std::path::Path;

use crate::flow::{internal, Stop};
use crate::limits::MAX_LEDGER_URL_BYTES;
use crate::traits::{RunRequest, World};

/// One request.
pub struct Request<'a> {
    /// A private directory for curl's files; `name` keeps them apart.
    pub work: &'a Path,
    pub name: &'a str,
    pub method: &'a str,
    pub url: &'a str,
    /// A file of header lines, such as `Authorization: Bearer …`.
    pub header: Option<&'a Path>,
    /// The body's file and its content type.
    pub body: Option<(&'a Path, &'a str)>,
    pub max_secs: u64,
    /// The largest response body read back.
    pub max_response: u64,
}

/// Returns the HTTP status and the response body.
pub fn request(w: &World, r: &Request) -> Result<(u16, Vec<u8>), Stop> {
    let response = r.work.join(format!("{}.response", r.name));
    let header = match r.header {
        Some(h) => format!("-H @{}", quote(h)),
        None => String::new(),
    };
    let body = match r.body {
        Some((f, kind)) => format!("-H 'Content-Type: {kind}' --data-binary @{}", quote(f)),
        None => String::new(),
    };
    let command = format!(
        "curl -sS --max-time {} -X {} {header} {body} -o {} -w '%{{http_code}}' '{}'",
        r.max_secs,
        r.method,
        quote(&response),
        r.url,
    );
    let log = r.work.join(format!("{}.log", r.name));
    let outcome = w
        .proc
        .run(&RunRequest {
            command,
            cwd: r.work.to_path_buf(),
            env: Vec::new(),
            inherit_env: true,
            log_path: log.clone(),
            timeout_ms: (r.max_secs + 5) * 1000,
            log_limit_bytes: 64 * 1024,
        })
        .map_err(internal)?;
    let printed = w.fs.read(&log, 128 * 1024).map_err(internal)?;
    let printed = String::from_utf8_lossy(&printed).trim().to_string();
    if outcome.exit_code != Some(0) || outcome.timed_out {
        return Err(Stop::Internal(format!(
            "cannot reach the server at {}: {printed}",
            r.url
        )));
    }
    let status: u16 = printed
        .get(printed.len().saturating_sub(3)..)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| Stop::Internal(format!("curl printed no HTTP status: {printed}")))?;
    let body = if w.fs.exists(&response).map_err(internal)? {
        w.fs.read(&response, r.max_response).map_err(internal)?
    } else {
        Vec::new()
    };
    Ok((status, body))
}

/// A server's base URL without a trailing slash; `flag` names it in errors.
pub fn base_url(given: &str, flag: &str) -> Result<String, Stop> {
    let url = given.trim_end_matches('/');
    if !safe_url(url) {
        return Err(Stop::Usage(format!(
            "{flag} {given:?} is not an http(s) URL"
        )));
    }
    Ok(url.to_string())
}

/// An http(s) URL that is safe inside single quotes on a shell line.
pub fn safe_url(url: &str) -> bool {
    (url.starts_with("http://") || url.starts_with("https://"))
        && url.len() <= MAX_LEDGER_URL_BYTES
        && url.bytes().all(|b| b.is_ascii_graphic() && b != b'\'')
}

/// Single-quotes a path for `/bin/sh`.
pub fn quote(path: &Path) -> String {
    format!("'{}'", path.display().to_string().replace('\'', "'\\''"))
}
