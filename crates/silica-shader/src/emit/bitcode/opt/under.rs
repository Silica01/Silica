//! The clean-up's pass over what reads a value, not what it is made of ([`super::UNDER`]): the lowering writes a
//! register as `select(lane runs, new, old)`. Where everything that reads the result only counts while the lane runs,
//! the old value is never seen and the write is the new value alone; what computed or carried the old one then goes
//! with the dead code.
//!
//! What a value is *seen under* is a set of conditions that all hold whenever the value makes a difference:
//! - a reader in a block behind a branch counts under what that branch says;
//! - a select's operand counts under the select's condition (or its opposite), and under what the select is seen under;
//! - the later operand of an `and` or `or` of two bits counts only where the earlier one does not decide alone. The
//!   earlier one gets no such leave: two bits that each excuse the other could both change;
//! - arithmetic counts under what its result is seen under;
//! - everything else (stores, reads of memory, handles, wave operations, branches, integer divisions) counts always.
//!
//! A value read more than once is seen under what its readers have in common. Through a join only the conditions
//! computed above the join's block pass: a condition is a value of one round of a loop, and one computed in the join's
//! block or below could be another round's. Everywhere else a condition computed before a value has the same round's
//! outcome at the value and at each of its readers. An edge into a join whose value is then never seen brings a
//! zero, so what it brought need not be kept for it.

use std::rc::Rc;

use super::{
    Bin, Effect, Module, Op, Term, TypeDef, V, effect, for_each_operand, map_operands, resolve,
};
use crate::structure::Map;

/// A condition and its outcome: twice the instruction's number, and one more where it holds.
type Says = u32;
/// A set of them, by its number in [`Sets`].
type Under = u32;

/// Conditions kept per value; a set that would grow past it keeps the first ones, which says less and stays true.
const MOST: usize = 96;

/// The sets of one run, each kept once: the same few meet over and over, so what two of them give is remembered.
struct Sets {
    all: Vec<Rc<[Says]>>,
    /// Whether a set asks for a condition and its opposite: such a value is never seen.
    never: Vec<bool>,
    ids: Map<Rc<[Says]>, Under>,
    unions: Map<(Under, Under), Under>,
    commons: Map<(Under, Under), Under>,
    /// Per set and block: what of it was computed above the block.
    aboves: Map<(Under, u32), Under>,
    /// What a condition's outcome says ([`Module::follows`]).
    says: Map<Says, Under>,
}

/// The empty set.
const NONE: Under = 0;

impl Sets {
    fn new() -> Self {
        let mut sets = Self {
            all: Vec::new(),
            never: Vec::new(),
            ids: Map::default(),
            unions: Map::default(),
            commons: Map::default(),
            aboves: Map::default(),
            says: Map::default(),
        };
        sets.id(Vec::new());
        sets
    }

    /// The number of a sorted set.
    fn id(&mut self, set: Vec<Says>) -> Under {
        if let Some(&id) = self.ids.get(&set[..]) {
            return id;
        }
        let id = self.all.len() as Under;
        self.never.push(set.windows(2).any(|w| w[0] ^ w[1] == 1));
        let set: Rc<[Says]> = set.into();
        self.all.push(set.clone());
        self.ids.insert(set, id);
        id
    }

    fn union(&mut self, a: Under, b: Under) -> Under {
        if a == b || b == NONE {
            return a;
        }
        if a == NONE {
            return b;
        }
        let key = (a.min(b), a.max(b));
        if let Some(&id) = self.unions.get(&key) {
            return id;
        }
        let mut both: Vec<Says> = self.all[a as usize]
            .iter()
            .chain(&*self.all[b as usize])
            .copied()
            .collect();
        both.sort_unstable();
        both.dedup();
        both.truncate(MOST);
        let id = self.id(both);
        self.unions.insert(key, id);
        id
    }

    fn common(&mut self, a: Under, b: Under) -> Under {
        if a == b {
            return a;
        }
        if a == NONE || b == NONE {
            return NONE;
        }
        let key = (a.min(b), a.max(b));
        if let Some(&id) = self.commons.get(&key) {
            return id;
        }
        let (x, y) = (&self.all[a as usize], &self.all[b as usize]);
        let both = x
            .iter()
            .filter(|s| y.binary_search(s).is_ok())
            .copied()
            .collect();
        let id = self.id(both);
        self.commons.insert(key, id);
        id
    }

