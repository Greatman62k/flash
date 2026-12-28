//! A faster `Path::cmp` for the paths a scan produces.

use std::cmp::Ordering;
use std::path::Path;

/// The order of `Path::cmp`, for relative paths joined from file names (no
/// `.`, no doubled or trailing `/`). That order is byte order with `/` below
/// every other byte, which avoids splitting both paths into components on each
/// of the millions of comparisons a large scan sorts with.
#[cfg(unix)]
pub(super) fn path_order(left: &Path, right: &Path) -> Ordering {
    use std::os::unix::ffi::OsStrExt;
    let (left, right) = (left.as_os_str().as_bytes(), right.as_os_str().as_bytes());
    // No name holds a NUL, so `/` can take its place.
    let rank = |byte: u8| if byte == b'/' { 0 } else { byte };
    match left.iter().zip(right).find(|(a, b)| a != b) {
        Some((&a, &b)) => rank(a).cmp(&rank(b)),
        None => left.len().cmp(&right.len()),
    }
}

#[cfg(not(unix))]
pub(super) fn path_order(left: &Path, right: &Path) -> Ordering {
    left.cmp(right)
}

#[cfg(all(test, unix))]
mod tests {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn matches_path_order_on_every_pair() {
        // Names around `/` in byte order, shared prefixes, and non-UTF-8.
        let names: [&[u8]; 9] = [
            b"a", b"a-", b"a.b", b"a b", b"ab", b"b", b"-", b"\x01", b"\xff",
        ];
        let mut paths = Vec::new();
        let mut level = vec![PathBuf::new()];
        for _ in 0..3 {
            level = level
                .iter()
                .flat_map(|parent| names.map(|name| parent.join(OsStr::from_bytes(name))))
                .collect();
            paths.extend_from_slice(&level);
        }
        for left in &paths {
            for right in &paths {
                assert_eq!(
                    path_order(left, right),
                    left.cmp(right),
                    "{left:?} {right:?}"
                );
            }
        }
    }
}
