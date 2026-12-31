#!/usr/bin/env python3
"""Generate bench/big.tri: a large program used to measure `tri check`."""
n = 1500
out = []
for i in range(n):
    out += [
        f"func f{i}(a: int, b: int) -> int:",
        f"    let c = a * {i + 1} + b",
        "    if c > 100:",
        "        return c - 100",
        "    return c",
        "",
    ]
out.append("func main() -> int needs io:")
out.append("    let total = 0")
for i in range(n):
    out.append(f"    total = total + f{i}({i}, 2)")
out.append('    print("total = {total}")')
out.append("    return 0")
open("bench/big.tri", "w").write("\n".join(out) + "\n")
