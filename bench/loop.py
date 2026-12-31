import time
t0 = time.perf_counter()
total = 0
for i in range(2000000):
    total = total + i * i % 100000
t1 = time.perf_counter()
print("result =", total)
print("time", t1 - t0)
