#!/usr/bin/env python3
"""Which raw-buffer dwords a translated program uses as integers: JSON lines {"ud", "off" (the slot,
as slots.py), "dword", "int"} for loads at constant offsets, and a count for dynamic ones. A value
counts as an integer when its i32 bitcast feeds integer arithmetic, compares or indices rather than
only a float bitcast (phase 0 harness, docs/metal/DIRECT_BACKEND_PLAN.md)."""
import json
import re
import sys

defs, uses = {}, {}
for line in open(sys.argv[1]):
    s = line.split(';')[0].strip()
    m = re.match(r'(%\d+) = (.*)', s)
    if m:
        defs[m.group(1)] = m.group(2)
    for u in re.findall(r'%\d+', s):
        if not m or u != m.group(1):
            uses.setdefault(u, []).append(s)


def slot_of(h):
    m = re.match(r'call %dx.types.Handle @dx.op.annotateHandle\(i32 216, %dx.types.Handle (%\d+)', defs[h])
    c = defs[m.group(1)]
    if 'createHandleFromBinding' in c:
        return None
    idx = re.search(r'createHandleFromHeap\(i32 218, i32 (%\d+)', c).group(1)
    sel = re.match(r'select i1 \S+, i32 2097151, i32 (%\d+)', defs[idx])
    sh = re.match(r'lshr i32 (%\d+), 5', defs[sel.group(1)])
    add = re.match(r'add i32 (%\d+), (-?\d+)', defs[sh.group(1)])
    ev = re.match(r'extractvalue %dx.types.CBufRet.i32 (%\d+), (\d)', defs[add.group(1)])
    reg = int(re.search(r'i32 59, %dx.types.Handle %\d+, i32 (\d+)', defs[ev.group(1)]).group(1))
    return reg * 4 + int(ev.group(2)), int(add.group(2))


def const(v):
    """v's value when it folds to a constant, else None."""
    if re.fullmatch(r'-?\d+', v):
        return int(v)
    m = re.match(r'(add|mul|shl|or) i32 ([^,]+), (\S+)$', defs.get(v, ''))
    if not m:
        return None
    a, b = const(m.group(2)), const(m.group(3))
    if a is None or b is None:
        return None
    return {'add': a + b, 'mul': a * b, 'shl': a << (b & 31), 'or': a | b}[m.group(1)] & 0xffffffff


def is_int(v, depth=0):
    """Whether i32 value v reaches integer use (through phis and selects)."""
    if depth > 6:
        return False
    for u in uses.get(v, []):
        if re.match(r'%\d+ = bitcast i32 ', u):
            continue
        if re.match(r'%\d+ = (phi|select) ', u):
            d = u.split(' =')[0]
            if is_int(d, depth + 1):
                return True
            continue
        if 'textureStore' in u or 'rawBufferStore' in u:
            continue
        return True
    return False


out, dyn = {}, [0, 0]
for v, rhs in defs.items():
    m = re.match(r'call %dx.types.ResRet.f32 @dx.op.rawBufferLoad.f32\(i32 139, %dx.types.Handle (%\d+), i32 (\S+), i32 \S+, i8 (\d+)', rhs)
    if not m:
        continue
    slot = slot_of(m.group(1))
    for u in uses.get(v, []):
        e = re.match(r'(%\d+) = extractvalue %dx.types.ResRet.f32 %\d+, (\d)', u)
        if not e:
            continue
        ints = any(is_int(re.match(r'(%\d+) =', b).group(1)) for b in uses.get(e.group(1), [])
                   if re.match(r'%\d+ = bitcast float %\d+ to i32', b))
        off = const(m.group(2))
        if off is None:
            dyn[ints] += 1
        elif slot is not None:
            key = (slot, off // 4 + int(e.group(2)))
            out[key] = out.get(key, False) or ints
for ((ud, off), dw), ints in sorted(out.items()):
    print(json.dumps({'ud': ud, 'off': off, 'dword': dw, 'int': ints}))
print(f'dynamic loads: float {dyn[0]} int {dyn[1]}', file=sys.stderr)
