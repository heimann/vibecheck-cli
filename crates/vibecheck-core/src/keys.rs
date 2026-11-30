//! ed25519 signing keys. The primitive comes from ed25519-dalek and is trusted.

use ed25519_dalek::{Signer as _, SigningKey, VerifyingKey};

use crate::digest::{base64_decode, base64_encode, sha256_hex};
use crate::limits::MAX_TRUSTED_KEYS;

pub const SIGNING_KEY_FILE: &str = "signing_key";
pub const PUBLIC_KEY_FILE: &str = "signing_key.pub";
pub const TRUSTED_KEYS_FILE: &str = "trusted_keys";

#[derive(Debug, Clone)]
pub struct TrustedKey {
    pub key_id: String,
    pub key: VerifyingKey,
}

/// Which signers `validate` accepts. Any key that signed the bundle is
/// accepted unless `listed` is set (strict mode: a `trusted_keys` file or a
/// `--trusted-key`); then only listed keys and this machine's own key are.
#[derive(Debug, Clone, Default)]
pub struct Trust {
    pub own: Option<TrustedKey>,
    pub listed: Option<Vec<TrustedKey>>,
}

/// What `validate` can say about who signed a bundle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signer {
    Own,
    Listed,
    Unvouched,
}

impl Trust {
    pub fn signer(&self, key_id: &str) -> Signer {
        if self.own.as_ref().is_some_and(|k| k.key_id == key_id) {
            return Signer::Own;
        }
        if self.listed.iter().flatten().any(|k| k.key_id == key_id) {
            return Signer::Listed;
        }
        Signer::Unvouched
    }

    pub fn strict(&self) -> bool {
        self.listed.is_some()
    }
}

pub fn key_id(key: &VerifyingKey) -> String {
    sha256_hex(key.as_bytes())
}

pub fn signing_key_from_seed(seed: [u8; 32]) -> SigningKey {
    SigningKey::from_bytes(&seed)
}

/// Private key file: base64 of the 32-byte seed, one line.
pub fn encode_signing_key(key: &SigningKey) -> String {
    format!("{}\n", base64_encode(key.as_bytes()))
}

pub fn decode_signing_key(text: &str) -> Result<SigningKey, String> {
    let bytes = base64_decode(text)?;
    let seed: [u8; 32] = bytes
        .try_into()
        .map_err(|_| "signing key must be 32 bytes".to_string())?;
    Ok(SigningKey::from_bytes(&seed))
}

pub fn encode_public_key(key: &VerifyingKey) -> String {
    format!("{}\n", base64_encode(key.as_bytes()))
}

pub fn decode_public_key(text: &str) -> Result<TrustedKey, String> {
    let bytes = base64_decode(text)?;
    let raw: [u8; 32] = bytes
        .try_into()
        .map_err(|_| "public key must be 32 bytes".to_string())?;
    let key = VerifyingKey::from_bytes(&raw).map_err(|e| format!("invalid public key: {e}"))?;
    Ok(TrustedKey {
        key_id: key_id(&key),
        key,
    })
}

/// One base64 public key per line; blank lines and `#` comments are skipped.
pub fn parse_trusted_keys(text: &str) -> Result<Vec<TrustedKey>, String> {
    let mut keys = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if keys.len() == MAX_TRUSTED_KEYS {
            return Err(format!("more than {MAX_TRUSTED_KEYS} trusted keys"));
        }
        keys.push(decode_public_key(line).map_err(|e| format!("line {}: {e}", n + 1))?);
    }
    Ok(keys)
}

pub fn sign(key: &SigningKey, message: &[u8]) -> String {
    base64_encode(&key.sign(message).to_bytes())
}

pub fn verify(key: &VerifyingKey, message: &[u8], sig_b64: &str) -> Result<(), String> {
    let bytes = base64_decode(sig_b64)?;
    let raw: [u8; 64] = bytes
        .try_into()
        .map_err(|_| "signature must be 64 bytes".to_string())?;
    let sig = ed25519_dalek::Signature::from_bytes(&raw);
    key.verify_strict(message, &sig)
        .map_err(|_| "signature does not match the bundle".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_verify_round_trip_and_tamper() {
        let key = signing_key_from_seed([7; 32]);
        let public = key.verifying_key();
        let sig = sign(&key, b"bundle");
        assert!(verify(&public, b"bundle", &sig).is_ok());
        assert!(verify(&public, b"bundlf", &sig).is_err());
        let other = signing_key_from_seed([8; 32]).verifying_key();
        assert!(verify(&other, b"bundle", &sig).is_err());
        let decoded = decode_signing_key(&encode_signing_key(&key)).unwrap();
        assert_eq!(decoded.as_bytes(), key.as_bytes());
        let trusted =
            parse_trusted_keys(&format!("# me\n\n{}", encode_public_key(&public))).unwrap();
        assert_eq!(trusted[0].key_id, key_id(&public));
    }
}
