//! The one place that hashes a document or a file: sha-256 as lower-case hex (spec 10.5).
//!
//! The socket server hashes what the shim sends, the verdict hashes the blob at `HEAD`, and the
//! container-side check hashes the clone's file; all three must agree, so all three call this.

use std::fmt::Write as _;
use std::io::{self, Read};

use sha2::{Digest, Sha256};

/// The sha-256 of `bytes`, as 64 lower-case hex digits.
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// The sha-256 of all that `reader` gives, as [`sha256_hex`], without holding it in memory.
///
/// # Errors
/// The reader's error.
pub fn sha256_hex_of(mut reader: impl Read) -> io::Result<String> {
    let mut hasher = Sha256::new();
    let mut part = vec![0u8; 64 * 1024];
    loop {
        match reader.read(&mut part) {
            Ok(0) => return Ok(hex(&hasher.finalize())),
            Ok(n) => hasher.update(&part[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

fn hex(digest: &[u8]) -> String {
    let mut out = String::with_capacity(64);
    for byte in digest {
        // Writing to a String cannot fail.
        let _ = write!(out, "{byte:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{sha256_hex, sha256_hex_of};

    #[test]
    fn the_hash_is_the_known_sha256_in_hex() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        // More than one part of a file.
        let long = vec![7u8; 200_000];
        assert_eq!(
            sha256_hex_of(long.as_slice()).expect("read"),
            sha256_hex(&long)
        );
    }
}
