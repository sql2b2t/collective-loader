use crate::config::{
    default_root_dir, managed_file_allows_id, managed_files, managed_ids, replace_file_atomic,
    Target,
};
use crate::java::java_major;
use crate::lock::{same_lock_root, with_install_lock_async, RunningGameGuard};
use futures::stream::{self, StreamExt};
use regex::Regex;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha1::{Digest as _, Sha1};
use sha2::Sha256;
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use zip::ZipArchive;

static FETCH_SEQ: AtomicU64 = AtomicU64::new(0);

pub struct LaunchConfig<'a> {
    pub target: &'a Target,
    pub root: &'a Path,
    pub resources_root: &'a Path,
    pub user: &'a str,
    pub java_path: &'a Path,
    pub client_jar: &'a Path,
    pub ram_mb: u32,
    pub gc_preset: &'a str,
    pub extra_jvm_args: &'a str,
    pub win_width: Option<u32>,
    pub win_height: Option<u32>,
    pub sync_shared: bool,
    pub log_path: &'a Path,
}

struct TempFileGuard {
    path: PathBuf,
    armed: bool,
}

impl TempFileGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

pub fn current_os() -> &'static str {
    if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "osx"
    } else {
        "linux"
    }
}

pub fn current_arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "aarch64",
        "x86" => "x86",
        other => other,
    }
}

pub fn parse_os_version_output(os_kind: &str, output: &str) -> Option<String> {
    match os_kind {
        "windows" => {
            static RE: OnceLock<Regex> = OnceLock::new();
            let re =
                RE.get_or_init(|| Regex::new(r"(\d+\.\d+\.\d+(?:\.\d+)?)").expect("valid regex"));
            re.captures(output)
                .and_then(|c| c.get(1))
                .map(|m| m.as_str().to_string())
        }
        "osx" => {
            let trimmed = output.trim();
            let first = trimmed.lines().next()?.trim();
            if first.chars().next()?.is_ascii_digit() {
                Some(first.to_string())
            } else {
                None
            }
        }
        _ => {
            let trimmed = output.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
    }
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

pub fn os_version() -> &'static str {
    static OS_VER: OnceLock<String> = OnceLock::new();
    OS_VER
        .get_or_init(|| {
            #[cfg(target_os = "linux")]
            {
                if let Ok(text) = fs::read_to_string("/proc/sys/kernel/osrelease") {
                    if let Some(v) = parse_os_version_output("linux", &text) {
                        return v;
                    }
                }
            }
            #[cfg(target_os = "macos")]
            {
                if let Ok(out) = Command::new("sw_vers").arg("-productVersion").output() {
                    if out.status.success() {
                        if let Some(v) =
                            parse_os_version_output("osx", &String::from_utf8_lossy(&out.stdout))
                        {
                            return v;
                        }
                    }
                }
            }
            #[cfg(windows)]
            {
                let mut cmd = Command::new("cmd");
                cmd.args(["/c", "ver"]);
                if let Ok(out) = no_window(&mut cmd).output() {
                    if out.status.success() {
                        if let Some(v) = parse_os_version_output(
                            "windows",
                            &String::from_utf8_lossy(&out.stdout),
                        ) {
                            return v;
                        }
                    }
                }
            }
            String::new()
        })
        .as_str()
}

const CLIENT_RELEASE_API: &str =
    "https://api.github.com/repos/sql2b2t/collective-client/releases/latest";
const CLIENT_RELEASE_WEB: &str = "https://github.com/sql2b2t/collective-client/releases/latest";
const CLIENT_RELEASE_DL: &str = "https://github.com/sql2b2t/collective-client/releases/download";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseClientAsset {
    pub tag: String,
    pub name: String,
    pub url: String,
    pub sha256: String,
}

pub fn match_client_asset_name(name: &str, mc: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let mc_lower = mc.to_ascii_lowercase();
    lower.starts_with("collective-")
        && (lower.ends_with(&format!("-mc{mc_lower}.jar"))
            || lower == format!("collective-{mc_lower}.jar"))
}

pub fn parse_sha256_sums(text: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let Some(hash) = parts.next() else {
            continue;
        };
        let Some(raw_name) = parts.next() else {
            continue;
        };
        if hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            let name = raw_name.trim_start_matches('*');
            if !name.is_empty() {
                map.insert(name.to_string(), hash.to_ascii_lowercase());
            }
        }
    }
    map
}

pub fn select_release_asset_from_json(
    release: &Value,
    mc: &str,
) -> Result<(ReleaseClientAsset, Option<String>), String> {
    let tag = release["tag_name"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "В ответе GitHub отсутствует tag_name".to_string())?
        .to_string();
    let assets = release["assets"]
        .as_array()
        .ok_or_else(|| format!("В релизе {tag} нет файлов"))?;

    let mut sums_url: Option<String> = None;
    let mut matched: Option<(String, String, String)> = None;

    for asset in assets {
        let Some(name) = asset["name"].as_str() else {
            continue;
        };
        let Some(url) = asset["browser_download_url"].as_str() else {
            continue;
        };
        if !url.starts_with("https://") {
            continue;
        }
        if name.eq_ignore_ascii_case("SHA256SUMS.txt") {
            sums_url = Some(url.to_string());
        } else if matched.is_none() && match_client_asset_name(name, mc) {
            let digest = asset["digest"]
                .as_str()
                .and_then(|d| d.strip_prefix("sha256:"))
                .filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
                .map(|h| h.to_ascii_lowercase())
                .unwrap_or_default();
            matched = Some((name.to_string(), url.to_string(), digest));
        }
    }

    let (name, url, sha256) = matched.ok_or_else(|| {
        format!("В релизе collective-client {tag} не найден JAR для Minecraft {mc}")
    })?;
    Ok((
        ReleaseClientAsset {
            tag,
            name,
            url,
            sha256,
        },
        sums_url,
    ))
}

async fn fetch_latest_via_web_redirect(
    http: &Client,
    mc: &str,
) -> Result<ReleaseClientAsset, String> {
    let resp = http
        .get(CLIENT_RELEASE_WEB)
        .send()
        .await
        .map_err(|e| format!("Ошибка запроса последнего релиза GitHub: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!(
            "GitHub вернул HTTP {} для последнего релиза",
            resp.status().as_u16()
        ));
    }
    let final_url = resp.url().path().to_string();
    let tag = final_url
        .rsplit('/')
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "latest")
        .ok_or_else(|| "Не удалось определить тег последнего релиза GitHub".to_string())?
        .to_string();

    let sums_url = format!("{CLIENT_RELEASE_DL}/{tag}/SHA256SUMS.txt");
    if let Ok(sums_resp) = http.get(&sums_url).send().await {
        if sums_resp.status().is_success() {
            if let Ok(text) = sums_resp.text().await {
                let sums = parse_sha256_sums(&text);
                if let Some((name, sha256)) = sums
                    .into_iter()
                    .find(|(n, _)| match_client_asset_name(n, mc))
                {
                    return Ok(ReleaseClientAsset {
                        url: format!("{CLIENT_RELEASE_DL}/{tag}/{name}"),
                        tag,
                        name,
                        sha256,
                    });
                }
            }
        }
    }

    // Without SHA256SUMS.txt there is no way to verify the download; refuse instead of
    // installing an unchecked JAR.
    Err(format!(
        "Не получена контрольная сумма Collective {mc} (тег {tag}): SHA256SUMS.txt недоступен"
    ))
}

async fn fetch_latest_client_asset(http: &Client, mc: &str) -> Result<ReleaseClientAsset, String> {
    let api_res = http
        .get(CLIENT_RELEASE_API)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await;

    if let Ok(resp) = api_res {
        if resp.status().is_success() {
            if let Ok(json) = resp.json::<Value>().await {
                let (mut asset, sums_url) = select_release_asset_from_json(&json, mc)?;
                if let Some(s_url) = sums_url {
                    if let Ok(sums_resp) = http.get(&s_url).send().await {
                        if sums_resp.status().is_success() {
                            if let Ok(text) = sums_resp.text().await {
                                if let Some(hash) = parse_sha256_sums(&text).get(&asset.name) {
                                    asset.sha256 = hash.clone();
                                }
                            }
                        }
                    }
                }
                // Same policy as the web fallback: never install a JAR that cannot be verified.
                if asset.sha256.is_empty() {
                    return Err(format!(
                        "Не получена контрольная сумма Collective {mc} (тег {}): в релизе нет digest и SHA256SUMS.txt",
                        asset.tag
                    ));
                }
                return Ok(asset);
            }
        }
    }

    fetch_latest_via_web_redirect(http, mc).await
}

fn read_tag_marker(path: &Path) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn is_newer_version(remote_tag: &str, current: &str) -> bool {
    compare_versions(remote_tag, current) == std::cmp::Ordering::Greater
}

pub async fn check_loader_update() -> Option<(String, String)> {
    let http = Client::builder()
        .connect_timeout(Duration::from_secs(6))
        .timeout(Duration::from_secs(10))
        .user_agent("CollectiveRustLauncher")
        .build()
        .ok()?;
    let current = env!("CARGO_PKG_VERSION");

    if let Ok(resp) = http
        .get("https://api.github.com/repos/sql2b2t/collective-loader/releases/latest")
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
    {
        if resp.status().is_success() {
            if let Ok(json) = resp.json::<Value>().await {
                if let Some(tag) = json["tag_name"].as_str().map(str::trim) {
                    if is_newer_version(tag, current) {
                        let url = json["html_url"]
                            .as_str()
                            .filter(|u| u.starts_with("https://"))
                            .map(str::to_string)
                            .unwrap_or_else(|| {
                                format!(
                                    "https://github.com/sql2b2t/collective-loader/releases/tag/{tag}"
                                )
                            });
                        return Some((tag.to_string(), url));
                    }
                    return None;
                }
            }
        }
    }

    let resp = http
        .get("https://github.com/sql2b2t/collective-loader/releases/latest")
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let tag = resp.url().path().rsplit('/').next()?.trim().to_string();
    if !tag.is_empty() && tag != "latest" && is_newer_version(&tag, current) {
        return Some((
            tag.clone(),
            format!("https://github.com/sql2b2t/collective-loader/releases/tag/{tag}"),
        ));
    }
    None
}

pub fn split_cli_args(raw: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for ch in raw.chars() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => cur.push(ch),
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch.is_whitespace() => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            None => cur.push(ch),
        }
    }
    if quote.is_some() {
        return Err("Незакрытая кавычка в дополнительных аргументах Java".to_string());
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    Ok(out)
}

pub fn gc_preset_flags(preset: &str) -> &'static [&'static str] {
    match preset.to_ascii_lowercase().as_str() {
        "g1gc" => &["-XX:+UseG1GC", "-XX:+UnlockExperimentalVMOptions"],
        "zgc" => &["-XX:+UseZGC"],
        _ => &[],
    }
}

fn unique_stamp() -> String {
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let seq = FETCH_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{time:020}-{}-{seq:06}", std::process::id())
}

