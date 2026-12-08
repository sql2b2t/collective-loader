use crate::config::{find_target, managed_file_allows_id, managed_files, managed_ids};
use crate::launcher::{fabric_mod_id, fetch_file, pack_sync_state};
use crate::lock::{with_install_lock, with_install_lock_async, RunningGameGuard};
use regex::Regex;
use reqwest::Client;
use serde_json::Value;
use sha2::{Digest, Sha512};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

static STAGING_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ContentKind {
    Mod,
    Shader,
    ResourcePack,
}

impl ContentKind {
    pub fn folder_name(self) -> &'static str {
        match self {
            Self::Mod => "mods",
            Self::Shader => "shaderpacks",
            Self::ResourcePack => "resourcepacks",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Mod => "Моды",
            Self::Shader => "Шейдеры",
            Self::ResourcePack => "Ресурспаки",
        }
    }

    pub fn install_button(self) -> &'static str {
        match self {
            Self::Mod => "Установить мод",
            Self::Shader => "Установить шейдер",
            Self::ResourcePack => "Установить пак",
        }
    }
}

#[derive(Clone, Debug)]
pub struct ModEntry {
    pub id: String,
    pub title: String,
    pub description: String,
    pub icon_url: String,
    pub downloads: u64,
}

#[derive(Clone, Debug)]
pub struct InstalledMod {
    pub filename: String,
    pub path: PathBuf,
    pub name: String,
    pub version: String,
    pub icon_entry: Option<String>,
    pub enabled: bool,
    pub managed: bool,
}

#[derive(Clone, Debug)]
pub struct PlannedFile {
    pub name: String,
    pub url: String,
    pub sha512: String,
    pub title: String,
}

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(path: PathBuf) -> Self {
        Self { path }
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn modrinth_http() -> Result<Client, String> {
    Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(40))
        .user_agent("collective-local-launcher/1.0 (Modrinth client)")
        .build()
        .map_err(|e| format!("Ошибка HTTP-клиента Modrinth: {e}"))
}

/// Client for CDN downloads: no overall timeout (large mods on slow links would otherwise be
/// cut mid-transfer), only a read/idle timeout.
fn modrinth_download_http() -> Result<Client, String> {
    Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(60))
        .user_agent("collective-local-launcher/1.0 (Modrinth client)")
        .build()
        .map_err(|e| format!("Ошибка HTTP-клиента Modrinth: {e}"))
}

fn builtin_ids() -> HashSet<&'static str> {
    HashSet::from(["P7dR8mSH", "Ha28R6CL"])
}

fn id_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Za-z0-9]{8}$").expect("valid regex"))
}

fn sha512_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[0-9a-fA-F]{128}$").expect("valid regex"))
}

async fn get_json(http: &Client, path: &str) -> Result<Value, String> {
    let url = format!("https://api.modrinth.com/v2{path}");
    let resp = http
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("Modrinth сетевая ошибка: {e}"))?;
    let status = resp.status().as_u16();
    if status != 200 {
        return Err(format!("Modrinth HTTP {status}"));
    }
    resp.json::<Value>()
        .await
        .map_err(|e| format!("Modrinth JSON ошибка: {e}"))
}

pub fn search_facets(kind: ContentKind, mc: &str) -> String {
    match kind {
        ContentKind::Mod => {
            format!("[[\"project_type:mod\"],[\"categories:fabric\"],[\"versions:{mc}\"]]")
        }
        ContentKind::Shader => format!("[[\"project_type:shader\"],[\"versions:{mc}\"]]"),
        ContentKind::ResourcePack => {
            format!("[[\"project_type:resourcepack\"],[\"versions:{mc}\"]]")
        }
    }
}

pub async fn search(query: &str, mc: &str, offset: usize) -> Result<Vec<ModEntry>, String> {
    search_content(ContentKind::Mod, query, mc, offset).await
}

pub const SEARCH_PAGE_LIMIT: usize = 40;

/// One page of Modrinth search results. `entries` may be shorter than the raw page (server-only
/// mods are dropped), so paging must use `next_offset`/`has_more`, not `entries.len()`.
#[derive(Clone, Debug)]
pub struct ContentSearchPage {
    pub entries: Vec<ModEntry>,
    /// Total number of hits reported by Modrinth for this query.
    pub total_hits: usize,
    /// Offset to request the next page with (`offset` + raw hits returned by the API).
    pub next_offset: usize,
    /// Whether Modrinth reports more hits after `next_offset`.
    pub has_more: bool,
}

pub async fn search_content(
    kind: ContentKind,
    query: &str,
    mc: &str,
    offset: usize,
) -> Result<Vec<ModEntry>, String> {
    Ok(search_content_page(kind, query, mc, offset).await?.entries)
}

pub async fn search_content_page(
    kind: ContentKind,
    query: &str,
    mc: &str,
    offset: usize,
) -> Result<ContentSearchPage, String> {
    if find_target(mc).is_none() {
        return Err(format!("Неподдерживаемая версия Minecraft: {mc}"));
    }
    let http = modrinth_http()?;
    let facets = search_facets(kind, mc);
    let path = format!(
        "/search?query={}&facets={}&limit={SEARCH_PAGE_LIMIT}&offset={offset}",
        urlencoding::encode(query),
        urlencoding::encode(&facets)
    );
    let obj = get_json(&http, &path).await?;
    parse_search_page(kind, &obj, offset)
}

fn parse_search_page(
    kind: ContentKind,
    obj: &Value,
    offset: usize,
) -> Result<ContentSearchPage, String> {
    let hits = obj["hits"]
        .as_array()
        .ok_or("Modrinth: некорректный ответ поиска")?;
    let next_offset = offset + hits.len();
    let total_hits = obj["total_hits"]
        .as_u64()
        .map(|n| n as usize)
        .unwrap_or(next_offset);
    let entries = hits
        .iter()
        .filter(|item| {
            kind != ContentKind::Mod || item["client_side"].as_str() != Some("unsupported")
        })
        .map(|item| ModEntry {
            id: item["project_id"].as_str().unwrap_or("").to_string(),
            title: item["title"].as_str().unwrap_or("").to_string(),
            description: item["description"].as_str().unwrap_or("").to_string(),
            icon_url: item["icon_url"].as_str().unwrap_or("").to_string(),
            downloads: item["downloads"].as_u64().unwrap_or(0),
        })
        .collect();
    Ok(ContentSearchPage {
        entries,
        total_hits,
        next_offset,
        has_more: !hits.is_empty() && next_offset < total_hits,
    })
}

