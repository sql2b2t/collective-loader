//! Content-addressed recovery points for user mods. Call `capture_locked` under the install lock.
use crate::config::{managed_files, managed_ids};
use crate::launcher::{fabric_mod_id, unique_stamp};
use crate::lock::{with_install_lock, RunningGameGuard};
use crate::modrinth::{list_installed_content, sha512_file, ContentKind};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    path::{Component, Path},
};

const LIMIT: usize = 20;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Entry {
    name: String,
    hash: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Record {
    id: String,
    description: String,
    files: Vec<Entry>,
}
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub id: String,
    pub description: String,
    pub names: Vec<String>,
}
fn err(e: impl std::fmt::Display) -> String {
    format!("Ошибка точки восстановления: {e}")
}
fn base(root: &Path, mc: &str) -> std::path::PathBuf {
    root.join(mc).join(".collective-snapshots")
}
pub(crate) fn safe_name(s: &str) -> bool {
    !s.contains(['/', '\\', ':'])
        && matches!(
            Path::new(s).components().collect::<Vec<_>>().as_slice(),
            [Component::Normal(_)]
        )
        && (s.to_ascii_lowercase().ends_with(".jar")
            || s.to_ascii_lowercase().ends_with(".jar.disabled"))
}
fn validate(record: &Record) -> Result<(), String> {
    if !valid_id(&record.id) {
        return Err(err("неверный идентификатор точки"));
    }
    let mut names = HashSet::new();
    for f in &record.files {
        if !safe_name(&f.name)
            || f.hash.len() != 128
            || !f.hash.bytes().all(|c| c.is_ascii_hexdigit())
            || !names.insert(&f.name)
        {
            return Err(err("повреждён список файлов"));
        }
        let lower = f.name.to_ascii_lowercase();
        let enabled = lower.strip_suffix(".disabled").unwrap_or(&lower);
        if managed_files().contains_key(enabled) {
            return Err(err("в списке есть встроенный мод"));
        }
    }
    Ok(())
}
fn read_record(path: &Path) -> Result<Record, String> {
    let record: Record = serde_json::from_slice(&fs::read(path).map_err(err)?).map_err(err)?;
    validate(&record)?;
    Ok(record)
}
fn save_json(path: &Path, record: &Record) -> Result<(), String> {
    let bytes = serde_json::to_vec(record).map_err(err)?;
    let file = fs::File::create(path).map_err(err)?;
    use std::io::Write;
    let mut file = file;
    file.write_all(&bytes).map_err(err)?;
    file.sync_all().map_err(err)
}
fn valid_id(id: &str) -> bool {
    let parts: Vec<_> = id.split('-').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
}
struct StagingGuard(std::path::PathBuf);
impl Drop for StagingGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn records(dir: &Path) -> Result<(Vec<Record>, usize), String> {
    let mut skipped = 0;
    if !dir.exists() {
        return Ok((vec![], 0));
    }
    let mut result = Vec::new();
    for e in fs::read_dir(dir).map_err(err)? {
        let e = e.map_err(err)?;
        if e.file_type().map_err(err)?.is_file()
            && e.path().extension().is_some_and(|x| x == "json")
        {
            let bytes = fs::read(e.path()).map_err(err)?;
            let Ok(record) = serde_json::from_slice::<Record>(&bytes) else {
                skipped += 1;
                continue;
            };
            if validate(&record).is_err()
                || e.path().file_stem().and_then(|s| s.to_str()) != Some(record.id.as_str())
            {
                skipped += 1;
                continue;
            }
            result.push(record);
        }
    }
    result.sort_by(|a, b| b.id.cmp(&a.id));
    Ok((result, skipped))
}
pub(crate) fn excluded_mod(filename: &str, path: &Path) -> bool {
    let lower = filename.to_ascii_lowercase();
    let base = lower.strip_suffix(".disabled").unwrap_or(&lower);
    !safe_name(filename)
        || managed_files().contains_key(base)
        || fabric_mod_id(path)
            .is_some_and(|id| managed_ids().contains(id.to_ascii_lowercase().as_str()))
}

