#!/usr/bin/env python3
"""All compute programs of a run log with SILICA_METAL_GPU_TIMES=2 ranked by GPU time: ms per 5 s window over all
windows of the log's second half, and µs per dispatch.  ranking.py <log> [top=40]"""
import re
import sys

log = re.sub(r'\x1b\[[0-9;]*m', '', open(sys.argv[1], errors='replace').read())
top = int(sys.argv[2]) if len(sys.argv) > 2 else 40
handles = dict(re.findall(r'compute pipeline made handle=(0x[0-9a-f]+) shaders=\[compute ([0-9a-f]+)', log))
lines = re.findall(r'by pipeline (0x[0-9a-f]+): ([\d.]+) ms \(exclusive [\d.]+\) in \d+ encoders .*?, (\d+) dispatches', log)
lines = lines[len(lines) // 2:]
windows = max(1, len(re.findall(r'metal frame summary', log)) // 2)
tot = {}
for h, ms, d in lines:
    k = handles.get(h, h)
    a = tot.setdefault(k, [0.0, 0])
    a[0] += float(ms)
    a[1] += int(d)
for k, (ms, d) in sorted(tot.items(), key=lambda x: -x[1][0])[:top]:
    print(f'{k:18} {ms:8.1f} ms total {ms / max(d, 1) * 1000:8.1f} us/dispatch {d:6d} dispatches')
