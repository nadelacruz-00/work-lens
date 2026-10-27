//! The browser helper, through the `worklens` CLI (the S8 sidecar):
//! `browser-helper status --json` for the Privacy view's strip and
//! `browser-helper install` for its [Install helper] button (S5 hand-off
//! item 7). The CLI writes the native-messaging manifests; the app only
//! runs it and reads its JSON.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::CommandError;

/// The longest one CLI call may take.
pub const HELPER_TIMEOUT: Duration = Duration::from_secs(10);

/// The CLI's file name.
const CLI_NAME: &str = if cfg!(windows) {
    "worklens.exe"
} else {
    "worklens"
};

/// What `browser-helper status --json` reports.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HelperStatus {
    pub app_version: String,
    /// `None` when no runnable host is installed.
    pub host_version: Option<String>,
    pub browsers: Vec<HelperBrowser>,
}

/// One browser family's manifest.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct HelperBrowser {
    pub family: String,
    /// "installed" | "missing" | "outdated"
    pub state: String,
    /// When outdated: "hostVersion" or "manifest".
    #[serde(default)]
    pub reason: Option<String>,
}

/// The CLI to run: `$WORKLENS_CLI` when set, else `worklens` beside the
/// app's own executable (the S8 sidecar), else `worklens` on `PATH`.
pub fn cli_path() -> PathBuf {
    resolve_cli(
        std::env::var_os("WORKLENS_CLI"),
        std::env::current_exe().ok(),
    )
}

/// [`cli_path`] over its inputs.
fn resolve_cli(env: Option<OsString>, exe: Option<PathBuf>) -> PathBuf {
    if let Some(path) = env.filter(|p| !p.is_empty()) {
        return PathBuf::from(path);
    }
    if let Some(beside) = exe
        .as_deref()
        .and_then(Path::parent)
        .map(|dir| dir.join(CLI_NAME))
        .filter(|p| p.is_file())
    {
        return beside;
    }
    PathBuf::from(CLI_NAME)
}

fn failed() -> CommandError {
    CommandError::new("helper")
}

/// Runs `cli args…` with no stdin and returns its stdout. A missing CLI,
/// a failure exit, or no answer within [`HELPER_TIMEOUT`] (the process is
/// then killed) is the `helper` error. Logs carry the exit code only.
async fn run(cli: &Path, args: &[&str]) -> Result<Vec<u8>, CommandError> {
    let spawn = || {
        tokio::process::Command::new(cli)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
    };
    let mut child = spawn();
    // A CLI written a moment ago (an upgrade, a test's stub) can still be
    // open for writing in a process forked meanwhile: ETXTBSY, retried.
    for _ in 0..5 {
        match &child {
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                tokio::time::sleep(Duration::from_millis(20)).await;
                child = spawn();
            }
            _ => break,
        }
    }
    let child = child.map_err(|e| {
        tracing::warn!(kind = ?e.kind(), code = "helper_cli_not_started", "browser helper CLI not started");
        failed()
    })?;
    let output = tokio::time::timeout(HELPER_TIMEOUT, child.wait_with_output())
        .await
        .map_err(|_| {
            tracing::warn!(command = args.join(" "), code = "helper_cli_timeout", "browser helper CLI timed out");
            failed()
        })?
        .map_err(|e| {
            tracing::warn!(kind = ?e.kind(), code = "helper_cli_failed", "browser helper CLI failed");
            failed()
        })?;
    if !output.status.success() {
        tracing::warn!(
            command = args.join(" "),
            exit_code = ?output.status.code(),
            code = "helper_cli_error_exit", "browser helper CLI exited with an error"
        );
        return Err(failed());
    }
    Ok(output.stdout)
}

/// `browser-helper status --json`.
pub async fn helper_status(cli: &Path) -> Result<HelperStatus, CommandError> {
    let stdout = run(cli, &["browser-helper", "status", "--json"]).await?;
    serde_json::from_slice(&stdout).map_err(|e| {
        tracing::warn!(error = %e, code = "helper_status_unreadable", "browser helper status unreadable");
        failed()
    })
}

/// `browser-helper install`, then the status it left.
pub async fn install_helper(cli: &Path) -> Result<HelperStatus, CommandError> {
    run(cli, &["browser-helper", "install"]).await?;
    tracing::info!("browser helper installed");
    helper_status(cli).await
}

