use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug)]
pub struct Target {
    pub mc: &'static str,
    pub loader: &'static str,
    pub api: &'static str,
    pub api_hash: &'static str,
    pub baritone: &'static str,
    pub bar_hash: &'static str,
    pub java: u32,
}

pub const TARGETS: &[Target] = &[
    Target {
        mc: "1.21.4",
        loader: "0.19.5",
        api: "0.119.4+1.21.4",
        api_hash: "d183bacb845167f09264c2f90322b7ecffe8826debda6f60e597889264bef4af",
        baritone: "https://raw.githubusercontent.com/m1919810/SlimefunHelper/1.21.4/libs/baritone-meteor-1.21.4.jar",
        bar_hash: "6b50dba3a709a795432a90940f2aed9f323de72d493595169f6fd3c6baf4ddf9",
        java: 21,
    },
    Target {
        mc: "1.21.11",
        loader: "0.19.5",
        api: "0.141.6+1.21.11",
        api_hash: "bdff7fd7e220085cfad2ff9b1f40dde6534ae0b96cf378f97a374bc54cb9ed0f",
        baritone: "https://raw.githubusercontent.com/m1919810/SlimefunHelper/1.21.11/libs/baritone-meteor-1.21.11.jar",
        bar_hash: "3e8c7ab86b7c0148f8711ca2e7cb608712dbc2a97253de0f131ec3db41a2bd3c",
        java: 21,
    },
    Target {
        mc: "26.2",
        loader: "0.20.1",
        api: "0.161.0+26.2",
        api_hash: "e5b858ceb13290c274e31cb888ff5a1a40cb91067e7ffab0b5b775aec51e216a",
        baritone: "https://github.com/cabaletta/baritone/releases/download/v1.19.0/baritone-api-fabric-1.19.0.jar",
        bar_hash: "eca6e2fdf43c6657fe9fea10a8f9a7572d78dc91ad389b998b808bd28fa5b5d1",
        java: 25,
    },
];

pub fn find_target(mc: &str) -> Option<&'static Target> {
    TARGETS.iter().find(|t| t.mc == mc)
}

pub fn managed_files() -> HashMap<&'static str, &'static str> {
    HashMap::from([
        ("collective.jar", "collective"),
        ("baritone.jar", "baritone"),
        ("fabric-api.jar", "fabric-api"),
    ])
}

pub fn managed_file_allows_id(lower_filename: &str, found_id: Option<&str>) -> bool {
    matches!(
        (lower_filename, found_id),
        ("collective.jar", Some("collective"))
            | (
                "baritone.jar",
                Some("baritone" | "baritone-meteor" | "baritone-api")
            )
            | ("fabric-api.jar", Some("fabric-api"))
    )
}

pub fn managed_ids() -> HashSet<&'static str> {
    HashSet::from([
        "collective",
        "baritone",
        "baritone-meteor",
        "baritone-api",
        "fabric-api",
        "fabric-language-kotlin",
    ])
}

pub fn default_root_dir() -> PathBuf {
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    let current = home.join(".collective-loader");
    let legacy = home.join(".collective-launcher");
    if !current.exists() && legacy.is_dir() {
        return legacy;
    }
    current
}

pub fn profiles_dir(root: &Path, mc: &str) -> PathBuf {
    root.join("profiles").join(mc)
}

/// File inside a profile directory that stores the profile's display name.
pub const PROFILE_NAME_FILE: &str = "profile-name.txt";

/// Legacy layout: the directory name is the hex-encoded UTF-8 name. Cyrillic names
/// produced ~190-character folders, which risks MAX_PATH on Windows.
fn legacy_profile_dir_name(name: &str) -> String {
    hex::encode(name.as_bytes())
}

/// Short, deterministic on-disk ID. Case-insensitive so "Test" and "test" collide.
fn short_profile_dir_name(name: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(name.to_lowercase().as_bytes());
    format!("p-{}", &hex::encode(digest)[..16])
}

pub fn profile_root(root: &Path, mc: &str, name: &str) -> PathBuf {
    if name.is_empty() {
        return root.to_path_buf();
    }
    let dir = profiles_dir(root, mc);
    let legacy = dir.join(legacy_profile_dir_name(name));
    if legacy.is_dir() {
        legacy
    } else {
        dir.join(short_profile_dir_name(name))
    }
}

