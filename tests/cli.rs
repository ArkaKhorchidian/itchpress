//! Command-line behaviour of the `itchpress` binary.

use std::process::Command;

#[test]
fn refuses_to_overwrite_its_input() {
    let dir = std::env::temp_dir().join(format!("itchpress-cli-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("day.itch");
    // one system event message: 2-byte length prefix + 12 bytes
    let data = [&[0u8, 12][..], b"S\0\0\0\0\0\0\0\0\0\x01O"].concat();
    std::fs::write(&path, &data).unwrap();
    let alias = dir.join(".").join("day.itch");
    for cmd in ["c", "d"] {
        let out = Command::new(env!("CARGO_BIN_EXE_itchpress"))
            .args([cmd, path.to_str().unwrap(), alias.to_str().unwrap()])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{cmd}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("same file"));
        assert_eq!(
            std::fs::read(&path).unwrap(),
            data,
            "{cmd} clobbered its input"
        );
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
