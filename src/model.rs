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

pub type RefMap<V> = HashMap<u64, V, BuildHasherDefault<RefHasher>>;

/// A resting order as far as the model needs to know it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Order {
    pub loc: u16,
    pub side: u8,
    pub shares: u32,
    pub price: u32,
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
    /// Last order price per stock locate, used to predict the next add's price.
    pub last_px: Vec<u32>,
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
            last_px: vec![0; 65536],
            stock: vec![[b' '; 8]; 65536],
            has_stock: vec![false; 65536],
        }
    }

    fn reduce(&mut self, r: u64, by: u32) {
        if let Some(o) = self.book.get_mut(&r) {
            o.shares = o.shares.saturating_sub(by);
            if o.shares == 0 {
                self.book.remove(&r);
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
                self.book.insert(
                    r,
                    Order { loc: loc as u16, side: m[19], shares: be32(&m[20..24]), price },
                );
                self.last_px[loc] = price;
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
                self.book.remove(&be64(&m[11..19]));
            }
            (b'U', 35) => {
                let orig = be64(&m[11..19]);
                let new = be64(&m[19..27]);
                let price = be32(&m[31..35]);
                if let Some(o) = self.book.remove(&orig) {
                    let shares = be32(&m[27..31]);
                    self.book.insert(new, Order { loc: o.loc, side: o.side, shares, price });
                }
                self.last_px[loc] = price;
                self.max_ref = self.max_ref.max(new);
            }
            (b'P', 44) => self.last_match = be64(&m[36..44]),
            (b'Q', 40) => self.last_match = be64(&m[31..39]),
            _ => {}
        }
    }
}
