//! SHA-256 digests, AES-256-GCM opening and Ed25519 signature verification, wrapping
//! CommonCrypto and the Security framework without any third-party crates.

use crate::sys::crypto as imp;

/// The SHA-256 digest of `bytes`.
pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    imp::sha256(bytes)
}

/// The SHA-256 digest of the file at `path`, read in chunks without loading the whole file.
pub fn sha256_file(path: &std::path::Path) -> std::io::Result<[u8; 32]> {
    imp::sha256_file(path)
}

/// Opens a sealed box made with AES-256-GCM and no additional data.
///
/// `sealed` is the 12-byte nonce, then the ciphertext, then the 16-byte tag. Returns `None` when
/// it is shorter than 28 bytes or the tag does not match.
pub fn open_aes256_gcm(key: &[u8; 32], sealed: &[u8]) -> Option<Vec<u8>> {
    imp::open_aes256_gcm(key, sealed)
}

/// Whether `signature` is a valid Ed25519 signature of `message` under `public_key`.
pub fn verify_ed25519(public_key: &[u8; 32], message: &[u8], signature: &[u8; 64]) -> bool {
    imp::verify_ed25519(public_key, message, signature)
}
