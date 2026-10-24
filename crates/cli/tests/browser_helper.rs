//! `worklens browser-helper` end to end, always against a temporary --home.
#![cfg(unix)]

use std::process::Command;

fn run(home: &std::path::Path, action: &str) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_worklens"))
        .args(["browser-helper", action, "--home"])
        .arg(home)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn install_status_uninstall_roundtrip() {
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir(home.path().join(".zen")).unwrap();
    assert_eq!(run(home.path(), "status"), "zen: missing\n");
    assert_eq!(run(home.path(), "install"), "zen: installed\n");
    assert_eq!(run(home.path(), "status"), "zen: installed\n");
    // The wrapper really starts the copied host.
    let wrapper = home.path().join(".local/bin/worklens-browser-host-zen");
    let out = Command::new(wrapper).arg("--help").output().unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("--browser"));
    assert_eq!(run(home.path(), "uninstall").lines().count(), 3);
    assert_eq!(run(home.path(), "status"), "zen: missing\n");
}
