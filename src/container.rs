//! On-disk format and block-level (de)compression.
//!
//! ```text
//! file   := MAGIC block* END
//! block  := 0x01 nmsgs:u32le nstreams:u16le stream*
//! stream := id:u16le raw_len:u64le comp_len:u64le zstd_frame
//! END    := 0x00
//! ```
//!
//! Blocks bound memory use; the model state carries across blocks, so compression
//! keeps all of its context. Within a block, streams are compressed independently and
//! in parallel.

use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use crate::itch::{fixed_len, HEADER_LEN};
use crate::streams::{N_STREAMS, S_BODY};

pub const MAGIC: &[u8; 8] = b"ITCHPZ01";
pub const BLOCK_MSGS: u32 = 8_000_000;
pub const WINDOW_LOG: u32 = 27;

/// Row width of a body stream, if the id is one.
pub fn body_width(id: usize) -> Option<usize> {
    if id >= S_BODY {
        fixed_len((id - S_BODY) as u8).map(|l| l - HEADER_LEN)
    } else {
        None
    }
}

/// Row-major fixed-width records to column-major, so each field's bytes sit together.
pub fn transpose(data: &[u8], w: usize) -> Vec<u8> {
    let rows = data.len() / w;
    let mut out = vec![0u8; data.len()];
    for r in 0..rows {
        for c in 0..w {
            out[c * rows + r] = data[r * w + c];
        }
    }
    out
}

pub fn untranspose(data: &[u8], w: usize) -> Vec<u8> {
    let rows = data.len() / w;
    let mut out = vec![0u8; data.len()];
    for r in 0..rows {
        for c in 0..w {
            out[r * w + c] = data[c * rows + r];
        }
    }
    out
}

pub fn zcompress(data: &[u8], level: i32) -> Vec<u8> {
    let mut enc = zstd::stream::Encoder::new(Vec::new(), level).unwrap();
    enc.long_distance_matching(true).unwrap();
    enc.window_log(WINDOW_LOG).unwrap();
    enc.include_checksum(false).unwrap();
    enc.write_all(data).unwrap();
    enc.finish().unwrap()
}

pub fn zdecompress(data: &[u8], raw_len: usize) -> io::Result<Vec<u8>> {
    let mut dec = zstd::stream::Decoder::new(data)?;
    dec.window_log_max(WINDOW_LOG)?;
    let mut out = Vec::with_capacity(raw_len);
    dec.read_to_end(&mut out)?;
    Ok(out)
}

/// Run `f` over `items` on `threads` workers, keeping results in input order.
pub fn par_map<T: Sync, R: Send>(items: &[T], threads: usize, f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let slots: Vec<Mutex<Option<R>>> = items.iter().map(|_| Mutex::new(None)).collect();
    std::thread::scope(|sc| {
        for _ in 0..threads.max(1) {
            sc.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= items.len() {
                    break;
                }
                *slots[i].lock().unwrap() = Some(f(&items[i]));
            });
        }
    });
    slots.into_iter().map(|s| s.into_inner().unwrap().unwrap()).collect()
}

/// Per-stream size accounting, for `--stats`.
pub struct Stats {
    pub raw: Vec<u64>,
    pub comp: Vec<u64>,
}

impl Default for Stats {
    fn default() -> Self {
        Stats { raw: vec![0; N_STREAMS], comp: vec![0; N_STREAMS] }
    }
}

/// Compress and write one block, draining `streams`.
pub fn write_block(
    out: &mut impl Write,
    nmsgs: u32,
    streams: &mut [Vec<u8>],
    level: i32,
    threads: usize,
    stats: &mut Stats,
) -> io::Result<()> {
    let mut items: Vec<(usize, Vec<u8>)> = Vec::new();
    for (id, s) in streams.iter_mut().enumerate() {
        if s.is_empty() {
            continue;
        }
        let mut data = std::mem::take(s);
        if let Some(w) = body_width(id) {
            data = transpose(&data, w);
        }
        items.push((id, data));
    }
    // Largest streams first so the slow ones start early.
    items.sort_by_key(|(_, d)| std::cmp::Reverse(d.len()));
    let comp = par_map(&items, threads, |(_, d)| zcompress(d, level));

    out.write_all(&[1u8])?;
    out.write_all(&nmsgs.to_le_bytes())?;
    out.write_all(&(items.len() as u16).to_le_bytes())?;
    for ((id, raw), c) in items.iter().zip(&comp) {
        out.write_all(&(*id as u16).to_le_bytes())?;
        out.write_all(&(raw.len() as u64).to_le_bytes())?;
        out.write_all(&(c.len() as u64).to_le_bytes())?;
        out.write_all(c)?;
        stats.raw[*id] += raw.len() as u64;
        stats.comp[*id] += c.len() as u64 + 18;
    }
    Ok(())
}

pub fn write_end(out: &mut impl Write) -> io::Result<()> {
    out.write_all(&[0u8])
}

/// Read the next block: `None` at the end marker, else (message count, decoded streams).
pub fn read_block(r: &mut impl Read, threads: usize) -> io::Result<Option<(u32, Vec<Vec<u8>>)>> {
    let mut kind = [0u8; 1];
    r.read_exact(&mut kind)?;
    match kind[0] {
        0 => return Ok(None),
        1 => {}
        _ => return Err(io::Error::new(io::ErrorKind::InvalidData, "bad block marker")),
    }
    let mut b2 = [0u8; 2];
    let mut b4 = [0u8; 4];
    let mut b8 = [0u8; 8];
    r.read_exact(&mut b4)?;
    let nmsgs = u32::from_le_bytes(b4);
    r.read_exact(&mut b2)?;
    let n = u16::from_le_bytes(b2) as usize;
    let mut comp = Vec::with_capacity(n);
    for _ in 0..n {
        r.read_exact(&mut b2)?;
        let id = u16::from_le_bytes(b2) as usize;
        if id >= N_STREAMS {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "bad stream id"));
        }
        r.read_exact(&mut b8)?;
        let raw_len = u64::from_le_bytes(b8) as usize;
        r.read_exact(&mut b8)?;
        let mut c = vec![0u8; u64::from_le_bytes(b8) as usize];
        r.read_exact(&mut c)?;
        comp.push((id, raw_len, c));
    }
    let decoded = par_map(&comp, threads, |(id, raw_len, c)| -> io::Result<Vec<u8>> {
        let d = zdecompress(c, *raw_len)?;
        Ok(match body_width(*id) {
            Some(w) => untranspose(&d, w),
            None => d,
        })
    });
    let mut streams = vec![Vec::new(); N_STREAMS];
    for ((id, _, _), d) in comp.iter().zip(decoded) {
        streams[*id] = d?;
    }
    Ok(Some((nmsgs, streams)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transpose_roundtrip() {
        let data: Vec<u8> = (0..60u8).collect();
        let t = transpose(&data, 6);
        assert_eq!(&t[..10], &[0, 6, 12, 18, 24, 30, 36, 42, 48, 54]);
        assert_eq!(untranspose(&t, 6), data);
    }
}
