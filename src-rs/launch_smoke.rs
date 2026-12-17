use crate::config::Target;
use crate::launcher::{
    new_game_log, read_log_tail, run_game_with_progress, unique_stamp, LaunchConfig, LaunchOptions,
};
use crate::preparation::Preparation;
use serde_json::json;
use sha1::{Digest, Sha1};
use sha2::Sha256;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use zip::{write::SimpleFileOptions, ZipWriter};

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write_mod(path: &Path, id: &str) {
    let mut zip = ZipWriter::new(File::create(path).unwrap());
    zip.start_file("fabric.mod.json", SimpleFileOptions::default())
        .unwrap();
    zip.write_all(
        json!({"id": id, "depends": {"minecraft": "1.21.11"}})
            .to_string()
            .as_bytes(),
    )
    .unwrap();
    zip.finish().unwrap();
}

#[test]
#[ignore = "requires a JDK with javac and jar"]
fn offline_launch_smoke() {
    let executable = |name| {
        let name = format!("{name}{}", std::env::consts::EXE_SUFFIX);
        std::env::var_os("COLLECTIVE_SMOKE_JAVA_HOME")
            .or_else(|| std::env::var_os("JAVA_HOME"))
            .map_or_else(
                || {
                    std::env::var_os("PATH")
                        .and_then(|path| {
                            std::env::split_paths(&path)
                                .map(|dir| dir.join(&name))
                                .find(|path| path.is_file())
                        })
                        .unwrap_or_else(|| PathBuf::from(&name))
                },
                |home| PathBuf::from(home).join("bin").join(&name),
            )
    };
    let scratch =
        Scratch(std::env::temp_dir().join(format!("Collective Проверка {}", unique_stamp())));
    let root = scratch.0.join("install");
    let game = root.join("1.21.11");
    let mods = game.join("mods");
    fs::create_dir_all(&mods).unwrap();
    let source = scratch.0.join("SmokeGame.java");
    fs::write(&source, r##"
import java.nio.file.*;
import java.nio.charset.StandardCharsets;
public class SmokeGame {
    public static void main(String[] args) throws Exception {
        if (!args[0].equals("argument with spaces")) throw new AssertionError("incorrect JVM args");
        if (Files.exists(Path.of("write-report"))) {
            var report = Path.of("crash-reports", "crash-test run-client.txt").toAbsolutePath();
            Files.createDirectories(report.getParent());
            Files.writeString(report, "Description: Smoke test\n\nExpectedFailure\n");
            System.out.write(("#@!@# Game crashed! Crash report saved to: #@!@# " + report + "\n").getBytes(StandardCharsets.UTF_8));
            System.exit(2);
        }
        if (Files.exists(Path.of("fail"))) {
            System.err.println("CurrentFailure");
            System.exit(3);
        }
        System.out.println("SmokeGame started");
    }
}
"##).unwrap();
    let run_tool = |cmd: &mut Command| {
        let output = cmd.current_dir(&scratch.0).output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    run_tool(Command::new(executable("javac")).args(["--release", "21", "SmokeGame.java"]));
    let version = root.join("versions/1.21.11");
    fs::create_dir_all(&version).unwrap();
    let game_jar = version.join("1.21.11.jar");
    run_tool(
        Command::new(executable("jar"))
            .args(["--create", "--file"])
            .arg(game_jar.strip_prefix(&scratch.0).unwrap())
            .arg("SmokeGame.class"),
    );
    let index = root.join("assets/indexes/smoke.json");
    fs::create_dir_all(index.parent().unwrap()).unwrap();
    fs::write(&index, r#"{"objects":{}}"#).unwrap();
    let descriptor = |path: &Path| {
        let bytes = fs::read(path).unwrap();
        json!({"url":"https://example.invalid/smoke", "sha1":hex::encode(Sha1::digest(&bytes)), "size":bytes.len()})
    };
    let mut assets = descriptor(&index);
    assets["id"] = json!("smoke");
    let metadata = json!([
        {"id":"1.21.11","downloads":{"client":descriptor(&game_jar)},"assetIndex":assets,"libraries":[]},
        {"mainClass":"SmokeGame","arguments":{"jvm":["-cp", concat!("$", "{classpath}")],"game":["argument with spaces"]},"libraries":[]}
    ]);
    fs::write(
        version.join("launch-metadata-smoke.json"),
        metadata.to_string(),
    )
    .unwrap();
    write_mod(&mods.join("fabric-api.jar"), "fabric-api");
    write_mod(&mods.join("baritone.jar"), "baritone");
    let hash = |path| -> &'static str {
        Box::leak(hex::encode(Sha256::digest(fs::read(path).unwrap())).into_boxed_str())
    };
    let target = Target {
        mc: "1.21.11",
        loader: "smoke",
        api: "smoke",
        java: 21,
        api_hash: hash(mods.join("fabric-api.jar")),
        bar_hash: hash(mods.join("baritone.jar")),
        baritone: "https://example.invalid/baritone.jar",
    };
    let client = scratch.0.join("client.jar");
    write_mod(&client, "collective");
    fs::write(mods.join("collective.jar"), b"broken client").unwrap();
    fs::write(game.join(".collective-cds"), b"archive directory blocked").unwrap();
    let java = executable("java");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let run = |repair| {
        let log = new_game_log(&game);
        let launched = AtomicBool::new(false);
        let preparation = Preparation::new();
        let options = LaunchOptions {
            offline: true,
            repair,
            preparation: &preparation,
            transfer: &|_| {},
            java_detected: &|_| {},
        };
        let config = LaunchConfig {
            target: &target,
            root: &root,
            resources_root: &root,
            user: "TestPlayer",
            ely: None,
            java_path: &java,
            client_jar: &client,
            ram_mb: 1024,
            gc_preset: "auto",
            extra_jvm_args: "",
            win_width: None,
            win_height: None,
            sync_shared: false,
            log_path: &log,
        };
        let result = rt.block_on(run_game_with_progress(
            config,
            &options,
            |_| {},
            || launched.store(true, Ordering::Relaxed),
            |_| {},
        ));
        (
            result,
            launched.load(Ordering::Relaxed),
            read_log_tail(&log, 12),
        )
    };
    let (result, launched, _) = run(true);
    result.unwrap();
    assert!(!launched);
    assert_eq!(
        fs::read(mods.join("collective.jar")).unwrap(),
        fs::read(&client).unwrap()
    );

    let (result, launched, log) = run(false);
    result.unwrap();
    assert!(launched && log.contains("SmokeGame started"), "{log}");

    // A failed launch with a new mod must not replace the working manifest.
    assert!(crate::recovery::restore_plan(&root, target.mc)
        .unwrap()
        .is_empty());
    write_mod(&mods.join("extra.jar"), "extra");
    fs::write(game.join("write-report"), "").unwrap();
    assert!(run(false).0.unwrap_err().contains("ExpectedFailure"));
    fs::remove_file(game.join("write-report")).unwrap();
    fs::write(game.join("fail"), "").unwrap();
    let error = run(false).0.unwrap_err();
    assert!(
        error.contains("CurrentFailure") && !error.contains("ExpectedFailure"),
        "{error}"
    );

    let changes = crate::recovery::restore_plan(&root, target.mc).unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].filename, "extra.jar");
    assert!(changes[0].enabled);
    fs::remove_file(index).unwrap();
    let (failure, launched, _) = run(false);
    assert!(!launched && failure.unwrap_err().contains("smoke.json"));
    let history = crate::profiles::PlayHistory::load(&game);
    assert_eq!(
        history.launches, 3,
        "repairs and setup errors are not sessions"
    );
    assert_eq!(
        history.recent.iter().map(|s| s.success).collect::<Vec<_>>(),
        [false, false, true]
    );
}