/// How many per-launch logs are kept in `launcher-logs/` (including the one being created).
const MAX_GAME_LOGS: usize = 20;

/// Picks the oldest logs to delete so that, after adding one more, at most `keep` remain.
/// Log names start with a zero-padded timestamp, so lexical order is chronological.
fn logs_to_prune(mut logs: Vec<PathBuf>, keep: usize) -> Vec<PathBuf> {
    logs.sort();
    let excess = (logs.len() + 1).saturating_sub(keep);
    logs.truncate(excess);
    logs
}

pub fn new_game_log(game_dir: &Path) -> PathBuf {
    let dir = game_dir.join("launcher-logs");
    let existing: Vec<PathBuf> = fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "log") && path.is_file())
        .collect();
    for old in logs_to_prune(existing, MAX_GAME_LOGS) {
        // A log still held open by a running game (Windows) simply fails to delete.
        let _ = fs::remove_file(old);
    }
    dir.join(format!("{}.log", unique_stamp()))
}

pub fn latest_game_log(game_dir: &Path) -> PathBuf {
    fs::read_dir(game_dir.join("launcher-logs"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "log") && path.is_file())
        .max()
        .unwrap_or_else(|| game_dir.join("game.log"))
}

pub fn read_log_tail(path: &Path, max_lines: usize) -> String {
    if max_lines == 0 {
        return String::new();
    }
    const MAX_BYTES: u64 = 32 * 1024;
    let Ok(mut file) = File::open(path) else {
        return String::new();
    };
    let Ok(metadata) = file.metadata() else {
        return String::new();
    };
    if !metadata.is_file()
        || file
            .seek(SeekFrom::Start(metadata.len().saturating_sub(MAX_BYTES)))
            .is_err()
    {
        return String::new();
    }
    let mut bytes = Vec::new();
    if file.take(MAX_BYTES).read_to_end(&mut bytes).is_err() {
        return String::new();
    }
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(max_lines);
    lines[start..].join("\n")
}

