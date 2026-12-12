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
    /// Live orders by add sequence, so references can be coded as "how many adds ago".
    pub seq_ref: RefMap<u64>,
    /// Last order price per stock locate.
    pub last_px: Vec<u32>,
    /// Last order price per stock locate and side (0 = buy, 1 = sell).
    pub last_px_side: Vec<[u32; 2]>,
    /// Stock locates in move-to-front order of add activity.
    pub mtf: Vec<u16>,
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
            seq_ref: RefMap::with_capacity_and_hasher(1 << 22, Default::default()),
            last_px: vec![0; 65536],
            last_px_side: vec![[0; 2]; 65536],
            mtf: (0..=u16::MAX).collect(),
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
        self.mtf.iter().position(|&l| l == loc).unwrap()
    }

    fn mtf_touch(&mut self, loc: u16) {
        let r = self.mtf_rank(loc);
        self.mtf.copy_within(0..r, 1);
        self.mtf[0] = loc;
    }

    fn insert(&mut self, r: u64, o: Order) {
        self.seq_ref.insert(o.seq, r);
        self.book.insert(r, o);
        self.next_seq += 1;
    }

    fn remove(&mut self, r: u64) -> Option<Order> {
        let o = self.book.remove(&r)?;
        self.seq_ref.remove(&o.seq);
        Some(o)
    }

    /// Resolve an add-sequence age (0 = newest live add) to an order reference.
    #[inline]
    pub fn ref_at_age(&self, age: u64) -> Option<u64> {
        let seq = self.next_seq.checked_sub(age + 1)?;
        self.seq_ref.get(&seq).copied()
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
        let loc = if m.len() >= 3 { be16(&m[1..3]) as usize } else { 0 };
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
                self.insert(r, Order { loc: loc as u16, side: m[19], shares, price, seq });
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
                    self.insert(new, Order { loc: o.loc, side: o.side, shares, price, seq });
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