#[test]
fn probe_copies_dependencies_without_touching_worlds() {
    use crate::modrinth::{list_installed_content, ContentKind};
    use crate::recovery::Probe;
    let scratch = Scratch(std::env::temp_dir().join(unique_stamp()));
    let root = scratch.0.clone();
    let mc = "1.21.11";
    let g = root.join(mc);
    fs::create_dir_all(g.join("mods")).unwrap();
    fs::create_dir_all(g.join("saves/Example")).unwrap();
    fs::write(g.join("saves/Example/level.dat"), b"protected world").unwrap();
    for (name, data) in [
        ("root", json!({"id":"root","depends":{"alias":"*"}})),
        (
            "library",
            json!({"id":"library","provides":["alias"],"depends":{"other":"*"}}),
        ),
        ("other", json!({"id":"other","depends":{"library":"*"}})),
        ("unrelated", json!({"id":"unrelated"})),
    ] {
        let mut zip =
            zip::ZipWriter::new(fs::File::create(g.join(format!("mods/{name}.jar"))).unwrap());
        zip.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(data.to_string().as_bytes()).unwrap();
        zip.finish().unwrap();
    }
    let list = list_installed_content(&root, mc, ContentKind::Mod).unwrap();
    let mut p = Probe::new(root.clone(), mc.into(), &list);
    p.files = vec!["root.jar".into()];
    let dest = root.join(".diagnostic").join(unique_stamp());
    p.stage(&dest).unwrap();
    let copy = dest.join(mc);
    for name in ["root", "library", "other"] {
        assert!(copy.join(format!("mods/{name}.jar")).exists());
    }
    assert!(!copy.join("mods/unrelated.jar").exists());
    assert!(!copy.join("saves").exists());
    assert_eq!(
        fs::read(g.join("saves/Example/level.dat")).unwrap(),
        b"protected world"
    );
    assert_eq!(
        list_installed_content(&root, mc, ContentKind::Mod)
            .unwrap()
            .len(),
        4
    );
}