/// Stub CLIs for tests: shell scripts in a temp dir that log their
/// arguments. Never the real `worklens`.
#[cfg(all(test, unix))]
pub(crate) mod stub {
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};

    pub const STATUS_JSON: &str = r#"{"appVersion":"0.1.0","hostVersion":"0.1.0","browsers":[{"family":"chromium","state":"installed"},{"family":"firefox","state":"outdated","reason":"manifest"}]}"#;

    /// A stub CLI in `dir` running `body` (POSIX sh); every call appends
    /// its arguments as one line to `dir/calls.log`.
    pub fn write(dir: &Path, body: &str) -> PathBuf {
        let path = dir.join("worklens-stub");
        let log = dir.join("calls.log");
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\n{body}\n",
            log.display()
        );
        std::fs::write(&path, script).expect("stub written");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        path
    }

    /// A stub whose `status --json` prints [`STATUS_JSON`] and whose
    /// `install` succeeds.
    pub fn healthy(dir: &Path) -> PathBuf {
        write(
            dir,
            &format!(
                "case \"$*\" in\n  'browser-helper status --json') printf '%s\\n' '{STATUS_JSON}' ;;\n  'browser-helper install') echo installed ;;\n  *) exit 2 ;;\nesac"
            ),
        )
    }

    /// The argument lines logged so far.
    pub fn calls(dir: &Path) -> Vec<String> {
        std::fs::read_to_string(dir.join("calls.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worklens_cli_wins_then_the_sidecar_then_path() {
        let dir = tempfile::tempdir().expect("dir");
        let exe = dir.path().join("worklens-desktop");
        assert_eq!(
            resolve_cli(Some("/opt/stub/worklens".into()), Some(exe.clone())),
            PathBuf::from("/opt/stub/worklens")
        );
        assert_eq!(
            resolve_cli(None, Some(exe.clone())),
            PathBuf::from(CLI_NAME),
            "no sidecar: PATH"
        );
        std::fs::write(dir.path().join(CLI_NAME), "").expect("sidecar");
        assert_eq!(
            resolve_cli(Some("".into()), Some(exe)),
            dir.path().join(CLI_NAME),
            "an empty variable is unset"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn helper_status_parses_status_json() {
        let dir = tempfile::tempdir().expect("dir");
        let cli = stub::healthy(dir.path());
        let status = helper_status(&cli).await.expect("status");
        assert_eq!(
            status,
            HelperStatus {
                app_version: "0.1.0".into(),
                host_version: Some("0.1.0".into()),
                browsers: vec![
                    HelperBrowser {
                        family: "chromium".into(),
                        state: "installed".into(),
                        reason: None,
                    },
                    HelperBrowser {
                        family: "firefox".into(),
                        state: "outdated".into(),
                        reason: Some("manifest".into()),
                    },
                ],
            }
        );
        assert_eq!(stub::calls(dir.path()), ["browser-helper status --json"]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn unreadable_output_and_failure_exits_are_helper_errors() {
        let dir = tempfile::tempdir().expect("dir");
        let cli = stub::write(dir.path(), "echo 'not json'");
        assert_eq!(
            helper_status(&cli).await.expect_err("bad json").code,
            "helper"
        );
        let cli = stub::write(dir.path(), "exit 3");
        assert_eq!(
            helper_status(&cli).await.expect_err("exit 3").code,
            "helper"
        );
        let missing = dir.path().join("no-such-cli");
        assert_eq!(
            helper_status(&missing).await.expect_err("missing").code,
            "helper"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn install_runs_install_then_status() {
        let dir = tempfile::tempdir().expect("dir");
        let cli = stub::healthy(dir.path());
        let status = install_helper(&cli).await.expect("installed");
        assert_eq!(status.browsers.len(), 2);
        assert_eq!(
            stub::calls(dir.path()),
            ["browser-helper install", "browser-helper status --json"]
        );

        let failing = tempfile::tempdir().expect("dir");
        let cli = stub::write(failing.path(), "exit 1");
        assert_eq!(
            install_helper(&cli).await.expect_err("failed").code,
            "helper"
        );
        assert_eq!(
            stub::calls(failing.path()),
            ["browser-helper install"],
            "no status after a failed install"
        );
    }
}
