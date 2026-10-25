//! Launch: the single-instance lock, the store, the platform, the core, the
//! pumps and the window, in that order. A failure before the webview exists
//! is shown in a native dialog and ends the process.
//!
//! # Launch sequence ([`setup`], inside `tauri::async_runtime::block_on`)
//!
//! 1. Bind the IPC listener in `$XDG_RUNTIME_DIR`: it is the single-instance
//!    lock, so a second instance stops here (`AlreadyRunning`, exit 0)
//!    before it opens the database. Without `XDG_RUNTIME_DIR`, or with an
//!    unsafe socket directory, the app runs without a listener (browser
//!    windows stay `helper_offline`).
//! 2. Open `<data dir>/worklens.db` (migrations, launch recovery's store).
//! 3. The platform: GNOME on Linux, the null platform when that fails and
//!    elsewhere.
//! 4. The stored settings and the keystore's API key.
//! 5. `AppCore::new` (the session opens; launch recovery runs).
//! 6. One retry of the spilled frames of failed batches.
//! 7. The pumps (platform, IPC), the phase watcher (resync on every
//!    Paused → Recording), the poll and the linking timeout.
//! 8. The main window (`"create": false` in `tauri.conf.json`).
//!
//! Any [`StartupFailure`] shows its copy in a non-blocking dialog whose
//! callback exits with its code; the webview is never built.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use worklens_core::capture::frames::RetryScope;
use worklens_core::session::LaunchRecovery;
use worklens_core::settings;
use worklens_core::store::{Store, StoreError};

use crate::core::{AppCore, CoreParts};
use crate::error::session_error_code;
use crate::llm::client_from_keystore;

/// Why the app could not start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartupFailure {
    /// Another instance holds the IPC socket.
    AlreadyRunning,
    /// The database is newer than this build.
    SchemaTooNew {
        supported: i64,
    },
    /// A migration failed (the backup was restored).
    Migration,
    Other(String),
}

impl StartupFailure {
    /// The dialog text (mirrored in `src/copy.ts`).
    pub fn copy(&self) -> String {
        match self {
            Self::AlreadyRunning => "WorkLens is already running.".to_owned(),
            Self::SchemaTooNew { supported } => {
                format!("Update WorkLens or restore worklens.db.bak-{supported}")
            }
            Self::Migration => "Upgrade failed; database restored".to_owned(),
            Self::Other(reason) => format!("WorkLens couldn't start: {reason}"),
        }
    }

    /// The process exit code: 0 when another instance is running.
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::AlreadyRunning => 0,
            _ => 1,
        }
    }
}

/// An absolute, non-empty path.
fn absolute(p: Option<&OsStr>) -> Option<PathBuf> {
    p.map(PathBuf::from).filter(|p| p.is_absolute())
}

/// `<XDG_DATA_HOME or ~/.local/share>/worklens`; a relative or empty
/// `XDG_DATA_HOME` is ignored (XDG spec), and `None` without a usable home.
pub fn data_dir(xdg_data_home: Option<&OsStr>, home: Option<&OsStr>) -> Option<PathBuf> {
    absolute(xdg_data_home)
        .or_else(|| absolute(home).map(|h| h.join(".local").join("share")))
        .map(|base| base.join("worklens"))
}

/// Opens (creating its directory) the database at `path`.
pub fn open_store(path: &Path) -> Result<Store, StartupFailure> {
    if let Some(dir) = path.parent() {
        create_private_dir(dir)
            .map_err(|e| StartupFailure::Other(format!("cannot create {}: {e}", dir.display())))?;
    }
    Store::open(path).map_err(|e| match e {
        StoreError::SchemaTooNew { supported, .. } => StartupFailure::SchemaTooNew { supported },
        StoreError::Migration(_) => StartupFailure::Migration,
        other => StartupFailure::Other(other.to_string()),
    })
}

#[cfg(unix)]
fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

#[cfg(not(unix))]
fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)
}

/// The listener (the single-instance lock) and the store.
pub struct Storage {
    #[cfg(unix)]
    pub listener: Option<worklens_platform::ipc::IpcListener>,
    pub store: Store,
}

