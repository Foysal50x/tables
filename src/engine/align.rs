//! Which rows or columns of two versions of a sheet are the same ones, so that a row put in the
//! middle isn't a change to every row below it.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::ops::Range;

/// Where a line is in the older version and in the newer one. One is `None` for a line only the
/// other has.
type Line = (Option<u32>, Option<u32>);

/// Both versions of a sheet's rows or columns in one order.
pub struct Lines {
    pub both: Vec<Line>,
    old: Vec<u32>,
    new: Vec<u32>,
    /// Lines that are in both and moved: where each is in `both` now, and where it was.
    pub moved: HashMap<u32, u32>,
}

impl Lines {
    /// Takes lines as the same when they are in the same place.
    pub fn in_place(count: u32) -> Self {
        let both = (0..count).map(|i| (Some(i), Some(i))).collect();
        Self::from(both, HashMap::new())
    }

    /// `old` and `new` have for each line what it holds, and a name for it. Those that hold the
    /// same are matched first, then those with the same name, then those between two matches when
    /// there are as many of each, or they have no name.
    pub fn matched<K: Hash + Eq>(old: &[Keys<K>], new: &[Keys<K>]) -> Self {
        let known = |all: &[Keys<K>], other: &[Keys<K>]| -> HashSet<usize> {
            let held: HashSet<&K> = other.iter().filter_map(|k| k.holds.as_ref()).collect();
            let is_held = |k: &Keys<K>| k.holds.as_ref().is_some_and(|k| held.contains(k));
            (0..all.len()).filter(|i| is_held(&all[*i])).collect()
        };
        let mut found = Matching {
            old,
            new,
            elsewhere: (known(old, new), known(new, old)),
            both: Vec::new(),
        };
        found.go(0, 0..old.len(), 0..new.len());

        let both = found.both;
        let mut gone: HashMap<&K, Vec<u32>> = HashMap::new();
        for (at, pair) in both.iter().enumerate().rev() {
            if let (Some(i), None) = pair
                && let Some(k) = &old[*i as usize].holds
            {
                gone.entry(k).or_default().push(at as u32);
            }
        }
        let mut moved = HashMap::new();
        for (at, pair) in both.iter().enumerate() {
            if let (None, Some(i)) = pair
                && let Some(k) = &new[*i as usize].holds
                && let Some(was) = gone.get_mut(k).and_then(Vec::pop)
            {
                moved.insert(at as u32, was);
            }
        }
        Self::from(both, moved)
    }

    fn from(both: Vec<Line>, moved: HashMap<u32, u32>) -> Self {
        let places = |of: fn(&Line) -> Option<u32>| {
            let at = both.iter().enumerate();
            at.filter(|(_, pair)| of(pair).is_some())
                .map(|(i, _)| i as u32)
                .collect()
        };
        Self {
            old: places(|pair| pair.0),
            new: places(|pair| pair.1),
            both,
            moved,
        }
    }

    /// Where a line of the older or the newer version is in `both`. Those past the last keep
    /// their distance from it.
    pub fn place(&self, i: u32, is_new: bool) -> u32 {
        let side = if is_new { &self.new } else { &self.old };
        (side.get(i as usize).copied())
            .unwrap_or_else(|| i - side.len() as u32 + self.both.len() as u32)
    }
}

pub struct Keys<K> {
    /// `None` for an empty line, which is like any other.
    pub holds: Option<K>,
    pub name: Option<K>,
}

struct Matching<'a, K> {
    old: &'a [Keys<K>],
    new: &'a [Keys<K>],
    /// Lines of the older and the newer version that the other one also has, somewhere.
    elsewhere: (HashSet<usize>, HashSet<usize>),
    both: Vec<Line>,
}

