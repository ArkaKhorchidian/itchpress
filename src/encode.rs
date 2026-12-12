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
        Encoder { model: Model::new(), streams: vec![Vec::new(); N_STREAMS], pending: 0 }
    }

    fn header(&mut self, m: &[u8]) {
        put_var(&mut self.streams[S_TRK], be16(&m[3..5]) as u64);
        let ts = be48(&m[5..11]);
        put_var(&mut self.streams[S_TS], zz(ts as i64 - self.model.prev_ts as i64));
    }

    /// A referenced order must be live, not above `max_ref`, and on the header's stock.
    fn lookup(&self, m: &[u8], r: u64) -> Option<Order> {
        if r > self.model.max_ref {
            return None;
        }
        let o = *self.model.book.get(&r)?;
        (o.loc == be16(&m[1..3])).then_some(o)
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
                let new_ref = zz(be64(&m[11..19]).wrapping_sub(st.max_ref + 1) as i64);
                let px = zz(be32(&m[32..36]) as i64 - st.last_px[loc] as i64);
                let s = &mut self.streams;
                s[S_TYPE].push(t);
                put_var(&mut s[S_LOC], loc as u64);
                self.header(m);
                let s = &mut self.streams;
                put_var(&mut s[S_REFNEW], new_ref);
                s[S_SIDE].push(m[19]);
                put_var(&mut s[S_SH_ADD], be32(&m[20..24]) as u64);
                put_var(&mut s[S_PX_ADD], px);
                if t == b'F' {
                    s[S_MPID].extend_from_slice(&m[36..40]);
                }
                true
            }
            b'E' | b'C' | b'X' | b'D' => {
                let r = be64(&m[11..19]);
                let Some(o) = self.lookup(m, r) else { return false };
                let sh = if t == b'D' { 0 } else { be32(&m[19..23]) };
                if sh > o.shares {
                    return false;
                }
                let (max_ref, last_match) = (st.max_ref, st.last_match);
                self.streams[S_TYPE].push(t);
                self.header(m);
                let s = &mut self.streams;
                put_var(&mut s[S_REFOLD], max_ref - r);
                match t {
                    b'E' | b'C' => {
                        // 0 = the execution fills everything that was resting
                        put_var(&mut s[S_SH_EXEC], (o.shares - sh) as u64);
                        let mt = be64(&m[23..31]);
                        put_var(&mut s[S_MATCH], zz(mt.wrapping_sub(last_match + 1) as i64));
                        if t == b'C' {
                            s[S_PRINTABLE].push(m[31]);
                            put_var(&mut s[S_PX_C], zz(be32(&m[32..36]) as i64 - o.price as i64));
                        }
                    }
                    b'X' => put_var(&mut s[S_SH_CXL], (o.shares - sh) as u64),
                    _ => {}
                }
                true
            }
            b'U' => {
                let orig = be64(&m[11..19]);
                let Some(o) = self.lookup(m, orig) else { return false };
                let max_ref = st.max_ref;
                self.streams[S_TYPE].push(t);
                self.header(m);
                let s = &mut self.streams;
                put_var(&mut s[S_REFOLD], max_ref - orig);
                put_var(&mut s[S_REFNEW], zz(be64(&m[19..27]).wrapping_sub(max_ref + 1) as i64));
                put_var(&mut s[S_SH_U], be32(&m[27..31]) as u64);
                put_var(&mut s[S_PX_U], zz(be32(&m[31..35]) as i64 - o.price as i64));
                true
            }
            b'P' => {
                if !st.has_stock[loc] || st.stock[loc] != m[24..32] {
                    return false;
                }
                let px = zz(be32(&m[32..36]) as i64 - st.last_px[loc] as i64);
                let mt = zz(be64(&m[36..44]).wrapping_sub(st.last_match + 1) as i64);
                self.streams[S_TYPE].push(t);
                put_var(&mut self.streams[S_LOC_P], loc as u64);
                self.header(m);
                let s = &mut self.streams;
                put_var(&mut s[S_PREF], be64(&m[11..19]));
                s[S_SIDE].push(m[19]);
                put_var(&mut s[S_SH_P], be32(&m[20..24]) as u64);
                put_var(&mut s[S_PX_P], px);
                put_var(&mut s[S_MATCH], mt);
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
