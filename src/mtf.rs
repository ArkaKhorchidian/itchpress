//! Move-to-front ranks over the 65,536 possible stock locates in O(log n).
//!
//! The rank of a locate is the number of distinct locates touched more recently. Each
//! touched locate holds a logical "last touch" time; a Fenwick tree over times counts how
//! many are newer. Locates never touched rank after all touched ones, in index order,
//! tracked by a second Fenwick tree. Times are renumbered when the clock runs out.

// `i & i.wrapping_neg()` is the textbook Fenwick lowest-set-bit step; newer clippy
// suggests `isolate_lowest_one`, which older toolchains don't have.
#![allow(unknown_lints, clippy::manual_isolate_lowest_one)]

const NLOC: usize = 1 << 16;
const CAP: usize = 1 << 16;

struct Fenwick {
    t: Vec<i32>,
}

impl Fenwick {
    /// Fenwick tree over positions 1..=n (n a power of two).
    fn new(n: usize) -> Self {
        Fenwick { t: vec![0; n + 1] }
    }

    fn all_ones(n: usize) -> Self {
        let mut t = vec![0i32; n + 1];
        for (i, v) in t.iter_mut().enumerate().skip(1) {
            *v = (i & i.wrapping_neg()) as i32; // node i covers lowbit(i) ones
        }
        Fenwick { t }
    }

    #[inline]
    fn add(&mut self, mut i: usize, d: i32) {
        while i < self.t.len() {
            self.t[i] += d;
            i += i & i.wrapping_neg();
        }
    }

    #[inline]
    fn prefix(&self, mut i: usize) -> i32 {
        let mut s = 0;
        while i > 0 {
            s += self.t[i];
            i &= i - 1;
        }
        s
    }

    /// Smallest position whose prefix sum reaches k (k >= 1).
    #[inline]
    fn kth(&self, mut k: i32) -> usize {
        let n = self.t.len() - 1;
        let mut pos = 0;
        let mut step = n;
        while step > 0 {
            let next = pos + step;
            if next <= n && self.t[next] < k {
                pos = next;
                k -= self.t[next];
            }
            step >>= 1;
        }
        pos + 1
    }
}

pub struct Mtf {
    time: Vec<u32>, // 0 = never touched
    time_loc: Vec<u16>,
    by_time: Fenwick,
    untouched: Fenwick, // position loc+1
    active: u32,
    clock: usize,
}

impl Default for Mtf {
    fn default() -> Self {
        Self::new()
    }
}

impl Mtf {
    pub fn new() -> Self {
        Mtf {
            time: vec![0; NLOC],
            time_loc: vec![0; CAP + 1],
            by_time: Fenwick::new(CAP),
            untouched: Fenwick::all_ones(NLOC),
            active: 0,
            clock: 1,
        }
    }

    /// Current rank of `loc` (0 = most recently touched).
    #[inline]
    pub fn rank(&self, loc: u16) -> usize {
        let t = self.time[loc as usize] as usize;
        if t > 0 {
            (self.active as i32 - self.by_time.prefix(t)) as usize
        } else {
            self.active as usize + self.untouched.prefix(loc as usize) as usize
        }
    }

    /// The locate currently at `rank`.
    #[inline]
    pub fn select(&self, rank: usize) -> Option<u16> {
        if rank >= NLOC {
            return None;
        }
        if rank < self.active as usize {
            let t = self.by_time.kth(self.active as i32 - rank as i32);
            Some(self.time_loc[t])
        } else {
            let k = (rank - self.active as usize + 1) as i32;
            Some((self.untouched.kth(k) - 1) as u16)
        }
    }

    pub fn touch(&mut self, loc: u16) {
        let l = loc as usize;
        if self.time[l] > 0 {
            self.by_time.add(self.time[l] as usize, -1);
        } else {
            self.untouched.add(l + 1, -1);
            self.active += 1;
        }
        if self.clock > CAP {
            self.renumber(l);
        }
        let t = self.clock;
        self.clock += 1;
        self.time[l] = t as u32;
        self.time_loc[t] = loc;
        self.by_time.add(t, 1);
    }

    /// Compact times to 1..=active-1 keeping order (`skip` is being re-touched).
    fn renumber(&mut self, skip: usize) {
        let mut live: Vec<(u32, u16)> = (0..NLOC)
            .filter(|&l| self.time[l] > 0 && l != skip)
            .map(|l| (self.time[l], l as u16))
            .collect();
        live.sort_unstable();
        self.by_time = Fenwick::new(CAP);
        for (i, &(_, l)) in live.iter().enumerate() {
            let t = i + 1;
            self.time[l as usize] = t as u32;
            self.time_loc[t] = l;
            self.by_time.add(t, 1);
        }
        self.clock = live.len() + 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reference implementation: a plain move-to-front list.
    struct Naive(Vec<u16>);
    impl Naive {
        fn rank(&self, l: u16) -> usize {
            self.0.iter().position(|&x| x == l).unwrap()
        }
        fn touch(&mut self, l: u16) {
            let r = self.rank(l);
            self.0.copy_within(0..r, 1);
            self.0[0] = l;
        }
    }

    #[test]
    fn matches_naive_mtf() {
        let mut fast = Mtf::new();
        let mut naive = Naive((0..=u16::MAX).collect());
        let mut x = 12345u64;
        for i in 0..200_000 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let l = if i % 3 == 0 {
                (x % 65536) as u16
            } else {
                (x % 40) as u16
            };
            let r = naive.rank(l);
            assert_eq!(fast.rank(l), r);
            assert_eq!(fast.select(r), Some(l));
            fast.touch(l);
            naive.touch(l);
        }
        for probe in [0u16, 1, 39, 40, 1000, 65535] {
            let r = naive.rank(probe);
            assert_eq!(fast.rank(probe), r);
            assert_eq!(fast.select(r), Some(probe));
        }
    }

    #[test]
    fn survives_renumbering() {
        let mut fast = Mtf::new();
        let mut naive = Naive((0..=u16::MAX).collect());
        for i in 0..(CAP as u32 + 5000) {
            let l = (i % 7) as u16 * 100;
            assert_eq!(fast.rank(l), naive.rank(l));
            fast.touch(l);
            naive.touch(l);
        }
        assert_eq!(fast.rank(12345), naive.rank(12345));
    }
}
