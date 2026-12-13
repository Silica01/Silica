//! Mac ([`super::GUARDS`], `emit::Options::guard_branches`): guarded work behind a branch.
//!
//! The lowering writes a register under a lane guard as `new = <work>; reg = select g, new,
//! old`: every lane does the work, and the lanes whose guard is clear throw it away. Where a
//! program is walked (`emit::walk`, the halves' hand-overs), every lane runs all of it that way;
//! be6ce5d8 then has ~4,200 such selects. Here the work moves behind a branch on `g`:
//!
//! ```text
//! pre:   ...                          pre:   ... ; br g, then, join
//!        new = <work>                 then:  new = <work> ; br join
//!        reg = select g, new, old     join:  reg = phi [new, then], [old, pre]
//!        ...                                 ...
//! ```
//!
//! Selects of one guard in a row (the work between them moved too) share one branch.
//!
//! What moves: an instruction of the select's block whose every reader is such a select (as its
//! chosen value, `g` its condition) or another instruction that moves under the same `g`, all of
//! them in one shared branch; that has no effect (arithmetic, compares, casts, pure calls, loads of
//! a constant table), or reads memory ([`Effect::Reads`]) with no store, atomic or call with an
//! effect between it and the last of its readers; and whose `g` is known where it stood. Not
//! wave operations (their result depends on the lanes that run them), not joins.
//!
//! Why the module does the same: a moved instruction runs in the lanes whose `g` holds, after
//! the same values it read before (they are defined where it stood, which dominates the branch),
//! and reads memory no store reached in between. Every reader of its result runs under `g` too:
//! the join's phi takes it only on the edge from `then`. A lane whose `g` is clear skips work
//! whose result it never used, and takes `old`, as the select gave it.
//!
//! Measured (13 Dec, `tools/direct-p0`, the same in MSL): be6ce5d8 −15 %, 922e1d0e −18 % on the
//! GPU, outputs equal; programs with few guards about the same.

use std::collections::{BTreeSet, HashMap};

use super::super::{Module, Op, Term, V, for_each_operand, successors};
use super::Effect;

/// Where a value is read: an instruction of a block body, or somewhere this pass leaves alone.
#[derive(Clone, Copy)]
enum Reader {
    Body(u32),
    Elsewhere,
}

impl Module {
    /// [`super::GUARDS`]: returns the branches made and the instructions moved behind them.
    pub(crate) fn guard_branches(&mut self) -> (usize, usize) {
        let effects = self.effects();
        let reached = self.reached();
        let n = self.insts.len();
        let mut block_of = vec![usize::MAX; n];
        for (b, blk) in self.blocks.iter().enumerate() {
            for &i in blk.phis.iter().chain(&blk.body) {
                block_of[i as usize] = b;
            }
        }
        let mut readers: Vec<Vec<Reader>> = vec![Vec::new(); n];
        for blk in &self.blocks {
            for &i in &blk.phis {
                for_each_operand(&self.insts[i as usize].op, |v| {
                    if let V::Inst(r) = v {
                        readers[r as usize].push(Reader::Elsewhere);
                    }
                });
            }
            for &i in &blk.body {
                for_each_operand(&self.insts[i as usize].op, |v| {
                    if let V::Inst(r) = v {
                        readers[r as usize].push(Reader::Body(i));
                    }
                });
            }
            if let Some(Term::CondBr(V::Inst(c), ..)) = blk.term {
                readers[c as usize].push(Reader::Elsewhere);
            }
        }
        let (mut branches, mut moved) = (0, 0);
        let blocks = self.blocks.len();
        for b in 0..blocks {
            if reached[b] {
                let (br, mv) = self.guard_block(b, &effects, &block_of, &readers);
                branches += br;
                moved += mv;
            }
        }
        (branches, moved)
    }