pub(crate) fn copy_if_newer(src: &Path, dst: &Path) {
    let Ok(src_meta) = fs::metadata(src) else {
        return;
    };
    if !src_meta.is_file() {
        return;
    }
    let should_copy = match fs::metadata(dst) {
        Ok(dst_meta) => match (src_meta.modified(), dst_meta.modified()) {
            (Ok(sm), Ok(dm)) => sm > dm,
            _ => src_meta.len() != dst_meta.len(),
        },
        Err(_) => true,
    };
    if !should_copy {
        return;
    }
    if let Some(parent) = dst.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let Some(parent) = dst.parent() else {
        return;
    };
    let tmp = parent.join(format!(
        ".{}.sync-{}.tmp",
        dst.file_name().and_then(|s| s.to_str()).unwrap_or("file"),
        FETCH_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    if fs::copy(src, &tmp).is_err() || replace_file_atomic(&tmp, dst).is_err() {
        let _ = fs::remove_file(&tmp);
        return;
    }
    // fs::copy does not preserve mtime on all platforms; without this the destination looks
    // "newer" than the source and the shared<->profile sync copies the same file back and forth
    // on every launch.
    if let Ok(sm) = src_meta.modified() {
        if let Ok(file) = File::options().write(true).open(dst) {
            let _ = file.set_modified(sm);
        }
    }
}

pub(crate) fn pack_sync_state(game_dir: &Path, pack_folder: &str) -> PathBuf {
    game_dir.join(".collective-synced-packs").join(pack_folder)
}

fn sync_dir_non_destructive(src: &Path, dst: &Path, state_dir: Option<&Path>, importing: bool) {
    if !src.is_dir() {
        return;
    }
    let _ = fs::create_dir_all(dst);
    let Ok(entries) = fs::read_dir(src) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let name = entry.file_name();
        if name
            .to_string_lossy()
            .to_ascii_lowercase()
            .ends_with(".disabled")
        {
            continue;
        }
        let sp = entry.path();
        let dp = dst.join(&name);
        let state = state_dir
            .filter(|_| ft.is_file())
            .map(|dir| dir.join(&name));
        if importing {
            let mut disabled = name.clone();
            disabled.push(".disabled");
            if (!dp.exists() && state.as_ref().is_some_and(|path| path.is_file()))
                || dst.join(disabled).exists()
            {
                continue;
            }
        }
        if ft.is_dir() {
            sync_dir_non_destructive(&sp, &dp, None, importing);
        } else if ft.is_file() {
            copy_if_newer(&sp, &dp);
            if let Some(marker) = state.filter(|path| dp.is_file() && !path.exists()) {
                if let Some(parent) = marker.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                let _ = File::create(marker);
            }
        }
    }
}

pub fn sync_shared_before_launch(root: &Path, game_dir: &Path) {
    let shared_dir = root.join("shared");
    let _ = fs::create_dir_all(&shared_dir);

    let shared_opts = shared_dir.join("options.txt");
    let game_opts = game_dir.join("options.txt");
    copy_if_newer(&shared_opts, &game_opts);
    copy_if_newer(&game_opts, &shared_opts);

    for sub in ["resourcepacks", "shaderpacks"] {
        let s_sub = shared_dir.join(sub);
        let g_sub = game_dir.join(sub);
        let state = pack_sync_state(game_dir, sub);
        sync_dir_non_destructive(&s_sub, &g_sub, Some(&state), true);
        sync_dir_non_destructive(&g_sub, &s_sub, Some(&state), false);
    }
}

pub fn sync_shared_after_exit(root: &Path, game_dir: &Path) {
    let shared_dir = root.join("shared");
    let _ = fs::create_dir_all(&shared_dir);
    copy_if_newer(
        &game_dir.join("options.txt"),
        &shared_dir.join("options.txt"),
    );
    for sub in ["resourcepacks", "shaderpacks"] {
        let state = pack_sync_state(game_dir, sub);
        sync_dir_non_destructive(
            &game_dir.join(sub),
            &shared_dir.join(sub),
            Some(&state),
            false,
        );
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct ClientVersion {
    tag: String,
    sha256: String,
}

impl ClientVersion {
    fn path(&self, cache: &Path) -> Option<PathBuf> {
        (self.sha256.len() == 64 && self.sha256.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| cache.join(format!("{}.jar", self.sha256)))
    }

    fn validated_path(&self, cache: &Path, mc: &str) -> Option<PathBuf> {
        let path = self.path(cache)?;
        (verify_file_hashes(&path, "", &self.sha256).ok()?
            && validate_client_jar(&path, mc).is_ok())
        .then_some(path)
    }
}

#[derive(Default, Deserialize, Serialize)]
struct ClientCache {
    active: Option<ClientVersion>,
    previous: Option<ClientVersion>,
}

impl ClientCache {
    fn read(path: &Path) -> Self {
        fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn save(&self, path: &Path) -> Result<(), String> {
        let tmp = path.with_extension(format!(
            "{}-{}.tmp",
            std::process::id(),
            FETCH_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let mut guard = TempFileGuard::new(tmp.clone());
        let bytes = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        fs::write(&tmp, bytes)
            .and_then(|()| fs::rename(&tmp, path))
            .map_err(|e| format!("Не удалось сохранить выбранную версию Collective: {e}"))?;
        guard.disarm();
        Ok(())
    }
}

fn client_cache_dir() -> PathBuf {
    default_root_dir().join("client-jars")
}

fn client_cache_path(cache: &Path, mc: &str) -> PathBuf {
    cache.join(format!("collective-{mc}.json"))
}

pub fn client_override_enabled() -> bool {
    std::env::var("COLLECTIVE_CLIENT_JARS").is_ok_and(|dir| !dir.trim().is_empty())
}

pub fn client_rollback_available(mc: &str) -> bool {
    let cache = client_cache_dir();
    ClientCache::read(&client_cache_path(&cache, mc))
        .previous
        .and_then(|version| version.path(&cache))
        .is_some_and(|path| path.is_file())
}

fn client_meta_http() -> Result<Client, String> {
    Client::builder()
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(12))
        .user_agent(concat!(
            "CollectiveRustLauncher/",
            env!("CARGO_PKG_VERSION")
        ))
        .build()
        .map_err(|e| format!("Ошибка HTTP-клиента: {e}"))
}

fn release_matches(active: &ClientVersion, asset: &ReleaseClientAsset) -> bool {
    active.tag == asset.tag && (asset.sha256.is_empty() || active.sha256 == asset.sha256)
}

pub async fn check_client_update(mc: &str) -> Result<Option<String>, String> {
    let cache = client_cache_dir();
    let asset = fetch_latest_client_asset(&client_meta_http()?, mc).await?;
    let mc_owned = mc.to_string();
    // Hashing a ~26 MB JAR is blocking work.
    let needed = tokio::task::spawn_blocking(move || {
        let needed = client_update_needed(&cache, &mc_owned, &asset);
        (needed, asset.tag)
    })
    .await
    .map_err(|e| format!("Ошибка проверки версии Collective: {e}"))?;
    Ok(needed.0.then_some(needed.1))
}

fn client_update_needed(cache: &Path, mc: &str, asset: &ReleaseClientAsset) -> bool {
    if let Some(active) = ClientCache::read(&client_cache_path(cache, mc)).active {
        return !release_matches(&active, asset)
            || !active.path(cache).is_some_and(|path| path.is_file());
    }
    // Legacy install (before versioned cache state): a bare collective-<mc>.jar + optional tag.
    let legacy = cache.join(format!("collective-{mc}.jar"));
    if !legacy.is_file() {
        return true;
    }
    let legacy_tag = read_tag_marker(&cache.join(format!("collective-{mc}.tag")));
    let hash_matches = (!asset.sha256.is_empty())
        .then(|| verify_file_hashes(&legacy, "", &asset.sha256).unwrap_or(false));
    legacy_update_needed(legacy_tag.as_deref(), &asset.tag, hash_matches)
}

/// Decides whether a legacy (unversioned) client JAR needs an update. `hash_matches` is `None`
/// when the release has no checksum to compare against.
fn legacy_update_needed(
    legacy_tag: Option<&str>,
    remote_tag: &str,
    hash_matches: Option<bool>,
) -> bool {
    match (legacy_tag, hash_matches) {
        (Some(tag), _) if tag == remote_tag => false,
        (_, Some(matches)) => !matches,
        // Known, different tag and nothing else to compare.
        (Some(_), None) => true,
        // Neither tag nor checksum: we cannot tell, so do not nag about an update forever.
        (None, None) => false,
    }
}

fn unversioned_client_jar(cache: &Path, mc: &str, installed: Option<&Path>) -> Option<PathBuf> {
    let legacy = cache.join(format!("collective-{mc}.jar"));
    if validate_client_jar(&legacy, mc).is_ok() {
        return Some(legacy);
    }
    if let Some(path) = installed.filter(|path| validate_client_jar(path, mc).is_ok()) {
        return Some(path.to_path_buf());
    }
    let local = resolve_client_jar(mc).ok()?;
    validate_client_jar(&local, mc).is_ok().then_some(local)
}

/// Returns a usable local client JAR plus a warning when the active version is broken and an
/// older one is used instead.
fn cached_client_jar(mc: &str, installed: &Path) -> Option<(PathBuf, Option<String>)> {
    let cache = client_cache_dir();
    let state = ClientCache::read(&client_cache_path(&cache, mc));
    if let Some(path) = state
        .active
        .as_ref()
        .and_then(|version| version.validated_path(&cache, mc))
    {
        return Some((path, None));
    }
    let fallback = state
        .previous
        .iter()
        .find_map(|version| version.validated_path(&cache, mc))
        .or_else(|| unversioned_client_jar(&cache, mc, Some(installed)))?;
    let warning = state.active.as_ref().map(|active| {
        let tag = if active.tag.is_empty() {
            "неизвестной версии".to_string()
        } else {
            active.tag.clone()
        };
        format!(
            "Внимание: JAR Collective {tag} повреждён или отсутствует — используется предыдущая версия. Нажми «Обновить Collective», чтобы скачать его заново."
        )
    });
    Some((fallback, warning))
}

pub async fn ensure_client_jar<F>(mc: &str, installed: &Path, report: F) -> Result<PathBuf, String>
where
    F: FnMut(&str) + Send,
{
    ensure_client_jar_with_progress(mc, installed, report, |_| {}).await
}

pub async fn ensure_client_jar_with_progress<F, P>(
    mc: &str,
    installed: &Path,
    mut report: F,
    on_progress: P,
) -> Result<PathBuf, String>
where
    F: FnMut(&str) + Send,
    P: FnMut(Option<f32>) + Send,
{
    if let Ok(dir) = std::env::var("COLLECTIVE_CLIENT_JARS") {
        if !dir.trim().is_empty() {
            let path = PathBuf::from(dir.trim()).join(format!("collective-{mc}.jar"));
            validate_client_jar(&path, mc)?;
            return Ok(dunce::canonicalize(&path).unwrap_or(path));
        }
    }
    // Validating cached JARs hashes ~26 MB files: blocking work.
    let (mc_owned, installed_owned) = (mc.to_string(), installed.to_path_buf());
    let cached =
        tokio::task::spawn_blocking(move || cached_client_jar(&mc_owned, &installed_owned))
            .await
            .map_err(|e| format!("Ошибка проверки JAR Collective: {e}"))?;
    if let Some((path, warning)) = cached {
        match warning {
            Some(warning) => report(&warning),
            None => report("Использую локальную версию Collective"),
        }
        return Ok(path);
    }
    update_client(mc, installed, report, on_progress).await
}

pub async fn update_client<F, P>(
    mc: &str,
    installed: &Path,
    mut report: F,
    mut on_progress: P,
) -> Result<PathBuf, String>
where
    F: FnMut(&str) + Send,
    P: FnMut(Option<f32>) + Send,
{
    report(&format!("Проверка версии Collective {mc}…"));
    let asset = fetch_latest_client_asset(&client_meta_http()?, mc).await?;
    let cache = client_cache_dir();
    let state_path = client_cache_path(&cache, mc);
    with_install_lock_async(&cache, || async {
        let state = ClientCache::read(&state_path);
        if let Some(path) = state
            .active
            .as_ref()
            .filter(|active| release_matches(active, &asset))
            .and_then(|active| active.validated_path(&cache, mc))
        {
            return Ok(path);
        }
        // No total timeout: slow links need longer than any fixed limit for a ~26 MB JAR; a
        // stalled transfer is still caught by `read_timeout`.
        let http = Client::builder()
            .connect_timeout(Duration::from_secs(20))
            .read_timeout(Duration::from_secs(60))
            .user_agent(concat!(
                "CollectiveRustLauncher/",
                env!("CARGO_PKG_VERSION")
            ))
            .build()
            .map_err(|e| format!("Ошибка HTTP-клиента загрузки: {e}"))?;
        let staged = cache.join(format!("client-{}.jar.part", unique_stamp()));
        let _guard = TempFileGuard::new(staged.clone());
        report(&format!("Скачивание {} ({})…", asset.name, asset.tag));
        fetch_file_with_progress(
            &http,
            &asset.url,
            &staged,
            "",
            &asset.sha256,
            |got, total| {
                on_progress(
                    total
                        .filter(|&total| total > 0)
                        .map(|total| (got as f64 / total as f64).min(1.0) as f32),
                );
            },
        )
        .await?;
        on_progress(None);
        activate_client_jar(&cache, mc, state, asset.tag, &staged, Some(installed))
    })
    .await
}

fn activate_client_jar(
    cache: &Path,
    mc: &str,
    mut state: ClientCache,
    tag: String,
    staged: &Path,
    installed: Option<&Path>,
) -> Result<PathBuf, String> {
    validate_client_jar(staged, mc)?;
    let version = ClientVersion {
        tag,
        sha256: hash_file(staged, true)?,
    };
    let dest = version.path(cache).expect("SHA-256 computed locally");
    if !verify_file_hashes(&dest, "", &version.sha256)? {
        fs::rename(staged, &dest)
            .map_err(|e| format!("Не удалось сохранить JAR Collective: {e}"))?;
    }

    let previous = state
        .active
        .take()
        .into_iter()
        .chain(state.previous.take())
        .find(|prior| prior.sha256 != version.sha256 && prior.validated_path(cache, mc).is_some());
    state.previous = if previous.is_some() {
        previous
    } else if let Some(local) = unversioned_client_jar(cache, mc, installed) {
        let sha256 = hash_file(&local, true)?;
        if sha256 == version.sha256 {
            None
        } else {
            let prior = ClientVersion {
                tag: read_tag_marker(&cache.join(format!("collective-{mc}.tag")))
                    .unwrap_or_default(),
                sha256,
            };
            let prior_path = prior.path(cache).expect("SHA-256 computed locally");
            if !verify_file_hashes(&prior_path, "", &prior.sha256)? {
                let backup = cache.join(format!("client-{}.bak", unique_stamp()));
                let _guard = TempFileGuard::new(backup.clone());
                fs::copy(&local, &backup)
                    .and_then(|_| fs::rename(&backup, &prior_path))
                    .map_err(|e| format!("Не удалось сохранить предыдущий JAR Collective: {e}"))?;
            }
            Some(prior)
        }
    } else {
        None
    };
    state.active = Some(version);
    state.save(&client_cache_path(cache, mc))?;
    Ok(dest)
}

pub async fn rollback_client(mc: &str) -> Result<(), String> {
    let cache = client_cache_dir();
    with_install_lock_async(&cache, || async { rollback_cached_client(&cache, mc) }).await
}

fn rollback_cached_client(cache: &Path, mc: &str) -> Result<(), String> {
    let path = client_cache_path(cache, mc);
    let mut state = ClientCache::read(&path);
    let previous = state
        .previous
        .as_ref()
        .ok_or("Предыдущая версия Collective недоступна")?;
    if previous.validated_path(cache, mc).is_none() {
        return Err("Предыдущая версия Collective повреждена".into());
    }
    std::mem::swap(&mut state.active, &mut state.previous);
    state.save(&path)
}

pub fn resolve_client_jar(mc: &str) -> Result<PathBuf, String> {
    let filename = format!("collective-{mc}.jar");
    let mut candidates: Vec<PathBuf> = Vec::new();

    if let Ok(dir) = std::env::var("COLLECTIVE_CLIENT_JARS") {
        let trimmed = dir.trim();
        if !trimmed.is_empty() {
            candidates.push(PathBuf::from(trimmed).join(&filename));
        }
    }

    if let Ok(exe) = std::env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            candidates.push(exe_dir.join("client-jars").join(&filename));
            if let Some(p1) = exe_dir.parent() {
                candidates.push(p1.join("client-jars").join(&filename));
                if let Some(p2) = p1.parent() {
                    candidates.push(p2.join("client-jars").join(&filename));
                }
            }
        }
    }

    candidates.push(PathBuf::from("client-jars").join(&filename));

    for cand in &candidates {
        if cand.is_file() {
            return Ok(dunce::canonicalize(cand).unwrap_or_else(|_| cand.clone()));
        }
    }

    Err(format!(
        "Не найден файл клиента {filename}. Положи папку client-jars рядом с бинарником лоадера."
    ))
}

pub fn maven_path(name: &str) -> Result<String, String> {
    let parts: Vec<&str> = name.split(':').collect();
    if parts.len() < 3 {
        return Err(format!("Некорректное имя Maven-библиотеки: {name}"));
    }
    let group = parts[0].replace('.', "/");
    let classifier = if parts.len() > 3 {
        format!("-{}", parts[3])
    } else {
        String::new()
    };
    Ok(format!(
        "{group}/{}/{}/{}-{}{classifier}.jar",
        parts[1], parts[2], parts[1], parts[2]
    ))
}

pub fn safe_path(root: &Path, rel: &str) -> Result<PathBuf, String> {
    let rel_path = Path::new(rel);
    if rel_path.is_absolute() {
        return Err(format!("Небезопасный путь: {rel}"));
    }
    let mut normalized = PathBuf::new();
    for comp in rel_path.components() {
        match comp {
            Component::Normal(p) => normalized.push(p),
            Component::CurDir => {}
            _ => return Err(format!("Небезопасный путь: {rel}")),
        }
    }
    Ok(root.join(normalized))
}

fn version_parts(value: &str) -> Vec<u32> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"\d+").expect("valid regex"));
    re.find_iter(value)
        .filter_map(|m| m.as_str().parse::<u32>().ok())
        .collect()
}

fn compare_versions(left: &str, right: &str) -> std::cmp::Ordering {
    let a = version_parts(left);
    let b = version_parts(right);
    let max_len = a.len().max(b.len());
    for i in 0..max_len {
        let av = a.get(i).copied().unwrap_or(0);
        let bv = b.get(i).copied().unwrap_or(0);
        match av.cmp(&bv) {
            std::cmp::Ordering::Equal => continue,
            ord => return ord,
        }
    }
    std::cmp::Ordering::Equal
}

