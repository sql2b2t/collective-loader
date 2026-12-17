use crate::config::{
    find_target, list_profiles, managed_files, profile_root, profiles_dir, valid_profile_name,
    Properties, PROFILE_NAME_FILE,
};
use crate::lock::{with_install_lock, RunningGameGuard};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use zip::{write::SimpleFileOptions, ZipArchive, ZipWriter};

const MANIFEST: &str = "collective-profile.json";
const SETTINGS: &str = "launcher.properties";
const GAME_FILES: &[&str] = &[
    "mods",
    "config",
    "resourcepacks",
    "shaderpacks",
    "options.txt",
    ".collective-synced-packs",
];
static SEQUENCE: AtomicU64 = AtomicU64::new(0);

pub(crate) const VISUAL_KEYS: &[(&str, &str)] = &[
    ("sceneWorld", "sakura"),
    ("scenePhase", "auto"),
    ("sceneFilePhase", "day"),
    ("scenePetals", "true"),
    ("sceneWater", "true"),
    ("sceneParallax", "true"),
    ("sceneAmount", "58"),
    ("sceneStrength", "62"),
    ("sceneWeather", "auto"),
    ("wallpaperPaused", "false"),
    ("uiCorners", "100"),
    ("uiOpacity", "76"),
    ("uiScale", "100"),
    ("uiSpeed", "100"),
    ("uiGlass", "true"),
    ("theme", crate::theme::SCENE),
    ("theme.previous", crate::theme::PINK),
    ("theme.background", ""),
    ("theme.surface", ""),
    ("theme.text", ""),
    ("theme.accent", ""),
];

fn portable_appearance(props: &Properties) -> BTreeMap<String, String> {
    VISUAL_KEYS
        .iter()
        .filter_map(|&(key, default)| {
            let value = props.get_opt(key)?;
            // A ZIP cannot refer to local wallpaper files on another machine.
            let value = if key == "sceneWorld" && value == "custom" {
                default
            } else {
                value
            };
            Some((key.to_owned(), value.to_owned()))
        })
        .collect()
}

