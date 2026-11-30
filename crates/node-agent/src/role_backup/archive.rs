//! A dump read back whole (quality-sdk decision 0020, point 3; decision
//! 0003's check): `docker compose cp <service>:<path> -` writes a tar that
//! ends with its end-of-archive marker, and an archive cut short lists
//! without an error, so the whole file is read: every header's checksum,
//! every entry's content, then two zero blocks and nothing but zeros after
//! them. Read as a stream, never whole in memory: a lake's dump is as large
//! as the lake. Its size and SHA-256 come from the same read.

use std::io::Read;
use std::path::Path;

use sha2::{Digest, Sha256};

const BLOCK: usize = 512;

/// What a checked archive is: its size and SHA-256 (lowercase hex).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    pub bytes: u64,
    pub sha256: String,
}

/// The archive at `file`, read to its end-of-archive marker. The error
/// says why without the file's path.
pub fn check(file: &Path) -> Result<Checked, String> {
    let f = std::fs::File::open(file).map_err(|e| format!("it does not open: {}", e.kind()))?;
    let mut reader = Hashing::new(std::io::BufReader::with_capacity(1 << 16, f));
    let mut block = [0u8; BLOCK];
    let mut entries = 0u64;
    loop {
        reader
            .exact(&mut block)
            .map_err(|_| "it ends before its end-of-archive marker".to_string())?;
        if block.iter().all(|b| *b == 0) {
            reader
                .exact(&mut block)
                .map_err(|_| "it ends before its end-of-archive marker".to_string())?;
            if block.iter().any(|b| *b != 0) {
                return Err("a zero block stands alone inside it".into());
            }
            break;
        }
        if !checksum_matches(&block) {
            return Err("a header's checksum does not match".into());
        }
        let size = size_of(&block).ok_or("a header's size does not read")?;
        reader
            .skip(size.div_ceil(BLOCK as u64) * BLOCK as u64)
            .map_err(|_| "it ends inside an entry".to_string())?;
        // pax and GNU long-name headers describe the next entry.
        if !matches!(block[156], b'x' | b'g' | b'L' | b'K') {
            entries += 1;
        }
    }
    if !reader.rest_is_zero().map_err(|e| e.kind().to_string())? {
        return Err("data follows its end-of-archive marker".into());
    }
    if entries == 0 {
        return Err("it holds nothing".into());
    }
    Ok(reader.finish())
}

/// The header's checksum: the sum of its bytes, the checksum field read as
/// spaces, against the octal number in that field.
fn checksum_matches(header: &[u8; BLOCK]) -> bool {
    let sum: u64 = header
        .iter()
        .enumerate()
        .map(|(i, b)| {
            if (148..156).contains(&i) {
                u64::from(b' ')
            } else {
                u64::from(*b)
            }
        })
        .sum();
    octal(&header[148..156]) == Some(sum)
}

/// The entry's size: octal, or base-256 when its first byte's high bit is
/// set (a file of 8 GiB or more).
fn size_of(header: &[u8; BLOCK]) -> Option<u64> {
    let field = &header[124..136];
    if field[0] & 0x80 != 0 {
        let mut n: u64 = u64::from(field[0] & 0x7f);
        for b in &field[1..] {
            n = n.checked_mul(256)?.checked_add(u64::from(*b))?;
        }
        return Some(n);
    }
    octal(field)
}

/// An octal number padded with spaces or NULs; `None` when it is not one.
fn octal(field: &[u8]) -> Option<u64> {
    let text = std::str::from_utf8(field).ok()?;
    let digits = text.trim_matches(|c| c == ' ' || c == '\0');
    if digits.is_empty() {
        return Some(0);
    }
    u64::from_str_radix(digits, 8).ok()
}

/// A reader that hashes and counts every byte it reads.
struct Hashing<R> {
    inner: R,
    hash: Sha256,
    bytes: u64,
}

impl<R: Read> Hashing<R> {
    fn new(inner: R) -> Self {
        Self {
            inner,
            hash: Sha256::new(),
            bytes: 0,
        }
    }

    fn exact(&mut self, buf: &mut [u8]) -> std::io::Result<()> {
        self.inner.read_exact(buf)?;
        self.hash.update(&*buf);
        self.bytes += buf.len() as u64;
        Ok(())
    }

