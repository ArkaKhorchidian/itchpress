#!/usr/bin/env bash
# Reproduce the README benchmarks on a Nasdaq TotalView-ITCH 5.0 sample file.
#
#   1. Download a sample day from Nasdaq yourself, e.g.
#        https://emi.nasdaq.com/ITCH/Nasdaq%20ITCH/12302019.NASDAQ_ITCH50.gz
#   2. gunzip it:   gzip -dc 12302019.NASDAQ_ITCH50.gz > day.itch
#   3. run:         bench/run.sh day.itch
#
# Requires: cargo, python3 with `zstandard`, `pyarrow` and `numpy`, xz, gzip.
# Everything is written under bench/out/ (git-ignored). Nothing here uploads data.
set -euo pipefail

IN=${1:?usage: bench/run.sh <file.itch>}
ROOT=$(cd "$(dirname "$0")/.." && pwd)
OUT=$ROOT/bench/out
mkdir -p "$OUT"
cargo build --release --quiet --manifest-path "$ROOT/Cargo.toml" --examples
BIN=$ROOT/target/release/itchpress

secs() { # run a command quietly, print elapsed seconds
  local t0 t1
  t0=$(date +%s.%N)
  "$@" >/dev/null 2>&1
  t1=$(date +%s.%N)
  awk -v a="$t0" -v b="$t1" 'BEGIN { print b - a }'
}
size() { stat -c %s "$1"; }
IN_BYTES=$(size "$IN")
row() { # name bytes compress_secs decompress_secs
  awk -v n="$1" -v b="$2" -v c="$3" -v d="$4" -v i="$IN_BYTES" \
    'BEGIN { printf "%-24s %14d %7.2fx %9.1f MB/s %9.1f MB/s\n", n, b, i/b, i/1e6/c, i/1e6/d }'
}

echo "input: $IN ($IN_BYTES bytes)"
printf "%-24s %14s %8s %14s %14s\n" codec bytes ratio compress decompress

c=$(secs "$BIN" c "$IN" "$OUT/x.itchz")
d=$(secs "$BIN" d "$OUT/x.itchz" "$OUT/x.out")
cmp "$IN" "$OUT/x.out" || { echo "itchpress round trip FAILED"; exit 1; }
row itchpress "$(size "$OUT/x.itchz")" "$c" "$d"
rm -f "$OUT/x.out"

for lvl in "6" "9"; do
  c=$(secs sh -c "gzip -$lvl -c '$IN' > '$OUT/x.gz'")
  d=$(secs sh -c "gzip -dc '$OUT/x.gz' > /dev/null")
  row "gzip -$lvl" "$(size "$OUT/x.gz")" "$c" "$d"
done
rm -f "$OUT/x.gz"

for args in "3" "19 --long"; do
  python3 "$ROOT/bench/zstd_bench.py" "$IN" $args |
    awk -F'\t' '{ printf "%-24s %14d %7.2fx %9.1f MB/s %9.1f MB/s\n", $1, $3, $4, $5, $6 }'
done

if [ "${SKIP_XZ:-0}" != 1 ]; then
  c=$(secs sh -c "xz -9 -T2 -c '$IN' > '$OUT/x.xz'")
  d=$(secs sh -c "xz -dc '$OUT/x.xz' > /dev/null")
  row "xz -9" "$(size "$OUT/x.xz")" "$c" "$d"
  rm -f "$OUT/x.xz"
fi

"$ROOT/target/release/examples/split" "$IN" "$OUT/split"
python3 "$ROOT/bench/parquet_bench.py" "$OUT/split" "$OUT/parquet" --level 9 |
  awk -F'\t' -v i="$IN_BYTES" '{ printf "%-24s %14d %7.2fx %9.1f MB/s %9.1f MB/s (read only)\n", $1, $2, i/$2, i/1e6/$3, i/1e6/$4 }'
rm -rf "$OUT/split" "$OUT/parquet"