#[derive(Serialize, Deserialize)]
struct Manifest {
    format: u32,
    name: String,
    minecraft: String,
    ram_mb: u32,
    gc: String,
    #[serde(default)]
    appearance: BTreeMap<String, String>,
}

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn scratch(parent: &Path) -> Result<Scratch, String> {
    fs::create_dir_all(parent).map_err(error)?;
    loop {
        let id = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let path = parent.join(format!(".profile-{}-{id}", std::process::id()));
        match fs::create_dir(&path) {
            Ok(()) => return Ok(Scratch(path)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(error(err)),
        }
    }
}

fn error(err: impl std::fmt::Display) -> String {
    format!("Ошибка переноса профиля: {err}")
}

fn portable_component(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit();
    !part.is_empty()
        && part != "."
        && part != ".."
        && !reserved
        && !part.ends_with([' ', '.'])
        && !part.chars().any(|c| {
            c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*' | '\\' | '/')
        })
}

fn valid_game_path(rel: &str, include_worlds: bool) -> bool {
    let parts: Vec<_> = rel.split('/').collect();
    if !parts.iter().all(|part| portable_component(part)) {
        return false;
    }
    match parts.as_slice() {
        ["options.txt"] => true,
        ["mods", name] => {
            let name = name.to_ascii_lowercase();
            let base = name.strip_suffix(".disabled").unwrap_or(&name);
            base.ends_with(".jar") && !managed_files().contains_key(base)
        }
        ["saves", _, ..] => include_worlds,
        [folder, _, ..] => matches!(
            *folder,
            "config" | "resourcepacks" | "shaderpacks" | ".collective-synced-packs"
        ),
        _ => false,
    }
}

fn transfer_root(source: &ProfileSource<'_>) -> Result<PathBuf, String> {
    let src = profile_root(source.root, source.mc, source.name);
    if !src.is_dir()
        || (!source.name.is_empty()
            && !list_profiles(source.root, source.mc)
                .iter()
                .any(|n| n == source.name))
    {
        return Err(error(
            "Исходный профиль недоступен. Обнови список профилей.",
        ));
    }
    Ok(src)
}

fn visit_game_files(
    game: &Path,
    include_worlds: bool,
    visit: &mut impl FnMut(&Path, &str, u64) -> Result<(), String>,
) -> Result<(), String> {
    fn visit_tree(
        path: &Path,
        rel: &str,
        worlds: bool,
        visit: &mut impl FnMut(&Path, &str, u64) -> Result<(), String>,
    ) -> Result<(), String> {
        let info = match fs::symlink_metadata(path) {
            Ok(info) => info,
            Err(err) if err.kind() == io::ErrorKind::NotFound && !rel.contains('/') => {
                return Ok(())
            }
            Err(err) => return Err(error(err)),
        };
        if info.is_symlink() {
            return Err(error(format!(
                "Невозможно перенести символическую ссылку: {}",
                path.display()
            )));
        }
        if info.is_dir() {
            if rel == "options.txt" || rel.starts_with("mods/") {
                return Ok(());
            }
            for entry in fs::read_dir(path).map_err(error)? {
                let entry = entry.map_err(error)?;
                let name = entry.file_name();
                let name = name
                    .to_str()
                    .filter(|name| portable_component(name))
                    .ok_or_else(|| error(format!("непереносимое имя в {}", path.display())))?;
                visit_tree(&entry.path(), &format!("{rel}/{name}"), worlds, visit)?;
            }
        } else if info.is_file() && valid_game_path(rel, worlds) {
            visit(path, rel, info.len())?;
        }
        Ok(())
    }
    for folder in GAME_FILES
        .iter()
        .copied()
        .chain(include_worlds.then_some("saves"))
    {
        visit_tree(&game.join(folder), folder, include_worlds, visit)?;
    }
    Ok(())
}

fn install_profile(root: &Path, mc: &str, name: &str, stage: &Path) -> Result<(), String> {
    let name = name.trim();
    if !valid_profile_name(name) || name.to_lowercase() == "основной профиль" {
        return Err("Недопустимое имя профиля".into());
    }
    fs::write(stage.join(PROFILE_NAME_FILE), name).map_err(error)?;
    with_install_lock(root, || {
        let dest = profile_root(root, mc, name);
        if fs::symlink_metadata(&dest).is_ok()
            || list_profiles(root, mc)
                .iter()
                .any(|existing| existing.to_lowercase() == name.to_lowercase())
        {
            return Err(format!("Профиль «{name}» уже существует"));
        }
        fs::rename(stage, dest).map_err(error)
    })
}

fn profile_settings(
    stage: &Path,
    ram_mb: u32,
    gc: &str,
    jvm_args: Option<&str>,
    custom_java: Option<&str>,
    appearance: &BTreeMap<String, String>,
) -> Result<(), String> {
    let mut props = Properties::default();
    for &(key, default) in VISUAL_KEYS {
        if key == "sceneWorld" && appearance.get(key).is_some_and(|v| v == "custom") {
            props.set(key, default);
            continue;
        }
        if let Some(value) = appearance.get(key).filter(|v| v.len() <= 96) {
            props.set(key, value);
        }
    }
    props.set("ramMb", ram_mb.clamp(1024, 65536).to_string());
    props.set(
        "jvmGc",
        if matches!(gc, "G1GC" | "ZGC") {
            gc
        } else {
            "Авто"
        },
    );
    props.set(
        "javaMode",
        if custom_java.is_some() {
            "custom"
        } else {
            "auto"
        },
    );
    props.set("java", custom_java.unwrap_or(""));
    props.set("jvmArgs", jvm_args.unwrap_or(""));
    props.save_to(&stage.join(SETTINGS))
}

pub struct ProfileSource<'a> {
    pub root: &'a Path,
    pub mc: &'a str,
    pub name: &'a str,
    pub ram_mb: u32,
    pub gc: &'a str,
    pub include_worlds: bool,
    pub appearance: &'a Properties,
}