    fn skip(&mut self, mut n: u64) -> std::io::Result<()> {
        let mut buf = vec![0u8; 1 << 16];
        while n > 0 {
            let take = usize::try_from(n.min(buf.len() as u64)).unwrap_or(buf.len());
            self.exact(&mut buf[..take])?;
            n -= take as u64;
        }
        Ok(())
    }

    /// Reads to the end: whether every byte left is zero (a tar's padding
    /// to its record size).
    fn rest_is_zero(&mut self) -> std::io::Result<bool> {
        let mut buf = vec![0u8; 1 << 16];
        let mut zero = true;
        loop {
            let n = self.inner.read(&mut buf)?;
            if n == 0 {
                return Ok(zero);
            }
            self.hash.update(&buf[..n]);
            self.bytes += n as u64;
            zero &= buf[..n].iter().all(|b| *b == 0);
        }
    }

    fn finish(self) -> Checked {
        let sha256 = self
            .hash
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        Checked {
            bytes: self.bytes,
            sha256,
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::testing::TempDir;

    /// A tar of `files` (name, content), as `cp` writes one: each header,
    /// its content padded to a block, two zero blocks, padded to 10 KiB.
    pub(crate) fn tar(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        for (name, content) in files {
            let mut h = [0u8; BLOCK];
            h[..name.len()].copy_from_slice(name.as_bytes());
            h[100..107].copy_from_slice(b"0000644");
            h[124..135].copy_from_slice(format!("{:011o}", content.len()).as_bytes());
            h[156] = b'0';
            h[257..263].copy_from_slice(b"ustar\0");
            h[148..156].copy_from_slice(b"        ");
            let sum: u32 = h.iter().map(|b| u32::from(*b)).sum();
            h[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
            out.extend_from_slice(&h);
            out.extend_from_slice(content);
            out.resize(out.len().div_ceil(BLOCK) * BLOCK, 0);
        }
        out.resize(out.len() + 2 * BLOCK, 0);
        out.resize(out.len().div_ceil(10240) * 10240, 0);
        out
    }

    fn checked(bytes: &[u8]) -> Result<Checked, String> {
        let dir = TempDir::new();
        let file = dir.path().join("a.tar");
        std::fs::write(&file, bytes).unwrap();
        check(&file)
    }

    #[test]
    fn a_whole_archive_gives_its_size_and_digest() {
        let bytes = tar(&[("data/a", b"one"), ("data/b", &[7u8; 1500])]);
        let got = checked(&bytes).unwrap();
        assert_eq!(got.bytes, bytes.len() as u64);
        let want: String = Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(got.sha256, want);
    }

    #[test]
    fn an_archive_cut_short_or_altered_is_refused() {
        let bytes = tar(&[("data/a", &[1u8; 3000])]);
        let cut = checked(&bytes[..2048]).unwrap_err();
        assert!(cut.contains("inside an entry"), "{cut}");
        let no_marker = checked(&bytes[..512 * 7]).unwrap_err();
        assert!(no_marker.contains("end-of-archive"), "{no_marker}");
        let mut bad = bytes.clone();
        bad[10] = b'x';
        assert!(checked(&bad).unwrap_err().contains("checksum"));
        let mut tail = bytes.clone();
        tail.extend_from_slice(b"junk");
        assert!(checked(&tail).unwrap_err().contains("follows"));
        assert!(checked(&tar(&[])).unwrap_err().contains("nothing"));
        assert!(checked(&[]).is_err());
    }

    #[test]
    fn an_archive_of_the_system_tar_with_long_names_checks() {
        let dir = TempDir::new();
        let long = "d".repeat(120);
        let data = dir.path().join("data").join(&long);
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("f".repeat(150)), [9u8; 2000]).unwrap();
        let file = dir.path().join("a.tar");
        let made = std::process::Command::new("tar")
            .args(["--format=pax", "-cf"])
            .arg(&file)
            .arg("-C")
            .arg(dir.path())
            .arg("data")
            .status();
        if !made.is_ok_and(|s| s.success()) {
            return; // No GNU tar here: the hand-made archives cover the rest.
        }
        let got = check(&file).unwrap();
        assert_eq!(got.bytes, std::fs::metadata(&file).unwrap().len());
    }

    #[test]
    fn a_large_size_reads_in_base_256() {
        let mut h = [0u8; BLOCK];
        h[124] = 0x80;
        h[131..136].copy_from_slice(&[0, 0, 0x02, 0, 0]);
        assert_eq!(size_of(&h), Some(0x2_0000));
    }
}
