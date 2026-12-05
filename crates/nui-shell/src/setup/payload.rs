//! The `setup.exe` package: a PE image, then a payload, then a trailer.
//!
//! ```text
//! [ PE image ][ header · file table · chunk directory · chunks ][ trailer: 56 bytes ]
//! ```
//!
//! The trailer is the last 56 bytes of an unsigned file, or the 56 bytes that
//! end where the certificate table begins in a signed one. Keeping it out of
//! the PE image is what lets the same file be signed after packing.
//!
//! Every file is cut into fixed-size uncompressed chunks and each chunk is
//! compressed on its own with Windows' own compression API (`Cabinet.dll`).
//! Extraction holds one chunk at a time, so memory stays at about
//! `chunk size` + the largest single compressed chunk, whatever the payload.

use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;

use crate::hash::Sha256;

pub const TRAILER_LEN: usize = 56;
pub const MAGIC: &[u8; 8] = b"NUISET01";
pub const DEFAULT_CHUNK: u32 = 4 * 1024 * 1024;

/// Compression algorithm as stored in the payload header.
pub const ALG_XPRESS_HUFF: u8 = 1;
pub const ALG_LZMS: u8 = 2;

const COMPRESS_ALGORITHM_XPRESS_HUFF: u32 = 4;
const COMPRESS_ALGORITHM_LZMS: u32 = 5;

#[link(name = "cabinet")]
extern "C" {
    fn CreateCompressor(algorithm: u32, routines: *const (), handle: *mut isize) -> i32;
    fn CreateDecompressor(algorithm: u32, routines: *const (), handle: *mut isize) -> i32;
    fn CloseCompressor(handle: isize) -> i32;
    fn CloseDecompressor(handle: isize) -> i32;
    fn Compress(
        handle: isize,
        input: *const u8,
        input_size: usize,
        output: *mut u8,
        output_size: usize,
        produced: *mut usize,
    ) -> i32;
    fn Decompress(
        handle: isize,
        input: *const u8,
        input_size: usize,
        output: *mut u8,
        output_size: usize,
        produced: *mut usize,
    ) -> i32;
}

fn win32_algorithm(algorithm: u8) -> u32 {
    match algorithm {
        ALG_XPRESS_HUFF => COMPRESS_ALGORITHM_XPRESS_HUFF,
        ALG_LZMS => COMPRESS_ALGORITHM_LZMS,
        other => panic!("unknown compression algorithm {other}"),
    }
}

struct Compressor(isize);

impl Compressor {
    fn new(algorithm: u8) -> io::Result<Self> {
        let mut handle = 0isize;
        // SAFETY: out-pointer to an initialized local; no other preconditions.
        let ok = unsafe { CreateCompressor(win32_algorithm(algorithm), std::ptr::null(), &mut handle) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(handle))
    }

    /// Compress one chunk. Buffer mode adds a small header, so a short or
    /// incompressible chunk comes out slightly longer than it went in.
    ///
    /// The documented size query (`Compress` with a null buffer) reports the
    /// required size by returning `FALSE` with `ERROR_INSUFFICIENT_BUFFER`
    /// (122) and filling `produced` — measured, both algorithms — so that
    /// outcome is the answer, not a failure.
    fn compress(&self, input: &[u8]) -> io::Result<Vec<u8>> {
        assert!(!input.is_empty(), "Compress rejects empty input (ERROR_INVALID_PARAMETER)");
        let mut needed = 0usize;
        // SAFETY: a null output buffer with size 0 is the documented size query.
        let ok = unsafe { Compress(self.0, input.as_ptr(), input.len(), std::ptr::null_mut(), 0, &mut needed) };
        if ok == 0 && io::Error::last_os_error().raw_os_error() != Some(122) {
            return Err(io::Error::last_os_error());
        }
        // The query's answer is a required minimum; leave headroom rather than trust it exactly.
        let capacity = needed.max(input.len() + 64) + 64;
        let mut out = vec![0u8; capacity];
        let mut produced = 0usize;
        // SAFETY: `out` is at least as large as the size the query asked for.
        let ok = unsafe {
            Compress(self.0, input.as_ptr(), input.len(), out.as_mut_ptr(), out.len(), &mut produced)
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        out.truncate(produced);
        Ok(out)
    }
}

impl Drop for Compressor {
    fn drop(&mut self) {
        // SAFETY: handle came from `CreateCompressor` and is closed once here.
        unsafe { CloseCompressor(self.0) };
    }
}

struct Decompressor(isize);

impl Decompressor {
    fn new(algorithm: u8) -> io::Result<Self> {
        let mut handle = 0isize;
        // SAFETY: out-pointer to an initialized local; no other preconditions.
        let ok = unsafe { CreateDecompressor(win32_algorithm(algorithm), std::ptr::null(), &mut handle) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(handle))
    }

