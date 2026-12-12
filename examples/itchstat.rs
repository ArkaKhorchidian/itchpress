//! Summarize an ITCH 5.0 file: message counts by type and an hourly byte/message profile.
//!
//! usage: cargo run --release --example itchstat -- <file.itch>

use std::fs::File;
use std::io::{BufReader, Read};

fn main() -> std::io::Result<()> {
    let path = std::env::args()
        .nth(1)
        .expect("usage: itchstat <file.itch>");
    let mut r = BufReader::with_capacity(1 << 24, File::open(path)?);
    let mut counts = [0u64; 256];
    let mut hour_msgs = [0u64; 25];
    let mut hour_first_offset = [u64::MAX; 25];
    let (mut off, mut total) = (0u64, 0u64);
    let mut buf = vec![0u8; 65536];
    loop {
        let mut lb = [0u8; 2];
        if r.read_exact(&mut lb).is_err() {
            break;
        }
        let n = u16::from_be_bytes(lb) as usize;
        if r.read_exact(&mut buf[..n]).is_err() {
            break;
        }
        if n > 0 {
            counts[buf[0] as usize] += 1;
        }
        if n >= 11 {
            let ts = u64::from_be_bytes([0, 0, buf[5], buf[6], buf[7], buf[8], buf[9], buf[10]]);
            let h = ((ts / 3_600_000_000_000) as usize).min(24);
            hour_msgs[h] += 1;
            hour_first_offset[h] = hour_first_offset[h].min(off);
        }
        off += 2 + n as u64;
        total += 1;
    }
    println!("{total} messages, {off} bytes\n\ntype  count");
    let mut types: Vec<usize> = (0..256).filter(|&t| counts[t] > 0).collect();
    types.sort_by_key(|&t| std::cmp::Reverse(counts[t]));
    for t in types {
        println!(
            "{:>4}  {:>12}  {:>5.1}%",
            t as u8 as char,
            counts[t],
            100.0 * counts[t] as f64 / total as f64
        );
    }
    println!("\nhour  messages      first byte offset");
    for h in 0..25 {
        if hour_msgs[h] > 0 {
            println!("{h:>4}  {:>12}  {:>16}", hour_msgs[h], hour_first_offset[h]);
        }
    }
    Ok(())
}
