//! Small persistent caches that make repeated launches cheap:
//!
//! * **verified files** – a file whose checksum was already verified is not re-hashed while
//!   its size and timestamps stay the same (thousands of assets would otherwise be hashed on
//!   every launch);
//! * **Java versions** – `java -version` spawns a JVM (up to several seconds on slow disks),
//!   its result is remembered for an unchanged Java installation.
//!
//! Both caches are pure accelerators: a missing, corrupt or unwritable cache file only means
//! the slow path runs again, and any doubt (changed metadata, unreadable timestamps) is treated
//! as a cache miss.

use crate::config::default_root_dir;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, File, Metadata};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::UNIX_EPOCH;

/// Bump when the stamp format changes so stale entries are dropped wholesale.
const FORMAT: u32 = 2;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub(crate) struct Stamp {
    len: u64,
    /// Modification time, ns since the epoch.
    mtime: i128,
    /// Unix: inode change time (cannot be forged by `touch`/`cp -p`), ns. Windows: creation time.
    ctime: i128,
    /// Unix inode number; 0 elsewhere.
    ino: u64,
    /// Unix filesystem device; 0 elsewhere.
    dev: u64,
}

fn system_time_ns(t: std::io::Result<std::time::SystemTime>) -> Option<i128> {
    let t = t.ok()?;
    Some(match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_nanos() as i128,
        Err(e) => -(e.duration().as_nanos() as i128),
    })
}

fn stamp(path: &Path) -> Option<Stamp> {
    stamp_metadata(&fs::metadata(path).ok()?)
}

pub(crate) fn file_stamp(file: &File) -> Option<Stamp> {
    stamp_metadata(&file.metadata().ok()?)
}

fn stamp_metadata(meta: &Metadata) -> Option<Stamp> {
    if !meta.is_file() {
        return None;
    }
    let mtime = system_time_ns(meta.modified())?;
    #[cfg(unix)]
    let (ctime, ino, dev) = {
        use std::os::unix::fs::MetadataExt;
        (
            meta.ctime() as i128 * 1_000_000_000 + meta.ctime_nsec() as i128,
            meta.ino(),
            meta.dev(),
        )
    };
    #[cfg(not(unix))]
    let (ctime, ino, dev) = (system_time_ns(meta.created())?, 0, 0);
    Some(Stamp {
        len: meta.len(),
        mtime,
        ctime,
        ino,
        dev,
    })
}

#[derive(Default, Serialize, Deserialize)]
struct Store<V> {
    format: u32,
    entries: HashMap<String, V>,
}

struct Persisted<V> {
    file: Option<PathBuf>,
    store: Store<V>,
    dirty: bool,
}

impl<V: Serialize + for<'de> Deserialize<'de>> Persisted<V> {
    fn load(name: &str) -> Self {
        // Unit tests must never read or write the user's real launcher directory.
        let file = (!cfg!(test)).then(|| default_root_dir().join(".cache").join(name));
        let store = file
            .as_ref()
            .and_then(|f| fs::read(f).ok())
            .and_then(|b| serde_json::from_slice::<Store<V>>(&b).ok())
            .filter(|s| s.format == FORMAT)
            .unwrap_or_else(|| Store {
                format: FORMAT,
                entries: HashMap::new(),
            });
        Self {
            file,
            store,
            dirty: false,
        }
    }

    fn flush(&mut self) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        let Some(file) = &self.file else { return };
        let Some(dir) = file.parent() else { return };
        if fs::create_dir_all(dir).is_err() {
            return;
        }
        let Ok(bytes) = serde_json::to_vec(&self.store) else {
            return;
        };
        let tmp = dir.join(format!(
            ".{}.{}.tmp",
            file.file_name().and_then(|n| n.to_str()).unwrap_or("cache"),
            std::process::id()
        ));
        if fs::write(&tmp, bytes).is_ok() && crate::config::replace_file_atomic(&tmp, file).is_ok()
        {
            return;
        }
        let _ = fs::remove_file(&tmp);
    }
}