/// Creates a new named profile directory and records its display name.
pub fn create_profile(root: &Path, mc: &str, name: &str) -> Result<PathBuf, String> {
    crate::lock::with_install_lock(root, || create_profile_locked(root, mc, name))
}

fn create_profile_locked(root: &Path, mc: &str, name: &str) -> Result<PathBuf, String> {
    if !valid_profile_name(name) {
        return Err("Недопустимое имя профиля".into());
    }
    let lower = name.to_lowercase();
    if list_profiles(root, mc)
        .iter()
        .any(|existing| existing.to_lowercase() == lower)
    {
        return Err(format!("Профиль «{name}» уже существует"));
    }
    let dir = profiles_dir(root, mc).join(short_profile_dir_name(name));
    fs::create_dir_all(profiles_dir(root, mc))
        .and_then(|()| fs::create_dir(&dir))
        .map_err(|err| {
            if err.kind() == std::io::ErrorKind::AlreadyExists {
                format!("Профиль «{name}» уже существует")
            } else {
                format!("Не удалось создать профиль: {err}")
            }
        })?;
    if let Err(err) = fs::write(dir.join(PROFILE_NAME_FILE), name.as_bytes()) {
        let _ = fs::remove_dir_all(&dir);
        return Err(format!("Не удалось создать профиль: {err}"));
    }
    Ok(dir)
}

pub fn valid_profile_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= 24
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
}

pub fn list_profiles(root: &Path, mc: &str) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(profiles_dir(root, mc))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| {
            let encoded = entry.file_name();
            let raw = encoded.to_str()?;
            if raw.starts_with("p-") {
                let name = fs::read_to_string(entry.path().join(PROFILE_NAME_FILE)).ok()?;
                let name = name.trim().to_string();
                return (valid_profile_name(&name) && short_profile_dir_name(&name) == raw)
                    .then_some(name);
            }
            let name = String::from_utf8(hex::decode(raw).ok()?).ok()?;
            (valid_profile_name(&name) && legacy_profile_dir_name(&name) == raw).then_some(name)
        })
        .collect();
    names.sort_by_key(|name| name.to_lowercase());
    names.dedup_by_key(|name| name.to_lowercase());
    names
}

pub fn settings_file_path() -> PathBuf {
    default_root_dir().join("launcher.properties")
}

#[derive(Clone, Debug, Default)]
pub struct Properties {
    pub(crate) write_blocked: bool,
    entries: BTreeMap<String, String>,
}

impl Properties {
    pub fn load_from(path: &Path) -> Result<Self, String> {
        let mut props = Self::default();
        if !path.try_exists().map_err(|e| e.to_string())? {
            return Ok(props);
        }
        let bytes = fs::read(path)
            .map_err(|e| format!("Не удалось прочитать настройки {}: {e}", path.display()))?;
        let content = String::from_utf8(bytes).map_err(|_| {
            format!(
                "Файл настроек {} повреждён (некорректная кодировка UTF-8)",
                path.display()
            )
        })?;

        let logical_lines = join_logical_lines(&content);
        for raw_line in logical_lines {
            let line = raw_line.trim_start();
            if line.is_empty() || line.starts_with('#') || line.starts_with('!') {
                continue;
            }
            if let Some((k, v)) = split_property_line(line) {
                props.entries.insert(unescape_prop(k), unescape_prop(v));
            } else {
                props
                    .entries
                    .insert(unescape_prop(line.trim_end()), String::new());
            }
        }
        Ok(props)
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if self.write_blocked {
            return Err("Запись настроек заблокирована. Проверь доступ к исходному файлу и перезапусти лаунчер.".into());
        }
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent)
            .map_err(|e| format!("Не удалось создать каталог настроек: {e}"))?;

        let mut out = String::from("#Collective\n");
        for (k, v) in &self.entries {
            out.push_str(&escape_prop_key(k));
            out.push('=');
            out.push_str(&escape_prop_val(v));
            out.push('\n');
        }

        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let file_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("launcher.properties");
        let tmp_path = parent.join(format!(".{file_name}.{}.{seq}.tmp", std::process::id()));

