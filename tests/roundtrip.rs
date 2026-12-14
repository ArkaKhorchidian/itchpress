//! Round-trip tests on synthetic ITCH 5.0 data. No real market data is used or stored.

use itchpress::container::Stats;
use itchpress::file::{compress, decompress, Options};

/// Tiny deterministic PRNG so tests need no extra dependencies.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

fn hdr(t: u8, loc: u16, ts: u64) -> Vec<u8> {
    let mut m = vec![t];
    m.extend_from_slice(&loc.to_be_bytes());
    m.extend_from_slice(&0u16.to_be_bytes());
    m.extend_from_slice(&ts.to_be_bytes()[2..]);
    m
}

fn ticker(loc: u16) -> [u8; 8] {
    let mut t = *b"        ";
    let s = format!("T{loc}");
    t[..s.len()].copy_from_slice(s.as_bytes());
    t
}

/// Generate a plausible synthetic session: directory, adds, executions, cancels,
/// replaces, deletes, trades, plus a sprinkling of odd and malformed messages.
fn synthetic(seed: u64, n: usize) -> Vec<u8> {
    let mut rng = Rng(seed | 1);
    let mut out = Vec::new();
    let mut emit = |m: Vec<u8>| {
        out.extend_from_slice(&(m.len() as u16).to_be_bytes());
        out.extend_from_slice(&m);
    };
    let mut ts = 4 * 3600 * 1_000_000_000u64;
    let mut next_ref = 1000u64;
    let mut matchno = 1u64;
    let mut live: Vec<(u64, u16, u32, u32)> = Vec::new(); // ref, loc, shares, price
    let nstocks = 50u16;

    emit({
        let mut m = hdr(b'S', 0, ts);
        m.push(b'O');
        m
    });
    for loc in 1..=nstocks {
        let mut m = hdr(b'R', loc, ts);
        m.extend_from_slice(&ticker(loc));
        m.extend(std::iter::repeat_n(b'N', 39 - m.len()));
        emit(m);
    }
    for _ in 0..n {
        ts += rng.below(50_000);
        let roll = rng.below(100);
        if live.is_empty() || roll < 40 {
            let loc = 1 + rng.below(nstocks as u64) as u16;
            let attributed = rng.below(10) == 0;
            let mut m = hdr(if attributed { b'F' } else { b'A' }, loc, ts);
            next_ref += 1 + rng.below(3);
            m.extend_from_slice(&next_ref.to_be_bytes());
            m.push(if rng.below(2) == 0 { b'B' } else { b'S' });
            let shares = 100 * (1 + rng.below(5) as u32);
            let price = 100_000 + rng.below(5_000) as u32;
            m.extend_from_slice(&shares.to_be_bytes());
            m.extend_from_slice(&ticker(loc));
            m.extend_from_slice(&price.to_be_bytes());
            if attributed {
                m.extend_from_slice(b"ABCD");
            }
            emit(m);
            live.push((next_ref, loc, shares, price));
            continue;
        }
        let i = rng.below(live.len() as u64) as usize;
        let (r, loc, shares, price) = live[i];
        match roll {
            40..=59 => {
                let mut m = hdr(b'D', loc, ts);
                m.extend_from_slice(&r.to_be_bytes());
                emit(m);
                live.swap_remove(i);
            }
            60..=74 => {
                let ex = 1 + rng.below(shares as u64) as u32;
                let with_price = rng.below(5) == 0;
                let mut m = hdr(if with_price { b'C' } else { b'E' }, loc, ts);
                m.extend_from_slice(&r.to_be_bytes());
                m.extend_from_slice(&ex.to_be_bytes());
                matchno += 1;
                m.extend_from_slice(&matchno.to_be_bytes());
                if with_price {
                    m.push(b'Y');
                    m.extend_from_slice(&(price + 1).to_be_bytes());
                }
                emit(m);
                if ex == shares {
                    live.swap_remove(i);
                } else {
                    live[i].2 -= ex;
                }
            }
            75..=84 => {
                let cx = 1 + rng.below(shares as u64) as u32;
                let mut m = hdr(b'X', loc, ts);
                m.extend_from_slice(&r.to_be_bytes());
                m.extend_from_slice(&cx.to_be_bytes());
                emit(m);
                if cx == shares {
                    live.swap_remove(i);
                } else {
                    live[i].2 -= cx;
                }
            }
            85..=92 => {
                next_ref += 1;
                let mut m = hdr(b'U', loc, ts);
                m.extend_from_slice(&r.to_be_bytes());
                m.extend_from_slice(&next_ref.to_be_bytes());
                m.extend_from_slice(&300u32.to_be_bytes());
                m.extend_from_slice(&(price - 2).to_be_bytes());
                emit(m);
                live[i] = (next_ref, loc, 300, price - 2);
            }
            93..=96 => {
                let mut m = hdr(b'P', loc, ts);
                m.extend_from_slice(&0u64.to_be_bytes());
                m.push(b'B');
                m.extend_from_slice(&100u32.to_be_bytes());
                m.extend_from_slice(&ticker(loc));
                m.extend_from_slice(&price.to_be_bytes());
                matchno += 1;
                m.extend_from_slice(&matchno.to_be_bytes());
                emit(m);
            }
            97 => {
                // reference to an order that never existed -> raw fallback
                let mut m = hdr(b'D', loc, ts);
                m.extend_from_slice(&(r + 1_000_000).to_be_bytes());
                emit(m);
            }
            98 => {
                // unknown message type and odd length -> raw fallback
                let mut m = hdr(b'Z', loc, ts);
                m.extend_from_slice(&[1, 2, 3]);
                emit(m);
            }
            _ => {
                // known type with the wrong length -> raw fallback
                let mut m = hdr(b'A', loc, ts);
                m.extend_from_slice(&[9; 5]);
                emit(m);
            }
        }
    }
    out
}

