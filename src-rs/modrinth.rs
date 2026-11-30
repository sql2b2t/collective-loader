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

pub async fn search_content(
    kind: ContentKind,
    query: &str,
    mc: &str,
    offset: usize,
) -> Result<Vec<ModEntry>, String> {
    if find_target(mc).is_none() {
        return Err(format!("Неподдерживаемая версия Minecraft: {mc}"));
    }
    let http = modrinth_http()?;
    let facets = search_facets(kind, mc);
    let path = format!(
        "/search?query={}&facets={}&limit=40&offset={offset}",
        urlencoding::encode(query),
        urlencoding::encode(&facets)
    );
    let obj = get_json(&http, &path).await?;
    let hits = obj["hits"]
        .as_array()
        .ok_or("Modrinth: некорректный ответ поиска")?;

    let results = hits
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
    Ok(results)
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

/// Resolve transitive required dependencies using an abstract version-metadata fetcher,
/// enforcing version_id consistency across all dependency edges while avoiding cycles.
pub async fn resolve_dependencies_with<F, Fut, R>(
    root_project: &str,
    mc: &str,
    mut fetch_version: F,
    mut report: R,
) -> Result<Vec<PlannedFile>, String>
where
    F: FnMut(String, Option<String>) -> Fut,
    Fut: std::future::Future<Output = Result<Value, String>>,
    R: FnMut(&str),
{
    let builtin = builtin_ids();
    let managed = managed_files();
    let mut planned: Vec<PlannedFile> = Vec::new();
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
            planned.push(pf);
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
    let gvs_raw = format!("[\"{mc}\"]");
    let gvs = urlencoding::encode(&gvs_raw);
    let filtered = get_json(
        &http,
        &format!(
            "/project/{}/version?game_versions={gvs}",
            urlencoding::encode(project)
        ),
    )
    .await?;
    let mut versions = filtered.as_array().cloned().unwrap_or_default();
    if versions.is_empty() {
        let all = get_json(
            &http,
            &format!("/project/{}/version", urlencoding::encode(project)),
        )
        .await?;
        versions = all.as_array().cloned().unwrap_or_default();
    }
    let chosen = versions
        .iter()
        .find(|v| v["version_type"].as_str() == Some("release"))
        .or_else(|| versions.first())
        .ok_or_else(|| format!("Нет доступной версии файла для {project}"))?;

    let files = chosen["files"]
        .as_array()
        .ok_or("У версии отсутствуют файлы")?;
    let primary = files
        .iter()
        .find(|f| f["primary"].as_bool() == Some(true))
        .or_else(|| files.first())
        .ok_or("У версии отсутствуют файлы")?;

    let raw_name = primary["filename"].as_str().ok_or("Нет имени файла")?;
    let filename = Path::new(raw_name)
        .file_name()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('.') && !s.contains('/') && !s.contains('\\'))
        .ok_or_else(|| format!("Некорректное имя файла: {raw_name}"))?
        .to_string();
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
        if dest.is_file() && sha512_file(&dest).ok().as_deref() == Some(sha512.as_str()) {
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
        let actual = sha512_file(&staged)?;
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

pub async fn install<F>(project: &str, mc: &str, root: &Path, mut report: F) -> Result<(), String>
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
    let planned = resolve_dependencies_with(
        project,
        mc,
        |id, version_id| {
            let http = http.clone();
            async move {
                if let Some(vid) = version_id {
                    get_json(&http, &format!("/version/{}", urlencoding::encode(&vid))).await
                } else {
                    let loaders = urlencoding::encode("[\"fabric\"]");
                    let gvs_raw = format!("[\"{mc}\"]");
                    let gvs = urlencoding::encode(&gvs_raw);
                    let list = get_json(
                        &http,
                        &format!(
                            "/project/{}/version?loaders={loaders}&game_versions={gvs}",
                            urlencoding::encode(&id)
                        ),
                    )
                    .await?;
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

        let managed = managed_files();
        let reserved = managed_ids();
        let existing = list_jars(&mods_dir)?;
        let mut existing_by_name: HashMap<String, PathBuf> = HashMap::new();
        let mut existing_hashes: HashSet<String> = HashSet::new();

        // Hash every installed jar (can be hundreds of MB) on the blocking pool, not on a tokio worker.
        let existing_for_hash = existing.clone();
        let hashed = tokio::task::spawn_blocking(move || -> Result<HashSet<String>, String> {
            let mut out = HashSet::new();
            for path in &existing_for_hash {
                out.insert(sha512_file(path)?);
            }
            Ok(out)
        })
        .await
        .map_err(|e| format!("Ошибка задачи хеширования: {e}"))??;
        existing_hashes.extend(hashed);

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
            existing_by_name.insert(lower, path.clone());
        }

        let pending: Vec<PlannedFile> = planned
            .into_iter()
            .filter(|pf| !existing_hashes.contains(&pf.sha512))
            .collect();

        if pending.is_empty() {
            report("Мод уже установлен");
            return Ok(());
        }

        for pf in &pending {
            if let Some(collision) = existing_by_name.get(&pf.name.to_lowercase()) {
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

        for pf in &pending {
            report(&format!("Загрузка: {}", pf.title));
            let dest = staging_dir.join(&pf.name);
            fetch_file(&http_dl, &pf.url, &dest, "", "").await?;
            let actual = sha512_file(&dest)?;
            if actual != pf.sha512 {
                return Err(format!("Контрольная сумма не совпала: {}", pf.name));
            }
        }

        // Re-verify filenames and Fabric mod IDs right before commit
        let existing_now = list_jars(&mods_dir)?;
        let mut current_names: HashSet<String> = HashSet::new();
        let mut known_ids: HashMap<String, String> = HashMap::new();
        for p in &existing_now {
            let name = p
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            current_names.insert(name.to_lowercase());
            if let Some(id) = fabric_mod_id(p) {
                known_ids.insert(id.to_lowercase(), name);
            }
        }

        for pf in &pending {
            if current_names.contains(&pf.name.to_lowercase()) {
                return Err(format!(
                    "Файл {} появился во время установки; переименуй его вручную",
                    pf.name
                ));
            }
            let staged_path = staging_dir.join(&pf.name);
            if let Some(id) = fabric_mod_id(&staged_path) {
                let id_lower = id.to_lowercase();
                if reserved.contains(id_lower.as_str()) {
                    return Err(format!("Мод ID {id_lower} зарезервирован сборкой"));
                }
                if let Some(old_name) = known_ids.get(&id_lower) {
                    return Err(format!(
                        "Мод {id_lower} уже установлен в файле {old_name}; удали старую версию вручную"
                    ));
                }
                known_ids.insert(id_lower, pf.name.clone());
            }
        }

        let mut committed: Vec<PathBuf> = Vec::new();
        for pf in &pending {
            let src = staging_dir.join(&pf.name);
            let dst = mods_dir.join(&pf.name);
            if dst.exists() {
                for p in committed.into_iter().rev() {
                    let _ = fs::remove_file(p);
                }
                return Err(format!("Файл {} уже существует", pf.name));
            }
            if let Err(e) = fs::rename(&src, &dst) {
                for p in committed.into_iter().rev() {
                    let _ = fs::remove_file(p);
                }
                return Err(format!("Не удалось переместить {}: {e}", pf.name));
            }
            committed.push(dst);
        }

        report(&format!("Установлено файлов: {}", pending.len()));
        Ok(())
    })
    .await
}

fn list_jars(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut out = Vec::new();
    let entries =
        fs::read_dir(dir).map_err(|e| format!("Не удалось прочитать {}: {e}", dir.display()))?;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_file()
            && p.file_name()
                .and_then(|s| s.to_str())
                .map(|s| s.to_lowercase().ends_with(".jar"))
                .unwrap_or(false)
        {
            out.push(p);
        }
    }
    Ok(out)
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

pub fn delete_installed_mod(root: &Path, item: &InstalledMod) -> Result<(), String> {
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
            let in_shared = root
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
