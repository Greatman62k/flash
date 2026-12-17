#![forbid(unsafe_code)]

use flash_engine::{EntryKind, Error, ObjectId, Tree, TreeEntry};

fn id(byte: u8) -> ObjectId {
    ObjectId::from_bytes([byte; 32])
}

#[test]
fn same_entries_in_different_order_have_same_id() {
    let a = TreeEntry::new(b"a.txt".to_vec(), EntryKind::File, id(1));
    let b = TreeEntry::new(b"b.txt".to_vec(), EntryKind::ExecutableFile, id(2));
    let first = Tree::new(vec![a.clone(), b.clone()]).expect("valid tree");
    let second = Tree::new(vec![b, a]).expect("valid tree");

    assert_eq!(first.encode(), second.encode());
    assert_eq!(first.id(), second.id());
    assert_eq!(first.entries()[0].name(), &b"a.txt"[..]);
}

#[test]
fn different_content_changes_the_id() {
    let base = Tree::new(vec![TreeEntry::new(
        b"a.txt".to_vec(),
        EntryKind::File,
        id(1),
    )])
    .expect("valid tree");
    let different_name = Tree::new(vec![TreeEntry::new(
        b"b.txt".to_vec(),
        EntryKind::File,
        id(1),
    )])
    .expect("valid tree");
    let different_kind = Tree::new(vec![TreeEntry::new(
        b"a.txt".to_vec(),
        EntryKind::ExecutableFile,
        id(1),
    )])
    .expect("valid tree");
    let different_id = Tree::new(vec![TreeEntry::new(
        b"a.txt".to_vec(),
        EntryKind::File,
        id(2),
    )])
    .expect("valid tree");

    assert_ne!(base.id(), different_name.id());
    assert_ne!(base.id(), different_kind.id());
    assert_ne!(base.id(), different_id.id());
}

#[test]
fn tree_encoding_round_trips_non_utf8_names_and_kinds() {
    let entries = vec![
        TreeEntry::new(vec![0xff, b'a'], EntryKind::File, id(1)),
        TreeEntry::new(b"bin".to_vec(), EntryKind::ExecutableFile, id(2)),
        TreeEntry::new(b"dir".to_vec(), EntryKind::Directory, id(3)),
        TreeEntry::new(b"link".to_vec(), EntryKind::Symlink, id(4)),
    ];
    let tree = Tree::new(entries).expect("valid tree");
    let encoded = tree.encode();
    let decoded = Tree::decode(&encoded).expect("decode tree");

    assert_eq!(decoded, tree);
    assert_eq!(decoded.id(), tree.id());
    assert!(
        decoded
            .entries()
            .iter()
            .any(|entry| entry.name() == &[0xff, b'a'][..])
    );
}

#[test]
fn encoding_has_a_stable_golden_shape() {
    let tree = Tree::new(vec![TreeEntry::new(
        b"a.txt".to_vec(),
        EntryKind::File,
        id(0),
    )])
    .expect("valid tree");
    let mut expected = b"FLASHTREE".to_vec();
    expected.push(2);
    expected.extend_from_slice(&1u32.to_be_bytes());
    expected.extend_from_slice(&5u32.to_be_bytes());
    expected.extend_from_slice(b"a.txt");
    expected.push(0);
    expected.extend_from_slice(&0o644u32.to_be_bytes());
    expected.extend_from_slice(&[0u8; 32]);

    assert_eq!(tree.encode(), expected);
}

#[test]
fn duplicate_names_are_rejected() {
    let entries = vec![
        TreeEntry::new(b"same".to_vec(), EntryKind::File, id(1)),
        TreeEntry::new(b"same".to_vec(), EntryKind::Directory, id(2)),
    ];

    assert!(matches!(
        Tree::new(entries),
        Err(Error::DuplicateTreeEntry { .. })
    ));
}

#[test]
fn invalid_names_are_rejected() {
    let invalid_names: [&[u8]; 5] = [b"", b".", b"..", b"a/b", b"a\0b"];

    for name in invalid_names {
        let entries = vec![TreeEntry::new(name.to_vec(), EntryKind::File, id(1))];
        assert!(
            matches!(Tree::new(entries), Err(Error::InvalidTreeName { .. })),
            "name {name:?} should be rejected"
        );
    }
}

#[test]
fn decode_rejects_damaged_encodings() {
    let tree = Tree::new(vec![TreeEntry::new(
        b"a.txt".to_vec(),
        EntryKind::File,
        id(1),
    )])
    .expect("valid tree");

    let mut bad_magic = tree.encode();
    bad_magic[0] = b'X';
    assert!(matches!(
        Tree::decode(&bad_magic),
        Err(Error::MalformedTree { .. })
    ));

    let mut truncated = tree.encode();
    truncated.pop();
    assert!(matches!(
        Tree::decode(&truncated),
        Err(Error::MalformedTree { .. })
    ));

    let mut trailing = tree.encode();
    trailing.push(0);
    assert!(matches!(
        Tree::decode(&trailing),
        Err(Error::MalformedTree { .. })
    ));

    let mut unsupported = tree.encode();
    unsupported[9] = 3;
    assert!(matches!(
        Tree::decode(&unsupported),
        Err(Error::UnsupportedTreeVersion { version: 3 })
    ));
}

#[test]
fn object_ids_round_trip_hex() {
    let id = ObjectId::from_content(b"same content");
    assert_eq!(id, ObjectId::from_content(b"same content"));
    assert_ne!(id, ObjectId::from_content(b"different content"));

    let hex = id.to_hex();
    assert_eq!(hex.len(), 64);
    assert_eq!(ObjectId::from_hex(&hex).expect("parse hex"), id);
    assert!(matches!(
        ObjectId::from_hex("not-hex"),
        Err(Error::InvalidObjectId { .. })
    ));
}

#[test]
fn version_one_trees_decode_with_default_modes() {
    let mut bytes = b"FLASHTREE".to_vec();
    bytes.push(1);
    bytes.extend_from_slice(&1u32.to_be_bytes());
    bytes.extend_from_slice(&5u32.to_be_bytes());
    bytes.extend_from_slice(b"a.txt");
    bytes.push(0);
    bytes.extend_from_slice(&[7u8; 32]);

    let tree = Tree::decode(&bytes).expect("decode v1 tree");
    assert_eq!(tree.entries()[0].kind(), EntryKind::File);
    assert_eq!(tree.entries()[0].mode(), 0o644);
    assert_eq!(tree.entries()[0].id(), id(7));
}
