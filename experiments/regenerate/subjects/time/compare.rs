// Inputs for rfc3339_utc: uniform instants across the whole 4-digit range,
// day and year boundaries, the edge of year 9999, and far-out values.

type Input = u64;

fn inputs(n: usize) -> Vec<Input> {
    const MAX: u64 = 253_402_300_799_999;
    const DAY: u64 = 86_400_000;
    let mut rng = Rng(0x7135);
    let mut out = vec![0, 1, 999, 1000, DAY - 1, DAY, MAX - 1, MAX, MAX + 1, u64::MAX];
    while out.len() < n {
        let v = match rng.below(6) {
            0 | 1 => rng.below(MAX + 1),
            2 => rng.below(MAX / DAY + 1) * DAY + *rng.pick(&[0, 1, DAY - 1, 999, 1000]),
            3 => MAX.saturating_sub(rng.below(400 * DAY)),
            4 => MAX + 1 + rng.below(1 << 40),
            _ => rng.next(),
        };
        out.push(v);
    }
    out
}

fn show(input: &Input) -> String {
    input.to_string()
}

macro_rules! run {
    ($m:ident, $i:expr) => {
        Ok::<String, String>(format!("{:?}", $m::rfc3339_utc(*$i)))
    };
}
