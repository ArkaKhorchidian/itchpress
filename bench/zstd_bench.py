"""Streaming zstd baseline using libzstd (same library as the zstd CLI).

usage: python bench/zstd_bench.py <file> <level> [--long] [--threads N]

Streams the input so files larger than RAM work. Prints one TSV line:
name, original bytes, compressed bytes, ratio, compress MB/s, decompress MB/s.
"""
import argparse
import io
import os
import tempfile
import time

import zstandard as zstd

ap = argparse.ArgumentParser()
ap.add_argument("path")
ap.add_argument("level", type=int)
ap.add_argument("--long", action="store_true", help="long-distance matching, 128 MiB window")
ap.add_argument("--threads", type=int, default=2)
a = ap.parse_args()

CHUNK = 1 << 24
params = zstd.ZstdCompressionParameters.from_level(
    a.level,
    enable_ldm=a.long,
    window_log=27 if a.long else 0,
    threads=a.threads,
)
size = os.path.getsize(a.path)
with tempfile.NamedTemporaryFile(dir=os.path.dirname(os.path.abspath(a.path)), suffix=".zst") as tmp:
    t0 = time.time()
    with open(a.path, "rb") as src, open(tmp.name, "wb") as dst:
        zstd.ZstdCompressor(compression_params=params).copy_stream(src, dst, read_size=CHUNK, write_size=CHUNK)
    tc = time.time() - t0
    comp = os.path.getsize(tmp.name)
    t0 = time.time()
    with open(tmp.name, "rb") as src:
        r = zstd.ZstdDecompressor(max_window_size=1 << 27).stream_reader(src, read_size=CHUNK)
        n = 0
        while True:
            b = r.read(CHUNK)
            if not b:
                break
            n += len(b)
    td = time.time() - t0
    assert n == size, (n, size)
name = f"zstd -{a.level}" + (" --long=27" if a.long else "")
print(f"{name}\t{size}\t{comp}\t{size / comp:.2f}\t{size / 1e6 / tc:.1f}\t{size / 1e6 / td:.0f}", flush=True)
