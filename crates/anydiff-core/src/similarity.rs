use std::borrow::Cow;
use std::collections::HashMap;

/// Git treats a file as binary if this many leading bytes contain a NUL byte.
const BINARY_PROBE_LEN: usize = 8000;

/// A chunk ends after a line break or after this many bytes.
const CHUNK_MAX_LEN: usize = 64;

pub fn is_binary(bytes: &[u8]) -> bool {
    bytes[..bytes.len().min(BINARY_PROBE_LEN)].contains(&0)
}

/// Replaces CRLF with LF in text. Binary data is returned unchanged.
pub fn normalize(bytes: &[u8]) -> Cow<'_, [u8]> {
    if is_binary(bytes) || !bytes.windows(2).any(|w| w == b"\r\n") {
        return Cow::Borrowed(bytes);
    }
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
            i += 1;
        }
        out.push(bytes[i]);
        i += 1;
    }
    Cow::Owned(out)
}

/// The content of a file as a set of chunk hashes, for the similarity score that Git uses for renames.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fingerprint {
    pub size: u64,
    /// Chunk hash and the number of bytes with that hash, sorted by hash.
    chunks: Vec<(u64, u64)>,
}

impl Fingerprint {
    pub fn new(data: &[u8]) -> Self {
        let mut counts: HashMap<u64, u64> = HashMap::new();
        let mut start = 0;
        for (i, &byte) in data.iter().enumerate() {
            if byte == b'\n' || i + 1 - start == CHUNK_MAX_LEN {
                *counts.entry(fnv1a(&data[start..=i])).or_default() += (i + 1 - start) as u64;
                start = i + 1;
            }
        }
        if start < data.len() {
            *counts.entry(fnv1a(&data[start..])).or_default() += (data.len() - start) as u64;
        }
        let mut chunks: Vec<(u64, u64)> = counts.into_iter().collect();
        chunks.sort_unstable();
        Fingerprint {
            size: data.len() as u64,
            chunks,
        }
    }

    /// Percent of bytes the two contents share, relative to the larger one. 0 if either is empty.
    pub fn similarity(&self, other: &Fingerprint) -> u8 {
        let larger = self.size.max(other.size);
        if self.size == 0 || other.size == 0 {
            return 0;
        }
        let (mut i, mut j, mut common) = (0, 0, 0u64);
        while i < self.chunks.len() && j < other.chunks.len() {
            let (a, b) = (self.chunks[i], other.chunks[j]);
            match a.0.cmp(&b.0) {
                std::cmp::Ordering::Less => i += 1,
                std::cmp::Ordering::Greater => j += 1,
                std::cmp::Ordering::Equal => {
                    common += a.1.min(b.1);
                    i += 1;
                    j += 1;
                }
            }
        }
        (common * 100 / larger) as u8
    }

    /// The highest similarity two contents with these sizes can have.
    pub fn max_similarity(&self, other: &Fingerprint) -> u8 {
        let (small, large) = (self.size.min(other.size), self.size.max(other.size));
        if large == 0 {
            return 0;
        }
        (small * 100 / large) as u8
    }
}

fn fnv1a(data: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &byte in data {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_crlf() {
        assert_eq!(normalize(b"a\r\nb\r\n").as_ref(), b"a\nb\n");
        assert!(matches!(normalize(b"a\nb\n"), Cow::Borrowed(_)));
        assert!(matches!(normalize(b"\0\r\n"), Cow::Borrowed(_)));
    }

    #[test]
    fn identical_content_is_100() {
        let a = Fingerprint::new(b"one\ntwo\nthree\n");
        assert_eq!(a.similarity(&a.clone()), 100);
    }

    #[test]
    fn partial_overlap() {
        let a = Fingerprint::new(b"aaaa\nbbbb\ncccc\ndddd\n");
        let b = Fingerprint::new(b"aaaa\nbbbb\ncccc\nXXXX\n");
        assert_eq!(a.similarity(&b), 75);
    }

    #[test]
    fn line_order_does_not_matter() {
        let a = Fingerprint::new(b"one\ntwo\n");
        let b = Fingerprint::new(b"two\none\n");
        assert_eq!(a.similarity(&b), 100);
    }

    #[test]
    fn long_lines_are_split() {
        let line = vec![b'x'; 200];
        let fingerprint = Fingerprint::new(&line);
        assert_eq!(fingerprint.size, 200);
        assert_eq!(fingerprint.chunks.iter().map(|c| c.1).sum::<u64>(), 200);
    }

    #[test]
    fn empty_is_0() {
        let empty = Fingerprint::new(b"");
        assert_eq!(empty.similarity(&empty), 0);
    }

    #[test]
    fn size_bound() {
        let a = Fingerprint::new(&[b'a'; 100]);
        let b = Fingerprint::new(&[b'a'; 300]);
        assert_eq!(a.max_similarity(&b), 33);
    }
}
