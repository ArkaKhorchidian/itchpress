"""Columnar baseline: ITCH messages as typed Parquet tables compressed with zstd.

This models the common "store it columnar, then compress" approach (kdb+ splayed tables,
Parquet, etc.). Each message type becomes a Parquet file with one properly typed column
per ITCH field (dictionary encoding on, zstd on every column). A uint8 column with the
message-type sequence is stored too, since it is needed to restore the original order.

usage:
  cargo run --release --example split -- <file.itch> <split_dir>
  python bench/parquet_bench.py <split_dir> <out_dir> [--level 9]

Prints one TSV line: name, compressed bytes, compress seconds, read-back seconds.
Read-back time only loads the tables into Arrow; it does not rebuild ITCH bytes, which
favours Parquet in the speed comparison.
"""
import argparse
import glob
import os
import re
import time

import numpy as np
import pyarrow as pa
import pyarrow.parquet as pq

HDR = [("stock_locate", 2, "u"), ("tracking", 2, "u"), ("timestamp", 6, "u")]
# (name, width, kind): u = unsigned big-endian int, s = fixed bytes, c = 1-byte code
BODY = {
    "S": [("event_code", 1, "c")],
    "R": [("stock", 8, "s"), ("market_category", 1, "c"), ("fin_status", 1, "c"),
          ("round_lot_size", 4, "u"), ("round_lots_only", 1, "c"), ("issue_class", 1, "c"),
          ("issue_subtype", 2, "s"), ("authenticity", 1, "c"), ("short_sale_threshold", 1, "c"),
          ("ipo_flag", 1, "c"), ("luld_tier", 1, "c"), ("etp_flag", 1, "c"),
          ("etp_leverage", 4, "u"), ("inverse", 1, "c")],
    "H": [("stock", 8, "s"), ("trading_state", 1, "c"), ("reserved", 1, "c"), ("reason", 4, "s")],
    "Y": [("stock", 8, "s"), ("reg_sho_action", 1, "c")],
    "L": [("mpid", 4, "s"), ("stock", 8, "s"), ("primary_mm", 1, "c"), ("mm_mode", 1, "c"),
          ("participant_state", 1, "c")],
    "V": [("level1", 8, "u"), ("level2", 8, "u"), ("level3", 8, "u")],
    "W": [("breached_level", 1, "c")],
    "K": [("stock", 8, "s"), ("release_time", 4, "u"), ("release_qualifier", 1, "c"),
          ("ipo_price", 4, "u")],
    "J": [("stock", 8, "s"), ("ref_price", 4, "u"), ("upper_price", 4, "u"),
          ("lower_price", 4, "u"), ("extension", 4, "u")],
    "h": [("stock", 8, "s"), ("market_code", 1, "c"), ("halt_action", 1, "c")],
    "A": [("order_ref", 8, "u"), ("side", 1, "c"), ("shares", 4, "u"), ("stock", 8, "s"),
          ("price", 4, "u")],
    "F": [("order_ref", 8, "u"), ("side", 1, "c"), ("shares", 4, "u"), ("stock", 8, "s"),
          ("price", 4, "u"), ("mpid", 4, "s")],
    "E": [("order_ref", 8, "u"), ("shares", 4, "u"), ("match", 8, "u")],
    "C": [("order_ref", 8, "u"), ("shares", 4, "u"), ("match", 8, "u"), ("printable", 1, "c"),
          ("price", 4, "u")],
    "X": [("order_ref", 8, "u"), ("shares", 4, "u")],
    "D": [("order_ref", 8, "u")],
    "U": [("orig_ref", 8, "u"), ("new_ref", 8, "u"), ("shares", 4, "u"), ("price", 4, "u")],
    "P": [("order_ref", 8, "u"), ("side", 1, "c"), ("shares", 4, "u"), ("stock", 8, "s"),
          ("price", 4, "u"), ("match", 8, "u")],
    "Q": [("shares", 8, "u"), ("stock", 8, "s"), ("price", 4, "u"), ("match", 8, "u"),
          ("cross_type", 1, "c")],
    "B": [("match", 8, "u")],
    "I": [("paired", 8, "u"), ("imbalance", 8, "u"), ("direction", 1, "c"), ("stock", 8, "s"),
          ("far_price", 4, "u"), ("near_price", 4, "u"), ("ref_price", 4, "u"),
          ("cross_type", 1, "c"), ("variation", 1, "c")],
    "N": [("stock", 8, "s"), ("rpii", 1, "c")],
}
UTYPES = {1: np.uint8, 2: np.uint16, 4: np.uint32, 6: np.uint64, 8: np.uint64}
ROWS = 4_000_000


def column(mat, off, width, kind):
    cols = mat[:, off:off + width]
    if kind == "u":
        v = np.zeros(len(mat), dtype=np.uint64)
        for i in range(width):
            v = (v << np.uint64(8)) | cols[:, i].astype(np.uint64)
        return pa.array(v.astype(UTYPES[width]))
    if kind == "c":
        return pa.array(cols[:, 0].copy())
    return pa.array(np.ascontiguousarray(cols).view(f"S{width}").ravel(), type=pa.binary(width))


def convert(path, out_path, level):
    m = re.search(r"type_([0-9a-f]{2})_len(\d+)\.bin$", path)
    t, width = chr(int(m.group(1), 16)), int(m.group(2))
    fields = HDR + BODY.get(t, [])
    if sum(w for _, w, _ in fields) + 1 != width:
        fields = [("raw", width - 1, "s")]  # unknown type or unexpected length
    writer = None
    with open(path, "rb") as f:
        while True:
            buf = f.read(ROWS * width)
            if not buf:
                break
            mat = np.frombuffer(buf, dtype=np.uint8).reshape(-1, width)
            off, cols = 1, {}
            for name, w, kind in fields:
                cols[name] = column(mat, off, w, kind)
                off += w
            table = pa.table(cols)
            if writer is None:
                writer = pq.ParquetWriter(out_path, table.schema, compression="zstd",
                                          compression_level=level, use_dictionary=True)
            writer.write_table(table, row_group_size=1 << 20)
    writer.close()


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("split_dir")
    ap.add_argument("out_dir")
    ap.add_argument("--level", type=int, default=9)
    a = ap.parse_args()
    os.makedirs(a.out_dir, exist_ok=True)
    t0 = time.time()
    outs = []
    for p in sorted(glob.glob(os.path.join(a.split_dir, "type_*.bin"))):
        o = os.path.join(a.out_dir, os.path.basename(p).replace(".bin", ".parquet"))
        convert(p, o, a.level)
        outs.append(o)
    types = np.fromfile(os.path.join(a.split_dir, "types.bin"), dtype=np.uint8)
    o = os.path.join(a.out_dir, "types.parquet")
    pq.write_table(pa.table({"type": types}), o, compression="zstd", compression_level=a.level,
                   row_group_size=1 << 24)
    outs.append(o)
    tc = time.time() - t0
    total = sum(os.path.getsize(x) for x in outs)
    t0 = time.time()
    for x in outs:  # stream row groups so full trading days fit in memory
        for _ in pq.ParquetFile(x).iter_batches(batch_size=1 << 20):
            pass
    tr = time.time() - t0
    print(f"parquet+zstd-{a.level}\t{total}\t{tc:.1f}\t{tr:.1f}", flush=True)


if __name__ == "__main__":
    main()
