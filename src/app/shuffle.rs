//! Shuffle as an order, not a dice roll per track: every entry plays once
//! before any plays again, and Previous walks back through what played, so
//! Next then Previous returns to the same track.
//!
//! The order holds entries by what they are — file and cue offset — not by
//! index, so it survives the playlist being sorted, trimmed or added to.
//! Before each use it is brought in line with the playlist: entries gone
//! are dropped, new ones are dealt in among those still to come, and a track
//! picked by hand moves to just after the one it interrupted, so nothing
//! still to come is skipped.

use std::path::PathBuf;

use lantern_playlist::Entry;

/// An entry's identity: its file, and where in it a cue track starts.
pub(crate) type Key = (PathBuf, u64);

pub(crate) fn key(e: &Entry) -> Key {
    (e.path.clone(), e.segment.map_or(0.0, |s| s.start).to_bits())
}

#[derive(Debug, Default)]
pub(crate) struct Shuffle {
    order: Vec<Key>,
    /// The entry that was current when last asked: a different one now,
    /// not next to it in the order, was picked by hand.
    at: Option<Key>,
}

impl Shuffle {
    /// Forget the order: shuffle was turned off, or on afresh.
    pub fn reset(&mut self) {
        self.order.clear();
        self.at = None;
    }

    /// The entry to play after `current`, out of `keys` (the playlist's, in
    /// its order). At the end of the order, `None` — or with `repeat`, a new
    /// order, starting from here.
    pub fn next(
        &mut self,
        keys: &[Key],
        current: Option<usize>,
        repeat: bool,
        random: &mut dyn FnMut(usize) -> usize,
    ) -> Option<usize> {
        let pos = self.sync(keys, current?, random)?;
        if pos + 1 >= self.order.len() {
            if !repeat || keys.len() < 2 {
                return (repeat && keys.len() == 1).then_some(0);
            }
            self.deal(keys, current?, random);
            return index(keys, &self.order[1]);
        }
        index(keys, &self.order[pos + 1])
    }

    /// The entry that played before `current`. At the start of the order,
    /// `None` — or with `repeat`, the order's last.
    pub fn previous(
        &mut self,
        keys: &[Key],
        current: Option<usize>,
        repeat: bool,
        random: &mut dyn FnMut(usize) -> usize,
    ) -> Option<usize> {
        let pos = self.sync(keys, current?, random)?;
        let before = match pos {
            0 if repeat => self.order.len() - 1,
            0 => return None,
            p => p - 1,
        };
        index(keys, &self.order[before])
    }

    /// Bring the order in line with the playlist; the current entry's place
    /// in it.
    fn sync(
        &mut self,
        keys: &[Key],
        current: usize,
        random: &mut dyn FnMut(usize) -> usize,
    ) -> Option<usize> {
        let now = keys.get(current)?.clone();
        let mut pos = self.order.iter().position(|k| *k == now);
        if pos.is_none() {
            self.deal(keys, current, random);
            self.at = Some(now);
            return Some(0);
        }
        self.order.retain(|k| keys.contains(k));
        pos = self.order.iter().position(|k| *k == now);
        let mut p = pos?;

        // Picked by hand: play on from here, after the one it interrupted.
        if let Some(was) = self.at.as_ref().filter(|w| **w != now)
            && let Some(w) = self.order.iter().position(|k| k == was)
            && p != (w + 1) % self.order.len()
            && w != (p + 1) % self.order.len()
        {
            let k = self.order.remove(p);
            let w = if p < w { w - 1 } else { w };
            self.order.insert(w + 1, k);
            p = w + 1;
        }
        self.at = Some(now);

        // New entries go somewhere among those still to come.
        for k in keys {
            if !self.order.contains(k) {
                let room = self.order.len() - p;
                let at = p + 1 + random(room);
                self.order.insert(at, k.clone());
            }
        }
        Some(p)
    }

    /// A fresh order: `current`, then everything else at random.
    fn deal(&mut self, keys: &[Key], current: usize, random: &mut dyn FnMut(usize) -> usize) {
        let mut seen = std::collections::HashSet::from([&keys[current]]);
        let mut rest: Vec<Key> = keys.iter().filter(|k| seen.insert(*k)).cloned().collect();
        // Fisher–Yates.
        for i in (1..rest.len()).rev() {
            rest.swap(i, random(i + 1));
        }
        self.order = std::iter::once(keys[current].clone()).chain(rest).collect();
        self.at = Some(keys[current].clone());
    }
}

