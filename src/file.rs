//! Whole-file compression and decompression over ITCH BinaryFILE streams.

use std::io::{self, Read, Write};

use crate::container::{read_block, write_block, write_end, Stats, BLOCK_MSGS, MAGIC};
use crate::decode::Decoder;
use crate::encode::Encoder;
use crate::streams::S_TAIL;

#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// zstd level for every stream.
    pub level: i32,
    pub threads: usize,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            level: 19,
            threads: std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1),
        }
    }
}

#[derive(Debug, Default)]
pub struct Summary {
    pub messages: u64,
    pub bytes_in: u64,
}

fn read_full(r: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut got = 0;
    while got < buf.len() {
        match r.read(&mut buf[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(got)
}

/// Compress a length-prefixed ITCH stream. Trailing partial messages are kept verbatim.
pub fn compress(
    mut r: impl Read,
    mut w: impl Write,
    opts: Options,
    stats: &mut Stats,
) -> io::Result<Summary> {
    w.write_all(MAGIC)?;
    let mut enc = Encoder::new();
    let mut sum = Summary::default();
    let mut msg = vec![0u8; 65536];
    loop {
        let mut lb = [0u8; 2];
        let got = read_full(&mut r, &mut lb)?;
        if got < 2 {
            enc.streams[S_TAIL].extend_from_slice(&lb[..got]);
            break;
        }
        let n = u16::from_be_bytes(lb) as usize;
        let got = read_full(&mut r, &mut msg[..n])?;
        if got < n {
            enc.streams[S_TAIL].extend_from_slice(&lb);
            enc.streams[S_TAIL].extend_from_slice(&msg[..got]);
            break;
        }
        enc.push(&msg[..n]);
        sum.bytes_in += 2 + n as u64;
        sum.messages += 1;
        if enc.pending >= BLOCK_MSGS {
            write_block(&mut w, enc.pending, &mut enc.streams, opts.level, opts.threads, stats)?;
            enc.pending = 0;
        }
    }
    sum.bytes_in += enc.streams[S_TAIL].len() as u64;
    write_block(&mut w, enc.pending, &mut enc.streams, opts.level, opts.threads, stats)?;
    write_end(&mut w)?;
    w.flush()?;
    Ok(sum)
}

/// Decompress back to the exact original bytes. Returns bytes written.
pub fn decompress(mut r: impl Read, mut w: impl Write, threads: usize) -> io::Result<u64> {
    let mut magic = [0u8; 8];
    r.read_exact(&mut magic)?;
    if &magic != MAGIC {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "not an itchpress file"));
    }
    let mut dec = Decoder::new();
    let mut m = Vec::with_capacity(65536);
    let mut out = 0u64;
    while let Some((nmsgs, streams)) = read_block(&mut r, threads)? {
        dec.load(streams);
        for _ in 0..nmsgs {
            dec.next(&mut m)?;
            w.write_all(&(m.len() as u16).to_be_bytes())?;
            w.write_all(&m)?;
            out += 2 + m.len() as u64;
        }
        w.write_all(dec.tail())?;
        out += dec.tail().len() as u64;
    }
    w.flush()?;
    Ok(out)
}
