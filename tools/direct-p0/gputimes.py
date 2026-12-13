#!/usr/bin/env python3
"""Per-program GPU time from a run log with WINMAC_METAL_GPU_TIMES=2 (the bridge's 5 s "by pipeline" lines),
over the last N windows: ms per 5 s window and per dispatch, for the programs named (hash prefixes).
    gputimes.py <log> [windows=24] [hash ...]"""
import re
import sys

log = open(sys.argv[1], errors='replace').read()
log = re.sub(r'\x1b\[[0-9;]*m', '', log)
args = sys.argv[2:]
n = int(args.pop(0)) if args and args[0].isdigit() else 24
want = args or ['8bbcbda6', '776d835d', '940c2635', 'be6ce5d8', '922e1d0e']
handles = {}
for m in re.finditer(r'compute pipeline made handle=(0x[0-9a-f]+) shaders=\[compute ([0-9a-f]+)', log):
    handles[m.group(1)] = m.group(2)
direct = set(re.findall(r'WINMAC_DIRECT_MSL: compute program fnv ([0-9a-f]+)', log))
fnv = dict(re.findall(r'compute pipeline (0x[0-9a-f]+) dxil \d+ bytes fnv ([0-9a-f]+)', log))
rows = {}
for m in re.finditer(r'by pipeline (0x[0-9a-f]+): ([\d.]+) ms \(exclusive [\d.]+\) in \d+ encoders .*?, (\d+) dispatches', log):
    h = handles.get(m.group(1), '')
    for w in want:
        if h.startswith(w):
            rows.setdefault(w, []).append((float(m.group(2)), int(m.group(3)), m.group(1)))
gpu = [float(x) for x in re.findall(r'metal frame summary.*?gpu_ms=([0-9.]+)', log)]
print(f'{sys.argv[1]}: gpu_ms median of last 24 summaries {sorted(gpu[-24:])[len(gpu[-24:]) // 2] if gpu else 0:.1f}')
for w in want:
    r = rows.get(w, [])[-n:]
    if not r:
        print(f'  {w}: no rows')
        continue
    ms, disp = sum(x[0] for x in r), sum(x[1] for x in r)
    used = 'MSL' if fnv.get(r[-1][2]) in direct else 'converter'
    print(f'  {w} ({used}): {ms / len(r):6.1f} ms per 5 s window, {ms / max(disp, 1) * 1000:7.1f} us per dispatch ({len(r)} windows)')