/// Where `key` sits in the playlist.
fn index(keys: &[Key], key: &Key) -> Option<usize> {
    keys.iter().position(|k| k == key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(n: usize) -> Vec<Key> {
        (0..n)
            .map(|i| (PathBuf::from(format!("{i}.mp3")), 0))
            .collect()
    }

    /// A deterministic "random": a small LCG.
    fn rng() -> impl FnMut(usize) -> usize {
        let mut x: u64 = 12345;
        move |n| {
            x = x
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((x >> 33) % n.max(1) as u64) as usize
        }
    }

    /// Play through: each entry in the order, from `start`.
    fn walk(s: &mut Shuffle, k: &[Key], start: usize, steps: usize) -> Vec<usize> {
        let mut r = rng();
        let mut cur = start;
        let mut seen = vec![cur];
        for _ in 0..steps {
            match s.next(k, Some(cur), false, &mut r) {
                Some(n) => {
                    cur = n;
                    seen.push(n);
                }
                None => break,
            }
        }
        seen
    }

    #[test]
    fn plays_everything_once_then_stops() {
        let k = keys(8);
        let mut s = Shuffle::default();
        let mut seen = walk(&mut s, &k, 3, 20);
        assert_eq!(seen.len(), 8, "stops after one pass: {seen:?}");
        seen.sort_unstable();
        assert_eq!(seen, (0..8).collect::<Vec<_>>());
    }

    #[test]
    fn previous_retraces_next() {
        let k = keys(10);
        let mut s = Shuffle::default();
        let mut r = rng();
        let forward = walk(&mut s, &k, 0, 5);
        let mut cur = *forward.last().unwrap();
        let mut back = vec![cur];
        while let Some(p) = s.previous(&k, Some(cur), false, &mut r) {
            cur = p;
            back.push(p);
        }
        back.reverse();
        assert_eq!(back, forward);
        // And forward again is the same way.
        assert_eq!(
            s.next(&k, Some(forward[0]), false, &mut r),
            Some(forward[1])
        );
    }

    #[test]
    fn repeat_deals_a_new_order() {
        let k = keys(4);
        let mut s = Shuffle::default();
        let mut r = rng();
        let mut cur = 0;
        for _ in 0..20 {
            cur = s
                .next(&k, Some(cur), true, &mut r)
                .expect("repeat never ends");
        }
        // Back over the wrap and forward again lands where it was.
        let back = s.previous(&k, Some(cur), true, &mut r).unwrap();
        assert_eq!(s.next(&k, Some(back), true, &mut r), Some(cur));
    }

    #[test]
    fn survives_sorting_and_new_entries() {
        let mut k = keys(6);
        let mut s = Shuffle::default();
        let mut r = rng();
        let first = s.next(&k, Some(0), false, &mut r).unwrap();
        let second = s.next(&k, Some(first), false, &mut r).unwrap();
        let (a, b) = (k[first].clone(), k[second].clone());
        // Reverse the playlist and add two: the order is kept by identity.
        k.reverse();
        k.push((PathBuf::from("new1.mp3"), 0));
        k.push((PathBuf::from("new2.mp3"), 0));
        // Everything not yet played still plays, the new entries
        // included, once each; the next in line among them.
        let at = k.iter().position(|x| *x == a).unwrap();
        let rest = walk(&mut s, &k, at, 20);
        let rest: Vec<Key> = rest.iter().map(|&i| k[i].clone()).collect();
        assert_eq!(rest.len() + 1, k.len(), "{rest:?}");
        assert!(rest.contains(&b));
    }

    #[test]
    fn a_pick_by_hand_skips_nothing() {
        let k = keys(8);
        let mut s = Shuffle::default();
        let mut r = rng();
        let second = s.next(&k, Some(0), false, &mut r).unwrap();
        // Pick something else instead of the second; then play on.
        let pick = (0..8).find(|&i| i != 0 && i != second).unwrap();
        // Previous from the pick goes back to the one it interrupted.
        assert_eq!(s.previous(&k, Some(pick), false, &mut r), Some(0));
        let rest = walk(&mut s, &k, pick, 20);
        assert_eq!(rest.len(), 7, "all but the first still to come: {rest:?}");
        assert!(rest.contains(&second));
    }
}