fn current(root: &Path, mc: &str) -> Result<Vec<Entry>, String> {
    let mut files = Vec::new();
    for item in list_installed_content(root, mc, ContentKind::Mod)? {
        if item.managed || excluded_mod(&item.filename, &item.path) {
            continue;
        }
        if !fs::symlink_metadata(&item.path).map_err(err)?.is_file() {
            return Err(err("небезопасный файл мода"));
        }
        files.push(Entry {
            name: item.filename,
            hash: sha512_file(&item.path)?,
        });
    }
    files.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(files)
}
// Interrupted restore is rolled back before any next snapshot operation.
pub(crate) fn recover_locked(root: &Path, mc: &str) -> Result<(), String> {
    let dir = base(root, mc);
    let committed = dir.join("restore-committed");
    if committed.exists() {
        fs::remove_dir_all(&committed).map_err(err)?;
    }
    let tx = dir.join("restore");
    if !tx.exists() {
        return Ok(());
    }
    let original = read_record(&tx.join("original.json"))?;
    let target = read_record(&tx.join("target.json"))?;
    let mods = root.join(mc).join("mods");
    for entry in &target.files {
        let dest = mods.join(&entry.name);
        let backed = tx.join("old").join(&entry.name);
        let was_original = original.files.iter().any(|f| f.name == entry.name);
        if (!was_original || backed.exists()) && dest.exists() {
            if !fs::symlink_metadata(&dest).map_err(err)?.is_file()
                || sha512_file(&dest)? != entry.hash
            {
                return Err(err(
                    "файл изменён во время восстановления; сохранена резервная копия",
                ));
            }
            fs::remove_file(dest).map_err(err)?;
        }
    }
    for entry in &original.files {
        let old = tx.join("old").join(&entry.name);
        let dest = mods.join(&entry.name);
        if old.exists() {
            if dest.exists() {
                return Err(err("имя занято; сохранена резервная копия"));
            }
            fs::rename(old, dest).map_err(err)?;
        }
    }
    // Keep the journal readable if the application stops halfway through cleanup.
    fs::rename(tx, &committed).map_err(err)?;
    fs::remove_dir_all(committed).map_err(err)
}
/// Caller must hold the install lock and have checked that the game is stopped.
pub(crate) fn capture_locked(root: &Path, mc: &str, description: &str) -> Result<(), String> {
    capture_files(root, mc, description).map(drop)
}
fn capture_files(root: &Path, mc: &str, description: &str) -> Result<Vec<Entry>, String> {
    recover_locked(root, mc)?;
    let dir = base(root, mc);
    let recdir = dir.join("points");
    let blobs = dir.join("blobs");
    let files = current(root, mc)?;
    let (mut existing, skipped) = records(&recdir)?;
    fs::create_dir_all(&recdir).map_err(err)?;
    fs::create_dir_all(&blobs).map_err(err)?;
    let mut verified = HashSet::new();
    for file in &files {
        if !verified.insert(&file.hash) {
            continue;
        }
        let dest = blobs.join(&file.hash);
        if dest.try_exists().map_err(err)? {
            if !fs::symlink_metadata(&dest).map_err(err)?.is_file() {
                return Err(err("неверный тип сохранённого файла"));
            }
            if sha512_file(&dest)? == file.hash {
                continue;
            }
        }
        let temp = blobs.join(format!(".{}", unique_stamp()));
        let result = (|| {
            fs::copy(root.join(mc).join("mods").join(&file.name), &temp).map_err(err)?;
            if sha512_file(&temp)? != file.hash {
                return Err(err("мод изменился при копировании"));
            }
            fs::rename(&temp, dest).map_err(err)
        })();
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result?;
    }
    // Reuse a point only after verifying all its blobs and recreating missing ones.
    if existing.first().is_some_and(|r| r.files == files) {
        return Ok(files);
    }
    let id = unique_stamp();
    let record = Record {
        id: id.clone(),
        description: description.to_owned(),
        files,
    };
    validate(&record)?;
    let tmp = recdir.join(format!(".{id}.tmp"));
    save_json(&tmp, &record)?;
    fs::rename(tmp, recdir.join(format!("{id}.json"))).map_err(err)?;
    existing.insert(0, record);
    for old in existing.iter().skip(LIMIT) {
        fs::remove_file(recdir.join(format!("{}.json", old.id))).map_err(err)?;
    }
    if skipped > 0 {
        return Ok(existing.remove(0).files);
    }
    // Only collect unreferenced blobs after records have been removed.
    let used: HashSet<_> = existing
        .iter()
        .take(LIMIT)
        .flat_map(|r| r.files.iter().map(|f| f.hash.as_str()))
        .collect();
    for e in fs::read_dir(blobs).map_err(err)? {
        let e = e.map_err(err)?;
        let name = e.file_name();
        let name = name.to_string_lossy();
        if name.len() == 128
            && name.bytes().all(|b| b.is_ascii_hexdigit())
            && !used.contains(name.as_ref())
            && e.file_type().map_err(err)?.is_file()
        {
            fs::remove_file(e.path()).map_err(err)?;
        }
    }
    Ok(existing.remove(0).files)
}
#[cfg(test)]
fn list(root: &Path, mc: &str) -> Result<Vec<Snapshot>, String> {
    history(root, mc).map(|(points, _)| points)
}
pub fn history(root: &Path, mc: &str) -> Result<(Vec<Snapshot>, usize), String> {
    with_install_lock(root, || {
        RunningGameGuard::ensure_not_running(root, mc)?;
        recover_locked(root, mc)?;
        let (items, skipped) = records(&base(root, mc).join("points"))?;
        Ok((
            items
                .into_iter()
                .map(|r| Snapshot {
                    id: r.id,
                    description: r.description,
                    names: r.files.into_iter().map(|f| f.name).collect(),
                })
                .collect(),
            skipped,
        ))
    })
}
pub fn apply(root: &Path, mc: &str, id: &str) -> Result<(), String> {
    if !valid_id(id) {
        return Err(err("неверный идентификатор"));
    }
    with_install_lock(root, || {
        RunningGameGuard::ensure_not_running(root, mc)?;
        recover_locked(root, mc)?;
        let dir = base(root, mc);
        let target = read_record(&dir.join("points").join(format!("{id}.json")))?;
        if target.id != id {
            return Err(err("неверный идентификатор"));
        }
        for f in &target.files {
            let blob = dir.join("blobs").join(&f.hash);
            if !fs::symlink_metadata(&blob).map_err(err)?.is_file()
                || sha512_file(&blob)? != f.hash
                || fabric_mod_id(&blob)
                    .is_some_and(|id| managed_ids().contains(id.to_ascii_lowercase().as_str()))
            {
                return Err(err("повреждён или недопустим сохранённый мод"));
            }
        }
        // A crash before publishing a journal can only leave an uncommitted copy.
        for item in fs::read_dir(&dir).map_err(err)? {
            let item = item.map_err(err)?;
            if item
                .file_name()
                .to_str()
                .and_then(|name| name.strip_prefix(".preparing-"))
                .is_some_and(valid_id)
                && item.file_type().map_err(err)?.is_dir()
            {
                fs::remove_dir_all(item.path()).map_err(err)?;
            }
        }
        let staging = dir.join(format!(".preparing-{}", unique_stamp()));
        let _staging_guard = StagingGuard(staging.clone());
        fs::create_dir_all(staging.join("old")).map_err(err)?;
        fs::create_dir_all(staging.join("new")).map_err(err)?;
        for f in &target.files {
            // Let the destination filesystem decide whether two names are distinct.
            let mut out = fs::File::create_new(staging.join("new").join(&f.name))
                .map_err(|e| err(format!("Не удалось создать {}: {e}", f.name)))?;
            let mut input = fs::File::open(dir.join("blobs").join(&f.hash)).map_err(err)?;
            std::io::copy(&mut input, &mut out).map_err(err)?;
            out.sync_all().map_err(err)?;
        }
        let files = capture_files(root, mc, "Перед восстановлением")?;
        let original = Record {
            id: "0-0-0".into(),
            description: String::new(),
            files,
        };
        let mods = root.join(mc).join("mods");
        fs::create_dir_all(&mods).map_err(err)?;
        // Reject collisions with files excluded from the snapshot, including built-ins.
        for f in &target.files {
            let path = mods.join(&f.name);
            if path.exists() && !original.files.iter().any(|o| o.name == f.name) {
                return Err(err("имя сохранённого мода занято"));
            }
        }
        save_json(&staging.join("original.json"), &original)?;
        save_json(&staging.join("target.json"), &target)?;
        let tx = dir.join("restore");
        fs::rename(staging, &tx).map_err(err)?;
        let result = (|| {
            for f in &original.files {
                fs::rename(mods.join(&f.name), tx.join("old").join(&f.name)).map_err(err)?;
            }
            for f in &target.files {
                fs::rename(tx.join("new").join(&f.name), mods.join(&f.name)).map_err(err)?;
            }
            Ok(())
        })();
        if let Err(e) = result {
            recover_locked(root, mc)?;
            return Err(e);
        }
        let committed = dir.join("restore-committed");
        if let Err(e) = fs::rename(&tx, &committed) {
            recover_locked(root, mc)?;
            return Err(err(e));
        }
        cleanup_committed(&committed);
        Ok(())
    })
}