fn sha512_file(path: &Path) -> Result<String, String> {
    let mut file =
        File::open(path).map_err(|e| format!("Не удалось открыть {}: {e}", path.display()))?;
    let mut hasher = Sha512::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("Ошибка чтения {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

/// Hash a (possibly large) file on the blocking pool so tokio workers are not stalled.
async fn sha512_file_async(path: PathBuf) -> Result<String, String> {
    tokio::task::spawn_blocking(move || sha512_file(&path))
        .await
        .map_err(|e| format!("Ошибка задачи хеширования: {e}"))?
}

/// Resolve transitive required dependencies using an abstract version-metadata fetcher,
/// enforcing version_id consistency across all dependency edges while avoiding cycles.
#[cfg_attr(not(test), allow(dead_code))] // kept as public API; used by tests
pub async fn resolve_dependencies_with<F, Fut, R>(
    root_project: &str,
    mc: &str,
    fetch_version: F,
    report: R,
) -> Result<Vec<PlannedFile>, String>
where
    F: FnMut(String, Option<String>) -> Fut,
    Fut: std::future::Future<Output = Result<Value, String>>,
    R: FnMut(&str),
{
    Ok(
        resolve_dependencies_with_projects(root_project, mc, fetch_version, report)
            .await?
            .into_iter()
            .map(|(_, file)| file)
            .collect(),
    )
}

/// Same as [`resolve_dependencies_with`], but each planned file is paired with the Modrinth
/// project ID it belongs to. The root project (if not built in) is always the first entry.
async fn resolve_dependencies_with_projects<F, Fut, R>(
    root_project: &str,
    mc: &str,
    mut fetch_version: F,
    mut report: R,
) -> Result<Vec<(String, PlannedFile)>, String>
where
    F: FnMut(String, Option<String>) -> Fut,
    Fut: std::future::Future<Output = Result<Value, String>>,
    R: FnMut(&str),
{
    let builtin = builtin_ids();
    let managed = managed_files();
    let mut planned: Vec<(String, PlannedFile)> = Vec::new();
    let mut planned_map: HashMap<String, PlannedFile> = HashMap::new();
    let mut resolved_versions: HashMap<String, String> = HashMap::new();
    let mut stack: Vec<(String, Option<String>)> = vec![(root_project.to_string(), None)];

    while let Some((id, version_id)) = stack.pop() {
        if builtin.contains(id.as_str()) {
            continue;
        }
        if !id_re().is_match(&id) {
            return Err("Некорректный ID зависимости".to_string());
        }

        if let Some(existing_vid) = resolved_versions.get(&id) {
            if let Some(ref req_vid) = version_id {
                if existing_vid != req_vid {
                    return Err(format!(
                        "Конфликт версий зависимости {id}: требуются {existing_vid} и {req_vid}"
                    ));
                }
            }
            continue;
        }

        let ver = fetch_version(id.clone(), version_id.clone()).await?;
        let actual_vid = ver["id"].as_str().unwrap_or("").to_string();
        let ver_pid = ver["project_id"].as_str().unwrap_or("");
        let has_mc = ver["game_versions"]
            .as_array()
            .map(|a| a.iter().any(|x| x.as_str() == Some(mc)))
            .unwrap_or(false);
        let has_fabric = ver["loaders"]
            .as_array()
            .map(|a| a.iter().any(|x| x.as_str() == Some("fabric")))
            .unwrap_or(false);
        if ver_pid != id
            || !has_mc
            || !has_fabric
            || version_id.as_ref().is_some_and(|v| v != &actual_vid)
        {
            return Err(format!("Зависимость {id} несовместима с {mc} / Fabric"));
        }

        if actual_vid.is_empty() {
            return Err(format!("У версии зависимости {id} отсутствует ID"));
        }
        resolved_versions.insert(id.clone(), actual_vid);

        if let Some(deps) = ver["dependencies"].as_array() {
            for dep in deps {
                match dep["dependency_type"].as_str() {
                    Some("disables") | Some("incompatible") => {
                        if let Some(name) = dep["project_id"].as_str() {
                            report(&format!("Внимание: {id} несовместим с проектом {name}"));
                        }
                        continue;
                    }
                    _ => {}
                }
                if dep["dependency_type"].as_str() == Some("required") {
                    let dep_pid = dep["project_id"].as_str().unwrap_or("").trim();
                    let dep_vid = dep["version_id"].as_str().unwrap_or("").trim();
                    if dep_pid.is_empty() && dep_vid.is_empty() {
                        return Err("Для зависимости мода не указан проект; установи её вручную"
                            .to_string());
                    }
                    let resolved = if !dep_pid.is_empty() {
                        dep_pid.to_string()
                    } else {
                        let vinfo = fetch_version(String::new(), Some(dep_vid.to_string())).await?;
                        vinfo["project_id"].as_str().unwrap_or("").to_string()
                    };
                    let next_vid = if dep_vid.is_empty() {
                        None
                    } else {
                        Some(dep_vid.to_string())
                    };
                    stack.push((resolved, next_vid));
                }
            }
        }

        let files = ver["files"].as_array().ok_or("У мода нет файлов")?;
        let chosen = files
            .iter()
            .find(|f| f["primary"].as_bool() == Some(true))
            .or_else(|| files.first())
            .ok_or("У мода нет файла")?;

        let filename = chosen["filename"].as_str().unwrap_or("").to_string();
        let sha = chosen["hashes"]["sha512"]
            .as_str()
            .unwrap_or("")
            .to_string();
        let url = chosen["url"].as_str().unwrap_or("").to_string();
        let title = ver["name"].as_str().unwrap_or(&filename).to_string();

        let single_component =
            Path::new(&filename).file_name().and_then(|s| s.to_str()) == Some(filename.as_str());
        if !filename.to_lowercase().ends_with(".jar")
            || !single_component
            || filename.contains('\\')
            || !sha512_re().is_match(&sha)
            || !url.starts_with("https://")
        {
            return Err("Некорректный файл мода".to_string());
        }

        let lower_name = filename.to_lowercase();
        if managed.contains_key(lower_name.as_str()) {
            return Err(format!("Файл конфликтует со сборкой: {filename}"));
        }

        let sha_lower = sha.to_lowercase();
        if let Some(existing) = planned_map.get(&lower_name) {
            if existing.sha512 != sha_lower {
                return Err(format!("Конфликт имён модов: {filename}"));
            }
        } else {
            let pf = PlannedFile {
                name: filename,
                url,
                sha512: sha_lower,
                title,
            };
            planned_map.insert(lower_name, pf.clone());
            planned.push((id.clone(), pf));
        }
    }

    Ok(planned)
}

pub async fn install_content<F>(
    kind: ContentKind,
    project: &str,
    mc: &str,
    root: &Path,
    mut report: F,
) -> Result<(), String>
where
    F: FnMut(&str) + Send,
{
    if kind == ContentKind::Mod {
        return install(project, mc, root, report).await;
    }
    if find_target(mc).is_none() {
        return Err(format!("Неподдерживаемая версия Minecraft: {mc}"));
    }
    if !id_re().is_match(project) {
        return Err("Некорректный ID проекта Modrinth".to_string());
    }

    let http = modrinth_http()?;
    let loaders = pack_loaders(kind);
    let loaders_raw = serde_json::to_string(loaders).unwrap_or_default();
    let gvs_raw = format!("[\"{mc}\"]");
    let filtered = get_json(
        &http,
        &format!(
            "/project/{}/version?game_versions={}&loaders={}",
            urlencoding::encode(project),
            urlencoding::encode(&gvs_raw),
            urlencoding::encode(&loaders_raw)
        ),
    )
    .await?;
    let versions = filtered.as_array().cloned().unwrap_or_default();
    let chosen = choose_pack_version(kind, &versions, mc).ok_or_else(|| match kind {
        ContentKind::Shader => {
            format!("Нет версии шейдера для Minecraft {mc} (Iris / ванильные шейдеры)")
        }
        _ => format!("Нет версии ресурспака для Minecraft {mc}"),
    })?;

    let files = chosen["files"]
        .as_array()
        .ok_or("У версии отсутствуют файлы")?;
    let primary = files
        .iter()
        .find(|f| f["primary"].as_bool() == Some(true))
        .or_else(|| files.first())
        .ok_or("У версии отсутствуют файлы")?;

    let raw_name = primary["filename"].as_str().ok_or("Нет имени файла")?;
    let filename = pack_file_name(raw_name)?;
    let url = primary["url"].as_str().ok_or("Нет URL файла")?;
    if !url.starts_with("https://") {
        return Err(format!("Недопустимый URL: {url}"));
    }
    let sha512 = primary["hashes"]["sha512"]
        .as_str()
        .filter(|s| sha512_re().is_match(s))
        .ok_or_else(|| format!("Нет SHA-512 для {filename}"))?
        .to_lowercase();
    let title = chosen["name"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or(&filename)
        .to_string();

    let target_dir = root.join(mc).join(kind.folder_name());
    let http = modrinth_download_http()?;
    with_install_lock_async(root, || async {
        fs::create_dir_all(&target_dir)
            .map_err(|e| format!("Не удалось создать папку {}: {e}", target_dir.display()))?;
        let dest = target_dir.join(&filename);
        let dest_hash = if dest.is_file() {
            sha512_file_async(dest.clone()).await.ok()
        } else {
            None
        };
        if dest_hash.as_deref() == Some(sha512.as_str()) {
            report("Файл уже установлен");
            return Ok(());
        }
        if dest.exists() {
            return Err(format!(
                "Файл {filename} уже существует и отличается; удали или переименуй вручную"
            ));
        }

        let seq = STAGING_SEQ.fetch_add(1, Ordering::Relaxed);
        let staging_dir = target_dir.join(format!(".modrinth-pack-{}-{seq}", std::process::id()));
        fs::create_dir_all(&staging_dir)
            .map_err(|e| format!("Не удалось создать временную папку: {e}"))?;
        let _staging_guard = TempDirGuard::new(staging_dir.clone());

        report(&format!("Загрузка: {title}"));
        let staged = staging_dir.join(&filename);
        fetch_file(&http, url, &staged, "", "").await?;
        let actual = sha512_file_async(staged.clone()).await?;
        if actual != sha512 {
            return Err(format!("Контрольная сумма не совпала: {filename}"));
        }
        if dest.exists() {
            return Err(format!("Файл {filename} уже существует"));
        }
        fs::rename(&staged, &dest)
            .map_err(|e| format!("Не удалось переместить {filename}: {e}"))?;
        // The user (re)installed this pack explicitly: lift any earlier "deleted here" marker so the
        // shared<->profile sync does not keep skipping it forever.
        let _ =
            fs::remove_file(pack_sync_state(&root.join(mc), kind.folder_name()).join(&filename));
        report(&format!("Установлено: {title}"));
        Ok(())
    })
    .await
}

/// Modrinth loaders accepted for non-mod content. Shaders must work with Iris (Fabric) or be
/// vanilla core shaders; resource packs use the plain "minecraft" loader.
fn pack_loaders(kind: ContentKind) -> &'static [&'static str] {
    match kind {
        ContentKind::Shader => &["iris", "vanilla"],
        ContentKind::ResourcePack => &["minecraft"],
        ContentKind::Mod => &["fabric"],
    }
}

/// Pick the newest release (else newest of any channel) that really targets `mc` and a loader
/// accepted for `kind`. Never falls back to a version for another game version.
fn choose_pack_version<'a>(
    kind: ContentKind,
    versions: &'a [Value],
    mc: &str,
) -> Option<&'a Value> {
    let accepted = pack_loaders(kind);
    let compatible = |v: &&Value| {
        let has_mc = v["game_versions"]
            .as_array()
            .is_some_and(|a| a.iter().any(|x| x.as_str() == Some(mc)));
        let has_loader = v["loaders"].as_array().is_some_and(|a| {
            a.iter()
                .any(|x| x.as_str().is_some_and(|l| accepted.contains(&l)))
        });
        has_mc && has_loader
    };
    versions
        .iter()
        .filter(compatible)
        .find(|v| v["version_type"].as_str() == Some("release"))
        .or_else(|| versions.iter().find(compatible))
}

