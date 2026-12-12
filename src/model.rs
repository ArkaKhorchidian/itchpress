//! The shared order-book model.
//!
//! The encoder and the decoder each run an identical copy of this model and advance it
//! with [`Model::apply`] after every message.
//!
//! References to live orders are coded in two steps: the stock (as a move-to-front rank
//! over recently active stocks) and then the order's rank among that stock's live
//! orders, newest first. Both numbers are tiny compared with raw reference numbers. Because both sides see the same history,
//! anything the model can predict (an execution's stock and price, whether a cancel
//! removes the whole order, the next order reference or match number) never has to be
//! stored. `apply` must therefore be a pure function of the message bytes.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

use crate::bytes::{be16, be32, be48, be64};
use crate::mtf::Mtf;

/// Multiplicative hasher for order reference numbers (dense, mostly increasing u64s).
#[derive(Default)]
pub struct RefHasher(u64);

impl Hasher for RefHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0.rotate_left(8) ^ b as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        }
    }
    fn write_u64(&mut self, i: u64) {
        self.0 = i.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
}

#[inline]
fn side_ix(side: u8) -> usize {
    (side != b'B') as usize
}

pub type RefMap<V> = HashMap<u64, V, BuildHasherDefault<RefHasher>>;

/// A resting order as far as the model needs to know it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Order {
    pub loc: u16,
    pub side: u8,
    pub shares: u32,
    pub price: u32,
    /// Position in the sequence of all orders added (adds and replacement orders).
    pub seq: u64,
}

pub struct Model {
    /// Live orders keyed by order reference number.
    pub book: RefMap<Order>,
    /// Highest order reference seen so far; new references land just above it.
    pub max_ref: u64,
    /// Last match number; the next execution is almost always `last_match + 1`.
    pub last_match: u64,
    /// Timestamp of the previous message.
    pub prev_ts: u64,
    /// Sequence number the next added order will get.
    pub next_seq: u64,
    /// Live orders per stock locate as (add sequence, reference), oldest first.
    pub live: Vec<Vec<(u64, u64)>>,
    /// Last order price per stock locate.
    pub last_px: Vec<u32>,
    /// Last order price per stock locate and side (0 = buy, 1 = sell).
    pub last_px_side: Vec<[u32; 2]>,
    /// Stock locates in move-to-front order of order activity.
    pub mtf: Mtf,
    /// Ticker per stock locate (from the stock directory or the first add).
    pub stock: Vec<[u8; 8]>,
    pub has_stock: Vec<bool>,
}

impl Default for Model {
    fn default() -> Self {
        Self::new()
    }
}

impl Model {
    pub fn new() -> Self {
        Model {
            book: RefMap::with_capacity_and_hasher(1 << 22, Default::default()),
            max_ref: 0,
            last_match: 0,
            prev_ts: 0,
            next_seq: 0,
            live: vec![Vec::new(); 65536],
            last_px: vec![0; 65536],
            last_px_side: vec![[0; 2]; 65536],
            mtf: Mtf::new(),
            stock: vec![[b' '; 8]; 65536],
            has_stock: vec![false; 65536],
        }
    }

    /// Price prediction for a new order on `loc`/`side`.
    #[inline]
    pub fn predict_px(&self, loc: usize, side: u8) -> u32 {
        let p = self.last_px_side[loc][side_ix(side)];
        if p != 0 {
            p
        } else {
            self.last_px[loc]
        }
    }

    fn set_px(&mut self, loc: usize, side: u8, price: u32) {
        self.last_px[loc] = price;
        self.last_px_side[loc][side_ix(side)] = price;
    }

    /// Move-to-front rank of a locate (0 = most recently added-to stock).
    #[inline]
    pub fn mtf_rank(&self, loc: u16) -> usize {
        self.mtf.rank(loc)
    }

    fn mtf_touch(&mut self, loc: u16) {
        self.mtf.touch(loc);
    }

    fn insert(&mut self, r: u64, o: Order) {
        self.live[o.loc as usize].push((o.seq, r));
        self.book.insert(r, o);
        self.next_seq += 1;
    }

    fn remove(&mut self, r: u64) -> Option<Order> {
        let o = self.book.remove(&r)?;
        let list = &mut self.live[o.loc as usize];
        let i = list.partition_point(|&(s, _)| s < o.seq);
        list.remove(i); // cheap: most removed orders are near the newest end
        Some(o)
    }

    /// Rank of a live order among its stock's live orders (0 = newest).
    #[inline]
    pub fn rank_in_stock(&self, o: &Order) -> usize {
        let list = &self.live[o.loc as usize];
        list.len() - 1 - list.partition_point(|&(s, _)| s < o.seq)
    }

    /// Reference of the live order at `rank` (0 = newest) on stock `loc`.
    #[inline]
    pub fn ref_at(&self, loc: u16, rank: u64) -> Option<u64> {
        let list = &self.live[loc as usize];
        let i = (list.len() as u64).checked_sub(rank + 1)?;
        Some(list[i as usize].1)
    }

    fn reduce(&mut self, r: u64, by: u32) {
        if let Some(o) = self.book.get_mut(&r) {
            o.shares = o.shares.saturating_sub(by);
            if o.shares == 0 {
                self.remove(r);
            }
        }
    }