// The rename committed the restore. Retry cleanup on the next operation.
fn cleanup_committed(committed: &Path) {
    if let Err(e) = fs::remove_dir_all(committed) {
        eprintln!("Не удалось очистить резервную копию после восстановления: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unsafe_identifiers_and_names() {
        let mut record = Record {
            id: "../1".into(),
            description: String::new(),
            files: vec![],
        };
        assert!(validate(&record).is_err());
        record.id = "1-2-3".into();
        record.files.push(Entry {
            name: "folder\\evil.jar".into(),
            hash: "a".repeat(128),
        });
        assert!(validate(&record).is_err());
    }

    #[test]
    fn committed_cleanup_accepts_partially_removed_journal() {
        let root =
            std::env::temp_dir().join(format!("collective-snapshots-test-{}", unique_stamp()));
        let committed = base(&root, "test").join("restore-committed");
        fs::create_dir_all(&committed).unwrap();
        fs::write(committed.join("leftover"), b"x").unwrap();
        recover_locked(&root, "test").unwrap();
        assert!(!committed.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn restores_user_mods_and_keeps_unrelated_files() {
        let root =
            std::env::temp_dir().join(format!("collective-snapshots-test-{}", unique_stamp()));
        let mc = "test";
        let mods = root.join(mc).join("mods");
        fs::create_dir_all(&mods).unwrap();
        fs::write(mods.join("one.jar"), b"first").unwrap();
        fs::write(mods.join("notes.txt"), b"keep").unwrap();
        with_install_lock(&root, || capture_locked(&root, mc, "test")).unwrap();
        let point = list(&root, mc).unwrap().remove(0);
        fs::remove_file(mods.join("one.jar")).unwrap();
        fs::write(mods.join("two.jar.disabled"), b"second").unwrap();
        apply(&root, mc, &point.id).unwrap();
        assert_eq!(fs::read(mods.join("one.jar")).unwrap(), b"first");
        assert!(!mods.join("two.jar.disabled").exists());
        assert_eq!(fs::read(mods.join("notes.txt")).unwrap(), b"keep");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn oldest_point_can_be_restored_at_capacity_and_undone() {
        let root =
            std::env::temp_dir().join(format!("collective-snapshots-test-{}", unique_stamp()));
        let mc = "test";
        let mods = root.join(mc).join("mods");
        fs::create_dir_all(&mods).unwrap();
        let path = mods.join("one.jar.disabled");
        for i in 0..=LIMIT {
            fs::write(&path, [i as u8]).unwrap();
            with_install_lock(&root, || capture_locked(&root, mc, "change")).unwrap();
        }
        with_install_lock(&root, || capture_locked(&root, mc, "same")).unwrap();
        let points = list(&root, mc).unwrap();
        assert_eq!(points.len(), LIMIT);
        assert_eq!(points[0].description, "change");
        assert_eq!(points[0].names, ["one.jar.disabled"]);
        let blobs = base(&root, mc).join("blobs");
        assert_eq!(fs::read_dir(&blobs).unwrap().count(), LIMIT);
        fs::write(&path, b"latest").unwrap();
        apply(&root, mc, &points.last().unwrap().id).unwrap();
        assert_eq!(fs::read(&path).unwrap(), [1]);
        let points = list(&root, mc).unwrap();
        assert_eq!(points.len(), LIMIT);
        assert_eq!(fs::read_dir(&blobs).unwrap().count(), LIMIT);
        apply(&root, mc, &points[0].id).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"latest");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn missing_blob_is_recreated_before_deletion() {
        let root = std::env::temp_dir().join(unique_stamp());
        let mc = "test";
        let mods = root.join(mc).join("mods");
        fs::create_dir_all(&mods).unwrap();
        let path = mods.join("one.jar");
        fs::write(&path, b"saved").unwrap();
        with_install_lock(&root, || capture_locked(&root, mc, "before")).unwrap();
        let point = list(&root, mc).unwrap().remove(0);
        fs::remove_dir_all(base(&root, mc).join("blobs")).unwrap();
        let item = list_installed_content(&root, mc, ContentKind::Mod)
            .unwrap()
            .remove(0);
        crate::modrinth::delete_installed_mod(&root, &item).unwrap();
        apply(&root, mc, &point.id).unwrap();
        assert_eq!(fs::read(path).unwrap(), b"saved");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn failed_cleanup_keeps_committed_data() {
        let path = std::env::temp_dir().join(unique_stamp());
        fs::write(&path, b"leftover").unwrap();
        cleanup_committed(&path);
        assert_eq!(fs::read(&path).unwrap(), b"leftover");
        fs::remove_file(path).unwrap();
    }
    #[test]
    fn snapshot_workload_100_and_300_mods() {
        let root = std::env::temp_dir().join(unique_stamp());
        let mods = root.join("test/mods");
        fs::create_dir_all(&mods).unwrap();
        for n in 1..=300 {
            fs::write(mods.join(format!("{n}.jar")), format!("mod-{n}")).unwrap();
            if n == 100 || n == 300 {
                let start = std::time::Instant::now();
                capture_locked(&root, "test", "batch").unwrap();
                let first = start.elapsed();
                let start = std::time::Instant::now();
                capture_locked(&root, "test", "same").unwrap();
                eprintln!("{n} files: {first:?}, repeated {:?}", start.elapsed());
                assert_eq!(list(&root, "test").unwrap()[0].names.len(), n);
            }
        }
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn malformed_history_keeps_valid_points_and_unknown_blobs() {
        let root = std::env::temp_dir().join(unique_stamp());
        let mc = "test";
        let mods = root.join(mc).join("mods");
        fs::create_dir_all(&mods).unwrap();
        capture_locked(&root, mc, "empty").unwrap();
        let dir = base(&root, mc);
        fs::write(dir.join("points/1-2-3.json"), b"{").unwrap();
        let unknown = dir.join("blobs").join("a".repeat(128));
        fs::write(&unknown, b"keep").unwrap();
        fs::write(mods.join("one.jar"), b"one").unwrap();
        capture_locked(&root, mc, "one").unwrap();
        let (points, skipped) = history(&root, mc).unwrap();
        assert_eq!((points.len(), skipped), (2, 1));
        assert!(unknown.exists());
        apply(&root, mc, &points[1].id).unwrap();
        assert!(!mods.join("one.jar").exists());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn damaged_blob_does_not_replace_current_mods() {
        let root =
            std::env::temp_dir().join(format!("collective-snapshots-test-{}", unique_stamp()));
        let mc = "test";
        let mods = root.join(mc).join("mods");
        fs::create_dir_all(&mods).unwrap();
        let path = mods.join("one.jar");
        fs::write(&path, b"saved").unwrap();
        with_install_lock(&root, || capture_locked(&root, mc, "before")).unwrap();
        let point = list(&root, mc).unwrap().remove(0);
        let blob = base(&root, mc)
            .join("blobs")
            .join(sha512_file(&path).unwrap());
        fs::write(&blob, b"broken").unwrap();
        capture_locked(&root, mc, "repair").unwrap();
        assert_eq!(fs::read(&blob).unwrap(), b"saved");
        fs::write(&blob, b"broken").unwrap();
        assert!(path.exists());
        assert_eq!(fs::read(&path).unwrap(), b"saved");
        fs::write(&path, b"current").unwrap();
        assert!(apply(&root, mc, &point.id).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"current");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn recovery_returns_original_after_interrupted_restore() {
        let root =
            std::env::temp_dir().join(format!("collective-snapshots-test-{}", unique_stamp()));
        let mc = "test";
        let mods = root.join(mc).join("mods");
        let tx = base(&root, mc).join("restore");
        fs::create_dir_all(&mods).unwrap();
        fs::create_dir_all(tx.join("old")).unwrap();
        fs::write(tx.join("old").join("old.jar"), b"old").unwrap();
        fs::write(mods.join("new.jar"), b"new").unwrap();
        let old = Entry {
            name: "old.jar".into(),
            hash: sha512_file(&tx.join("old").join("old.jar")).unwrap(),
        };
        let new = Entry {
            name: "new.jar".into(),
            hash: sha512_file(&mods.join("new.jar")).unwrap(),
        };
        save_json(
            &tx.join("original.json"),
            &Record {
                id: "0-0-0".into(),
                description: String::new(),
                files: vec![old],
            },
        )
        .unwrap();
        save_json(
            &tx.join("target.json"),
            &Record {
                id: "0-0-0".into(),
                description: String::new(),
                files: vec![new],
            },
        )
        .unwrap();
        recover_locked(&root, mc).unwrap();
        assert_eq!(fs::read(mods.join("old.jar")).unwrap(), b"old");
        assert!(!mods.join("new.jar").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn invalid_mod_directory_cannot_be_snapshotted_as_empty() {
        let root = std::env::temp_dir().join(unique_stamp());
        fs::create_dir_all(root.join("test")).unwrap();
        fs::write(root.join("test/mods"), b"file").unwrap();
        assert!(with_install_lock(&root, || capture_locked(&root, "test", "test")).is_err());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn distinct_case_mods_can_be_removed_and_restored() {
        let root = std::env::temp_dir().join(unique_stamp());
        let mc = "1.21.11";
        let mods = root.join(mc).join("mods");
        fs::create_dir_all(&mods).unwrap();
        fs::write(mods.join("Test.jar"), b"one").unwrap();
        fs::write(mods.join("test.jar"), b"two").unwrap();
        let items = list_installed_content(&root, mc, ContentKind::Mod).unwrap();
        if items.len() == 2 {
            crate::modrinth::delete_installed_mod_with_shared(&root, &root, &items[0]).unwrap();
            assert!(!items[0].path.exists());
            let point = list(&root, mc).unwrap().remove(0);
            apply(&root, mc, &point.id).unwrap();
            assert_eq!(fs::read(mods.join("Test.jar")).unwrap(), b"one");
            assert_eq!(fs::read(mods.join("test.jar")).unwrap(), b"two");
        }
        fs::remove_dir_all(root).unwrap();
    }
}
