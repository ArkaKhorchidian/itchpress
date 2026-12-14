use std::fs::File;
use std::io::{BufReader, BufWriter};
use std::process::exit;
use std::time::Instant;

use itchpress::container::Stats;
use itchpress::file::{compress, decompress, Options};
use itchpress::streams::{stream_name, N_STREAMS};

const USAGE: &str = "\
itchpress - lossless, order-book-aware compression for NASDAQ ITCH 5.0

usage:
  itchpress c <in.itch> <out.itchz> [-l LEVEL] [-t THREADS] [--stats]
  itchpress d <in.itchz> <out.itch> [-t THREADS]

options:
  -l LEVEL    zstd level used for each stream (1-22, default 19)
  -t THREADS  worker threads (default: all cores)
  --stats     print a per-stream size breakdown";

fn die(msg: &str) -> ! {
    eprintln!("{msg}\n\n{USAGE}");
    exit(2)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 4 {
        die("missing arguments");
    }
    let mut opts = Options::default();
    let mut show_stats = false;
    let mut i = 4;
    while i < args.len() {
        let val = |i: usize| {
            args.get(i + 1)
                .cloned()
                .unwrap_or_else(|| die("missing value"))
        };
        match args[i].as_str() {
            "-l" => {
                opts.level = val(i).parse().unwrap_or_else(|_| die("bad level"));
                i += 1;
            }
            "-t" => {
                opts.threads = val(i).parse().unwrap_or_else(|_| die("bad thread count"));
                i += 1;
            }
            "--stats" => show_stats = true,
            other => die(&format!("unknown option {other}")),
        }
        i += 1;
    }
    // File::create truncates the output before a single byte of the input has been read,
    // so `itchpress c day.itch day.itch` would destroy the input.
    if let (Ok(a), Ok(b)) = (
        std::fs::canonicalize(&args[2]),
        std::fs::canonicalize(&args[3]),
    ) {
        if a == b {
            die(&format!(
                "{}: input and output are the same file; refusing to overwrite it",
                args[2]
            ));
        }
    }
    let open = |p: &str| {
        BufReader::with_capacity(
            1 << 24,
            File::open(p).unwrap_or_else(|e| die(&format!("{p}: {e}"))),
        )
    };
    let create = |p: &str| {
        BufWriter::with_capacity(
            1 << 24,
            File::create(p).unwrap_or_else(|e| die(&format!("{p}: {e}"))),
        )
    };
    let t0 = Instant::now();
    match args[1].as_str() {
        "c" => {
            let mut stats = Stats::default();
            let sum = compress(open(&args[2]), create(&args[3]), opts, &mut stats)
                .unwrap_or_else(|e| die(&format!("compress failed: {e}")));
            let out = std::fs::metadata(&args[3]).map(|m| m.len()).unwrap_or(1);
            let secs = t0.elapsed().as_secs_f64();
            eprintln!(
                "{} msgs: {} -> {} bytes ({:.2}x) in {:.1}s ({:.1} MB/s)",
                sum.messages,
                sum.bytes_in,
                out,
                sum.bytes_in as f64 / out as f64,
                secs,
                sum.bytes_in as f64 / 1e6 / secs
            );
            if show_stats {
                let mut ids: Vec<usize> = (0..N_STREAMS).filter(|&i| stats.raw[i] > 0).collect();
                ids.sort_by_key(|&i| std::cmp::Reverse(stats.comp[i]));
                eprintln!(
                    "{:<30} {:>14} {:>14} {:>7}  codec",
                    "stream", "raw bytes", "compressed", "share"
                );
                for i in ids {
                    let codec = ["zstd", "rc-fast", "rc-full", "rc-bytes"]
                        .get(stats.codec[i] as usize)
                        .unwrap_or(&"?");
                    eprintln!(
                        "{:<30} {:>14} {:>14} {:>6.1}%  {}",
                        stream_name(i),
                        stats.raw[i],
                        stats.comp[i],
                        100.0 * stats.comp[i] as f64 / out as f64,
                        codec
                    );
                }
            }
        }
        "d" => {
            let n = decompress(open(&args[2]), create(&args[3]), opts.threads)
                .unwrap_or_else(|e| die(&format!("decompress failed: {e}")));
            let secs = t0.elapsed().as_secs_f64();
            eprintln!(
                "{} bytes in {:.1}s ({:.0} MB/s)",
                n,
                secs,
                n as f64 / 1e6 / secs
            );
        }
        other => die(&format!("unknown command {other}")),
    }
}