/// Validate a shader/resource pack file name: a single path component ending in `.zip`
/// (otherwise the pack would be invisible in the installed list).
fn pack_file_name(raw_name: &str) -> Result<String, String> {
    let filename = Path::new(raw_name)
        .file_name()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('.') && !s.contains('/') && !s.contains('\\'))
        .ok_or_else(|| format!("Некорректное имя файла: {raw_name}"))?;
    if !filename.to_ascii_lowercase().ends_with(".zip") || filename.len() <= ".zip".len() {
        return Err(format!(
            "Файл {filename} не является .zip-архивом; такой пак не поддерживается"
        ));
    }
    Ok(filename.to_string())
}

#[derive(Clone, Debug)]
pub struct ModUpdate {
    pub root: PathBuf,
    pub mc: String,
    pub item: InstalledMod,
    pub current_version: String,
    pub available_version: String,
    current_hash: String,
    project: String,
    version: Value,
}

fn newer_mod_version<'a>(versions: &'a [Value], current: &Value) -> Option<&'a Value> {
    let newer = versions
        .iter()
        .take_while(|version| version["id"] != current["id"]);
    let published = current["date_published"].as_str()?;
    let newer = newer.filter(|version| {
        version["date_published"]
            .as_str()
            .is_some_and(|date| date > published)
    });
    if let Some(release) = newer
        .clone()
        .find(|version| version["version_type"] == "release")
    {
        return Some(release);
    }
    let channel = current["version_type"].as_str()?;
    newer
        .into_iter()
        .find(|version| version["version_type"] == channel)
}

pub async fn check_mod_update(
    root: PathBuf,
    mc: String,
    item: InstalledMod,
) -> Result<Option<ModUpdate>, String> {
    if item.managed
        || item.path != root.join(&mc).join("mods").join(&item.filename)
        || !fs::symlink_metadata(&item.path).is_ok_and(|metadata| metadata.is_file())
    {
        return Err("Не удалось определить установленный мод".into());
    }
    let path = item.path.clone();
    let current_hash = tokio::task::spawn_blocking(move || sha512_file(&path))
        .await
        .map_err(|err| err.to_string())??;
    let http = modrinth_http()?;
    let current = get_json(
        &http,
        &format!("/version_file/{current_hash}?algorithm=sha512"),
    )
    .await
    .map_err(|err| {
        if err == "Modrinth HTTP 404" {
            "Этот файл мода не найден на Modrinth".into()
        } else {
            err
        }
    })?;
    let project = current["project_id"]
        .as_str()
        .filter(|id| id_re().is_match(id))
        .ok_or("Modrinth не вернул проект установленного мода")?;
    let versions = compatible_mod_versions(&http, project, &mc).await?;
    let versions = versions
        .as_array()
        .ok_or("Modrinth не вернул список версий")?;
    let Some(version) = newer_mod_version(versions, &current) else {
        return Ok(None);
    };
    Ok(Some(ModUpdate {
        root,
        mc,
        item,
        current_version: current["version_number"]
            .as_str()
            .unwrap_or("Текущая")
            .into(),
        available_version: version["version_number"].as_str().unwrap_or("Новая").into(),
        current_hash,
        project: project.into(),
        version: version.clone(),
    }))
}

async fn post_json(http: &Client, path: &str, body: &Value) -> Result<Value, String> {
    let url = format!("https://api.modrinth.com/v2{path}");
    let resp = http
        .post(&url)
        .json(body)
        .send()
        .await
        .map_err(|e| format!("Modrinth сетевая ошибка: {e}"))?;
    let status = resp.status().as_u16();
    if status != 200 {
        return Err(format!("Modrinth HTTP {status}"));
    }
    resp.json::<Value>()
        .await
        .map_err(|e| format!("Modrinth JSON ошибка: {e}"))
}

