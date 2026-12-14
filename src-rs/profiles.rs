use crate::config::{
    find_target, list_profiles, managed_files, profile_root, profiles_dir, valid_profile_name,
    Properties, PROFILE_NAME_FILE,
};
use crate::lock::{with_install_lock, RunningGameGuard};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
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

#[derive(Serialize, Deserialize)]
struct Manifest {
    format: u32,
    name: String,
    minecraft: String,
    ram_mb: u32,
    gc: String,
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
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(error(err)),
        };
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
) -> Result<(), String> {
    let mut props = Properties::default();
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
}

pub fn clone_profile(
    source: &ProfileSource<'_>,
    name: &str,
    jvm_args: &str,
    custom_java: Option<&str>,
) -> Result<(), String> {
    let stage = scratch(&profiles_dir(source.root, source.mc))?;
    let src = profile_root(source.root, source.mc, source.name);
    with_install_lock(&src, || {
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
    )?;
    install_profile(source.root, source.mc, name, &stage.0)
}

pub fn export_profile(source: &ProfileSource<'_>, output: &Path) -> Result<(), String> {
    let parent = output.parent().ok_or("Некорректный путь архива")?;
    let src = profile_root(source.root, source.mc, source.name);
    if let Ok(game) = dunce::canonicalize(src.join(source.mc)) {
        if dunce::canonicalize(parent).is_ok_and(|parent| parent.starts_with(game)) {
            return Err("Сохрани архив за пределами папки игры".into());
        }
    }
    let stage = scratch(parent)?;
    let zip_path = stage.0.join("profile.zip");
    with_install_lock(&src, || {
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
                io::copy(&mut File::open(path).map_err(error)?, &mut zip).map_err(error)?;
                Ok(())
            },
        )?;
        zip.finish().map_err(error)?;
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
    profile_settings(&stage.0, manifest.ram_mb, &manifest.gc, None, None)?;
    install_profile(root, mc, name, &stage.0)
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let source = ProfileSource {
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
        assert!(import_profile(root, &archive, mc, "Импорт").is_err());
        let source = ProfileSource {
            include_worlds: true,
            ..source
        };
        clone_profile(&source, "Копия", "-ea", Some("java-local")).unwrap();
        let cloned = profile_root(root, mc, "Копия");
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
}
