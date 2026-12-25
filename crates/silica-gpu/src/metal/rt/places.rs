//! mac (`SILICA_METAL_RT_TOP_PLACES`): the places of a top level's instances, so that Metal can refit it.
//!
//! The title describes its top levels anew each frame, in another order and relative to the camera. A refit keeps
//! the tree and only moves its boxes, so it traces well while each place holds an object near where the last one
//! stood. So the layer gives each instance a place of its own and keeps it there from build to build:
//!
//! - The camera's step is the middle one of the steps of all instances whose bottom level is named once now and
//!   once before; with it taken off, what stands still is where it was.
//! - An instance goes to the place that held the same bottom level nearest to it. What is left over goes to free
//!   places. Both count as moved far when the place's last object stood away from it.
//! - A place without an instance stays in the tree with a mask of 0 where its last one stood.
//! - The tree is made anew when the places do not suffice, when many moved far, and after [`REFITS`] refits.
//!
//! Only how fast rays go depends on this, never what they hit: every place's record is written for every build.

use std::collections::HashMap;

/// Refits in a row before the tree is made anew.
const REFITS: u32 = 120;
/// One in this many instances may have moved far before the tree is made anew.
const FAR: usize = 16;
/// An object this near to where its place's last one stood has not moved far, in the title's units (metres).
const NEAR: f32 = 8.0;
/// Two positions of one object that stands still differ by less.
const STILL: f32 = 0.05;
/// Fewer steps than this say nothing about the camera.
const STEPS: usize = 8;
/// Leftovers are compared each with each up to this many pairs.
const PAIRS: usize = 1 << 16;
/// No instance.
pub(super) const FREE: u32 = u32::MAX;

type Point = [f32; 3];

/// An instance a ray can meet: its number in the title's list, its bottom level's name, where it stands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Item {
    pub(super) index: u32,
    pub(super) bottom: u64,
    pub(super) at: Point,
}

#[derive(Clone, Copy, Debug)]
struct Place {
    bottom: u64,
    at: Point,
}

/// What a top level's places held at its last build.
#[derive(Default, Debug)]
pub(super) struct Places {
    places: Vec<Place>,
    refits: u32,
}

/// Where the instances go in this build.
#[derive(Debug, PartialEq)]
pub(super) struct Plan {
    /// Per place the title's number of its instance, or [`FREE`].
    pub(super) instances: Vec<u32>,
    /// Per place where it stands, a free one too.
    pub(super) at: Vec<Point>,
    /// The tree of the last build serves.
    pub(super) refit: bool,
}

fn apart(a: Point, b: Point) -> f32 {
    (0..3).map(|k| (a[k] - b[k]) * (a[k] - b[k])).sum()
}

/// Places for `n` instances: some room, in steps, so that the count seldom changes.
fn room(n: usize) -> usize {
    (n + n / 16 + 1).next_multiple_of(64)
}

impl Places {
    pub(super) fn len(&self) -> usize {
        self.places.len()
    }

    /// The step of the camera since the last build.
    fn step(&self, items: &[Item]) -> Point {
        // Per bottom level: how often named before and now, and the positions.
        let mut seen: HashMap<u64, (u32, u32, Point, Point)> = HashMap::with_capacity(self.places.len());
        for p in &self.places {
            let s = seen.entry(p.bottom).or_insert((0, 0, p.at, p.at));
            s.0 += 1;
        }
        for i in items {
            if let Some(s) = seen.get_mut(&i.bottom) {
                s.1 += 1;
                s.3 = i.at;
            }
        }
        let steps: Vec<Point> =
            seen.values().filter(|s| s.0 == 1 && s.1 == 1).map(|s| std::array::from_fn(|k| s.3[k] - s.2[k])).collect();
        if steps.len() < STEPS {
            return [0.0; 3];
        }
        std::array::from_fn(|k| {
            let mut one: Vec<f32> = steps.iter().map(|s| s[k]).collect();
            let middle = one.len() / 2;
            *one.select_nth_unstable_by(middle, f32::total_cmp).1
        })
    }

    /// Places for `items` (finite positions). `standing`: the tree of the last build is there to be refitted.
    pub(super) fn plan(&mut self, items: &[Item], standing: bool) -> Plan {
        let may = standing && self.refits < REFITS && items.len() <= self.places.len();
        let kept = if may { self.keep(items) } else { None };
        let refit = kept.is_some();
        let taken = kept.unwrap_or_else(|| self.anew(items));
        let mut instances = vec![FREE; self.places.len()];
        for (item, place) in items.iter().zip(taken) {
            instances[place as usize] = item.index;
            self.places[place as usize] = Place { bottom: item.bottom, at: item.at };
        }
        // A free place names nothing the next build could look for.
        for (place, _) in self.places.iter_mut().zip(&instances).filter(|(_, i)| **i == FREE) {
            place.bottom = 0;
        }
        Plan { instances, at: self.places.iter().map(|p| p.at).collect(), refit }
    }