pub fn clone_profile(
    source: &ProfileSource<'_>,
    name: &str,
    jvm_args: &str,
    custom_java: Option<&str>,
) -> Result<(), String> {
    let src = transfer_root(source)?;
    let stage = scratch(&profiles_dir(source.root, source.mc))?;
    with_install_lock(&src, || {
        transfer_root(source)?;
        RunningGameGuard::ensure_not_running(&src, source.mc)?;
        visit_game_files(
            &src.join(source.mc),
            source.include_worlds,
            &mut |path, rel, _| {
                let dest = stage.0.join(source.mc).join(rel);
                fs::create_dir_all(dest.parent().expect("profile file has a parent"))
                    .map_err(error)?;
                fs::copy(path, dest).map_err(error)?;
                Ok(())
            },
        )
    })?;
    profile_settings(
        &stage.0,
        source.ram_mb,
        source.gc,
        Some(jvm_args),
        custom_java,
        &portable_appearance(source.appearance),
    )?;
    // A local clone can reference the same wallpaper. ZIPs never contain a local path.
    if let Some(file) = source.appearance.get_opt("sceneFile") {
        let path = stage.0.join(SETTINGS);
        let mut props = Properties::load_from(&path)?;
        props.set("sceneFile", file);
        if source.appearance.get_opt("sceneWorld") == Some("custom") {
            props.set("sceneWorld", "custom");
        }
        props.save_to(&path)?;
    }
    install_profile(source.root, source.mc, name, &stage.0)
}

pub fn export_profile(source: &ProfileSource<'_>, output: &Path) -> Result<(), String> {
    let parent = output.parent().ok_or("Некорректный путь архива")?;
    let src = transfer_root(source)?;
    if let Ok(game) = dunce::canonicalize(src.join(source.mc)) {
        if dunce::canonicalize(parent).is_ok_and(|parent| parent.starts_with(game)) {
            return Err("Сохрани архив за пределами папки игры".into());
        }
    }
    let stage = scratch(parent)?;
    let zip_path = stage.0.join("profile.zip");
    with_install_lock(&src, || {
        transfer_root(source)?;
        RunningGameGuard::ensure_not_running(&src, source.mc)?;
        let mut zip = ZipWriter::new(File::create(&zip_path).map_err(error)?);
        zip.start_file(MANIFEST, SimpleFileOptions::default())
            .map_err(error)?;
        let manifest = Manifest {
            format: 1,
            name: source.name.into(),
            minecraft: source.mc.into(),
            ram_mb: source.ram_mb,
            gc: source.gc.into(),
            appearance: portable_appearance(source.appearance),
        };
        let mut seen = std::collections::HashMap::new();
        zip.write_all(&serde_json::to_vec(&manifest).map_err(error)?)
            .map_err(error)?;
        visit_game_files(
            &src.join(source.mc),
            source.include_worlds,
            &mut |path, rel, size| {
                if let Some(other) = seen.insert(rel.to_lowercase(), rel.to_owned()) {
                    return Err(error(format!("Совпадают имена без учёта регистра: «{other}» и «{rel}». Переименуй один из файлов.")));
                }
                let options = SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Deflated)
                    .large_file(size >= u32::MAX as u64);
                zip.start_file(rel, options).map_err(error)?;
                if io::copy(&mut File::open(path).map_err(error)?, &mut zip).map_err(error)? != size
                {
                    return Err(error(format!("Файл изменился при экспорте: {rel}")));
                }
                Ok(())
            },
        )?;
        zip.finish().map_err(error)?.sync_all().map_err(error)?;
        let mut check = ZipArchive::new(File::open(&zip_path).map_err(error)?).map_err(error)?;
        read_manifest(&mut check)?;
        if check.len() != seen.len() + 1 {
            return Err(error("Архив неполный"));
        }
        for i in 0..check.len() {
            io::copy(&mut check.by_index(i).map_err(error)?, &mut io::sink()).map_err(error)?;
        }
        Ok(())
    })?;
    crate::config::replace_file_atomic(&zip_path, output).map_err(error)
}

