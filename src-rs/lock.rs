use fs2::FileExt;
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

static LOCAL_LOCKS: OnceLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> = OnceLock::new();
static ASYNC_LOCKS: OnceLock<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> = OnceLock::new();

fn lock_key(root: &Path) -> Result<(PathBuf, String), String> {
    fs::create_dir_all(root)
        .map_err(|e| format!("Не удалось создать каталог {}: {e}", root.display()))?;
    // `dunce` avoids Windows `\\?\C:\...` verbatim paths, which leak into messages and
    // confuse tools that do not understand them.
    let canonical = dunce::canonicalize(root)
        .map_err(|e| format!("Не удалось определить путь {}: {e}", root.display()))?;
    let raw = canonical.to_string_lossy().to_string();
    let key = if cfg!(windows) {
        raw.to_lowercase()
    } else {
        raw
    };
    Ok((canonical, key))
}

/// Returns `true` when both directories map to the same install lock (same canonical path),
/// e.g. `/a/b` and `/a/./b/` or a symlink to it. Used to avoid re-entering the same
/// non-reentrant lock.
pub fn same_lock_root(a: &Path, b: &Path) -> Result<bool, String> {
    Ok(lock_key(a)?.1 == lock_key(b)?.1)
}

fn open_lock_file(path: &Path) -> Result<File, String> {
    OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(path)
        .map_err(|e| format!("Не удалось открыть файл блокировки {}: {e}", path.display()))
}

pub fn with_install_lock<T, F>(root: &Path, action: F) -> Result<T, String>
where
    F: FnOnce() -> Result<T, String>,
{
    let (canonical, key) = lock_key(root)?;

    let map = LOCAL_LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mutex = {
        let mut guard = map
            .lock()
            .map_err(|_| "Внутренняя ошибка блокировки".to_string())?;
        guard
            .entry(key)
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    };

    let _local_guard = mutex
        .lock()
        .map_err(|_| "Внутренняя ошибка локальной блокировки".to_string())?;

    let lock_path: PathBuf = canonical.join(".collective-launcher.lock");
    let file = open_lock_file(&lock_path)?;

    file.lock_exclusive().map_err(|e| {
        format!(
            "Не удалось заблокировать каталог {}: {e}",
            canonical.display()
        )
    })?;

    let result = action();
    let _ = file.unlock();
    result
}

/// Async-safe install lock: holds a `tokio::sync::Mutex` across `.await` points
/// and acquires/releases the OS file lock inside `spawn_blocking`.
pub async fn with_install_lock_async<T, F, Fut>(root: &Path, action: F) -> Result<T, String>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<T, String>>,
{
    let (canonical, key) = lock_key(root)?;

    let async_mutex = {
        let map = ASYNC_LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
        let mut guard = map
            .lock()
            .map_err(|_| "Внутренняя ошибка блокировки".to_string())?;
        guard
            .entry(key)
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    };

    let _async_guard = async_mutex.lock().await;

    let lock_path = canonical.join(".collective-launcher.lock");
    let canonical_err = canonical.clone();
    let locked_file = tokio::task::spawn_blocking(move || -> Result<File, String> {
        let file = open_lock_file(&lock_path)?;
        file.lock_exclusive().map_err(|e| {
            format!(
                "Не удалось заблокировать каталог {}: {e}",
                canonical_err.display()
            )
        })?;
        Ok(file)
    })
    .await
    .map_err(|e| format!("Ошибка задачи блокировки: {e}"))??;

    let result = action().await;

    let _ = tokio::task::spawn_blocking(move || {
        let _ = locked_file.unlock();
    })
    .await;

    result
}

/// Shared guard indicating that one or more Minecraft `mc` instances are running in `root`.
pub struct RunningGameGuard {
    file: Option<File>,
}

impl RunningGameGuard {
    /// Acquires a shared running-game lock (allowing multiple concurrent Minecraft windows)
    /// and reports whether another instance of `mc` is already running.
    pub fn acquire_shared(root: &Path, mc: &str) -> Result<(Self, bool), String> {
        let (canonical, _) = lock_key(root)?;
        let lock_path = canonical.join(format!(".collective-running-{mc}.lock"));
        let probe = open_lock_file(&lock_path)?;
        let already_running = if probe.try_lock_exclusive().is_ok() {
            let _ = probe.unlock();
            false
        } else {
            true
        };
        drop(probe);

        let file = open_lock_file(&lock_path)?;
        file.lock_shared().map_err(|e| {
            format!(
                "Не удалось зарегистрировать запуск Minecraft {mc} в {}: {e}",
                canonical.display()
            )
        })?;
        Ok((Self { file: Some(file) }, already_running))
    }

    pub fn ensure_not_running(root: &Path, mc: &str) -> Result<(), String> {
        let (canonical, _) = lock_key(root)?;
        let lock_path = canonical.join(format!(".collective-running-{mc}.lock"));
        let file = open_lock_file(&lock_path)?;
        if file.try_lock_exclusive().is_err() {
            return Err(format!(
                "Minecraft {mc} уже запущен в каталоге {}. Закрой игру перед изменением модов.",
                canonical.display()
            ));
        }
        let _ = file.unlock();
        Ok(())
    }
}

impl Drop for RunningGameGuard {
    fn drop(&mut self) {
        if let Some(f) = self.file.take() {
            let _ = f.unlock();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_lock_root_compares_canonical_paths() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let base =
            std::env::temp_dir().join(format!("collective-lockkey-{}-{nanos}", std::process::id()));
        let a = base.join("a");
        let b = base.join("b");
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        assert!(same_lock_root(&a, &base.join(".").join("a")).unwrap());
        assert!(same_lock_root(&a, &b.join("..").join("a")).unwrap());
        assert!(!same_lock_root(&a, &b).unwrap());
        let _ = fs::remove_dir_all(&base);
    }
}