/// Binds the listener: the single-instance lock. Must run inside a tokio
/// runtime. `None` (with a warning) without a runtime dir or when it is
/// unsafe or unusable.
#[cfg(unix)]
fn bind_listener(
    runtime_dir: Option<&Path>,
) -> Result<Option<worklens_platform::ipc::IpcListener>, StartupFailure> {
    use worklens_platform::ipc::{IpcError, IpcListener};
    let Some(dir) = runtime_dir else {
        tracing::warn!("XDG_RUNTIME_DIR is not set: running without the browser listener");
        return Ok(None);
    };
    match IpcListener::bind(dir) {
        Ok(l) => Ok(Some(l)),
        Err(IpcError::AlreadyRunning) => Err(StartupFailure::AlreadyRunning),
        Err(IpcError::UnsafeDir(why)) => {
            tracing::warn!(reason = %why, "unsafe socket directory: running without the browser listener");
            Ok(None)
        }
        Err(IpcError::Io(e)) => {
            tracing::warn!(error = %e, "browser listener not bound: running without it");
            Ok(None)
        }
    }
}

/// Launch steps 1-2: bind the IPC listener in `runtime_dir` first (it is the
/// single-instance lock), then open `data_dir/worklens.db`.
pub fn open_storage(
    runtime_dir: Option<&Path>,
    data_dir: Option<&Path>,
) -> Result<Storage, StartupFailure> {
    #[cfg(unix)]
    let listener = bind_listener(runtime_dir)?;
    #[cfg(not(unix))]
    let _ = runtime_dir;
    let Some(data_dir) = data_dir else {
        return Err(StartupFailure::Other(
            "no data directory (set HOME or XDG_DATA_HOME)".into(),
        ));
    };
    let store = open_store(&data_dir.join("worklens.db"))?;
    Ok(Storage {
        #[cfg(unix)]
        listener,
        store,
    })
}

/// Launch steps 4-6: the stored settings and the keystore's API key, the
/// core, then one retry of the failed spills. `parts.settings` is replaced
/// by the stored settings; the LLM handle gets the keystore's key when there
/// is one (a missing or locked key leaves it as it is: Task 5's notices).
pub async fn launch_core(
    mut parts: CoreParts,
) -> Result<(Arc<AppCore>, LaunchRecovery), StartupFailure> {
    parts.settings = settings::load(&parts.store).unwrap_or_else(|e| {
        tracing::warn!(error = %e, "settings unreadable; using the defaults");
        settings::AppSettings::default()
    });
    match client_from_keystore(parts.platform.keystore()).await {
        Ok(Some(client)) => parts.llm.set(Some(client)),
        Ok(None) => tracing::info!("no API key in the keystore"),
        Err(e) => tracing::warn!(error = %e, "API key not read"),
    }
    let (core, recovery) = AppCore::new(parts)?;
    match core.session.retry_spilled(RetryScope::Failed).await {
        Ok(n) if n > 0 => tracing::info!(batches = n, "spilled batches retried at launch"),
        Ok(_) => {}
        Err(e) => tracing::warn!(
            code = session_error_code(&e),
            "spilled batches not retried at launch"
        ),
    }
    Ok((core, recovery))
}

/// Launch step 7: the pumps, the poll and the linking timeout.
fn spawn_tasks(core: &Arc<AppCore>) {
    use tauri::async_runtime::spawn;
    spawn(crate::pumps::run_platform_events(
        core.clone(),
        core.platform.events(),
    ));
    spawn(crate::pumps::watch_phase(core.clone()));
    spawn(crate::pumps::run_poll(core.clone()));
    spawn(crate::pumps::run_linking_timeout(core.clone()));
}

/// Step 3: GNOME on Linux, the null platform when that fails and elsewhere.
async fn connect_platform() -> Arc<dyn worklens_platform::Platform> {
    #[cfg(target_os = "linux")]
    {
        use worklens_platform_linux_gnome::{GnomeConfig, GnomePlatform};
        match GnomeConfig::session_default() {
            Some(config) => match GnomePlatform::connect(config).await {
                Ok(p) => return Arc::new(p),
                Err(e) => tracing::warn!(error = %e, "GNOME platform unavailable; degraded"),
            },
            None => tracing::warn!("no pair-file location (HOME unset); degraded"),
        }
    }
    Arc::new(worklens_platform::null::NullPlatform)
}