    fn holds(&self, a: Under, says: Says) -> bool {
        self.all[a as usize].binary_search(&says).is_ok()
    }

    fn never(&self, a: Under) -> bool {
        self.never[a as usize]
    }
}

impl Module {
    /// `v` being `holds`, and what follows from it for the bits `v` was made of.
    fn follows(&self, v: V, holds: bool, out: &mut Vec<Says>, depth: u32) {
        let V::Inst(i) = v else { return };
        let says = i << 1 | u32::from(holds);
        if out.contains(&says) {
            return;
        }
        out.push(says);
        if depth == 0 {
            return;
        }
        match self.insts[i as usize].op {
            Op::Bin(Bin::And, a, b) if holds => {
                self.follows(a, true, out, depth - 1);
                self.follows(b, true, out, depth - 1);
            }
            Op::Bin(Bin::Or, a, b) if !holds => {
                self.follows(a, false, out, depth - 1);
                self.follows(b, false, out, depth - 1);
            }
            Op::Bin(Bin::Xor, a, b) => match (self.int_k(a), self.int_k(b)) {
                (None, Some((1, k))) => self.follows(a, holds != (k != 0), out, depth - 1),
                (Some((1, k)), None) => self.follows(b, holds != (k != 0), out, depth - 1),
                _ => {}
            },
            _ => {}
        }
    }

    /// The set of what follows from `v` being `holds`.
    fn says(&self, sets: &mut Sets, v: V, holds: bool) -> Under {
        let V::Inst(i) = v else { return NONE };
        let key = i << 1 | u32::from(holds);
        if let Some(&id) = sets.says.get(&key) {
            return id;
        }
        let mut says = Vec::new();
        self.follows(v, holds, &mut says, 8);
        says.sort_unstable();
        let id = sets.id(says);
        sets.says.insert(key, id);
        id
    }

    /// Whether a call only computes: no handle, no memory, no other lane, so any operand will do.
    fn computes(&self, f: u32) -> bool {
        let f = &self.funcs[f as usize];
        let name = f.name.strip_prefix("dx.op.").unwrap_or(&f.name);
        f.attr == Some(super::Attr::ReadNone)
            && effect(f) == Effect::Pure
            && [
                "unary",
                "binary",
                "tertiary",
                "dot2",
                "dot3",
                "dot4",
                "bitcast",
                "isSpecialFloat",
                "legacyF",
            ]
            .iter()
            .any(|n| name.starts_with(n))
    }