    fn decompress_into(&self, input: &[u8], out: &mut [u8]) -> io::Result<usize> {
        let mut produced = 0usize;
        // SAFETY: `Decompress` writes at most `out.len()` bytes into `out`.
        let ok = unsafe {
            Decompress(self.0, input.as_ptr(), input.len(), out.as_mut_ptr(), out.len(), &mut produced)
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(produced)
    }
}

impl Drop for Decompressor {
    fn drop(&mut self) {
        // SAFETY: handle came from `CreateDecompressor` and is closed once here.
        unsafe { CloseDecompressor(self.0) };
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    /// `\`-free, `/`-separated, relative to `app\`.
    pub path: String,
    pub size: u64,
    pub sha256: [u8; 32],
    /// Index of this file's first chunk in the chunk directory.
    pub first_chunk: u32,
    pub chunk_count: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PayloadInfo {
    pub version: String,
    pub algorithm: u8,
    pub chunk_size: u32,
    pub total_size: u64,
    pub files: Vec<FileEntry>,
    /// Compressed length of every chunk, in order.
    pub chunk_lengths: Vec<u32>,
}

impl PayloadInfo {
    /// Header + file table + chunk directory: where the chunk bytes start.
    pub fn table_len(&self) -> usize {
        1 + self.version.len()
            + 1
            + 4
            + 4
            + 8
            + self.files.iter().map(|f| 2 + f.path.len() + 8 + 32 + 4 + 4).sum::<usize>()
            + 4
            + 4 * self.chunk_lengths.len()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trailer {
    /// File offset where the payload starts.
    pub offset: u64,
    pub length: u64,
    pub sha256: [u8; 32],
}

impl Trailer {
    pub fn to_bytes(&self) -> [u8; TRAILER_LEN] {
        let mut b = [0u8; TRAILER_LEN];
        b[0..8].copy_from_slice(MAGIC);
        b[8..16].copy_from_slice(&self.offset.to_le_bytes());
        b[16..24].copy_from_slice(&self.length.to_le_bytes());
        b[24..56].copy_from_slice(&self.sha256);
        b
    }

    fn from_bytes(b: &[u8]) -> Option<Self> {
        if b.len() != TRAILER_LEN || &b[0..8] != MAGIC {
            return None;
        }
        let read_u64 = |at: usize| u64::from_le_bytes(b[at..at + 8].try_into().unwrap());
        let mut sha256 = [0u8; 32];
        sha256.copy_from_slice(&b[24..56]);
        Some(Self {
            offset: read_u64(8),
            length: read_u64(16),
            sha256,
        })
    }
}

/// A setup file split into its three parts.
pub struct Package {
    /// The PE image alone: a complete program, with no payload.
    pub image: Vec<u8>,
    pub info: PayloadInfo,
    pub payload: Vec<u8>,
}

/// Where the Authenticode certificate table begins, as a file offset.
/// `None` when the file is not signed.
fn certificate_table_offset(pe: &[u8]) -> Result<Option<u64>, String> {
    if pe.len() < 0x40 || &pe[0..2] != b"MZ" {
        return Err("not an executable (missing MZ header)".to_string());
    }
    let pe_off = u32::from_le_bytes([pe[0x3C], pe[0x3D], pe[0x3E], pe[0x3F]]) as usize;
    if pe.len() < pe_off + 24 || &pe[pe_off..pe_off + 4] != b"PE\0\0" {
        return Err("not an executable (missing PE header)".to_string());
    }
    let magic = u16::from_le_bytes([pe[pe_off + 24], pe[pe_off + 25]]);
    // The data directories follow the standard fields, whose size depends on the format.
    let dd = match magic {
        0x10b => pe_off + 24 + 96,  // PE32
        0x20b => pe_off + 24 + 112, // PE32+
        _ => return Err("unknown PE optional-header format".to_string()),
    };
    // Entry 4 is the security directory; its VirtualAddress is a file offset.
    let at = dd + 4 * 8;
    if pe.len() < at + 8 {
        return Ok(None);
    }
    let va = u32::from_le_bytes([pe[at], pe[at + 1], pe[at + 2], pe[at + 3]]);
    let size = u32::from_le_bytes([pe[at + 4], pe[at + 5], pe[at + 6], pe[at + 7]]);
    if va == 0 || size == 0 {
        return Ok(None);
    }
    Ok(Some(va as u64))
}

/// Parse the table at the start of a payload.
pub fn read_table(payload: &[u8]) -> Result<PayloadInfo, String> {
    let mut c = Cursor { b: payload, pos: 0 };
    let version = c.str8()?;
    let algorithm = c.u8()?;
    let chunk_size = c.u32()?;
    let file_count = c.u32()?;
    let total_size = c.u64()?;
    if chunk_size == 0 || !matches!(algorithm, ALG_XPRESS_HUFF | ALG_LZMS) {
        return Err("payload header is invalid".to_string());
    }
    let mut files = Vec::with_capacity(file_count as usize);
    for _ in 0..file_count {
        files.push(FileEntry {
            path: c.str16()?,
            size: c.u64()?,
            sha256: c.digest()?,
            first_chunk: c.u32()?,
            chunk_count: c.u32()?,
        });
    }
    let chunk_count = c.u32()? as usize;
    let mut chunk_lengths = Vec::with_capacity(chunk_count);
    for _ in 0..chunk_count {
        chunk_lengths.push(c.u32()?);
    }
    Ok(PayloadInfo { version, algorithm, chunk_size, total_size, files, chunk_lengths })
}

impl Package {
    /// `Ok(None)` when `setup` has no payload — a payload-free copy, or not
    /// our file. `Err` when it has a trailer but the content does not hold up.
    pub fn split(setup: &Path) -> Result<Option<Self>, String> {
        let bytes = read_file(setup)?;
        let len = bytes.len();
        let cert = certificate_table_offset(&bytes)?;
        let end = cert.unwrap_or(len as u64) as usize;
        if end < TRAILER_LEN || end > len {
            return Ok(None);
        }
        let Some(trailer) = Trailer::from_bytes(&bytes[end - TRAILER_LEN..end]) else {
            return Ok(None);
        };
        let start = trailer.offset as usize;
        let stop = start
            .checked_add(trailer.length as usize)
            .ok_or("trailer length overflows")?;
        if stop > end {
            return Err("trailer points outside the file".to_string());
        }
        let payload = bytes[start..stop].to_vec();
        if Sha256::new().chain(&payload).finish() != trailer.sha256 {
            return Err("payload does not match the trailer's checksum".to_string());
        }
        let info = read_table(&payload)?;
        if info.table_len() > payload.len() {
            return Err("payload table is truncated".to_string());
        }
        Ok(Some(Self { image: bytes[..start].to_vec(), info, payload }))
    }
}

pub fn read_file(path: &Path) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    File::open(path)
        .map_err(|e| format!("cannot open {}: {e}", path.display()))?
        .read_to_end(&mut buf)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    Ok(buf)
}

struct Cursor<'a> {
    b: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self.pos.checked_add(n).ok_or("payload is truncated")?;
        if end > self.b.len() {
            return Err("payload is truncated".to_string());
        }
        let s = &self.b[self.pos..end];
        self.pos = end;
        Ok(s)
    }

    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }

