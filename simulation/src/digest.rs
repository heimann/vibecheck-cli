//! The hashes every runner must compute the same way.

use sha2::{Digest as _, Sha256};

pub fn sha256_hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let sum = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in sum.as_slice() {
        out.push(char::from(DIGITS[usize::from(b >> 4)]));
        out.push(char::from(DIGITS[usize::from(b & 0x0f)]));
    }
    out
}

pub fn is_lower_hex(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The start of every input chain.
pub fn chain_start() -> String {
    sha256_hex(b"vibecheck-sim/v1")
}

/// One link of the input chain: `sha256_hex(prev + "\n" + rendered input)`.
pub fn chain_next(prev: &str, rendered: &str) -> String {
    let mut bytes = Vec::with_capacity(prev.len() + 1 + rendered.len());
    bytes.extend_from_slice(prev.as_bytes());
    bytes.push(b'\n');
    bytes.extend_from_slice(rendered.as_bytes());
    sha256_hex(&bytes)
}

/// A property's own seed, from the run's base seed and the property name:
/// the first 8 hex digits of `sha256("<base>:<name>")`, read as a u32. Every
/// runner can compute it, and fast-check takes 32-bit seeds.
pub fn property_seed(base: u64, name: &str) -> u32 {
    let hex = sha256_hex(format!("{base}:{name}").as_bytes());
    let mut seed: u32 = 0;
    for c in hex.bytes().take(8) {
        let digit = match c {
            b'0'..=b'9' => c - b'0',
            _ => c - b'a' + 10,
        };
        seed = (seed << 4) | u32::from(digit);
    }
    seed
}

/// Checkpoints are kept at 1, 10, 100, ... cases.
pub fn is_checkpoint(n: u64) -> bool {
    let mut k = 1u64;
    while k < n {
        match k.checked_mul(10) {
            Some(next) => k = next,
            None => return false,
        }
    }
    k == n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_values_other_runners_must_match() {
        // The fast-check and StreamData adapters' tests check these same values.
        // Computed with `printf %s '42:sorts' | sha256sum`, not with this code.
        assert_eq!(property_seed(42, "sorts"), 0x4d9a_9f16);
        assert_eq!(
            chain_start(),
            "273f9ea66803a9298974789a5281531ce0aa478052032e7c507eba7290aa4d15"
        );
        assert_ne!(property_seed(42, "sorts"), property_seed(43, "sorts"));
        assert!(is_checkpoint(1) && is_checkpoint(10) && is_checkpoint(1000));
        assert!(!is_checkpoint(0) && !is_checkpoint(2) && !is_checkpoint(99));
    }
}
