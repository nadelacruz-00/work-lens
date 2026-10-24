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
    assert_eq!(run(home.path(), "uninstall").lines().count(), 4);
    assert_eq!(run(home.path(), "status"), "zen: missing\n");
}

/// What a browser passes to the host: Chromium the extension origin,
/// Firefox the manifest path and the extension id.
#[test]
fn the_installed_wrapper_accepts_each_browsers_extra_arguments() {
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir(home.path().join(".config")).unwrap();
    std::fs::create_dir(home.path().join(".config/chromium")).unwrap();
    std::fs::create_dir(home.path().join(".mozilla")).unwrap();
    run(home.path(), "install");
    let bin = home.path().join(".local/bin");
    let id = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../extensions/browser/EXTENSION_ID"
    ))
    .unwrap();
    let origin = format!("chrome-extension://{}/", id.trim());
    let manifest = home
        .path()
        .join(".mozilla/native-messaging-hosts/com.nadelacruz.worklens.json");
    let cases: [(&str, Vec<String>); 2] = [
        ("chromium", vec![origin]),
        (
            "firefox",
            vec![
                manifest.display().to_string(),
                "worklens@nadelacruz-00.github.io".into(),
            ],
        ),
    ];
    for (family, args) in cases {
        // stdin closed: the host ends at once; no app is reachable.
        let out = Command::new(bin.join(format!("worklens-browser-host-{family}")))
            .args(args)
            .stdin(std::process::Stdio::null())
            .env_remove("XDG_RUNTIME_DIR")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{family}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
