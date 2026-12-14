use crate::config::default_root_dir;
use crate::launcher::fetch_file_with_progress;
use crate::lock::with_install_lock;
use flate2::read::GzDecoder;
use regex::Regex;
use reqwest::Client;
use serde_json::Value;
use std::collections::BTreeSet;
use std::env;
use std::fs::{self, File};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use tar::Archive;
use zip::ZipArchive;

fn executable_name() -> &'static str {
    if cfg!(windows) {
        "java.exe"
    } else {
        "java"
    }
}

fn binary_in_home(home: &Path) -> PathBuf {
    home.join("bin").join(executable_name())
}

pub fn runtime_root() -> PathBuf {
    default_root_dir().join("runtime")
}

fn no_window(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Major version of the Java at `path`. Spawning `java -version` costs up to several seconds,
/// so the answer is cached for an unchanged Java installation (see [`crate::cache`]).
pub fn java_major(path: &Path) -> Option<u32> {
    if let Some(major) = crate::cache::java_major_cached(path) {
        return Some(major);
    }
    let major = java_major_uncached(path)?;
    crate::cache::remember_java_major(path, major);
    Some(major)
}

fn java_major_uncached(path: &Path) -> Option<u32> {
    if !path.is_file() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = fs::metadata(path) {
            if meta.permissions().mode() & 0o111 == 0 {
                return None;
            }
        }
    }

    let mut cmd = Command::new(path);
    cmd.arg("-version")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    no_window(&mut cmd);
    let mut child = cmd.spawn().ok()?;

    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return None;
                }
                let output = child.wait_with_output().ok()?;
                let text = format!(
                    "{}\n{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
                return parse_java_version(&text);
            }
            Ok(None) => {
                if start.elapsed() > Duration::from_secs(5) {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => return None,
        }
    }
}

pub fn parse_java_version(output: &str) -> Option<u32> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r#"version "(?:1\.)?(\d+)"#).expect("valid regex"));
    re.captures(output)
        .and_then(|c| c.get(1))
        .and_then(|m| m.as_str().parse::<u32>().ok())
}

pub fn custom(required: u32, path: &str) -> Result<PathBuf, String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("Выбери исполняемый файл Java в настройках.".to_string());
    }
    let selected = normalize_abs(Path::new(trimmed));
    let version = java_major(&selected).ok_or_else(|| {
        format!(
            "Не удалось запустить выбранную Java: {}",
            selected.display()
        )
    })?;
    if version < required {
        return Err(format!(
            "Для этой версии Minecraft нужна Java {required} или новее; выбрана Java {version}."
        ));
    }
    Ok(selected)
}

// Intended for ui.rs (replaces the blocking `custom` call inside its async launch task).
/// Async-friendly [`custom`]: probing `java -version` blocks for up to several seconds, so it
/// runs on the blocking pool instead of an async worker thread.
pub async fn custom_async(required: u32, path: &str) -> Result<PathBuf, String> {
    let path = path.to_string();
    tokio::task::spawn_blocking(move || custom(required, &path))
        .await
        .map_err(|e| format!("Ошибка проверки Java: {e}"))?
}