fn lock<V>(m: &'static Mutex<Persisted<V>>) -> MutexGuard<'static, Persisted<V>> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn key(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

// ------------------------------------------------------------------------------------------
// Verified files

#[derive(Clone, Serialize, Deserialize)]
struct VerifiedEntry {
    stamp: Stamp,
    sha1: String,
    sha256: String,
}

fn verified() -> &'static Mutex<Persisted<VerifiedEntry>> {
    static V: OnceLock<Mutex<Persisted<VerifiedEntry>>> = OnceLock::new();
    V.get_or_init(|| Mutex::new(Persisted::load("verified-files.json")))
}

/// `true` if `path` was verified against exactly these checksums and has not changed since.
pub fn is_verified(path: &Path, sha1: &str, sha256: &str) -> bool {
    if sha1.is_empty() && sha256.is_empty() {
        return false;
    }
    let Some(now) = stamp(path) else { return false };
    let guard = lock(verified());
    guard.store.entries.get(&key(path)).is_some_and(|e| {
        e.stamp == now
            && (sha1.is_empty() || e.sha1.eq_ignore_ascii_case(sha1))
            && (sha256.is_empty() || e.sha256.eq_ignore_ascii_case(sha256))
    })
}

/// Records checksums only if the hashed handle stayed unchanged and still matches the path.
pub(crate) fn mark_verified(
    path: &Path,
    file: &File,
    before: Stamp,
    sha1: &str,
    sha256: &str,
) -> bool {
    if file_stamp(file).as_ref() != Some(&before) || stamp(path).as_ref() != Some(&before) {
        return false;
    }
    let mut guard = lock(verified());
    let k = key(path);
    // Keep a checksum that was verified earlier for the same unchanged file.
    let (old1, old256) = match guard.store.entries.get(&k) {
        Some(e) if e.stamp == before => (e.sha1.clone(), e.sha256.clone()),
        _ => (String::new(), String::new()),
    };
    let entry = VerifiedEntry {
        stamp: before,
        sha1: if sha1.is_empty() {
            old1
        } else {
            sha1.to_ascii_lowercase()
        },
        sha256: if sha256.is_empty() {
            old256
        } else {
            sha256.to_ascii_lowercase()
        },
    };
    guard.store.entries.insert(k, entry);
    guard.dirty = true;
    true
}

/// Forget everything: the next launch re-hashes every file (used after a game crash, so a
/// silently corrupted file cannot keep crashing the game).
pub fn clear_verified() {
    let mut guard = lock(verified());
    if !guard.store.entries.is_empty() {
        guard.store.entries.clear();
        guard.dirty = true;
    }
    guard.flush();
}

/// Drops entries of files that no longer exist and writes the cache to disk.
pub fn flush_verified() {
    let mut guard = lock(verified());
    if guard.dirty {
        guard.store.entries.retain(|k, _| Path::new(k).is_file());
    }
    guard.flush();
}

// ------------------------------------------------------------------------------------------
// Java versions

#[derive(Clone, Serialize, Deserialize)]
struct JavaEntry {
    stamps: Vec<Option<Stamp>>,
    major: u32,
}

fn java_versions() -> &'static Mutex<Persisted<JavaEntry>> {
    static J: OnceLock<Mutex<Persisted<JavaEntry>>> = OnceLock::new();
    J.get_or_init(|| Mutex::new(Persisted::load("java-versions.json")))
}

/// Files whose change means "a different Java now lives here": the binary itself plus the
/// runtime image and `release` file of its home (they change on every JDK update even when the
/// small launcher binary stays byte-identical).
fn java_fingerprint(real: &Path) -> Option<Vec<Option<Stamp>>> {
    let bin = stamp(real)?;
    let home = real.parent().and_then(Path::parent);
    let extra = |rel: &str| home.and_then(|h| stamp(&h.join(rel)));
    Some(vec![Some(bin), extra("release"), extra("lib/modules")])
}

