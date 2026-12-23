#!/usr/bin/env python3
"""A program's static samplers (translate's `TRANSLATE_HOST=1` .host.txt) as the Metal sampler states
the host makes of them (crates/silica-gpu/src/descriptor/metal.rs `sampler_args`), one JSON line each:
{"min", "mag", "mip", "s", "t", "r", "compare", "aniso", "lod_min", "lod_max", "border"} in MTLSampler*
values, for the phase 0 harness (docs/metal/DIRECT_BACKEND_PLAN.md)."""
import json
import re
import sys

# D3D12_COMPARISON_FUNC (1 never .. 8 always) as MTLCompareFunction (never 0, less 1, equal 2,
# less-equal 3, greater 4, not-equal 5, greater-equal 6, always 7).
COMPARE = {1: 0, 2: 1, 3: 2, 4: 3, 5: 4, 6: 5, 7: 6, 8: 7}
# D3D12 address modes (wrap 1, mirror 2, clamp 3, border 4, mirror once 5) as Metal's.
ADDRESS = {1: 2, 2: 3, 4: 5, 5: 1}

text = open(sys.argv[1]).read()
for m in re.finditer(r'StaticSampler \{ filter: (\d+), address: \[(\d+), (\d+), (\d+)\], mip_lod_bias: [-\d.]+, '
                     r'max_anisotropy: (\d+), comparison: (\d+), border: (\d+), min_lod: ([\d.]+), max_lod: ([\d.]+) \}', text):
    f, a0, a1, a2, aniso, cmp, border, lmin, lmax = m.groups()
    f = int(f)
    linear = lambda bit: f >> bit & 1  # noqa: E731
    anisotropic = f & 0x40 != 0
    border = int(border)
    print(json.dumps({
        'min': 1 if anisotropic else linear(4),
        'mag': 1 if anisotropic else linear(2),
        'mip': 1 + linear(0),
        's': ADDRESS.get(int(a0), 0), 't': ADDRESS.get(int(a1), 0), 'r': ADDRESS.get(int(a2), 0),
        'compare': COMPARE[int(cmp)] if f & 0x180 == 0x80 else 0,
        'aniso': min(max(int(aniso), 1), 16) if anisotropic else 1,
        'lod_min': float(lmin), 'lod_max': float(lmax),
        # Transparent black 0, opaque black 1, opaque white 2 (D3D12_STATIC_BORDER_COLOR 0, 1|3, 2|4).
        'border': {1: 1, 3: 1, 2: 2, 4: 2}.get(border, 0),
    }))
