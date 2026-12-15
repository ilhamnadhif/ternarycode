//! Run inside a separate process so the IPC files never touch the user's settings.
#![cfg(all(windows, debug_assertions))]

use ternarycode::instance::{Instance, acquire};

#[test]
fn windows_background_command_and_single_instance() {
    if std::env::var_os("TC_TEST_INSTANCE_CHILD").is_none() {
        let tmp = tempfile::tempdir().unwrap();
        let result = ternarycode::platform::command(std::env::current_exe().unwrap())
            .env("TC_TEST_INSTANCE_CHILD", "1")
            .env("TERNARYCODE_DATA_DIR", tmp.path())
            .arg("--exact").arg("windows_background_command_and_single_instance")
            .status().unwrap();
        assert!(result.success());
        return;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetConsoleWindow() -> *mut std::ffi::c_void;
    }
    // SAFETY: this read-only API has no arguments and returns a borrowed handle.
    assert!(unsafe { GetConsoleWindow() }.is_null());
    let Instance::Primary { lock: Some(_lock), inbox: Some(_inbox) } = acquire(&[]) else {
        panic!("expected first instance");
    };
    assert!(matches!(acquire(&["project".into()]), Instance::Forwarded));
    std::fs::remove_file(ternarycode::paths::data_dir().join("instance.port")).unwrap();
    assert!(matches!(acquire(&[]), Instance::Unavailable));
}
