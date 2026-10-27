//! `DiskFull`: the free-space probe and its 30 s recheck.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use worklens_core::capture::policy::PauseReason;

use crate::core::AppCore;
use crate::notices::Condition;

/// Free space at which `DiskFull` clears.
pub const DISK_CLEAR_BYTES: u64 = 200 * 1024 * 1024;
/// How often the keystore and disk probes run while their notice is active.
pub const PROBE_INTERVAL: Duration = Duration::from_secs(30);

/// Free bytes on the filesystem holding `path`.
pub trait DiskProbe: Send + Sync {
    fn free_bytes(&self, path: &Path) -> std::io::Result<u64>;
}

/// `statvfs`: `f_bavail * f_frsize` (unix); `Unsupported` elsewhere.
pub struct StatvfsProbe;

impl DiskProbe for StatvfsProbe {
    #[cfg(unix)]
    fn free_bytes(&self, path: &Path) -> std::io::Result<u64> {
        let stat = rustix::fs::statvfs(path)?;
        Ok(stat.f_bavail.saturating_mul(stat.f_frsize))
    }

    #[cfg(not(unix))]
    fn free_bytes(&self, _path: &Path) -> std::io::Result<u64> {
        Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
    }
}

/// The probe and the directory it measures (the database's).
#[derive(Clone)]
pub struct DiskWatch {
    pub probe: Arc<dyn DiskProbe>,
    pub dir: PathBuf,
}

/// Probes now; clears `DiskFull` and resumes capture at
/// [`DISK_CLEAR_BYTES`] free. A probe error keeps the notice. Whether it
/// cleared.
pub async fn recheck_now(core: &AppCore, watch: &DiskWatch) -> bool {
    if !core.notices.is_active(Condition::DiskFull) {
        return false;
    }
    match watch.probe.free_bytes(&watch.dir) {
        Ok(free) if free >= DISK_CLEAR_BYTES => {
            // Resume first, so the bar never says "fine" while capture is off.
            core.session.resume_capture(PauseReason::DiskFull).await;
            core.notices.clear(Condition::DiskFull);
            tracing::info!("disk space is back: capture resumed");
            true
        }
        Ok(_) => false,
        Err(e) => {
            tracing::warn!(kind = ?e.kind(), code = "disk_space_unreadable", "free space could not be read");
            false
        }
    }
}

/// Every [`PROBE_INTERVAL`] while `DiskFull` is active: [`recheck_now`]
/// against `db_dir`'s filesystem. Installs the watch the notice action
/// uses; runs until the app quits.
pub async fn run_disk_recheck(core: Arc<AppCore>, probe: Arc<dyn DiskProbe>, db_dir: PathBuf) {
    let watch = DiskWatch { probe, dir: db_dir };
    core.install_disk_watch(watch.clone());
    while !core.is_quitting() {
        core.sleeper
            .sleep_ms(PROBE_INTERVAL.as_millis() as u64)
            .await;
        recheck_now(&core, &watch).await;
    }
}

#[cfg(test)]
mod tests {
    use worklens_core::capture::frames::FrameNotice;

    use super::*;
    use crate::notices::Condition;
    use crate::notices::map::map_frame_notice;
    use crate::testing::{FakeDisk, TestCore, eventually, settle};

    const MIB: u64 = 1024 * 1024;

    async fn paused(t: &TestCore) -> Vec<&'static str> {
        t.core.refresh_status().await.capture_paused
    }

    #[tokio::test]
    async fn disk_full_pauses_capture_and_recheck_clears_at_200_mib() {
        let t = TestCore::build();
        let disk = FakeDisk::with_free(199 * MIB);
        tokio::spawn(run_disk_recheck(
            t.core.clone(),
            disk.clone(),
            std::env::temp_dir().join("fake"),
        ));
        settle().await;
        map_frame_notice(&t.core, &FrameNotice::DiskFull).await;
        assert!(t.core.notices.is_active(Condition::DiskFull));
        assert_eq!(paused(&t).await, vec!["disk_full"]);

        t.timer.advance_ms(30_000);
        assert!(eventually(|| disk.probes() == 1).await, "probed after 30 s");
        settle().await;
        assert!(
            t.core.notices.is_active(Condition::DiskFull),
            "199 MiB keeps"
        );

        disk.set_error();
        t.timer.advance_ms(30_000);
        assert!(eventually(|| disk.probes() == 2).await);
        settle().await;
        assert!(
            t.core.notices.is_active(Condition::DiskFull),
            "an error keeps"
        );
        assert_eq!(paused(&t).await, vec!["disk_full"]);

        disk.set_free(200 * MIB);
        t.timer.advance_ms(29_999);
        settle().await;
        assert_eq!(disk.probes(), 2, "not before 30 s");
        t.timer.advance_ms(1);
        assert!(
            eventually(|| !t.core.notices.is_active(Condition::DiskFull)).await,
            "200 MiB clears"
        );
        assert!(paused(&t).await.is_empty(), "capture resumed");
        let last = t.sink.notices().pop().expect("a change");
        assert_eq!((last.id, last.active), (Condition::DiskFull, false));
    }

    #[tokio::test]
    async fn no_probe_runs_while_disk_full_is_inactive() {
        let t = TestCore::build();
        let disk = FakeDisk::with_free(0);
        tokio::spawn(run_disk_recheck(
            t.core.clone(),
            disk.clone(),
            std::env::temp_dir().join("fake"),
        ));
        settle().await;
        t.timer.advance_ms(30_000);
        settle().await;
        assert_eq!(disk.probes(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn statvfs_reports_free_bytes_of_a_real_directory() {
        let dir = tempfile::tempdir().expect("dir");
        let free = StatvfsProbe.free_bytes(dir.path()).expect("statvfs");
        assert!(free > 0);
        assert!(
            StatvfsProbe
                .free_bytes(&dir.path().join("missing"))
                .is_err()
        );
    }
}
