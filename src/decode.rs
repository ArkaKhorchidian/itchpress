//! Message decoder: replays the model and the residual streams to rebuild each message.

use std::io;

use crate::bytes::{put48, unzz, Cursor};
use crate::itch::{fixed_len, HEADER_LEN};
use crate::model::{Model, Order};
use crate::streams::*;

fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_string())
}

pub struct Decoder {
    pub model: Model,
    s: Vec<Cursor>,
}

impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Decoder {
    pub fn new() -> Self {
        Decoder {
            model: Model::new(),
            s: (0..N_STREAMS).map(|_| Cursor::default()).collect(),
        }
    }

    /// Load the decoded streams of the next block.
    pub fn load(&mut self, streams: Vec<Vec<u8>>) {
        for (c, buf) in self.s.iter_mut().zip(streams) {
            *c = Cursor::new(buf);
        }
    }

    /// Bytes stored after the last complete message (only in the final block).
    pub fn tail(&self) -> &[u8] {
        &self.s[S_TAIL].buf
    }

    fn price(&mut self, stream: usize) -> i64 {
        unzz(self.s[stream].var()) * 100 + self.s[S_PX_REM].var() as i64
    }

    fn shares(&mut self, stream: usize) -> u32 {
        (self.s[stream].var() * 100 + self.s[S_SH_REM].var()) as u32
    }

    fn new_ref(&mut self) -> u64 {
        let q = unzz(self.s[S_REFNEW].var()).wrapping_add(4);
        self.model.max_ref.wrapping_add(q as u64)
    }

    fn order_ref(&mut self) -> io::Result<(u64, Order)> {
        let loc_rank = self.s[S_LOC_REF].var() as usize;
        let loc = self
            .model
            .mtf
            .select(loc_rank)
            .ok_or_else(|| bad("bad locate rank"))?;
        let rank = self.s[S_REFOLD].var();
        let r = self
            .model
            .ref_at(loc, rank)
            .ok_or_else(|| bad("bad order rank"))?;
        Ok((r, self.model.book[&r]))
    }

    fn header(&mut self, m: &mut Vec<u8>, t: u8, loc: u16) {
        m.push(t);
        m.extend_from_slice(&loc.to_be_bytes());
        m.extend_from_slice(&(self.s[S_TRK].var() as u16).to_be_bytes());
        let ts = (self.model.prev_ts as i64 + unzz(self.s[S_TS].var())) as u64;
        put48(m, ts);
    }

    /// Rebuild the next message into `m` (without its length prefix) and advance the model.
    pub fn next(&mut self, m: &mut Vec<u8>) -> io::Result<()> {
        m.clear();
        let t = self.s[S_TYPE].byte();
        match t {
            RAW_TAG => {
                let n = self.s[S_RAWLEN].var() as usize;
                m.extend_from_slice(self.s[S_RAW].bytes(n));
            }
            b'A' | b'F' => {
                let rank = self.s[S_LOC].var() as usize;
                let loc = self
                    .model
                    .mtf
                    .select(rank)
                    .ok_or_else(|| bad("bad locate rank"))?;
                self.header(m, t, loc);
                let r = self.new_ref();
                m.extend_from_slice(&r.to_be_bytes());
                let side = self.s[S_SIDE].byte();
                m.push(side);
                let sh = self.shares(S_SH_ADD);
                m.extend_from_slice(&sh.to_be_bytes());
                m.extend_from_slice(&self.model.stock[loc as usize]);
                let pred = self.model.predict_px(loc as usize, side);
                let p = (pred as i64 + self.price(S_PX_ADD)) as u32;
                m.extend_from_slice(&p.to_be_bytes());
                if t == b'F' {
                    m.extend_from_slice(self.s[S_MPID].bytes(4));
                }
            }
            b'E' | b'C' | b'X' | b'D' => {
                let (r, o) = self.order_ref()?;
                self.header(m, t, o.loc);
                m.extend_from_slice(&r.to_be_bytes());
                let last_match = self.model.last_match;
                let s = &mut self.s;
                match t {
                    b'E' | b'C' => {
                        let sh = o.shares - s[S_SH_EXEC].var() as u32;
                        m.extend_from_slice(&sh.to_be_bytes());
                        let mt = last_match
                            .wrapping_add(1)
                            .wrapping_add(unzz(s[S_MATCH].var()) as u64);
                        m.extend_from_slice(&mt.to_be_bytes());
                        if t == b'C' {
                            m.push(s[S_PRINTABLE].byte());
                            let p = (o.price as i64 + self.price(S_PX_C)) as u32;
                            m.extend_from_slice(&p.to_be_bytes());
                        }
                    }
                    b'X' => {
                        let sh = o.shares - s[S_SH_CXL].var() as u32;
                        m.extend_from_slice(&sh.to_be_bytes());
                    }
                    _ => {}
                }
            }
            b'U' => {
                let (orig, o) = self.order_ref()?;
                self.header(m, t, o.loc);
                m.extend_from_slice(&orig.to_be_bytes());
                let new = self.new_ref();
                m.extend_from_slice(&new.to_be_bytes());
                m.extend_from_slice(&self.shares(S_SH_U).to_be_bytes());
                let p = (o.price as i64 + self.price(S_PX_U)) as u32;
                m.extend_from_slice(&p.to_be_bytes());
            }
            b'P' => {
                let loc = self.s[S_LOC_P].var() as u16;
                self.header(m, t, loc);
                m.extend_from_slice(&self.s[S_PREF].var().to_be_bytes());
                m.push(self.s[S_SIDE].byte());
                let mt = self
                    .model
                    .last_match
                    .wrapping_add(1)
                    .wrapping_add(unzz(self.s[S_MATCH].var()) as u64);
                m.extend_from_slice(&self.shares(S_SH_P).to_be_bytes());
                m.extend_from_slice(&self.model.stock[loc as usize]);
                let p = (self.model.last_px[loc as usize] as i64 + self.price(S_PX_P)) as u32;
                m.extend_from_slice(&p.to_be_bytes());
                m.extend_from_slice(&mt.to_be_bytes());
            }
            _ => {
                let len = fixed_len(t).ok_or_else(|| bad("unknown message type"))?;
                let loc = self.s[S_LOC_P].var() as u16;
                self.header(m, t, loc);
                m.extend_from_slice(self.s[S_BODY + t as usize].bytes(len - HEADER_LEN));
            }
        }
        self.model.apply(m);
        Ok(())
    }
}
