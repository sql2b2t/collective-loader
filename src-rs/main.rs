#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod accounts;
mod cache;
mod config;
mod diagnostics;
mod java;
#[cfg(test)]
mod launch_smoke;
mod launcher;
mod library;
mod lock;
mod mod_rollback;
mod modrinth;
mod preparation;
mod profiles;
mod recovery;
mod shader;
mod skins;
mod snapshots;
mod theme;
mod ui;

use config::find_target;
use serde_json::json;
use std::env;
use std::path::PathBuf;

fn main() {
    let args: Vec<String> = env::args().collect();
    match args.get(1).map(|s| s.as_str()) {
        Some("--self-test") => {
            if let Err(e) = run_self_test() {
                eprintln!("self-test FAILED: {e}");
                std::process::exit(1);
            }
            println!("self-test OK");
        }
        Some("--java-test") => {
            let req = args
                .get(2)
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(21);
            match java::find(req, "") {
                Ok(p) => println!("Java {req}: {}", p.display()),
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            }
        }
        Some("--modrinth-test") => {
            if args.len() != 5 {
                eprintln!("Usage: --modrinth-test MC_VERSION QUERY PROJECT_ID");
                std::process::exit(1);
            }
            let rt = tokio::runtime::Runtime::new().expect("tokio");
            rt.block_on(async {
                let results = modrinth::search(&args[3], &args[2], 0)
                    .await
                    .expect("search");
                assert!(!results.is_empty(), "empty search results");
                println!("search OK: {}", results[0].title);
                let tmp = env::temp_dir().join("collective-mod-test-rs");
                modrinth::install(&args[4], &args[2], &tmp, |msg| println!("{msg}"))
                    .await
                    .expect("install");
                println!("install OK");
            });
        }
        Some("--run") => {
            if args.len() != 6 {
                eprintln!("Usage: --run VERSION ROOT USER JAVA");
                std::process::exit(1);
            }
            let Some(target) = find_target(&args[2]) else {
                eprintln!("Неизвестная версия: {}", args[2]);
                std::process::exit(1);
            };
            let root = PathBuf::from(&args[3]);
            let user = &args[4];
            let java_path = PathBuf::from(&args[5]);
            let rt = tokio::runtime::Runtime::new().expect("tokio");
            let installed = root.join(target.mc).join("mods").join("collective.jar");
            let client =
                match rt.block_on(launcher::ensure_client_jar(target.mc, &installed, |msg| {
                    println!("{msg}")
                })) {
                    Ok(p) => p,
                    Err(e) => {
                        eprintln!("{e}");
                        std::process::exit(1);
                    }
                };
            let log_path = launcher::new_game_log(&root.join(target.mc));
            let cfg = launcher::LaunchConfig {
                target,
                root: &root,
                resources_root: &root,
                user,
                ely: None,
                java_path: &java_path,
                client_jar: &client,
                ram_mb: 3072,
                gc_preset: "auto",
                extra_jvm_args: "",
                win_width: None,
                win_height: None,
                sync_shared: false,
                log_path: &log_path,
            };
            if let Err(e) = rt.block_on(launcher::run_game(cfg, |msg| println!("{msg}"), || {})) {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        _ => {
            let safe_mode = args.iter().skip(1).any(|s| s == "--safe-mode");
            let smoke = args.iter().skip(1).any(|s| s == "--gui-smoke-test");
            if let Err(e) = ui::run_gui(safe_mode, smoke) {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
    }
}

fn run_self_test() -> Result<(), String> {
    for expected in ["1.21.4", "1.21.11", "26.2"] {
        if find_target(expected).is_none() {
            return Err(format!("Expected target {expected} to be present"));
        }
    }
    let mp = launcher::maven_path("org.ow2.asm:asm:9.10.1")?;
    if mp != "org/ow2/asm/asm/9.10.1/asm-9.10.1.jar" {
        return Err(format!("Unexpected maven_path: {mp}"));
    }
    let range = json!({
        "rules": [{
            "action": "allow",
            "os": { "name": "windows", "versionRange": { "min": "10.0.17134" } }
        }]
    });
    if !launcher::allowed(&range, "10.0.19045", "windows") {
        return Err("Expected windows 10.0.19045 to be allowed".to_string());
    }
    if launcher::allowed(&range, "10.0.15000", "windows") {
        return Err("Expected windows 10.0.15000 to be disallowed".to_string());
    }
    if theme::parse_hex("#a😀b").is_some() {
        return Err("Expected invalid UTF-8 color to return None".to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Properties;
    use crate::lock::{with_install_lock_async, RunningGameGuard};
    use crate::theme::{parse_hex, to_hex};
    use sha2::{Digest, Sha256};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn test_maven_path_with_and_without_classifier() {
        assert_eq!(
            launcher::maven_path("org.ow2.asm:asm:9.10.1").unwrap(),
            "org/ow2/asm/asm/9.10.1/asm-9.10.1.jar"
        );
        assert_eq!(
            launcher::maven_path("org.lwjgl:lwjgl:3.3.3:natives-linux").unwrap(),
            "org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3-natives-linux.jar"
        );
    }

    #[test]
    fn test_safe_path_rejects_traversal() {
        let root = PathBuf::from("/tmp/mc");
        assert!(launcher::safe_path(&root, "net/minecraft/client.jar").is_ok());
        assert!(launcher::safe_path(&root, "../escape.jar").is_err());
        assert!(launcher::safe_path(&root, "/etc/passwd").is_err());
    }

    #[test]
    fn test_allowed_os_version_range_and_arch() {
        let range = json!({
            "rules": [{
                "action": "allow",
                "os": { "name": "windows", "versionRange": { "min": "10.0.17134" } }
            }]
        });
        assert!(launcher::allowed_with_arch(
            &range,
            "10.0.19045",
            "windows",
            "amd64"
        ));
        assert!(!launcher::allowed_with_arch(
            &range,
            "10.0.15000",
            "windows",
            "amd64"
        ));
        assert!(!launcher::allowed_with_arch(
            &range,
            "10.0.19045",
            "linux",
            "amd64"
        ));

        let x86_rule = json!({
            "rules": [{
                "action": "allow",
                "os": { "arch": "x86" }
            }]
        });
        assert!(!launcher::allowed_with_arch(
            &x86_rule, "6.0", "linux", "amd64"
        ));
        assert!(launcher::allowed_with_arch(
            &x86_rule, "10.0", "windows", "x86"
        ));
    }

    #[test]
    fn test_os_version_parsers() {
        assert_eq!(
            launcher::parse_os_version_output(
                "windows",
                "Microsoft Windows [Version 10.0.19045.5011]"
            ),
            Some("10.0.19045.5011".to_string())
        );
        assert_eq!(
            launcher::parse_os_version_output("osx", "14.6.1\n"),
            Some("14.6.1".to_string())
        );
        assert!(!launcher::os_version().is_empty() || cfg!(windows) || cfg!(target_os = "macos"));
    }

    #[test]
    fn test_java_version_parsing() {
        assert_eq!(
            java::parse_java_version("openjdk version \"21.0.7\" 2025-04-15"),
            Some(21)
        );
        assert_eq!(
            java::parse_java_version("java version \"1.8.0_412\""),
            Some(8)
        );
        assert_eq!(
            java::parse_java_version("openjdk version \"25\" 2025-09-16"),
            Some(25)
        );
    }

    #[test]
    fn test_offline_uuid_matches_java() {
        // Exact Java UUID.nameUUIDFromBytes("OfflinePlayer:Player".getBytes(UTF_8)) without dashes
        assert_eq!(
            launcher::java_name_uuid("OfflinePlayer:Player"),
            "a01e3843e5213998958af459800e4d11"
        );
    }

    #[test]
    fn test_properties_roundtrip_and_unicode_and_errors() {
        let tmp =
            env::temp_dir().join(format!("collective-test-{}.properties", std::process::id()));
        let mut props = Properties::default();
        props.set("username", "Игрок_1");
        props.set("directory", "/home/user/mc:dir");
        props.set("reduceMotion", "true");
        props.save_to(&tmp).unwrap();

        let loaded = Properties::load_from(&tmp).unwrap();
        assert_eq!(loaded.get("username", ""), "Игрок_1");
        assert_eq!(loaded.get("directory", ""), "/home/user/mc:dir");
        assert_eq!(loaded.get("reduceMotion", "false"), "true");

        // Java \uXXXX + surrogate pair + line continuation compatibility
        std::fs::write(
            &tmp,
            "greeting=\\u041f\\u0440\\u0438\\u0432\\u0435\\u0442 \\\n  \\uD83D\\uDE00\n",
        )
        .unwrap();
        let java_loaded = Properties::load_from(&tmp).unwrap();
        assert_eq!(java_loaded.get("greeting", ""), "Привет 😀");

        // Invalid UTF-8 triggers explicit Err instead of silent fallback
        std::fs::write(&tmp, [0xff_u8, 0xfe, 0x00]).unwrap();
        assert!(Properties::load_from(&tmp).is_err());

        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn test_theme_hex_unicode_safety() {
        let rgb = parse_hex("#f4b3ce").unwrap();
        assert_eq!(to_hex(rgb), "#f4b3ce");
        assert_eq!(parse_hex("#a😀b"), None);
        assert_eq!(parse_hex("#абв"), None);
        assert_eq!(parse_hex("#12345"), None);
        assert_eq!(parse_hex("#zzzzzz"), None);
        assert_eq!(parse_hex("invalid"), None);
    }

    #[test]
    fn test_installed_mods_list_toggle_delete() {
        use std::io::Write;
        use zip::write::SimpleFileOptions;

        let root = env::temp_dir().join(format!("collective-mods-test-{}", std::process::id()));
        let mods_dir = root.join("1.21.11").join("mods");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&mods_dir).unwrap();

        let mut builtin_jar =
            zip::ZipWriter::new(std::fs::File::create(mods_dir.join("collective.jar")).unwrap());
        builtin_jar
            .start_file("fabric.mod.json", SimpleFileOptions::default())
            .unwrap();
        builtin_jar.write_all(br#"{"id":"collective"}"#).unwrap();
        builtin_jar.finish().unwrap();
        std::fs::write(mods_dir.join("sodium.jar"), b"user-mod").unwrap();
        std::fs::write(mods_dir.join("fabric-api.jar"), b"conflicting-mod").unwrap();

        let items =
            modrinth::list_installed_content(&root, "1.21.11", modrinth::ContentKind::Mod).unwrap();
        assert_eq!(items.len(), 3);
        let conflict = items
            .iter()
            .find(|m| m.filename == "fabric-api.jar")
            .unwrap();
        assert!(!conflict.managed);
        modrinth::delete_installed_mod(&root, conflict).unwrap();
        assert!(!mods_dir.join("fabric-api.jar").exists());
        let user_mod = items.iter().find(|m| m.filename == "sodium.jar").unwrap();
        assert!(!user_mod.managed);
        assert!(user_mod.enabled);

        let builtin = items
            .iter()
            .find(|m| m.filename == "collective.jar")
            .unwrap();
        assert!(builtin.managed);
        assert!(modrinth::toggle_installed_mod(&root, builtin).is_err());

        let (running, _) = lock::RunningGameGuard::acquire_shared(&root, "1.21.11").unwrap();
        assert!(modrinth::toggle_installed_mod(&root, user_mod).is_err());
        assert!(modrinth::delete_installed_mod(&root, user_mod).is_err());
        drop(running);
        let now_enabled = modrinth::toggle_installed_mod(&root, user_mod).unwrap();
        assert!(!now_enabled);
        assert!(mods_dir.join("sodium.jar.disabled").is_file());

        let items2 =
            modrinth::list_installed_content(&root, "1.21.11", modrinth::ContentKind::Mod).unwrap();
        let disabled_mod = items2
            .iter()
            .find(|m| m.filename == "sodium.jar.disabled")
            .unwrap();
        assert!(!disabled_mod.enabled);
        modrinth::delete_installed_mod(&root, disabled_mod).unwrap();
        assert!(!mods_dir.join("sodium.jar.disabled").exists());

        std::fs::write(mods_dir.join("UpperCase.JAR.DISABLED"), b"user-mod").unwrap();
        let upper_items =
            modrinth::list_installed_content(&root, "1.21.11", modrinth::ContentKind::Mod).unwrap();
        let upper_mod = upper_items
            .iter()
            .find(|m| m.filename == "UpperCase.JAR.DISABLED")
            .unwrap();
        assert!(!upper_mod.enabled);
        assert_eq!(upper_mod.name, "UpperCase");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn test_profile_roots_preserve_default_and_isolate_named_profiles() {
        let root = env::temp_dir().join(format!("collective-profiles-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mc = "1.21.11";
        assert_eq!(config::profile_root(&root, mc, ""), root);
        assert!(!config::valid_profile_name("../Other"));
        let named = config::create_profile(&root, mc, "Мой профиль").unwrap();
        assert_eq!(named, config::profile_root(&root, mc, "Мой профиль"));
        assert!(named.file_name().unwrap().len() < 24);
        assert!(config::create_profile(&root, mc, "мой ПРОФИЛЬ").is_err());
        std::fs::create_dir(named.with_file_name("unrelated")).unwrap();
        // Legacy hex-named profile directories keep working.
        let legacy = named.with_file_name(hex::encode("Старый".as_bytes()));
        std::fs::create_dir(&legacy).unwrap();
        assert_eq!(config::profile_root(&root, mc, "Старый"), legacy);
        assert_eq!(config::list_profiles(&root, mc), ["Мой профиль", "Старый"]);
        assert!(config::list_profiles(&root, "1.21.4").is_empty());
        assert_ne!(named, config::profile_root(&root, mc, "Другой"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn test_launch_metadata_uses_local_cache_without_network() {
        let root = env::temp_dir().join(format!("collective-metadata-test-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let target = find_target("1.21.11").unwrap();
        let version = json!({
            "id": target.mc,
            "downloads": { "client": { "url": "https://example.invalid/client.jar", "sha1": "0".repeat(40) } },
            "assetIndex": { "url": "https://example.invalid/assets.json", "sha1": "0".repeat(40) },
            "libraries": []
        });
        let profile = json!({ "mainClass": "KnotClient", "libraries": [] });
        let cache = root.join(format!("launch-metadata-{}.json", target.loader));
        std::fs::write(&cache, serde_json::to_vec(&(&version, &profile)).unwrap()).unwrap();

        let http = reqwest::Client::builder()
            .proxy(reqwest::Proxy::all("http://127.0.0.1:1").unwrap())
            .build()
            .unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        assert_eq!(
            rt.block_on(launcher::load_launch_metadata(&http, &root, target, false))
                .unwrap(),
            (version.clone(), profile.clone())
        );
        // A cache older than the TTL must be refreshed; when the network is down the stale
        // cache is still served instead of failing the launch.
        let two_days_ago =
            std::time::SystemTime::now() - std::time::Duration::from_secs(2 * 24 * 3600);
        let f = std::fs::File::options().write(true).open(&cache).unwrap();
        f.set_modified(two_days_ago).unwrap();
        drop(f);
        assert_eq!(
            rt.block_on(launcher::load_launch_metadata(&http, &root, target, false))
                .unwrap(),
            (version, profile)
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn test_fetch_file_without_checksums_reuses_existing_file() {
        let root = env::temp_dir().join(format!("collective-nohash-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let dest = root.join("intermediary.jar");
        std::fs::write(&dest, b"already-here").unwrap();

        let http = reqwest::Client::builder()
            .proxy(reqwest::Proxy::all("http://127.0.0.1:1").unwrap())
            .build()
            .unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        // No sha1/sha256 (as for Fabric intermediary/loader): must not re-download.
        rt.block_on(launcher::fetch_file(
            &http,
            "https://example.invalid/x.jar",
            &dest,
            "",
            "",
        ))
        .unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"already-here");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn test_parallel_fetch_same_destination_4mib() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let payload: Vec<u8> = (0..(4 * 1024 * 1024))
                .map(|i| ((i * 31 + 7) % 251) as u8)
                .collect();
            let expected_sha256 = hex::encode(Sha256::digest(&payload));

            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let body = Arc::new(payload);
            let server = tokio::spawn(async move {
                for _ in 0..2 {
                    let (mut sock, _) = listener.accept().await.unwrap();
                    let body = body.clone();
                    tokio::spawn(async move {
                        let mut buf = [0u8; 1024];
                        let _ = sock.read(&mut buf).await;
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = sock.write_all(hdr.as_bytes()).await;
                        let _ = sock.write_all(&body).await;
                    });
                }
            });

            let root =
                env::temp_dir().join(format!("collective-fetch-test-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            let dest = root.join("bundle.jar");
            let url = format!("http://{addr}/bundle.jar");
            let http = reqwest::Client::new();

            let (r1, r2) = futures::join!(
                launcher::fetch_file(&http, &url, &dest, "", &expected_sha256),
                launcher::fetch_file(&http, &url, &dest, "", &expected_sha256),
            );
            r1.unwrap();
            r2.unwrap();
            let _ = server.await;

            assert!(dest.is_file());
            let left_parts: Vec<_> = std::fs::read_dir(&root)
                .unwrap()
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().ends_with(".part"))
                .collect();
            assert!(left_parts.is_empty());

            let _ = std::fs::remove_dir_all(&root);
        });
    }

    #[test]
    fn test_install_lock_async_and_running_game_conflict() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let root = env::temp_dir().join(format!("collective-lock-test-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);

            let (guard1, running1) = RunningGameGuard::acquire_shared(&root, "1.21.11").unwrap();
            assert!(!running1);
            // A second concurrent launch of the same MC version in the same root is allowed.
            let (guard2, running2) = RunningGameGuard::acquire_shared(&root, "1.21.11").unwrap();
            assert!(running2);
            assert!(RunningGameGuard::ensure_not_running(&root, "1.21.11").is_err());
            // Different MC version in same root is allowed
            assert!(RunningGameGuard::ensure_not_running(&root, "1.21.4").is_ok());
            drop(guard1);
            assert!(RunningGameGuard::ensure_not_running(&root, "1.21.11").is_err());
            drop(guard2);
            assert!(RunningGameGuard::ensure_not_running(&root, "1.21.11").is_ok());

            let active = Arc::new(AtomicUsize::new(0));
            let max_concurrent = Arc::new(AtomicUsize::new(0));
            let a1 = active.clone();
            let m1 = max_concurrent.clone();
            let a2 = active.clone();
            let m2 = max_concurrent.clone();
            let r1 = root.clone();
            let r2 = root.clone();

            let (res1, res2) = futures::join!(
                with_install_lock_async(&r1, || async move {
                    let cur = a1.fetch_add(1, Ordering::SeqCst) + 1;
                    m1.fetch_max(cur, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(40)).await;
                    a1.fetch_sub(1, Ordering::SeqCst);
                    Ok(())
                }),
                with_install_lock_async(&r2, || async move {
                    let cur = a2.fetch_add(1, Ordering::SeqCst) + 1;
                    m2.fetch_max(cur, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(40)).await;
                    a2.fetch_sub(1, Ordering::SeqCst);
                    Ok(())
                }),
            );
            res1.unwrap();
            res2.unwrap();
            assert_eq!(max_concurrent.load(Ordering::SeqCst), 1);

            let _ = std::fs::remove_dir_all(&root);
        });
    }

    #[test]
    fn test_modrinth_dependency_version_conflict_and_cycle() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let sha = "a".repeat(128);
            let sha_c = sha.clone();
            let conflict_res = modrinth::resolve_dependencies_with(
                "root0001",
                "1.21.11",
                move |id, vid| {
                    let sha = sha_c.clone();
                    async move {
                        let v = match (id.as_str(), vid.as_deref()) {
                            ("root0001", None) => json!({
                                "id": "verroot1",
                                "project_id": "root0001",
                                "name": "Root",
                                "game_versions": ["1.21.11"],
                                "loaders": ["fabric"],
                                "dependencies": [
                                    {"dependency_type": "required", "project_id": "moda0001", "version_id": ""},
                                    {"dependency_type": "required", "project_id": "modb0001", "version_id": ""}
                                ],
                                "files": [{"primary": true, "filename": "root.jar", "url": "https://cdn.modrinth.com/root.jar", "hashes": {"sha512": sha}}]
                            }),
                            ("moda0001", None) => json!({
                                "id": "vermoda1",
                                "project_id": "moda0001",
                                "name": "ModA",
                                "game_versions": ["1.21.11"],
                                "loaders": ["fabric"],
                                "dependencies": [
                                    {"dependency_type": "required", "project_id": "shared01", "version_id": "vshared1"}
                                ],
                                "files": [{"primary": true, "filename": "moda.jar", "url": "https://cdn.modrinth.com/moda.jar", "hashes": {"sha512": sha}}]
                            }),
                            ("modb0001", None) => json!({
                                "id": "vermodb1",
                                "project_id": "modb0001",
                                "name": "ModB",
                                "game_versions": ["1.21.11"],
                                "loaders": ["fabric"],
                                "dependencies": [
                                    {"dependency_type": "required", "project_id": "shared01", "version_id": "vshared2"}
                                ],
                                "files": [{"primary": true, "filename": "modb.jar", "url": "https://cdn.modrinth.com/modb.jar", "hashes": {"sha512": sha}}]
                            }),
                            ("shared01", Some("vshared1")) => json!({
                                "id": "vshared1",
                                "project_id": "shared01",
                                "name": "Shared v1",
                                "game_versions": ["1.21.11"],
                                "loaders": ["fabric"],
                                "dependencies": [],
                                "files": [{"primary": true, "filename": "shared-1.jar", "url": "https://cdn.modrinth.com/s1.jar", "hashes": {"sha512": sha}}]
                            }),
                            ("shared01", Some("vshared2")) => json!({
                                "id": "vshared2",
                                "project_id": "shared01",
                                "name": "Shared v2",
                                "game_versions": ["1.21.11"],
                                "loaders": ["fabric"],
                                "dependencies": [],
                                "files": [{"primary": true, "filename": "shared-2.jar", "url": "https://cdn.modrinth.com/s2.jar", "hashes": {"sha512": sha}}]
                            }),
                            _ => unreachable!(),
                        };
                        Ok(v)
                    }
                },
                |_| {},
            )
            .await;

            assert!(conflict_res.is_err());
            assert!(conflict_res
                .unwrap_err()
                .contains("Конфликт версий зависимости"));

            // Cyclic dependency with compatible version terminates cleanly
            let sha_cyc = "b".repeat(128);
            let cycle_res = modrinth::resolve_dependencies_with(
                "cyca0001",
                "1.21.11",
                move |id, _vid| {
                    let sha = sha_cyc.clone();
                    async move {
                        let v = match id.as_str() {
                            "cyca0001" => json!({
                                "id": "vcyca001",
                                "project_id": "cyca0001",
                                "name": "CycA",
                                "game_versions": ["1.21.11"],
                                "loaders": ["fabric"],
                                "dependencies": [{"dependency_type": "required", "project_id": "cycb0001", "version_id": ""}],
                                "files": [{"primary": true, "filename": "cyca.jar", "url": "https://cdn.modrinth.com/a.jar", "hashes": {"sha512": sha}}]
                            }),
                            "cycb0001" => json!({
                                "id": "vcycb001",
                                "project_id": "cycb0001",
                                "name": "CycB",
                                "game_versions": ["1.21.11"],
                                "loaders": ["fabric"],
                                "dependencies": [{"dependency_type": "required", "project_id": "cyca0001", "version_id": "vcyca001"}],
                                "files": [{"primary": true, "filename": "cycb.jar", "url": "https://cdn.modrinth.com/b.jar", "hashes": {"sha512": sha}}]
                            }),
                            _ => unreachable!(),
                        };
                        Ok(v)
                    }
                },
                |_| {},
            )
            .await;

            assert_eq!(cycle_res.unwrap().len(), 2);
        });
    }

    #[test]
    fn test_resolve_client_jar_and_early_validation() {
        use std::io::Write;
        use zip::write::SimpleFileOptions;

        let root = env::temp_dir().join(format!("collective-jar-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        let jar_path = root.join("collective-1.21.11.jar");
        {
            let file = std::fs::File::create(&jar_path).unwrap();
            let mut zw = zip::ZipWriter::new(file);
            zw.start_file("fabric.mod.json", SimpleFileOptions::default())
                .unwrap();
            zw.write_all(br#"{"id":"collective","depends":{"minecraft":"1.21.11"}}"#)
                .unwrap();
            zw.finish().unwrap();
        }

        launcher::validate_client_jar(&jar_path, "1.21.11").unwrap();
        assert!(launcher::validate_client_jar(&jar_path, "1.21.4").is_err());

        let range_jar = root.join("collective-range.jar");
        {
            let file = std::fs::File::create(&range_jar).unwrap();
            let mut zw = zip::ZipWriter::new(file);
            zw.start_file("fabric.mod.json", SimpleFileOptions::default())
                .unwrap();
            zw.write_all(br#"{"id":"collective","depends":{"minecraft":">=1.21.4 <1.21.5"}}"#)
                .unwrap();
            zw.finish().unwrap();
        }
        launcher::validate_client_jar(&range_jar, "1.21.4").unwrap();
        assert!(launcher::validate_client_jar(&range_jar, "1.21.11").is_err());

        assert!(config::managed_file_allows_id(
            "baritone.jar",
            Some("baritone-meteor")
        ));
        assert!(config::managed_file_allows_id(
            "baritone.jar",
            Some("baritone")
        ));
        assert!(!config::managed_file_allows_id(
            "baritone.jar",
            Some("sodium")
        ));

        assert!(launcher::match_client_asset_name(
            "collective-1.1.9-mc1.21.4.jar",
            "1.21.4"
        ));
        assert!(!launcher::match_client_asset_name(
            "collective-1.1.9-mc1.21.11.jar",
            "1.21.4"
        ));
        assert!(launcher::match_client_asset_name(
            "collective-1.1.9-mc26.2.jar",
            "26.2"
        ));

        let sha_a = "a".repeat(64);
        let sha_b = "b".repeat(64);
        let sums = launcher::parse_sha256_sums(&format!(
            "{sha_a}  collective-1.1.9-mc1.21.4.jar\n{sha_b} *collective-1.1.9-mc26.2.jar\n"
        ));
        assert_eq!(
            sums.get("collective-1.1.9-mc1.21.4.jar")
                .map(String::as_str),
            Some(sha_a.as_str())
        );
        assert_eq!(
            sums.get("collective-1.1.9-mc26.2.jar").map(String::as_str),
            Some(sha_b.as_str())
        );

        let release = json!({
            "tag_name": "v1.1.9",
            "assets": [
                {
                    "name": "collective-1.1.9-mc1.21.11.jar",
                    "browser_download_url": "https://github.com/sql2b2t/collective-client/releases/download/v1.1.9/collective-1.1.9-mc1.21.11.jar"
                },
                {
                    "name": "collective-1.1.9-mc1.21.4.jar",
                    "browser_download_url": "https://github.com/sql2b2t/collective-client/releases/download/v1.1.9/collective-1.1.9-mc1.21.4.jar"
                },
                {
                    "name": "SHA256SUMS.txt",
                    "browser_download_url": "https://github.com/sql2b2t/collective-client/releases/download/v1.1.9/SHA256SUMS.txt"
                }
            ]
        });
        let (sel, sums_url) = launcher::select_release_asset_from_json(&release, "1.21.4").unwrap();
        assert_eq!(sel.tag, "v1.1.9");
        assert_eq!(sel.name, "collective-1.1.9-mc1.21.4.jar");
        assert!(sums_url.is_some());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn test_installed_mod_icon_extraction() {
        use std::io::Write;
        use zip::write::SimpleFileOptions;

        let root = env::temp_dir().join(format!("collective-modicon-test-{}", std::process::id()));
        let mods_dir = root.join("1.21.11").join("mods");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&mods_dir).unwrap();

        let jar_path = mods_dir.join("iconmod.jar");
        let file = std::fs::File::create(&jar_path).unwrap();
        let mut zw = zip::ZipWriter::new(file);
        zw.start_file("fabric.mod.json", SimpleFileOptions::default())
            .unwrap();
        zw.write_all(
            br#"{"id":"iconmod","name":"Icon Mod","version":"1.0.0","icon":{"32":"assets/iconmod/32.png","64":"assets/iconmod/64.png"}}"#,
        )
        .unwrap();
        zw.start_file("assets/iconmod/64.png", SimpleFileOptions::default())
            .unwrap();
        zw.write_all(b"PNGDATA").unwrap();
        zw.finish().unwrap();

        let list =
            modrinth::list_installed_content(&root, "1.21.11", modrinth::ContentKind::Mod).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].icon_entry.as_deref(), Some("assets/iconmod/64.png"));
        let bytes =
            modrinth::read_mod_icon_bytes(&list[0].path, list[0].icon_entry.as_deref().unwrap())
                .unwrap();
        assert_eq!(bytes, b"PNGDATA");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn test_jvm_presets_log_tail_version_and_shared_sync() {
        use std::io::Write;
        use zip::write::SimpleFileOptions;

        assert_eq!(
            launcher::split_cli_args(" -XX:+UseG1GC   \"-Dfoo=bar baz\"  -Dx=1 ").unwrap(),
            vec!["-XX:+UseG1GC", "-Dfoo=bar baz", "-Dx=1"]
        );
        assert!(launcher::split_cli_args(r#"-Dfoo="bar"#).is_err());
        assert_eq!(launcher::gc_preset_flags("ZGC"), &["-XX:+UseZGC"]);
        assert!(launcher::gc_preset_flags("Авто").is_empty());
        assert!(launcher::is_newer_version("v1.2.0", "1.1.0"));
        assert!(!launcher::is_newer_version("v1.1.0", "1.1.0"));
        assert!(!launcher::is_newer_version("v1.0.9", "1.1.0"));

        let root = env::temp_dir().join(format!("collective-extras-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let g1 = root.join("1.21.4");
        let g2 = root.join("1.21.11");
        std::fs::create_dir_all(&g1).unwrap();
        std::fs::create_dir_all(&g2).unwrap();

        let log_file = g1.join("game.log");
        let lines: String = (1..=40).map(|i| format!("line {i}\n")).collect();
        std::fs::write(&log_file, lines).unwrap();
        let tail = launcher::read_log_tail(&log_file, 5);
        assert_eq!(tail, "line 36\nline 37\nline 38\nline 39\nline 40");
        std::fs::write(
            &log_file,
            format!("{}\nfinal one\nfinal two\n", "x".repeat(120_000)),
        )
        .unwrap();
        assert_eq!(
            launcher::read_log_tail(&log_file, 2),
            "final one\nfinal two"
        );

        std::fs::write(g1.join("options.txt"), "fov:90\n").unwrap();
        let shader_zip = g1.join("shaderpacks").join("testshader.zip");
        std::fs::create_dir_all(shader_zip.parent().unwrap()).unwrap();
        {
            let f = std::fs::File::create(&shader_zip).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            zw.start_file("pack.png", SimpleFileOptions::default())
                .unwrap();
            zw.write_all(b"SHADERICON").unwrap();
            zw.finish().unwrap();
        }
        launcher::sync_shared_after_exit(&root, &g1);
        launcher::sync_shared_before_launch(&root, &g2);
        assert_eq!(
            std::fs::read_to_string(g2.join("options.txt")).unwrap(),
            "fov:90\n"
        );
        assert!(g2.join("shaderpacks").join("testshader.zip").is_file());

        let shaders =
            modrinth::list_installed_content(&root, "1.21.11", modrinth::ContentKind::Shader)
                .unwrap();
        assert_eq!(shaders.len(), 1);
        assert_eq!(shaders[0].icon_entry.as_deref(), Some("pack.png"));
        let active_shader = g2.join("shaderpacks").join("testshader.zip");
        assert!(!modrinth::toggle_installed_mod(&root, &shaders[0]).unwrap());
        launcher::sync_shared_before_launch(&root, &g2);
        assert!(!active_shader.exists());
        let disabled_shaders =
            modrinth::list_installed_content(&root, "1.21.11", modrinth::ContentKind::Shader)
                .unwrap();
        assert_eq!(disabled_shaders.len(), 1);
        modrinth::delete_installed_mod(&root, &disabled_shaders[0]).unwrap();
        launcher::sync_shared_before_launch(&root, &g2);
        assert!(!active_shader.exists());
        assert!(shader_zip.is_file());
        std::fs::remove_file(&shader_zip).unwrap();
        launcher::sync_shared_before_launch(&root, &g1);
        assert!(!shader_zip.exists());
        assert!(
            modrinth::search_facets(modrinth::ContentKind::Shader, "1.21.11")
                .contains("project_type:shader")
        );
        assert!(
            modrinth::search_facets(modrinth::ContentKind::ResourcePack, "26.2")
                .contains("project_type:resourcepack")
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn test_copy_if_newer_preserves_mtime_and_stops_ping_pong() {
        let root =
            std::env::temp_dir().join(format!("collective-mtime-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let src = root.join("shared").join("pack.zip");
        let dst = root.join("1.21.11").join("resourcepacks").join("pack.zip");
        std::fs::create_dir_all(src.parent().unwrap()).unwrap();
        std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
        std::fs::write(&src, b"pack-bytes").unwrap();
        // Make the source look one hour old so a fresh copy is unambiguously "newer".
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        let f = std::fs::File::options().write(true).open(&src).unwrap();
        f.set_modified(old).unwrap();
        drop(f);

        launcher::copy_if_newer(&src, &dst);
        assert_eq!(std::fs::read(&dst).unwrap(), b"pack-bytes");
        let src_m = std::fs::metadata(&src).unwrap().modified().unwrap();
        let dst_m = std::fs::metadata(&dst).unwrap().modified().unwrap();
        assert_eq!(
            src_m, dst_m,
            "mtime must be preserved, otherwise the pack is copied back"
        );

        // The reverse direction must now be a no-op (this is the ping-pong that used to happen).
        launcher::copy_if_newer(&dst, &src);
        assert_eq!(std::fs::metadata(&src).unwrap().modified().unwrap(), old);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn test_symlink_target_is_safe() {
        use std::path::Path;
        let dest = PathBuf::from("/tmp/java-extract");
        let link = dest.join("lib").join("link");
        // Relative, staying inside the extraction root.
        assert!(java::symlink_target_is_safe(
            &link,
            Path::new("../legal/lib.so"),
            &dest
        ));
        // Absolute targets and escapes must be rejected.
        assert!(!java::symlink_target_is_safe(
            &link,
            Path::new("/etc/passwd"),
            &dest
        ));
        assert!(!java::symlink_target_is_safe(
            &link,
            Path::new("../../../../etc"),
            &dest
        ));
    }
}