fn read_manifest(zip: &mut ZipArchive<File>) -> Result<Manifest, String> {
    let file = zip.by_name(MANIFEST).map_err(error)?;
    let mut bytes = Vec::new();
    file.take(16 * 1024)
        .read_to_end(&mut bytes)
        .map_err(error)?;
    let manifest: Manifest = serde_json::from_slice(&bytes).map_err(error)?;
    if manifest.format != 1 || find_target(&manifest.minecraft).is_none() {
        return Err("Архив содержит неподдерживаемый профиль".into());
    }
    Ok(manifest)
}

pub fn inspect_profile_archive(input: &Path) -> Result<(String, String), String> {
    let mut zip = ZipArchive::new(File::open(input).map_err(error)?).map_err(error)?;
    let manifest = read_manifest(&mut zip)?;
    Ok((manifest.name, manifest.minecraft))
}

pub fn import_profile(root: &Path, input: &Path, mc: &str, name: &str) -> Result<(), String> {
    let mut zip = ZipArchive::new(File::open(input).map_err(error)?).map_err(error)?;
    let manifest = read_manifest(&mut zip)?;
    if manifest.minecraft != mc {
        return Err("Версия Minecraft в архиве изменилась".into());
    }
    let stage = scratch(&profiles_dir(root, mc))?;
    let mut seen = HashSet::new();
    for i in 0..zip.len() {
        let mut file = zip.by_index(i).map_err(error)?;
        if file.name() == MANIFEST {
            continue;
        }
        let rel = file.name();
        if file.is_dir() && !file.is_symlink() {
            if let Some(dir) = rel.strip_suffix('/') {
                let folder = dir.split('/').next().unwrap_or_default();
                if (folder == "saves" || (GAME_FILES.contains(&folder) && folder != "options.txt"))
                    && dir.split('/').all(portable_component)
                {
                    continue;
                }
            }
        }
        if file.is_symlink() || !valid_game_path(rel, true) || !seen.insert(rel.to_lowercase()) {
            return Err(error(format!("недопустимый путь «{rel}»")));
        }
        let dest = stage.0.join(mc).join(rel);
        fs::create_dir_all(dest.parent().expect("profile file has a parent")).map_err(error)?;
        let mut output = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(dest)
            .map_err(error)?;
        io::copy(&mut file, &mut output).map_err(error)?;
    }
    profile_settings(
        &stage.0,
        manifest.ram_mb,
        &manifest.gc,
        None,
        None,
        &manifest.appearance,
    )?;
    install_profile(root, mc, name, &stage.0)
}

#[derive(Clone, Debug)]
pub struct Trashed {
    id: String,
    pub name: String,
    pub time: u64,
}

impl Trashed {
    pub fn key(&self) -> &str {
        &self.id
    }
}

pub fn trash_list(root: &Path, mc: &str) -> Vec<Trashed> {
    let mut result = Vec::new();
    for dir in fs::read_dir(profiles_dir(root, mc))
        .into_iter()
        .flatten()
        .flatten()
    {
        let Some(id) = dir.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Some(stamp) = id.strip_prefix(".trash-") else {
            continue;
        };
        let Some(nanos) = stamp.split('-').next().and_then(|v| v.parse::<u64>().ok()) else {
            continue;
        };
        if !dir.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let Ok(name) = fs::read_to_string(dir.path().join(PROFILE_NAME_FILE)) else {
            continue;
        };
        let name = name.trim().to_owned();
        if valid_profile_name(&name) {
            result.push(Trashed {
                id,
                name,
                time: nanos / 1_000_000_000,
            });
        }
    }
    result.sort_by(|a, b| b.id.cmp(&a.id));
    result
}

pub enum Edit {
    Rename(String),
    Trash,
    Restore(Trashed, String),
}