        let write_res: Result<(), String> = (|| {
            let mut file = OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&tmp_path)
                .map_err(|e| format!("Не удалось создать временный файл настроек: {e}"))?;
            file.write_all(out.as_bytes())
                .map_err(|e| format!("Не удалось записать настройки: {e}"))?;
            file.sync_all()
                .map_err(|e| format!("Не удалось сбросить буфер настроек на диск: {e}"))?;
            drop(file);
            replace_file_atomic(&tmp_path, path)
                .map_err(|e| format!("Не удалось сохранить настройки: {e}"))?;
            Ok(())
        })();

        if write_res.is_err() {
            let _ = fs::remove_file(&tmp_path);
        }
        write_res
    }

    pub fn get(&self, key: &str, default: &str) -> String {
        self.entries
            .get(key)
            .cloned()
            .unwrap_or_else(|| default.to_string())
    }

    pub fn get_opt(&self, key: &str) -> Option<&str> {
        self.entries.get(key).map(|s| s.as_str())
    }

    pub fn set(&mut self, key: impl Into<String>, value: impl Into<String>) {
        self.entries.insert(key.into(), value.into());
    }

    pub fn remove(&mut self, key: &str) {
        self.entries.remove(key);
    }
}

pub fn replace_file_atomic(tmp_path: &Path, dest_path: &Path) -> Result<(), std::io::Error> {
    match fs::rename(tmp_path, dest_path) {
        Ok(()) => Ok(()),
        Err(err) => {
            #[cfg(windows)]
            {
                if dest_path.exists() {
                    let _ = fs::remove_file(dest_path);
                    if fs::rename(tmp_path, dest_path).is_ok() {
                        return Ok(());
                    }
                }
            }
            Err(err)
        }
    }
}

fn join_logical_lines(content: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut continuing = false;
    for raw in content.lines() {
        let stripped = raw.strip_suffix('\r').unwrap_or(raw);
        let segment = if continuing {
            stripped.trim_start()
        } else {
            stripped
        };

        if !continuing {
            let trimmed = segment.trim_start();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('!') {
                lines.push(stripped.to_string());
                continue;
            }
        }

        let backslashes = segment.chars().rev().take_while(|&c| c == '\\').count();
        if backslashes % 2 == 1 {
            let without_bs = &segment[..segment.len() - 1];
            current.push_str(without_bs);
            continuing = true;
        } else {
            current.push_str(segment);
            lines.push(std::mem::take(&mut current));
            continuing = false;
        }
    }
    if continuing {
        lines.push(current);
    }
    lines
}

fn split_property_line(line: &str) -> Option<(&str, &str)> {
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '=' || ch == ':' {
            let key = line[..idx].trim_end();
            let val = line[idx + ch.len_utf8()..].trim_start();
            return Some((key, val));
        }
    }
    None
}

fn unescape_prop(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('f') => out.push('\x0c'),
                Some('u') => {
                    let hex: String = chars.by_ref().take(4).collect();
                    if let Ok(code) = u16::from_str_radix(&hex, 16) {
                        if (0xD800..=0xDBFF).contains(&code) {
                            // Check for UTF-16 low surrogate pair `\uXXXX`
                            let mut clone = chars.clone();
                            if clone.next() == Some('\\') && clone.next() == Some('u') {
                                let low_hex: String = clone.by_ref().take(4).collect();
                                if let Ok(low) = u16::from_str_radix(&low_hex, 16) {
                                    if (0xDC00..=0xDFFF).contains(&low) {
                                        let cp = 0x10000
                                            + (((code as u32 - 0xD800) << 10)
                                                | (low as u32 - 0xDC00));
                                        if let Some(ch) = char::from_u32(cp) {
                                            out.push(ch);
                                            chars = clone;
                                            continue;
                                        }
                                    }
                                }
                            }
                        }
                        if let Some(ch) = char::from_u32(code as u32) {
                            out.push(ch);
                        }
                    }
                }
                Some(other) => out.push(other),
                None => break,
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn escape_prop_key(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '=' => out.push_str("\\="),
            ':' => out.push_str("\\:"),
            ' ' => out.push_str("\\ "),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(c),
        }
    }
    out
}

fn escape_prop_val(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for (i, c) in s.chars().enumerate() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ' ' if i == 0 => out.push_str("\\ "),
            _ => out.push(c),
        }
    }
    out
}

#[test]
fn blocked_settings_cannot_overwrite_original() {
    let path = std::env::temp_dir().join(crate::launcher::unique_stamp());
    fs::write(&path, [0xff]).unwrap();
    let props = Properties {
        write_blocked: true,
        ..Default::default()
    };
    assert!(props.clone().save_to(&path).is_err());
    assert_eq!(fs::read(&path).unwrap(), [0xff]);
    fs::remove_file(path).unwrap();
}
