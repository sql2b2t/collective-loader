//! Operations on the selected profile. No network calls or UI work under the file lock.
use crate::config::{managed_files, managed_ids};
use crate::launcher::{fabric_metadata, fabric_mod_id, unique_stamp};
use crate::lock::{with_install_lock, RunningGameGuard};
use crate::modrinth::{list_installed_content, ContentKind, InstalledMod};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Cursor, Read, Seek};
use std::path::{Path, PathBuf};

fn publish_import(
    tmp: &Path,
    dest: &Path,
    link: impl FnOnce(&Path, &Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    match link(tmp, dest) {
        Ok(()) => return Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Err(e),
        Err(_) => {}
    }
    copy_import(fs::File::open(tmp)?, dest)
}

fn copy_import(mut input: impl Read, dest: &Path) -> std::io::Result<()> {
    let mut output = fs::File::create_new(dest)?;
    let result = std::io::copy(&mut input, &mut output).and_then(|_| output.sync_all());
    drop(output);
    if result.is_err() {
        let _ = fs::remove_file(dest);
    }
    result
}

pub fn import_jars(root: &Path, mc: &str, paths: &[PathBuf]) -> Result<String, String> {
    with_install_lock(root, || {
        RunningGameGuard::ensure_not_running(root, mc)?;
        crate::snapshots::recover_locked(root, mc)?;
        let dir = root.join(mc).join("mods");
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let existing = list_installed_content(root, mc, ContentKind::Mod)?;
        let mut ids: HashSet<_> = existing
            .iter()
            .filter_map(|m| fabric_mod_id(&m.path))
            .collect();
        let mut names: HashSet<_> = existing
            .iter()
            .map(|m| {
                m.filename
                    .to_lowercase()
                    .trim_end_matches(".disabled")
                    .to_owned()
            })
            .collect();
        let mut pending = Vec::new();
        for src in paths {
            let name = src
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or("Недопустимое имя файла")?;
            let key = name.to_lowercase();
            if !crate::snapshots::safe_name(name)
                || !key.ends_with(".jar")
                || managed_files().contains_key(key.as_str())
                || !names.insert(key)
            {
                return Err(format!("Имя занято или не подходит для мода: {name}"));
            }
            let id = fabric_mod_id(src)
                .ok_or_else(|| format!("{name} не содержит метаданные Fabric"))?;
            if managed_ids().contains(id.to_ascii_lowercase().as_str()) || !ids.insert(id.clone()) {
                return Err(format!("Мод {id} уже есть в профиле или входит в сборку"));
            }
            pending.push((src, dir.join(name), id));
        }
        if !pending.is_empty() {
            crate::snapshots::capture_locked(root, mc, "Перед импортом модов")?;
        }
        let mut created = Vec::new();
        for (src, dest, id) in pending {
            let tmp = dir.join(format!(".modrinth-{}", unique_stamp()));
            let result = fs::File::create_new(&tmp)
                .map_err(|e| e.to_string())
                .and_then(|mut output| {
                    let copied = fs::File::open(src)
                        .and_then(|mut input| std::io::copy(&mut input, &mut output));
                    drop(output);
                    let result = (|| {
                        copied.map_err(|e| e.to_string())?;
                        if fabric_mod_id(&tmp).as_ref() != Some(&id) {
                            return Err("Файл изменился во время импорта".to_string());
                        }
                        publish_import(&tmp, &dest, |a, b| fs::hard_link(a, b))
                            .map_err(|e| format!("Ошибка импорта {id}: {e}"))
                    })();
                    let _ = fs::remove_file(tmp);
                    result
                });
            if let Err(e) = result {
                for file in created {
                    let _ = fs::remove_file(file);
                }
                return Err(e);
            }
            created.push(dest);
        }
        Ok(format!(
            "Добавлено модов: {} — {}",
            paths.len(),
            paths
                .iter()
                .filter_map(|p| p.file_name()?.to_str())
                .collect::<Vec<_>>()
                .join(", ")
        ))
    })
}

pub fn toggle_group(root: &Path, mc: &str, items: &[InstalledMod]) -> Result<String, String> {
    with_install_lock(root, || {
        RunningGameGuard::ensure_not_running(root, mc)?;
        crate::snapshots::recover_locked(root, mc)?;
        let current = list_installed_content(root, mc, ContentKind::Mod)?;
        let mut tasks = Vec::new();
        let mut targets = HashSet::new();
        let mut selected = HashSet::new();
        for item in items {
            if !selected.insert(item.path.clone())
                || item.managed
                || !current.iter().any(|m| {
                    m.path == item.path
                        && m.filename == item.filename
                        && m.enabled == item.enabled
                        && !m.managed
                })
                || !fs::symlink_metadata(&item.path).is_ok_and(|m| m.is_file())
            {
                return Err("Список модов изменился. Обнови его.".into());
            }
            let base = if item.enabled {
                &item.filename[..]
            } else {
                &item.filename[..item.filename.len() - ".disabled".len()]
            };
            let id = fabric_mod_id(&item.path);
            if managed_files().contains_key(base.to_lowercase().as_str())
                || id
                    .as_ref()
                    .is_some_and(|id| managed_ids().contains(id.to_ascii_lowercase().as_str()))
            {
                return Err(format!("Мод входит в сборку: {base}"));
            }
            if !item.enabled && id.is_none() {
                return Err(format!("Не удалось прочитать ID: {base}"));
            }
            let name = if item.enabled {
                format!("{base}.disabled")
            } else {
                base.to_owned()
            };
            let dest = item.path.with_file_name(&name);
            if !targets.insert(name.to_lowercase())
                || current
                    .iter()
                    .any(|m| m.filename.eq_ignore_ascii_case(&name))
                || fs::symlink_metadata(&dest).is_ok()
            {
                return Err(format!("Файл уже существует: {}", dest.display()));
            }
            tasks.push((&item.path, dest));
        }
        // Check the final state, so disabling one copy and enabling another is valid.
        let mut active = HashSet::new();
        for item in &current {
            let enabled = item.enabled != selected.contains(&item.path);
            if enabled {
                if let Some(id) = fabric_mod_id(&item.path) {
                    if !active.insert(id.clone()) {
                        return Err(format!("Мод {id} уже включён"));
                    }
                }
            }
        }
        if !tasks.is_empty() {
            crate::snapshots::capture_locked(root, mc, "Перед переключением модов")?;
        }
        // Unlike rename on Unix, a hard link cannot replace a concurrent destination.
        fn move_new(src: &Path, dst: &Path) -> std::io::Result<()> {
            publish_import(src, dst, |a, b| fs::hard_link(a, b))?;
            if let Err(e) = fs::remove_file(src) {
                fs::remove_file(dst)?;
                return Err(e);
            }
            Ok(())
        }
        for (i, (from, to)) in tasks.iter().enumerate() {
            if let Err(err) = move_new(from, to) {
                let mut failed = false;
                for (src, dst) in tasks[..i].iter().rev() {
                    failed |= move_new(dst, src).is_err();
                }
                return Err(if failed {
                    format!("{err}. Часть файлов не удалось вернуть. Проверь список.")
                } else {
                    err.to_string()
                });
            }
        }
        Ok(format!(
            "{} модов: {}",
            if items.iter().all(|it| it.enabled) {
                "Отключено"
            } else if items.iter().all(|it| !it.enabled) {
                "Включено"
            } else {
                "Переключено"
            },
            tasks.len()
        ))
    })
}

// Nested jars are candidates. Only Fabric can decide which version to load.
#[derive(Default)]
struct Nested {
    ids: HashSet<String>,
    bytes: u64,
    count: usize,
    incomplete: bool,
}
fn provided(meta: &Value) -> impl Iterator<Item = &str> {
    meta["provides"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}
impl Nested {
    fn scan<R: Read + Seek>(&mut self, reader: R, meta: &Value, depth: usize) {
        let Some(jars) = meta["jars"].as_array().filter(|j| !j.is_empty()) else {
            return;
        };
        if depth >= 3 {
            self.incomplete = true;
            return;
        }
        let Ok(mut zip) = zip::ZipArchive::new(reader) else {
            self.incomplete = true;
            return;
        };
        for jar in jars {
            if self.count >= 256 || self.bytes >= 64 * 1024 * 1024 {
                self.incomplete = true;
                return;
            }
            self.count += 1;
            let limit = (64 * 1024 * 1024 - self.bytes).min(8 * 1024 * 1024);
            let mut buf = Vec::new();
            let child = (|| {
                let entry = zip.by_name(jar["file"].as_str()?).ok()?;
                if entry.size() > limit {
                    return None;
                }
                entry.take(limit + 1).read_to_end(&mut buf).ok()?;
                if buf.len() as u64 > limit {
                    return None;
                }
                let mut child = zip::ZipArchive::new(Cursor::new(&buf)).ok()?;
                let entry = child.by_name("fabric.mod.json").ok()?;
                let max = crate::launcher::MAX_FABRIC_MOD_JSON_BYTES;
                if entry.size() > max {
                    return None;
                }
                let mut json = Vec::new();
                entry.take(max + 1).read_to_end(&mut json).ok()?;
                self.bytes += json.len() as u64;
                if json.len() as u64 > max {
                    return None;
                }
                serde_json::from_slice::<Value>(&json).ok()
            })();
            self.bytes += buf.len() as u64;
            let Some(child) = child else {
                self.incomplete = true;
                continue;
            };
            if child["environment"] == "server" {
                continue;
            }
            if let Some(id) = child["id"].as_str() {
                self.ids.insert(id.to_owned());
                self.ids.extend(provided(&child).map(str::to_owned));
            } else {
                self.incomplete = true
            }
            self.scan(Cursor::new(&buf), &child, depth + 1);
        }
    }
}

pub fn inspect(root: &Path, mc: &str) -> Result<String, String> {
    let (checked, mut issues) = compatibility(root, mc)?;
    if issues.is_empty() {
        issues.push("Явных конфликтов не найдено.".into());
    }
    Ok(format!("Minecraft {mc} · проверено модов: {checked}\n\n{}\n\nПроверка по fabric.mod.json предварительная. Выбор версий вложенных библиотек, псевдонимы, Java и сложные диапазоны версий проверит загрузчик.",issues.join("\n\n")))
}

pub fn compatibility(root: &Path, mc: &str) -> Result<(usize, Vec<String>), String> {
    let list = list_installed_content(root, mc, ContentKind::Mod)?;
    let mut enabled = HashMap::new();
    let mut disabled = HashSet::new();
    let mut nested = Nested::default();
    let mut aliases = HashSet::new();
    let mut metadata = Vec::new();
    let mut issues = Vec::new();
    for item in &list {
        let Some(meta) = fabric_metadata(&item.path) else {
            if item.enabled {
                issues.push(format!(
                    "{} — не удалось прочитать fabric.mod.json",
                    item.filename
                ));
            }
            continue;
        };
        let Some(id) = meta["id"].as_str() else {
            issues.push(format!("{} — нет ID", item.filename));
            continue;
        };
        if meta["environment"] == "server" {
            continue;
        }
        if !item.enabled {
            disabled.insert(id.to_owned());
            disabled.extend(provided(&meta).map(str::to_owned));
            continue;
        }
        if meta["jars"].is_array() {
            match fs::File::open(&item.path) {
                Ok(f) => nested.scan(f, &meta, 0),
                Err(_) => nested.incomplete = true,
            }
        }
        if let Some(other) = enabled.insert(id.to_owned(), item) {
            issues.push(format!(
                "Повторяется {id} — {} и {}",
                other.filename, item.filename
            ));
        }
        aliases.extend(provided(&meta).map(str::to_owned));
        metadata.push((item, meta));
    }
    for (item, meta) in &metadata {
        if let Some(deps) = meta["depends"].as_object() {
            for (id, rule) in deps {
                let target = match id.as_str() {
                    "minecraft" => Some(mc),
                    "fabricloader" => crate::config::find_target(mc).map(|t| t.loader),
                    "java" => continue,
                    _ => enabled.get(id).map(|m| m.version.as_str()),
                };
                if let Some(v) = target {
                    if matches_rule(v, rule) == Some(false) {
                        issues.push(format!(
                            "{} требует {id} {rule}, установлено {v}",
                            item.name
                        ));
                    }
                } else if nested.ids.contains(id)
                    || aliases.contains(id)
                    || matches!(id.as_str(), "fabricloader" | "java")
                {
                    continue;
                } else if nested.incomplete {
                    issues.push(format!("{} — наличие {id} {rule} не подтверждено. Часть вложенных JAR не проверена.",item.name));
                } else if disabled.contains(id) {
                    issues.push(format!(
                        "{} требует {id}, но библиотека отключена",
                        item.name
                    ));
                } else if !managed_ids().contains(id.as_str()) {
                    issues.push(format!("{} — проверь наличие {id} {rule}. В проверенных JAR зависимость не найдена.",item.name));
                }
            }
        }
        for key in ["breaks", "conflicts"] {
            if let Some(conflicts) = meta[key].as_object() {
                for (id, rule) in conflicts {
                    if let Some(other) = enabled
                        .get(id)
                        .filter(|m| matches_rule(&m.version, rule) == Some(true))
                    {
                        issues.push(format!(
                            "Возможный конфликт — {} и {} ({rule})",
                            item.name, other.name
                        ));
                    }
                }
            }
        }
    }
    if nested.incomplete {
        issues.push(
            "Не все вложенные библиотеки удалось прочитать в пределах лимитов проверки.".into(),
        );
    }
    issues.sort();
    issues.dedup();
    Ok((metadata.len(), issues))
}

// Only draw conclusions for supported predicates. Unknown constraints are not mismatches.
fn matches_rule(version: &str, rule: &serde_json::Value) -> Option<bool> {
    if let Some(rules) = rule.as_array() {
        let mut result = Some(false);
        for r in rules {
            match matches_rule(version, r) {
                Some(true) => return Some(true),
                None => result = None,
                _ => {}
            }
        }
        return result;
    }
    let raw = rule.as_str()?.trim();
    if raw == "*" {
        return Some(true);
    }
    if raw.is_empty() || version.is_empty() {
        return None;
    }
    fn numbers(s: &str) -> Option<Vec<u32>> {
        s.split('+')
            .next()?
            .split('.')
            .map(|n| {
                if n.bytes().all(|b| b.is_ascii_digit()) {
                    n.parse().ok()
                } else {
                    None
                }
            })
            .collect()
    }
    let v = numbers(version)?;
    for term in raw.split_whitespace() {
        let op = [">=", "<=", ">", "<", "=", "~", "^"]
            .into_iter()
            .find(|op| term.starts_with(op))
            .unwrap_or("");
        let rhs = &term[op.len()..];
        if let Some(prefix) = rhs
            .strip_suffix(".*")
            .or_else(|| rhs.strip_suffix(".x"))
            .or_else(|| rhs.strip_suffix(".X"))
        {
            if !matches!(op, "" | "=") {
                return None;
            }
            if !v.starts_with(&numbers(prefix)?) {
                return Some(false);
            }
            continue;
        }
        let required = numbers(rhs)?;
        let width = v.len().max(required.len());
        let padded = |nums: &[u32]| {
            nums.iter()
                .copied()
                .chain(std::iter::repeat(0))
                .take(width)
                .collect::<Vec<_>>()
        };
        let lhs = padded(&v);
        let rhs = padded(&required);
        let matched = match op {
            ">=" => lhs >= rhs,
            "<=" => lhs <= rhs,
            ">" => lhs > rhs,
            "<" => lhs < rhs,
            "^" => lhs >= rhs && lhs[0] == rhs[0],
            "~" => lhs >= rhs && lhs[0] == rhs[0] && lhs.get(1) == rhs.get(1),
            _ => lhs == rhs,
        };
        if !matched {
            return Some(false);
        }
    }
    Some(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;
    #[test]
    fn storage_error_does_not_leave_partial_import() {
        struct Full;
        impl Read for Full {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::ErrorKind::StorageFull.into())
            }
        }
        let dst = std::env::temp_dir().join(unique_stamp());
        let source = Cursor::new(b"partial").chain(Full);
        assert_eq!(
            copy_import(source, &dst).unwrap_err().kind(),
            std::io::ErrorKind::StorageFull
        );
        assert!(!dst.exists());
    }
    #[test]
    fn import_copy_fallback_preserves_existing_files() {
        let root = std::env::temp_dir().join(unique_stamp());
        fs::create_dir_all(&root).unwrap();
        let src = root.join("temp");
        let dst = root.join("test.jar");
        fs::write(&src, b"jar").unwrap();
        let unsupported = |_: &Path, _: &Path| Err(std::io::ErrorKind::Unsupported.into());
        publish_import(&src, &dst, unsupported).unwrap();
        fs::write(&src, b"changed").unwrap();
        assert!(publish_import(&src, &dst, unsupported).is_err());
        assert_eq!(fs::read(dst).unwrap(), b"jar");
        fs::remove_dir_all(root).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn legacy_invalid_name_can_be_removed_with_backup() {
        let root = std::env::temp_dir().join(unique_stamp());
        let mods = root.join("1.21.11/mods");
        fs::create_dir_all(&mods).unwrap();
        let path = mods.join("test:mod.jar");
        fs::write(&path, b"legacy").unwrap();
        let item = list_installed_content(&root, "1.21.11", ContentKind::Mod)
            .unwrap()
            .remove(0);
        let backup = crate::modrinth::delete_installed_mod_with_shared(&root, &root, &item)
            .unwrap()
            .unwrap();
        assert_eq!(fs::read(backup).unwrap(), b"legacy");
        assert!(!path.exists());
        fs::remove_dir_all(root).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn import_rejects_unsnapshotable_names() {
        let root = std::env::temp_dir().join(unique_stamp());
        fs::create_dir_all(&root).unwrap();
        let src = root.join("test:mod.jar");
        jar(&src, json!({"id":"testmod","version":"1"}));
        assert!(import_jars(&root, "1.21.11", &[src]).is_err());
        assert_eq!(fs::read_dir(root.join("1.21.11/mods")).unwrap().count(), 0);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn constraints_are_conservative() {
        assert_eq!(matches_rule("1.2.3", &json!([">=2", "1.2.*"])), Some(true));
        assert_eq!(matches_rule("1.2.3", &json!(">=1.2 <1.2.3")), Some(false));
        assert_eq!(matches_rule("1.2-beta", &json!("^1.0")), None);
    }
    fn jar(path: &Path, meta: Value) {
        let mut writer = zip::ZipWriter::new(fs::File::create(path).unwrap());
        writer
            .start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(meta.to_string().as_bytes()).unwrap();
        writer.finish().unwrap();
    }

    #[test]
    fn deleting_reserved_id_preserves_original_outside_mods() {
        let root = std::env::temp_dir().join(unique_stamp());
        let mc = "1.21.11";
        let dir = root.join(mc).join("mods");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("kotlin-1.jar");
        jar(&path, json!({"id":"fabric-language-kotlin","version":"1"}));
        let bytes = fs::read(&path).unwrap();
        let item = list_installed_content(&root, mc, ContentKind::Mod)
            .unwrap()
            .remove(0);
        let backup = crate::modrinth::delete_installed_mod_with_shared(&root, &root, &item)
            .unwrap()
            .unwrap();
        assert!(!path.exists());
        assert!(backup.starts_with(root.join(mc).join("removed-mods")));
        assert_eq!(fs::read(backup).unwrap(), bytes);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn mixed_toggle_checks_final_ids_and_preserves_files() {
        let root = std::env::temp_dir().join(unique_stamp());
        let mc = "1.21.11";
        let dir = root.join(mc).join("mods");
        fs::create_dir_all(&dir).unwrap();
        jar(&dir.join("old.jar"), json!({"id":"shared","version":"1"}));
        jar(
            &dir.join("new.jar.disabled"),
            json!({"id":"shared","version":"2"}),
        );
        let list = list_installed_content(&root, mc, ContentKind::Mod).unwrap();
        let disabled = list.iter().find(|m| !m.enabled).unwrap().clone();
        assert!(crate::modrinth::toggle_installed_mod(&root, &disabled).is_err());
        assert!(toggle_group(&root, mc, std::slice::from_ref(&disabled)).is_err());
        assert!(toggle_group(&root, mc, &[disabled.clone(), disabled]).is_err());
        toggle_group(&root, mc, &list).unwrap();
        assert!(dir.join("old.jar.disabled").exists());
        assert!(dir.join("new.jar").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn nested_metadata_prevents_missing_dependency_warning() {
        let root = std::env::temp_dir().join(unique_stamp());
        let mc = "1.21.11";
        let dir = root.join(mc).join("mods");
        fs::create_dir_all(&dir).unwrap();
        let nested_path = root.join("nested.jar");
        jar(&nested_path, json!({"id":"embedded","version":"1"}));
        let mut writer = zip::ZipWriter::new(fs::File::create(dir.join("parent.jar")).unwrap());
        writer
            .start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(json!({"id":"parent","version":"1","depends":{"embedded":"*"},"jars":[{"file":"nested.jar"}]}).to_string().as_bytes()).unwrap();
        writer
            .start_file("nested.jar", zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(&fs::read(&nested_path).unwrap()).unwrap();
        writer.finish().unwrap();
        let report = inspect(&root, mc).unwrap();
        assert!(!report.contains("проверь наличие embedded"), "{report}");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn import_toggle_and_analyze() {
        let root = std::env::temp_dir().join(unique_stamp());
        fs::create_dir(&root).unwrap();
        let mc = "1.21.11";
        let paths = [root.join("A.jar"), root.join("Beta.jar")];
        for (path, meta) in paths.iter().zip([
            json!({"id":"a","version":"1","depends":{"b":">=2"}}),
            json!({"id":"b","version":"1","breaks":{"a":"*"}}),
        ]) {
            let mut writer = zip::ZipWriter::new(fs::File::create(path).unwrap());
            writer
                .start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(meta.to_string().as_bytes()).unwrap();
            writer.finish().unwrap();
        }
        import_jars(&root, mc, &paths).unwrap();
        assert!(import_jars(&root, mc, &paths).is_err());
        let report = inspect(&root, mc).unwrap();
        assert!(
            report.contains("конфликт") && report.contains(">=2"),
            "{report}"
        );
        let list = list_installed_content(&root, mc, ContentKind::Mod).unwrap();
        toggle_group(&root, mc, &list[1..]).unwrap();
        assert!(inspect(&root, mc).unwrap().contains("отключена"));
        assert!(paths.iter().all(|p| p.exists()));
        fs::remove_dir_all(root).unwrap();
    }
}