    /// Selects whose other operand nothing sees give the seen one. Returns whether any did.
    pub(super) fn drop_unseen(&mut self) -> bool {
        if self.blocks.is_empty() {
            return false;
        }
        let tree = self.dominator_tree();
        let mut sets = Sets::new();
        // What holds in each block, from the branches above it.
        let mut at: Vec<Under> = vec![NONE; self.blocks.len()];
        let mut place = vec![0u32; self.insts.len()];
        let mut home = vec![0usize; self.insts.len()];
        let mut n = 0;
        for &b in &tree.order {
            for &i in self.blocks[b].phis.iter().chain(&self.blocks[b].body) {
                n += 1;
                place[i as usize] = n;
                home[i as usize] = b;
            }
        }
        let mut stack = vec![0usize];
        while let Some(b) = stack.pop() {
            for &c in &tree.children[b] {
                at[c] = at[b];
                if c != 0
                    && let [p] = tree.preds[c][..]
                    && let Some(Term::CondBr(v, t, f)) = self.blocks[p].term
                    && t != f
                {
                    let says = self.says(&mut sets, v, c == t);
                    at[c] = sets.union(at[b], says);
                }
                stack.push(c);
            }
        }
        // A condition says something about a join only if it was computed before the join's block (above it in the
        // tree): one of the same or a later block could be another round's.
        let mut span = vec![(0u32, 0u32); self.blocks.len()];
        let (mut clock, mut stack) = (0, vec![(0usize, false)]);
        while let Some((b, done)) = stack.pop() {
            clock += 1;
            if done {
                span[b].1 = clock;
                continue;
            }
            span[b].0 = clock;
            stack.push((b, true));
            stack.extend(tree.children[b].iter().map(|&c| (c, false)));
        }
        let above = |sets: &mut Sets, under: Under, b: usize| {
            if under == NONE {
                return NONE;
            }
            if let Some(&id) = sets.aboves.get(&(under, b as u32)) {
                return id;
            }
            let over = |s: &&Says| {
                let a = home[(**s >> 1) as usize];
                a != b && span[a].0 < span[b].0 && span[b].1 < span[a].1
            };
            let kept = sets.all[under as usize]
                .iter()
                .filter(over)
                .copied()
                .collect();
            let id = sets.id(kept);
            sets.aboves.insert((under, b as u32), id);
            id
        };
        // What the values of an edge count under: the block it leaves, and the side of that block's branch it is.
        let mut edges: Map<(usize, usize), Under> = Map::default();
        for &b in &tree.order {
            for &p in &tree.preds[b] {
                let says = match self.blocks[p].term {
                    Some(Term::CondBr(c, t, f)) if t != f => self.says(&mut sets, c, b == t),
                    _ => NONE,
                };
                edges.insert((p, b), sets.union(at[p], says));
            }
        }
        // Within a block readers come after what they read, so a walk from the end sees every reader first, but for
        // the joins: walks repeat until no join's set changes (they only shrink). Any set of answers that agrees with
        // itself is right: in the order the program runs, a value that is seen was made from values that are seen.
        let mut joins: Vec<Option<Under>> = vec![None; self.insts.len()];
        let mut seen;
        let mut rounds = 0;
        loop {
            seen = self.seen_under(&mut sets, &tree.order, &at, &place, &edges, &joins, &above);
            let mut same = true;
            for &b in &tree.order {
                for &p in &self.blocks[b].phis {
                    if seen[p as usize] != joins[p as usize] {
                        joins[p as usize] = seen[p as usize];
                        same = false;
                    }
                }
            }
            if same {
                break;
            }
            rounds += 1;
            if rounds == 40 {
                return false;
            }
        }
        let mut repl: Vec<Option<V>> = vec![None; self.insts.len()];
        let mut changed = false;
        for &b in &tree.order {
            for &i in &self.blocks[b].body {
                if let (Op::Select(c, t, f), Some(under)) =
                    (&self.insts[i as usize].op, seen[i as usize])
                {
                    let V::Inst(on) = *c else { continue };
                    let under = sets.union(under, at[b]);
                    let holds = |x: bool| sets.holds(under, on << 1 | u32::from(x));
                    if holds(true) || holds(false) {
                        repl[i as usize] = Some(if holds(true) { *t } else { *f });
                        changed = true;
                    }
                }
            }
            // What a join takes over an edge that nothing sees it after can be anything.
            for n in 0..self.blocks[b].phis.len() {
                let p = self.blocks[b].phis[n] as usize;
                let Some(under) = seen[p] else { continue };
                let under = above(&mut sets, under, b);
                let Op::Phi(mut inc) = self.insts[p].op.clone() else {
                    continue;
                };
                // Zero, not an undefined value: a compiler may take a bit made of one as undefined too, also where the
                // other bit of an `and` decides.
                let ty = self.insts[p].ty;
                let any = match self.types[ty.0 as usize] {
                    TypeDef::Int(_) => self.int_const(ty, 0),
                    TypeDef::Float => self.f32(0),
                    _ => continue,
                };
                let mut cut = false;
                for (v, from) in &mut inc {
                    let under = sets.union(under, edges[&(*from, b)]);
                    if *v != any && sets.never(under) {
                        (*v, cut) = (any, true);
                    }
                }
                if cut && inc.iter().any(|x| x.0 != any) {
                    self.insts[p].op = Op::Phi(inc);
                    changed = true;
                }
            }
        }
        if !changed {
            return false;
        }
        let (blocks, insts) = (&mut self.blocks, &mut self.insts);
        for blk in blocks {
            blk.body.retain(|&i| repl[i as usize].is_none());
            if let Some(Term::CondBr(c, t, f)) = blk.term {
                blk.term = Some(Term::CondBr(resolve(&repl, c), t, f));
            }
            for &i in blk.phis.iter().chain(&blk.body) {
                map_operands(&mut insts[i as usize].op, |v| resolve(&repl, v));
            }
        }
        true
    }