impl<K: Hash + Eq> Matching<'_, K> {
    fn go(&mut self, pass: usize, mut old: Range<usize>, mut new: Range<usize>) {
        if pass > 1 {
            return self.rest(old, new);
        }
        let of = |k| pick(k, pass);
        while !old.is_empty()
            && !new.is_empty()
            && of(&self.old[old.start]) == of(&self.new[new.start])
        {
            self.pair(old.start, new.start);
            old.start += 1;
            new.start += 1;
        }
        let mut same = 0;
        while same < old.len()
            && same < new.len()
            && of(&self.old[old.end - 1 - same]) == of(&self.new[new.end - 1 - same])
        {
            same += 1;
        }
        let ends = (old.end - same, new.end - same);
        let (mut i, mut j) = (old.start, new.start);
        let anchors = self.anchors(pass, i..ends.0, j..ends.1);
        if anchors.is_empty() {
            self.go(pass + 1, i..ends.0, j..ends.1);
        } else {
            for (a, b) in anchors {
                self.go(pass, i..a, j..b);
                self.pair(a, b);
                (i, j) = (a + 1, b + 1);
            }
            self.go(pass, i..ends.0, j..ends.1);
        }
        for k in 0..same {
            self.pair(ends.0 + k, ends.1 + k);
        }
    }

    fn pair(&mut self, i: usize, j: usize) {
        self.both.push((Some(i as u32), Some(j as u32)));
    }

    /// The most lines found once in each range that are in the same order in both.
    fn anchors(&self, pass: usize, old: Range<usize>, new: Range<usize>) -> Vec<(usize, usize)> {
        let mut seen: HashMap<&K, (usize, usize, usize, usize)> = HashMap::new();
        for i in old {
            if let Some(k) = pick(&self.old[i], pass) {
                let e = seen.entry(k).or_default();
                (e.0, e.1) = (e.0 + 1, i);
            }
        }
        for j in new {
            if let Some(k) = pick(&self.new[j], pass) {
                let e = seen.entry(k).or_default();
                (e.2, e.3) = (e.2 + 1, j);
            }
        }
        let mut pairs: Vec<(usize, usize)> = (seen.into_values())
            .filter(|e| e.0 == 1 && e.2 == 1)
            .map(|e| (e.1, e.3))
            .collect();
        pairs.sort_unstable();
        // The longest rising run of places in the newer one.
        let mut ends: Vec<usize> = Vec::new();
        let mut before = vec![None; pairs.len()];
        for (k, (_, j)) in pairs.iter().enumerate() {
            let len = ends.partition_point(|e| pairs[*e].1 < *j);
            before[k] = len.checked_sub(1).map(|l| ends[l]);
            if len == ends.len() {
                ends.push(k);
            } else {
                ends[len] = k;
            }
        }
        let mut run = Vec::new();
        let mut at = ends.last().copied();
        while let Some(k) = at {
            run.push(pairs[k]);
            at = before[k];
        }
        run.reverse();
        run
    }

    /// Lines with nothing in common. As many of each are taken as changed ones, in order, and
    /// so are ones without a name to tell them apart.
    fn rest(&mut self, mut old: Range<usize>, mut new: Range<usize>) {
        let known = |all: &HashSet<usize>, r: Range<usize>| r.filter(|i| all.contains(i)).count();
        let (a, b) = (
            old.len() - known(&self.elsewhere.0, old.clone()),
            new.len() - known(&self.elsewhere.1, new.clone()),
        );
        if a != b {
            let is_open = |k: &Keys<K>, elsewhere: bool| k.name.is_none() && !elsewhere;
            while !old.is_empty()
                && !new.is_empty()
                && is_open(&self.old[old.start], self.elsewhere.0.contains(&old.start))
                && is_open(&self.new[new.start], self.elsewhere.1.contains(&new.start))
            {
                self.pair(old.start, new.start);
                old.start += 1;
                new.start += 1;
            }
            self.both.extend(old.map(|i| (Some(i as u32), None)));
            self.both.extend(new.map(|j| (None, Some(j as u32))));
            return;
        }
        // Those the other version has somewhere else have moved, and are no pair.
        let mut j = new.start;
        for i in old {
            if self.elsewhere.0.contains(&i) {
                self.both.push((Some(i as u32), None));
                continue;
            }
            while self.elsewhere.1.contains(&j) {
                self.both.push((None, Some(j as u32)));
                j += 1;
            }
            self.pair(i, j);
            j += 1;
        }
        self.both
            .extend((j..new.end).map(|j| (None, Some(j as u32))));
    }
}

fn pick<K>(k: &Keys<K>, pass: usize) -> Option<&K> {
    if pass == 0 {
        k.holds.as_ref()
    } else {
        k.name.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Matches lines written as `name:rest`, or just a name.
    fn lines(old: &[&'static str], new: &[&'static str]) -> Lines {
        let keys = |all: &[&'static str]| -> Vec<Keys<&'static str>> {
            let key = |s: &&'static str| Keys {
                holds: Some(*s).filter(|s| !s.is_empty()),
                name: s.split(':').next().filter(|s| !s.is_empty()),
            };
            all.iter().map(key).collect()
        };
        Lines::matched(&keys(old), &keys(new))
    }

    fn pairs(old: &[&'static str], new: &[&'static str]) -> Vec<(i64, i64)> {
        let at = |i: Option<u32>| i.map_or(-1, i64::from);
        let both = lines(old, new).both;
        both.into_iter().map(|(a, b)| (at(a), at(b))).collect()
    }

    #[test]
    fn lines_put_in_and_taken_out_are_told_from_changed_ones() {
        let old = ["head", "a:1", "b:2", "", "total:x"];
        assert_eq!(
            pairs(&old, &["head", "a:1", "new:5", "b:3", "", "total:y"]),
            [(0, 0), (1, 1), (-1, 2), (2, 3), (3, 4), (4, 5)]
        );
        assert_eq!(
            pairs(&old, &["head", "b:2", "", "total:x"]),
            [(0, 0), (1, -1), (2, 1), (3, 2), (4, 3)]
        );
        // One renamed and changed is still the only one that can be it.
        assert_eq!(
            pairs(&["a:1", "b:2", "c:3"], &["a:1", "z:9", "c:3"]),
            [(0, 0), (1, 1), (2, 2)]
        );
        assert_eq!(pairs(&[], &["a:1"]), [(-1, 0)]);
        // `:` leaves out the name.
        assert_eq!(
            pairs(&["a:1", ":2"], &["a:1", ":3", "", "z:1"]),
            [(0, 0), (1, 1), (-1, 2), (-1, 3)]
        );
    }

    #[test]
    fn lines_in_another_order_have_moved() {
        let l = lines(&["a:1", "b:2", "c:3"], &["c:3", "b:2", "a:1"]);
        let kept = l.both.iter().filter(|p| p.0.is_some() && p.1.is_some());
        assert_eq!((kept.count(), l.moved.len()), (1, 2));
        for (now, was) in &l.moved {
            let (now, was) = (l.both[*now as usize].1, l.both[*was as usize].0);
            assert_eq!(now.unwrap() + was.unwrap(), 2);
        }
    }

    #[test]
    fn places_keep_their_order_and_go_on_past_the_end() {
        let l = lines(&["a:1", "b:2"], &["a:1", "n:7", "b:2"]);
        let place = |is_new| [0, 1, 2, 3].map(|i| l.place(i, is_new));
        assert_eq!(place(false), [0, 2, 3, 4]);
        assert_eq!(place(true), [0, 1, 2, 3]);
    }
}