#[derive(Debug, PartialEq, Eq)]
enum BatchDecision {
    /// No compatible newer version under the check_mod_update rules.
    UpToDate,
    /// The latest version returned by the batch endpoint is the update to offer.
    Update,
    /// The latest version is a pre-release; a newer *release* may exist in between, so the full
    /// compatible version list is needed to apply the same rules as `newer_mod_version`.
    NeedFullList,
}

/// Apply `newer_mod_version`'s rules (no downgrades, prefer releases, never switch a release
/// install to a pre-release) to the single "latest" version from `/version_files/update`.
fn batch_update_decision(current: &Value, latest: Option<&Value>) -> BatchDecision {
    let Some(latest) = latest.filter(|v| v.is_object()) else {
        return BatchDecision::UpToDate;
    };
    if latest["id"].as_str().is_none()
        || latest["id"] == current["id"]
        || latest["project_id"] != current["project_id"]
    {
        return BatchDecision::UpToDate;
    }
    let (Some(published), Some(latest_published)) = (
        current["date_published"].as_str(),
        latest["date_published"].as_str(),
    ) else {
        return BatchDecision::UpToDate;
    };
    if latest_published <= published {
        return BatchDecision::UpToDate;
    }
    if latest["version_type"] == "release" {
        BatchDecision::Update
    } else {
        BatchDecision::NeedFullList
    }
}

/// Check updates for many installed mods with two Modrinth requests
/// (`POST /version_files` + `POST /version_files/update`) instead of one round-trip per mod.
/// Returns one `(index into items, update)` pair per input item, in input order. Managed /
/// reserved / unknown / non-Modrinth files yield `None`. Pre-release edge cases fall back to the
/// per-project version list, exactly like [`check_mod_update`].
pub async fn check_mod_updates_batch(
    items: &[InstalledMod],
    mc: &str,
    root: &Path,
) -> Result<Vec<(usize, Option<ModUpdate>)>, String> {
    if find_target(mc).is_none() {
        return Err(format!("Неподдерживаемая версия Minecraft: {mc}"));
    }
    let mods_dir = root.join(mc).join("mods");
    let candidates: Vec<(usize, PathBuf)> = items
        .iter()
        .enumerate()
        .filter(|(_, item)| !item.managed && item.path == mods_dir.join(&item.filename))
        .map(|(idx, item)| (idx, item.path.clone()))
        .collect();
    let hashed = tokio::task::spawn_blocking(move || {
        let reserved = managed_ids();
        candidates
            .into_iter()
            .filter_map(|(idx, path)| {
                if !fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()) {
                    return None;
                }
                if fabric_mod_id(&path)
                    .is_some_and(|id| reserved.contains(id.to_ascii_lowercase().as_str()))
                {
                    return None;
                }
                sha512_file(&path).ok().map(|hash| (idx, hash))
            })
            .collect::<HashMap<usize, String>>()
    })
    .await
    .map_err(|e| format!("Ошибка задачи хеширования: {e}"))?;

    let mut out: Vec<(usize, Option<ModUpdate>)> = Vec::with_capacity(items.len());
    if hashed.is_empty() {
        out.extend((0..items.len()).map(|idx| (idx, None)));
        return Ok(out);
    }
    let mut hashes: Vec<&String> = hashed.values().collect();
    hashes.sort();
    hashes.dedup();

    let http = modrinth_http()?;
    let current_map = post_json(
        &http,
        "/version_files",
        &serde_json::json!({ "hashes": hashes, "algorithm": "sha512" }),
    )
    .await?;
    let latest_map = post_json(
        &http,
        "/version_files/update",
        &serde_json::json!({
            "hashes": hashes,
            "algorithm": "sha512",
            "loaders": ["fabric"],
            "game_versions": [mc],
        }),
    )
    .await?;

    for (idx, item) in items.iter().enumerate() {
        let Some(hash) = hashed.get(&idx) else {
            out.push((idx, None));
            continue;
        };
        let current = &current_map[hash.as_str()];
        let Some(project) = current["project_id"]
            .as_str()
            .filter(|id| id_re().is_match(id))
        else {
            out.push((idx, None));
            continue;
        };
        let version = match batch_update_decision(current, latest_map.get(hash.as_str())) {
            BatchDecision::UpToDate => None,
            BatchDecision::Update => Some(latest_map[hash.as_str()].clone()),
            BatchDecision::NeedFullList => compatible_mod_versions(&http, project, mc)
                .await
                .ok()
                .and_then(|list| {
                    list.as_array()
                        .and_then(|versions| newer_mod_version(versions, current))
                        .cloned()
                }),
        };
        let update = version.map(|version| ModUpdate {
            root: root.to_path_buf(),
            mc: mc.to_string(),
            item: item.clone(),
            current_version: current["version_number"]
                .as_str()
                .unwrap_or("Текущая")
                .into(),
            available_version: version["version_number"].as_str().unwrap_or("Новая").into(),
            current_hash: hash.clone(),
            project: project.into(),
            version,
        });
        out.push((idx, update));
    }
    Ok(out)
}

pub async fn apply_mod_update<F>(update: &ModUpdate, report: F) -> Result<(), String>
where
    F: FnMut(&str) + Send,
{
    install_mod(
        &update.project,
        &update.mc,
        &update.root,
        Some(update),
        report,
    )
    .await
}

async fn compatible_mod_versions(http: &Client, project: &str, mc: &str) -> Result<Value, String> {
    let loaders = urlencoding::encode("[\"fabric\"]");
    let gvs_raw = format!("[\"{mc}\"]");
    let gvs = urlencoding::encode(&gvs_raw);
    get_json(
        http,
        &format!(
            "/project/{}/version?loaders={loaders}&game_versions={gvs}",
            urlencoding::encode(project)
        ),
    )
    .await
}

pub async fn install<F>(project: &str, mc: &str, root: &Path, report: F) -> Result<(), String>
where
    F: FnMut(&str) + Send,
{
    install_mod(project, mc, root, None, report).await
}