    /// One walk of [`Self::drop_unseen`]: per value what it is seen under, `None` where nothing reads it, given that
    /// of the joins.
    fn seen_under(
        &self,
        sets: &mut Sets,
        order: &[usize],
        at: &[Under],
        place: &[u32],
        edges: &Map<(usize, usize), Under>,
        joins: &[Option<Under>],
        above: &impl Fn(&mut Sets, Under, usize) -> Under,
    ) -> Vec<Option<Under>> {
        let mut seen: Vec<Option<Under>> = vec![None; self.insts.len()];
        let read = |sets: &mut Sets, seen: &mut [Option<Under>], v: V, under: Under| {
            if let V::Inst(i) = v {
                let s = &mut seen[i as usize];
                *s = Some(s.map_or(under, |s| sets.common(s, under)));
            }
        };
        for &b in order {
            for &p in &self.blocks[b].phis {
                let (Some(under), Op::Phi(inc)) = (joins[p as usize], &self.insts[p as usize].op)
                else {
                    continue;
                };
                let under = above(sets, under, b);
                for &(v, from) in inc {
                    let under = sets.union(under, edges[&(from, b)]);
                    if !sets.never(under) {
                        read(sets, &mut seen, v, under);
                    }
                }
            }
            if let Some(Term::CondBr(c, ..)) = self.blocks[b].term {
                read(sets, &mut seen, c, at[b]);
            }
        }
        for &b in order.iter().rev() {
            for &i in self.blocks[b].body.iter().rev() {
                let here = at[b];
                let op = &self.insts[i as usize].op;
                let bits = self.int_bits(self.insts[i as usize].ty);
                let through = match op {
                    Op::Select(..) | Op::Cast(..) | Op::Cmp(..) | Op::Extract(..) => true,
                    Op::Bin(Bin::UDiv | Bin::SDiv | Bin::URem, ..) => bits.is_none(),
                    Op::Bin(..) => true,
                    Op::Call(f, _) => self.computes(*f),
                    _ => false,
                };
                if !through {
                    for_each_operand(op, |v| read(sets, &mut seen, v, here));
                    continue;
                }
                // Nothing reads it: neither do its operands count, and the dead code takes it.
                let Some(under) = seen[i as usize] else {
                    continue;
                };
                let under = sets.union(under, here);
                match *op {
                    Op::Select(c, t, f) => {
                        read(sets, &mut seen, c, under);
                        for (v, holds) in [(t, true), (f, false)] {
                            let says = self.says(sets, c, holds);
                            let under = sets.union(under, says);
                            if !sets.never(under) {
                                read(sets, &mut seen, v, under);
                            }
                        }
                    }
                    Op::Bin(op @ (Bin::And | Bin::Or), x, y) if x != y && bits == Some(1) => {
                        let order = |v: V| {
                            if let V::Inst(i) = v {
                                place[i as usize]
                            } else {
                                0
                            }
                        };
                        let (first, later) = if order(x) <= order(y) { (x, y) } else { (y, x) };
                        read(sets, &mut seen, first, under);
                        let says = self.says(sets, first, op == Bin::And);
                        let under = sets.union(under, says);
                        if !sets.never(under) {
                            read(sets, &mut seen, later, under);
                        }
                    }
                    _ => for_each_operand(op, |v| read(sets, &mut seen, v, under)),
                }
            }
        }
        seen
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Attr, Bin, Module, Op, Term, UNDER, V, pred};

    struct Kit {
        m: Module,
        b: usize,
        x: [V; 4],
        store: V,
    }

    /// `main` with four inputs and a store.
    fn kit() -> Kit {
        let mut m = Module::default();
        let (i32t, void) = (m.int(32), m.void());
        let main = m.func_ty(void, vec![]);
        m.function("main", main, None, true);
        let two = m.func_ty(i32t, vec![i32t, i32t]);
        let input = m.function("dx.op.loadInput.i32", two, Some(Attr::ReadNone), false);
        let to = m.func_ty(void, vec![i32t, i32t]);
        let store = m.function("dx.op.bufferStore.i32", to, Some(Attr::NoUnwind), false);
        let b = m.new_block();
        let zero = m.i32(0);
        let x = [0, 1, 2, 3].map(|n| {
            let n = m.i32(n);
            m.call(b, input, vec![n, zero])
        });
        Kit { m, b, x, store }
    }