pub fn allowed_with_arch(
    obj: &Value,
    system_version: &str,
    system_os: &str,
    arch_str: &str,
) -> bool {
    let Some(rules) = obj.get("rules").and_then(|v| v.as_array()) else {
        return true;
    };
    let mut yes = false;
    for rule in rules {
        let so = rule.get("os").and_then(|v| v.as_object());
        let name = so
            .and_then(|o| o.get("name"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if !name.is_empty() && name != system_os {
            continue;
        }
        let arch = so
            .and_then(|o| o.get("arch"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if !arch.is_empty() {
            let matched = Regex::new(arch)
                .map(|re| re.is_match(arch_str))
                .unwrap_or(false);
            if !matched {
                continue;
            }
        }
        if let Some(ver_pat) = so.and_then(|o| o.get("version")).and_then(|v| v.as_str()) {
            let matched = Regex::new(ver_pat)
                .map(|re| re.is_match(system_version))
                .unwrap_or(false);
            if !matched {
                continue;
            }
        }
        if let Some(range) = so
            .and_then(|o| o.get("versionRange"))
            .and_then(|v| v.as_object())
        {
            if let Some(min) = range.get("min").and_then(|v| v.as_str()) {
                if compare_versions(system_version, min) == std::cmp::Ordering::Less {
                    continue;
                }
            }
            if let Some(max) = range.get("max").and_then(|v| v.as_str()) {
                if compare_versions(system_version, max) == std::cmp::Ordering::Greater {
                    continue;
                }
            }
        }
        if let Some(features) = rule.get("features").and_then(|v| v.as_object()) {
            if features.values().any(|v| v.as_bool() == Some(true)) {
                continue;
            }
        }
        yes = rule.get("action").and_then(|v| v.as_str()) == Some("allow");
    }
    yes
}

pub fn allowed(obj: &Value, system_version: &str, system_os: &str) -> bool {
    allowed_with_arch(obj, system_version, system_os, current_arch())
}

/// Shared client for game files. There is deliberately no total `timeout`: it would cover the
/// whole body and abort large files (the ~26 MB client JAR) on slow links. Stalled transfers
/// are caught by `read_timeout`; small JSON API calls set a per-request timeout instead.
fn build_http() -> Result<Client, String> {
    Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(30))
        .user_agent("CollectiveRustLauncher/1.0")
        .build()
        .map_err(|e| format!("Ошибка HTTP-клиента: {e}"))
}

const JSON_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

async fn get_json(http: &Client, url: &str) -> Result<Value, String> {
    let resp = http
        .get(url)
        .timeout(JSON_REQUEST_TIMEOUT)
        .send()
        .await
        .map_err(|e| format!("Сетевая ошибка ({url}): {e}"))?;
    let status = resp.status().as_u16();
    if status != 200 {
        return Err(format!("HTTP {status}: {url}"));
    }
    resp.json::<Value>()
        .await
        .map_err(|e| format!("JSON ошибка ({url}): {e}"))
}

fn launch_metadata_is_valid(version: &Value, profile: &Value, mc: &str) -> bool {
    version["id"].as_str() == Some(mc)
        && version["downloads"]["client"]["url"].as_str().is_some()
        && version["downloads"]["client"]["sha1"].as_str().is_some()
        && version["assetIndex"]["url"].as_str().is_some()
        && version["assetIndex"]["sha1"].as_str().is_some()
        && version["libraries"].is_array()
        && profile["mainClass"]
            .as_str()
            .is_some_and(|name| !name.is_empty())
        && profile["libraries"].is_array()
}

/// Cached launch metadata is refreshed at most once per this interval so that upstream fixes to
/// a version JSON (library/asset changes for the same MC version) are eventually picked up.
const LAUNCH_METADATA_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

pub(crate) async fn load_launch_metadata(
    http: &Client,
    version_dir: &Path,
    target: &Target,
    prefer_cache: bool,
) -> Result<(Value, Value), String> {
    let cache = version_dir.join(format!("launch-metadata-{}.json", target.loader));
    let cache_fresh = fs::metadata(&cache)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age < LAUNCH_METADATA_MAX_AGE);
    if prefer_cache || cache_fresh {
        if let Ok(bytes) = fs::read(&cache) {
            if let Ok((version, profile)) = serde_json::from_slice::<(Value, Value)>(&bytes) {
                if launch_metadata_is_valid(&version, &profile, target.mc) {
                    return Ok((version, profile));
                }
            }
        }
    }

    let fetched = async {
        let manifest = get_json(
            http,
            "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json",
        )
        .await?;
        let version_url = manifest["versions"]
            .as_array()
            .and_then(|arr| arr.iter().find(|v| v["id"].as_str() == Some(target.mc)))
            .and_then(|v| v["url"].as_str())
            .ok_or("Версия Minecraft не найдена")?
            .to_string();
        let profile_url = format!(
            "https://meta.fabricmc.net/v2/versions/loader/{}/{}/profile/json",
            target.mc, target.loader
        );
        futures::try_join!(get_json(http, &version_url), get_json(http, &profile_url))
    }
    .await;
    let (version, profile) = match fetched {
        Ok(pair) => pair,
        Err(net_err) => {
            // Offline / upstream outage: a stale-but-valid cache is better than nothing.
            if let Ok(bytes) = fs::read(&cache) {
                if let Ok(pair) = serde_json::from_slice::<(Value, Value)>(&bytes) {
                    if launch_metadata_is_valid(&pair.0, &pair.1, target.mc) {
                        return Ok(pair);
                    }
                }
            }
            return Err(net_err);
        }
    };
    if !launch_metadata_is_valid(&version, &profile, target.mc) {
        return Err(format!(
            "Неполные метаданные запуска Minecraft {}",
            target.mc
        ));
    }

    fs::create_dir_all(version_dir)
        .map_err(|e| format!("Не удалось создать папку {}: {e}", version_dir.display()))?;
    let seq = FETCH_SEQ.fetch_add(1, Ordering::Relaxed);
    let temp = version_dir.join(format!(".launch-metadata-{}-{seq}.tmp", std::process::id()));
    let mut guard = TempFileGuard::new(temp.clone());
    let bytes = serde_json::to_vec(&(&version, &profile))
        .map_err(|e| format!("Не удалось сериализовать метаданные запуска: {e}"))?;
    fs::write(&temp, bytes).map_err(|e| format!("Не удалось записать метаданные запуска: {e}"))?;
    replace_file_atomic(&temp, &cache)
        .map_err(|e| format!("Не удалось сохранить метаданные запуска: {e}"))?;
    guard.disarm();
    Ok((version, profile))
}

fn hash_file(path: &Path, use_sha256: bool) -> Result<String, String> {
    let mut file =
        File::open(path).map_err(|e| format!("Не удалось открыть {}: {e}", path.display()))?;
    let mut buf = [0u8; 65536];
    if use_sha256 {
        let mut h = Sha256::new();
        loop {
            let n = file
                .read(&mut buf)
                .map_err(|e| format!("Ошибка чтения: {e}"))?;
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
        }
        Ok(hex::encode(h.finalize()))
    } else {
        let mut h = Sha1::new();
        loop {
            let n = file
                .read(&mut buf)
                .map_err(|e| format!("Ошибка чтения: {e}"))?;
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
        }
        Ok(hex::encode(h.finalize()))
    }
}

fn verify_file_hashes(path: &Path, sha1: &str, sha256: &str) -> Result<bool, String> {
    if !path.is_file() {
        return Ok(false);
    }
    if sha1.is_empty() && sha256.is_empty() {
        return Ok(false);
    }
    let ok1 = sha1.is_empty() || hash_file(path, false)? == sha1;
    let ok2 = sha256.is_empty() || hash_file(path, true)? == sha256;
    Ok(ok1 && ok2)
}

/// Async wrapper around [`verify_file_hashes`]: hashing large files must not block the async
/// worker threads (assets are fetched 16 at a time via `buffer_unordered`).
async fn verify_file_hashes_async(path: &Path, sha1: &str, sha256: &str) -> Result<bool, String> {
    let (path, sha1, sha256) = (path.to_path_buf(), sha1.to_string(), sha256.to_string());
    tokio::task::spawn_blocking(move || verify_file_hashes(&path, &sha1, &sha256))
        .await
        .map_err(|e| format!("Ошибка проверки контрольной суммы: {e}"))?
}

/// Returns which checksum (if any) the file fails, computed on the blocking pool.
async fn hash_mismatch_async(
    path: &Path,
    sha1: &str,
    sha256: &str,
) -> Result<Option<&'static str>, String> {
    let (path, sha1, sha256) = (path.to_path_buf(), sha1.to_string(), sha256.to_string());
    tokio::task::spawn_blocking(move || {
        if !sha1.is_empty() && hash_file(&path, false)? != sha1 {
            return Ok(Some("SHA-1"));
        }
        if !sha256.is_empty() && hash_file(&path, true)? != sha256 {
            return Ok(Some("SHA-256"));
        }
        Ok(None)
    })
    .await
    .map_err(|e| format!("Ошибка проверки контрольной суммы: {e}"))?
}

pub async fn fetch_file(
    http: &Client,
    url: &str,
    dest: &Path,
    sha1: &str,
    sha256: &str,
) -> Result<(), String> {
    fetch_file_checked(http, url, dest, sha1, sha256, None, |_, _| {}).await
}

/// Like [`fetch_file`], but with the expected size from the metadata (Mojang libraries and
/// assets provide one): an existing file of a different size is re-downloaded without hashing.
pub async fn fetch_file_sized(
    http: &Client,
    url: &str,
    dest: &Path,
    sha1: &str,
    sha256: &str,
    expected_size: Option<u64>,
) -> Result<(), String> {
    fetch_file_checked(http, url, dest, sha1, sha256, expected_size, |_, _| {}).await
}

pub async fn fetch_file_with_progress<P>(
    http: &Client,
    url: &str,
    dest: &Path,
    sha1: &str,
    sha256: &str,
    on_progress: P,
) -> Result<(), String>
where
    P: FnMut(u64, Option<u64>) + Send,
{
    fetch_file_checked(http, url, dest, sha1, sha256, None, on_progress).await
}

const DOWNLOAD_ATTEMPTS: u32 = 3;

/// Delay before retry number `attempt` (1-based): 0.5 s, 1 s, 2 s, …
fn retry_backoff(attempt: u32) -> Duration {
    Duration::from_millis(500u64.saturating_mul(1u64 << attempt.saturating_sub(1).min(10)))
}

/// HTTP statuses worth retrying: timeouts, rate limiting and server-side errors.
fn status_is_transient(status: u16) -> bool {
    matches!(status, 408 | 429) || (500..=599).contains(&status)
}

fn reqwest_error_is_transient(err: &reqwest::Error) -> bool {
    err.is_timeout() || err.is_connect() || err.is_request() || err.is_body()
}

enum DownloadError {
    /// Network hiccup, timeout, HTTP 429/5xx: worth another attempt.
    Transient(String),
    /// Anything else (4xx, local I/O errors): retrying would not help.
    Fatal(String),
}

async fn download_to_temp<P>(
    http: &Client,
    url: &str,
    temp: &Path,
    on_progress: &mut P,
) -> Result<(), DownloadError>
where
    P: FnMut(u64, Option<u64>) + Send,
{
    let mut resp = http.get(url).send().await.map_err(|e| {
        let msg = format!("Ошибка загрузки {url}: {e}");
        if reqwest_error_is_transient(&e) {
            DownloadError::Transient(msg)
        } else {
            DownloadError::Fatal(msg)
        }
    })?;
    let status = resp.status().as_u16();
    if status != 200 {
        let msg = format!("HTTP {status}: {url}");
        return Err(if status_is_transient(status) {
            DownloadError::Transient(msg)
        } else {
            DownloadError::Fatal(msg)
        });
    }
    let total = resp.content_length();
    let mut downloaded: u64 = 0;
    let mut last_tick = Instant::now();

    let mut out = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(temp)
        .map_err(|e| {
            DownloadError::Fatal(format!(
                "Ошибка создания временного файла {}: {e}",
                temp.display()
            ))
        })?;
    loop {
        let chunk = resp.chunk().await.map_err(|e| {
            let msg = format!("Ошибка чтения ответа {url}: {e}");
            if reqwest_error_is_transient(&e) {
                DownloadError::Transient(msg)
            } else {
                DownloadError::Fatal(msg)
            }
        })?;
        let Some(chunk) = chunk else {
            break;
        };
        out.write_all(&chunk)
            .map_err(|e| DownloadError::Fatal(format!("Ошибка записи {}: {e}", temp.display())))?;
        downloaded += chunk.len() as u64;
        if last_tick.elapsed() >= Duration::from_millis(120) {
            last_tick = Instant::now();
            on_progress(downloaded, total);
        }
    }
    out.flush().map_err(|e| {
        DownloadError::Fatal(format!("Ошибка сброса буфера {}: {e}", temp.display()))
    })?;
    on_progress(downloaded, total);
    Ok(())
}

async fn fetch_file_checked<P>(
    http: &Client,
    url: &str,
    dest: &Path,
    sha1: &str,
    sha256: &str,
    expected_size: Option<u64>,
    mut on_progress: P,
) -> Result<(), String>
where
    P: FnMut(u64, Option<u64>) + Send,
{
    if let Some(meta) = fs::metadata(dest).ok().filter(|m| m.is_file()) {
        // No checksum to verify against: an existing file is the best we can do (e.g. Fabric
        // intermediary/loader libraries ship without sha1). Re-downloading them every launch
        // wastes ~3 MB and time without adding any integrity guarantee.
        if sha1.is_empty() && sha256.is_empty() {
            return Ok(());
        }
        // A size mismatch already proves the file is stale/corrupt: skip hashing it.
        let size_ok = expected_size.is_none_or(|size| size == meta.len());
        if size_ok && verify_file_hashes_async(dest, sha1, sha256).await? {
            return Ok(());
        }
    }
    let parent = dest.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)
        .map_err(|e| format!("Не удалось создать папку {}: {e}", parent.display()))?;

    let fname = dest
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("download");
    let mut attempt = 0;
    let (temp, mut guard) = loop {
        attempt += 1;
        let seq = FETCH_SEQ.fetch_add(1, Ordering::Relaxed);
        let temp = parent.join(format!(".tmp-{fname}.{}.{seq}.part", std::process::id()));
        let guard = TempFileGuard::new(temp.clone());
        match download_to_temp(http, url, &temp, &mut on_progress).await {
            Ok(()) => break (temp, guard),
            Err(DownloadError::Transient(_)) if attempt < DOWNLOAD_ATTEMPTS => {
                drop(guard);
                tokio::time::sleep(retry_backoff(attempt)).await;
            }
            Err(DownloadError::Transient(msg)) => {
                return Err(format!("{msg} (попыток: {attempt})"));
            }
            Err(DownloadError::Fatal(msg)) => return Err(msg),
        }
    };

    // A checksum mismatch is not retried: the server keeps serving the same wrong bytes.
    if let Some(kind) = hash_mismatch_async(&temp, sha1, sha256).await? {
        return Err(format!("{kind} не совпал: {url}"));
    }

    match replace_file_atomic(&temp, dest) {
        Ok(()) => {
            guard.disarm();
            Ok(())
        }
        Err(err) => {
            if verify_file_hashes_async(dest, sha1, sha256)
                .await
                .unwrap_or(false)
            {
                Ok(())
            } else {
                Err(format!("Не удалось сохранить {}: {err}", dest.display()))
            }
        }
    }
}