/// Reduces an untrusted (server-provided) file name to a single safe path component.
/// Path separators and other unusual characters are replaced with `_`; empty, dot-only or
/// otherwise unusable names fall back to `fallback`.
pub(crate) fn sanitize_file_name(name: &str, fallback: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = base
        .chars()
        .take(128)
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim_start_matches('.');
    if trimmed.is_empty() || trimmed.chars().all(|c| c == '_' || c == '.') {
        fallback.to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn find(required: u32, preferred: &str) -> Result<PathBuf, String> {
    let mut candidates = BTreeSet::<PathBuf>::new();
    let mut add = |p: PathBuf| {
        candidates.insert(normalize_abs(&p));
    };

    let pref = preferred.trim();
    if !pref.is_empty() {
        let p = normalize_abs(Path::new(pref));
        if java_major(&p).unwrap_or(0) >= required {
            return Ok(p);
        }
    }

    for var in [format!("JAVA{required}_HOME"), "JAVA_HOME".to_string()] {
        if let Ok(val) = env::var(&var) {
            if !val.trim().is_empty() {
                add(binary_in_home(Path::new(val.trim())));
            }
        }
    }

    if let Ok(path_var) = env::var("PATH") {
        for dir in env::split_paths(&path_var) {
            if !dir.as_os_str().is_empty() {
                add(dir.join(executable_name()));
            }
        }
    }

    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    let mut roots = vec![
        runtime_root(),
        home.join(".jdks"),
        home.join(".sdkman/candidates/java"),
        home.join(".local/share/mise/installs/java"),
        home.join(".asdf/installs/java"),
    ];

    if cfg!(target_os = "macos") {
        roots.push(PathBuf::from("/Library/Java/JavaVirtualMachines"));
        roots.push(home.join("Library/Java/JavaVirtualMachines"));
    } else if cfg!(windows) {
        // ProgramW6432 still points at the native 64-bit directory when the launcher
        // itself is running as a 32-bit process.
        for var in [
            "ProgramFiles",
            "ProgramW6432",
            "ProgramFiles(x86)",
            "LOCALAPPDATA",
        ] {
            if let Ok(base) = env::var(var) {
                let base = PathBuf::from(base);
                for sub in [
                    "Java",
                    "Eclipse Adoptium",
                    "Microsoft",
                    "Zulu",
                    "Azul Systems/Zulu",
                    "Amazon Corretto",
                    "BellSoft",
                    "Semeru",
                    "Programs/Eclipse Adoptium",
                    "Programs/Microsoft",
                    "Programs/Java",
                ] {
                    roots.push(base.join(sub));
                }
            }
        }
    } else {
        roots.push(PathBuf::from("/usr/lib/jvm"));
        roots.push(PathBuf::from("/usr/java"));
        roots.push(PathBuf::from("/opt/java"));
    }

    for dir in roots {
        for candidate in java_candidates_in_root(&dir) {
            add(candidate);
        }
    }

    let mut matching: Vec<(PathBuf, u32)> = Vec::new();
    let mut seen_real: BTreeSet<PathBuf> = BTreeSet::new();
    for p in candidates {
        // Symlinked JDK dirs (e.g. /usr/lib/jvm/default -> java-21-openjdk) would otherwise be
        // probed several times.
        let real = fs::canonicalize(&p).unwrap_or_else(|_| p.clone());
        if !seen_real.insert(real) {
            continue;
        }
        if let Some(v) = java_major(&p).filter(|&v| v >= required) {
            matching.push((p, v));
        }
    }
    matching.sort_by_key(|(_, v)| *v);

    matching.into_iter().map(|(p, _)| p).next().ok_or_else(|| {
        format!(
            "Java {required} или новее не найдена. Установи JDK и укажи путь к {} в настройках.",
            executable_name()
        )
    })
}

/// Search a root itself and its immediate installations. macOS bundles also occur in
/// user-managed roots such as SDKMAN and .jdks, not only in the system bundle folder.
fn java_candidates_in_root(root: &Path) -> Vec<PathBuf> {
    fn add_home(candidates: &mut Vec<PathBuf>, home: &Path) {
        candidates.push(binary_in_home(home));
        candidates.push(binary_in_home(&home.join("Contents/Home")));
    }

    let mut candidates = Vec::new();
    add_home(&mut candidates, root);
    if let Ok(entries) = fs::read_dir(root) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                add_home(&mut candidates, &path);
            }
        }
    }
    candidates
}

pub async fn find_or_download_with_progress<F, P>(
    required: u32,
    preferred: &str,
    offline: bool,
    mut report: F,
    on_progress: P,
) -> Result<PathBuf, String>
where
    F: FnMut(&str) + Send,
    P: FnMut(Option<f32>) + Send,
{
    // `find` spawns `java -version` for every candidate (~0.2-2 s of blocking work): keep it
    // off the async worker thread.
    let preferred_owned = preferred.to_string();
    let found = tokio::task::spawn_blocking(move || find(required, &preferred_owned))
        .await
        .map_err(|e| format!("Ошибка поиска Java: {e}"))?;
    if offline || found.is_ok() {
        return found;
    }

    report(&format!("Скачивание Java {required} (Adoptium)…"));
    download_adoptium(required, &mut report, on_progress).await
}

fn adoptium_os() -> Result<&'static str, String> {
    if cfg!(windows) {
        Ok("windows")
    } else if cfg!(target_os = "macos") {
        Ok("mac")
    } else if cfg!(all(target_os = "linux", target_env = "musl")) {
        Ok("alpine-linux")
    } else if cfg!(target_os = "linux") {
        Ok("linux")
    } else {
        Err("Автозагрузка Java не поддерживается на этой ОС".to_string())
    }
}