async fn install_mod<F>(
    project: &str,
    mc: &str,
    root: &Path,
    update: Option<&ModUpdate>,
    mut report: F,
) -> Result<(), String>
where
    F: FnMut(&str) + Send,
{
    if find_target(mc).is_none() {
        return Err(format!("Неподдерживаемая версия Minecraft: {mc}"));
    }
    if !id_re().is_match(project) {
        return Err("Некорректный ID проекта Modrinth".to_string());
    }
    if builtin_ids().contains(project) {
        report("Эта зависимость уже входит в сборку");
        return Ok(());
    }

    let http = modrinth_http()?;
    let planned = resolve_dependencies_with_projects(
        project,
        mc,
        |id, version_id| {
            let http = http.clone();
            let selected = update.filter(|update| update.project == id && version_id.is_none());
            async move {
                if let Some(vid) = version_id {
                    get_json(&http, &format!("/version/{}", urlencoding::encode(&vid))).await
                } else if let Some(update) = selected {
                    Ok(update.version.clone())
                } else {
                    let list = compatible_mod_versions(&http, &id, mc).await?;
                    let arr = list.as_array().ok_or_else(|| {
                        format!("Нет совместимой версии мода {id} для {mc} / Fabric")
                    })?;
                    arr.iter()
                        .find(|v| v["version_type"].as_str() == Some("release"))
                        .or_else(|| arr.first())
                        .cloned()
                        .ok_or_else(|| {
                            format!("Нет совместимой версии мода {id} для {mc} / Fabric")
                        })
                }
            }
        },
        |msg| report(msg),
    )
    .await?;

    let mods_dir = root.join(mc).join("mods");
    let http_dl = modrinth_download_http()?;

    // Hold async install lock for the entire check + staging download + atomic commit
    // so concurrent installations cannot collide or delete each other's staging directories.
    with_install_lock_async(root, || async {
        RunningGameGuard::ensure_not_running(root, mc)?;
        fs::create_dir_all(&mods_dir)
            .map_err(|e| format!("Не удалось создать папку mods: {e}"))?;

        let replacement = if let Some(update) = update {
            check_mod_update_target(root, update).await?;
            let (_, file) = planned.first().ok_or("В обновлении отсутствует файл мода")?;
            if file.sha512 == update.current_hash {
                report("Файл мода уже актуален");
                return Ok(());
            }
            Some((&update.item.path, file.sha512.as_str()))
        } else {
            None
        };

        let managed = managed_files();
        let reserved = managed_ids();
        // Enabled *and* disabled (.jar.disabled) copies count as installed.
        let mut existing = list_mod_files(&mods_dir)?;
        if let Some((path, _)) = replacement {
            existing.retain(|entry| entry != path);
        }
        let mut existing_by_name: HashMap<String, PathBuf> = HashMap::new();

        // Hash every installed jar (can be hundreds of MB) on the blocking pool, not on a tokio worker.
        let existing_for_hash = existing.clone();
        let existing_hash_list = tokio::task::spawn_blocking(move || -> Result<Vec<String>, String> {
            existing_for_hash.iter().map(|path| sha512_file(path)).collect()
        })
        .await
        .map_err(|e| format!("Ошибка задачи хеширования: {e}"))??;
        let existing_hashes: HashSet<String> = existing_hash_list.iter().cloned().collect();

        for path in &existing {
            let fname = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            let lower = fname.to_lowercase();
            if let Some(&managed_id) = managed.get(lower.as_str()) {
                let mod_id = fabric_mod_id(path).map(|s| s.to_lowercase());
                if fname != lower || !managed_file_allows_id(&lower, mod_id.as_deref()) {
                    return Err(format!(
                        "{fname} конфликтует со встроенным модом {managed_id}; перемести файл вручную"
                    ));
                }
            }
            // A disabled copy still occupies its enabled name (toggling it back would collide).
            existing_by_name.insert(mod_base_name(&fname), path.clone());
        }

        // Dependencies whose Modrinth project is already installed (any version, enabled or
        // disabled) are kept as-is instead of downloading the newest copy next to them.
        let installed_projects = if planned.len() > 1 && !existing_hash_list.is_empty() {
            installed_project_ids(&existing_hash_list).await
        } else {
            HashSet::new()
        };
        let mut planned_now: Vec<(&str, &PlannedFile)> = Vec::new();
        for (file_project, pf) in &planned {
            if dependency_installed_by_project(file_project, project, &installed_projects) {
                report(&format!(
                    "Зависимость {} уже установлена; оставлена текущая версия",
                    pf.title
                ));
                continue;
            }
            planned_now.push((file_project.as_str(), pf));
        }

        let pending: Vec<(&str, &PlannedFile)> = planned_now
            .into_iter()
            .filter(|(_, pf)| !existing_hashes.contains(&pf.sha512))
            .collect();

        if let Some((_, wanted_hash)) = replacement {
            if existing_hashes.contains(wanted_hash) {
                return Err("Новая версия мода уже установлена в другом файле".into());
            }
        }

        if pending.is_empty() {
            report("Мод уже установлен");
            return Ok(());
        }

        for (_, pf) in &pending {
            if let Some(collision) = existing_by_name.get(&pf.name.to_lowercase()) {
                if replacement.is_some_and(|(path, _)| collision == path) {
                    continue;
                }
                let col_name = collision
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("");
                return Err(format!(
                    "Файл {col_name} уже существует и отличается; переименуй его вручную"
                ));
            }
        }

        let seq = STAGING_SEQ.fetch_add(1, Ordering::Relaxed);
        let staging_dir = mods_dir.join(format!(".modrinth-{}-{seq}", std::process::id()));
        fs::create_dir_all(&staging_dir)
            .map_err(|e| format!("Не удалось создать временную папку: {e}"))?;
        let _staging_guard = TempDirGuard::new(staging_dir.clone());

        for (_, pf) in &pending {
            report(&format!("Загрузка: {}", pf.title));
            let dest = staging_dir.join(&pf.name);
            fetch_file(&http_dl, &pf.url, &dest, "", "").await?;
            let actual = sha512_file_async(dest).await?;
            if actual != pf.sha512 {
                return Err(format!("Контрольная сумма не совпала: {}", pf.name));
            }
        }

        if let Some(update) = update {
            check_mod_update_target(root, update).await?;
        }

        // Re-verify filenames and Fabric mod IDs right before commit.
        let existing_now = list_mod_files(&mods_dir)?;
        let mut current_names: HashSet<String> = HashSet::new();
        let mut known_ids: HashMap<String, String> = HashMap::new();
        for p in &existing_now {
            if replacement.is_some_and(|(path, _)| p == path) {
                continue;
            }
            let name = p
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            current_names.insert(mod_base_name(&name));
            if let Some(id) = fabric_mod_id(p) {
                known_ids.insert(id.to_lowercase(), name);
            }
        }

        let mut to_commit: Vec<&PlannedFile> = Vec::new();
        for (file_project, pf) in &pending {
            if current_names.contains(&pf.name.to_lowercase()) {
                return Err(format!(
                    "Файл {} появился во время установки; переименуй его вручную",
                    pf.name
                ));
            }
            let staged_path = staging_dir.join(&pf.name);
            let id = fabric_mod_id(&staged_path);
            if let Some((old_path, _)) = replacement.filter(|(_, hash)| pf.sha512 == *hash) {
                if id.is_none() || id != fabric_mod_id(old_path) {
                    return Err("Новый файл содержит другой мод".into());
                }
            }
            if let Some(id) = id {
                let id_lower = id.to_lowercase();
                if reserved.contains(id_lower.as_str()) {
                    return Err(format!("Мод ID {id_lower} зарезервирован сборкой"));
                }
                if let Some(old_name) =
                    existing_dependency_copy(file_project, project, &id_lower, &known_ids)
                {
                    report(&format!(
                        "Зависимость {id_lower} уже установлена в файле {old_name}; оставлена текущая версия"
                    ));
                    continue;
                }
                if let Some(old_name) = known_ids.get(&id_lower) {
                    return Err(format!(
                        "Мод {id_lower} уже установлен в файле {old_name}; удали старую версию вручную"
                    ));
                }
                known_ids.insert(id_lower, pf.name.clone());
            }
            to_commit.push(pf);
        }

        if to_commit.is_empty() {
            report("Мод уже установлен");
            return Ok(());
        }

        let rollback = |committed: Vec<PathBuf>| {
            for p in committed.into_iter().rev() {
                let _ = fs::remove_file(p);
            }
        };
        let mut committed: Vec<PathBuf> = Vec::new();
        for pf in &to_commit {
            if replacement.is_some_and(|(_, hash)| pf.sha512 == hash) {
                continue;
            }
            let src = staging_dir.join(&pf.name);
            let dst = mods_dir.join(&pf.name);
            if dst.exists() || mods_dir.join(format!("{}.disabled", pf.name)).exists() {
                rollback(committed);
                return Err(format!("Файл {} уже существует", pf.name));
            }
            if let Err(e) = fs::rename(&src, &dst) {
                rollback(committed);
                return Err(format!("Не удалось переместить {}: {e}", pf.name));
            }
            committed.push(dst);
        }

        if let Some((old_path, hash)) = replacement {
            let updated = to_commit
                .iter()
                .find(|file| file.sha512 == hash)
                .expect("staged replacement is in pending downloads");
            let staged = staging_dir.join(&updated.name);
            let old_name = old_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            let old_disabled = old_name.to_ascii_lowercase().ends_with(".disabled");
            let new_name = updated_file_name(&updated.name, old_disabled);
            if new_name.eq_ignore_ascii_case(&old_name) {
                // Same file name: atomic in-place replacement.
                if let Err(err) = fs::rename(&staged, old_path) {
                    rollback(committed);
                    return Err(format!("Не удалось заменить {}: {err}", old_path.display()));
                }
            } else {
                // Stage -> move new file under its own name -> delete the old version.
                let new_path = mods_dir.join(&new_name);
                if fs::symlink_metadata(&new_path).is_ok() {
                    rollback(committed);
                    return Err(format!("Файл {new_name} уже существует"));
                }
                if let Err(err) = fs::rename(&staged, &new_path) {
                    rollback(committed);
                    return Err(format!("Не удалось переместить {new_name}: {err}"));
                }
                if let Err(err) = fs::remove_file(old_path) {
                    let _ = fs::remove_file(&new_path);
                    rollback(committed);
                    return Err(format!(
                        "Не удалось удалить старую версию {old_name}: {err}"
                    ));
                }
            }
        }

        report(&format!("Установлено файлов: {}", to_commit.len()));
        Ok(())
    })
    .await
}

