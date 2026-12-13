#!/usr/bin/env python3
"""The heap slots a translated program reads, from its DXIL disassembly, as JSON lines:
{"ud": user-data dword, "off": byte offset, "kind": DXIL resource kind (with the UAV bit 0x1000),
"fmt": annotateHandle's second word,
"cmp": read with a comparison sampler}. The slot index is (user data + off) >> 5, as the console's
32-byte descriptors (phase 0 harness, docs/metal/DIRECT_BACKEND_PLAN.md)."""
import json
import re
import sys

defs = {}
for line in open(sys.argv[1]):
    m = re.match(r'\s*(%\d+) = (.*)', line)
    if m:
        defs[m.group(1)] = m.group(2)
cmp_handles = set(re.findall(r'sampleCmpLevelZero.f32\(i32 65, %dx.types.Handle (%\d+)', '\n'.join(defs.values())))
seen, cmp, dynamic = {}, set(), 0
for v, rhs in defs.items():
    m = re.match(r'call %dx.types.Handle @dx.op.annotateHandle\(i32 216, %dx.types.Handle (%\d+), %dx.types.ResourceProperties \{ i32 (\d+), i32 (\d+) \}', rhs)
    if not m or 'createHandleFromHeap' not in defs.get(m.group(1), ''):
        continue
    idx = re.search(r'createHandleFromHeap\(i32 218, i32 (%\d+)', defs[m.group(1)]).group(1)
    sel = re.match(r'select i1 \S+, i32 2097151, i32 (%\d+)', defs[idx])
    sh = re.match(r'lshr i32 (%\d+), 5', defs[sel.group(1)])
    add = re.match(r'add i32 (%\d+), (-?\d+)', defs[sh.group(1)]) if sh else None
    ev = re.match(r'extractvalue %dx.types.CBufRet.i32 (%\d+), (\d)', defs[add.group(1)]) if add else None
    if not ev:
        dynamic += 1  # an index the program computes from data: the harness's default entries
        continue
    reg = int(re.search(r'cbufferLoadLegacy.i32\(i32 59, %dx.types.Handle %\d+, i32 (\d+)', defs[ev.group(1)]).group(1))
    key = (reg * 4 + int(ev.group(2)), int(add.group(2)))
    kind = (int(m.group(2)), int(m.group(3)))
    if key in seen and seen[key] != kind:
        print(f'slot {key} as {seen[key]} and {kind}', file=sys.stderr)
    seen[key] = kind
    if v in cmp_handles:
        cmp.add(key)
for (ud, off), (kind, fmt) in sorted(seen.items()):
    print(json.dumps({'ud': ud, 'off': off, 'kind': kind, 'fmt': fmt, 'cmp': (ud, off) in cmp}))
if dynamic:
    print(f'{dynamic} handles at computed heap indices', file=sys.stderr)
