#!/usr/bin/env bash
# Trine vs CPython on two jobs, plus a measurement of `tri check`.
set -u
cd "$(dirname "$0")"
TRI=../target/release/tri

bestof3() {
  for _ in 1 2 3; do
    "$@" 2>&1 | tail -1 | awk '{print $NF}'
  done | awk 'NR==1 { m = $1 + 0 } { if ($1 + 0 < m) m = $1 + 0 } END { printf "%.4f", m }'
}

echo "== runtime (best of 3)"
for job in loop strings; do
  tp=$(bestof3 python3 "$job.py")
  tt=$(bestof3 "$TRI" run "$job.tri")
  ratio=$(awk -v a="$tp" -v b="$tt" 'BEGIN { printf "%.1f", a / b }')
  echo "   $job: python3 ${tp}s, trine ${tt}s -> trine is ${ratio}x faster"
done

echo
echo "== checking (a 1,500-function / 10,504-line program, best of 3)"
[ -f big.tri ] || python3 gen_big.py
"$TRI" rust big.tri > /tmp/trine-big.rs

ms() {  # milliseconds for a command, best of 3
  local best=999999999 t0 t1
  for _ in 1 2 3; do
    t0=$(date +%s%N)
    "$@" > /dev/null 2>&1
    t1=$(date +%s%N)
    local d=$(( (t1 - t0) / 1000000 ))
    [ "$d" -lt "$best" ] && best=$d
  done
  echo "$best"
}

chk=$(ms "$TRI" check big.tri)
meta=$(ms rustc --edition 2021 --emit=metadata -o /tmp/trine-big.rmeta /tmp/trine-big.rs)
echo "   tri check            : ${chk} ms   (parse + infer + capabilities)"
echo "   rustc type-check only: ${meta} ms   (the same program, after codegen)"
awk -v a="$meta" -v b="$chk" 'BEGIN { printf "   -> tri check is %.1fx faster than rustc here\n", a / b }'