    /// Places in the list's order; the spare ones where instances stand. Returns each instance's place.
    fn anew(&mut self, items: &[Item]) -> Vec<u32> {
        let n = room(items.len());
        let spot = |k: usize| items.get(k * items.len() / n).map_or([0.0; 3], |i| i.at);
        self.places = (0..n).map(|k| Place { bottom: 0, at: items.get(k).map_or_else(|| spot(k), |i| i.at) }).collect();
        self.refits = 0;
        (0..items.len() as u32).collect()
    }

    /// Each instance's place in the standing tree; none when too many would move far.
    fn keep(&mut self, items: &[Item]) -> Option<Vec<u32>> {
        let step = self.step(items);
        for p in &mut self.places {
            p.at = std::array::from_fn(|k| p.at[k] + step[k]);
        }
        let mut taken = vec![FREE; items.len()];
        let mut used = vec![false; self.places.len()];
        // Both sides by bottom level, then along x: what stands still meets in one walk.
        let mut old: Vec<u32> = (0..self.places.len() as u32).filter(|&p| self.places[p as usize].bottom != 0).collect();
        old.sort_unstable_by(|&a, &b| {
            let (a, b) = (&self.places[a as usize], &self.places[b as usize]);
            a.bottom.cmp(&b.bottom).then(a.at[0].total_cmp(&b.at[0]))
        });
        let mut new: Vec<u32> = (0..items.len() as u32).collect();
        new.sort_unstable_by(|&a, &b| {
            let (a, b) = (&items[a as usize], &items[b as usize]);
            a.bottom.cmp(&b.bottom).then(a.at[0].total_cmp(&b.at[0]))
        });
        let mut from = 0;
        for &n in &new {
            let i = &items[n as usize];
            let before = |p: &Place| p.bottom < i.bottom || (p.bottom == i.bottom && p.at[0] < i.at[0] - STILL);
            while from < old.len() && before(&self.places[old[from] as usize]) {
                from += 1;
            }
            let near = old[from..].iter().take_while(|&&o| {
                let p = &self.places[o as usize];
                p.bottom == i.bottom && p.at[0] <= i.at[0] + STILL
            });
            for &o in near {
                if !used[o as usize] && apart(self.places[o as usize].at, i.at) < STILL * STILL {
                    used[o as usize] = true;
                    taken[n as usize] = o;
                    break;
                }
            }
        }
        // What moved: the nearest place left of its bottom level.
        let mut left: HashMap<u64, Vec<u32>> = HashMap::new();
        for &o in old.iter().filter(|&&o| !used[o as usize]) {
            left.entry(self.places[o as usize].bottom).or_default().push(o);
        }
        let mut far = 0;
        let mut pairs = 0;
        let mut rest = Vec::new();
        let moved: Vec<u32> = new.iter().copied().filter(|&n| taken[n as usize] == FREE).collect();
        for n in moved {
            let i = &items[n as usize];
            let Some(places) = left.get_mut(&i.bottom).filter(|p| !p.is_empty()) else {
                rest.push(n);
                continue;
            };
            pairs += places.len();
            if pairs > PAIRS {
                return None;
            }
            let k = self.nearest(places, i.at);
            // An object of the same shape elsewhere is as new as any.
            if apart(self.places[places[k] as usize].at, i.at) > NEAR * NEAR {
                rest.push(n);
                continue;
            }
            let o = places.swap_remove(k);
            used[o as usize] = true;
            taken[n as usize] = o;
        }
        // What is new: the nearest free place.
        if rest.len() * FAR > items.len().max(FAR) {
            return None;
        }
        let mut free: Vec<u32> = (0..self.places.len() as u32).filter(|&p| !used[p as usize]).collect();
        for n in rest {
            pairs += free.len();
            if pairs > PAIRS * FAR || free.is_empty() {
                return None;
            }
            let at = items[n as usize].at;
            let k = self.nearest(&free, at);
            let o = free.swap_remove(k);
            far += usize::from(apart(self.places[o as usize].at, at) > NEAR * NEAR);
            taken[n as usize] = o;
        }
        // Far ones add up over the refits: each leaves the tree a little worse.
        self.refits += 1 + (far * FAR * 4 / items.len().max(1)) as u32;
        Some(taken)
    }