/// Resolves `path` for caching, or `None` when it must not be cached at all.
fn java_cache_path(path: &Path) -> Option<PathBuf> {
    let real = dunce::canonicalize(path).ok()?;
    // macOS `/usr/bin/java` is a stub that dispatches on JAVA_HOME / java_home at run time:
    // the same file can start different Java versions.
    if cfg!(target_os = "macos") && real.starts_with("/usr/bin") {
        return None;
    }
    // Without a recognizable Java home (no `release`, no `lib/modules`) the binary may be a
    // wrapper script or a shim (asdf, sdkman, jenv…) whose target can change silently.
    let home = real.parent().and_then(Path::parent)?;
    if !home.join("release").is_file() && !home.join("lib").join("modules").is_file() {
        return None;
    }
    Some(real)
}

pub fn java_major_cached(path: &Path) -> Option<u32> {
    let real = java_cache_path(path)?;
    let fp = java_fingerprint(&real)?;
    let guard = lock(java_versions());
    guard
        .store
        .entries
        .get(&key(&real))
        .filter(|e| e.stamps == fp)
        .map(|e| e.major)
}

pub fn remember_java_major(path: &Path, major: u32) {
    let Some(real) = java_cache_path(path) else {
        return;
    };
    let Some(fp) = java_fingerprint(&real) else {
        return;
    };
    let mut guard = lock(java_versions());
    guard
        .store
        .entries
        .insert(key(&real), JavaEntry { stamps: fp, major });
    guard.dirty = true;
    guard.flush();
}

