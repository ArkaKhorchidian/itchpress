//! Stream identifiers. Every field family is written to its own byte stream so each
//! stream is homogeneous and compresses well on its own.

pub const S_TYPE: usize = 0;
pub const S_TRK: usize = 1;
pub const S_TS: usize = 2;
pub const S_LOC: usize = 3;
pub const S_REFNEW: usize = 4;
pub const S_REFOLD: usize = 5;
pub const S_SIDE: usize = 6;
pub const S_SH_ADD: usize = 7;
pub const S_PX_ADD: usize = 8;
pub const S_MPID: usize = 9;
pub const S_SH_EXEC: usize = 10;
pub const S_MATCH: usize = 11;
pub const S_PRINTABLE: usize = 12;
pub const S_PX_C: usize = 13;
pub const S_SH_CXL: usize = 14;
pub const S_PX_U: usize = 15;
pub const S_PREF: usize = 16;
pub const S_PX_P: usize = 17;
pub const S_RAWLEN: usize = 18;
pub const S_RAW: usize = 19;
pub const S_TAIL: usize = 20;
pub const S_SH_U: usize = 21;
pub const S_SH_P: usize = 22;
pub const S_LOC_P: usize = 23;
/// Sub-cent / odd-lot remainders for the scaled streams.
pub const S_PX_REM: usize = 24;
pub const S_SH_REM: usize = 25;
pub const S_LOC_REF: usize = 26;
/// `S_BODY + type byte`: bodies of the less common message types, stored column-major.
pub const S_BODY: usize = 32;
pub const N_STREAMS: usize = S_BODY + 256;

/// Type-stream tag for a message stored verbatim (ASCII type bytes never equal it).
pub const RAW_TAG: u8 = 0x01;

pub fn stream_name(id: usize) -> String {
    match id {
        S_TYPE => "msg type".into(),
        S_TRK => "tracking #".into(),
        S_TS => "timestamp delta".into(),
        S_LOC => "stock locate MTF rank (adds)".into(),
        S_REFNEW => "new order ref delta".into(),
        S_REFOLD => "order rank within stock".into(),
        S_LOC_REF => "stock MTF rank (order refs)".into(),
        S_SIDE => "side".into(),
        S_SH_ADD => "add shares".into(),
        S_PX_ADD => "add price delta".into(),
        S_MPID => "MPID".into(),
        S_SH_EXEC => "exec shares (vs. resting)".into(),
        S_MATCH => "match # delta".into(),
        S_PRINTABLE => "printable flag".into(),
        S_PX_C => "exec-with-price delta".into(),
        S_SH_CXL => "cancel shares (vs. resting)".into(),
        S_PX_U => "replace price delta".into(),
        S_PREF => "trade order ref".into(),
        S_PX_P => "trade price delta".into(),
        S_RAWLEN => "raw fallback len".into(),
        S_RAW => "raw fallback bytes".into(),
        S_TAIL => "tail bytes".into(),
        S_SH_U => "replace shares".into(),
        S_SH_P => "trade shares".into(),
        S_LOC_P => "stock locate (other)".into(),
        S_PX_REM => "sub-cent price remainders".into(),
        S_SH_REM => "odd-lot share remainders".into(),
        x if x >= S_BODY => format!("'{}' bodies", (x - S_BODY) as u8 as char),
        x => format!("stream {x}"),
    }
}

/// Streams that hold LEB128 varints (eligible for the integer range coder).
pub fn is_varint_stream(id: usize) -> bool {
    matches!(
        id,
        S_TRK
            | S_TS
            | S_LOC
            | S_REFNEW
            | S_REFOLD
            | S_SH_ADD
            | S_PX_ADD
            | S_SH_EXEC
            | S_MATCH
            | S_PX_C
            | S_SH_CXL
            | S_PX_U
            | S_PREF
            | S_PX_P
            | S_RAWLEN
            | S_SH_U
            | S_SH_P
            | S_LOC_P
            | S_PX_REM
            | S_SH_REM
    )
}
