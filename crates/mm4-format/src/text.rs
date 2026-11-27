//! Turning file bytes into text.
//!
//! MM4 writes UTF-8 with or without a byte-order mark. Some files declare
//! `encoding="utf-16"` but are stored as UTF-8 (the .NET serialiser wrote to a
//! string first), so the declaration is ignored and only a byte-order mark
//! selects UTF-16.

use crate::error::{Error, Result};
use std::path::Path;

/// Files larger than this are refused rather than read into memory.
pub const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// Read a file and decode it to text.
pub fn read_text(path: &Path) -> Result<String> {
    let io = |source| Error::Io {
        path: path.to_path_buf(),
        source,
    };
    let size = std::fs::metadata(path).map_err(io)?.len();
    if size > MAX_FILE_BYTES {
        return Err(Error::TooLarge {
            path: path.to_path_buf(),
            size,
            limit: MAX_FILE_BYTES,
        });
    }
    let bytes = std::fs::read(path).map_err(io)?;
    decode(&bytes).map_err(|e| e.in_file(path))
}

/// Decode bytes using their byte-order mark (UTF-8 when there is none).
pub fn decode(bytes: &[u8]) -> Result<String> {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return utf8(rest);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return utf16(rest, u16::from_le_bytes);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return utf16(rest, u16::from_be_bytes);
    }
    utf8(bytes)
}

fn utf8(bytes: &[u8]) -> Result<String> {
    String::from_utf8(bytes.to_vec()).map_err(|_| Error::Encoding { encoding: "UTF-8" })
}

fn utf16(bytes: &[u8], unit: fn([u8; 2]) -> u16) -> Result<String> {
    let (pairs, rest) = bytes.as_chunks::<2>();
    if !rest.is_empty() {
        return Err(Error::Encoding { encoding: "UTF-16" });
    }
    let units = pairs.iter().map(|&pair| unit(pair));
    char::decode_utf16(units)
        .collect::<Result<String, _>>()
        .map_err(|_| Error::Encoding { encoding: "UTF-16" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_every_byte_order_mark() -> Result<()> {
        assert_eq!(decode(b"\xEF\xBB\xBF<a/>")?, "<a/>");
        assert_eq!(decode(b"<a/>")?, "<a/>");
        assert_eq!(decode(b"\xFF\xFE<\x00a\x00/\x00>\x00")?, "<a/>");
        assert_eq!(decode(b"\xFE\xFF\x00<\x00a\x00/\x00>")?, "<a/>");
        Ok(())
    }

    #[test]
    fn rejects_broken_text() {
        assert!(decode(b"\xFF\xFE<\x00a").is_err());
        assert!(decode(b"\xC3\x28").is_err());
    }
}
