import time
t0 = time.perf_counter()
parts = []
for i in range(50000):
    parts.append("item-%d" % i)
out = ",".join(parts)
t1 = time.perf_counter()
print("len =", len(out))
print("time", t1 - t0)
