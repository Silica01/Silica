#!/usr/bin/env python3
"""Phase 0 of docs/metal/DIRECT_BACKEND_PLAN.md: one translated compute program's DXIL disassembly
(`dxc-d3dmetal -dumpbin`) as Metal Shading Language, mechanically, so it can be timed against what
Apple's converter makes of the same module.

    ll2msl.py <program.ll> <out.metal> [--fma] [--nostores] [--stub=A-B [--keep]]

Bindings are the converter's own (the unchanged host): resource heap at buffer 0 (constant address
space, as the converter reads it), top-level argument buffer at buffer 2 (the root constants, the
view-stride table's address, the static-sampler table's address), heap entries as
`IRDescriptorTableEntry` (gpuVA, textureViewID, metadata). Raw buffer addresses are read as integers
and cast: a pointer-typed field in a struct the heap is also read through as textures crashes Apple's
backend compiler ("unable to legalize instruction ... inttoptr").

Float operations follow the converter's output (its AIR): FMad as fma (`--fma`), the DXIL intrinsics
as `fast::` functions, plain arithmetic and compares without fast-math (compile with
MTLMathModeSafe). Static samplers are read from the table the host binds, as the converter does (constexpr samplers
were as fast and differed in a few texels).
Texture1D is a one-row 2D texture sampled at y = 0.5, as the converter takes it.

Debugging: `--stub=A-B` replaces loads and samples whose result is %A..%B-1 with zero (`--keep`: all
others instead), `--nostores` drops texture stores.

Only the subset this program family uses is covered; anything else stops with an error.
"""
import re
import sys

sys.path.insert(0, __import__('os').path.dirname(__file__))
from llparse import parse  # noqa: E402

FMA = '--fma' in sys.argv
GUARDS = '--guards' in sys.argv
STUB = next((tuple(map(int, a[7:].split('-'))) for a in sys.argv if a.startswith('--stub=')), None)

TYPES = {'i1': 'bool', 'i8': 'uchar', 'i16': 'ushort', 'i32': 'uint', 'i64': 'ulong', 'half': 'half',
         'float': 'float', 'double': 'double'}

# Resource kinds (DXIL ResourceKind) with the UAV bit (0x1000) of annotateHandle's first word.
TEX = {
    # Texture1D: a 2D texture of one row, as the converter takes it (sampled at y = 0.5).
    1: ('texture2d<float>', 'T2D'),
    2: ('texture2d<float>', 'T2D'),
    4: ('texture3d<float>', 'T3D'),
    7: ('texture2d_array<float>', 'T2DA'),
    0x1002: ('texture2d<float, access::read_write>', 'RWT2D'),
    0x1004: ('texture3d<float, access::read_write>', 'RWT3D'),
}


class Out:
    def __init__(self):
        self.lines = []
        self.depth = 1

    def __call__(self, s):
        self.lines.append('    ' * self.depth + s)


def val(tok):
    """An operand: `%N`, an integer, `true`/`false`, `undef`, a float literal."""
    tok = tok.strip()
    if tok.startswith('%'):
        return 'v' + tok[1:]
    if tok in ('true', 'false'):
        return tok
    if tok == 'undef' or tok == 'zeroinitializer':
        return '0'
    if re.fullmatch(r'-?\d+', tok):
        n = int(tok)
        return f'{n & 0xffffffff}u' if -2**31 <= n < 2**32 else f'{n & 0xffffffffffffffff}ul'
    if tok.startswith('0x'):
        import struct
        d = struct.unpack('>d', bytes.fromhex(tok[2:].rjust(16, '0')))[0]
        return f'as_type<float>({struct.unpack("<I", struct.pack("<f", d))[0]}u)'
    if re.fullmatch(r'-?[\d.]+e[+-]\d+', tok):
        return f'{float(tok)!r}f'
    raise SystemExit(f'operand {tok!r}')


def split_args(s):
    """Top-level comma split of a call's argument list."""
    out, depth, cur = [], 0, ''
    for ch in s:
        if ch in '{(':
            depth += 1
        elif ch in '})':
            depth -= 1
        if ch == ',' and depth == 0:
            out.append(cur.strip())
            cur = ''
        else:
            cur += ch
    if cur.strip():
        out.append(cur.strip())
    return out


def arg_val(a):
    """`type value` -> value expression."""
    return val(a.split()[-1])


