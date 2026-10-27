use std::process::Command;

#[test]
fn version_flag_prints_name_and_crate_version() {
    let out = Command::new(env!("CARGO_BIN_EXE_worklens"))
        .arg("--version")
        .output()
        .unwrap();
    assert!(out.status.success(), "exit status: {:?}", out.status);
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        format!("worklens {}\n", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn unknown_command_exits_with_usage_error() {
    let out = Command::new(env!("CARGO_BIN_EXE_worklens"))
        .arg("no-such-command")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(stderr.contains("no-such-command"), "stderr: {stderr}");
}

#[test]
fn bare_invocation_prints_help_and_exits_2() {
    let out = Command::new(env!("CARGO_BIN_EXE_worklens"))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert!(text.contains("Usage"), "output: {text}");
}
