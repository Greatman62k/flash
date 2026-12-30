//! Background copies of project snapshots to a configured keeper.

mod metadata;
mod worker;

pub(crate) use metadata::{Health, configure, endpoint, health, note_success};
pub(crate) use worker::Pusher;

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::metadata::{CopyRecord, configure, endpoint, health};
    use flash_engine::ObjectId;

    #[test]
    fn keeper_endpoint_round_trips_non_utf8_socket_bytes() {
        use std::os::unix::ffi::OsStringExt;

        let temp = tempfile::tempdir().expect("temp dir");
        let root = temp.path().join("vault");
        let socket = std::path::PathBuf::from(std::ffi::OsString::from_vec(
            b"/tmp/keeper-\xff.sock".to_vec(),
        ));
        configure(&root, &socket, 1000).expect("configure");
        let found = endpoint(&root).expect("endpoint").expect("configured");
        assert_eq!(found.socket, socket);
        assert_eq!(found.keeper_uid, 1000);
    }

    #[test]
    fn keeper_health_says_when_local_history_is_ahead() {
        let temp = tempfile::tempdir().expect("temp dir");
        let root = temp.path();
        let first = ObjectId::from_content(b"copied");
        let newer = ObjectId::from_content(b"not copied yet");
        configure(root, Path::new("/run/keeper.sock"), 998).expect("configure");
        super::metadata::write_record(
            root,
            &CopyRecord {
                snapshot: Some(first),
                copied_at_ms: Some(10),
                endpoint: Some(super::metadata::hex_encode(b"/run/old.sock".to_vec())),
                keeper_uid: Some(998),
                error: None,
            },
        )
        .expect("write status");
        let health = health(root, Some(newer));
        assert!(health.configured);
        assert!(health.behind);
        assert_eq!(health.record.snapshot, Some(first));
    }

    #[test]
    fn keeper_health_flags_a_redirected_endpoint() {
        let temp = tempfile::tempdir().expect("temp dir");
        let root = temp.path();
        let id = ObjectId::from_content(b"copied");
        configure(root, Path::new("/run/new.sock"), 998).expect("configure");
        super::metadata::write_record(
            root,
            &CopyRecord {
                snapshot: Some(id),
                copied_at_ms: Some(10),
                endpoint: Some(super::metadata::hex_encode(b"/run/old.sock".to_vec())),
                keeper_uid: Some(998),
                error: None,
            },
        )
        .expect("write status");
        assert!(health(root, Some(id)).redirected);
    }

    #[test]
    fn keeper_health_flags_a_changed_keeper_uid() {
        let temp = tempfile::tempdir().expect("temp dir");
        let root = temp.path();
        let id = ObjectId::from_content(b"copied");
        let socket = Path::new("/run/keeper.sock");
        configure(root, socket, 998).expect("configure");
        super::metadata::write_record(
            root,
            &CopyRecord {
                snapshot: Some(id),
                copied_at_ms: Some(10),
                endpoint: Some(super::metadata::hex_encode(crate::project::path_bytes(
                    socket,
                ))),
                keeper_uid: Some(997),
                error: None,
            },
        )
        .expect("write status");
        assert!(health(root, Some(id)).redirected);
    }
}
