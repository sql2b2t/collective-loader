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
    let canonical = fs::canonicalize(root)
        .map_err(|e| format!("Не удалось определить путь {}: {e}", root.display()))?;
    let raw = canonical.to_string_lossy().to_string();
    let key = if cfg!(windows) {
        raw.to_lowercase()
    } else {
        raw
    };
    Ok((canonical, key))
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

/// Non-blocking guard indicating that Minecraft `mc` is currently running in `root`.
pub struct RunningGameGuard {
    file: Option<File>,
}

impl RunningGameGuard {
    pub fn try_acquire(root: &Path, mc: &str) -> Result<Self, String> {
        let (canonical, _) = lock_key(root)?;
        let lock_path = canonical.join(format!(".collective-running-{mc}.lock"));
        let file = open_lock_file(&lock_path)?;
        if file.try_lock_exclusive().is_err() {
            return Err(format!(
                "Minecraft {mc} уже запущен в каталоге {}. Закрой игру перед изменением или повторным запуском.",
                canonical.display()
            ));
        }
        Ok(Self { file: Some(file) })
    }

    pub fn ensure_not_running(root: &Path, mc: &str) -> Result<(), String> {
        let guard = Self::try_acquire(root, mc)?;
        drop(guard);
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