fn replace_name(dir: &Path, name: &str) -> Result<(), String> {
    let tmp = dir.join(format!(".name-{}", crate::launcher::unique_stamp()));
    let mut f = File::create_new(&tmp).map_err(error)?;
    let result = f.write_all(name.as_bytes()).and_then(|_| f.sync_all());
    drop(f);
    if let Err(e) = result.and_then(|_| fs::rename(&tmp, dir.join(PROFILE_NAME_FILE))) {
        let _ = fs::remove_file(tmp);
        return Err(error(e));
    }
    Ok(())
}

/// Move the complete profile on the same filesystem. The main profile is the install
/// root itself and must never be treated as an ordinary profile directory.
pub fn edit(root: &Path, mc: &str, current: &str, op: &Edit) -> Result<String, String> {
    if find_target(mc).is_none() {
        return Err("Неизвестная версия клиента".into());
    }
    let parent = profiles_dir(root, mc);
    let (src, old) = if let Edit::Restore(entry, _) = op {
        if !trash_list(root, mc)
            .iter()
            .any(|e| e.id == entry.id && e.name == entry.name)
        {
            return Err("Профиль в корзине изменился".into());
        }
        (parent.join(&entry.id), entry.name.as_str())
    } else {
        if !valid_profile_name(current) || !list_profiles(root, mc).iter().any(|s| s == current) {
            return Err("Выбери существующий дополнительный профиль".into());
        }
        (profile_root(root, mc, current), current)
    };
    if !fs::symlink_metadata(&src).is_ok_and(|m| m.is_dir()) {
        return Err("Профиль недоступен".into());
    }
    // Lock order matches the launcher and the content installer.
    with_install_lock(&src, || {
        with_install_lock(root, || {
            RunningGameGuard::ensure_not_running(&src, mc)?;
            let restoring = matches!(op, Edit::Restore(..));
            if !restoring && !list_profiles(root, mc).iter().any(|s| s == current) {
                return Err("Список профилей изменился".into());
            }
            let (dest, name) = match op {
                Edit::Rename(name) | Edit::Restore(_, name) => {
                    let name = name.trim();
                    if !valid_profile_name(name) || name.to_lowercase() == "основной профиль"
                    {
                        return Err(
                            "Введи до 24 букв, цифр, пробелов, дефисов или символов _".into()
                        );
                    }
                    if list_profiles(root, mc).iter().any(|s| {
                        (restoring || s != current) && s.to_lowercase() == name.to_lowercase()
                    }) {
                        return Err(format!("Профиль «{name}» уже существует"));
                    }
                    (profile_root(root, mc, name), name)
                }
                Edit::Trash => (
                    parent.join(format!(".trash-{}", crate::launcher::unique_stamp())),
                    old,
                ),
            };
            if src != dest && fs::symlink_metadata(&dest).is_ok() {
                return Err("Папка назначения уже существует".into());
            }
            // Case-only renames keep the same short ID. Old hex paths gain a display name too.
            replace_name(&src, name)?;
            if src != dest {
                if let Err(e) = fs::rename(&src, &dest) {
                    replace_name(&src, old)?;
                    return Err(error(e));
                }
            }
            Ok(if matches!(op, Edit::Trash) {
                String::new()
            } else {
                name.to_string()
            })
        })
    })
}

#[derive(Default, Deserialize, Serialize)]
pub struct PlayHistory {
    pub total_seconds: u64,
    pub launches: u64,
    pub recent: Vec<PlaySession>,
}

#[derive(Deserialize, Serialize)]
pub struct PlaySession {
    pub start: u64,
    pub seconds: u64,
    pub success: bool,
}