    /// Which of `places` (not empty) is nearest to `at`.
    fn nearest(&self, places: &[u32], at: Point) -> usize {
        let key = |k: &usize| apart(self.places[places[*k] as usize].at, at);
        (0..places.len()).min_by(|a, b| key(a).total_cmp(&key(b))).unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A town of `n` objects of `shapes` bottom levels.
    fn town(n: usize, shapes: u64) -> Vec<Item> {
        let mut s = 0x1234_5678u32;
        let mut next = || {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            (s >> 8) as f32 / 16_777_216.0
        };
        (0..n)
            .map(|k| Item {
                index: k as u32,
                bottom: 1 + if k < 40 { k as u64 } else { 40 + k as u64 % shapes },
                at: [next() * 1800.0 - 900.0, next() * 1800.0 - 900.0, next() * 30.0],
            })
            .collect()
    }

    /// In another order, seen from a camera further on.
    fn later(items: &[Item], step: Point) -> Vec<Item> {
        let n = items.len();
        (0..n)
            .map(|k| {
                let i = items[(k * 7 + 3) % n];
                Item { index: k as u32, bottom: i.bottom, at: std::array::from_fn(|a| i.at[a] - step[a]) }
            })
            .collect()
    }

    /// Every instance has one place, and stands where the plan says.
    fn whole(plan: &Plan, items: &[Item]) {
        assert_eq!(plan.instances.len(), plan.at.len());
        let mut seen: Vec<u32> = plan.instances.iter().copied().filter(|&i| i != FREE).collect();
        seen.sort_unstable();
        let mut want: Vec<u32> = items.iter().map(|i| i.index).collect();
        want.sort_unstable();
        assert_eq!(seen, want);
        for (place, &i) in plan.instances.iter().enumerate().filter(|(_, i)| **i != FREE) {
            assert_eq!(plan.at[place], items.iter().find(|x| x.index == i).unwrap().at);
        }
    }

    #[test]
    fn what_stands_still_keeps_its_place_in_any_order() {
        let first = town(1000, 60);
        let mut places = Places::default();
        let a = places.plan(&first, false);
        assert!(!a.refit);
        whole(&a, &first);
        let step = [12.5, -3.25, 0.5];
        let second = later(&first, step);
        let b = places.plan(&second, true);
        assert!(b.refit);
        whole(&b, &second);
        for (was, now) in a.at.iter().zip(&b.at) {
            assert!(apart([was[0] - step[0], was[1] - step[1], was[2] - step[2]], *now) < STILL * STILL);
        }
    }

    #[test]
    fn some_that_come_go_and_drive_are_refitted_and_many_are_not() {
        let first = town(1000, 60);
        let mut places = Places::default();
        places.plan(&first, false);
        let mut second = first.clone();
        second.truncate(980);
        for i in second.iter_mut().step_by(30) {
            i.at[0] += 1.5;
        }
        second.push(Item { index: 5000, bottom: 9999, at: [1.0, 2.0, 3.0] });
        let b = places.plan(&second, true);
        assert!(b.refit);
        whole(&b, &second);
        // Somewhere else, with other objects: a new tree.
        let mut other = town(1000, 60);
        for i in &mut other {
            i.bottom += 100_000;
        }
        let c = places.plan(&other, true);
        assert!(!c.refit);
        whole(&c, &other);
    }

    #[test]
    fn a_tree_that_does_not_stand_or_is_too_small_is_built() {
        let first = town(100, 10);
        let mut places = Places::default();
        places.plan(&first, false);
        assert!(!places.plan(&first, false).refit, "no tree stands");
        assert!(places.plan(&first, true).refit);
        let more = town(places.len() + 1, 10);
        let b = places.plan(&more, true);
        assert!(!b.refit);
        whole(&b, &more);
        // And in time in any case.
        assert!((0..=REFITS).any(|_| !places.plan(&more, true).refit));
    }

    #[test]
    fn none_and_one_have_places() {
        let mut places = Places::default();
        whole(&places.plan(&[], false), &[]);
        whole(&places.plan(&[], true), &[]);
        let one = town(1, 1);
        whole(&places.plan(&one, true), &one);
    }

    #[test]
    fn a_big_town_is_quick() {
        let first = town(5000, 300);
        let mut places = Places::default();
        places.plan(&first, false);
        let second = later(&first, [0.6, 0.0, 0.0]);
        let from = std::time::Instant::now();
        for _ in 0..20 {
            assert!(places.plan(&second, true).refit);
        }
        eprintln!("a plan of 5000: {:.3} ms", from.elapsed().as_secs_f64() * 50.0);
    }
}