/// File name for an updated mod: the new version's own name, keeping `.disabled` if the old
/// copy was disabled.
fn updated_file_name(new_name: &str, old_disabled: bool) -> String {
    if old_disabled {
        format!("{new_name}.disabled")
    } else {
        new_name.to_string()
    }
}

/// Lower-cased enabled file name of a mod file (`Foo.jar.disabled` -> `foo.jar`).
fn mod_base_name(fname: &str) -> String {
    let lower = fname.to_lowercase();
    match lower.strip_suffix(".disabled") {
        Some(base) if base.ends_with(".jar") => base.to_string(),
        _ => lower,
    }
}

/// A *dependency* (not the project being installed/updated) whose Modrinth project already has
/// an installed file is kept as-is.
fn dependency_installed_by_project(
    file_project: &str,
    target_project: &str,
    installed_projects: &HashSet<String>,
) -> bool {
    file_project != target_project && installed_projects.contains(file_project)
}

/// If a *dependency* (not the target project) has a Fabric mod ID that is already installed,
/// returns the existing file to keep instead of failing on the duplicate-ID check.
fn existing_dependency_copy<'a>(
    file_project: &str,
    target_project: &str,
    mod_id_lower: &str,
    known_ids: &'a HashMap<String, String>,
) -> Option<&'a str> {
    if file_project == target_project {
        return None;
    }
    known_ids.get(mod_id_lower).map(String::as_str)
}

