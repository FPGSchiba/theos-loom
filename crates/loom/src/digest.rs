//! The one place that hashes a document: sha-256 as lower-case hex (spec 10.5).
//!
//! The socket server hashes what the shim sends, the verdict hashes the blob at `HEAD`, and the
//! container-side check hashes the clone's file; all three must agree, so all three call this.

use std::fmt::Write as _;

use sha2::{Digest, Sha256};

/// The sha-256 of `bytes`, as 64 lower-case hex digits.
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in &digest {
        // Writing to a String cannot fail.
        let _ = write!(out, "{byte:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::sha256_hex;

    #[test]
    fn the_hash_is_the_known_sha256_in_hex() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
