//! Message encoder: turns ITCH messages into prediction residuals spread across streams.

use crate::bytes::{be16, be32, be48, be64, put_var, zz};
use crate::itch::fixed_len;
use crate::model::{Model, Order};
use crate::streams::*;

pub struct Encoder {
    pub model: Model,
    pub streams: Vec<Vec<u8>>,
    /// Messages encoded since the last block flush.
    pub pending: u32,
}

impl Default for Encoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Encoder {
    pub fn new() -> Self {
        Encoder {
            model: Model::new(),
            streams: vec![Vec::new(); N_STREAMS],
            pending: 0,
        }
    }

    fn header(&mut self, m: &[u8]) {
        put_var(&mut self.streams[S_TRK], be16(&m[3..5]) as u64);
        let ts = be48(&m[5..11]);
        put_var(
            &mut self.streams[S_TS],
            zz(ts as i64 - self.model.prev_ts as i64),
        );
    }

    /// Price delta in whole cents (ITCH prices have 4 implied decimals), remainder aside.
    fn price(&mut self, stream: usize, delta: i64) {
        put_var(&mut self.streams[stream], zz(delta.div_euclid(100)));
        put_var(&mut self.streams[S_PX_REM], delta.rem_euclid(100) as u64);
    }

    /// Share count in round lots of 100, odd-lot remainder aside.
    fn shares(&mut self, stream: usize, sh: u64) {
        put_var(&mut self.streams[stream], sh / 100);
        put_var(&mut self.streams[S_SH_REM], sh % 100);
    }

    /// A referenced order must be live and on the header's stock.
    fn lookup(&self, m: &[u8], r: u64) -> Option<Order> {
        let o = *self.model.book.get(&r)?;
        (o.loc == be16(&m[1..3])).then_some(o)
    }

    /// New order references land a little above the highest one seen (usually +4).
    fn new_ref(&mut self, r: u64) {
        let q = r.wrapping_sub(self.model.max_ref) as i64;
        put_var(&mut self.streams[S_REFNEW], zz(q.wrapping_sub(4)));
    }

    /// Reference to a live order: its stock's recency rank, then its rank among that
    /// stock's live orders (newest first).
    fn order_ref(&mut self, o: &Order) {
        let loc_rank = self.model.mtf_rank(o.loc) as u64;
        let rank = self.model.rank_in_stock(o) as u64;
        put_var(&mut self.streams[S_LOC_REF], loc_rank);
        put_var(&mut self.streams[S_REFOLD], rank);
    }

    /// Encode with the model, or return false (writing nothing) if the model can't.
    fn try_modeled(&mut self, m: &[u8]) -> bool {
        let t = m[0];
        if fixed_len(t) != Some(m.len()) {
            return false;
        }
        let loc = be16(&m[1..3]) as usize;
        let st = &self.model;
        match t {
            b'A' | b'F' => {
                if !st.has_stock[loc] || st.stock[loc] != m[24..32] {
                    return false;
                }
                let px = be32(&m[32..36]) as i64 - st.predict_px(loc, m[19]) as i64;
                let rank = st.mtf_rank(loc as u16) as u64;
                self.streams[S_TYPE].push(t);
                put_var(&mut self.streams[S_LOC], rank);
                self.header(m);
                self.new_ref(be64(&m[11..19]));
                let s = &mut self.streams;
                s[S_SIDE].push(m[19]);
                if t == b'F' {
                    s[S_MPID].extend_from_slice(&m[36..40]);
                }
                self.shares(S_SH_ADD, be32(&m[20..24]) as u64);
                self.price(S_PX_ADD, px);
                true
            }
            b'E' | b'C' | b'X' | b'D' => {
                let r = be64(&m[11..19]);
                let Some(o) = self.lookup(m, r) else {
                    return false;
                };
                let sh = if t == b'D' { 0 } else { be32(&m[19..23]) };
                if sh > o.shares {
                    return false;
                }
                let last_match = st.last_match;
                self.streams[S_TYPE].push(t);
                self.header(m);
                self.order_ref(&o);
                let s = &mut self.streams;
                match t {
                    b'E' | b'C' => {
                        // 0 = the execution fills everything that was resting
                        put_var(&mut s[S_SH_EXEC], (o.shares - sh) as u64);
                        let mt = be64(&m[23..31]);
                        put_var(
                            &mut s[S_MATCH],
                            zz(mt.wrapping_sub(last_match.wrapping_add(1)) as i64),
                        );
                        if t == b'C' {
                            s[S_PRINTABLE].push(m[31]);
                            self.price(S_PX_C, be32(&m[32..36]) as i64 - o.price as i64);
                        }
                    }
                    b'X' => put_var(&mut s[S_SH_CXL], (o.shares - sh) as u64),
                    _ => {}
                }
                true
            }
            b'U' => {
                let orig = be64(&m[11..19]);
                let Some(o) = self.lookup(m, orig) else {
                    return false;
                };
                self.streams[S_TYPE].push(t);
                self.header(m);
                self.order_ref(&o);
                self.new_ref(be64(&m[19..27]));
                self.shares(S_SH_U, be32(&m[27..31]) as u64);
                self.price(S_PX_U, be32(&m[31..35]) as i64 - o.price as i64);
                true
            }
            b'P' => {
                if !st.has_stock[loc] || st.stock[loc] != m[24..32] {
                    return false;
                }
                let px = be32(&m[32..36]) as i64 - st.last_px[loc] as i64;
                let mt = zz(be64(&m[36..44]).wrapping_sub(st.last_match.wrapping_add(1)) as i64);
                self.streams[S_TYPE].push(t);
                put_var(&mut self.streams[S_LOC_P], loc as u64);
                self.header(m);
                let s = &mut self.streams;
                put_var(&mut s[S_PREF], be64(&m[11..19]));
                s[S_SIDE].push(m[19]);
                put_var(&mut s[S_MATCH], mt);
                self.shares(S_SH_P, be32(&m[20..24]) as u64);
                self.price(S_PX_P, px);
                true
            }
            _ => {
                // Any other known type: structured header, body stored column-major.
                self.streams[S_TYPE].push(t);
                put_var(&mut self.streams[S_LOC_P], loc as u64);
                self.header(m);
                self.streams[S_BODY + t as usize].extend_from_slice(&m[11..]);
                true
            }
        }
    }

    /// Encode one message (the bytes after its 2-byte length prefix).
    pub fn push(&mut self, m: &[u8]) {
        if m.is_empty() || !self.try_modeled(m) {
            // Anything the model can't express is stored verbatim, so the round trip
            // stays byte-exact on malformed, unknown or out-of-context messages.
            self.streams[S_TYPE].push(RAW_TAG);
            put_var(&mut self.streams[S_RAWLEN], m.len() as u64);
            self.streams[S_RAW].extend_from_slice(m);
        }
        self.model.apply(m);
        self.pending += 1;
    }
}