/// Steps 1-7 in the real environment.
async fn launch(app: tauri::AppHandle) -> Result<Arc<AppCore>, StartupFailure> {
    let runtime_dir = absolute(std::env::var_os("XDG_RUNTIME_DIR").as_deref());
    let data_dir = data_dir(
        std::env::var_os("XDG_DATA_HOME").as_deref(),
        std::env::var_os("HOME").as_deref(),
    );
    let storage = open_storage(runtime_dir.as_deref(), data_dir.as_deref())?;
    let platform = connect_platform().await;
    #[cfg(unix)]
    let listener = storage.listener.map(Arc::new);
    #[cfg(unix)]
    let host_link = listener
        .clone()
        .map(|l| l as Arc<dyn crate::core::HostLink>);
    #[cfg(not(unix))]
    let host_link = None;
    let parts = CoreParts {
        store: storage.store,
        platform,
        ui: Arc::new(crate::ui::TauriSink(app)),
        clock: Arc::new(worklens_core::time::SystemClock),
        sleeper: Arc::new(worklens_core::llm::TokioSleeper),
        llm: Arc::new(crate::llm::LlmHandle::new()),
        settings: settings::AppSettings::default(),
        zone: crate::zone::Zone::Local,
        host_link,
    };
    let (core, _recovery) = launch_core(parts).await?;
    #[cfg(unix)]
    if let Some(listener) = listener {
        tauri::async_runtime::spawn(crate::pumps::run_ipc(core.clone(), listener.incoming()));
    }
    spawn_tasks(&core);
    Ok(core)
}

/// The Tauri `setup` hook: launch, then build the main window; on failure
/// a dialog and exit, never the webview.
pub fn setup(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    use tauri::Manager;
    let handle = app.handle().clone();
    match tauri::async_runtime::block_on(launch(handle.clone())) {
        Ok(core) => {
            app.manage(core);
            let config = app
                .config()
                .app
                .windows
                .iter()
                .find(|w| w.label == "main")
                .cloned()
                .ok_or("no main window in tauri.conf.json")?;
            tauri::WebviewWindowBuilder::from_config(app.handle(), &config)?.build()?;
        }
        Err(failure) => show_failure(&handle, &failure),
    }
    Ok(())
}