    fn selects(m: &Module) -> usize {
        m.blocks
            .iter()
            .flat_map(|b| &b.body)
            .filter(|&&i| matches!(m.insts[i as usize].op, Op::Select(..)))
            .count()
    }

    /// A guarded write read by a sum that is itself written under the guard loses its old value; read by a store too,
    /// it keeps it.
    #[test]
    fn an_old_value_goes_where_only_the_guard_s_side_reads_it() {
        for stored in [false, true] {
            let Kit { mut m, b, x, store } = kit();
            let c = m.cmp(b, pred::IULT, x[0], x[1]);
            let r = m.select(b, c, x[1], x[2]);
            let sum = m.bin(b, Bin::Add, r, x[3]);
            let out = m.select(b, c, sum, x[2]);
            m.call(b, store, vec![x[0], out]);
            if stored {
                m.call(b, store, vec![x[1], r]);
            }
            m.terminate(b, Term::Ret);
            m.optimise(UNDER);
            assert_eq!(selects(&m), 1 + usize::from(stored));
        }
    }

    /// Each of two bits may only excuse the other one way round: `a & b`, where `a` was written under a guard only
    /// `b`'s maker reads, must not let both change.
    #[test]
    fn two_bits_do_not_excuse_each_other() {
        let Kit { mut m, b, x, store } = kit();
        let one = m.cmp(b, pred::IULT, x[0], x[1]);
        let two = m.cmp(b, pred::IULT, x[1], x[2]);
        let first = m.select(b, two, x[2], x[3]);
        let first = m.cmp(b, pred::EQ, first, x[0]);
        let later = m.select(b, one, x[1], x[3]);
        let later = m.cmp(b, pred::EQ, later, x[0]);
        let both = m.bin(b, Bin::And, first, later);
        let out = m.select(b, both, x[0], x[1]);
        m.call(b, store, vec![x[0], out]);
        m.terminate(b, Term::Ret);
        m.optimise(UNDER);
        assert_eq!(selects(&m), 3);
    }

    /// The guard of a loop's round says nothing about the value the round before left: a register carried round and
    /// read under the next round's guard keeps its old value.
    #[test]
    fn a_guard_of_another_round_does_not_count() {
        let Kit { mut m, b, x, store } = kit();
        let i32t = m.int(32);
        let (head, exit) = (m.new_block(), m.new_block());
        m.terminate(b, Term::Br(head));
        let (r, n) = (m.phi(head, i32t), m.phi(head, i32t));
        let (one, zero, three) = (m.i32(1), m.i32(0), m.i32(3));
        let c = m.cmp(head, pred::EQ, n, one);
        let read = m.select(head, c, r, zero);
        m.call(head, store, vec![n, read]);
        let next = m.select(head, c, x[0], x[1]);
        let count = m.bin(head, Bin::Add, n, one);
        let more = m.cmp(head, pred::IULT, count, three);
        m.terminate(head, Term::CondBr(more, head, exit));
        m.set_phi(r, vec![(x[2], b), (next, head)]);
        m.set_phi(n, vec![(zero, b), (count, head)]);
        m.terminate(exit, Term::Ret);
        m.optimise(UNDER);
        assert_eq!(selects(&m), 2);
    }

    /// Behind a skip, a register only read under the skip's condition need not be kept over it.
    #[test]
    fn an_edge_whose_value_is_never_seen_brings_none() {
        let Kit { mut m, b, x, store } = kit();
        let i32t = m.int(32);
        let (then, join) = (m.new_block(), m.new_block());
        let c = m.cmp(b, pred::IULT, x[0], x[1]);
        m.terminate(b, Term::CondBr(c, then, join));
        let new = m.bin(then, Bin::Mul, x[2], x[3]);
        m.terminate(then, Term::Br(join));
        let r = m.phi(join, i32t);
        m.set_phi(r, vec![(new, then), (x[2], b)]);
        let out = m.select(join, c, r, x[1]);
        m.call(join, store, vec![x[0], out]);
        m.terminate(join, Term::Ret);
        m.optimise(UNDER);
        let any = m.i32(0);
        let V::Inst(r) = r else { unreachable!() };
        assert!(
            matches!(&m.insts[r as usize].op, Op::Phi(inc) if inc[..] == [(new, then), (any, b)])
        );
    }
}