pub fn forget_java(path: &Path) {
    let Ok(real) = dunce::canonicalize(path) else {
        return;
    };
    let mut guard = lock(java_versions());
    if guard.store.entries.remove(&key(&real)).is_some() {
        guard.dirty = true;
        guard.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "collective-cache-test-{}-{name}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn verified_cache_tracks_changes() {
        let d = tmp("verified");
        let f = d.join("a.bin");
        fs::write(&f, b"hello").unwrap();
        assert!(!is_verified(&f, "abc", ""));
        let remember = || {
            let file = File::open(&f).unwrap();
            assert!(mark_verified(
                &f,
                &file,
                file_stamp(&file).unwrap(),
                "abc",
                ""
            ));
        };
        remember();
        assert!(is_verified(&f, "abc", ""));
        assert!(is_verified(&f, "ABC", ""));
        assert!(!is_verified(&f, "abd", ""));
        assert!(!is_verified(&f, "", ""));
        // sha256 was never verified for this file
        assert!(!is_verified(&f, "abc", "ff"));
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(&f, b"jello").unwrap(); // same size, new content
        assert!(!is_verified(&f, "abc", ""));
        remember();
        clear_verified();
        assert!(!is_verified(&f, "abc", ""));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn verification_stamp_cannot_be_applied_to_a_replacement() {
        let d = tmp("replace");
        let path = d.join("a.bin");
        let staged = d.join("replacement.bin");
        fs::write(&path, b"before").unwrap();
        let original = File::open(&path).unwrap();
        let before = file_stamp(&original).unwrap();
        fs::write(&staged, b"new contents").unwrap();
        crate::config::replace_file_atomic(&staged, &path).unwrap();

        assert!(!mark_verified(&path, &original, before, "abc", ""));
        assert!(!is_verified(&path, "abc", ""));
        drop(original);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn java_cache_requires_java_home() {
        let d = tmp("java");
        let bin = d.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let java = bin.join("java");
        fs::write(&java, b"#!/bin/sh\n").unwrap();
        // no release / lib/modules: never cached
        remember_java_major(&java, 21);
        assert_eq!(java_major_cached(&java), None);
        fs::write(d.join("release"), "JAVA_VERSION=\"21.0.5\"\n").unwrap();
        remember_java_major(&java, 21);
        assert_eq!(java_major_cached(&java), Some(21));
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(d.join("release"), "JAVA_VERSION=\"25\"\n").unwrap();
        assert_eq!(java_major_cached(&java), None);
        forget_java(&java);
        let _ = fs::remove_dir_all(&d);
    }
}

/// Only disposable acceleration indexes and abandoned client download fragments are candidates.
/// The client cache also holds offline and rollback JARs, which must never be removed here.
pub(crate) fn cleanup_candidates(remove: bool) -> Result<(u64, usize), String> {
    if remove {
        let mut files = lock(verified());
        files.store.entries.clear();
        files.dirty = false;
        drop(files);
        let mut java = lock(java_versions());
        java.store.entries.clear();
        java.dirty = false;
    }
    cleanup_candidates_in(&default_root_dir(), remove)
}

fn cleanup_candidates_in(root: &Path, remove: bool) -> Result<(u64, usize), String> {
    let mut bytes = 0u64;
    let mut count = 0usize;
    let mut errors = Vec::new();
    let mut consider = |path: &Path| {
        let Ok(meta) = fs::symlink_metadata(path) else {
            return;
        };
        if !meta.file_type().is_file() {
            return;
        }
        if remove {
            match fs::remove_file(path) {
                Ok(()) => {
                    bytes = bytes.saturating_add(meta.len());
                    count += 1;
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => errors.push(format!("{}: {e}", path.display())),
            }
        } else {
            bytes = bytes.saturating_add(meta.len());
            count += 1;
        }
    };
    let cache_dir = root.join(".cache");
    if fs::symlink_metadata(&cache_dir).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink()) {
        for name in ["verified-files.json", "java-versions.json"] {
            consider(&cache_dir.join(name));
        }
    }
    let client_dir = root.join("client-jars");
    if fs::symlink_metadata(&client_dir).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink()) {
        let mut scan = || -> Result<(), String> {
            let entries = fs::read_dir(&client_dir).map_err(|e| e.to_string())?;
            for entry in entries.flatten() {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if !(name.starts_with("client-") && name.ends_with(".jar.part")) {
                    continue;
                }
                let old = entry
                    .metadata()
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .and_then(|m| m.elapsed().ok())
                    .is_some_and(|age| age >= std::time::Duration::from_secs(7 * 86400));
                if old {
                    consider(&entry.path());
                }
            }
            Ok(())
        };
        if remove {
            crate::lock::with_install_lock(&client_dir, scan)?;
        } else {
            scan()?;
        }
    }
    if errors.is_empty() {
        Ok((bytes, count))
    } else {
        Err(format!(
            "Удалено {count} файлов ({bytes} байт); ошибки: {}",
            errors.join("; ")
        ))
    }
}

#[cfg(test)]
mod cleanup_tests {
    use super::*;
    #[test]
    fn cleanup_preserves_client_jars_and_unrelated_files() {
        let root = std::env::temp_dir().join(format!(
            "collective-cleanup-{}",
            crate::launcher::unique_stamp()
        ));
        let indexes = root.join(".cache");
        let clients = root.join("client-jars");
        fs::create_dir_all(&indexes).unwrap();
        fs::create_dir_all(&clients).unwrap();
        fs::write(indexes.join("verified-files.json"), b"1234").unwrap();
        fs::write(indexes.join("other"), b"preserve").unwrap();
        fs::write(clients.join("active.jar"), b"preserve").unwrap();
        fs::write(clients.join("client-new.jar.part"), b"preserve").unwrap();
        let old = clients.join("client-old.jar.part");
        fs::write(&old, b"old").unwrap();
        File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(
                std::time::SystemTime::now() - std::time::Duration::from_secs(8 * 86400),
            ))
            .unwrap();
        assert_eq!(cleanup_candidates_in(&root, false).unwrap(), (7, 2));
        assert_eq!(cleanup_candidates_in(&root, true).unwrap(), (7, 2));
        assert!(!old.exists());
        assert!(indexes.join("other").exists());
        assert!(clients.join("active.jar").exists());
        assert!(clients.join("client-new.jar.part").exists());
        fs::remove_dir_all(root).unwrap();
    }
}
