//! Exercise the real lock with private data and IPC directories.
#![cfg(all(unix, debug_assertions))]

use ternarycode::instance::{acquire, Instance};

#[test]
fn failed_forwarding_never_creates_an_unlocked_writer() {
    if std::env::var_os("TC_TEST_UNIX_INSTANCE_CHILD").is_none() {
        let tmp = tempfile::tempdir_in("/tmp").unwrap();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .env("TC_TEST_UNIX_INSTANCE_CHILD", "1")
            .env("TERNARYCODE_DATA_DIR", tmp.path())
            .env("XDG_RUNTIME_DIR", tmp.path())
            .env("TMPDIR", tmp.path())
            .status().unwrap();
        assert!(result.success());
        return;
    }
    let Instance::Primary { lock: Some(_lock), inbox: Some(_inbox) } = acquire(&[]) else {
        panic!("expected first instance");
    };
    assert!(matches!(acquire(&[]), Instance::Forwarded));
    let socket = std::fs::read_dir(ternarycode::paths::data_dir()).unwrap()
        .flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|e| e == "sock")).unwrap();
    std::fs::remove_file(socket).unwrap();
    assert!(matches!(acquire(&[]), Instance::Unavailable));
}
