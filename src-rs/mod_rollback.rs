use crate::config::managed_files;
use crate::launcher::unique_stamp;
use crate::lock::{with_install_lock, RunningGameGuard};
use crate::modrinth::sha512_file;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Component, Path, PathBuf};

const DIR: &str = ".collective-mod-backups";

#[derive(Serialize, Deserialize)]
pub(crate) struct ChangedMod {
    pub name: String,
    pub hash: String,
}

#[derive(Serialize, Deserialize)]
struct Record {
    previous: ChangedMod,
    installed: Vec<ChangedMod>,
}

pub(crate) struct PendingBackup {
    path: PathBuf,
    final_path: PathBuf,
    preserve: bool,
}

impl Drop for PendingBackup {
    fn drop(&mut self) {
        if !self.preserve {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

fn io_error(error: impl std::fmt::Display) -> String {
    format!("Ошибка отката модов: {error}")
}

fn mod_path(dir: &Path, name: &str) -> Result<PathBuf, String> {
    let mut components = Path::new(name).components();
    let lower = name.to_ascii_lowercase();
    let base = lower.strip_suffix(".disabled").unwrap_or(&lower);
    if matches!(components.next(), Some(Component::Normal(_)))
        && components.next().is_none()
        && !name.contains(['/', '\\', ':'])
        && base.ends_with(".jar")
        && !managed_files().contains_key(base)
    {
        Ok(dir.join(name))
    } else {
        Err("Недопустимое имя файла в точке отката".into())
    }
}

impl PendingBackup {
    pub fn create(
        mods: &Path,
        previous: ChangedMod,
        installed: Vec<ChangedMod>,
    ) -> Result<Self, String> {
        let parent = mods.with_file_name(DIR);
        fs::create_dir_all(&parent).map_err(io_error)?;
        let id = unique_stamp();
        let path = parent.join(format!(".pending-{id}"));
        fs::create_dir(&path).map_err(io_error)?;
        let backup = Self {
            path,
            final_path: parent.join(id),
            preserve: false,
        };
        let current = mod_path(mods, &previous.name)?;
        for file in &installed {
            mod_path(mods, &file.name)?;
        }
        fs::copy(current, backup.path.join("previous.jar")).map_err(io_error)?;
        if !matches_hash(&backup.path.join("previous.jar"), &previous.hash) {
            return Err("Исходный мод изменился при создании копии".into());
        }
        let record = Record {
            previous,
            installed,
        };
        fs::write(
            backup.path.join("record.json"),
            serde_json::to_vec(&record).map_err(io_error)?,
        )
        .map_err(io_error)?;
        Ok(backup)
    }

    pub fn publish(mut self, mods: &Path) -> Result<(), String> {
        if let Err(error) = fs::rename(&self.path, &self.final_path) {
            if let Err(restore_error) = restore(&self.path, mods) {
                self.preserve = true;
                return Err(format!(
                    "Не удалось сохранить точку отката: {error}. {restore_error}. Копия: {}",
                    self.path.display()
                ));
            }
            return Err(io_error(error));
        }
        Ok(())
    }
}

fn latest(root: &Path, mc: &str) -> Option<PathBuf> {
    fs::read_dir(root.join(mc).join(DIR))
        .ok()?
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
        .map(|entry| entry.path())
        .max()
}

pub fn available(root: &Path, mc: &str) -> bool {
    latest(root, mc).is_some()
}

pub fn rollback(root: &Path, mc: &str) -> Result<(), String> {
    with_install_lock(root, || {
        RunningGameGuard::ensure_not_running(root, mc)?;
        let backup = latest(root, mc).ok_or("Нет сохранённого обновления для отката")?;
        crate::snapshots::capture_locked(root, mc, "Перед откатом обновления")?;
        restore(&backup, &root.join(mc).join("mods"))
    })
}

fn matches_hash(path: &Path, hash: &str) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file())
        && sha512_file(path).is_ok_and(|actual| actual == hash)
}

// Update records list the replacement first, then newly installed dependencies.
// Check both the restored version and other mods, including disabled ones.
fn check_dependency_users(mods: &Path, files: &[PathBuf], previous: &Path) -> Result<(), String> {
    let mut provided = std::collections::HashMap::new();
    for dep in files.iter().skip(1) {
        let Some(meta) = crate::launcher::fabric_metadata(dep) else {
            continue;
        };
        for id in std::iter::once(&meta["id"])
            .chain(meta["provides"].as_array().into_iter().flatten())
            .filter_map(|v| v.as_str())
        {
            provided.insert(id.to_owned(), dep);
        }
    }
    if provided.is_empty() {
        return Ok(());
    }
    let mut remaining = vec![previous.to_owned()];
    for entry in fs::read_dir(mods).map_err(io_error)? {
        let path = entry.map_err(io_error)?.path();
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase();
        if (name.ends_with(".jar") || name.ends_with(".jar.disabled")) && !files.contains(&path) {
            remaining.push(path);
        }
    }
    for path in remaining {
        let Some(meta) = crate::launcher::fabric_metadata(&path) else {
            continue;
        };
        if let Some(deps) = meta["depends"].as_object() {
            for id in deps.keys() {
                if let Some(dep) = provided.get(id) {
                    return Err(format!(
                        "Откат остановлен. Моду {} нужна зависимость {id} из {}.",
                        meta["id"].as_str().unwrap_or("?"),
                        dep.display()
                    ));
                }
            }
        }
    }
    Ok(())
}

fn restore(backup: &Path, mods: &Path) -> Result<(), String> {
    let record: Record =
        serde_json::from_slice(&fs::read(backup.join("record.json")).map_err(io_error)?)
            .map_err(io_error)?;
    let old_dest = mod_path(mods, &record.previous.name)?;
    let previous = backup.join("previous.jar");
    let mut files = Vec::new();
    for installed in &record.installed {
        let path = mod_path(mods, &installed.name)?;
        if !matches_hash(&path, &installed.hash) {
            return Err(format!("После обновления файл {} изменился. Верни его в состояние после обновления и повтори откат.", installed.name));
        }
        files.push(path);
    }
    if !matches_hash(&previous, &record.previous.hash)
        || (fs::symlink_metadata(&old_dest).is_ok()
            && !record
                .installed
                .iter()
                .any(|file| file.name.eq_ignore_ascii_case(&record.previous.name)))
    {
        return Err("Исходный файл изменился или его имя занято. Откат не выполнен.".into());
    }

    check_dependency_users(mods, &files, &previous)?;
    let staged = backup.join(format!(".restore-{}", unique_stamp()));
    fs::create_dir(&staged).map_err(io_error)?;
    let staged_old = staged.join("previous");
    fs::copy(previous, &staged_old).map_err(io_error)?;
    let mut moved = Vec::new();
    let result = (|| {
        for (index, path) in files.into_iter().enumerate() {
            let dest = staged.join(index.to_string());
            fs::rename(&path, &dest)?;
            moved.push((path, dest));
        }
        fs::rename(&staged_old, &old_dest)
    })();
    if let Err(err) = result {
        let mut failure = None;
        for (path, staged_file) in moved.into_iter().rev() {
            if let Err(restore_error) = fs::rename(&staged_file, &path) {
                failure = Some(format!(
                    "Не удалось вернуть {}: {restore_error}",
                    path.display()
                ));
            }
        }
        if let Some(failure) = failure {
            return Err(io_error(format!(
                "{err}. {failure}. Копии: {}",
                staged.display()
            )));
        }
        let _ = fs::remove_dir_all(staged);
        return Err(io_error(err));
    }
    fs::remove_dir_all(backup).map_err(io_error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rollback_blocks_removal_of_shared_dependency() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(unique_stamp());
        fs::create_dir_all(&dir).unwrap();
        let dep = dir.join("dep.jar");
        let user = dir.join("user.jar");
        for (path, meta) in [
            (&dep, r#"{"id":"lib","provides":["alias"]}"#),
            (&user, r#"{"id":"other","depends":{"alias":"*"}}"#),
        ] {
            let mut jar = zip::ZipWriter::new(fs::File::create(path).unwrap());
            jar.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())
                .unwrap();
            jar.write_all(meta.as_bytes()).unwrap();
            jar.finish().unwrap();
        }
        let files = [dir.join("updated.jar"), dep];
        assert!(
            check_dependency_users(&dir, &files, &dir.join("previous.jar"))
                .unwrap_err()
                .contains("other")
        );
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn rollback_restores_updated_mod_and_preserves_unrelated_changes() {
        let root = std::env::temp_dir().join(format!("collective-rollback-{}", unique_stamp()));
        let mc = "1.21.11";
        let mods = root.join(mc).join("mods");
        fs::create_dir_all(&mods).unwrap();
        let old = mods.join("old.jar.disabled");
        let new = mods.join("new.jar.disabled");
        let dep = mods.join("new-dependency.jar");
        fs::write(&old, b"old version").unwrap();
        let payload = |name, path: &Path| ChangedMod {
            name,
            hash: sha512_file(path).unwrap(),
        };
        fs::write(&new, b"new version").unwrap();
        fs::write(&dep, b"new dependency").unwrap();
        let backup = PendingBackup::create(
            &mods,
            payload("old.jar.disabled".into(), &old),
            vec![
                payload("new.jar.disabled".into(), &new),
                payload("new-dependency.jar".into(), &dep),
            ],
        )
        .unwrap();
        fs::remove_file(&old).unwrap();
        backup.publish(&mods).unwrap();
        fs::write(mods.join("unrelated.jar"), b"user modification").unwrap();
        fs::write(&dep, b"modified dependency").unwrap();
        assert!(rollback(&root, mc).is_err());
        assert!(new.is_file() && dep.is_file() && !old.exists());
        fs::write(&dep, b"new dependency").unwrap();
        rollback(&root, mc).unwrap();
        assert_eq!(fs::read(old).unwrap(), b"old version");
        assert!(!new.exists() && !dep.exists() && mods.join("unrelated.jar").is_file());
        assert!(!available(&root, mc));
        let _ = fs::remove_dir_all(root);
    }
}