fn adoptium_arch() -> Result<&'static str, String> {
    match env::consts::ARCH {
        "x86_64" => Ok("x64"),
        "aarch64" => Ok("aarch64"),
        other => Err(format!(
            "Автозагрузка Java не поддерживается для архитектуры {other}"
        )),
    }
}

async fn download_adoptium<F, P>(
    required: u32,
    report: &mut F,
    mut on_progress: P,
) -> Result<PathBuf, String>
where
    F: FnMut(&str) + Send,
    P: FnMut(Option<f32>) + Send,
{
    let os = adoptium_os()?;
    let arch = adoptium_arch()?;
    // No total timeout: a ~50 MB JDK on a slow link legitimately takes many minutes. A stalled
    // connection is still detected via `read_timeout`; API calls get a per-request timeout.
    let http = Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(60))
        .user_agent("CollectiveRustLauncher/1.0")
        .build()
        .map_err(|e| format!("Ошибка HTTP-клиента для Java: {e}"))?;

    let mut chosen: Option<(String, String, String)> = None;
    for image_type in ["jre", "jdk"] {
        let url = format!(
            "https://api.adoptium.net/v3/assets/feature_releases/{required}/ga?architecture={arch}&heap_size=normal&image_type={image_type}&os={os}&page=0&page_size=1&vendor=eclipse"
        );
        let resp = match http.get(&url).timeout(Duration::from_secs(30)).send().await {
            Ok(r) => r,
            Err(_) => continue,
        };
        if !resp.status().is_success() {
            continue;
        }
        let Ok(json) = resp.json::<Value>().await else {
            continue;
        };
        let Some(pkg) = json
            .as_array()
            .and_then(|arr| arr.first())
            .and_then(|rel| rel.get("binary"))
            .and_then(|bin| bin.get("package"))
        else {
            continue;
        };
        let link = pkg["link"].as_str().unwrap_or("");
        let checksum = pkg["checksum"].as_str().unwrap_or("");
        let name = sanitize_file_name(pkg["name"].as_str().unwrap_or(""), "java-archive");
        if link.starts_with("https://") && !checksum.is_empty() {
            chosen = Some((link.to_string(), checksum.to_lowercase(), name));
            break;
        }
    }

    let (link, sha256, archive_name) = chosen.ok_or_else(|| {
        format!("Не удалось найти сборку Java {required} на Adoptium для {os}/{arch}")
    })?;

    let rt_dir = runtime_root();
    let final_dir = rt_dir.join(format!("java-{required}"));
    let archive_path = rt_dir.join(format!(
        "download-{required}-{}-{}",
        crate::launcher::unique_stamp(),
        archive_name
    ));
    let extract_dir = rt_dir.join(format!(".extract-java-{required}-{}", std::process::id()));

    report(&format!("Загрузка {archive_name}…"));
    fetch_file_with_progress(&http, &link, &archive_path, "", &sha256, |got, total| {
        let got_mb = got as f64 / (1024.0 * 1024.0);
        if let Some(tot) = total.filter(|&t| t > 0) {
            let pct = ((got as f64 / tot as f64) * 100.0).min(100.0);
            let tot_mb = tot as f64 / (1024.0 * 1024.0);
            on_progress(Some((pct as f32) / 100.0));
            report(&format!(
                "Java {required}: {got_mb:.1} / {tot_mb:.1} МБ ({pct:.0}%)"
            ));
        } else {
            on_progress(None);
            report(&format!("Java {required}: {got_mb:.1} МБ"));
        }
    })
    .await?;
    on_progress(None);

    report(&format!("Распаковка Java {required}…"));
    // Lock acquisition (may wait for another process), extraction of ~200 MB and the
    // `java -version` probe are all blocking work: keep them off the async worker threads.
    let installed_bin = tokio::task::spawn_blocking(move || {
        install_extracted_java(
            required,
            &rt_dir,
            &final_dir,
            &archive_path,
            &extract_dir,
            &archive_name,
        )
    })
    .await
    .map_err(|e| format!("Ошибка распаковки Java: {e}"))??;

    Ok(installed_bin)
}