/// Upper bound for `fabric.mod.json` inside a mod JAR; the real file is a few KiB.
pub const MAX_FABRIC_MOD_JSON_BYTES: u64 = 1024 * 1024;
const MAX_ASSET_INDEX_BYTES: u64 = 64 * 1024 * 1024;

pub fn fabric_mod_id(path: &Path) -> Option<String> {
    let file = File::open(path).ok()?;
    let mut archive = ZipArchive::new(file).ok()?;
    let entry = archive.by_name("fabric.mod.json").ok()?;
    if entry.size() > MAX_FABRIC_MOD_JSON_BYTES {
        return None;
    }
    let mut text = String::new();
    entry
        .take(MAX_FABRIC_MOD_JSON_BYTES)
        .read_to_string(&mut text)
        .ok()?;
    let val: Value = serde_json::from_str(&text).ok()?;
    val.get("id")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn fabric_mc_dep_matches(expr: &str, mc: &str) -> bool {
    let terms: Vec<&str> = expr.split_whitespace().collect();
    if terms.is_empty() {
        return false;
    }
    terms.into_iter().all(|term| {
        if let Some(ver) = term.strip_prefix(">=") {
            compare_versions(mc, ver) != std::cmp::Ordering::Less
        } else if let Some(ver) = term.strip_prefix("<=") {
            compare_versions(mc, ver) != std::cmp::Ordering::Greater
        } else if let Some(ver) = term.strip_prefix('>') {
            compare_versions(mc, ver) == std::cmp::Ordering::Greater
        } else if let Some(ver) = term.strip_prefix('<') {
            compare_versions(mc, ver) == std::cmp::Ordering::Less
        } else if let Some(ver) = term.strip_prefix('~') {
            let mc_parts = version_parts(mc);
            let ver_parts = version_parts(ver);
            let same_major = mc_parts.first() == ver_parts.first();
            let same_minor = ver_parts.len() < 2 || mc_parts.get(1) == ver_parts.get(1);
            same_major && same_minor && compare_versions(mc, ver) != std::cmp::Ordering::Less
        } else if let Some(ver) = term.strip_prefix('=') {
            mc == ver
        } else {
            mc == term
        }
    })
}

pub fn validate_client_jar(src: &Path, mc: &str) -> Result<(), String> {
    if !src.is_file() {
        return Err(format!("Нет файла клиента: {}", src.display()));
    }
    let file =
        File::open(src).map_err(|e| format!("Не удалось открыть клиент {}: {e}", src.display()))?;
    let mut archive =
        ZipArchive::new(file).map_err(|e| format!("Некорректный JAR клиента: {e}"))?;
    let entry = archive
        .by_name("fabric.mod.json")
        .map_err(|_| "В JAR нет fabric.mod.json".to_string())?;
    if entry.size() > MAX_FABRIC_MOD_JSON_BYTES {
        return Err("fabric.mod.json подозрительно велик".to_string());
    }
    let mut text = String::new();
    entry
        .take(MAX_FABRIC_MOD_JSON_BYTES)
        .read_to_string(&mut text)
        .map_err(|e| format!("Ошибка чтения fabric.mod.json: {e}"))?;
    let meta: Value =
        serde_json::from_str(&text).map_err(|e| format!("Некорректный fabric.mod.json: {e}"))?;
    if meta["id"].as_str() != Some("collective") {
        return Err("Выбран не Collective Client".to_string());
    }
    let dep_val = &meta["depends"]["minecraft"];
    let dep_matches = match dep_val {
        Value::String(dep) => fabric_mc_dep_matches(dep, mc),
        Value::Array(arr) => arr
            .iter()
            .filter_map(|v| v.as_str())
            .any(|dep| fabric_mc_dep_matches(dep, mc)),
        _ => false,
    };
    if !dep_matches {
        return Err(format!("JAR для Minecraft {dep_val}, требуется {mc}"));
    }
    Ok(())
}

fn copy_client(src: &Path, dest: &Path, mc: &str, already_running: bool) -> Result<(), String> {
    validate_client_jar(src, mc)?;
    if dest.is_file() {
        if let (Ok(h1), Ok(h2)) = (hash_file(src, true), hash_file(dest, true)) {
            if h1 == h2 {
                return Ok(());
            }
        }
    }
    if already_running {
        return Err("Закрой Minecraft в этом профиле, чтобы сменить версию Collective".into());
    }
    let staged = dest.with_extension(format!("{}.part", unique_stamp()));
    let _guard = TempFileGuard::new(staged.clone());
    fs::copy(src, &staged)
        .and_then(|_| fs::rename(&staged, dest))
        .map_err(|err| format!("Не удалось скопировать клиент: {err}"))
}

fn collect_args(arr: Option<&Vec<Value>>, sys_ver: &str, sys_os: &str) -> Vec<String> {
    let mut out = Vec::new();
    let Some(items) = arr else {
        return out;
    };
    for item in items {
        if let Some(s) = item.as_str() {
            out.push(s.to_string());
        } else if item.is_object() {
            if !allowed(item, sys_ver, sys_os) {
                continue;
            }
            if let Some(val) = item.get("value") {
                if let Some(s) = val.as_str() {
                    out.push(s.to_string());
                } else if let Some(a) = val.as_array() {
                    for x in a {
                        if let Some(s) = x.as_str() {
                            out.push(s.to_string());
                        }
                    }
                }
            }
        }
    }
    out
}

fn quote_arg(value: &str) -> String {
    let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

pub async fn run_game<F, G>(cfg: LaunchConfig<'_>, log: F, on_game_started: G) -> Result<(), String>
where
    F: FnMut(&str) + Send,
    G: FnMut() + Send,
{
    run_game_with_progress(cfg, log, on_game_started, |_| {}).await
}

/// Validates a server-provided name used as a single file name component (e.g. Mojang's
/// `assetIndex.id`, which becomes `assets/indexes/<id>.json`).
pub(crate) fn is_safe_file_component(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'+'))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ArgPassing {
    /// Arguments go straight to `CreateProcessW`/`execve`.
    Direct,
    /// Arguments are written to a `@argfile` read by the Java launcher.
    ArgFile,
}

/// Safety margin below the 32767-character Windows command line limit.
const WINDOWS_CMDLINE_LIMIT: usize = 30_000;

/// Approximate length (UTF-16 units) of the Windows command line built by `std::process::Command`.
fn windows_command_line_len(program: &str, args: &[String]) -> usize {
    std::iter::once(program)
        .chain(args.iter().map(String::as_str))
        .map(|arg| {
            let escapes = arg.chars().filter(|&c| c == '"' || c == '\\').count();
            arg.encode_utf16().count() + escapes + 3
        })
        .sum()
}

/// Windows: the Java launcher reads `@argfile` in the ANSI code page, so a UTF-8 file breaks
/// non-ASCII (e.g. Cyrillic user name) paths. Prefer passing arguments directly; use the
/// argfile only when the command line would be too long and the arguments are pure ASCII.
/// A long non-ASCII command line is still passed directly (best effort).
fn choose_windows_arg_passing(program: &str, args: &[String]) -> ArgPassing {
    if windows_command_line_len(program, args) < WINDOWS_CMDLINE_LIMIT {
        ArgPassing::Direct
    } else if args.iter().all(|a| a.is_ascii()) {
        ArgPassing::ArgFile
    } else {
        ArgPassing::Direct
    }
}

/// Path suitable for Java and for display: absolute, symlinks resolved, and on Windows without
/// the `\\?\` verbatim prefix that `fs::canonicalize` adds.
fn java_visible_path(path: &Path) -> PathBuf {
    dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Files shared by all profiles of an install root (libraries, assets, version JARs/metadata).
struct SharedGameFiles {
    version: Value,
    profile: Value,
    cp_order: Vec<String>,
    cp_map: HashMap<String, PathBuf>,
    asset_index_id: String,
}

/// Downloads/verifies everything under `resources_root`. The caller must hold the install lock
/// of `resources_root` so that concurrent launches never write the same shared files.
async fn prepare_shared_files<F, P>(
    http: &Client,
    resources_root: &Path,
    target: &Target,
    log: &mut F,
    on_progress: &mut P,
) -> Result<SharedGameFiles, String>
where
    F: FnMut(&str) + Send,
    P: FnMut(Option<f32>) + Send,
{
    let libs_dir = resources_root.join("libraries");
    let assets_dir = resources_root.join("assets");

    log(&format!("Получение метаданных Minecraft {}", target.mc));
    let version_dir = resources_root.join("versions").join(target.mc);
    // `false`: honour the 24 h refresh; an offline launch still falls back to a stale cache.
    let (version, profile) = load_launch_metadata(http, &version_dir, target, false).await?;
    let game_jar = version_dir.join(format!("{}.jar", target.mc));
    let client_dl = &version["downloads"]["client"];
    let client_dl_url = client_dl["url"]
        .as_str()
        .ok_or("Нет URL клиента Minecraft")?;
    let client_dl_sha1 = client_dl["sha1"].as_str().unwrap_or("");
    fetch_file_sized(
        http,
        client_dl_url,
        &game_jar,
        client_dl_sha1,
        "",
        client_dl["size"].as_u64(),
    )
    .await?;

    log("Загрузка библиотек");
    let sys_os = current_os();
    let sys_ver = os_version();
    let mut cp_order: Vec<String> = Vec::new();
    let mut cp_map: HashMap<String, PathBuf> = HashMap::new();

    let all_libs = version["libraries"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(profile["libraries"].as_array().into_iter().flatten());

    for lib in all_libs {
        if !allowed(lib, sys_ver, sys_os) {
            continue;
        }
        let name = lib["name"].as_str().unwrap_or("");
        if name.is_empty() {
            continue;
        }
        let art = lib.get("downloads").and_then(|d| d.get("artifact"));
        let path_rel = art
            .and_then(|a| a.get("path"))
            .and_then(|v| v.as_str())
            .map(|s| Ok(s.to_string()))
            .unwrap_or_else(|| maven_path(name))?;
        let url = art
            .and_then(|a| a.get("url"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| {
                let base = lib["url"].as_str().unwrap_or("");
                format!("{base}{path_rel}")
            });
        if !url.starts_with("https://") {
            return Err(format!("Нет HTTPS-адреса библиотеки: {name}"));
        }
        let sha1 = art
            .and_then(|a| a.get("sha1"))
            .and_then(|v| v.as_str())
            .or_else(|| lib["sha1"].as_str())
            .unwrap_or("");
        let size = art
            .and_then(|a| a.get("size"))
            .and_then(|v| v.as_u64())
            .or_else(|| lib["size"].as_u64());
        let dest = safe_path(&libs_dir, &path_rel)?;
        fetch_file_sized(http, &url, &dest, sha1, "", size).await?;

        let parts: Vec<&str> = name.split(':').collect();
        let key = if parts.len() >= 2 {
            format!(
                "{}:{}:{}",
                parts[0],
                parts[1],
                parts.get(3..).unwrap_or(&[]).join(":")
            )
        } else {
            name.to_string()
        };
        if !cp_map.contains_key(&key) {
            cp_order.push(key.clone());
        }
        cp_map.insert(key, dest);
    }
    cp_order.push("minecraft-client".to_string());
    cp_map.insert("minecraft-client".to_string(), game_jar);

    let ai = &version["assetIndex"];
    let aid = ai["id"].as_str().unwrap_or("").to_string();
    if !is_safe_file_component(&aid) {
        return Err(format!("Некорректный идентификатор assetIndex: {aid:?}"));
    }
    let index_path = assets_dir.join("indexes").join(format!("{aid}.json"));
    let ai_url = ai["url"].as_str().ok_or("Нет URL assetIndex")?;
    let ai_sha1 = ai["sha1"].as_str().unwrap_or("");
    fetch_file_sized(http, ai_url, &index_path, ai_sha1, "", ai["size"].as_u64()).await?;

    let index_size = fs::metadata(&index_path)
        .map_err(|e| format!("Не удалось проверить assetIndex: {e}"))?
        .len();
    if index_size > MAX_ASSET_INDEX_BYTES {
        return Err("assetIndex слишком велик".to_string());
    }
    let index_text = fs::read_to_string(&index_path)
        .map_err(|e| format!("Не удалось прочитать assetIndex: {e}"))?;
    let index_json: Value = serde_json::from_str(&index_text)
        .map_err(|e| format!("Некорректный assetIndex JSON: {e}"))?;
    let objects: &Map<String, Value> = index_json["objects"]
        .as_object()
        .ok_or("В assetIndex нет objects")?;

    let sha1_hex_re = Regex::new(r"^[0-9a-f]{40}$").expect("valid regex");
    let mut unique_hashes: BTreeMap<String, Option<u64>> = BTreeMap::new();
    for val in objects.values() {
        let h = val["hash"].as_str().unwrap_or("");
        if !sha1_hex_re.is_match(h) {
            return Err(format!("Некорректный хэш ресурса: {h}"));
        }
        unique_hashes.insert(h.to_string(), val["size"].as_u64());
    }

    let total_assets = unique_hashes.len();
    log(&format!("Загрузка ресурсов: {total_assets}"));
    let done = Arc::new(AtomicUsize::new(0));
    let mut tasks = stream::iter(unique_hashes.into_iter().map(|(h, size)| {
        let http = http.clone();
        let assets_dir = assets_dir.clone();
        let done = done.clone();
        async move {
            let prefix = &h[..2];
            let url = format!("https://resources.download.minecraft.net/{prefix}/{h}");
            let dest = assets_dir.join("objects").join(prefix).join(&h);
            fetch_file_sized(&http, &url, &dest, &h, "", size).await?;
            let n = done.fetch_add(1, Ordering::Relaxed) + 1;
            Ok::<usize, String>(n)
        }
    }))
    .buffer_unordered(16);

    while let Some(res) = tasks.next().await {
        let n = res?;
        if n % 100 == 0 || n == total_assets {
            let frac = if total_assets > 0 {
                Some((n as f32 / total_assets as f32).clamp(0.0, 1.0))
            } else {
                None
            };
            on_progress(frac);
            let pct = frac.map(|f| (f * 100.0).round() as u32).unwrap_or(100);
            log(&format!("Ресурсы: {n}/{total_assets} ({pct}%)"));
        }
    }
    on_progress(None);

    Ok(SharedGameFiles {
        version,
        profile,
        cp_order,
        cp_map,
        asset_index_id: aid,
    })
}

async fn sync_shared_before_launch_async(
    shared_root: &Path,
    game_dir: &Path,
) -> Result<(), String> {
    let (shared_root, game_dir) = (shared_root.to_path_buf(), game_dir.to_path_buf());
    tokio::task::spawn_blocking(move || sync_shared_before_launch(&shared_root, &game_dir))
        .await
        .map_err(|e| format!("Ошибка синхронизации общих настроек: {e}"))
}

async fn sync_shared_after_exit_async(shared_root: &Path, game_dir: &Path) -> Result<(), String> {
    let (shared_root, game_dir) = (shared_root.to_path_buf(), game_dir.to_path_buf());
    tokio::task::spawn_blocking(move || sync_shared_after_exit(&shared_root, &game_dir))
        .await
        .map_err(|e| format!("Ошибка синхронизации общих настроек: {e}"))
}

pub async fn run_game_with_progress<F, G, P>(
    cfg: LaunchConfig<'_>,
    mut log: F,
    mut on_game_started: G,
    mut on_progress: P,
) -> Result<(), String>
where
    F: FnMut(&str) + Send,
    G: FnMut() + Send,
    P: FnMut(Option<f32>) + Send,
{
    static USER_RE: OnceLock<Regex> = OnceLock::new();
    let user_re = USER_RE.get_or_init(|| Regex::new(r"^[A-Za-z0-9_]{3,16}$").expect("valid regex"));
    if !user_re.is_match(cfg.user) {
        return Err("Имя игрока: 3–16 латинских букв, цифр или _".to_string());
    }
    // `java -version` blocks for up to 5 s.
    let java_probe = cfg.java_path.to_path_buf();
    let major = tokio::task::spawn_blocking(move || java_major(&java_probe))
        .await
        .map_err(|e| format!("Ошибка проверки Java: {e}"))?
        .ok_or_else(|| format!("Java не запускается: {}", cfg.java_path.display()))?;
    if major < cfg.target.java {
        return Err(format!(
            "Нужна Java {} или новее, найдена {major}",
            cfg.target.java
        ));
    }

    validate_client_jar(cfg.client_jar, cfg.target.mc)?;

    let target = cfg.target;
    let root = cfg.root;
    let resources_root = cfg.resources_root;
    let user = cfg.user;
    let java_path = cfg.java_path;
    let client_jar = cfg.client_jar;
    let ram_mb = cfg.ram_mb;
    let gc_preset = cfg.gc_preset;
    let extra_jvm_args = split_cli_args(cfg.extra_jvm_args)?;
    let win_width = cfg.win_width;
    let win_height = cfg.win_height;
    let sync_shared = cfg.sync_shared;

    let game_dir = root.join(target.mc);
    let libs_dir = resources_root.join("libraries");
    let assets_dir = resources_root.join("assets");
    let mods_dir = game_dir.join("mods");
    let log_path = cfg.log_path;
    // Compare lock keys (canonical paths), not raw paths: `/x` and `/x/.` are the same lock and
    // the async install lock is not reentrant.
    let shared_is_root = same_lock_root(resources_root, root)?;

    // Lock order is always: profile (`root`) first, then `resources_root`.
    // The profile lock is held for all game-dir work up to spawning Java. The shared
    // `resources_root` lock is held only while shared files (libraries/assets/versions and the
    // shared/ settings folder) are written, so different profiles do not serialize on it.
    // RunningGameGuard acquires a shared lock so multiple Minecraft windows can run concurrently
    // while avoiding overwriting in-use natives/JARs when another window of `mc` is active.
    let (mut child, arg_file_guard, running_guard) = with_install_lock_async(root, || async {
        let (running_guard, already_running) = RunningGameGuard::acquire_shared(root, target.mc)?;

        fs::create_dir_all(&mods_dir)
            .map_err(|e| format!("Не удалось создать папку модов: {e}"))?;
        if !already_running {
            if let Ok(entries) = fs::read_dir(&game_dir) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.is_file() {
                        if let Some(name) = p.file_name().and_then(|s| s.to_str()) {
                            if name.starts_with("launch-") && name.ends_with(".args") {
                                let _ = fs::remove_file(&p);
                            }
                        }
                    }
                }
            }
        }

        let managed = managed_files();
        let reserved = managed_ids();
        if let Ok(entries) = fs::read_dir(&mods_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if !p.is_file() {
                    continue;
                }
                let filename = p
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_string();
                if !filename.to_lowercase().ends_with(".jar") {
                    continue;
                }
                let lower = filename.to_lowercase();
                let id = fabric_mod_id(&p).map(|s| s.to_lowercase());
                if let Some(&managed_id) = managed.get(lower.as_str()) {
                    if filename != lower || !managed_file_allows_id(&lower, id.as_deref()) {
                        return Err(format!(
                        "{filename} конфликтует со встроенным модом {managed_id}; перемести файл вручную"
                    ));
                    }
                } else if let Some(ref found_id) = id {
                    if reserved.contains(found_id.as_str()) {
                        return Err(format!(
                        "{filename} дублирует встроенный мод {found_id}; удали этот JAR вручную"
                    ));
                    }
                }
            }
        }

        let http = build_http()?;
        let (http_ref, game_dir_ref) = (&http, &game_dir);
        let (log_ref, progress_ref) = (&mut log, &mut on_progress);
        let shared_phase = move || async move {
            let files =
                prepare_shared_files(http_ref, resources_root, target, log_ref, progress_ref)
                    .await?;
            // shared/ lives in the install root, so it is shared by all profiles and versions.
            if sync_shared {
                sync_shared_before_launch_async(resources_root, game_dir_ref).await?;
            }
            Ok::<_, String>(files)
        };
        let SharedGameFiles {
            version,
            profile,
            cp_order,
            cp_map,
            asset_index_id: aid,
        } = if shared_is_root {
            shared_phase().await?
        } else {
            with_install_lock_async(resources_root, shared_phase).await?
        };

        let sys_os = current_os();
        let sys_ver = os_version();

        // Modern (LWJGL 3.3+) version JSONs ship natives as classifier libraries that are already
        // on the classpath; LWJGL extracts them itself into `-Dorg.lwjgl.system.SharedLibraryExtractPath`.
        // The directory just has to exist.
        let natives_dir = game_dir.join("natives");
        fs::create_dir_all(&natives_dir).map_err(|e| format!("Не удалось создать natives: {e}"))?;

        log("Установка Fabric API и Baritone");
        let api_enc = target.api.replace('+', "%2B");
        let api_url = format!(
        "https://maven.fabricmc.net/net/fabricmc/fabric-api/fabric-api/{api_enc}/fabric-api-{api_enc}.jar"
    );
        fetch_file(
            &http,
            &api_url,
            &mods_dir.join("fabric-api.jar"),
            "",
            target.api_hash,
        )
        .await?;
        fetch_file(
            &http,
            target.baritone,
            &mods_dir.join("baritone.jar"),
            "",
            target.bar_hash,
        )
        .await?;
        copy_client(
            client_jar,
            &mods_dir.join("collective.jar"),
            target.mc,
            already_running,
        )?;

        let computed_uuid = java_name_uuid(&format!("OfflinePlayer:{user}"));

        let sep = if cfg!(windows) { ";" } else { ":" };
        let cp_joined = cp_order
            .iter()
            .filter_map(|k| cp_map.get(k))
            .map(|p| java_visible_path(p).to_string_lossy().to_string())
            .collect::<Vec<_>>()
            .join(sep);

        let abs_game = java_visible_path(&game_dir);
        let abs_assets = java_visible_path(&assets_dir);
        let abs_natives = java_visible_path(&natives_dir);
        let abs_libs = java_visible_path(&libs_dir);

        let mut replacements: BTreeMap<&str, String> = BTreeMap::new();
        replacements.insert("auth_player_name", user.to_string());
        replacements.insert(
            "version_name",
            format!("fabric-loader-{}-{}", target.loader, target.mc),
        );
        replacements.insert("game_directory", abs_game.to_string_lossy().to_string());
        replacements.insert("assets_root", abs_assets.to_string_lossy().to_string());
        replacements.insert("assets_index_name", aid.clone());
        replacements.insert("auth_uuid", computed_uuid);
        replacements.insert("auth_access_token", "0".to_string());
        replacements.insert("user_type", "legacy".to_string());
        replacements.insert("version_type", "release".to_string());
        replacements.insert(
            "natives_directory",
            abs_natives.to_string_lossy().to_string(),
        );
        replacements.insert("launcher_name", "CollectiveLauncher".to_string());
        replacements.insert("launcher_version", "1.0".to_string());
        replacements.insert("classpath", cp_joined);
        replacements.insert("classpath_separator", sep.to_string());
        replacements.insert("library_directory", abs_libs.to_string_lossy().to_string());
        replacements.insert("user_properties", "{}".to_string());
        replacements.insert("auth_xuid", "0".to_string());
        replacements.insert("clientid", String::new());

        let expand = |s: &str| -> Result<String, String> {
            let mut v = s.to_string();
            for (k, x) in &replacements {
                v = v.replace(&format!("${{{k}}}"), x);
            }
            if v.contains("${") {
                return Err(format!("Неизвестный параметр запуска: {v}"));
            }
            Ok(v)
        };

        let defaults = collect_args(
            version["arguments"]["default-user-jvm"].as_array(),
            sys_ver,
            sys_os,
        );
        let mut argv: Vec<String> = Vec::new();
        let clamped_ram = ram_mb.clamp(1024, 65536);
        argv.push(format!("-Xmx{clamped_ram}M"));
        let preset_flags = gc_preset_flags(gc_preset);
        for flag in preset_flags {
            argv.push((*flag).to_string());
        }
        for flag in extra_jvm_args {
            if !flag.starts_with("-Xmx") {
                argv.push(flag);
            }
        }
        for a in defaults {
            // The launcher owns -Xmx/-Xms (user RAM slider); Mojang's 26.x defaults also pin
            // -Xms2G + AlwaysPreTouch and a GC, which must not override the user's GC preset.
            let owned_by_launcher = a.starts_with("-Xmx")
                || a.starts_with("-Xms")
                || a == "-XX:+AlwaysPreTouch"
                || (!preset_flags.is_empty() && a.starts_with("-XX:+Use") && a.ends_with("GC"));
            if owned_by_launcher {
                continue;
            }
            let expanded = expand(&a)?;
            if !expanded.starts_with("-Xmx") {
                argv.push(expanded);
            }
        }
        for a in collect_args(version["arguments"]["jvm"].as_array(), sys_ver, sys_os) {
            argv.push(expand(&a)?);
        }
        for a in collect_args(profile["arguments"]["jvm"].as_array(), sys_ver, sys_os) {
            argv.push(expand(&a)?);
        }
        let main_class = profile["mainClass"]
            .as_str()
            .ok_or("В профиле Fabric нет mainClass")?;
        argv.push(main_class.to_string());
        for a in collect_args(version["arguments"]["game"].as_array(), sys_ver, sys_os) {
            argv.push(expand(&a)?);
        }
        for a in collect_args(profile["arguments"]["game"].as_array(), sys_ver, sys_os) {
            argv.push(expand(&a)?);
        }
        if let (Some(w), Some(h)) = (
            win_width.filter(|&x| x >= 320),
            win_height.filter(|&y| y >= 240),
        ) {
            argv.push("--width".to_string());
            argv.push(w.to_string());
            argv.push("--height".to_string());
            argv.push(h.to_string());
        }

        log(&format!("Запуск Minecraft; журнал: {}", log_path.display()));
        let passing = if cfg!(windows) {
            choose_windows_arg_passing(&java_path.to_string_lossy(), &argv)
        } else {
            ArgPassing::ArgFile
        };

        let log_dir = log_path.parent().ok_or("Некорректный путь журнала")?;
        fs::create_dir_all(log_dir)
            .map_err(|e| format!("Не удалось создать папку журналов: {e}"))?;

        let mut child_cmd = Command::new(java_path);
        let arg_file_guard = match passing {
            ArgPassing::Direct => {
                child_cmd.args(&argv);
                None
            }
            ArgPassing::ArgFile => {
                let arg_seq = FETCH_SEQ.fetch_add(1, Ordering::Relaxed);
                let arg_file =
                    game_dir.join(format!("launch-{}-{arg_seq}.args", std::process::id()));
                let mut file = {
                    let mut opts = OpenOptions::new();
                    opts.create_new(true).write(true);
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::OpenOptionsExt;
                        opts.mode(0o600);
                    }
                    opts.open(&arg_file)
                        .map_err(|e| format!("Не удалось создать файл аргументов: {e}"))?
                };
                let guard = TempFileGuard::new(arg_file.clone());
                let arg_content: String =
                    argv.iter().map(|a| format!("{}\n", quote_arg(a))).collect();
                file.write_all(arg_content.as_bytes())
                    .map_err(|e| format!("Ошибка записи аргументов: {e}"))?;
                drop(file);
                child_cmd.arg(format!("@{}", java_visible_path(&arg_file).display()));
                Some(guard)
            }
        };

        let log_out = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(log_path)
            .map_err(|e| format!("Не удалось открыть журнал Minecraft: {e}"))?;
        let log_err = log_out
            .try_clone()
            .map_err(|e| format!("Не удалось клонировать дескриптор лога: {e}"))?;

        child_cmd
            .current_dir(&game_dir)
            .stdout(Stdio::from(log_out))
            .stderr(Stdio::from(log_err));
        let child = no_window(&mut child_cmd)
            .spawn()
            .map_err(|e| format!("Не удалось запустить Java: {e}"))?;

        Ok((child, arg_file_guard, running_guard))
    })
    .await?;

    on_game_started();
    let status = tokio::task::spawn_blocking(move || {
        let _arg_file_guard = arg_file_guard;
        child.wait()
    })
    .await
    .map_err(|e| format!("Ошибка ожидания процесса: {e}"))?
    .map_err(|e| format!("Ошибка процесса Minecraft: {e}"))?;
    drop(running_guard);
    if sync_shared {
        // Same lock order as the launch: profile, then the shared install root.
        with_install_lock_async(root, || async {
            if shared_is_root {
                sync_shared_after_exit_async(resources_root, &game_dir).await
            } else {
                with_install_lock_async(resources_root, || {
                    sync_shared_after_exit_async(resources_root, &game_dir)
                })
                .await
            }
        })
        .await?;
    }

    if !status.success() {
        let code = status.code().unwrap_or(-1);
        let tail = read_log_tail(log_path, 25);
        return if tail.is_empty() {
            Err(format!(
                "Minecraft завершился с ошибкой (код {code}). Журнал: {}",
                log_path.display()
            ))
        } else {
            Err(format!(
                "Minecraft завершился с ошибкой (код {code}).\n\nПоследние строки журнала:\n{tail}"
            ))
        };
    }

    log("Minecraft завершился: код 0");
    Ok(())
}

/// Exact equivalent of Java's `UUID.nameUUIDFromBytes(input.getBytes(UTF_8)).toString().replace("-", "")`.
pub fn java_name_uuid(input: &str) -> String {
    let mut digest = md5_compute(input.as_bytes());
    digest[6] = (digest[6] & 0x0f) | 0x30;
    digest[8] = (digest[8] & 0x3f) | 0x80;
    hex::encode(digest)
}

fn md5_compute(data: &[u8]) -> [u8; 16] {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
        0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
        0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
        0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
        0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
        0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
        0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
        0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];
    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());

    let (mut a0, mut b0, mut c0, mut d0) =
        (0x67452301u32, 0xefcdab89u32, 0x98badcfeu32, 0x10325476u32);
    for chunk in msg.as_chunks::<64>().0 {
        let mut m = [0u32; 16];
        for (i, w) in m.iter_mut().enumerate() {
            *w = u32::from_le_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap());
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let temp = d;
            d = c;
            c = b;
            let sum = a.wrapping_add(f).wrapping_add(K[i]).wrapping_add(m[g]);
            b = b.wrapping_add(sum.rotate_left(S[i]));
            a = temp;
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }
    let mut out = [0u8; 16];
    out[0..4].copy_from_slice(&a0.to_le_bytes());
    out[4..8].copy_from_slice(&b0.to_le_bytes());
    out[8..12].copy_from_slice(&c0.to_le_bytes());
    out[12..16].copy_from_slice(&d0.to_le_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::write::SimpleFileOptions;

    #[test]
    fn client_release_activation_without_remote_checksum_and_rollback() {
        let cache = std::env::temp_dir().join(format!("collective-client-{}", unique_stamp()));
        fs::create_dir(&cache).unwrap();
        let _cleanup = RemoveDir(cache.clone());
        let mc = "1.21.11";
        let state_path = client_cache_path(&cache, mc);
        let stage = cache.join("download.part");
        let write_jar = |version| {
            let mut jar = zip::ZipWriter::new(File::create(&stage).unwrap());
            jar.start_file("fabric.mod.json", SimpleFileOptions::default())
                .unwrap();
            let metadata = serde_json::json!({"id":"collective", "version": version, "depends":{"minecraft": mc}});
            jar.write_all(metadata.to_string().as_bytes()).unwrap();
            jar.finish().unwrap();
        };

        write_jar("one");
        let first = activate_client_jar(
            &cache,
            mc,
            ClientCache::default(),
            "v1".into(),
            &stage,
            None,
        )
        .unwrap();
        let second_asset = ReleaseClientAsset {
            tag: "v2".into(),
            name: "collective.jar".into(),
            url: String::new(),
            sha256: String::new(),
        };
        let state = ClientCache::read(&state_path);
        assert!(!release_matches(
            state.active.as_ref().unwrap(),
            &second_asset
        ));

        write_jar("two");
        let second =
            activate_client_jar(&cache, mc, state, second_asset.tag, &stage, None).unwrap();
        assert_ne!(first, second);
        assert!(first.is_file() && second.is_file());

        fs::write(&stage, b"failed download").unwrap();
        assert!(activate_client_jar(
            &cache,
            mc,
            ClientCache::read(&state_path),
            "v3".into(),
            &stage,
            None
        )
        .is_err());
        assert_eq!(ClientCache::read(&state_path).active.unwrap().tag, "v2");

        rollback_cached_client(&cache, mc).unwrap();
        let state = ClientCache::read(&state_path);
        assert_eq!(
            state.active.unwrap().validated_path(&cache, mc),
            Some(first)
        );
        assert_eq!(
            state.previous.unwrap().validated_path(&cache, mc),
            Some(second)
        );
    }

    #[test]
    fn game_logs_are_unique_and_legacy_log_remains_readable() {
        let dir = std::env::temp_dir().join(format!("collective-logs-{}", unique_stamp()));
        fs::create_dir(&dir).unwrap();
        let _cleanup = RemoveDir(dir.clone());
        let legacy = dir.join("game.log");
        fs::write(&legacy, "legacy").unwrap();
        assert_eq!(latest_game_log(&dir), legacy);

        let first = new_game_log(&dir);
        let second = new_game_log(&dir);
        fs::create_dir(first.parent().unwrap()).unwrap();
        fs::write(&first, "first").unwrap();
        fs::write(&second, "second").unwrap();
        assert_ne!(first, second);
        assert_eq!(latest_game_log(&dir), second);
        assert_eq!(read_log_tail(&first, 1).trim(), "first");
    }

    #[test]
    fn game_logs_are_rotated_to_last_twenty() {
        let names: Vec<PathBuf> = (0..25)
            .rev()
            .map(|i| PathBuf::from(format!("{i:020}.log")))
            .collect();
        let pruned = logs_to_prune(names, 20);
        // 25 existing + 1 new -> delete the 6 oldest.
        assert_eq!(pruned.len(), 6);
        assert_eq!(pruned[0], PathBuf::from(format!("{:020}.log", 0)));
        assert_eq!(pruned[5], PathBuf::from(format!("{:020}.log", 5)));
        assert!(logs_to_prune(vec![PathBuf::from("a.log")], 20).is_empty());
        assert!(logs_to_prune(Vec::new(), 20).is_empty());

        let dir = std::env::temp_dir().join(format!("collective-logrot-{}", unique_stamp()));
        let _cleanup = RemoveDir(dir.clone());
        let logs = dir.join("launcher-logs");
        fs::create_dir_all(&logs).unwrap();
        for _ in 0..22 {
            fs::write(new_game_log(&dir), "x").unwrap();
        }
        fs::write(logs.join("notes.txt"), "keep").unwrap();
        let next = new_game_log(&dir);
        let count = fs::read_dir(&logs)
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|ext| ext == "log"))
            .count();
        assert_eq!(count, MAX_GAME_LOGS - 1);
        assert!(logs.join("notes.txt").is_file());
        fs::write(&next, "new").unwrap();
        assert_eq!(latest_game_log(&dir), next);
    }

    #[test]
    fn file_component_validation() {
        assert!(is_safe_file_component("19"));
        assert!(is_safe_file_component("1.21"));
        assert!(is_safe_file_component("pre-1.6_x+y"));
        assert!(!is_safe_file_component(""));
        assert!(!is_safe_file_component(".."));
        assert!(!is_safe_file_component(".hidden"));
        assert!(!is_safe_file_component("../../evil"));
        assert!(!is_safe_file_component("a/b"));
        assert!(!is_safe_file_component("a\\b"));
        assert!(!is_safe_file_component("C:x"));
        assert!(!is_safe_file_component(&"a".repeat(129)));
    }

    #[test]
    fn windows_arg_passing_decision() {
        let short = vec!["-Xmx4096M".to_string(), "-Dfoo=C:\\Users\\Иван".to_string()];
        assert_eq!(
            choose_windows_arg_passing("java.exe", &short),
            ArgPassing::Direct
        );

        let long_ascii = vec!["x".repeat(WINDOWS_CMDLINE_LIMIT)];
        assert_eq!(
            choose_windows_arg_passing("java.exe", &long_ascii),
            ArgPassing::ArgFile
        );

        let mut long_unicode = long_ascii.clone();
        long_unicode.push("C:\\Users\\Иван".to_string());
        assert_eq!(
            choose_windows_arg_passing("java.exe", &long_unicode),
            ArgPassing::Direct
        );

        // Quotes/backslashes are escaped and count towards the limit.
        let len = windows_command_line_len("j", &["a\"\\".to_string()]);
        assert_eq!(len, (1 + 3) + (3 + 2 + 3));
    }

    #[test]
    fn legacy_client_update_decision() {
        assert!(!legacy_update_needed(Some("v2"), "v2", Some(false)));
        assert!(!legacy_update_needed(None, "v2", Some(true)));
        assert!(legacy_update_needed(None, "v2", Some(false)));
        assert!(legacy_update_needed(Some("v1"), "v2", None));
        assert!(!legacy_update_needed(None, "v2", None));
    }

    #[test]
    fn download_retry_policy() {
        assert_eq!(retry_backoff(1), Duration::from_millis(500));
        assert_eq!(retry_backoff(2), Duration::from_millis(1000));
        assert_eq!(retry_backoff(3), Duration::from_millis(2000));
        for status in [408, 429, 500, 502, 503, 504] {
            assert!(status_is_transient(status), "{status}");
        }
        for status in [301, 400, 403, 404] {
            assert!(!status_is_transient(status), "{status}");
        }
    }

    #[test]
    fn fetch_retries_transient_errors_but_not_hash_mismatch() {
        use std::io::BufRead;
        use std::net::TcpListener;
        use std::sync::atomic::AtomicUsize;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_srv = hits.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                let _ = reader.read_line(&mut line);
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" {
                        break;
                    }
                }
                let n = hits_srv.fetch_add(1, Ordering::SeqCst);
                let mut stream = stream;
                let resp = if line.contains("/flaky") && n == 0 {
                    "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
                } else {
                    "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello"
                        .to_string()
                };
                let _ = stream.write_all(resp.as_bytes());
            }
        });

        let dir = std::env::temp_dir().join(format!("collective-retry-{}", unique_stamp()));
        fs::create_dir_all(&dir).unwrap();
        let _cleanup = RemoveDir(dir.clone());
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let http = build_http().unwrap();
        let hello_sha1 = "aaf4c61ddcc5e8a2dabede0f3b482cd9aea9434d";

        let dest = dir.join("flaky.bin");
        rt.block_on(fetch_file(
            &http,
            &format!("http://{addr}/flaky"),
            &dest,
            hello_sha1,
            "",
        ))
        .unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"hello");
        assert_eq!(hits.load(Ordering::SeqCst), 2);

        // Existing file with the wrong size is replaced without hashing.
        fs::write(&dest, b"stale-and-longer").unwrap();
        rt.block_on(fetch_file_sized(
            &http,
            &format!("http://{addr}/ok"),
            &dest,
            hello_sha1,
            "",
            Some(5),
        ))
        .unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"hello");

        let before = hits.load(Ordering::SeqCst);
        let bad = dir.join("bad.bin");
        let err = rt
            .block_on(fetch_file(
                &http,
                &format!("http://{addr}/ok"),
                &bad,
                &"0".repeat(40),
                "",
            ))
            .unwrap_err();
        assert!(err.contains("SHA-1"), "{err}");
        assert_eq!(hits.load(Ordering::SeqCst), before + 1);
        assert!(!bad.exists());
    }

    struct RemoveDir(PathBuf);

    impl Drop for RemoveDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}
