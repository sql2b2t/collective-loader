//! Reproduce a crash in a separate game directory and remember known-good file states.
use crate::launcher::{fabric_metadata, unique_stamp};
use crate::lock::with_install_lock;
use crate::modrinth::{list_installed_content, sha512_file, ContentKind, InstalledMod};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

const STATE: &str = ".last-success-mods.json";
type Manifest = BTreeMap<String, String>;

fn enabled(items: &[InstalledMod]) -> impl Iterator<Item = &InstalledMod> {
    items.iter().filter(|m| !m.managed && m.enabled)
}

pub fn remember(game: &Path) -> Result<(), String> {
    let root = game.parent().ok_or("Нет папки профиля")?;
    let mc = game
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("Нет версии")?;
    let items = list_installed_content(root, mc, ContentKind::Mod)?;
    let mut files = Manifest::new();
    for m in enabled(&items) {
        files.insert(m.filename.clone(), sha512_file(&m.path)?);
    }
    let temp = game.join(format!(".last-success-{}.tmp", unique_stamp()));
    let data = serde_json::to_vec(&files).map_err(|e| e.to_string())?;
    fs::write(&temp, data)
        .and_then(|_| fs::rename(&temp, game.join(STATE)))
        .map_err(|e| {
            let _ = fs::remove_file(temp);
            e.to_string()
        })
}

pub fn restore_plan(root: &Path, mc: &str) -> Result<Vec<InstalledMod>, String> {
    let data = fs::read(root.join(mc).join(STATE))
        .map_err(|_| "Нет списка после успешного запуска. Запусти игру и выйди из неё штатно.")?;
    let mut required: Manifest = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
    let mut changes = Vec::new();
    for item in list_installed_content(root, mc, ContentKind::Mod)?
        .into_iter()
        .filter(|m| !m.managed)
    {
        let name = if item.enabled {
            &item.filename
        } else {
            &item.filename[..item.filename.len() - 9]
        };
        let expected = required.remove(name);
        if let Some(hash) = &expected {
            if sha512_file(&item.path)? != *hash {
                return Err(format!(
                    "Содержимое {name} изменилось. Сначала откати обновление мода."
                ));
            }
        }
        if item.enabled != expected.is_some() {
            changes.push(item);
        }
    }
    if !required.is_empty() {
        return Err(format!(
            "Сначала верни файлы из последнего успешного запуска: {}",
            required.into_keys().collect::<Vec<_>>().join(", ")
        ));
    }
    Ok(changes)
}

#[derive(Clone)]
pub struct Probe {
    pub root: PathBuf,
    pub mc: String,
    pub files: Vec<String>,
    other: Vec<String>,
    pub first: bool,
    pub result: Option<bool>,
}
impl Probe {
    pub fn new(root: PathBuf, mc: String, items: &[InstalledMod]) -> Self {
        Self {
            root,
            mc,
            files: enabled(items).map(|m| m.filename.clone()).collect(),
            other: Vec::new(),
            first: true,
            result: None,
        }
    }
    pub fn answer(&mut self, failed: bool) -> Option<String> {
        self.result = None;
        if failed {
            if self.files.len() == 1 {
                return Some(format!("Сбой повторился с {} и его зависимостями. Проверь версии этой группы и сравни с запуском без модов.",self.files[0]));
            }
            self.other = self.files.split_off(self.files.len().div_ceil(2));
        } else if self.first {
            return Some("В чистой папке с модами сбой не повторился. Проверь настройки, миры и паки исходного профиля.".into());
        } else if self.other.is_empty() {
            return Some("По отдельности обе группы работают. Возможен конфликт между группами или непостоянный сбой.".into());
        } else {
            self.files = std::mem::take(&mut self.other);
        }
        self.first = false;
        None
    }
    pub fn stage(&self, dest: &Path) -> Result<(), String> {
        with_install_lock(&self.root, || {
            let items = list_installed_content(&self.root, &self.mc, ContentKind::Mod)?;
            let mut providers = BTreeMap::new();
            let mut dependencies = BTreeMap::new();
            for m in enabled(&items) {
                let Some(meta) = fabric_metadata(&m.path) else {
                    return Err(format!("У {} нет метаданных Fabric", m.filename));
                };
                for key in std::iter::once(&meta["id"])
                    .chain(meta["provides"].as_array().into_iter().flatten())
                    .filter_map(|s| s.as_str())
                {
                    providers.insert(key.to_string(), m.filename.clone());
                }
                let deps = meta["depends"]
                    .as_object()
                    .into_iter()
                    .flat_map(|o| o.keys().cloned())
                    .collect::<Vec<_>>();
                dependencies.insert(m.filename.clone(), deps);
            }
            let mut stack = self.files.clone();
            let mut processed = HashSet::new();
            let folder = dest.join(&self.mc).join("mods");
            fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
            while let Some(file) = stack.pop() {
                if !processed.insert(file.clone()) {
                    continue;
                }
                let deps = dependencies
                    .get(&file)
                    .ok_or("Состав профиля изменился. Начни проверку заново.")?;
                stack.extend(deps.iter().filter_map(|s| providers.get(s)).cloned());
                fs::copy(
                    self.root.join(&self.mc).join("mods").join(&file),
                    folder.join(&file),
                )
                .map_err(|e| format!("{file}: {e}"))?;
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn both_halves_must_be_checked_before_blame() {
        let mut p = Probe::new(PathBuf::new(), String::new(), &[]);
        p.files = vec!["A".into(), "B".into()];
        assert!(p.answer(true).is_none());
        assert_eq!(p.files, ["A"]);
        assert!(p.answer(false).is_none());
        assert_eq!(p.files, ["B"]);
        assert!(p.answer(false).unwrap().contains("конфликт"));
    }
    #[test]
    fn restore_never_substitutes_changed_files() {
        let root = std::env::temp_dir().join(unique_stamp());
        let mc = "1.21.11";
        let game = root.join(mc);
        let mods = game.join("mods");
        fs::create_dir_all(&mods).unwrap();
        let jar = mods.join("a.jar");
        fs::write(&jar, b"old").unwrap();
        remember(&game).unwrap();
        fs::rename(&jar, mods.join("a.jar.disabled")).unwrap();
        fs::write(mods.join("b.jar"), b"new").unwrap();
        assert_eq!(restore_plan(&root, mc).unwrap().len(), 2);
        fs::write(mods.join("a.jar.disabled"), b"changed").unwrap();
        assert!(restore_plan(&root, mc).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