fn install_extracted_java(
    required: u32,
    rt_dir: &Path,
    final_dir: &Path,
    archive_path: &Path,
    extract_dir: &Path,
    archive_name: &str,
) -> Result<PathBuf, String> {
    with_install_lock(rt_dir, || {
        cleanup_runtime_leftovers(rt_dir, Some(archive_path));

        // Re-check under lock in case another process already installed it.
        if let Some(existing) = find_java_bin_in_dir(final_dir, required) {
            let _ = fs::remove_file(archive_path);
            return Ok(existing);
        }

        let _ = fs::remove_dir_all(extract_dir);
        fs::create_dir_all(extract_dir)
            .map_err(|e| format!("Не удалось создать папку распаковки Java: {e}"))?;

        let extract_res = if archive_name.ends_with(".zip") {
            extract_zip(archive_path, extract_dir)
        } else {
            extract_tar_gz(archive_path, extract_dir)
        };
        let _ = fs::remove_file(archive_path);
        if let Err(e) = extract_res {
            let _ = fs::remove_dir_all(extract_dir);
            return Err(e);
        }

        let root_inside = find_extracted_java_root(extract_dir).ok_or_else(|| {
            let _ = fs::remove_dir_all(extract_dir);
            format!(
                "В архиве Java {required} не найден бинарник {}",
                executable_name()
            )
        })?;

        if final_dir.exists() {
            fs::remove_dir_all(final_dir).map_err(|e| {
                format!(
                    "Не удалось заменить повреждённую Java {required} в {} (закрой запущенную игру): {e}",
                    final_dir.display()
                )
            })?;
        }
        if let Err(e) = fs::rename(&root_inside, final_dir) {
            let _ = fs::remove_dir_all(extract_dir);
            return Err(format!("Не удалось переместить Java {required}: {e}"));
        }
        let _ = fs::remove_dir_all(extract_dir);

        find_java_bin_in_dir(final_dir, required)
            .ok_or_else(|| format!("Не удалось проверить установленную Java {required}"))
    })
}

fn find_java_bin_in_dir(dir: &Path, required: u32) -> Option<PathBuf> {
    let direct = binary_in_home(dir);
    if java_major(&direct).unwrap_or(0) >= required {
        return Some(direct);
    }
    let mac = binary_in_home(&dir.join("Contents/Home"));
    if java_major(&mac).unwrap_or(0) >= required {
        return Some(mac);
    }
    None
}

fn find_extracted_java_root(extract_dir: &Path) -> Option<PathBuf> {
    if binary_in_home(extract_dir).is_file()
        || binary_in_home(&extract_dir.join("Contents/Home")).is_file()
    {
        return Some(extract_dir.to_path_buf());
    }
    let entries = fs::read_dir(extract_dir).ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir()
            && (binary_in_home(&p).is_file() || binary_in_home(&p.join("Contents/Home")).is_file())
        {
            return Some(p);
        }
    }
    None
}

fn safe_rel(rel: &Path) -> Result<PathBuf, String> {
    let mut out = PathBuf::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(c) => out.push(c),
            Component::CurDir => {}
            _ => {
                return Err(format!(
                    "Небезопасный путь в архиве Java: {}",
                    rel.display()
                ))
            }
        }
    }
    Ok(out)
}