class Translator:
    def __init__(self, path):
        self.globals, self.blocks, self.by = parse(path)
        self.order = {b.name: i for i, b in enumerate(self.blocks)}
        self.decls = {}  # var -> type
        self.handles = {}  # var -> ('heap', index expr) | ('bind', class, slot)
        self.ptrs = {}  # getelementptr var -> the array it indexes
        self.alts = 0  # heap_alt<k> bases needed
        self.kinds = {}  # var -> (props kind, props word 2)
        self.phis = {}  # block -> [(var, type, [(value, pred)])]
        self.ret_only = set()
        self.code = None
        self.waterfalls = 0
        self.body = {}  # block -> emitted lines for its instructions
        self.exit_vars = 0
        self.defs = {}
        for line in open(path):
            m = re.match(r'\s*(%\d+) = (.*)', line.split(';')[0])
            if m:
                self.defs[m.group(1)] = m.group(2).strip()
        self.slot_types = {}  # slot key -> entry structs it is read as, in order
        self.collect = False

    # ---- instructions -------------------------------------------------------------------------
    def decl(self, var, ty):
        self.decls[var] = ty

    def inst(self, s, o):
        m = re.match(r'(%\d+) = (.*)$', s)
        dest, rhs = (m.group(1), m.group(2)) if m else (None, s)
        d = val(dest) if dest else None
        op = rhs.split()[0]
        if op == 'phi':
            return  # handled on edges
        if op == 'call':
            return self.call(d, rhs, o)
        if op == 'bitcast':
            mm = re.match(r'bitcast (\S+) (\S+) to (\S+)', rhs)
            src_ty, x, ty = mm.groups()
            self.decl(d, TYPES[ty])
            o(f'{d} = as_type<{TYPES[ty]}>({val(x)});' if src_ty != ty else f'{d} = {val(x)};')
            return
        if op in ('add', 'sub', 'mul', 'and', 'or', 'xor', 'shl', 'lshr', 'ashr', 'udiv', 'urem'):
            mm = re.match(r'(\w+)(?: nuw| nsw| exact)* (\S+) ([^,]+), (.+)$', rhs)
            _, ty, a, b = mm.groups()
            a, b = val(a), val(b)
            t = TYPES[ty]
            self.decl(d, t)
            if ty == 'i1':
                sym = {'and': '&&', 'or': '||', 'xor': '!='}[op]
                o(f'{d} = {a} {sym} {b};')
            elif op == 'ashr':
                st = 'long' if ty == 'i64' else 'int'
                o(f'{d} = as_type<{t}>(as_type<{st}>({a}) >> {b});')
            else:
                sym = {'add': '+', 'sub': '-', 'mul': '*', 'and': '&', 'or': '|', 'xor': '^', 'shl': '<<',
                       'lshr': '>>', 'udiv': '/', 'urem': '%'}[op]
                o(f'{d} = {t}({a} {sym} {b});')
            return
        if op in ('fadd', 'fsub', 'fmul', 'fdiv', 'frem'):
            mm = re.match(r'(\w+)((?: \w+)*?) (half|float|double) ([^,]+), (.+)$', rhs)
            _, flags, ty, a, b = mm.groups()
            if flags.strip():
                raise SystemExit(f'fast-math flags {flags}')
            self.decl(d, TYPES[ty])
            sym = {'fadd': '+', 'fsub': '-', 'fmul': '*', 'fdiv': '/'}[op]
            o(f'{d} = {val(a)} {sym} {val(b)};')
            return
        if op == 'fneg':
            mm = re.match(r'fneg (\S+) (\S+)', rhs)
            self.decl(d, TYPES[mm.group(1)])
            o(f'{d} = -{val(mm.group(2))};')
            return
        if op == 'icmp':
            mm = re.match(r'icmp (\w+) (\S+) ([^,]+), (.+)$', rhs)
            cc, ty, a, b = mm.groups()
            a, b = val(a), val(b)
            self.decl(d, 'bool')
            if cc[0] == 's':
                st = 'long' if ty == 'i64' else 'int'
                a, b = f'as_type<{st}>({a})', f'as_type<{st}>({b})'
            sym = {'eq': '==', 'ne': '!=', 'ugt': '>', 'uge': '>=', 'ult': '<', 'ule': '<=', 'sgt': '>', 'sge': '>=',
                   'slt': '<', 'sle': '<='}[cc]
            o(f'{d} = {a} {sym} {b};')
            return
        if op == 'fcmp':
            mm = re.match(r'fcmp(?: \w+)*? (\w+) (half|float|double) ([^,]+), (.+)$', rhs)
            cc, ty, a, b = mm.groups()
            a, b = val(a), val(b)
            self.decl(d, 'bool')
            e = {
                'oeq': f'{a} == {b}', 'ogt': f'{a} > {b}', 'oge': f'{a} >= {b}', 'olt': f'{a} < {b}',
                'ole': f'{a} <= {b}', 'one': f'({a} < {b} || {a} > {b})', 'ord': f'!(isnan({a}) || isnan({b}))',
                'uno': f'(isnan({a}) || isnan({b}))', 'ueq': f'!({a} < {b} || {a} > {b})', 'ugt': f'!({a} <= {b})',
                'uge': f'!({a} < {b})', 'ult': f'!({a} >= {b})', 'ule': f'!({a} > {b})', 'une': f'{a} != {b}',
                'true': 'true', 'false': 'false'}[cc]
            o(f'{d} = {e};')
            return
        if op == 'select':
            mm = re.match(r'select i1 ([^,]+), (\S+) ([^,]+), \S+ (.+)$', rhs)
            c, ty, a, b = mm.groups()
            self.decl(d, TYPES[ty])
            o(f'{d} = {val(c)} ? {val(a)} : {val(b)};')
            return
        if op in ('zext', 'sext', 'trunc', 'sitofp', 'uitofp', 'fptosi', 'fptoui', 'fpext', 'fptrunc'):
            mm = re.match(r'\w+ (\S+) (\S+) to (\S+)', rhs)
            fty, x, ty = mm.groups()
            x = val(x)
            t = TYPES[ty]
            self.decl(d, t)
            if op == 'sext':
                if fty == 'i1':
                    o(f'{d} = {x} ? {t}(~0ul) : {t}(0);')
                else:
                    st = {'i32': 'int', 'i16': 'short', 'i8': 'char'}[fty]
                    tt = {'uint': 'int', 'ulong': 'long', 'ushort': 'short'}[t]
                    o(f'{d} = as_type<{t}>({tt}(as_type<{st}>({x})));')
            elif op == 'sitofp':
                st = {'i32': 'int', 'i64': 'long', 'i16': 'short'}[fty]
                o(f'{d} = {t}(as_type<{st}>({x}));')
            elif op == 'fptosi':
                st = {'uint': 'int', 'ulong': 'long', 'ushort': 'short'}[t]
                o(f'{d} = as_type<{t}>({st}({x}));')
            else:
                o(f'{d} = {t}({x});')
            return
        if op == 'extractvalue':
            mm = re.match(r'extractvalue \S+ (%\d+), (\d+)', rhs)
            src, k = mm.groups()
            k = int(k)
            base = self.decls[val(src)]
            self.decl(d, 'uint' if base.startswith('uint') else 'float')
            o(f'{d} = {val(src)}.{"xyzw"[k]};' if k < 4 else f'{d} = 0;')
            return
        if op == 'getelementptr':
            # An element of a constant table (@code) or of a threadgroup array (@exchange...): the pointer is
            # kept as (array, index) and used by the load or store.
            mm = re.match(r'getelementptr (?:inbounds )?\[\d+ x i32\], \[\d+ x i32\](?: addrspace\(3\))?\* @(\w+), i32 0, i32 (\S+)$', rhs)
            name = 'code_' if mm.group(1) == 'code' else 'tg_' + mm.group(1)
            self.decl(d, 'uint')
            self.ptrs[d] = name
            o(f'{d} = {val(mm.group(2))};')
            return
        if op == 'load':
            mm = re.match(r'load i32, i32(?: addrspace\(3\))?\* (%\d+)', rhs)
            self.decl(d, 'uint')
            o(f'{d} = {self.ptrs[val(mm.group(1))]}[{val(mm.group(1))}];')
            return
        if op == 'store':
            mm = re.match(r'store i32 ([^,]+), i32 addrspace\(3\)\* (%\d+)', rhs)
            p = val(mm.group(2))
            o(f'{self.ptrs[p]}[{p}] = {val(mm.group(1))};')
            return
        raise SystemExit(f'instruction {s}')

    def call(self, d, rhs, o):
        if STUB and d and (STUB[0] <= int(d[1:]) < STUB[1]) != ('--keep' in sys.argv) and re.search(r'@dx.op.(sample|texture|bufferLoad|rawBufferLoad)', rhs):
            self.decl(d, 'float4' if 'ResRet.f32' in rhs else 'uint4')
            o(f'{d} = 0;')
            return
        mm = re.match(r'call (\S+(?: \{[^}]*\})?) @([\w.]+)\((.*)\)$', rhs)
        fn = mm.group(2)
        args = split_args(mm.group(3))
        opc = int(args[0].split()[1])
        a = args[1:]
        h = lambda i: val(a[i].split()[-1])  # noqa: E731
        if fn == 'dx.op.groupId.i32':
            self.decl(d, 'uint')
            o(f'{d} = gid[{arg_val(a[0])[:-1]}];')
        elif fn == 'dx.op.threadIdInGroup.i32':
            self.decl(d, 'uint')
            o(f'{d} = tid[{arg_val(a[0])[:-1]}];')
        elif fn == 'dx.op.createHandleFromBinding':
            b = re.search(r'ResBind \{ i32 (\d+), i32 (\d+), i32 (\d+), i8 (\d+) \}', a[0]).groups()
            self.handles[d] = ('bind', int(b[3]), int(b[0]), int(b[2]))
        elif fn == 'dx.op.createHandleFromHeap':
            if a[1].split()[-1] != 'false':
                raise SystemExit('sampler heap')
            self.decl(d, 'uint')
            self.handles[d] = ('heap',)
            o(f'{d} = {arg_val(a[0])};')
        elif fn == 'dx.op.annotateHandle':
            src = h(0)
            p = re.search(r'ResourceProperties \{ i32 (\d+), i32 (\d+) \}', a[1]).groups()
            self.handles[d] = self.handles[src]
            self.kinds[d] = (int(p[0]), int(p[1]))
            if self.handles[src][0] == 'heap':
                self.decl(d, 'uint')
                o(f'{d} = {src};')
        elif fn == 'dx.op.cbufferLoadLegacy.i32':
            self.decl(d, 'uint4')
            reg = arg_val(a[1])
            o(f'{d} = tlab.cb[{reg}];')
        elif fn == 'dx.op.rawBufferLoad.f32':
            hv = h(0)
            off, mask = arg_val(a[1]), int(a[3].split()[-1])
            if self.kinds.get(hv, (11,))[0] == 12:
                # StructuredBuffer: element index times the stride (annotateHandle's second word), plus the
                # byte offset in the element.
                off = f'({off} * {self.kinds[hv][1]}u + {arg_val(a[2])})'
            self.decl(d, 'float4')
            hd = self.handles[hv]
            if hd[0] == 'bind':
                ptr = '((device const uint*)tlab.strides)'
            else:
                ptr = f'((device const uint*){self.res(hv, "ERaw")}.va)'
            comps = [f'as_type<float>({ptr}[({off} >> 2) + {k}])' if mask >> k & 1 else '0.0f' for k in range(4)]
            o(f'{d} = float4({", ".join(comps)});')
        elif fn in ('dx.op.bufferLoad.f32', 'dx.op.bufferLoad.i32'):
            hv = h(0)
            kind = self.kinds[hv]
            f = kind[1] & 0xff == 9
            self.decl(d, 'float4' if f else 'uint4')
            st = 'ETBf' if f else 'ETBu'
            o(f'{d} = {self.res(hv, st)}.t.read({arg_val(a[1])});')
        elif fn == 'dx.op.textureLoad.f32':
            hv = h(0)
            k = self.kinds[hv][0]
            mip = arg_val(a[1])
            c = [arg_val(x) for x in a[2:5]]
            if any(x.split()[-1] != 'undef' for x in a[5:8]):
                raise SystemExit('textureLoad offsets')
            self.decl(d, 'float4')
            t = self.res(hv, 'E' + TEX[k][1]) + '.t'
            if k == 2:
                o(f'{d} = {t}.read(uint2({c[0]}, {c[1]}), {mip});')
            elif k == 1:
                o(f'{d} = {t}.read(uint2({c[0]}, 0u), {mip});')
            elif k == 4:
                o(f'{d} = {t}.read(uint3({c[0]}, {c[1]}, {c[2]}), {mip});')
            elif k == 7:
                o(f'{d} = {t}.read(uint2({c[0]}, {c[1]}), {c[2]}, {mip});')
            elif k in (0x1002,):
                o(f'{d} = {t}.read(uint2({c[0]}, {c[1]}));')
            elif k in (0x1004,):
                o(f'{d} = {t}.read(uint3({c[0]}, {c[1]}, {c[2]}));')
            else:
                raise SystemExit(f'textureLoad kind {k}')
        elif fn == 'dx.op.textureStore.f32':
            if '--nostores' in sys.argv:
                return
            hv = h(0)
            k = self.kinds[hv][0]
            c = [arg_val(x) for x in a[1:4]]
            v = [arg_val(x) for x in a[4:8]]
            if int(a[8].split()[-1]) != 15:
                raise SystemExit('partial store')
            t = self.res(hv, 'E' + TEX[k][1]) + '.t'
            coord = f'uint2({c[0]}, {c[1]})' if k == 0x1002 else f'uint3({c[0]}, {c[1]}, {c[2]})'
            o(f'{t}.write(float4({", ".join(v)}), {coord});')
        elif fn in ('dx.op.sampleLevel.f32', 'dx.op.sampleCmpLevelZero.f32', 'dx.op.textureGather.f32'):
            hv, sv = h(0), h(1)
            k = self.kinds[hv][0]
            sb = self.handles[sv]
            samp = f'((constant ESmp*)tlab.samplers)[{sb[2]}].s'
            c = [arg_val(x) for x in a[2:6]]
            t = self.res(hv, 'E' + TEX[k][1]) + '.t'
            if k == 2:
                coord, extra = f'float2({c[0]}, {c[1]})', ''
            elif k == 4:
                coord, extra = f'float3({c[0]}, {c[1]}, {c[2]})', ''
            elif k == 7:
                coord, extra = f'float2({c[0]}, {c[1]})', f', uint(rint({c[2]}))'
            elif k == 1:
                coord, extra = f'float2({c[0]}, 0.5f)', ''
            else:
                raise SystemExit(f'sample kind {k}')
            if fn == 'dx.op.sampleLevel.f32':
                offs = [x.split()[-1] for x in a[6:9]]
                if any(x not in ('0', 'undef') for x in offs):
                    raise SystemExit('sample offsets')
                lod = arg_val(a[9])
                self.decl(d, 'float4')
                o(f'{d} = {t}.sample({samp}, {coord}{extra}, level({lod}));')
            elif fn == 'dx.op.sampleCmpLevelZero.f32':
                offs = [x.split()[-1] for x in a[6:9]]
                if any(x not in ('0', 'undef') for x in offs):
                    raise SystemExit('sample offsets')
                if k not in (2, 7):
                    raise SystemExit('cmp kind')
                ref = arg_val(a[9])
                self.decl(d, 'float4')
                td = 'depth2d<float>' if k == 2 else 'depth2d_array<float>'
                tn = 'D2D' if k == 2 else 'D2DA'
                o(f'{d} = float4({self.res(hv, "E" + tn)}.t.sample_compare({samp}, {coord}{extra}, {ref}, level(0)), 0, 0, 0);')
                _ = td
            else:
                offs = [x.split()[-1] for x in a[6:8]]
                if any(x not in ('0', 'undef') for x in offs):
                    raise SystemExit('gather offsets')
                ch = int(a[8].split()[-1])
                self.decl(d, 'float4')
                comp = ['x', 'y', 'z', 'w'][ch]
                o(f'{d} = {t}.gather({samp}, {coord}{extra}, int2(0), component::{comp});')
        elif fn == 'dx.op.legacyF16ToF32':
            self.decl(d, 'float')
            o(f'{d} = float(as_type<half>(ushort({arg_val(a[0])} & 0xffffu)));')
        elif fn == 'dx.op.flattenedThreadIdInGroup.i32':
            self.decl(d, 'uint')
            o(f'{d} = tflat;')
        elif fn == 'dx.op.waveGetLaneIndex':
            self.decl(d, 'uint')
            o(f'{d} = lane;')
        elif fn == 'dx.op.barrier':
            mode = int(a[0].split()[-1])
            flags = ['mem_flags::mem_threadgroup'] if mode & 8 else []
            if mode & 6:
                flags.append('mem_flags::mem_device')
            if not mode & 1:
                raise SystemExit(f'barrier mode {mode}')
            o(f'threadgroup_barrier({" | ".join(flags) or "mem_flags::mem_none"});')
        elif fn == 'dx.op.waveActiveBallot':
            self.decl(d, 'uint4')
            o(f'{d} = uint4(uint(ulong(simd_ballot({arg_val(a[0])}))), 0u, 0u, 0u);')
        elif fn == 'dx.op.waveActiveOp.f32':
            kind, signed = int(a[1].split()[-1]), int(a[2].split()[-1])
            self.decl(d, 'float')
            o(f'{d} = {["simd_sum", "simd_product", "simd_min", "simd_max"][kind]}({arg_val(a[0])});')
        elif fn in ('dx.op.bufferStore.f32', 'dx.op.bufferStore.i32'):
            hv = h(0)
            if int(a[7].split()[-1]) != 15:
                raise SystemExit('partial buffer store')
            fl = fn.endswith('f32')
            v = [arg_val(x) for x in a[3:7]]
            st = 'ERWTBf' if fl else 'ERWTBu'
            o(f'{self.res(hv, st)}.t.write({"float4" if fl else "uint4"}({", ".join(v)}), {arg_val(a[1])});')
        elif fn == 'dx.op.waveReadLaneFirst.i32':
            self.decl(d, 'uint')
            o(f'{d} = simd_broadcast_first({arg_val(a[0])});')
        elif fn == 'dx.op.unary.f32':
            x = arg_val(a[0])
            self.decl(d, 'float')
            # The converter's forms: air.fast_* (MSL `fast::`), compiled in safe mode otherwise.
            e = {6: f'fast::fabs({x})', 7: f'fast::saturate({x})', 21: f'fast::exp2({x})', 22: f'fast::fract({x})',
                 23: f'fast::log2({x})', 24: f'fast::sqrt({x})', 25: f'fast::rsqrt({x})', 26: f'fast::rint({x})',
                 27: f'fast::floor({x})', 28: f'fast::ceil({x})', 29: f'fast::trunc({x})', 12: f'fast::cos({x})',
                 13: f'fast::sin({x})'}[opc]
            o(f'{d} = {e};')
        elif fn == 'dx.op.binary.f32':
            x, y = arg_val(a[0]), arg_val(a[1])
            self.decl(d, 'float')
            o(f'{d} = {"fast::fmax" if opc == 35 else "fast::fmin"}({x}, {y});' if opc in (35, 36) else None)
        elif fn == 'dx.op.tertiary.f32':
            x, y, z = (arg_val(a[i]) for i in range(3))
            self.decl(d, 'float')
            if opc != 46:
                raise SystemExit(f'tertiary {opc}')
            o(f'{d} = fma({x}, {y}, {z});' if FMA else f'{d} = {x} * {y} + {z};')
        elif fn == 'dx.op.unaryBits.i32':
            x = arg_val(a[0])
            self.decl(d, 'uint')
            if opc == 32:
                o(f'{d} = {x} == 0u ? ~0u : ctz({x});')
            elif opc == 31:
                o(f'{d} = popcount({x});')
            else:
                raise SystemExit(f'unaryBits {opc}')
        else:
            raise SystemExit(f'call {fn}')

    def slot_key(self, hv):
        """(user-data dword, byte offset) of heap handle hv (the module's `(ud + off) >> 5` clamp)."""
        try:
            d = self.defs
            a = re.match(r'call %dx.types.Handle @dx.op.annotateHandle\(i32 216, %dx.types.Handle (%\d+)', d['%' + hv[1:]])
            idx = re.search(r'createHandleFromHeap\(i32 218, i32 (%\d+)', d[a.group(1)]).group(1)
            sel = re.match(r'select i1 \S+, i32 2097151, i32 (%\d+)', d[idx])
            sh = re.match(r'lshr i32 (%\d+), 5', d[sel.group(1)])
            add = re.match(r'add i32 (%\d+), (-?\d+)', d[sh.group(1)])
            ev = re.match(r'extractvalue %dx.types.CBufRet.i32 (%\d+), (\d)', d[add.group(1)])
            reg = int(re.search(r'i32 59, %dx.types.Handle %\d+, i32 (\d+)', d[ev.group(1)]).group(1))
            return reg * 4 + int(ev.group(2)), int(add.group(2))
        except (AttributeError, KeyError, TypeError):
            return ('handle', hv)

    def res(self, hv, struct):
        """The heap entry of handle hv as `struct`. A slot also read as another type is read through
        `heap_alt<k>` (the same heap at an offset the compiler cannot see is zero) for its later types:
        loads of one address as two texture types would be merged into an integer-to-pointer cast
        that Apple's backend cannot legalize."""
        key = self.slot_key(hv)
        if self.collect:
            self.slot_types.setdefault(key, []).append(struct) if struct not in self.slot_types.get(key, []) else None
            return ''
        k = self.slot_types[key].index(struct)
        self.alts = max(self.alts, k)
        base = f'heap_alt{k}' if k else 'heap'
        return f'((constant {struct}*){base})[{hv}]'

    # ---- control flow -------------------------------------------------------------------------
    def analyse(self):
        by = self.by
        for b in self.blocks:
            if not b.insts and b.term == 'ret void':
                self.ret_only.add(b.name)
            phis = []
            for s in b.insts:
                m = re.match(r'(%\d+) = phi (\S+) (.*)$', s)
                if m:
                    pairs = re.findall(r'\[ ([^,]+), %(\d+) \]', m.group(3))
                    phis.append((val(m.group(1)), TYPES[m.group(2)], [(val(v), p) for v, p in pairs]))
            self.phis[b.name] = phis
        # Loops: natural loops of back edges (a successor earlier in block order: the module is
        # emitted in structured order, checked by the dominance test below).
        self.loops = {}
        for b in self.blocks:
            for s in b.succs:
                if self.order[s] <= self.order[b.name]:
                    body = {s}
                    st = [b.name]
                    while st:
                        n = st.pop()
                        if n in body:
                            continue
                        body.add(n)
                        st.extend(by[n].preds)
                    L = self.loops.setdefault(s, {'header': s, 'body': set()})
                    L['body'] |= body
        for L in self.loops.values():
            ex = []
            for n in sorted(L['body'], key=self.order.get):
                for s in by[n].succs:
                    if s not in L['body'] and s not in ex and s not in self.ret_only:
                        ex.append(s)
            L['exits'] = ex
            if len(ex) > 1:
                self.exit_vars += 1
                L['var'] = f'ex{L["header"]}'
        # Forward graph post-dominators: back edges and edges into return-only blocks dropped.
        # A back edge stands for its loop's exits, so a latch reaches what follows the loop.
        fwd = {}
        for b in self.blocks:
            ss = []
            for s in b.succs:
                if s in self.ret_only:
                    continue
                if self.order[s] > self.order[b.name]:
                    ss.append(s)
                else:
                    ss.extend(self.loops[s]['exits'])
            fwd[b.name] = list(dict.fromkeys(ss))
        names = [b.name for b in self.blocks]
        EXIT = '<exit>'
        pd = {n: set(names) | {EXIT} for n in names}
        pd[EXIT] = {EXIT}
        changed = True
        while changed:  # latch edges to exits may point back in block order: to a fixed point
            changed = False
            for n in reversed(names):
                ss = fwd[n]
                new = {n, EXIT} if not ss else set.intersection(*(pd[s] for s in ss)) | {n}
                if new != pd[n]:
                    pd[n] = new
                    changed = True
        self.ipdom = {}
        for n in names:
            cands = pd[n] - {n}
            # The nearest: the candidate post-dominated by all others.
            best = None
            for c in cands:
                if c == EXIT:
                    continue
                if all(x == c or x in pd[c] for x in cands):
                    best = c
            self.ipdom[n] = best  # None: the exit

    def copies(self, n, s, o):
        for var, ty, pairs in self.phis.get(s, []):
            v = [x for x, p in pairs if p == n]
            o(f'p{var[1:]} = {v[0]};')

    def edge(self, n, s, stop, loop, o, copy=True):
        if copy:
            self.copies(n, s, o)
        if s in self.ret_only:
            o('return;')
        elif loop and s == loop['header']:
            o('continue;')
        elif loop and s not in loop['body']:
            if 'var' in loop:
                o(f'{loop["var"]} = {loop["exits"].index(s)};')
            o('break;')
        elif s == stop:
            pass
        else:
            self.seq(s, stop, loop, o)

    def enter(self, n, o):
        for var, ty, _ in self.phis.get(n, []):
            o(f'{var} = p{var[1:]};')
        o.lines.extend('    ' * o.depth + line for line in self.body[n])

    def seq(self, n, stop, loop, o):
        while True:
            if n in self.loops and (loop is None or loop['header'] != n):
                L = self.loops[n]
                L['outer'] = loop
                if 'var' in L:
                    o(f'{L["var"]} = 0;')
                o('while (true) {')
                o.depth += 1
                nxt = self.block(n, None, L, o)
                if nxt is not None:
                    self.seq(nxt, None, L, o)
                o.depth -= 1
                o('}')
                ex = L['exits']
                if not ex:
                    return
                if len(ex) == 1:
                    if self.leaves(ex[0], stop, loop):
                        self.edge(None, ex[0], stop, loop, o, copy=False)
                        return
                    n = ex[0]
                    continue
                follow = self.common_pdom(ex)
                for i, e in enumerate(ex):
                    o(('if' if i == 0 else '} else if') + f' ({L["var"]} == {i}) {{')
                    o.depth += 1
                    self.edge(None, e, follow, loop, o, copy=False)
                    o.depth -= 1
                o('}')
                if follow is None or self.leaves(follow, stop, loop) or follow == stop:
                    if follow is not None and follow != stop:
                        self.edge(None, follow, stop, loop, o, copy=False)
                    return
                n = follow
                continue
            nxt = self.block(n, stop, loop, o)
            if nxt is None:
                return
            n = nxt

    def leaves(self, s, stop, loop):
        return s in self.ret_only or s == stop or (loop and (s == loop['header'] or s not in loop['body']))

    def common_pdom(self, nodes):
        chains = []
        for n in nodes:
            c, x = [], n
            while x is not None:
                c.append(x)
                x = self.ipdom[x]
            chains.append(c)
        for x in chains[0]:
            if all(x in c for c in chains[1:]):
                return x
        return None

    def block(self, n, stop, loop, o):
        """Emits block n and what follows it up to `stop`; returns the next block to go on with in the
        same sequence, or None when the sequence ended (a jump out, or `stop`)."""
        self.enter(n, o)
        b = self.by[n]
        if b.term == 'ret void':
            o('return;')
            return None
        if len(b.succs) == 1:
            s = b.succs[0]
            if self.leaves(s, stop, loop) or (loop and s == loop['header']):
                self.edge(n, s, stop, loop, o)
                return None
            self.copies(n, s, o)
            return s
        c = val(re.match(r'br i1 (\S+),', b.term).group(1))
        t, f = b.succs
        merge = self.ipdom[n]
        inner_stop = merge if merge is not None else stop
        o(f'if ({c}) {{')
        o.depth += 1
        self.edge(n, t, inner_stop, loop, o)
        o.depth -= 1
        o('} else {')
        o.depth += 1
        self.edge(n, f, inner_stop, loop, o)
        o.depth -= 1
        o('}')
        if merge is None or merge == stop or self.leaves(merge, stop, loop):
            if merge is not None and merge != stop and self.leaves(merge, stop, loop):
                # Both arms reach a jump out of the sequence: emitted there already.
                pass
            return None
        return merge

    # ---- guarded runs as branches (--guards) ---------------------------------------------------
    PURE_OPS = {'bitcast', 'add', 'sub', 'mul', 'and', 'or', 'xor', 'shl', 'lshr', 'ashr', 'udiv', 'urem', 'fadd',
                'fsub', 'fmul', 'fdiv', 'fneg', 'icmp', 'fcmp', 'select', 'zext', 'sext', 'trunc', 'sitofp', 'uitofp',
                'fptosi', 'fptoui', 'fpext', 'fptrunc', 'extractvalue'}
    PURE_CALLS = {'dx.op.unary.f32', 'dx.op.binary.f32', 'dx.op.tertiary.f32', 'dx.op.unaryBits.i32',
                  'dx.op.legacyF16ToF32', 'dx.op.cbufferLoadLegacy.i32', 'dx.op.sampleLevel.f32',
                  'dx.op.sampleCmpLevelZero.f32', 'dx.op.textureGather.f32'}
    READS = {'dx.op.textureLoad.f32', 'dx.op.bufferLoad.f32', 'dx.op.bufferLoad.i32', 'dx.op.rawBufferLoad.f32'}

    def uses(self):
        """Every SSA value's using instructions (text), phis and terminators included."""
        u = {}
        for b in self.blocks:
            for s in b.insts + ([b.term] if b.term else []):
                m = re.match(r'(%\d+) = ', s)
                for v in re.findall(r'%\d+', s[m.end():] if m else s):
                    u.setdefault(v, []).append(s)
        return u

    def pure(self, s):
        """Whether instruction s may run later, or not at all, without changing anything else: no memory
        written or read that the program writes, no lane exchange, no barrier."""
        m = re.match(r'%\d+ = (\w+)', s)
        if not m:
            return False
        op = m.group(1)
        if op in self.PURE_OPS:
            return True
        if op == 'getelementptr':
            return '@code' in s
        if op == 'load':
            return 'addrspace(3)' not in s and self.ptrs_code(s)
        if op != 'call':
            return False
        fn = re.search(r'@([\w.]+)\(', s).group(1)
        if fn in self.PURE_CALLS:
            return True
        if fn in self.READS:
            h = re.search(r'%dx.types.Handle (%\d+)', s).group(1)
            hv = val(h)
            if self.handles.get(hv, ('',))[0] == 'bind':
                return True
            return not self.kinds.get(hv, (0x1000,))[0] & 0x1000
        return False

    def ptrs_code(self, s):
        m = re.search(r'i32\* (%\d+)', s)
        return bool(m) and self.ptrs.get(val(m.group(1))) == 'code_'

    def guarded(self, b, uses):
        """Block b's lines with every pure instruction whose results only reach `select g, x, old` (as x)
        moved into `if (g)`: lanes with g clear skip it (they kept `old`). The selects of one guard in a row
        become `x = old;` and, in one `if (g) { ... }`, the moved work and `x = new;`."""
        insts = b.insts
        dest = {}
        for i, s in enumerate(insts):
            m = re.match(r'(%\d+) = ', s)
            if m:
                dest[m.group(1)] = i
        sel = {}  # select index -> (guard, true value, false value)
        for i, s in enumerate(insts):
            m = re.match(r'(%\d+) = select i1 (%\d+), \S+ ([^,]+), \S+ (.+)$', s)
            if m:
                sel[i] = (m.group(2), m.group(3).strip(), m.group(4).strip())
        guard = {}  # instruction index -> guard it serves
        changed = True
        while changed:
            changed = False
            for i in range(len(insts) - 1, -1, -1):
                s = insts[i]
                m = re.match(r'(%\d+) = ', s)
                if not m or i in guard or not self.pure(s):
                    continue
                v = m.group(1)
                gs = set()
                ok = bool(uses.get(v))
                for u in uses.get(v, []):
                    j = insts.index(u) if u in insts else -1
                    if j < 0:
                        ok = False
                        break
                    if j in sel and sel[j][1] == v and sel[j][2] != v and sel[j][0] != v:
                        gs.add(sel[j][0])
                    elif j in guard:
                        gs.add(guard[j])
                    else:
                        ok = False
                        break
                if ok and len(gs) == 1:
                    g = gs.pop()
                    if dest.get(g, -1) < i:  # the guard is known where the work stood
                        guard[i] = g
                        changed = True
        lines_of = {}
        for i, s in enumerate(insts):
            o = Out()
            o.depth = 0
            self.inst(s, o)
            lines_of[i] = o.lines
        out, done = [], set()
        group = None  # (guard, before lines, inside lines)

        def chain(i, acc):
            if i in done or i not in guard:
                return
            done.add(i)
            m = re.match(r'%\d+ = (.*)$', insts[i])
            for v in re.findall(r'%\d+', m.group(1)):
                if v in dest:
                    chain(dest[v], acc)
            acc.extend(lines_of[i])

        def flush():
            nonlocal group
            if group:
                g, pre, ins = group
                out.extend(pre)
                out.append(f'if ({val(g)}) {{')
                out.extend('    ' + line for line in ins)
                out.append('}')
                group = None

        for i, s in enumerate(insts):
            if i in guard:
                continue
            if i in sel and dest.get(sel[i][1], -1) in guard and guard[dest[sel[i][1]]] == sel[i][0]:
                g, t, f = sel[i]
                x = val(re.match(r'(%\d+) = ', s).group(1))
                acc = []
                chain(dest[t], acc)
                if group and group[0] != g:
                    flush()
                if not group:
                    group = (g, [], [])
                group[1].append(f'{x} = {val(f)};')
                group[2].extend(acc)
                group[2].append(f'{x} = {val(t)};')
                continue
            flush()
            out.extend(lines_of[i])
        flush()
        self.moved = getattr(self, 'moved', 0) + len(guard)
        return out

    # ---- whole program ------------------------------------------------------------------------
    def run(self):
        self.analyse()
        self.collect = True
        for b in self.blocks:
            o = Out()
            for s in b.insts:
                self.inst(s, o)
        self.collect = False
        uses = self.uses()
        for b in self.blocks:
            if GUARDS:
                self.body[b.name] = self.guarded(b, uses)
                continue
            o = Out()
            o.depth = 0
            for s in b.insts:
                self.inst(s, o)
            self.body[b.name] = o.lines
        o = Out()
        self.seq(self.blocks[0].name, None, None, o)
        return o.lines