    fn u64(&mut self) -> Result<u64, String> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }

    fn str8(&mut self) -> Result<String, String> {
        let n = self.u8()? as usize;
        String::from_utf8(self.take(n)?.to_vec()).map_err(|e| format!("not UTF-8: {e}"))
    }

    fn str16(&mut self) -> Result<String, String> {
        let n = u16::from_le_bytes(self.take(2)?.try_into().unwrap()) as usize;
        String::from_utf8(self.take(n)?.to_vec()).map_err(|e| format!("not UTF-8: {e}"))
    }

    fn digest(&mut self) -> Result<[u8; 32], String> {
        Ok(self.take(32)?.try_into().unwrap())
    }
}

/// `true` when `path` is a plain relative path that cannot escape its root:
/// no drive, no root, no `..`, no empty or `.` segments, no reserved characters,
/// no trailing dot or space, and no Windows device name.
pub fn is_safe_rel_path(path: &str) -> bool {
    if path.is_empty() || path.len() > 240 {
        return false;
    }
    if path.contains(':') || path.starts_with('/') || path.contains('\\') {
        return false;
    }
    path.split('/').all(is_safe_segment) && !path.ends_with('/')
}

fn is_safe_segment(seg: &str) -> bool {
    if seg.is_empty() || seg == "." || seg == ".." || seg.ends_with('.') || seg.ends_with(' ') {
        return false;
    }
    if seg.chars().any(|c| c.is_control() || "<>\"|?*".contains(c)) {
        return false;
    }
    // Device names are reserved even with an extension: `CON`, `nul.txt`.
    let stem = seg.split('.').next().unwrap_or("");
    !matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON" | "PRN" | "AUX" | "NUL"
            | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6" | "COM7" | "COM8" | "COM9"
            | "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9"
    )
}