pub(crate) fn extract_tar_gz(archive_path: &Path, dest: &Path) -> Result<(), String> {
    let file =
        File::open(archive_path).map_err(|e| format!("Не удалось открыть архив Java: {e}"))?;
    let gz = GzDecoder::new(file);
    let mut archive = Archive::new(gz);
    let entries = archive
        .entries()
        .map_err(|e| format!("Ошибка чтения tar.gz Java: {e}"))?;
    for entry in entries {
        let mut entry = entry.map_err(|e| format!("Ошибка записи tar.gz: {e}"))?;
        let rel = entry
            .path()
            .map_err(|e| format!("Некорректный путь в архиве: {e}"))?
            .into_owned();
        let clean = safe_rel(&rel)?;
        if clean.as_os_str().is_empty() {
            continue;
        }
        let target = dest.join(clean);
        if entry.header().entry_type().is_symlink() {
            if let Ok(Some(link_target)) = entry.link_name() {
                // Adoptium archives do not contain symlinks. Accept only a relative target that
                // stays inside the extraction directory; anything else could redirect later
                // entries (or the game) outside of it.
                if symlink_target_is_safe(&target, link_target.as_ref(), dest) {
                    if let Some(parent) = target.parent() {
                        let _ = fs::create_dir_all(parent);
                    }
                    #[cfg(unix)]
                    {
                        let _ = std::os::unix::fs::symlink(&*link_target, &target);
                    }
                    #[cfg(not(unix))]
                    {
                        let _ = link_target;
                    }
                }
            }
            continue;
        }
        if entry.header().entry_type().is_dir() {
            fs::create_dir_all(&target).map_err(|e| format!("Ошибка создания папки Java: {e}"))?;
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("Ошибка создания папки Java: {e}"))?;
        }
        // `unpack_in` (unlike `unpack`) refuses to write through a path that escapes `dest`
        // (e.g. via a symlinked directory created by an earlier entry).
        match entry.unpack_in(dest) {
            Ok(true) => {}
            Ok(false) => {
                return Err(format!(
                    "Небезопасный путь в архиве Java: {}",
                    rel.display()
                ))
            }
            Err(e) => return Err(format!("Ошибка распаковки файла Java: {e}")),
        }
    }
    Ok(())
}

/// Normalizes a path by resolving `.` and `..` lexically, never climbing above the filesystem root.
fn normalize_lexically(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::Prefix(_) | Component::RootDir => out.push(c.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(p) => out.push(p),
        }
    }
    out
}

/// A symlink entry may only point to a relative path that resolves inside `dest`.
pub(crate) fn symlink_target_is_safe(link_path: &Path, target: &Path, dest: &Path) -> bool {
    if target.is_absolute() {
        return false;
    }
    let Some(parent) = link_path.parent() else {
        return false;
    };
    let resolved = normalize_lexically(&parent.join(target));
    resolved.starts_with(dest)
}

/// Removes leftovers of interrupted Java downloads/extractions from previous runs.
fn cleanup_runtime_leftovers(rt_dir: &Path, keep_archive: Option<&Path>) {
    let Ok(entries) = fs::read_dir(rt_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let p = entry.path();
        if keep_archive.is_some_and(|keep| keep == p) {
            continue;
        }
        // Another process may have finished downloading and be waiting for this lock.
        if name.starts_with(".extract-java-")
            || (name.starts_with("download-")
                && entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.elapsed().ok())
                    .is_some_and(|age| age >= Duration::from_secs(86400)))
        {
            let _ = if p.is_dir() {
                fs::remove_dir_all(&p)
            } else {
                fs::remove_file(&p)
            };
        }
    }
}

fn extract_zip(archive_path: &Path, dest: &Path) -> Result<(), String> {
    let file = File::open(archive_path).map_err(|e| format!("Не удалось открыть zip Java: {e}"))?;
    let mut archive = ZipArchive::new(file).map_err(|e| format!("Некорректный zip Java: {e}"))?;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("Ошибка чтения zip Java: {e}"))?;
        let clean = safe_rel(Path::new(entry.name()))?;
        if clean.as_os_str().is_empty() {
            continue;
        }
        let out_path = dest.join(clean);
        if entry.is_dir() {
            fs::create_dir_all(&out_path)
                .map_err(|e| format!("Ошибка создания папки Java: {e}"))?;
            continue;
        }
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("Ошибка создания папки Java: {e}"))?;
        }
        let mut out_file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&out_path)
            .map_err(|e| format!("Ошибка создания файла Java: {e}"))?;
        std::io::copy(&mut entry, &mut out_file)
            .map_err(|e| format!("Ошибка записи файла Java: {e}"))?;
        #[cfg(unix)]
        if let Some(mode) = entry.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&out_path, fs::Permissions::from_mode(mode));
        }
    }
    Ok(())
}