HEADER = """\
// Generated by tools/direct-p0/ll2msl.py from {src}. Phase 0 of docs/metal/DIRECT_BACKEND_PLAN.md.
#include <metal_stdlib>
using namespace metal;

// The converter's descriptor heap entry (IRDescriptorTableEntry): gpuVA, textureViewID, metadata.
struct ERaw {{ ulong va; ulong tex; ulong meta; }};
struct ETBf {{ ulong va; texture_buffer<float> t; ulong meta; }};
struct ETBu {{ ulong va; texture_buffer<uint> t; ulong meta; }};
struct ERWTBf {{ ulong va; texture_buffer<float, access::read_write> t; ulong meta; }};
struct ERWTBu {{ ulong va; texture_buffer<uint, access::read_write> t; ulong meta; }};
struct ET1D {{ ulong va; texture1d<float> t; ulong meta; }};
struct ET2D {{ ulong va; texture2d<float> t; ulong meta; }};
struct ET3D {{ ulong va; texture3d<float> t; ulong meta; }};
struct ET2DA {{ ulong va; texture2d_array<float> t; ulong meta; }};
struct ED2D {{ ulong va; depth2d<float> t; ulong meta; }};
struct ED2DA {{ ulong va; depth2d_array<float> t; ulong meta; }};
struct ERWT2D {{ ulong va; texture2d<float, access::read_write> t; ulong meta; }};
struct ERWT3D {{ ulong va; texture3d<float, access::read_write> t; ulong meta; }};
struct ESmp {{ sampler s; ulong a; ulong b; }};
struct Tlab {{ uint4 cb[2]; ulong strides; ulong samplers; }};

{samplers}
{code}
[[kernel, max_total_threads_per_threadgroup({threads})]]
void main0(constant ERaw* heap [[buffer(0)]], constant Tlab& tlab [[buffer(2)]],
           uint3 gid [[threadgroup_position_in_grid]], uint3 tid [[thread_position_in_threadgroup]],
           uint tflat [[thread_index_in_threadgroup]], uint lane [[thread_index_in_simdgroup]])
{{
    // Zero (the group is one layer deep), but opaque to the compiler, and uniform: see Translator.res.
    // (tid.z itself made the heap loads per thread: 940c2635 was 43 % slower in the game.)
    const uint zero = simd_broadcast_first(tid.z);
{alts}"""


