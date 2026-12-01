//! Which file contents the scans read as text.

/// `bytes` as text: `None` for a binary file (one with a NUL byte, git's own test) or one that
/// is not UTF-8. Line ends are left as they are; the scans read `\r\n` like `\n`.
pub(crate) fn as_text(bytes: &[u8]) -> Option<&str> {
    if bytes.contains(&0) {
        return None;
    }
    std::str::from_utf8(bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::as_text;

    #[test]
    fn text_binary_and_non_utf8() {
        assert_eq!(as_text(b"a\r\nb"), Some("a\r\nb"));
        assert_eq!(as_text(b"a\0b"), None);
        assert_eq!(as_text(b"caf\xe9"), None);
    }
}