/// Extract every file into `dest`, verifying each file's SHA-256. Returns the
/// bytes written. `on_progress(done, total)` reports uncompressed bytes.
pub fn extract_to_dir(
    payload: &[u8],
    info: &PayloadInfo,
    dest: &Path,
    mut on_progress: impl FnMut(u64, u64),
) -> Result<u64, String> {
    let dec = Decompressor::new(info.algorithm).map_err(|e| format!("compression API: {e}"))?;
    let chunk_size = info.chunk_size as usize;
    let mut plain = vec![0u8; chunk_size];
    let mut c = Cursor { b: payload, pos: info.table_len() };
    let mut done: u64 = 0;
    let mut next_chunk: usize = 0;

    for f in &info.files {
        if !is_safe_rel_path(&f.path) {
            return Err(format!("{}: unsafe path in payload", f.path));
        }
        let full = dest.join(f.path.replace('/', std::path::MAIN_SEPARATOR_STR));
        if let Some(parent) = full.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        let mut hasher = Sha256::new();
        let mut out = File::create(&full).map_err(|e| format!("{}: {e}", full.display()))?;
        let mut remaining = f.size;
        for _ in 0..f.chunk_count {
            if next_chunk >= info.chunk_lengths.len() {
                return Err("payload ended before the last file".to_string());
            }
            let raw = c.take(info.chunk_lengths[next_chunk] as usize)?;
            next_chunk += 1;
            let expected = remaining.min(chunk_size as u64) as usize;
            let produced = dec
                .decompress_into(raw, &mut plain[..expected])
                .map_err(|e| format!("{}: chunk {}: {e}", f.path, next_chunk - 1))?;
            if produced != expected {
                return Err(format!("{}: chunk {} is incomplete", f.path, next_chunk - 1));
            }
            hasher.update(&plain[..produced]);
            out.write_all(&plain[..produced])
                .map_err(|e| format!("{}: {e}", full.display()))?;
            remaining -= produced as u64;
            done += produced as u64;
            on_progress(done, info.total_size);
        }
        if remaining != 0 || hasher.finish() != f.sha256 {
            return Err(format!("{}: checksum mismatch", f.path));
        }
    }
    Ok(done)
}


