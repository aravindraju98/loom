//! Small shared helpers: poison-tolerant locking and crash-safe file writes.
use std::io::Write;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

/// `lock()` that never panics: a panic in another thread while holding the lock
/// leaves the data as it was, which is fine for our caches and maps.
pub trait LockExt<T> {
    fn lk(&self) -> MutexGuard<'_, T>;
}

impl<T> LockExt<T> for Mutex<T> {
    fn lk(&self) -> MutexGuard<'_, T> {
        self.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Write to a temp file next to `path`, flush it to disk, then rename over the target,
/// so a crash mid-write never leaves a truncated file.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir)?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
    let tmp = dir.join(format!(".{name}.{}.tmp", uuid::Uuid::new_v4().simple()));
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    // keep the original's read-only flag etc.
    if let Ok(md) = std::fs::metadata(path) {
        let _ = std::fs::set_permissions(&tmp, md.permissions());
    }
    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// `canonicalize` without Windows' `\\?\` prefix, so paths match what users and other programs
/// (Explorer, editors) use. UNC paths keep their prefix.
pub fn canon(p: &Path) -> std::io::Result<std::path::PathBuf> {
    Ok(plain(p.canonicalize()?))
}

pub fn plain(p: std::path::PathBuf) -> std::path::PathBuf {
    let s = p.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with(r"UNC\") => std::path::PathBuf::from(rest),
        _ => p,
    }
}

/// Create a folder for the app's own files inside a project, kept out of git and out of the agent's file searches.
pub fn private_dir(dir: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    for f in [".gitignore", ".ignore"] {
        let p = dir.join(f);
        if !p.exists() {
            std::fs::write(p, "# Harness: pictures and browser files, removed after a week; not for git or search\n*\n")?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canon_has_no_verbatim_prefix() {
        let c = canon(&std::env::temp_dir()).unwrap();
        assert!(!c.to_string_lossy().starts_with(r"\\?\"), "{}", c.display());
        assert_eq!(plain(r"\\?\D:\a".into()), std::path::PathBuf::from(r"D:\a"));
        assert_eq!(plain(r"\\?\UNC\srv\x".into()), std::path::PathBuf::from(r"\\?\UNC\srv\x"));
    }

    #[test]
    fn atomic_write_replaces_and_leaves_no_temp() {
        let d = std::env::temp_dir().join(format!("harness_util_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let p = d.join("sub").join("a.json");
        write_atomic(&p, b"one").unwrap();
        write_atomic(&p, b"two").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "two");
        let leftovers = std::fs::read_dir(p.parent().unwrap()).unwrap().count();
        assert_eq!(leftovers, 1);
    }

    #[test]
    fn poisoned_lock_is_recovered() {
        let m = std::sync::Arc::new(Mutex::new(1));
        let m2 = m.clone();
        let _ = std::thread::spawn(move || {
            let _g = m2.lock().unwrap();
            panic!("poison it");
        })
        .join();
        assert!(m.lock().is_err());
        assert_eq!(*m.lk(), 1);
    }
}