/// Best-effort lookup of Modrinth project IDs for installed files (by SHA-512).
/// Network errors just mean "unknown"; the mod-ID check after download still applies.
async fn installed_project_ids(hashes: &[String]) -> HashSet<String> {
    let Ok(http) = modrinth_http() else {
        return HashSet::new();
    };
    let Ok(map) = post_json(
        &http,
        "/version_files",
        &serde_json::json!({ "hashes": hashes, "algorithm": "sha512" }),
    )
    .await
    else {
        return HashSet::new();
    };
    map.as_object()
        .map(|obj| {
            obj.values()
                .filter_map(|v| v["project_id"].as_str())
                .filter(|id| id_re().is_match(id))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

async fn check_mod_update_target(root: &Path, update: &ModUpdate) -> Result<(), String> {
    check_installed_mod_mutation(root, &update.item)?;
    if !fs::symlink_metadata(&update.item.path).is_ok_and(|metadata| metadata.is_file())
        || sha512_file_async(update.item.path.clone()).await? != update.current_hash
    {
        return Err("Файл мода изменился. Проверь обновление ещё раз.".into());
    }
    let reserved = managed_ids();
    if fabric_mod_id(&update.item.path)
        .is_some_and(|id| reserved.contains(id.to_ascii_lowercase().as_str()))
    {
        return Err("Встроенные моды сборки нельзя изменять".into());
    }
    Ok(())
}

/// Mod files in `dir`: enabled `.jar` and disabled `.jar.disabled`.
fn list_mod_files(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut out = Vec::new();
    let entries =
        fs::read_dir(dir).map_err(|e| format!("Не удалось прочитать {}: {e}", dir.display()))?;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_file()
            && p.file_name()
                .and_then(|s| s.to_str())
                .map(|s| {
                    let lower = s.to_lowercase();
                    lower.ends_with(".jar") || lower.ends_with(".jar.disabled")
                })
                .unwrap_or(false)
        {
            out.push(p);
        }
    }
    Ok(out)
}

/// Remove leftover `.modrinth-*` staging dirs/files (from a crash or kill mid-install) in every
/// profile's mods/shaderpacks/resourcepacks folder. Only entries older than an hour are touched
/// so an install running right now is never raced. Call once at startup.
pub fn cleanup_stale_staging(root: &Path) {
    cleanup_stale_staging_older_than(root, Duration::from_secs(60 * 60));
}

fn cleanup_stale_staging_older_than(root: &Path, max_age: Duration) {
    let Ok(profiles) = fs::read_dir(root) else {
        return;
    };
    let now = std::time::SystemTime::now();
    for profile in profiles.flatten() {
        if !profile.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        for kind in [
            ContentKind::Mod,
            ContentKind::Shader,
            ContentKind::ResourcePack,
        ] {
            let Ok(entries) = fs::read_dir(profile.path().join(kind.folder_name())) else {
                continue;
            };
            for entry in entries.flatten() {
                let name = entry.file_name();
                if !name.to_string_lossy().starts_with(".modrinth-") {
                    continue;
                }
                let Ok(meta) = entry.metadata() else {
                    continue;
                };
                let stale = meta
                    .modified()
                    .ok()
                    .and_then(|m| now.duration_since(m).ok())
                    .is_some_and(|age| age >= max_age);
                if !stale {
                    continue;
                }
                let path = entry.path();
                if entry.file_type().is_ok_and(|t| t.is_dir()) {
                    let _ = fs::remove_dir_all(&path);
                } else {
                    let _ = fs::remove_file(&path);
                }
            }
        }
    }
}

fn parse_icon_entry(val: &Value) -> Option<String> {
    let icon = val.get("icon")?;
    if let Some(s) = icon.as_str() {
        let trimmed = s.trim().trim_start_matches('/');
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    } else if let Some(obj) = icon.as_object() {
        let best = obj
            .iter()
            .filter_map(|(k, v)| {
                let path = v.as_str()?.trim().trim_start_matches('/');
                if path.is_empty() {
                    return None;
                }
                let size = k.parse::<u32>().unwrap_or(0);
                Some((size, path.to_string()))
            })
            .max_by_key(|(size, _)| *size);
        if let Some((_, path)) = best {
            return Some(path);
        }
    }
    None
}

fn read_fabric_meta(path: &Path) -> (String, String, String, Option<String>) {
    let Ok(file) = File::open(path) else {
        return (String::new(), String::new(), String::new(), None);
    };
    let Ok(mut archive) = zip::ZipArchive::new(file) else {
        return (String::new(), String::new(), String::new(), None);
    };
    let Ok(entry) = archive.by_name("fabric.mod.json") else {
        return (String::new(), String::new(), String::new(), None);
    };
    if entry.size() > crate::launcher::MAX_FABRIC_MOD_JSON_BYTES {
        return (String::new(), String::new(), String::new(), None);
    }
    let mut text = String::new();
    if entry
        .take(crate::launcher::MAX_FABRIC_MOD_JSON_BYTES)
        .read_to_string(&mut text)
        .is_err()
    {
        return (String::new(), String::new(), String::new(), None);
    }
    let Ok(val) = serde_json::from_str::<Value>(&text) else {
        return (String::new(), String::new(), String::new(), None);
    };
    let id = val["id"].as_str().unwrap_or("").trim().to_string();
    let name = val["name"].as_str().unwrap_or("").trim().to_string();
    let version = val["version"].as_str().unwrap_or("").trim().to_string();
    let icon_entry = parse_icon_entry(&val);
    (id, name, version, icon_entry)
}

pub fn read_mod_icon_bytes(jar_path: &Path, entry_name: &str) -> Option<Vec<u8>> {
    const MAX_BYTES: usize = 3 * 1024 * 1024;
    let file = File::open(jar_path).ok()?;
    let mut archive = zip::ZipArchive::new(file).ok()?;
    let clean = entry_name.trim_start_matches('/');
    let entry = archive.by_name(clean).ok()?;
    if entry.size() > MAX_BYTES as u64 {
        return None;
    }
    let mut buf = Vec::new();
    entry
        .take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() > MAX_BYTES {
        return None;
    }
    Some(buf)
}

fn pack_has_icon(path: &Path) -> Option<String> {
    let file = File::open(path).ok()?;
    let mut archive = zip::ZipArchive::new(file).ok()?;
    if archive.by_name("pack.png").is_ok() {
        Some("pack.png".to_string())
    } else {
        None
    }
}

pub fn list_installed_content(
    root: &Path,
    mc: &str,
    kind: ContentKind,
) -> Result<Vec<InstalledMod>, String> {
    let dir = root.join(mc).join(kind.folder_name());
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut mods = Vec::new();
    let entries =
        fs::read_dir(&dir).map_err(|e| format!("Не удалось прочитать {}: {e}", dir.display()))?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(fname) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        let lower = fname.to_lowercase();
        let ext = if kind == ContentKind::Mod {
            ".jar"
        } else {
            ".zip"
        };
        let ext_dis = if kind == ContentKind::Mod {
            ".jar.disabled"
        } else {
            ".zip.disabled"
        };
        let enabled = if lower.ends_with(ext) {
            true
        } else if lower.ends_with(ext_dis) {
            false
        } else {
            continue;
        };
        if kind == ContentKind::Mod {
            let (mod_id, meta_name, version, icon_entry) = read_fabric_meta(&path);
            let base = enabled_filename(fname, enabled);
            let managed = base == base.to_ascii_lowercase()
                && managed_file_allows_id(base, Some(&mod_id.to_ascii_lowercase()));
            let display_name = if meta_name.is_empty() {
                strip_ext_ci(base, ext).to_string()
            } else {
                meta_name
            };
            mods.push(InstalledMod {
                filename: fname.to_string(),
                path,
                name: display_name,
                version,
                icon_entry,
                enabled,
                managed,
            });
        } else {
            let base = enabled_filename(fname, enabled);
            let display_name = strip_ext_ci(base, ext).to_string();
            let icon_entry = pack_has_icon(&path);
            mods.push(InstalledMod {
                filename: fname.to_string(),
                path,
                name: display_name,
                version: String::new(),
                icon_entry,
                enabled,
                managed: false,
            });
        }
    }
    mods.sort_by(|a, b| {
        a.managed
            .cmp(&b.managed)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(mods)
}

fn strip_ext_ci<'a>(filename: &'a str, ext: &str) -> &'a str {
    if filename.len() >= ext.len()
        && filename[filename.len() - ext.len()..].eq_ignore_ascii_case(ext)
    {
        &filename[..filename.len() - ext.len()]
    } else {
        filename
    }
}

fn enabled_filename(filename: &str, enabled: bool) -> &str {
    if !enabled && filename.to_ascii_lowercase().ends_with(".disabled") {
        &filename[..filename.len() - ".disabled".len()]
    } else {
        filename
    }
}

fn check_installed_mod_mutation(root: &Path, item: &InstalledMod) -> Result<(), String> {
    if item.managed {
        return Err("Встроенные моды сборки нельзя изменять".to_string());
    }
    let Some(folder) = item.path.parent() else {
        return Err("Некорректный путь файла".to_string());
    };
    if folder.file_name().and_then(|name| name.to_str()) == Some("mods") {
        let mc = folder
            .parent()
            .and_then(Path::file_name)
            .and_then(|name| name.to_str())
            .ok_or("Не удалось определить профиль мода")?;
        RunningGameGuard::ensure_not_running(root, mc)?;
    }
    Ok(())
}

pub fn toggle_installed_mod(root: &Path, item: &InstalledMod) -> Result<bool, String> {
    with_install_lock(root, || {
        check_installed_mod_mutation(root, item)?;
        let new_name = if item.enabled {
            format!("{}.disabled", item.filename)
        } else {
            enabled_filename(&item.filename, false).to_string()
        };
        let target = item.path.with_file_name(new_name);
        if target.exists() {
            return Err(format!("Файл {} уже существует", target.display()));
        }
        fs::rename(&item.path, &target)
            .map_err(|e| format!("Не удалось переименовать файл: {e}"))?;
        Ok(!item.enabled)
    })
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn delete_installed_mod(root: &Path, item: &InstalledMod) -> Result<(), String> {
    delete_installed_mod_with_shared(root, root, item)
}

/// Like [`delete_installed_mod`], but `shared_root` is the install root that holds
/// `shared/` (named profiles live below it, so their own root has no `shared/`).
pub fn delete_installed_mod_with_shared(
    root: &Path,
    shared_root: &Path,
    item: &InstalledMod,
) -> Result<(), String> {
    with_install_lock(root, || {
        check_installed_mod_mutation(root, item)?;
        if !item.path.is_file() {
            return Ok(());
        }

        // Keep a per-profile exclusion so shared packs cannot be restored after deletion.
        let folder = item.path.parent().ok_or("Некорректный путь файла")?;
        let mut new_marker = None;
        if let Some(kind @ ("resourcepacks" | "shaderpacks")) =
            folder.file_name().and_then(|name| name.to_str())
        {
            let profile = folder.parent().ok_or("Некорректный путь профиля")?;
            // Only a pack that really lives in shared/ needs an exclusion; deleting a user's own
            // file must not block a same-named pack from ever being imported later.
            let in_shared = shared_root
                .join("shared")
                .join(kind)
                .join(enabled_filename(&item.filename, item.enabled))
                .is_file();
            let exclusions = if in_shared {
                Some(pack_sync_state(profile, kind))
            } else {
                None
            };
            if let Some(exclusions) = exclusions {
                fs::create_dir_all(&exclusions)
                    .map_err(|e| format!("Не удалось создать папку исключений для паков: {e}"))?;
                let marker = exclusions.join(enabled_filename(&item.filename, item.enabled));
                match fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&marker)
                {
                    Ok(_) => new_marker = Some(marker),
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && marker.is_file() => {
                    }
                    Err(e) => {
                        return Err(format!("Не удалось исключить пак из синхронизации: {e}"))
                    }
                }
            }
        }
        if let Err(e) = fs::remove_file(&item.path) {
            if let Some(marker) = new_marker {
                let _ = fs::remove_file(marker);
            }
            return Err(format!("Не удалось удалить {}: {e}", item.filename));
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn mod_update_does_not_downgrade_or_switch_to_prereleases() {
        let version = |id, channel, published| json!({"id": id, "version_type": channel, "date_published": published});
        let beta = version("beta", "beta", "2026-03-01T00:00:00Z");
        let release = version("release", "release", "2026-02-01T00:00:00Z");
        let older = version("old", "release", "2026-01-01T00:00:00Z");

        let versions = [beta.clone(), release.clone(), older.clone()];
        assert_eq!(newer_mod_version(&versions, &older), Some(&release));
        assert_eq!(newer_mod_version(&versions, &release), None);

        let installed_alpha = version("alpha", "alpha", "2026-04-01T00:00:00Z");
        assert_eq!(newer_mod_version(&versions, &installed_alpha), None);
    }
    #[test]
    fn updated_file_name_uses_new_name_and_keeps_disabled() {
        assert_eq!(updated_file_name("sodium-0.6.jar", false), "sodium-0.6.jar");
        assert_eq!(
            updated_file_name("sodium-0.6.jar", true),
            "sodium-0.6.jar.disabled"
        );
        assert_eq!(mod_base_name("Sodium-0.5.JAR.disabled"), "sodium-0.5.jar");
        assert_eq!(mod_base_name("Sodium-0.5.jar"), "sodium-0.5.jar");
    }

    #[test]
    fn existing_dependency_is_kept_but_target_is_not() {
        let known = HashMap::from([(
            "cloth-config".to_string(),
            "cloth-old.jar.disabled".to_string(),
        )]);
        assert_eq!(
            existing_dependency_copy("DEPxxxxx", "ROOTxxxx", "cloth-config", &known),
            Some("cloth-old.jar.disabled")
        );
        assert_eq!(
            existing_dependency_copy("ROOTxxxx", "ROOTxxxx", "cloth-config", &known),
            None
        );
        assert_eq!(
            existing_dependency_copy("DEPxxxxx", "ROOTxxxx", "other", &known),
            None
        );

        let projects = HashSet::from(["DEPxxxxx".to_string(), "ROOTxxxx".to_string()]);
        assert!(dependency_installed_by_project(
            "DEPxxxxx", "ROOTxxxx", &projects
        ));
        assert!(!dependency_installed_by_project(
            "ROOTxxxx", "ROOTxxxx", &projects
        ));
        assert!(!dependency_installed_by_project(
            "NEWxxxxx", "ROOTxxxx", &projects
        ));
    }

    #[test]
    fn pack_file_name_requires_zip() {
        assert_eq!(
            pack_file_name("Complementary.ZIP").unwrap(),
            "Complementary.ZIP"
        );
        assert!(pack_file_name("shader.jar").is_err());
        assert!(pack_file_name(".zip").is_err());
        assert!(pack_file_name("pack").is_err());
    }

    #[test]
    fn pack_version_never_falls_back_to_other_game_version() {
        let v = |id: &str, gv: &str, loader: &str, channel: &str| json!({"id": id, "game_versions": [gv], "loaders": [loader], "version_type": channel});
        let versions = [
            v("other", "1.20.1", "iris", "release"),
            v("optifine", "1.21.11", "optifine", "release"),
            v("beta", "1.21.11", "iris", "beta"),
            v("van", "1.21.11", "vanilla", "release"),
        ];
        let chosen = choose_pack_version(ContentKind::Shader, &versions, "1.21.11").unwrap();
        assert_eq!(chosen["id"], "van");
        assert!(choose_pack_version(ContentKind::Shader, &versions[..2], "1.21.11").is_none());
        assert!(choose_pack_version(ContentKind::ResourcePack, &versions, "1.21.11").is_none());
        let packs = [v("rp", "1.21.11", "minecraft", "release")];
        assert!(choose_pack_version(ContentKind::ResourcePack, &packs, "1.21.11").is_some());
    }

    #[test]
    fn search_page_uses_api_totals() {
        let obj = json!({
            "hits": [
                {"project_id": "a", "client_side": "unsupported"},
                {"project_id": "b", "client_side": "required"}
            ],
            "total_hits": 100
        });
        let page = parse_search_page(ContentKind::Mod, &obj, 40).unwrap();
        assert_eq!(page.entries.len(), 1);
        assert_eq!(page.next_offset, 42);
        assert!(page.has_more);
        let all_filtered =
            json!({"hits": [{"project_id": "a", "client_side": "unsupported"}], "total_hits": 41});
        let page = parse_search_page(ContentKind::Mod, &all_filtered, 40).unwrap();
        assert!(page.entries.is_empty());
        assert!(!page.has_more);
        let page = parse_search_page(ContentKind::Mod, &all_filtered, 0).unwrap();
        assert!(page.entries.is_empty() && page.has_more);
    }

    #[test]
    fn batch_update_decision_matches_single_check_rules() {
        let v = |id: &str, channel: &str, published: &str| json!({"id": id, "project_id": "P", "version_type": channel, "date_published": published});
        let current = v("cur", "release", "2026-02-01T00:00:00Z");
        assert_eq!(
            batch_update_decision(&current, None),
            BatchDecision::UpToDate
        );
        assert_eq!(
            batch_update_decision(&current, Some(&current)),
            BatchDecision::UpToDate
        );
        let older = v("old", "release", "2026-01-01T00:00:00Z");
        assert_eq!(
            batch_update_decision(&current, Some(&older)),
            BatchDecision::UpToDate
        );
        let newer = v("new", "release", "2026-03-01T00:00:00Z");
        assert_eq!(
            batch_update_decision(&current, Some(&newer)),
            BatchDecision::Update
        );
        let beta = v("beta", "beta", "2026-03-01T00:00:00Z");
        assert_eq!(
            batch_update_decision(&current, Some(&beta)),
            BatchDecision::NeedFullList
        );
        let mut foreign = newer.clone();
        foreign["project_id"] = json!("Q");
        assert_eq!(
            batch_update_decision(&current, Some(&foreign)),
            BatchDecision::UpToDate
        );
    }

    #[test]
    fn cleanup_removes_only_stale_staging() {
        let root = std::env::temp_dir().join(format!(
            "modrinth-cleanup-test-{}-{}",
            std::process::id(),
            STAGING_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let mods = root.join("1.21.11").join("mods");
        fs::create_dir_all(mods.join(".modrinth-1-0")).unwrap();
        fs::write(mods.join(".modrinth-1-0").join("a.jar"), b"x").unwrap();
        fs::write(mods.join("keep.jar"), b"x").unwrap();
        let packs = root.join("1.21.11").join("shaderpacks");
        fs::create_dir_all(packs.join(".modrinth-pack-1-1")).unwrap();

        cleanup_stale_staging(&root);
        assert!(
            mods.join(".modrinth-1-0").exists(),
            "fresh staging must survive"
        );

        cleanup_stale_staging_older_than(&root, Duration::ZERO);
        assert!(!mods.join(".modrinth-1-0").exists());
        assert!(!packs.join(".modrinth-pack-1-1").exists());
        assert!(mods.join("keep.jar").exists());
        let _ = fs::remove_dir_all(&root);
    }
}
