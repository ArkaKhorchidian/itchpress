//! Message decoder: replays the model and the residual streams to rebuild each message.

use std::io;

use crate::bytes::{put48, unzz, Cursor};
use crate::itch::{fixed_len, HEADER_LEN};
use crate::model::Model;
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
        Decoder { model: Model::new(), s: (0..N_STREAMS).map(|_| Cursor::default()).collect() }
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
                let loc = self.s[S_LOC].var() as u16;
                self.header(m, t, loc);
                let st = &self.model;
                let s = &mut self.s;
                let r = (st.max_ref + 1).wrapping_add(unzz(s[S_REFNEW].var()) as u64);
                m.extend_from_slice(&r.to_be_bytes());
                m.push(s[S_SIDE].byte());
                m.extend_from_slice(&(s[S_SH_ADD].var() as u32).to_be_bytes());
                m.extend_from_slice(&st.stock[loc as usize]);
                let p = (st.last_px[loc as usize] as i64 + unzz(s[S_PX_ADD].var())) as u32;
                m.extend_from_slice(&p.to_be_bytes());
                if t == b'F' {
                    m.extend_from_slice(s[S_MPID].bytes(4));
                }
            }
            b'E' | b'C' | b'X' | b'D' => {
                let r = self.model.max_ref - self.s[S_REFOLD].var();
                let o = *self.model.book.get(&r).ok_or_else(|| bad("unknown order ref"))?;
                self.header(m, t, o.loc);
                m.extend_from_slice(&r.to_be_bytes());
                let last_match = self.model.last_match;
                let s = &mut self.s;
                match t {
                    b'E' | b'C' => {
                        let sh = o.shares - s[S_SH_EXEC].var() as u32;
                        m.extend_from_slice(&sh.to_be_bytes());
                        let mt = (last_match + 1).wrapping_add(unzz(s[S_MATCH].var()) as u64);
                        m.extend_from_slice(&mt.to_be_bytes());
                        if t == b'C' {
                            m.push(s[S_PRINTABLE].byte());
                            let p = (o.price as i64 + unzz(s[S_PX_C].var())) as u32;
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
                let orig = self.model.max_ref - self.s[S_REFOLD].var();
                let o = *self.model.book.get(&orig).ok_or_else(|| bad("unknown order ref"))?;
                self.header(m, t, o.loc);
                let max_ref = self.model.max_ref;
                let s = &mut self.s;
                m.extend_from_slice(&orig.to_be_bytes());
                let new = (max_ref + 1).wrapping_add(unzz(s[S_REFNEW].var()) as u64);
                m.extend_from_slice(&new.to_be_bytes());
                m.extend_from_slice(&(s[S_SH_U].var() as u32).to_be_bytes());
                let p = (o.price as i64 + unzz(s[S_PX_U].var())) as u32;
                m.extend_from_slice(&p.to_be_bytes());
            }
            b'P' => {
                let loc = self.s[S_LOC_P].var() as u16;
                self.header(m, t, loc);
                let st = &self.model;
                let s = &mut self.s;
                m.extend_from_slice(&s[S_PREF].var().to_be_bytes());
                m.push(s[S_SIDE].byte());
                m.extend_from_slice(&(s[S_SH_P].var() as u32).to_be_bytes());
                m.extend_from_slice(&st.stock[loc as usize]);
                let p = (st.last_px[loc as usize] as i64 + unzz(s[S_PX_P].var())) as u32;
                m.extend_from_slice(&p.to_be_bytes());
                let mt = (st.last_match + 1).wrapping_add(unzz(s[S_MATCH].var()) as u64);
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
