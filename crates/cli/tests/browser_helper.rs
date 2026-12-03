//! `worklens browser-helper` end to end, always against a temporary --home.
#![cfg(unix)]

use std::process::Command;

fn run(home: &std::path::Path, action: &str) -> String {
    run_args(home, &[action])
}

fn run_args(home: &std::path::Path, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_worklens"))
        .arg("browser-helper")
        .args(args)
        .arg("--home")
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
    std::fs::create_dir_all(home.path().join("Library/Application Support/zen")).unwrap();
    assert_eq!(run(home.path(), "status"), "zen: missing\n");
    assert_eq!(run(home.path(), "install"), "zen: installed\n");
    assert_eq!(run(home.path(), "status"), "zen: installed\n");
    // The wrapper really starts the copied host.
    let wrapper = home
        .path()
        .join("Library/Application Support/WorkLens/bin/worklens-browser-host-zen");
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
    std::fs::create_dir_all(home.path().join("Library/Application Support/Chromium")).unwrap();
    std::fs::create_dir_all(home.path().join("Library/Application Support/Firefox")).unwrap();
    run(home.path(), "install");
    let bin = home.path().join("Library/Application Support/WorkLens/bin");
    let id = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../extensions/browser/EXTENSION_ID"
    ))
    .unwrap();
    let origin = format!("chrome-extension://{}/", id.trim());
    let manifest = home.path().join(
        "Library/Application Support/Mozilla/NativeMessagingHosts/com.nadelacruz.worklens.json",
    );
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
            .env("WORKLENS_RUN_DIR", "/nonexistent/worklens-test-run")
            .env("WORKLENS_DATA_DIR", home.path())
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{family}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn status_json_is_one_machine_readable_object() {
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(home.path().join("Library/Application Support/zen")).unwrap();
    let parse = |out: String| -> serde_json::Value {
        assert_eq!(out.lines().count(), 1, "{out}");
        serde_json::from_str(&out).unwrap()
    };
    let version = env!("CARGO_PKG_VERSION");
    let before = parse(run_args(home.path(), &["status", "--json"]));
    assert_eq!(
        before,
        serde_json::json!({
            "appVersion": version,
            "hostVersion": null,
            "browsers": [{"family": "zen", "state": "missing"}]
        })
    );
    run(home.path(), "install");
    let after = parse(run_args(home.path(), &["status", "--json"]));
    assert_eq!(after["hostVersion"], version);
    assert_eq!(
        after["browsers"],
        serde_json::json!([{"family": "zen", "state": "installed"}])
    );
    run(home.path(), "uninstall");
}