/// The pre-webview dialog: non-blocking, its callback exits.
fn show_failure(app: &tauri::AppHandle, failure: &StartupFailure) {
    use tauri_plugin_dialog::DialogExt;
    tracing::error!(?failure, "launch failed");
    let code = failure.exit_code();
    let exit = app.clone();
    app.dialog()
        .message(failure.copy())
        .title("WorkLens")
        .show(move |_| exit.exit(code));
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Seek, SeekFrom, Write};

    use worklens_platform::{CapturedFrame, FocusEvent, PlatformEvent};

    use super::*;
    use crate::commands::session::start_session;
    use crate::testing::{FakePlatform, Rig, T0, WHITE_JPEG, eventually, eventually_async};

    /// Rewrites the SQLite header's `user_version` (offset 60, big-endian).
    fn set_user_version(path: &Path, v: u32) {
        let mut f = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .expect("open db");
        let mut magic = [0u8; 16];
        f.read_exact(&mut magic).expect("header");
        assert_eq!(&magic, b"SQLite format 3\0");
        f.seek(SeekFrom::Start(60)).expect("seek");
        f.write_all(&v.to_be_bytes()).expect("write");
    }

    fn fresh_db(dir: &Path) -> PathBuf {
        let path = dir.join("worklens.db");
        drop(Store::open(&path).expect("create"));
        path
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn second_instance_exits_before_opening_the_store() {
        let runtime = tempfile::tempdir().expect("runtime dir");
        let data = tempfile::tempdir().expect("data dir");
        let data_dir = data.path().join("worklens");
        let first = open_storage(Some(runtime.path()), Some(&data_dir)).expect("first launch");
        assert!(first.listener.is_some());
        std::fs::remove_dir_all(&data_dir).expect("forget the first db");

        let err = open_storage(Some(runtime.path()), Some(&data_dir))
            .err()
            .expect("second launch refused");
        assert_eq!(err, StartupFailure::AlreadyRunning);
        assert_eq!(err.copy(), "WorkLens is already running.");
        assert_eq!(err.exit_code(), 0);
        assert!(
            !data_dir.join("worklens.db").exists(),
            "the store was never opened"
        );
        assert!(!data_dir.exists());
        drop(first);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn no_runtime_dir_runs_without_a_listener() {
        let data = tempfile::tempdir().expect("data dir");
        let data_dir = data.path().join("worklens");
        let s = open_storage(None, Some(&data_dir)).expect("launch");
        assert!(s.listener.is_none());
        assert!(data_dir.join("worklens.db").exists());
        drop(s);

        // An unsafe socket directory (a symlink) also runs without one.
        let runtime = tempfile::tempdir().expect("runtime dir");
        let elsewhere = tempfile::tempdir().expect("elsewhere");
        std::os::unix::fs::symlink(elsewhere.path(), runtime.path().join("worklens"))
            .expect("symlink");
        let s = open_storage(Some(runtime.path()), Some(&data_dir)).expect("launch");
        assert!(s.listener.is_none());
    }

    #[test]
    fn schema_too_new_and_failed_migration_copies() {
        let dir = tempfile::tempdir().expect("dir");
        let path = fresh_db(dir.path());
        set_user_version(&path, 99);
        let err = open_store(&path).err().expect("too new");
        assert_eq!(err, StartupFailure::SchemaTooNew { supported: 3 });
        assert_eq!(err.copy(), "Update WorkLens or restore worklens.db.bak-3");
        assert_eq!(err.exit_code(), 1);

        let dir = tempfile::tempdir().expect("dir");
        let path = fresh_db(dir.path());
        // Version 2 with the v3 tables already there: migration 3 fails.
        set_user_version(&path, 2);
        let err = open_store(&path).err().expect("migration fails");
        assert_eq!(err, StartupFailure::Migration);
        assert_eq!(err.copy(), "Upgrade failed; database restored");
        assert_eq!(err.exit_code(), 1);

        let other = StartupFailure::Other("no data directory".into());
        assert_eq!(other.copy(), "WorkLens couldn't start: no data directory");
        assert_eq!(other.exit_code(), 1);
    }

    #[test]
    fn data_dir_prefers_an_absolute_xdg_data_home() {
        let os = |s: &'static str| Some(OsStr::new(s));
        assert_eq!(
            data_dir(os("/x/data"), os("/home/u")),
            Some(PathBuf::from("/x/data/worklens"))
        );
        assert_eq!(
            data_dir(os(""), os("/home/u")),
            Some(PathBuf::from("/home/u/.local/share/worklens"))
        );
        assert_eq!(
            data_dir(os("relative"), os("/home/u")),
            Some(PathBuf::from("/home/u/.local/share/worklens"))
        );
        assert_eq!(data_dir(None, None), None);
        assert_eq!(data_dir(None, os("")), None);
    }

    #[test]
    fn startup_copies_are_mirrored_in_copy_ts() {
        let copy_ts = include_str!("../../src/copy.ts");
        for f in [
            StartupFailure::AlreadyRunning,
            StartupFailure::SchemaTooNew { supported: 3 },
            StartupFailure::Migration,
        ] {
            let text = f.copy();
            let stem = text.trim_end_matches(char::is_numeric);
            assert!(copy_ts.contains(stem), "copy.ts lacks {text:?}");
        }
        assert!(copy_ts.contains("WorkLens couldn't start: "));
        for (_, message) in crate::error::MESSAGES {
            assert!(copy_ts.contains(message), "copy.ts lacks {message:?}");
        }
    }

    #[tokio::test]
    async fn launch_retries_failed_spills_once() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("worklens.db");
        let fake = std::sync::Arc::new(FakePlatform::new());
        // A first run records one frame and exits with it in memory.
        {
            let t = Rig::over(Store::open(&path).expect("store"), fake.clone()).build();
            start_session(&t.core).await.expect("start");
            fake.push_capture(Ok(CapturedFrame {
                jpeg: WHITE_JPEG.to_vec(),
                captured_at_ms: T0 + 1_500,
                window_id: Some(17),
            }));
            let focus = PlatformEvent::Focus(FocusEvent {
                wm_class: Some("code".into()),
                title: Some("main.rs".into()),
                pid: None,
                window_id: Some(17),
                hidden: false,
                hidden_reason: None,
                ts_ms: T0,
            });
            crate::pumps::run_platform_events(
                t.core.clone(),
                Box::pin(futures_util::stream::iter(vec![focus])),
            )
            .await;
            crate::testing::settle().await;
            t.timer.advance_ms(1_500);
            assert!(eventually(|| fake.capture_requests().len() == 1).await);
            // The decode runs on the blocking pool; wait until the frame
            // is held in the open batch.
            let session = t.core.session.clone();
            assert!(
                eventually_async(|| {
                    let session = session.clone();
                    async move { session.memory_frames().await == 1 }
                })
                .await,
                "the frame was kept"
            );
            assert_eq!(
                t.core.session.shutdown().await.expect("shutdown"),
                1,
                "one frame spilled at exit"
            );
        }
        // The relaunch over the same database and keystore sends it again.
        let t = Rig::over(Store::open(&path).expect("store"), fake.clone())
            .launch()
            .await;
        assert!(
            eventually(|| !t.llm.requests().is_empty()).await,
            "the spilled batch was retried at launch"
        );
        assert_eq!(t.llm.requests().len(), 1);
    }
}
