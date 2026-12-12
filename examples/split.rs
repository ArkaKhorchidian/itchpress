//! Split an ITCH 5.0 file into one fixed-width record file per message type, plus the
//! sequence of message types (so the original interleaving can be restored).
//! Used by bench/parquet_bench.py to build the columnar baseline.
//!
//! usage: cargo run --release --example split -- <file.itch> <out_dir>

use std::collections::HashMap;
use std::fs::{create_dir_all, File};
use std::io::{BufReader, BufWriter, Read, Write};

fn main() -> std::io::Result<()> {
    let mut args = std::env::args().skip(1);
    let (inp, out) = match (args.next(), args.next()) {
        (Some(i), Some(o)) => (i, o),
        _ => {
            eprintln!("usage: split <file.itch> <out_dir>");
            std::process::exit(2);
        }
    };
    create_dir_all(&out)?;
    let mut r = BufReader::with_capacity(1 << 24, File::open(inp)?);
    let mut types = BufWriter::with_capacity(1 << 22, File::create(format!("{out}/types.bin"))?);
    let mut files: HashMap<(u8, usize), BufWriter<File>> = HashMap::new();
    let mut buf = vec![0u8; 65536];
    loop {
        let mut lb = [0u8; 2];
        if r.read_exact(&mut lb).is_err() {
            break;
        }
        let n = u16::from_be_bytes(lb) as usize;
        if n == 0 || r.read_exact(&mut buf[..n]).is_err() {
            break;
        }
        let t = buf[0];
        types.write_all(&[t])?;
        let f = match files.entry((t, n)) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e) => {
                let name = format!("{out}/type_{t:02x}_len{n}.bin");
                e.insert(BufWriter::with_capacity(1 << 22, File::create(name)?))
            }
        };
        f.write_all(&buf[..n])?;
    }
    types.flush()?;
    for f in files.values_mut() {
        f.flush()?;
    }
    Ok(())
}
