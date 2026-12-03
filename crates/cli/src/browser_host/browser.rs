//! Which browser launched the host: `--browser`, else the parent process
//! name. Reported to the app in `hostHello.browser`.
//!
//! The name is mapped to the string of the family core's `browser_family`
//! understands (`firefox`, `zen`, `librewolf`, `waterfox`, `floorp`,
//! `chromium`, `chrome`, `brave`, `vivaldi`, `edge`, `opera`), so `zen-bin`,
//! `firefox-bin` and `google-chrome-stable` all arrive canonical. A name
//! with no family (a Flatpak wrapper such as `bwrap`, or an unknown browser)
//! is sent lower-cased as it is, cut to 64 bytes; the app then refuses to
//! pair it (fail closed). With neither source the name is `unknown`.

use worklens_core::rules::browser_title::browser_family;

pub const UNKNOWN: &str = "unknown";
const MAX_LEN: usize = 64;

/// Canonical browser string for a raw name.
pub fn canonical(raw: &str) -> String {
    let name = raw.trim();
    if name.is_empty() {
        return UNKNOWN.to_owned();
    }
    if let Some(family) = browser_family(name) {
        return family.as_str().to_owned();
    }
    let mut lower = name.to_ascii_lowercase();
    let mut end = MAX_LEN.min(lower.len());
    while !lower.is_char_boundary(end) {
        end -= 1;
    }
    lower.truncate(end);
    lower
}

/// `--browser` wins over the parent's process name.
pub fn detect(arg: Option<&str>, parent_comm: Option<&str>) -> String {
    let named = |s: &&str| !s.trim().is_empty();
    match arg.filter(named).or(parent_comm.filter(named)) {
        Some(name) => canonical(name),
        None => UNKNOWN.to_owned(),
    }
}

/// The parent process's name from `ps -o comm=`. macOS has no `/proc`, and
/// its `ps` prints the executable path (`/Applications/Google
/// Chrome.app/Contents/MacOS/Google Chrome`): the last path component is
/// kept. `None` when `ps` fails. The installed wrappers pass `--browser`, so
/// this is only the fallback.
pub fn parent_comm() -> Option<String> {
    let ppid = std::os::unix::process::parent_id();
    let out = std::process::Command::new("/bin/ps")
        .args(["-o", "comm=", "-p", &ppid.to_string()])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    comm_name(&String::from_utf8_lossy(&out.stdout))
}

/// The last path component of a `ps -o comm=` line, trimmed.
fn comm_name(line: &str) -> Option<String> {
    let line = line.trim();
    let name = line.rsplit('/').next().unwrap_or(line).trim();
    (!name.is_empty()).then(|| name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_names_map_to_the_core_family_string() {
        for (raw, want) in [
            ("firefox", "firefox"),
            ("firefox-bin", "firefox"),
            ("zen-bin", "zen"),
            ("zen", "zen"),
            ("chromium", "chromium"),
            ("google-chrome-s", "chrome"),
            ("brave", "brave"),
            ("vivaldi-bin", "vivaldi"),
            ("msedge", "edge"),
            ("opera", "opera"),
            ("LibreWolf", "librewolf"),
        ] {
            assert_eq!(canonical(raw), want, "{raw}");
        }
    }

    #[test]
    fn unmapped_names_stay_lower_case_and_capped() {
        assert_eq!(canonical("  BWrap\n"), "bwrap");
        assert_eq!(canonical(&"x".repeat(100)).len(), 64);
        assert_eq!(canonical(""), UNKNOWN);
        assert_eq!(canonical("  \n"), UNKNOWN);
    }

    #[test]
    fn the_argument_beats_the_parent_name() {
        assert_eq!(detect(Some("Zen"), Some("firefox")), "zen");
        assert_eq!(detect(None, Some("brave\n")), "brave");
        assert_eq!(detect(None, None), UNKNOWN);
        assert_eq!(detect(Some(""), Some("chromium")), "chromium");
    }

    #[test]
    fn ps_paths_keep_the_executable_name() {
        assert_eq!(
            comm_name("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome\n").as_deref(),
            Some("Google Chrome")
        );
        assert_eq!(comm_name("zen\n").as_deref(), Some("zen"));
        assert_eq!(comm_name("  \n"), None);
        assert_eq!(
            detect(None, comm_name("/x/Microsoft Edge").as_deref()),
            "edge"
        );
        assert_eq!(
            detect(None, comm_name("/x/Brave Browser").as_deref()),
            "brave"
        );
    }

    #[test]
    fn the_parent_name_is_read_with_ps() {
        let name = parent_comm().expect("the test runner has a parent");
        assert!(!name.trim().is_empty());
    }
}
