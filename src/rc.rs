//! Adaptive binary range coder (the LZMA design: 11-bit probabilities, carry propagation
//! through a cached byte) plus a coder for integer streams built on top of it.
//!
//! Integers are binarized as `k = bit length` followed by the bits below the leading 1:
//! - `k` is coded with a binary tree whose probabilities are conditioned on the previous
//!   value's `k` in the same stream, which captures bursts (e.g. runs of tiny timestamp
//!   deltas while a sweep executes);
//! - the top mantissa bits are modeled per `k`; in `Full` mode every mantissa bit is
//!   modeled per (`k`, position), in `Fast` mode the low bits are sent as raw bits.
//!
//! Contexts never look outside their own stream, so streams decode independently and in
//! parallel.

const PROB_BITS: u32 = 11;
const PROB_INIT: u16 = 1 << (PROB_BITS - 1);
const MOVE: u32 = 5;
const TOP: u32 = 1 << 24;

pub struct RcEncoder {
    low: u64,
    range: u32,
    cache: u8,
    cache_size: u64,
    pub out: Vec<u8>,
}

impl Default for RcEncoder {
    fn default() -> Self {
        Self::new()
    }
}

impl RcEncoder {
    pub fn new() -> Self {
        RcEncoder {
            low: 0,
            range: u32::MAX,
            cache: 0,
            cache_size: 1,
            out: Vec::new(),
        }
    }

    fn shift_low(&mut self) {
        if self.low < 0xFF00_0000 || self.low > 0xFFFF_FFFF {
            let carry = (self.low >> 32) as u8;
            let mut temp = self.cache;
            loop {
                self.out.push(temp.wrapping_add(carry));
                temp = 0xFF;
                self.cache_size -= 1;
                if self.cache_size == 0 {
                    break;
                }
            }
            self.cache = (self.low >> 24) as u8;
        }
        self.cache_size += 1;
        self.low = (self.low & 0x00FF_FFFF) << 8;
    }

    #[inline]
    pub fn bit(&mut self, p: &mut u16, bit: u32) {
        let bound = (self.range >> PROB_BITS) * *p as u32;
        if bit == 0 {
            self.range = bound;
            *p += ((1 << PROB_BITS) - *p) >> MOVE;
        } else {
            self.low += bound as u64;
            self.range -= bound;
            *p -= *p >> MOVE;
        }
        while self.range < TOP {
            self.range <<= 8;
            self.shift_low();
        }
    }

    /// Equiprobable bits, most significant first.
    #[inline]
    pub fn direct(&mut self, v: u64, n: u32) {
        for i in (0..n).rev() {
            self.range >>= 1;
            if (v >> i) & 1 == 1 {
                self.low += self.range as u64;
            }
            while self.range < TOP {
                self.range <<= 8;
                self.shift_low();
            }
        }
    }

    pub fn finish(mut self) -> Vec<u8> {
        for _ in 0..5 {
            self.shift_low();
        }
        self.out
    }
}

pub struct RcDecoder<'a> {
    code: u32,
    range: u32,
    buf: &'a [u8],
    pos: usize,
}

impl<'a> RcDecoder<'a> {
    pub fn new(buf: &'a [u8]) -> Self {
        let mut d = RcDecoder {
            code: 0,
            range: u32::MAX,
            buf,
            pos: 1,
        };
        for _ in 0..4 {
            d.code = (d.code << 8) | d.next_byte() as u32;
        }
        d
    }

    #[inline]
    fn next_byte(&mut self) -> u8 {
        let b = self.buf.get(self.pos).copied().unwrap_or(0);
        self.pos += 1;
        b
    }

    #[inline]
    pub fn bit(&mut self, p: &mut u16) -> u32 {
        let bound = (self.range >> PROB_BITS) * *p as u32;
        let bit = if self.code < bound {
            self.range = bound;
            *p += ((1 << PROB_BITS) - *p) >> MOVE;
            0
        } else {
            self.code -= bound;
            self.range -= bound;
            *p -= *p >> MOVE;
            1
        };
        while self.range < TOP {
            self.range <<= 8;
            self.code = (self.code << 8) | self.next_byte() as u32;
        }
        bit
    }