const PLAY_HISTORY: &str = ".collective-playtime.json";
impl PlayHistory {
    pub fn load(game: &Path) -> Self {
        fs::read(game.join(PLAY_HISTORY))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }
    pub fn record(game: &Path, session: PlaySession) -> Result<(), String> {
        let root = game.parent().ok_or("Нет папки профиля")?;
        with_install_lock(root, || {
            let mut data = Self::load(game);
            data.total_seconds = data.total_seconds.saturating_add(session.seconds);
            data.launches = data.launches.saturating_add(1);
            data.recent.insert(0, session);
            data.recent.truncate(12);
            let tmp = game.join(format!(".play-{}", crate::launcher::unique_stamp()));
            let bytes = serde_json::to_vec(&data).map_err(|e| e.to_string())?;
            fs::write(&tmp, bytes)
                .and_then(|_| fs::rename(&tmp, game.join(PLAY_HISTORY)))
                .map_err(|e| {
                    let _ = fs::remove_file(tmp);
                    e.to_string()
                })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_local_clones_keep_private_wallpaper_paths() {
        let temp = scratch(&std::env::temp_dir()).unwrap();
        let root = &temp.0;
        let mc = "1.21.11";
        fs::create_dir_all(root.join(mc)).unwrap();
        let archive = root.join("profile.zip");
        let mut look = Properties::default();
        look.set("sceneWorld", "custom");
        look.set("sceneFile", "/private/обои.mp4");
        look.set("sceneWeather", "snow");
        look.set("uiScale", "120");
        let source = ProfileSource {
            appearance: &look,
            root,
            mc,
            name: "",
            ram_mb: 4096,
            gc: "G1GC",
            include_worlds: false,
        };
        export_profile(&source, &archive).unwrap();
        let mut zip = ZipArchive::new(File::open(&archive).unwrap()).unwrap();
        let manifest = read_manifest(&mut zip).unwrap();
        assert!(!manifest.appearance.contains_key("sceneFile"));
        import_profile(root, &archive, mc, "Импорт").unwrap();
        let settings =
            |name| Properties::load_from(&profile_root(root, mc, name).join(SETTINGS)).unwrap();
        let imported = settings("Импорт");
        assert_eq!(imported.get_opt("sceneWorld"), Some("sakura"));
        assert!(imported.get_opt("sceneFile").is_none());
        assert_eq!(imported.get_opt("sceneWeather"), Some("snow"));
        assert_eq!(imported.get_opt("uiScale"), Some("120"));
        clone_profile(&source, "Копия", "", None).unwrap();
        let cloned = settings("Копия");
        assert_eq!(cloned.get_opt("sceneWorld"), Some("custom"));
        assert_eq!(cloned.get_opt("sceneFile"), look.get_opt("sceneFile"));
    }

    #[test]
    fn portable_profiles_preserve_disabled_mods_and_optional_worlds() {
        let temp = scratch(&std::env::temp_dir()).unwrap();
        let root = &temp.0;
        let mc = "1.21.11";
        let game = root.join(mc);
        fs::create_dir_all(game.join("mods")).unwrap();
        fs::create_dir_all(game.join("saves/Мир")).unwrap();
        fs::write(game.join("mods/test.jar.disabled"), b"disabled mod").unwrap();
        fs::write(game.join("mods/collective.jar"), b"managed mod").unwrap();
        fs::write(game.join("saves/Мир/level.dat"), b"world").unwrap();
        let archive = root.join("profile.zip");
        let mut look = Properties::default();
        look.set("theme", crate::theme::SCENE);
        look.set("sceneWorld", "bg4");
        look.set("account", "local:alice");
        let source = ProfileSource {
            appearance: &look,
            root,
            mc,
            name: "",
            ram_mb: 4096,
            gc: "G1GC",
            include_worlds: false,
        };
        export_profile(&source, &archive).unwrap();
        import_profile(root, &archive, mc, "Импорт").unwrap();
        let imported = profile_root(root, mc, "Импорт");
        assert_eq!(
            fs::read(imported.join(mc).join("mods/test.jar.disabled")).unwrap(),
            b"disabled mod"
        );
        assert!(!imported.join(mc).join("mods/collective.jar").exists());
        assert!(!imported.join(mc).join("saves").exists());
        let prefs = Properties::load_from(&imported.join(SETTINGS)).unwrap();
        assert_eq!(prefs.get_opt("sceneWorld"), Some("bg4"));
        assert_eq!(prefs.get_opt("theme"), Some(crate::theme::SCENE));
        assert!(prefs.get_opt("account").is_none());
        assert!(import_profile(root, &archive, mc, "Импорт").is_err());
        let source = ProfileSource {
            include_worlds: true,
            ..source
        };
        clone_profile(&source, "Копия", "-ea", Some("java-local")).unwrap();
        let cloned = profile_root(root, mc, "Копия");
        assert_eq!(
            Properties::load_from(&cloned.join(SETTINGS))
                .unwrap()
                .get_opt("sceneWorld"),
            Some("bg4")
        );
        assert_eq!(
            fs::read(cloned.join(mc).join("saves/Мир/level.dat")).unwrap(),
            b"world"
        );
        assert_eq!(
            Properties::load_from(&cloned.join(SETTINGS))
                .unwrap()
                .get("jvmArgs", ""),
            "-ea"
        );
        assert_eq!(
            Properties::load_from(&cloned.join(SETTINGS))
                .unwrap()
                .get("java", ""),
            "java-local"
        );
    }

    #[test]
    fn rename_trash_and_restore_keep_world_and_history() {
        let temp = scratch(&std::env::temp_dir()).unwrap();
        let root = &temp.0;
        let mc = "1.21.11";
        let a = crate::config::create_profile(root, mc, "Сборка").unwrap();
        fs::create_dir_all(a.join(mc).join("saves/World")).unwrap();
        fs::write(a.join(mc).join("saves/World/level.dat"), "save").unwrap();
        for start in 1..=16 {
            PlayHistory::record(
                &a.join(mc),
                PlaySession {
                    start,
                    seconds: 20,
                    success: start % 2 == 0,
                },
            )
            .unwrap();
        }
        let guard = RunningGameGuard::acquire_shared(&a, mc).unwrap();
        assert!(edit(root, mc, "Сборка", &Edit::Trash).is_err());
        drop(guard);
        assert!(edit(root, mc, "", &Edit::Trash).is_err());
        for name in ["сборка", "Новое"] {
            let from = list_profiles(root, mc).pop().unwrap();
            assert_eq!(
                edit(root, mc, &from, &Edit::Rename(name.into())).unwrap(),
                name
            );
        }
        assert_eq!(edit(root, mc, "Новое", &Edit::Trash).unwrap(), "");
        assert!(list_profiles(root, mc).is_empty());
        let old = trash_list(root, mc).pop().unwrap();
        crate::config::create_profile(root, mc, "Новое").unwrap();
        assert!(edit(root, mc, "", &Edit::Restore(old.clone(), "новое".into())).is_err());
        edit(root, mc, "", &Edit::Restore(old, "Копия".into())).unwrap();
        assert!(trash_list(root, mc).is_empty());
        let game = profile_root(root, mc, "Копия").join(mc);
        assert_eq!(
            fs::read(game.join("saves/World/level.dat")).unwrap(),
            b"save"
        );
        let play = PlayHistory::load(&game);
        assert_eq!(
            (play.launches, play.total_seconds, play.recent.len()),
            (16, 320, 12)
        );
        assert_eq!(play.recent[0].start, 16);
    }

    #[test]
    fn edit_refuses_collision_and_upgrades_legacy_path() {
        let temp = scratch(&std::env::temp_dir()).unwrap();
        let root = &temp.0;
        let mc = "1.21.11";
        crate::config::create_profile(root, mc, "Taken").unwrap();
        let legacy = profiles_dir(root, mc).join(hex::encode("Old"));
        fs::create_dir_all(&legacy).unwrap();
        assert!(edit(root, mc, "Old", &Edit::Rename("TAKEN".into())).is_err());
        assert!(edit(root, mc, "Old", &Edit::Rename("Основной профиль".into())).is_err());
        assert!(edit(root, mc, "Old", &Edit::Rename("../abc".into())).is_err());
        assert!(legacy.is_dir());
        edit(root, mc, "Old", &Edit::Rename("New".into())).unwrap();
        assert!(!legacy.exists());
        assert_eq!(list_profiles(root, mc), ["New", "Taken"]);
    }

    #[test]
    fn portable_paths_reject_unsafe_or_managed_entries() {
        for path in [
            "../options.txt",
            "mods/../test.jar",
            "mods/test.jar:other",
            "mods/collective.jar.disabled",
            "config/CON.txt",
        ] {
            assert!(!valid_game_path(path, true), "{path}");
        }
        assert!(valid_game_path("config/Настройки мода.toml", false));
        assert!(!valid_game_path("saves/Мир/level.dat", false));
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn export_rejects_case_collision_and_preserves_backup() {
        let temp = scratch(&std::env::temp_dir()).unwrap();
        let root = &temp.0;
        let mc = "1.21.11";
        let cfg = root.join(mc).join("config");
        fs::create_dir_all(&cfg).unwrap();
        for name in ["A.txt", "a.txt"] {
            fs::write(cfg.join(name), name).unwrap();
        }
        let src = ProfileSource {
            appearance: &Properties::default(),
            root,
            mc,
            name: "",
            ram_mb: 2048,
            gc: "G1GC",
            include_worlds: false,
        };
        let zip = root.join("out.zip");
        if fs::read_dir(&cfg).unwrap().count() != 2 {
            return;
        }
        fs::write(&zip, b"previous").unwrap();
        let err = export_profile(&src, &zip).unwrap_err();
        assert!(err.contains("A.txt") && err.contains("a.txt"));
        assert_eq!(fs::read(zip).unwrap(), b"previous");
    }

    #[test]
    fn unavailable_source_preserves_backup() {
        let t = scratch(&std::env::temp_dir()).unwrap();
        let root = &t.0;
        let mc = "1.21.11";
        let output = root.join("backup.zip");
        let s = ProfileSource {
            root,
            mc,
            name: "Gone",
            ram_mb: 4096,
            gc: "G1GC",
            include_worlds: true,
            appearance: &Properties::default(),
        };
        fs::write(&output, b"OLD").unwrap();
        assert!(export_profile(&s, &output).is_err());
        assert!(clone_profile(&s, "Copy", "", None).is_err());
        assert!(!profile_root(root, mc, s.name).exists());
        assert_eq!(fs::read(&output).unwrap(), b"OLD");
        #[cfg(unix)]
        {
            let s = ProfileSource { name: "", ..s };
            fs::create_dir_all(root.join(mc)).unwrap();
            fs::create_dir_all(root.join("worlds/Test")).unwrap();
            std::os::unix::fs::symlink(root.join("worlds"), root.join(mc).join("saves")).unwrap();
            assert!(export_profile(&s, &output).unwrap_err().contains("saves"));
            assert!(clone_profile(&s, "Copy", "", None).is_err());
            assert_eq!(fs::read(&output).unwrap(), b"OLD");
        }
    }
    #[test]
    fn import_directory_entries() {
        let t = scratch(&std::env::temp_dir()).unwrap();
        let root = &t.0;
        let mc = "1.21.11";
        let output = root.join("backup.zip");
        let mut z = ZipWriter::new(File::create(&output).unwrap());
        let opt = SimpleFileOptions::default();
        z.start_file(MANIFEST, opt).unwrap();
        z.write_all(br#"{"format":1,"name":"X","minecraft":"1.21.11","ram_mb":4096,"gc":"G1GC"}"#)
            .unwrap();
        z.add_directory("config/", opt).unwrap();
        z.start_file("config/example", opt).unwrap();
        z.write_all(b"ok").unwrap();
        z.finish().unwrap();
        import_profile(root, &output, mc, "Copy").unwrap();
        assert_eq!(
            fs::read(
                profile_root(root, mc, "Copy")
                    .join(mc)
                    .join("config/example")
            )
            .unwrap(),
            b"ok"
        );
    }
}
