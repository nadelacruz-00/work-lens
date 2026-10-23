//! The pair file: the only place the pairing token lives (T23). The app
//! creates it; the extension reads it on every `Pair` call. Directory 0700,
//! file 0600, 32 random bytes hex-encoded (64 ASCII characters, no newline).
//! The token is never logged.

use std::ffi::OsStr;
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use worklens_core::secret::Secret;

/// Location relative to the user data directory.
const RELATIVE: &str = "gnome-shell/worklens/pair";

/// `$XDG_DATA_HOME/gnome-shell/worklens/pair`, falling back to
/// `$HOME/.local/share/...` when `XDG_DATA_HOME` is unset, empty or relative
/// (XDG Base Directory rules). `None` without either.
pub fn default_pair_file(xdg_data_home: Option<&OsStr>, home: Option<&OsStr>) -> Option<PathBuf> {
    let data_home = match xdg_data_home.map(Path::new) {
        Some(dir) if dir.is_absolute() => dir.to_path_buf(),
        _ => {
            let home = home.filter(|h| !h.is_empty())?;
            Path::new(home).join(".local/share")
        }
    };
    Some(data_home.join(RELATIVE))
}

/// [`default_pair_file`] for this process's environment.
pub fn default_pair_file_from_env() -> Option<PathBuf> {
    default_pair_file(
        std::env::var_os("XDG_DATA_HOME").as_deref(),
        std::env::var_os("HOME").as_deref(),
    )
}

/// Returns the token in the pair file, creating the directory (0700) and a
/// fresh file (0600) when the file is missing, empty or not UTF-8. An
/// existing token is reused (trailing whitespace trimmed, as the extension
/// compares it) and its permissions are tightened to 0600.
pub fn ensure_pair_file(path: &Path) -> io::Result<Secret<String>> {
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .ok_or_else(|| io::Error::other("pair file path has no directory"))?;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;

    match std::fs::read(path) {
        Ok(bytes) => {
            if let Ok(text) = String::from_utf8(bytes) {
                let token = text.trim_end();
                if !token.is_empty() {
                    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
                    return Ok(Secret::new(token.to_owned()));
                }
            }
            tracing::warn!("pair file is empty or unreadable; writing a fresh token");
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let token = fresh_token()?;
    write_private(dir, path, token.expose().as_bytes())?;
    Ok(token)
}

/// 32 random bytes, lowercase hex.
fn fresh_token() -> io::Result<Secret<String>> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| io::Error::other("random generator failed"))?;
    let mut hex = String::with_capacity(64);
    for b in bytes {
        hex.push(char::from_digit(u32::from(b >> 4), 16).unwrap_or('0'));
        hex.push(char::from_digit(u32::from(b & 0xf), 16).unwrap_or('0'));
    }
    Ok(Secret::new(hex))
}

/// Writes `contents` to `path` atomically: a new 0600 file in `dir`, then a
/// rename over `path`, so the extension never reads a partial token.
fn write_private(dir: &Path, path: &Path, contents: &[u8]) -> io::Result<()> {
    let mut suffix = [0u8; 8];
    getrandom::fill(&mut suffix).map_err(|_| io::Error::other("random generator failed"))?;
    let tmp = dir.join(format!(".pair.tmp-{:016x}", u64::from_le_bytes(suffix)));
    let result = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        file.write_all(contents)?;
        file.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(p: &Path) -> u32 {
        std::fs::metadata(p).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn default_path_prefers_absolute_xdg_data_home() {
        assert_eq!(
            default_pair_file(Some(OsStr::new("/data")), Some(OsStr::new("/home/u"))),
            Some(PathBuf::from("/data/gnome-shell/worklens/pair"))
        );
        for xdg in [None, Some(""), Some("relative/dir")] {
            assert_eq!(
                default_pair_file(xdg.map(OsStr::new), Some(OsStr::new("/home/u"))),
                Some(PathBuf::from(
                    "/home/u/.local/share/gnome-shell/worklens/pair"
                )),
                "{xdg:?}"
            );
        }
        assert_eq!(default_pair_file(None, None), None);
        assert_eq!(default_pair_file(None, Some(OsStr::new(""))), None);
    }

    #[test]
    fn missing_file_and_directory_are_created_private() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("gnome-shell/worklens/pair");
        let token = ensure_pair_file(&path).unwrap();
        let t = token.expose();
        assert_eq!(t.len(), 64);
        assert!(
            t.chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), *t);
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(path.parent().unwrap()), 0o700);
        // No temporary files are left next to it.
        let names: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("pair")]);
    }

    #[test]
    fn existing_token_is_reused_and_trimmed() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("pair");
        std::fs::write(&path, "abc123\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(ensure_pair_file(&path).unwrap().expose(), "abc123");
        assert_eq!(mode(&path), 0o600);
        // The file itself is left as the user or a previous run wrote it.
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "abc123\n");
    }

    #[test]
    fn empty_or_non_utf8_file_is_regenerated() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("pair");
        for content in [&b""[..], b" \n", b"\xff\xfe"] {
            std::fs::write(&path, content).unwrap();
            let token = ensure_pair_file(&path).unwrap();
            assert_eq!(token.expose().len(), 64);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), *token.expose());
            assert_eq!(mode(&path), 0o600);
        }
    }

    #[test]
    fn fresh_tokens_differ() {
        let tmp = tempfile::tempdir().unwrap();
        let a = ensure_pair_file(&tmp.path().join("a")).unwrap();
        let b = ensure_pair_file(&tmp.path().join("b")).unwrap();
        assert_ne!(a.expose(), b.expose());
    }
}