pub fn system_ram_mb() -> u32 {
    #[cfg(target_os = "linux")]
    {
        if let Ok(meminfo) = fs::read_to_string("/proc/meminfo") {
            for line in meminfo.lines() {
                if let Some(rest) = line.strip_prefix("MemTotal:") {
                    let kb = rest
                        .split_whitespace()
                        .next()
                        .and_then(|s| s.parse::<u64>().ok())
                        .unwrap_or(0);
                    if kb > 0 {
                        return (kb / 1024).clamp(256, 65536) as u32;
                    }
                }
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Ok(out) = Command::new("sysctl").args(["-n", "hw.memsize"]).output() {
            if out.status.success() {
                if let Ok(bytes) = String::from_utf8_lossy(&out.stdout).trim().parse::<u64>() {
                    if bytes > 0 {
                        return (bytes / (1024 * 1024)).clamp(2048, 65536) as u32;
                    }
                }
            }
        }
    }
    #[cfg(windows)]
    {
        #[repr(C)]
        struct MemoryStatusEx {
            dw_length: u32,
            dw_memory_load: u32,
            ull_total_phys: u64,
            ull_avail_phys: u64,
            ull_total_page_file: u64,
            ull_avail_page_file: u64,
            ull_total_virtual: u64,
            ull_avail_virtual: u64,
            ull_avail_extended_virtual: u64,
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn GlobalMemoryStatusEx(lp_buffer: *mut MemoryStatusEx) -> i32;
        }
        let mut status = MemoryStatusEx {
            dw_length: std::mem::size_of::<MemoryStatusEx>() as u32,
            dw_memory_load: 0,
            ull_total_phys: 0,
            ull_avail_phys: 0,
            ull_total_page_file: 0,
            ull_avail_page_file: 0,
            ull_total_virtual: 0,
            ull_avail_virtual: 0,
            ull_avail_extended_virtual: 0,
        };
        // Safety: `dw_length` is initialized to the exact struct size per Win32 API contract.
        if unsafe { GlobalMemoryStatusEx(&mut status) } != 0 && status.ull_total_phys > 0 {
            return (status.ull_total_phys / (1024 * 1024)).clamp(2048, 65536) as u32;
        }
    }
    16384
}

fn normalize_abs(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        env::current_dir().unwrap_or_default().join(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_file_name_keeps_single_safe_component() {
        assert_eq!(
            sanitize_file_name("OpenJDK21U-jre_x64_linux_hotspot_21.0.7_6.tar.gz", "x"),
            "OpenJDK21U-jre_x64_linux_hotspot_21.0.7_6.tar.gz"
        );
        assert_eq!(sanitize_file_name("../../etc/passwd", "x"), "passwd");
        assert_eq!(sanitize_file_name("..\\..\\evil.zip", "x"), "evil.zip");
        assert_eq!(sanitize_file_name("C:evil.zip", "x"), "C_evil.zip");
        assert_eq!(sanitize_file_name("..", "fallback"), "fallback");
        assert_eq!(sanitize_file_name("", "fallback"), "fallback");
        assert_eq!(sanitize_file_name("dir/", "fallback"), "fallback");
        assert_eq!(sanitize_file_name(".hidden.zip", "x"), "hidden.zip");
        assert_eq!(sanitize_file_name("архив.zip", "x"), "_____.zip");
    }

    #[test]
    fn candidates_include_direct_installations_and_macos_bundles() {
        let dir = std::env::temp_dir().join(crate::launcher::unique_stamp());
        let jdk = dir.join("jdk-21");
        let bundle = dir.join("temurin-21.jdk");
        fs::create_dir_all(&jdk).unwrap();
        fs::create_dir_all(&bundle).unwrap();
        let candidates = java_candidates_in_root(&dir);
        assert!(candidates.contains(&binary_in_home(&dir)));
        assert!(candidates.contains(&binary_in_home(&jdk)));
        assert!(candidates.contains(&binary_in_home(&bundle.join("Contents/Home"))));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn candidates_do_not_truncate_large_installation_directories() {
        let dir = std::env::temp_dir().join(crate::launcher::unique_stamp());
        for i in 0..105 {
            fs::create_dir_all(dir.join(format!("jdk-{i}"))).unwrap();
        }
        let candidates = java_candidates_in_root(&dir);
        assert_eq!(candidates.len(), 2 + 105 * 2);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn cleanup_preserves_other_fresh_java_downloads() {
        let dir = std::env::temp_dir().join(crate::launcher::unique_stamp());
        fs::create_dir_all(&dir).unwrap();
        let a = dir.join("download-21-111-java.tar.gz");
        let b = dir.join("download-25-222-java.tar.gz");
        fs::write(&a, b"first").unwrap();
        fs::write(&b, b"second").unwrap();
        cleanup_runtime_leftovers(&dir, Some(&a));
        let kept = b.exists();
        fs::remove_dir_all(dir).unwrap();
        assert!(kept, "second download deleted");
    }
}
