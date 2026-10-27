//! The pair file: the only place the pairing token lives. The app
//! creates it; the extension reads it on every `Pair` call. Directory 0700,
//! file 0600, 32 random bytes hex-encoded (64 ASCII characters, no newline).
//! The token is never logged.

use std::ffi::OsStr;
use std::io::{self, Read, Write};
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

/// Longest pair file read; a valid one is 64 bytes plus trailing whitespace.
const MAX_READ: u64 = 4096;

/// Returns the token in the pair file, creating the directory (0700) and the
/// file (0600) as needed. An existing file is reused only when it is a
/// regular file (never followed through a symlink, never opened blocking)
/// holding exactly 64 lowercase hex characters after trailing whitespace is
/// trimmed, as the extension trims it; its mode is then tightened to 0600
/// through the open descriptor. Anything else (missing, symlink, FIFO or other
/// non-regular file, bad content) is replaced atomically with a fresh token.
/// A directory that is a symlink or not a directory is refused.
pub fn ensure_pair_file(path: &Path) -> io::Result<Secret<String>> {
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .ok_or_else(|| io::Error::other("pair file path has no directory"))?;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    if !std::fs::symlink_metadata(dir)?.file_type().is_dir() {
        return Err(io::Error::other(
            "pair file directory is not a real directory",
        ));
    }
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;

    if let Some(token) = read_existing(path)? {
        return Ok(token);
    }
    let token = fresh_token()?;
    write_private(dir, path, token.expose().as_bytes())?;
    Ok(token)
}

/// The existing token, or `None` when the file must be (re)written.
fn read_existing(path: &Path) -> io::Result<Option<Secret<String>>> {
    let opened = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path);
    let file = match opened {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) if e.raw_os_error() == Some(libc::ELOOP) => {
            tracing::warn!(
                code = "pair_file_symlink",
                "pair file is a symlink; replacing it"
            );
            return Ok(None);
        }
        Err(e) => return Err(e),
    };
    if !file.metadata()?.file_type().is_file() {
        tracing::warn!(
            code = "pair_file_not_regular",
            "pair file is not a regular file; replacing it"
        );
        return Ok(None);
    }
    let mut bytes = Vec::new();
    (&file).take(MAX_READ).read_to_end(&mut bytes)?;
    let token = std::str::from_utf8(&bytes).ok().map(str::trim_end);
    match token {
        Some(t) if is_token(t) => {
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            Ok(Some(Secret::new(t.to_owned())))
        }
        _ => {
            tracing::warn!(
                code = "pair_file_invalid",
                "pair file does not hold a valid token; writing a fresh one"
            );
            Ok(None)
        }
    }
}

/// What a read-only look at the pair file found ([`inspect_pair_file`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairFileState {
    Missing,
    /// A symlink, FIFO, directory or other non-regular file.
    NotRegular,
    /// A regular file with this permission mode (not 0600).
    BadMode(u32),
    /// Mode 0600 but not 64 lowercase hex characters.
    BadToken,
    /// Mode 0600 and a well-formed token.
    Good,
}

/// Looks at the pair file without creating, repairing or following anything:
/// it never writes, never chmods, and never returns the token.
pub fn inspect_pair_file(path: &Path) -> io::Result<PairFileState> {
    let opened = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path);
    let file = match opened {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(PairFileState::Missing),
        Err(e) if e.raw_os_error() == Some(libc::ELOOP) => return Ok(PairFileState::NotRegular),
        Err(e) => return Err(e),
    };
    let meta = file.metadata()?;
    if !meta.file_type().is_file() {
        return Ok(PairFileState::NotRegular);
    }
    let mode = meta.permissions().mode() & 0o777;
    if mode != 0o600 {
        return Ok(PairFileState::BadMode(mode));
    }
    let mut bytes = Vec::new();
    (&file).take(MAX_READ).read_to_end(&mut bytes)?;
    let ok = std::str::from_utf8(&bytes)
        .ok()
        .map(str::trim_end)
        .is_some_and(is_token);
    Ok(if ok {
        PairFileState::Good
    } else {
        PairFileState::BadToken
    })
}

/// Exactly 64 lowercase hex characters.
fn is_token(t: &str) -> bool {
    t.len() == 64 && t.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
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

    const VALID: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn is_fresh_token(path: &Path, token: &Secret<String>) -> bool {
        let t = token.expose();
        let meta = std::fs::symlink_metadata(path).unwrap();
        t.len() == 64
            && t.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            && meta.file_type().is_file()
            && meta.permissions().mode() & 0o777 == 0o600
            && std::fs::read_to_string(path).unwrap() == *t
    }

    #[test]
    fn existing_token_is_reused_and_trimmed() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("pair");
        std::fs::write(&path, format!("{VALID}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(ensure_pair_file(&path).unwrap().expose(), VALID);
        assert_eq!(mode(&path), 0o600);
        // The file itself is left as the user or a previous run wrote it.
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("{VALID}\n")
        );
    }

    #[test]
    fn content_that_is_not_64_lowercase_hex_is_regenerated() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("pair");
        for bad in [
            "abc123".to_owned(),
            VALID.to_uppercase(),
            VALID[1..].to_owned(),
            format!("{VALID}0"),
            format!(" {VALID}"),
            format!("{}g", &VALID[1..]),
        ] {
            std::fs::write(&path, &bad).unwrap();
            let token = ensure_pair_file(&path).unwrap();
            assert_ne!(token.expose(), &bad);
            assert!(is_fresh_token(&path, &token), "{bad:?}");
        }
    }

    #[test]
    fn symlinked_pair_file_is_replaced_without_touching_its_target() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("elsewhere");
        std::fs::write(&target, VALID).unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644)).unwrap();
        let dir = tmp.path().join("worklens");
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("pair");
        std::os::unix::fs::symlink(&target, &path).unwrap();

        let token = ensure_pair_file(&path).unwrap();
        assert!(is_fresh_token(&path, &token));
        assert_ne!(token.expose(), VALID);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), VALID);
        assert_eq!(mode(&target), 0o644);
    }

    #[test]
    fn fifo_pair_file_is_replaced_without_blocking() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("pair");
        let made = std::process::Command::new("mkfifo").arg(&path).status();
        if !made.is_ok_and(|s| s.success()) {
            eprintln!("skipping: mkfifo unavailable");
            return;
        }
        let token = ensure_pair_file(&path).unwrap();
        assert!(is_fresh_token(&path, &token));
    }

    #[test]
    fn symlinked_directory_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let real = tmp.path().join("real");
        std::fs::create_dir(&real).unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o755)).unwrap();
        let link = tmp.path().join("worklens");
        std::os::unix::fs::symlink(&real, &link).unwrap();

        assert!(ensure_pair_file(&link.join("pair")).is_err());
        assert_eq!(mode(&real), 0o755);
        assert!(!real.join("pair").exists());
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
