#!/usr/bin/env bash
# Run the Trine test suite: behaviour tests, rejection tests and `tri test`.
set -u
cd "$(dirname "$0")"
TRI=./target/release/tri
pass=0
fail=0

echo "--- behaviour tests"
for f in tests/0*.tri; do
  exp="${f%.tri}.expected"
  [ -f "$exp" ] || continue
  out=$("$TRI" run "$f" 2>&1)
  if [ "$out" == "$(cat "$exp")" ]; then
    pass=$((pass + 1)); echo "ok   $f"
  else
    fail=$((fail + 1)); echo "FAIL $f"
    diff <(printf '%s\n' "$out") "$exp" | head -12
  fi
done

echo "--- rejection tests (the compiler must say no)"
for f in tests/fail/*.tri; do
  c="${f%.tri}.contains"
  [ -f "$c" ] || continue
  want=$(cat "$c")
  out=$("$TRI" check "$f" 2>&1)
  if [ -n "$out" ] && printf '%s' "$out" | grep -qF "$want"; then
    pass=$((pass + 1)); echo "ok   $f"
  else
    fail=$((fail + 1)); echo "FAIL $f (expected an error containing: $want)"
    printf '%s\n' "$out" | head -6
  fi
done

echo "--- tri test"
out=$("$TRI" test tests/suite.tri 2>&1)
printf '%s\n' "$out"
if printf '%s' "$out" | grep -q "5 passed, 1 failed"; then
  pass=$((pass + 1)); echo "ok   tests/suite.tri"
else
  fail=$((fail + 1)); echo "FAIL tests/suite.tri"
fi

echo
echo "$pass passed, $fail failed"
[ "$fail" -eq 0 ]
