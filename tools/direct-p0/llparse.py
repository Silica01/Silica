"""Parses the DXIL disassembly (dxc -dumpbin) of one translated compute program into blocks.

Only what our own emitter writes: one function, numbered values, `; <label>:N` blocks.
"""
import re

BLOCK = re.compile(r'^; <label>:(\d+)')


class Block:
    def __init__(self, name):
        self.name = name
        self.insts = []  # raw instruction lines (comments stripped)
        self.term = None  # raw terminator line
        self.succs = []
        self.preds = []


def strip_comment(line):
    # Comments start with ';' outside of quotes; our lines have no ';' in string constants.
    i = line.find(';')
    return line if i < 0 else line[:i]


def parse(path):
    lines = open(path).read().split('\n')
    globals_ = []
    start = None
    for i, l in enumerate(lines):
        if l.startswith('@'):
            globals_.append(l)
        if l.startswith('define void @main()'):
            start = i + 1
            break
    blocks = []
    cur = Block('0')
    for l in lines[start:]:
        if l.startswith('}'):
            break
        m = BLOCK.match(l)
        if m:
            cur = Block(m.group(1))
            continue
        s = strip_comment(l).strip()
        if not s:
            continue
        if s.startswith('br ') or s.startswith('ret ') or s.startswith('switch '):
            cur.term = s
            if s.startswith('br i1'):
                m2 = re.match(r'br i1 (\S+), label %(\d+), label %(\d+)', s)
                cur.succs = [m2.group(2), m2.group(3)]
            elif s.startswith('br label'):
                cur.succs = [re.match(r'br label %(\d+)', s).group(1)]
            elif s.startswith('switch'):
                raise SystemExit('switch not handled')
            blocks.append(cur)
        else:
            cur.insts.append(s)
    by = {b.name: b for b in blocks}
    for b in blocks:
        for s in b.succs:
            by[s].preds.append(b.name)
    return globals_, blocks, by