fn roundtrip(input: &[u8]) -> usize {
    let mut packed = Vec::new();
    let opts = Options {
        level: 3,
        threads: 2,
    };
    compress(input, &mut packed, opts, &mut Stats::default()).unwrap();
    let mut out = Vec::new();
    decompress(&packed[..], &mut out, 2).unwrap();
    assert_eq!(out.len(), input.len(), "length mismatch");
    assert!(out == input, "byte mismatch");
    packed.len()
}

#[test]
fn empty_input() {
    roundtrip(&[]);
}

#[test]
fn single_byte_tail() {
    roundtrip(&[0x00]);
}

#[test]
fn truncated_final_message() {
    let mut data = synthetic(7, 1_000);
    data.truncate(data.len() - 5);
    roundtrip(&data);
}

#[test]
fn zero_length_messages() {
    roundtrip(&[0, 0, 0, 0, 0, 1, b'S']);
}

/// Match numbers and order references at the edges of their ranges. These are valid
/// field values; in a build with overflow checks (any debug build) the residual arithmetic
/// used to panic with "attempt to add with overflow" instead of wrapping.
#[test]
fn extreme_match_numbers_and_refs() {
    let mut data = Vec::new();
    let mut emit = |m: Vec<u8>| {
        data.extend_from_slice(&(m.len() as u16).to_be_bytes());
        data.extend_from_slice(&m);
    };
    let add = |r: u64, ts: u64| {
        let mut m = hdr(b'A', 1, ts);
        m.extend_from_slice(&r.to_be_bytes());
        m.push(b'B');
        m.extend_from_slice(&100u32.to_be_bytes());
        m.extend_from_slice(&ticker(1));
        m.extend_from_slice(&1_000_000u32.to_be_bytes());
        m
    };
    let mut dir = hdr(b'R', 1, 1);
    dir.extend_from_slice(&ticker(1));
    dir.resize(39, b'N');
    emit(dir);
    emit(add(5, 2));
    let mut trade = hdr(b'P', 1, 3);
    trade.extend_from_slice(&0u64.to_be_bytes());
    trade.push(b'B');
    trade.extend_from_slice(&100u32.to_be_bytes());
    trade.extend_from_slice(&ticker(1));
    trade.extend_from_slice(&1_000_000u32.to_be_bytes());
    trade.extend_from_slice(&u64::MAX.to_be_bytes()); // match number
    emit(trade);
    let mut exec = hdr(b'E', 1, 4);
    exec.extend_from_slice(&5u64.to_be_bytes());
    exec.extend_from_slice(&50u32.to_be_bytes());
    exec.extend_from_slice(&0u64.to_be_bytes());
    emit(exec);
    emit(add((1 << 63) | 7, 5)); // reference delta beyond i64 range
    roundtrip(&data);
}

#[test]
fn synthetic_sessions_roundtrip_and_compress() {
    for seed in [1, 2, 3, 42, 1337] {
        let data = synthetic(seed, 50_000);
        let packed = roundtrip(&data);
        assert!(
            packed * 3 < data.len(),
            "seed {seed}: expected at least 3x, got {} -> {packed}",
            data.len()
        );
    }
}

#[test]
fn random_garbage_roundtrips() {
    let mut rng = Rng(99);
    for len in [1usize, 2, 3, 100, 4096, 100_000] {
        let data: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
        roundtrip(&data);
    }
}
