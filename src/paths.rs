//! aiu's own cache directory, and writing files there that only the user can read.
//!
//! The cache holds usage numbers, plan names and error messages — no credentials, but
//! nothing other users of the machine need to see either: the directory is 0700 and its
//! files 0600.

use std::io::Write;
use std::path::{Path, PathBuf};

/// `~/Library/Caches/aiu` on macOS, `~/.cache/aiu` on Linux. Tests get a directory of
/// their own, so they never touch the user's real cache.
pub fn cache_dir() -> Option<PathBuf> {
    #[cfg(test)]
    return Some(std::env::temp_dir().join(format!("aiu-test-cache-{}", std::process::id())));
    #[cfg(not(test))]
    Some(dirs::cache_dir()?.join("aiu"))
}

/// Whether `e` means there is no such file. "Not a directory" does too: service accounts
/// often have a home like `/dev/null`.
pub fn is_missing(e: &std::io::Error) -> bool {
    use std::io::ErrorKind::{NotADirectory, NotFound};
    matches!(e.kind(), NotFound | NotADirectory)
}

/// Creates `dir` (and its parents) and restricts `dir` itself to the user.
pub fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Opens `path` for writing (truncating), readable only by the user.
pub fn create_private(path: &Path) -> std::io::Result<std::fs::File> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let file = opts.open(path)?;
    // `mode` only applies to new files; an older file keeps its bits otherwise.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(file)
}

/// Writes `contents` to `path` via a temporary file and a rename, so a reader never sees
/// half a file; the result is readable only by the user.
pub fn write_private_atomic(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    let result = create_private(&tmp)
        .and_then(|mut f| f.write_all(contents))
        .and_then(|()| std::fs::rename(&tmp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// 32 random bytes kept in the cache directory (0600), made on first use. Mixed into the
/// login fingerprints there, so they reveal nothing about the keys that went into them.
/// Without a cache directory or randomness, an empty salt: the cache is optional anyway.
pub fn local_salt() -> Vec<u8> {
    use std::io::Read;
    use std::sync::OnceLock;
    static SALT: OnceLock<Vec<u8>> = OnceLock::new();
    SALT.get_or_init(|| {
        let Some(dir) = cache_dir() else {
            return Vec::new();
        };
        let path = dir.join("salt");
        if let Ok(salt) = std::fs::read(&path) {
            if salt.len() == 32 {
                return salt;
            }
        }
        let mut salt = vec![0u8; 32];
        let random = std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut salt));
        if random.is_err() {
            return Vec::new();
        }
        let _ = create_private_dir(&dir);
        // Created exclusively: if another process got there first, its salt is used, so
        // every process agrees.
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        match opts.open(&path) {
            Ok(mut f) => {
                if f.write_all(&salt).is_err() {
                    return Vec::new();
                }
                salt
            }
            Err(_) => {
                // The other process may still be writing its 32 bytes.
                for _ in 0..20 {
                    if let Some(theirs) = std::fs::read(&path).ok().filter(|s| s.len() == 32) {
                        return theirs;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Vec::new()
            }
        }
    })
    .clone()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn files_and_dir_are_private() {
        let dir = cache_dir().unwrap().join("perm-test");
        create_private_dir(&dir).unwrap();
        let file = dir.join("x.json");
        std::fs::write(&file, "old").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        write_private_atomic(&file, b"new").unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&file), 0o600);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "new");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
