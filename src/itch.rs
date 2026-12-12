//! NASDAQ TotalView-ITCH 5.0 message layout.
//!
//! Every message starts with an 11-byte header:
//! `type(1) stock_locate(2) tracking_number(2) timestamp(6)`, all big-endian.
//! In the BinaryFILE format each message is preceded by a 2-byte big-endian length.

/// Size of the common header shared by every message.
pub const HEADER_LEN: usize = 11;

/// Full message length (type byte included) for every ITCH 5.0 message type.
pub fn fixed_len(t: u8) -> Option<usize> {
    Some(match t {
        b'S' => 12, // system event
        b'R' => 39, // stock directory
        b'H' => 25, // stock trading action
        b'Y' => 20, // Reg SHO restriction
        b'L' => 26, // market participant position
        b'V' => 35, // MWCB decline level
        b'W' => 12, // MWCB status
        b'K' => 28, // IPO quoting period update
        b'J' => 35, // LULD auction collar
        b'h' => 21, // operational halt
        b'A' => 36, // add order
        b'F' => 40, // add order with MPID attribution
        b'E' => 31, // order executed
        b'C' => 36, // order executed with price
        b'X' => 23, // order cancel
        b'D' => 19, // order delete
        b'U' => 35, // order replace
        b'P' => 44, // trade (non-cross)
        b'Q' => 40, // cross trade
        b'B' => 19, // broken trade
        b'I' => 50, // net order imbalance indicator
        b'N' => 20, // retail price improvement indicator
        b'O' => 48, // direct listing with capital raise
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_lengths() {
        assert_eq!(fixed_len(b'A'), Some(36));
        assert_eq!(fixed_len(b'U'), Some(35));
        assert_eq!(fixed_len(b'Z'), None);
        for t in b"SRHYLVWKJhAFECXDUPQBINO" {
            assert!(fixed_len(*t).unwrap() >= HEADER_LEN + 1);
        }
    }
}