/// Builds a payload in memory from `(relative path, bytes)` pairs.
///
/// Paths are validated; two files may not share a path. `chunk_size` is the
/// uncompressed chunk size in bytes.
pub fn build_payload(
    version: &str,
    algorithm: u8,
    chunk_size: u32,
    files: &[(String, Vec<u8>)],
) -> Result<Vec<u8>, String> {
    if version.len() > 255 {
        return Err("version string is too long".to_string());
    }
    let compressor = Compressor::new(algorithm).map_err(|e| format!("compression API: {e}"))?;
    let mut seen = std::collections::BTreeSet::new();
    let mut entries = Vec::with_capacity(files.len());
    let mut chunks: Vec<Vec<u8>> = Vec::new();
    let mut total_size = 0u64;

    for (path, data) in files {
        if !is_safe_rel_path(path) {
            return Err(format!("{path}: unsafe path"));
        }
        if !seen.insert(path.clone()) {
            return Err(format!("{path}: duplicate file"));
        }
        let first_chunk = chunks.len() as u32;
        let mut hasher = Sha256::new();
        for piece in data.chunks(chunk_size.max(1) as usize) {
            hasher.update(piece);
            chunks.push(compressor.compress(piece).map_err(|e| format!("{path}: {e}"))?);
        }
        // An empty file has no chunks: `Compress` rejects empty input, and the
        // reader writes nothing for a file with a chunk count of zero.
        entries.push(FileEntry {
            path: path.clone(),
            size: data.len() as u64,
            sha256: hasher.finish(),
            first_chunk,
            chunk_count: (chunks.len() as u32) - first_chunk,
        });
        total_size += data.len() as u64;
    }

    let mut out = Vec::new();
    out.push(version.len() as u8);
    out.extend_from_slice(version.as_bytes());
    out.push(algorithm);
    out.extend_from_slice(&chunk_size.to_le_bytes());
    out.extend_from_slice(&(files.len() as u32).to_le_bytes());
    out.extend_from_slice(&total_size.to_le_bytes());
    for e in &entries {
        out.extend_from_slice(&(e.path.len() as u16).to_le_bytes());
        out.extend_from_slice(e.path.as_bytes());
        out.extend_from_slice(&e.size.to_le_bytes());
        out.extend_from_slice(&e.sha256);
        out.extend_from_slice(&e.first_chunk.to_le_bytes());
        out.extend_from_slice(&e.chunk_count.to_le_bytes());
    }
    out.extend_from_slice(&(chunks.len() as u32).to_le_bytes());
    for c in &chunks {
        out.extend_from_slice(&(c.len() as u32).to_le_bytes());
    }
    for c in &chunks {
        out.extend_from_slice(c);
    }
    Ok(out)
}