def main():
    src, dst = sys.argv[1], sys.argv[2]
    t = Translator(src)
    body = t.run()
    code = ''
    for g in t.globals:
        m = re.match(r'@code = internal constant \[(\d+) x i32\] \[(.*)\]', g)
        if m:
            vals = [x.split()[-1] for x in m.group(2).split(',')]
            code = f'constant uint code_[{m.group(1)}] = {{{", ".join(v + "u" for v in vals)}}};\n'
    decl_lines = []
    for g in t.globals:
        m = re.match(r'@(\w+) = external addrspace\(3\) global \[(\d+) x i32\]', g)
        if m:
            decl_lines.append(f'    threadgroup uint tg_{m.group(1)}[{m.group(2)}];')
    nt = re.search(r'; NumThreads=\((\d+),(\d+),(\d+)\)', open(src).read())
    threads = int(nt.group(1)) * int(nt.group(2)) * int(nt.group(3))
    by_type = {}
    for v, ty in t.decls.items():
        by_type.setdefault(ty, []).append(v)
    for ph in t.phis.values():
        for var, ty, _ in ph:
            by_type.setdefault(ty, []).append(var)
            by_type[ty].append('p' + var[1:])
    for ty, vs in by_type.items():
        vs = sorted(set(vs), key=lambda x: (x[0], int(x[1:])))
        for i in range(0, len(vs), 16):
            decl_lines.append(f'    {ty} {", ".join(vs[i:i + 16])};')
    for L in t.loops.values():
        if 'var' in L:
            decl_lines.append(f'    uint {L["var"]};')
    with open(dst, 'w') as f:
        f.write(HEADER.format(src=src.split('/')[-1], samplers='', code=code, threads=threads,
                              alts=''.join(f'    constant ERaw* heap_alt{k} = heap + {k}u * zero;\n' for k in range(1, t.alts + 1))))
        f.write('\n'.join(decl_lines) + '\n')
        f.write('\n'.join(body) + '\n}\n')
    print(f'{len(t.blocks)} blocks, {len(t.loops)} loops, {len(body)} lines' +
          (f', {getattr(t, "moved", 0)} instructions moved under their guards' if GUARDS else ''))


if __name__ == '__main__':
    main()
