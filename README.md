# itchpress

**Lossless, order-book-aware compression for Nasdaq TotalView-ITCH 5.0.**

General-purpose compressors see ITCH as bytes. itchpress sees it as an order book: the
encoder and decoder each replay every message into an identical model of the book, so
anything the book already knows (which stock an execution belongs to, what price it
traded at, whether a cancel removes the whole order, which order number comes next)
is never stored. Only the surprise is.

On a full trading day of real Nasdaq data (268.7M messages, 8.25 GB), itchpress
produces a file **64% smaller than Nasdaq's own gzip, 53% smaller than zstd at its
strongest setting and 52% smaller than columnar Parquet + zstd**, and decompresses it
back byte for byte.

| full trading day, 2019-12-30 | size | ratio | itchpress is |
|---|---:|---:|---:|
| **itchpress** | **1.29 GB** | **6.42x** | |
| Parquet + zstd (typed columns) | 2.69 GB | 3.07x | 52% smaller |
| zstd -19 --long=27 | 2.75 GB | 3.00x | 53% smaller |
| zstd -3 | 3.30 GB | 2.50x | 61% smaller |
| gzip (the file Nasdaq distributes) | 3.52 GB | 2.34x | 64% smaller |

That is 4.8 bytes per message, down from 30.7.

![itchpress compressing and restoring a full trading day](docs/demo.gif)

<sub>A real recording on a 2 vCPU VM (long waits shown as time-lapse). Recreate it with
`docs/demo/record.sh`.</sub>

## Install

```sh
cargo install --git https://github.com/ArkaKhorchidian/itchpress
```

## Usage

```sh
itchpress c day.itch day.itchz           # compress
itchpress d day.itchz day.itch           # decompress (byte-identical)
itchpress c day.itch day.itchz --stats   # per-stream size breakdown
```

Input is the standard ITCH 5.0 BinaryFILE format (each message prefixed with a 2-byte
big-endian length), i.e. what you get after `gunzip` on Nasdaq's historical files.

| option | meaning |
|---|---|
| `-l LEVEL` | zstd level for streams where zstd wins (1-22, default 19) |
| `-t THREADS` | worker threads (default: all cores) |
| `--stats` | print which stream costs what, and which codec it chose |

It is also a library: `itchpress::file::{compress, decompress}` work on any
`Read`/`Write`.

## How it works

```
ITCH message ──► shared order-book model ──► prediction residuals ──► one stream per field
                  (same on both sides)                                 │
                                                       ┌───────────────┴──────────────┐
                                                  zstd │ range coder (fast) │ range coder (full)
                                                       └──────── smallest wins ───────┘
```

**1. A model both sides agree on.** The encoder and decoder each maintain the live
order book (reference → stock, side, shares, price, plus each stock's live orders in
arrival order), the highest order reference seen,
the last match number, the last timestamp, the last price per stock *and side*, and a
move-to-front list of active stocks. After every message both sides update it
identically, so predictions cost nothing to transmit.

**2. Code residuals, not fields.** For each message only what the model couldn't
predict is written:

| field | stored as | why it's small |
|---|---|---|
| order targeted by an execution / cancel / delete / replace | its stock's recency rank, then its rank among that stock's live orders (newest first) | activity is bursty and orders die young: ~10 bits, vs ~14 for "n adds ago" and far more for raw reference numbers |
| shares executed / cancelled | shares left resting (0 = full fill) | most executions and cancels take the whole order |
| new order reference | delta from the highest reference + 4 | references advance in steps of 4 |
| stock of a new order | move-to-front rank over recently active stocks | new orders follow activity in the same name |
| price of a new order | delta from last price on the same stock and side, in cents | quotes cluster near the last quote |
| price of an execution with price / a replace | delta from the resting order's price | |
| match number | delta from last + 1 | almost always 0 |
| shares | round lots of 100, odd-lot remainder in its own stream | |
| timestamp | delta from the previous message | |

**3. Columnar streams, best codec per stream.** Each field family goes to its own
stream, and each stream is coded every way that might work, keeping the smallest:
zstd, an adaptive binary range coder for integers (two modes), or an order-2 context
range coder for bytes. The integer coder (LZMA-style, with fast- and slow-adapting
probabilities mixed) codes each value's bit length with context from the previous
value's, which captures bursts such as a sweep executing against many orders within
microseconds, then models the leading mantissa bits. The byte coder predicts each
message type from the two before it.

**4. Always lossless.** Any message the model can't express exactly (unknown message
type, unexpected length, a reference to an order not in the book, a ticker that doesn't
match the directory) is stored verbatim in a fallback stream. The model is updated from
the actual bytes either way, so a single surprise never desynchronizes it.

**5. Blocks and threads.** Messages are processed in blocks of 8M with the model carried
across blocks. Modeling one block overlaps with entropy-coding the previous one, and
streams within a block are coded in parallel.

### Where the bytes go

Full trading day, from `itchpress c day.itch day.itchz --stats`:

