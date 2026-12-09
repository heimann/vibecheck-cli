//! Claim `plain-login-signs-in-to-vibecheck-help` (claims.toml).
#![allow(clippy::unwrap_used)]
mod claims_common;
use claims_common::Repo;

/// `vibecheck login` with no flags asks vibecheck.help. A stand-in `curl`
/// first on PATH records each address it is asked for and answers 503, so
/// the test needs no network.
#[test]
fn a_plain_login_asks_the_hosted_server() {
    let r = Repo::new("login-hosted", &[("b.txt", "b\n")]);
    let bin = r.home().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let asked = r.home().join("asked.txt");
    let curl = bin.join("curl");
    std::fs::write(
        &curl,
        format!(
            "#!/bin/sh\nout=\nfor a in \"$@\"; do case \"$prev\" in -o) out=$a;; esac; prev=$a; last=$a; done\n\
             echo \"$last\" >> '{}'\n[ -n \"$out\" ] && printf '{{\"error\":\"down\"}}' > \"$out\"\nprintf 503\n",
            asked.display()
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&curl, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let (code, text) = r.vc_env(&["login"], &[("PATH", &path)]);
    let asked = std::fs::read_to_string(&asked).unwrap_or_default();
    assert!(
        asked
            .lines()
            .next()
            .is_some_and(|u| u == "https://vibecheck.help/api/v1/login/device"),
        "CLAIM-FAILED: vibecheck login with no --server did not ask vibecheck.help to start a \
         browser sign-in (exit {code}); it asked {asked:?}:\n{text}"
    );
}