    /// Advance the model by one message (any bytes, including malformed ones).
    pub fn apply(&mut self, m: &[u8]) {
        if m.len() >= 11 {
            self.prev_ts = be48(&m[5..11]);
        }
        if m.is_empty() {
            return;
        }
        let loc = if m.len() >= 3 {
            be16(&m[1..3]) as usize
        } else {
            0
        };
        // Every order-related message refreshes its stock's recency.
        if m.len() >= 3 && matches!(m[0], b'A' | b'F' | b'E' | b'C' | b'X' | b'D' | b'U' | b'P') {
            self.mtf_touch(loc as u16);
        }
        match (m[0], m.len()) {
            (b'R', 39) => {
                self.stock[loc].copy_from_slice(&m[11..19]);
                self.has_stock[loc] = true;
            }
            (b'A', 36) | (b'F', 40) => {
                let r = be64(&m[11..19]);
                let price = be32(&m[32..36]);
                if self.book.contains_key(&r) {
                    self.remove(r);
                }
                let seq = self.next_seq;
                let shares = be32(&m[20..24]);
                self.insert(
                    r,
                    Order {
                        loc: loc as u16,
                        side: m[19],
                        shares,
                        price,
                        seq,
                    },
                );
                self.set_px(loc, m[19], price);
                self.stock[loc].copy_from_slice(&m[24..32]);
                self.has_stock[loc] = true;
                self.max_ref = self.max_ref.max(r);
            }
            (b'E', 31) | (b'C', 36) => {
                self.reduce(be64(&m[11..19]), be32(&m[19..23]));
                self.last_match = be64(&m[23..31]);
            }
            (b'X', 23) => self.reduce(be64(&m[11..19]), be32(&m[19..23])),
            (b'D', 19) => {
                self.remove(be64(&m[11..19]));
            }
            (b'U', 35) => {
                let orig = be64(&m[11..19]);
                let new = be64(&m[19..27]);
                let price = be32(&m[31..35]);
                if let Some(o) = self.remove(orig) {
                    if self.book.contains_key(&new) {
                        self.remove(new);
                    }
                    let (shares, seq) = (be32(&m[27..31]), self.next_seq);
                    self.insert(
                        new,
                        Order {
                            loc: o.loc,
                            side: o.side,
                            shares,
                            price,
                            seq,
                        },
                    );
                    self.set_px(o.loc as usize, o.side, price);
                } else {
                    self.last_px[loc] = price;
                }
                self.max_ref = self.max_ref.max(new);
            }
            (b'P', 44) => self.last_match = be64(&m[36..44]),
            (b'Q', 40) => self.last_match = be64(&m[31..39]),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn per_stock_ranks() {
        let mut m = Model::new();
        let add = |m: &mut Model, r: u64, loc: u16| {
            let mut a = vec![b'A'];
            a.extend_from_slice(&loc.to_be_bytes());
            a.extend_from_slice(&[0; 8]);
            a.extend_from_slice(&r.to_be_bytes());
            a.push(b'S');
            a.extend_from_slice(&100u32.to_be_bytes());
            a.extend_from_slice(b"X       ");
            a.extend_from_slice(&5u32.to_be_bytes());
            m.apply(&a);
        };
        for (r, loc) in [(10, 1), (11, 2), (12, 1), (13, 1), (14, 2)] {
            add(&mut m, r, loc);
        }
        assert_eq!(m.rank_in_stock(&m.book[&13]), 0);
        assert_eq!(m.rank_in_stock(&m.book[&10]), 2);
        assert_eq!(m.ref_at(1, 1), Some(12));
        assert_eq!(m.ref_at(2, 0), Some(14));
        assert_eq!(m.ref_at(2, 2), None);
        let mut d = vec![b'D', 0, 1];
        d.extend_from_slice(&[0; 8]);
        d.extend_from_slice(&12u64.to_be_bytes());
        m.apply(&d);
        assert_eq!(m.ref_at(1, 1), Some(10));
        assert_eq!(m.mtf_rank(1), 0); // the delete touched stock 1
        assert_eq!(m.mtf_rank(2), 1);
    }

    #[test]
    fn model_tracks_order_lifecycle() {
        let mut m = Model::new();
        let mut add = vec![b'A', 0, 7, 0, 0, 0, 0, 0, 0, 0, 1];
        add.extend_from_slice(&42u64.to_be_bytes());
        add.push(b'B');
        add.extend_from_slice(&300u32.to_be_bytes());
        add.extend_from_slice(b"TEST    ");
        add.extend_from_slice(&1_000_000u32.to_be_bytes());
        m.apply(&add);
        assert_eq!(m.book[&42].shares, 300);
        assert_eq!(m.ref_at(7, 0), Some(42));
        assert_eq!(m.mtf_rank(7), 0);

        let mut exec = vec![b'E', 0, 7, 0, 0, 0, 0, 0, 0, 0, 2];
        exec.extend_from_slice(&42u64.to_be_bytes());
        exec.extend_from_slice(&100u32.to_be_bytes());
        exec.extend_from_slice(&9u64.to_be_bytes());
        m.apply(&exec);
        assert_eq!(m.book[&42].shares, 200);
        assert_eq!(m.last_match, 9);

        let mut del = vec![b'D', 0, 7, 0, 0, 0, 0, 0, 0, 0, 3];
        del.extend_from_slice(&42u64.to_be_bytes());
        m.apply(&del);
        assert!(m.book.is_empty());
        assert_eq!(m.ref_at(7, 0), None);
        assert_eq!(m.prev_ts, 3);
    }
}