| what | compressed | share |
|---|---:|---:|
| timestamps | 560.2 MB | 43.6% |
| references to live orders (stock rank + rank in stock) | 214.8 MB | 16.7% |
| new order references | 167.2 MB | 13.0% |
| stock of new orders | 92.2 MB | 7.2% |
| prices | 84.6 MB | 6.6% |
| share counts | 63.7 MB | 5.0% |
| message types | 51.1 MB | 4.0% |
| buy/sell side | 14.2 MB | 1.1% |
| imbalance (NOII) and other message bodies | 22.8 MB | 1.8% |
| everything else (tracking numbers, MPIDs, match numbers, flags) | 15.2 MB | 1.2% |

What's left is mostly irreducible: nanosecond timestamp jitter, and gaps in order
references (Nasdaq assigns references to orders that never appear in the feed).

## Benchmarks

**Data:** the Nasdaq TotalView-ITCH 5.0 sample file for 2019-12-30 from Nasdaq's public
sample directory: 8,251,407,909 bytes uncompressed, 268,744,780 messages.
**Machine:** 2 vCPU cloud VM, 7 GB RAM. Codecs get 2 threads where they support them.
Every itchpress result was verified byte for byte against the original (the full day
decompresses to an identical SHA-256).

**Full trading day: size.**

| codec | bytes | ratio |
|---|---:|---:|
| **itchpress** (default, `-l 19`) | **1,285,927,404** | **6.42x** |
| **itchpress** `-l 3` (34.5 MB/s compress) | **1,314,700,024** | **6.28x** |
| Parquet + zstd-9 | 2,685,689,837 | 3.07x |
| zstd -19 --long=27 | 2,749,543,675 | 3.00x |
| zstd -3 | 3,303,738,411 | 2.50x |
| gzip (as distributed by Nasdaq) | 3,524,013,057 | 2.34x |

**Size and speed on the first 1.5 GB of the day** (pre-market through the first ~40
minutes of regular trading), measured on an otherwise idle machine so every codec gets
the same conditions:

| codec | bytes | ratio | compress | decompress |
|---|---:|---:|---:|---:|
| **itchpress** (default, `-l 19`) | **235,284,510** | **6.38x** | 11.7 MB/s | 48.9 MB/s |
| **itchpress** `-l 3` | **237,966,418** | **6.30x** | 32.1 MB/s | 58.5 MB/s |
| xz -9 | 444,106,016 | 3.38x | 2.2 MB/s | 57.4 MB/s |
| Parquet + zstd-9 | 479,026,691 | 3.13x | 45.2 MB/s | 750 MB/s* |
| zstd -19 --long=27 | 489,756,812 | 3.06x | 2.5 MB/s | 492 MB/s |
| zstd -3 | 584,846,110 | 2.56x | 272.8 MB/s | 694 MB/s |
| gzip -9 | 616,483,087 | 2.43x | 1.8 MB/s | 155.8 MB/s |
| gzip -6 | 628,557,946 | 2.39x | 13.7 MB/s | 163.6 MB/s |

\* Parquet's decompression figure only reads the tables into Arrow; it doesn't rebuild
ITCH messages.

On the full day, itchpress decompressed at 51 MB/s (8.25 GB in 2 min 43 s).

Notes:
- zstd runs through libzstd (`bench/zstd_bench.py`, same library as the CLI);
  `--long=27` enables long-distance matching with a 128 MiB window.
- The Parquet baseline stores each message type as a typed Parquet table (one column
  per ITCH field, dictionary encoding, zstd level 9) plus the message-type sequence
  needed to restore ordering. This is the "store it columnar, then compress" approach
  used by tick databases.
- itchpress is single-pass and streaming. Peak memory on the full day was about 1.1 GB
  compressing and 1.0 GB decompressing (one block of streams in flight plus the live
  order book).

### Reproduce

```sh
# download a sample day from Nasdaq yourself (several GB):
#   https://emi.nasdaq.com/ITCH/Nasdaq%20ITCH/
gzip -dc 12302019.NASDAQ_ITCH50.gz > day.itch
pip install zstandard pyarrow numpy
bench/run.sh day.itch            # SKIP_XZ=1 to skip the slow xz run
```

## File format

```
file   := "ITCHPZ01" block* 0x00
block  := 0x01 nmsgs:u32 nstreams:u16 stream*
stream := id:u16 codec:u8 raw_len:u64 n_vals:u64 comp_len:u64 payload
codec  := 0 zstd | 1 range-coded integers (fast) | 2 range-coded integers (full)
```

All integers little-endian. The format is not yet stable and may change before 1.0.

## Limitations

- ITCH 5.0 BinaryFILE only (no MoldUDP64/SoupBinTCP framing, no other venues yet).
- Decompression (~50 MB/s here) is about 10x slower than zstd's. The order-book replay
  is inherently sequential and its cost is dominated by memory latency into a book
  with millions of live orders. If you read the same day many times, decompress once.
- The decoder assumes well-formed input and is not hardened against maliciously crafted
  `.itchz` files.

## Data and licensing

This repository contains **no market data**. Tests use synthetic, randomly generated
ITCH-shaped messages, and the README reports only aggregate measurements (file sizes,
ratios, throughput). Nasdaq ITCH data belongs to Nasdaq and is subject to its terms; to
reproduce the benchmarks, download the sample files from Nasdaq directly and don't
commit them (the `.gitignore` blocks common market-data file types).

Not affiliated with or endorsed by Nasdaq, Inc. "Nasdaq" and "TotalView-ITCH" are
trademarks of Nasdaq, Inc.

## License

MIT