    /// Whether instruction `i` may run later, or not at all: `Some(reads)`, `reads` when it
    /// reads memory a store may change.
    fn movable(&self, effects: &[Effect], i: u32) -> Option<bool> {
        match &self.insts[i as usize].op {
            Op::Bin(..) | Op::Cast(..) | Op::Cmp(..) | Op::Select(..) | Op::Extract(..) => Some(false),
            Op::Gep(_, V::Global(g), _) if self.globals[*g as usize].init.is_some() => Some(false),
            Op::Load(V::Inst(p)) => match &self.insts[*p as usize].op {
                Op::Gep(_, V::Global(g), _) if self.globals[*g as usize].init.is_some() => Some(false),
                _ => None,
            },
            Op::Call(f, _) => match effects[*f as usize] {
                Effect::Pure => Some(false),
                Effect::Reads => Some(true),
                Effect::Lanes | Effect::Writes => None,
            },
            _ => None,
        }
    }

    fn writes(&self, effects: &[Effect], i: u32) -> bool {
        match &self.insts[i as usize].op {
            Op::Store(..) | Op::AtomicRmw(..) | Op::CmpXchg(..) => true,
            Op::Call(f, _) => effects[*f as usize] == Effect::Writes,
            _ => false,
        }
    }

    /// Block `b`: finds the work to move and rewrites the block. Returns (branches, moved).
    fn guard_block(&mut self, b: usize, effects: &[Effect], block_of: &[usize], readers: &[Vec<Reader>]) -> (usize, usize) {
        let body = self.blocks[b].body.clone();
        let pos: HashMap<u32, usize> = body.iter().enumerate().map(|(k, &i)| (i, k)).collect();
        // Selects whose chosen value is an instruction of this block: (condition, chosen).
        let mut sel: HashMap<u32, (V, u32)> = HashMap::new();
        for &i in &body {
            if let Op::Select(c, V::Inst(t), f) = self.insts[i as usize].op
                && block_of[t as usize] == b
                && f != V::Inst(t)
                && c != V::Inst(t)
            {
                sel.insert(i, (c, t));
            }
        }
        if sel.is_empty() {
            return (0, 0);
        }
        // Positions of the instructions with an effect, for reads that move past them.
        let write_at: Vec<usize> = body.iter().enumerate().filter(|(_, i)| self.writes(effects, **i)).map(|(k, _)| k).collect();
        let defined_before = |g: V, k: usize| match g {
            V::Inst(gi) if block_of[gi as usize] == b => pos.get(&gi).is_some_and(|&p| p < k),
            _ => true,
        };
        let mut guard: HashMap<u32, V> = HashMap::new();
        let mut banned: BTreeSet<u32> = BTreeSet::new();
        loop {
            // The guards, to a fixed point (readers before writers: walk the block backwards).
            guard.clear();
            let mut changed = true;
            while changed {
                changed = false;
                for (k, &i) in body.iter().enumerate().rev() {
                    if guard.contains_key(&i) || banned.contains(&i) {
                        continue;
                    }
                    let Some(reads) = self.movable(effects, i) else { continue };
                    let rs = &readers[i as usize];
                    if rs.is_empty() {
                        continue;
                    }
                    let mut g: Option<V> = None;
                    let mut last = k;
                    let mut ok = true;
                    for r in rs {
                        let Reader::Body(u) = *r else {
                            ok = false;
                            break;
                        };
                        let this = match (sel.get(&u), guard.get(&u)) {
                            (Some(&(c, t)), _) if t == i => Some(c),
                            (_, Some(&gu)) => Some(gu),
                            _ => None,
                        };
                        let Some(this) = this else {
                            ok = false;
                            break;
                        };
                        if g.is_some_and(|x| x != this) {
                            ok = false;
                            break;
                        }
                        g = Some(this);
                        last = last.max(pos.get(&u).copied().unwrap_or(usize::MAX));
                    }
                    let Some(g) = g.filter(|_| ok) else { continue };
                    if last == usize::MAX || !defined_before(g, k) {
                        continue;
                    }
                    if reads && write_at.iter().any(|&w| w > k && w < last) {
                        continue;
                    }
                    guard.insert(i, g);
                    changed = true;
                }
            }
            // The groups: selects of one guard in a row, the moved work skipped. Every moved
            // instruction's readers must lie in one group, which its value then dominates.
            let mut group_of: HashMap<u32, usize> = HashMap::new();
            let mut open: Option<(V, usize)> = None;
            let mut groups = 0usize;
            for &i in &body {
                if guard.contains_key(&i) {
                    continue;
                }
                match sel.get(&i) {
                    Some(&(c, t)) if guard.get(&t) == Some(&c) => {
                        if open.is_none_or(|(g, _)| g != c) {
                            open = Some((c, groups));
                            groups += 1;
                        }
                        group_of.insert(i, open.unwrap().1);
                    }
                    _ => open = None,
                }
            }
            let mut bad = Vec::new();
            for (&i, _) in &guard {
                let mut seen = BTreeSet::new();
                let mut stack = vec![i];
                let mut visited = BTreeSet::new();
                while let Some(x) = stack.pop() {
                    if !visited.insert(x) {
                        continue;
                    }
                    for r in &readers[x as usize] {
                        if let Reader::Body(u) = *r {
                            if let Some(&gk) = group_of.get(&u) {
                                seen.insert(gk);
                            } else if guard.contains_key(&u) {
                                stack.push(u);
                            }
                        }
                    }
                }
                // Nor may it read a select of that group: that becomes the join's phi, after
                // the work.
                let reads_group = seen.len() == 1 && {
                    let gk = *seen.iter().next().unwrap();
                    let mut hit = false;
                    for_each_operand(&self.insts[i as usize].op, |v| {
                        if let V::Inst(d) = v
                            && group_of.get(&d) == Some(&gk)
                        {
                            hit = true;
                        }
                    });
                    hit
                };
                if seen.len() != 1 || reads_group {
                    bad.push(i);
                }
            }
            if bad.is_empty() {
                break;
            }
            banned.extend(bad);
        }
        if guard.is_empty() {
            return (0, 0);
        }
        // The rewrite.
        let term = self.blocks[b].term.take();
        self.blocks[b].body.clear();
        let mut cur = b;
        let mut open: Option<(V, usize, usize, usize)> = None; // (guard, pre, then, join)
        let mut done: BTreeSet<u32> = BTreeSet::new();
        let (mut branches, mut moved) = (0, 0);
        for &i in &body {
            if guard.contains_key(&i) {
                continue;
            }
            if let Some(&(c, t)) = sel.get(&i)
                && guard.get(&t) == Some(&c)
            {
                if open.is_none_or(|(g, ..)| g != c) {
                    if let Some((_, _, _, join)) = open.take() {
                        cur = join;
                    }
                    let (then, join) = (self.new_block(), self.new_block());
                    self.blocks[cur].term = Some(Term::CondBr(c, then, join));
                    self.blocks[then].term = Some(Term::Br(join));
                    open = Some((c, cur, then, join));
                    branches += 1;
                }
                let (_, pre, then, join) = open.unwrap();
                // The work, each instruction after what it reads.
                let mut chain = Vec::new();
                let mut stack = vec![t];
                while let Some(x) = stack.pop() {
                    if !guard.contains_key(&x) || done.contains(&x) || chain.contains(&x) {
                        continue;
                    }
                    chain.push(x);
                    for_each_operand(&self.insts[x as usize].op, |v| {
                        if let V::Inst(d) = v {
                            stack.push(d);
                        }
                    });
                }
                chain.sort_by_key(|x| pos[x]);
                for x in chain {
                    done.insert(x);
                    self.blocks[then].body.push(x);
                    moved += 1;
                }
                let Op::Select(_, _, f) = self.insts[i as usize].op else { unreachable!() };
                self.insts[i as usize].op = Op::Phi(vec![(V::Inst(t), then), (f, pre)]);
                self.blocks[join].phis.push(i);
                continue;
            }
            if let Some((_, _, _, join)) = open.take() {
                cur = join;
            }
            self.blocks[cur].body.push(i);
        }
        if let Some((_, _, _, join)) = open.take() {
            cur = join;
        }
        self.blocks[cur].term = term;
        if cur != b {
            for &s in successors(term).iter() {
                for k in 0..self.blocks[s].phis.len() {
                    let p = self.blocks[s].phis[k];
                    if let Op::Phi(inc) = &mut self.insts[p as usize].op {
                        for x in inc.iter_mut() {
                            if x.1 == b {
                                x.1 = cur;
                            }
                        }
                    }
                }
            }
        }
        (branches, moved)
    }
}
