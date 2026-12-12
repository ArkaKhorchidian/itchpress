//! Whole-file compression and decompression over ITCH BinaryFILE streams.

use std::io::{self, Read, Write};
use std::sync::mpsc::sync_channel;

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
            threads: std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1),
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
///
/// The model pass runs on the calling thread while a second thread entropy-codes and
/// writes the previous block, so the two stages overlap.
pub fn compress(
    mut r: impl Read,
    mut w: impl Write + Send,
    opts: Options,
    stats: &mut Stats,
) -> io::Result<Summary> {
    w.write_all(MAGIC)?;
    let (tx, rx) = sync_channel::<(u32, Vec<Vec<u8>>)>(1);
    std::thread::scope(|sc| {
        let writer = sc.spawn(move || -> io::Result<()> {
            for (n, mut streams) in rx {
                write_block(&mut w, n, &mut streams, opts.level, opts.threads, stats)?;
            }
            write_end(&mut w)?;
            w.flush()
        });
        let mut enc = Encoder::new();
        let mut sum = Summary::default();
        let mut msg = vec![0u8; 65536];
        let send = |enc: &mut Encoder| {
            let fresh = vec![Vec::new(); enc.streams.len()];
            let streams = std::mem::replace(&mut enc.streams, fresh);
            let ok = tx.send((enc.pending, streams)).is_ok();
            enc.pending = 0;
            ok
        };
        let read_result: io::Result<()> = (|| {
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
                if enc.pending >= BLOCK_MSGS && !send(&mut enc) {
                    break; // writer failed; its error is reported below
                }
            }
            Ok(())
        })();
        sum.bytes_in += enc.streams[S_TAIL].len() as u64;
        send(&mut enc);
        drop(tx);
        writer.join().expect("writer thread panicked")?;
        read_result?;
        Ok(sum)
    })
}

/// Decompress back to the exact original bytes. Returns bytes written.
///
/// A reader thread decodes the next block's streams while the calling thread replays the
/// model over the current one.
pub fn decompress(mut r: impl Read + Send, mut w: impl Write, threads: usize) -> io::Result<u64> {
    let mut magic = [0u8; 8];
    r.read_exact(&mut magic)?;
    if &magic != MAGIC {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "not an itchpress file",
        ));
    }
    let (tx, rx) = sync_channel::<io::Result<(u32, Vec<Vec<u8>>)>>(1);
    std::thread::scope(|sc| {
        sc.spawn(move || loop {
            match read_block(&mut r, threads) {
                Ok(Some(b)) => {
                    if tx.send(Ok(b)).is_err() {
                        return;
                    }
                }
                Ok(None) => return,
                Err(e) => {
                    let _ = tx.send(Err(e));
                    return;
                }
            }
        });
        let mut dec = Decoder::new();
        let mut m = Vec::with_capacity(65536);
        let mut out = 0u64;
        for block in rx {
            let (nmsgs, streams) = block?;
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
    })
}
