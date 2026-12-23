#!/usr/bin/env python3
"""Frame-level numbers of run logs: median gpu_ms and fps of the last N frame summaries with no pipelines waiting,
and (with SILICA_METAL_GPU_TIMES) the median 5 s totals of compute and of render passes at the render size.
    frame.py <log> [<log> ...]"""
import re
import statistics
import sys

for f in sys.argv[1:]:
    t = re.sub(r'\x1b\[[0-9;]*m', '', open(f, errors='replace').read())
    rows = re.findall(r'metal frame summary.*', t)
    ok = [r for r in rows if re.search(r'pipelines_waiting=0\b', r)] or rows
    last = ok[-24:]
    g = [float(x) for r in last for x in re.findall(r'gpu_ms=([0-9.]+)', r)]
    fps = [float(x) for r in last for x in re.findall(r'fps=([0-9.]+)', r)]
    rp = [float(x) for x in re.findall(r'render passes by size \(5 s\): 1120x624 \d+ passes \d+ draws ([0-9.]+) ms', t)][-20:]
    med = lambda v: statistics.median(v) if v else float('nan')  # noqa: E731
    print(f'{f}: gpu_ms {med(g):.1f}  fps {med(fps):.2f}  1120x624 render ms/5s {med(rp):.0f}  ({len(last)} summaries)')