    #[inline]
    pub fn direct(&mut self, n: u32) -> u64 {
        let mut v = 0u64;
        for _ in 0..n {
            self.range >>= 1;
            let bit = (self.code >= self.range) as u32;
            if bit == 1 {
                self.code -= self.range;
            }
            v = (v << 1) | bit as u64;
            while self.range < TOP {
                self.range <<= 8;
                self.code = (self.code << 8) | self.next_byte() as u32;
            }
        }
        v
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// Model the top 3 mantissa bits, send the rest raw (faster).
    Fast,
    /// Model every mantissa bit per (bit length, position).
    Full,
}

const MODELED_TOP: u32 = 3;

/// Probability tables for one integer stream.
struct IntModel {
    /// [previous k][tree node] for the 7-bit tree over k in 0..=64
    k_tree: Vec<[u16; 128]>,
    /// [k][tree node] for the top mantissa bits
    top: Vec<[u16; 1 << MODELED_TOP]>,
    /// [k][bit position] for the remaining mantissa bits (Full mode)
    rest: Vec<[u16; 64]>,
    prev_k: usize,
}

impl IntModel {
    fn new() -> Self {
        IntModel {
            k_tree: vec![[PROB_INIT; 128]; 65],
            top: vec![[PROB_INIT; 1 << MODELED_TOP]; 65],
            rest: vec![[PROB_INIT; 64]; 65],
            prev_k: 0,
        }
    }
}

/// Entropy-code a sequence of integers.
pub fn encode_ints(vals: &[u64], mode: Mode) -> Vec<u8> {
    let mut rc = RcEncoder::new();
    let mut m = IntModel::new();
    for &v in vals {
        let k = (64 - v.leading_zeros()) as usize;
        let tree = &mut m.k_tree[m.prev_k];
        let mut node = 1usize;
        for i in (0..7).rev() {
            let b = ((k >> i) & 1) as u32;
            rc.bit(&mut tree[node], b);
            node = (node << 1) | b as usize;
        }
        if k >= 2 {
            let nbits = k as u32 - 1; // bits below the leading one
            let ntop = nbits.min(MODELED_TOP);
            let top = &mut m.top[k];
            let mut node = 1usize;
            for i in 0..ntop {
                let b = ((v >> (nbits - 1 - i)) & 1) as u32;
                rc.bit(&mut top[node], b);
                node = (node << 1) | b as usize;
            }
            let nrest = nbits - ntop;
            match mode {
                Mode::Fast => rc.direct(v, nrest),
                Mode::Full => {
                    let rest = &mut m.rest[k];
                    for i in (0..nrest).rev() {
                        rc.bit(&mut rest[i as usize], ((v >> i) & 1) as u32);
                    }
                }
            }
        }
        m.prev_k = k;
    }
    rc.finish()
}

/// Decode `n` integers produced by [`encode_ints`].
pub fn decode_ints(buf: &[u8], n: usize, mode: Mode) -> Vec<u64> {
    let mut rc = RcDecoder::new(buf);
    let mut m = IntModel::new();
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        let tree = &mut m.k_tree[m.prev_k];
        let mut node = 1usize;
        for _ in 0..7 {
            node = (node << 1) | rc.bit(&mut tree[node]) as usize;
        }
        let k = (node - 128).min(64);
        let v = if k == 0 {
            0
        } else if k == 1 {
            1
        } else {
            let nbits = k as u32 - 1;
            let ntop = nbits.min(MODELED_TOP);
            let top = &mut m.top[k];
            let mut node = 1usize;
            for _ in 0..ntop {
                node = (node << 1) | rc.bit(&mut top[node]) as usize;
            }
            let hi = (node as u64) - (1 << ntop); // modeled bits
            let nrest = nbits - ntop;
            let lo = match mode {
                Mode::Fast => rc.direct(nrest),
                Mode::Full => {
                    let rest = &mut m.rest[k];
                    let mut lo = 0u64;
                    for i in (0..nrest).rev() {
                        lo = (lo << 1) | rc.bit(&mut rest[i as usize]) as u64;
                    }
                    lo
                }
            };
            (1u64 << nbits) | (hi << nrest) | lo
        };
        out.push(v);
        m.prev_k = k;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<u64> {
        let mut x = 0x2545_F491_4F6C_DD1Du64;
        let mut v = vec![0, 1, 2, 3, u64::MAX, 1 << 63, 255, 256];
        for i in 0..50_000u64 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            v.push(match i % 4 {
                0 => x % 16,
                1 => x % 100_000,
                2 => x >> (x % 64),
                _ => 0,
            });
        }
        v
    }

    #[test]
    fn roundtrip_both_modes() {
        let v = sample();
        for mode in [Mode::Fast, Mode::Full] {
            let enc = encode_ints(&v, mode);
            assert_eq!(decode_ints(&enc, v.len(), mode), v, "{mode:?}");
        }
    }

    #[test]
    fn skewed_input_compresses() {
        let v: Vec<u64> = (0..100_000)
            .map(|i| if i % 50 == 0 { 7 } else { 0 })
            .collect();
        let enc = encode_ints(&v, Mode::Full);
        assert!(enc.len() < 5_000, "{} bytes", enc.len()); // ~0.14 bits/value at entropy
        assert_eq!(decode_ints(&enc, v.len(), Mode::Full), v);
    }

    #[test]
    fn empty() {
        let enc = encode_ints(&[], Mode::Fast);
        assert!(decode_ints(&enc, 0, Mode::Fast).is_empty());
    }
}
