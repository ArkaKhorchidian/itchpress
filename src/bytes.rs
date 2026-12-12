//! Byte-level primitives: big-endian field access, LEB128 varints and zigzag mapping.

#[inline]
pub fn be16(b: &[u8]) -> u16 {
    u16::from_be_bytes([b[0], b[1]])
}

#[inline]
pub fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

/// ITCH timestamps are 6-byte big-endian nanoseconds since midnight.
#[inline]
pub fn be48(b: &[u8]) -> u64 {
    ((be16(b) as u64) << 32) | be32(&b[2..]) as u64
}

#[inline]
pub fn be64(b: &[u8]) -> u64 {
    u64::from_be_bytes(b[..8].try_into().unwrap())
}

#[inline]
pub fn put48(out: &mut Vec<u8>, v: u64) {
    out.extend_from_slice(&v.to_be_bytes()[2..]);
}

/// Map signed to unsigned so small magnitudes of either sign become small numbers.
#[inline]
pub fn zz(v: i64) -> u64 {
    ((v << 1) ^ (v >> 63)) as u64
}

#[inline]
pub fn unzz(v: u64) -> i64 {
    ((v >> 1) as i64) ^ -((v & 1) as i64)
}

/// Append an unsigned LEB128 varint.
#[inline]
pub fn put_var(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

/// Sequential reader over one decoded stream.
#[derive(Default)]
pub struct Cursor {
    pub buf: Vec<u8>,
    pub pos: usize,
}

impl Cursor {
    pub fn new(buf: Vec<u8>) -> Self {
        Cursor { buf, pos: 0 }
    }

    #[inline]
    pub fn var(&mut self) -> u64 {
        let mut v = 0u64;
        let mut shift = 0;
        loop {
            let b = self.buf[self.pos];
            self.pos += 1;
            v |= ((b & 0x7f) as u64) << shift;
            if b < 0x80 {
                return v;
            }
            shift += 7;
        }
    }

    #[inline]
    pub fn byte(&mut self) -> u8 {
        let b = self.buf[self.pos];
        self.pos += 1;
        b
    }

    #[inline]
    pub fn bytes(&mut self, n: usize) -> &[u8] {
        let s = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn varint_roundtrip() {
        let vals = [0u64, 1, 127, 128, 300, 1 << 35, u64::MAX];
        let mut buf = Vec::new();
        for &v in &vals {
            put_var(&mut buf, v);
        }
        let mut c = Cursor::new(buf);
        for &v in &vals {
            assert_eq!(c.var(), v);
        }
    }

    #[test]
    fn zigzag_roundtrip() {
        for v in [0i64, 1, -1, 63, -64, i64::MAX, i64::MIN] {
            assert_eq!(unzz(zz(v)), v);
        }
        assert_eq!(zz(-1), 1);
        assert_eq!(zz(1), 2);
    }

    #[test]
    fn timestamp_48() {
        let mut b = Vec::new();
        put48(&mut b, 0x1234_5678_9abc);
        assert_eq!(b.len(), 6);
        assert_eq!(be48(&b), 0x1234_5678_9abc);
    }
}
