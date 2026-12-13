#!/usr/bin/env bash
# Record the README demo for real: runs each command, logs its exact output and timing.
#   docs/demo/record.sh day.itch > session.log
#   python3 docs/demo/render.py session.log docs/demo.gif
set -uo pipefail
IN=${1:?usage: record.sh <file.itch>}
cd "$(dirname "$IN")"
F=$(basename "$IN")
run() {
  echo "CMD	$1"
  s=$(date +%s.%N)
  bash -c "$1" 2>&1 | sed 's/^/OUT	/'
  e=$(date +%s.%N)
  awk -v a="$s" -v b="$e" 'BEGIN { printf "TIME\t%.1f\n", b - a }'
}
run "du -h --apparent-size $F"
run "itchpress c $F ${F%.itch}.itchz"
run "itchpress d ${F%.itch}.itchz restored.itch"
run "cmp $F restored.itch && echo identical"
run "du -h --apparent-size ${F%.itch}.itchz"
rm -f "${F%.itch}.itchz" restored.itch
