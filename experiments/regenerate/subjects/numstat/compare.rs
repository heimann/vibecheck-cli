// Inputs for parse_numstat: records built from realistic and odd fields
// (signed or padded counts, huge counts, tabs and NULs in odd places,
// non-UTF-8 bytes), plus inputs right at the path-count and path-length limits.

type Input = Vec<u8>;

fn inputs(n: usize) -> Vec<Input> {
    let mut rng = Rng(0x2b57);
    let counts: &[&str] = &[
        "0", "1", "3", "12", "-", "-", "+3", " 3", "3 ", "03", "", "-1", "a", "1.5", "٣",
        "18446744073709551615", "18446744073709551616", "9223372036854775807",
    ];
    let long_ok = "p".repeat(4096);
    let long_bad = "p".repeat(4097);
    let paths: Vec<&str> = vec![
        "src/a.rs", "img.png", "vibecheck.toml", "sub/vibecheck.toml", "./vibecheck.toml",
        "vibecheck.toml ", "VIBECHECK.toml", "a\tb.rs", "é.rs", "", " ", "a b", "dir/",
        &long_ok, &long_bad, "-", "x\ny",
    ];
    let mut out: Vec<Input> = vec![Vec::new(), b"\0".to_vec(), b"\0\0".to_vec()];
    for count in [9_999usize, 10_000, 10_001] {
        let mut many = Vec::new();
        for i in 0..count {
            many.extend_from_slice(format!("1\t2\tf{i}\0").as_bytes());
        }
        out.push(many);
    }
    while out.len() < n {
        let mut bytes = Vec::new();
        let records = rng.below(5);
        for _ in 0..records {
            let valid = rng.chance(60);
            let ins = if valid { *rng.pick(&["0", "1", "3", "12", "-"]) } else { *rng.pick(counts) };
            let del = if valid { *rng.pick(&["0", "2", "7", "-"]) } else { *rng.pick(counts) };
            let path = if valid { *rng.pick(&paths[..4]) } else { *rng.pick(&paths) };
            match rng.below(10) {
                0 => bytes.extend_from_slice(format!("{ins}\t{path}").as_bytes()),
                1 => bytes.extend_from_slice(format!("{ins}\t{del}\t{path}\t{path}").as_bytes()),
                _ => bytes.extend_from_slice(format!("{ins}\t{del}\t{path}").as_bytes()),
            }
            match rng.below(12) {
                0 => {}
                1 => bytes.extend_from_slice(b"\0\0"),
                2 => bytes.push(b'\n'),
                _ => bytes.push(0),
            }
        }
        if rng.chance(3) {
            let at = rng.below(bytes.len() as u64 + 1) as usize;
            bytes.insert(at, 0xff);
        }
        out.push(bytes);
    }
    out
}

fn show(input: &Input) -> String {
    format!("{:?}", String::from_utf8_lossy(input))
}

macro_rules! run {
    ($m:ident, $i:expr) => {
        $m::parse_numstat($i).map(|c| format!("{c:?}"))
    };
}
