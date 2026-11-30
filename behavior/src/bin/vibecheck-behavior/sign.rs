//! Signing records with this machine's vibecheck key, in the core's formats
//! (key file, key id, signature block), without depending on the core: the
//! core may depend on this crate's library to recompute comparisons.
//! `tests/records_core.rs` checks the result with the core's own checker.

use std::path::PathBuf;

use ed25519_dalek::{Signer as _, SigningKey};
use serde_json::{json, Value};
use vibecheck_behavior::json;

const SIGNING_KEY_FILE: &str = "signing_key";

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard base64 with padding, as the core writes keys and signatures.
fn b64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Decodes standard base64 with padding; refuses anything else.
fn unb64(text: &str) -> Result<Vec<u8>, String> {
    let s = text.as_bytes();
    if !s.len().is_multiple_of(4) {
        return Err("invalid base64 length".into());
    }
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    for (q, quad) in s.chunks(4).enumerate() {
        let last = q + 1 == s.len() / 4;
        let pad = quad.iter().rev().take_while(|c| **c == b'=').count();
        if pad > 2 || (pad > 0 && !last) {
            return Err("invalid base64 padding".into());
        }
        let mut n = 0u32;
        for (i, c) in quad.iter().enumerate() {
            let v = if i >= 4 - pad {
                0
            } else {
                ALPHABET
                    .iter()
                    .position(|a| a == c)
                    .ok_or("invalid base64 character")? as u32
            };
            n = (n << 6) | v;
        }
        let bytes = [(n >> 16) as u8, (n >> 8) as u8, n as u8];
        out.extend_from_slice(&bytes[..3 - pad]);
    }
    Ok(out)
}

/// This machine's vibecheck key, the one `vibecheck verify` signs with.
pub fn signing_key() -> Result<SigningKey, String> {
    let dir = match std::env::var_os("XDG_CONFIG_HOME") {
        Some(x) if !x.is_empty() => PathBuf::from(x).join("vibecheck"),
        _ => PathBuf::from(std::env::var_os("HOME").ok_or("HOME is not set")?)
            .join(".config/vibecheck"),
    };
    let path = dir.join(SIGNING_KEY_FILE);
    let text = std::fs::read_to_string(&path).map_err(|e| {
        format!(
            "cannot read {} ({e}); run `vibecheck init` first",
            path.display()
        )
    })?;
    let bytes = unb64(text.trim()).map_err(|e| format!("{}: {e}", path.display()))?;
    let seed: [u8; 32] = bytes
        .try_into()
        .map_err(|_| format!("{}: a signing key must be 32 bytes", path.display()))?;
    Ok(SigningKey::from_bytes(&seed))
}

/// Adds the signature block over the record's canonical bytes.
pub fn sign(record: &mut Value, key: &SigningKey) -> Result<(), String> {
    let unsigned = json::canonical(record)?;
    let public = key.verifying_key();
    record["signature"] = json!({
        "alg": "ed25519",
        "key_id": json::sha256_hex(public.as_bytes()),
        "public_key": b64(public.as_bytes()),
        "sig": b64(&key.sign(unsigned.as_bytes()).to_bytes()),
    });
    Ok(())
}

/// A remote URL without its user and password, as verify records it.
pub fn strip_credentials(url: &str) -> String {
    let Some(scheme_end) = url.find("://") else {
        return url.to_string();
    };
    let rest = &url[scheme_end + 3..];
    let authority_end = rest.find('/').unwrap_or(rest.len());
    match rest[..authority_end].rfind('@') {
        Some(at) => format!("{}{}", &url[..scheme_end + 3], &rest[at + 1..]),
        None => url.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::{b64, unb64};

    #[test]
    fn base64_matches_the_standard_alphabet_with_padding() {
        // RFC 4648 section 10 test vectors.
        let cases = [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ];
        for (plain, coded) in cases {
            assert_eq!(b64(plain.as_bytes()), coded);
            assert_eq!(unb64(coded).unwrap(), plain.as_bytes());
        }
        let all: Vec<u8> = (0..=255).collect();
        assert_eq!(unb64(&b64(&all)).unwrap(), all);
        assert!(unb64("Zg=").is_err());
        assert!(unb64("Zg==Zg==").is_err());
        assert!(unb64("Z!==").is_err());
    }
}