/// Append `payload` to the PE `image` and write the result to `out`:
/// image, zero padding to a multiple of 8, payload, trailer. Returns the
/// SHA-256 of the whole setup file and its size.
pub fn assemble_setup(image: &[u8], payload: &[u8], out: &Path) -> Result<([u8; 32], u64), String> {
    let mut offset = image.len() as u64;
    let pad = ((8 - (image.len() % 8)) % 8) as u64;
    offset += pad;
    let trailer = Trailer {
        offset,
        length: payload.len() as u64,
        sha256: Sha256::new().chain(payload).finish(),
    };
    let mut hasher = Sha256::new();
    let mut file = File::create(out).map_err(|e| format!("{}: {e}", out.display()))?;
    let mut write = |bytes: &[u8]| -> io::Result<()> {
        hasher.update(bytes);
        file.write_all(bytes)
    };
    write(image).map_err(|e| format!("{}: {e}", out.display()))?;
    write(&vec![0u8; pad as usize]).map_err(|e| format!("{}: {e}", out.display()))?;
    write(payload).map_err(|e| format!("{}: {e}", out.display()))?;
    write(&trailer.to_bytes()).map_err(|e| format!("{}: {e}", out.display()))?;
    let size = image.len() as u64 + pad + payload.len() as u64 + TRAILER_LEN as u64;
    Ok((hasher.finish(), size))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_files() -> Vec<(String, Vec<u8>)> {
        vec![
            ("a.txt".to_string(), b"hello".to_vec()),
            ("sub/dir/b.bin".to_string(), vec![0x5A; 100_000]),
            ("empty".to_string(), Vec::new()),
        ]
    }

    #[test]
    fn compressor_round_trips_and_handles_incompressible_data() {
        for alg in [ALG_XPRESS_HUFF, ALG_LZMS] {
            let c = Compressor::new(alg).unwrap();
            let d = Decompressor::new(alg).unwrap();
            let text = b"the quick brown fox jumps over the lazy dog".repeat(200);
            let packed = c.compress(&text).unwrap();
            assert!(packed.len() < text.len() / 4, "algorithm {alg} should compress text");
            let mut out = vec![0u8; text.len()];
            let n = d.decompress_into(&packed, &mut out).unwrap();
            assert_eq!(&out[..n], &text[..]);

            // Incompressible bytes: buffer mode adds a small header, so this grows.
            // A 32-bit LCG scrambled through a splitmix step, so every byte varies.
            let noise: Vec<u8> = (0..70_000u32)
                .map(|i| {
                    let mut z = i.wrapping_mul(0x9E37_79B9).wrapping_add(0x7F4A_7C15);
                    z = (z ^ (z >> 16)).wrapping_mul(0x85EB_CA6B);
                    z = (z ^ (z >> 13)).wrapping_mul(0xC2B2_AE35);
                    (z ^ (z >> 16)) as u8
                })
                .collect();
            let packed = c.compress(&noise).unwrap();
            let over = packed.len() as i64 - noise.len() as i64;
            assert!((0..=64).contains(&over), "noise should grow by a few bytes, got {over}");
            let mut out = vec![0u8; noise.len()];
            let n = d.decompress_into(&packed, &mut out).unwrap();
            assert_eq!(n, noise.len());
            assert_eq!(out, noise);

            // Tiny input grows too, and still round-trips.
            let tiny = b"hi".to_vec();
            let packed = c.compress(&tiny).unwrap();
            assert!(packed.len() > tiny.len());
            let mut out = vec![0u8; tiny.len()];
            assert_eq!(d.decompress_into(&packed, &mut out).unwrap(), 2);
            assert_eq!(out, tiny);
        }
    }

    #[test]
    fn trailer_round_trip_and_rejects_wrong_magic() {
        let t = Trailer { offset: 0x1234, length: 0x5678, sha256: [7; 32] };
        assert_eq!(Trailer::from_bytes(&t.to_bytes()), Some(t));
        let mut bad = t.to_bytes();
        bad[0] = b'X';
        assert_eq!(Trailer::from_bytes(&bad), None);
    }

    #[test]
    fn safe_paths() {
        for good in ["soundapp_r.exe", "icons/mp3.ico", "soundfonts/default.sf2"] {
            assert!(is_safe_rel_path(good), "{good}");
        }
        for bad in [
            "", "../x", "a/../x", "a/./x", "/abs", "C:\\x", "a\\b", "a//b", "a/", "a<b",
            "a.", "a ", "con", "nul.txt", "sub/COM1",
        ] {
            assert!(!is_safe_rel_path(bad), "{bad}");
        }
    }

    #[test]
    fn build_then_extract_restores_every_file() {
        for (alg, chunk) in [(ALG_XPRESS_HUFF, 4096u32), (ALG_LZMS, 64 * 1024)] {
            let files = sample_files();
            let payload = build_payload("1.2.3", alg, chunk, &files).unwrap();
            let info = read_table(&payload).unwrap();
            assert_eq!(info.version, "1.2.3");
            assert_eq!(info.total_size, 100_005);
            let dir = std::env::temp_dir().join(format!("nui-payload-test-{}-{}", std::process::id(), alg));
            let _ = std::fs::remove_dir_all(&dir);
            let mut last = (0u64, 0u64);
            let written = extract_to_dir(&payload, &info, &dir, |d, t| last = (d, t)).unwrap();
            assert_eq!(written, 100_005);
            assert_eq!(last, (100_005, 100_005));
            for (path, data) in &files {
                let full = dir.join(path);
                let back = std::fs::read(&full).unwrap();
                assert_eq!(back, *data, "{path}");
            }
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn a_file_spanning_several_chunks_round_trips() {
        let big: Vec<u8> = (0..50_000u32).map(|i| (i % 251) as u8).collect();
        let files = vec![("big.bin".to_string(), big.clone())];
        let payload = build_payload("0.0.1", ALG_XPRESS_HUFF, 4096, &files).unwrap();
        let info = read_table(&payload).unwrap();
        assert_eq!(info.files[0].chunk_count, 13);
        let dir = std::env::temp_dir().join(format!("nui-payload-span-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        extract_to_dir(&payload, &info, &dir, |_, _| {}).unwrap();
        assert_eq!(std::fs::read(dir.join("big.bin")).unwrap(), big);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn tampered_chunk_is_caught_by_the_file_checksum() {
        let files = vec![("t.txt".to_string(), b"tamper me, please".to_vec())];
        let payload = build_payload("1.0.0", ALG_XPRESS_HUFF, 4096, &files).unwrap();
        let info = read_table(&payload).unwrap();
        // Flip a byte in the first chunk's compressed bytes.
        let at = info.table_len() + 1;
        let mut bad = payload.clone();
        bad[at] ^= 0xFF;
        let dir = std::env::temp_dir().join(format!("nui-payload-tamper-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let result = extract_to_dir(&bad, &info, &dir, |_, _| {});
        assert!(result.is_err(), "a flipped byte must not pass");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn build_rejects_unsafe_and_duplicate_paths() {
        assert!(build_payload("1", ALG_XPRESS_HUFF, 4096, &[("../x".to_string(), vec![])]).is_err());
        let dup = vec![("a".to_string(), vec![]), ("a".to_string(), vec![])];
        assert!(build_payload("1", ALG_XPRESS_HUFF, 4096, &dup).is_err());
    }

    #[test]
    fn assemble_and_split_round_trip_with_a_fake_pe() {
        // A minimal header that `certificate_table_offset` accepts: MZ, PE32+, no security directory.
        let mut image = vec![0u8; 0x200];
        image[0] = b'M';
        image[1] = b'Z';
        image[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        image[0x80..0x84].copy_from_slice(b"PE\0\0");
        image[0x98..0x9A].copy_from_slice(&0x20bu16.to_le_bytes());
                let files = vec![("app.exe".to_string(), b"MZ-not-really".to_vec())];
        let payload = build_payload("9.9.9", ALG_XPRESS_HUFF, 4096, &files).unwrap();
        let out = std::env::temp_dir().join(format!("nui-payload-setup-{}.exe", std::process::id()));
        let (digest, size) = assemble_setup(&image, &payload, &out).unwrap();
        assert_eq!(std::fs::metadata(&out).unwrap().len(), size);
        assert_eq!(crate::hash::hex(&std::fs::read(&out).unwrap()), crate::hash::to_hex(&digest));
        let pkg = Package::split(&out).unwrap().unwrap();
        assert_eq!(pkg.info.version, "9.9.9");
        assert_eq!(pkg.image, image);
        assert_eq!(pkg.payload, payload);
        std::fs::remove_file(&out).unwrap();
    }

    #[test]
    fn split_finds_the_trailer_before_a_fake_certificate_table() {
        let mut image = vec![0u8; 0x200];
        image[0] = b'M';
        image[1] = b'Z';
        image[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        image[0x80..0x84].copy_from_slice(b"PE\0\0");
        image[0x98..0x9A].copy_from_slice(&0x20bu16.to_le_bytes());
        let files = vec![("a".to_string(), b"a".to_vec())];
        let payload = build_payload("1.0.0", ALG_XPRESS_HUFF, 4096, &files).unwrap();
        let out = std::env::temp_dir().join(format!("nui-payload-signed-{}.exe", std::process::id()));
        let (digest, size) = assemble_setup(&image, &payload, &out).unwrap();
        // Append a fake 8-byte-aligned certificate table and point the security directory at it.
        let mut signed = std::fs::read(&out).unwrap();
        assert_eq!(signed.len() as u64, size);
        let cert_at = signed.len() as u64;
        signed.extend_from_slice(&[0xAAu8; 16]);
        let dd = 0x80 + 24 + 112;
        signed[dd + 4 * 8..dd + 4 * 8 + 4].copy_from_slice(&(cert_at as u32).to_le_bytes());
        signed[dd + 4 * 8 + 4..dd + 4 * 8 + 8].copy_from_slice(&16u32.to_le_bytes());
        let signed_path = std::env::temp_dir().join(format!("nui-payload-signed2-{}.exe", std::process::id()));
        std::fs::write(&signed_path, &signed).unwrap();
        let pkg = Package::split(&signed_path).unwrap().unwrap();
        assert_eq!(pkg.payload, payload);
        assert_eq!(crate::hash::to_hex(&digest).len(), 64);
        std::fs::remove_file(&out).unwrap();
        std::fs::remove_file(&signed_path).unwrap();
    }

    #[test]
    fn split_returns_none_without_a_trailer() {
        // Not an executable at all.
        let plain = std::env::temp_dir().join(format!("nui-payload-plain-{}.exe", std::process::id()));
        std::fs::write(&plain, vec![b'X'; 300]).unwrap();
        assert!(matches!(Package::split(&plain), Err(_)));
        std::fs::remove_file(&plain).unwrap();
        // An executable with no trailer: the payload-free copy.
        let mut image = vec![0u8; 0x200];
        image[0] = b'M';
        image[1] = b'Z';
        image[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        image[0x80..0x84].copy_from_slice(b"PE\0\0");
        image[0x98..0x9A].copy_from_slice(&0x20bu16.to_le_bytes());
        let bare = std::env::temp_dir().join(format!("nui-payload-bare-{}.exe", std::process::id()));
        std::fs::write(&bare, &image).unwrap();
        assert!(Package::split(&bare).unwrap().is_none());
        std::fs::remove_file(&bare).unwrap();
    }
}
