//! The shared order-book model.
//!
//! The encoder and the decoder each run an identical copy of this model and advance it
//! with [`Model::apply`] after every message. Because both sides see the same history,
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

/// Map from add sequence number to order reference for live orders.
///
/// Sequence numbers are assigned consecutively, and most references point at recent
/// orders, so the newest `RING` entries live in a direct-mapped ring buffer; entries
/// pushed out of the ring while still live move to an overflow hash map.
pub struct SeqIndex {
    ring: Vec<u64>,
    overflow: RefMap<u64>,
    top: u64, // next sequence number to be inserted
}

const RING: u64 = 1 << 22;
const EMPTY: u64 = u64::MAX;

impl SeqIndex {
    fn new() -> Self {
        SeqIndex {
            ring: vec![EMPTY; RING as usize],
            overflow: RefMap::default(),
            top: 0,
        }
    }

    #[inline]
    fn in_ring(&self, seq: u64) -> bool {
        seq < self.top && self.top - seq <= RING
    }

    /// Insert the next sequence number (must equal the number of prior inserts).
    fn push(&mut self, seq: u64, r: u64) {
        debug_assert_eq!(seq, self.top);
        let slot = &mut self.ring[(seq & (RING - 1)) as usize];
        if *slot != EMPTY {
            self.overflow.insert(seq - RING, *slot);
        }
        *slot = r;
        self.top += 1;
    }

    fn remove(&mut self, seq: u64) {
        if self.in_ring(seq) {
            self.ring[(seq & (RING - 1)) as usize] = EMPTY;
        } else {
            self.overflow.remove(&seq);
        }
    }

    #[inline]
    pub fn get(&self, seq: u64) -> Option<u64> {
        if self.in_ring(seq) {
            let r = self.ring[(seq & (RING - 1)) as usize];
            (r != EMPTY).then_some(r)
        } else {
            self.overflow.get(&seq).copied()
        }
    }
}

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
    /// Live orders by add sequence, so references can be coded as "how many adds ago".
    pub seq_ref: SeqIndex,
    /// Last order price per stock locate.
    pub last_px: Vec<u32>,
    /// Last order price per stock locate and side (0 = buy, 1 = sell).
    pub last_px_side: Vec<[u32; 2]>,
    /// Stock locates in move-to-front order of add activity.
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
            seq_ref: SeqIndex::new(),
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
        self.seq_ref.push(o.seq, r);
        self.book.insert(r, o);
        self.next_seq += 1;
    }

    fn remove(&mut self, r: u64) -> Option<Order> {
        let o = self.book.remove(&r)?;
        self.seq_ref.remove(o.seq);
        Some(o)
    }

    /// Resolve an add-sequence age (0 = newest live add) to an order reference.
    #[inline]
    pub fn ref_at_age(&self, age: u64) -> Option<u64> {
        let seq = self.next_seq.checked_sub(age + 1)?;
        self.seq_ref.get(seq)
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
                self.mtf_touch(loc as u16);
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
    fn seq_index_spills_long_lived_orders() {
        let mut ix = SeqIndex::new();
        let n = RING + 100_000;
        for seq in 0..n {
            ix.push(seq, seq * 4 + 1);
            // keep every 1000th order alive "forever", delete the rest after a while
            if seq >= 10 && (seq - 10) % 1000 != 0 {
                ix.remove(seq - 10);
            }
        }
        assert_eq!(ix.get(0), Some(1)); // spilled into the overflow map
        assert_eq!(ix.get(1), None); // deleted while still in the ring
        assert_eq!(ix.get(RING + 5), None);
        assert_eq!(ix.get(n - 1), Some((n - 1) * 4 + 1)); // newest, in the ring
        let spilled = (0..n - RING).filter(|s| s % 1000 == 0).count();
        assert_eq!(ix.overflow.len(), spilled);
        ix.remove(0);
        assert_eq!(ix.get(0), None);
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
        assert_eq!(m.ref_at_age(0), Some(42));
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
        assert_eq!(m.ref_at_age(0), None);
        assert_eq!(m.prev_ts, 3);
    }
}
