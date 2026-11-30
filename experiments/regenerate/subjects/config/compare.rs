// Inputs for config::parse: vibecheck.toml files built field by field. Each
// field is usually valid and sometimes taken from a pool of edge cases (bad
// names, limits plus or minus one, wrong types, unknown keys, broken TOML),
// so most files exercise one or two rules at a time. One input in ten calls
// one of the other public functions instead, since a comparison that only
// calls `parse` cannot see a change to them.

enum Input {
    Parse(Vec<u8>),
    SetupId(usize),
    SetupLogPath(usize),
    CheckLogPath(String),
    CheckId(String),
}

fn lit(s: &str) -> String {
    let mut out = String::from("\"");
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 || c == '\u{7f}' => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn str_list(items: &[String]) -> String {
    let parts: Vec<String> = items.iter().map(|s| lit(s)).collect();
    format!("[{}]", parts.join(", "))
}

fn one_config(rng: &mut Rng) -> Vec<u8> {
    let odd = 5; // percent chance that a field takes an edge-case value
    let mut t = String::new();
    // version
    if !rng.chance(3) {
        let v = if rng.chance(odd) { *rng.pick(&["1", "-1", "\"0\"", "0.0", "00", "+0", "true"]) } else { "0" };
        t += &format!("version = {v}\n");
    }
    if rng.chance(30) {
        let p = if rng.chance(25) {
            *rng.pick(&["0", "17", "-1", "\"2\"", "2.0", "99999999999", "true", "16", "1"])
        } else {
            *rng.pick(&["1", "2", "4", "8", "16"])
        };
        t += &format!("parallel = {p}\n");
    }
    if rng.chance(3) {
        t += &format!("{} = 1\n", rng.pick(&["verison", "checks", "Parallel", "env_pass"]));
    }
    // [env]
    if rng.chance(70) {
        t += "\n[env]\n";
        if rng.chance(85) {
            let pool = [
                "PATH", "HOME", "CARGO_HOME", "_X", "A1", "1A", "a-b", "", "é", "lower", "A B", "PATH=",
                &"A".repeat(64), &"A".repeat(65),
            ];
            let mut names: Vec<String> = Vec::new();
            let count = if rng.chance(2) { 65 } else { rng.below(4) };
            for i in 0..count {
                let name = if count == 65 {
                    format!("V{i}")
                } else if rng.chance(odd) {
                    rng.pick(&pool).to_string()
                } else {
                    rng.pick(&pool[..6]).to_string()
                };
                names.push(name);
            }
            t += &format!("pass = {}\n", str_list(&names));
        }
        if rng.chance(70) {
            let pool = [
                "target", "node_modules", "a/b", "a/b/c", "a", "a-b.c_d", ".hidden", "./x", "../t", "/abs", "a//b",
                ".git", "x/.git/y", "a/", "x y", "..", ".", "é", &"d".repeat(64), &"d".repeat(65), "a/..",
            ];
            let mut dirs: Vec<String> = Vec::new();
            let count = if rng.chance(2) { 17 } else { rng.below(4) };
            for i in 0..count {
                let dir = if count == 17 {
                    format!("c{i}")
                } else if rng.chance(odd * 2) {
                    rng.pick(&pool).to_string()
                } else {
                    rng.pick(&pool[..7]).to_string()
                };
                dirs.push(dir);
            }
            t += &format!("cache_dirs = {}\n", str_list(&dirs));
        }
        if rng.chance(3) {
            t += "passthrough = []\n";
        }
    }
    let long_cmd = "x".repeat(4097);
    let max_cmd = "x".repeat(4096);
    let commands = [
        "cargo test", "make", "./run.sh --all", "", "   ", "a\u{0}b", "\t", &long_cmd, &max_cmd, "line1\nline2",
    ];
    let timeouts = ["", "0", "1", "900", "3600", "3601", "-5", "\"10\"", "1.5", "7200"];
    // [[setup]]
    let setups = if rng.chance(2) { 17 } else { rng.below(3) };
    for _ in 0..setups {
        t += "\n[[setup]]\n";
        let run = if rng.chance(odd) { rng.pick(&commands) } else { rng.pick(&commands[..3]) };
        t += &format!("run = {}\n", lit(run));
        if rng.chance(40) {
            let to = if rng.chance(odd * 2) { *rng.pick(&timeouts) } else { *rng.pick(&["1", "60", "300", "900"]) };
            if !to.is_empty() {
                t += &format!("timeout_secs = {to}\n");
            }
        }
        if rng.chance(2) {
            t += "required = true\n";
        }
    }
    // [[check]]
    let ids = [
        "tests", "lint", "fmt", "proof", "a", "a_b-1", "9x", "Tests", "-x", "_x", "setup-1", "setupx", "setup",
        "../x", "a.b", "a/b", "", "é", &"i".repeat(64), &"i".repeat(65), "setup-",
    ];
    let kinds = ["test", "static-analysis", "proof", "", "a\tb", "Static Analysis", "é", "a\u{7f}", &"k".repeat(64), &"k".repeat(65)];
    let lock_pool = ["db", "docker", "x-1", "a_b", "", "DB", "a/b", "é", &"l".repeat(64), &"l".repeat(65)];
    let checks = if rng.chance(2) { 65 } else if rng.chance(4) { 0 } else { 1 + rng.below(4) };
    for i in 0..checks {
        t += "\n[[check]]\n";
        if !rng.chance(2) {
            let id = if checks == 65 {
                format!("c{i}")
            } else if rng.chance(odd) {
                rng.pick(&ids).to_string()
            } else {
                rng.pick(&ids[..6]).to_string()
            };
            t += &format!("id = {}\n", lit(&id));
        }
        if !rng.chance(2) {
            let kind = if rng.chance(odd) { rng.pick(&kinds) } else { rng.pick(&kinds[..3]) };
            t += &format!("kind = {}\n", lit(kind));
        }
        if !rng.chance(2) {
            let run = if rng.chance(odd) { rng.pick(&commands) } else { rng.pick(&commands[..3]) };
            t += &format!("run = {}\n", lit(run));
        }
        if !rng.chance(3) {
            let req = if rng.chance(odd) { *rng.pick(&["\"true\"", "1", "yes"]) } else { *rng.pick(&["true", "true", "false"]) };
            t += &format!("required = {req}\n");
        }
        if rng.chance(40) {
            let to = if rng.chance(odd * 2) { *rng.pick(&timeouts) } else { *rng.pick(&["1", "60", "300", "900", "1800"]) };
            if !to.is_empty() {
                t += &format!("timeout_secs = {to}\n");
            }
        }
        if rng.chance(25) {
            let mut locks: Vec<String> = Vec::new();
            let count = if rng.chance(3) { 9 } else { rng.below(3) };
            for j in 0..count {
                let lock = if count == 9 {
                    format!("l{j}")
                } else if rng.chance(odd * 2) {
                    rng.pick(&lock_pool).to_string()
                } else {
                    rng.pick(&lock_pool[..4]).to_string()
                };
                locks.push(lock);
            }
            t += &format!("locks = {}\n", str_list(&locks));
        }
        if rng.chance(2) {
            t += &format!("{} = true\n", rng.pick(&["requird", "optional", "env", "Required"]));
        }
    }
    // [runs]
    if rng.chance(25) {
        t += "\n[runs]\n";
        let names = [
            "origin", "upstream", "vibecheck-runs", "team/runs", "a.b", "-x", "a..b", "a/", "a.lock", "", ".x", "a//b",
            "/x", "x.", "é", "a b", "refs/heads/x", "a~1", "a^", "a:b", "a@{1}", "@", &"n".repeat(64), &"n".repeat(65),
        ];
        if !rng.chance(3) {
            let r = if rng.chance(odd * 2) { rng.pick(&names) } else { rng.pick(&names[..4]) };
            t += &format!("remote = {}\n", lit(r));
        }
        if !rng.chance(3) {
            let b = if rng.chance(odd * 2) { rng.pick(&names) } else { rng.pick(&names[..4]) };
            t += &format!("branch = {}\n", lit(b));
        }
        if !rng.chance(10) {
            t += &format!("full_results = {}\n", rng.pick(&["true", "false", "\"no\""]));
        }
    }
    let mut bytes = t.into_bytes();
    match rng.below(100) {
        0 => bytes.truncate(rng.below(bytes.len() as u64 + 1) as usize),
        1 => bytes.push(0xff),
        2 => {
            let pad = 64 * 1024 - bytes.len().min(64 * 1024) + rng.below(3) as usize;
            bytes.extend(std::iter::repeat(b'#').take(1));
            bytes.extend(std::iter::repeat(b' ').take(pad.saturating_sub(2)));
            bytes.push(b'\n');
        }
        3 => bytes.extend_from_slice(b"\n[env]\npass = []\n"),
        // Table names one letter off, which a lenient parser might take as an alias.
        4 => bytes = String::from_utf8_lossy(&bytes).replace("[[check]]", "[[checks]]").into_bytes(),
        5 => bytes = String::from_utf8_lossy(&bytes).replace("[env]", "[environment]").into_bytes(),
        6 => bytes = String::from_utf8_lossy(&bytes).replace("\n[env]\n", "\n").into_bytes(),
        _ => {}
    }
    bytes
}

fn inputs(n: usize) -> Vec<Input> {
    let mut rng = Rng(0xc0f1);
    let ids = [
        "tests", "a", "a_b-1", "9x", "", "Tests", "-x", "_x", "setup", "setup-", "setup-1", "setupx", "../x", "a.b", "a/b",
        "é", "a b",
    ];
    (0..n)
        .map(|_| match rng.below(40) {
            0 => Input::SetupId(rng.below(20) as usize),
            1 => Input::SetupLogPath(rng.below(20) as usize),
            2 => Input::CheckLogPath(rng.pick(&ids).to_string()),
            3 => {
                let id = if rng.chance(10) { "i".repeat(63 + rng.below(3) as usize) } else { rng.pick(&ids).to_string() };
                Input::CheckId(id)
            }
            _ => Input::Parse(one_config(&mut rng)),
        })
        .collect()
}

fn show(input: &Input) -> String {
    match input {
        Input::Parse(b) => String::from_utf8_lossy(b).into_owned(),
        Input::SetupId(i) => format!("setup_id({i})"),
        Input::SetupLogPath(i) => format!("setup_log_path({i})"),
        Input::CheckLogPath(id) => format!("check_log_path({id:?})"),
        Input::CheckId(id) => format!("check_id({id:?})"),
    }
}

macro_rules! run {
    ($m:ident, $i:expr) => {
        match $i {
            Input::Parse(b) => $m::parse(b).map(|c| format!("{c:?}")),
            Input::SetupId(i) => Ok($m::setup_id(*i)),
            Input::SetupLogPath(i) => Ok($m::setup_log_path(*i)),
            Input::CheckLogPath(id) => Ok($m::check_log_path(id)),
            Input::CheckId(id) => $m::check_id(id).map(|()| "ok".to_string()),
        }
    };
}
