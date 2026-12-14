use crate::config::{
    default_root_dir, find_target, list_profiles, profile_root, settings_file_path,
    valid_profile_name, Properties, TARGETS,
};
use crate::diagnostics::ReportSource;
use crate::java;
use crate::launcher;
use crate::modrinth::{self, ContentKind, InstalledMod, ModEntry, ModUpdate, PreparedModUpdate};
use crate::preparation::{Preparation, CANCELLED};
use crate::shader::{make_paint_callback, BackdropShader, ShaderUniforms};
use crate::theme::{
    color_to_vec3, lerp_color, palette_from_props, selected_theme, theme_names, to_hex,
    ResolvedTheme, ThemePalette, CUSTOM,
};
use eframe::egui::{
    self, Align, Color32, ColorImage, FontFamily, FontId, Id, Layout, Pos2, Rect, RichText,
    Rounding, Shape, Stroke, TextureHandle, Vec2,
};
use regex::Regex;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::runtime::Runtime;

const LOGO_BYTES: &[u8] = include_bytes!("../../ui/collective-logo.png");
const ICON_BYTES: &[u8] = include_bytes!("../../ui/icon.png");
/// How long a failed icon download is remembered before trying again.
const ICON_CACHE_SOFT_LIMIT: usize = 200;
const ICON_RETRY_AFTER: Duration = Duration::from_secs(30);
/// Shared layout grid so every tab lines up: one gap, one right-hand button column,
/// one row height for fields/combos/secondary buttons.
const LAYOUT_GAP: f32 = 8.0;
const SIDE_BUTTON_W: f32 = 80.0;
const ROW_H: f32 = 38.0;
const PRIMARY_H: f32 = 44.0;
const SUBTAB_H: f32 = 32.0;

const DEFAULT_PROFILE: &str = "Основной профиль";

/// Expands a leading `~` / `~user` to the home directory (users type it in the path field;
/// `fs::canonicalize` would otherwise create a literal `~` folder in the cwd).
fn expand_tilde(input: &str) -> String {
    if input == "~" {
        return dirs::home_dir()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|| input.to_string());
    }
    if let Some(rest) = input
        .strip_prefix("~/")
        .or_else(|| input.strip_prefix("~\\"))
    {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest).to_string_lossy().to_string();
        }
    }
    input.to_string()
}

const TYPING_FEEDBACK_DURATION: Duration = Duration::from_millis(260);

struct TypingFeedback {
    bytes: Range<usize>,
    started: Instant,
}

fn inserted_text(before: &str, after: &str) -> Option<Range<usize>> {
    let prefix = before
        .chars()
        .zip(after.chars())
        .take_while(|(a, b)| a == b)
        .map(|(_, c)| c.len_utf8())
        .sum::<usize>();
    let suffix = before[prefix..]
        .chars()
        .rev()
        .zip(after[prefix..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(_, c)| c.len_utf8())
        .sum::<usize>();
    let end = after.len() - suffix;
    (end > prefix).then_some(prefix..end)
}

struct TextFieldOpts<'a> {
    id: &'static str,
    hint: &'a str,
    enabled: bool,
    width: f32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Install,
    Mods,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ModsSubTab {
    Catalog,
    Installed,
}

#[derive(Clone, Copy)]
enum LaunchStage {
    Client,
    Java,
    Files,
}

impl LaunchStage {
    fn label(self) -> &'static str {
        match self {
            Self::Client => "Проверяем клиент…",
            Self::Java => "Проверяем Java…",
            Self::Files => "Готовим игру…",
        }
    }
}

enum UiEvent {
    OpenFailed(String),
    Status(String),
    /// Result of a native folder/file picker run off the UI thread.
    PickedInstallDir(PathBuf),
    PickedJava(PathBuf),
    Progress(Option<f32>),
    LoaderUpdate(String, String),
    LaunchStage(LaunchStage),
    GameSpawned,
    GameSetupFailed(String, ReportSource),
    RepairFinished(String),
    ProfileArchiveSelected(Result<(PathBuf, String, String), String>),
    ProfileTransferFinished(Result<Option<(String, String)>, String>),
    GameExited(Result<(), String>, ReportSource),
    DiagnosticReady(String),
    ClientUpdateChecked {
        mc: String,
        generation: u64,
        manual: bool,
        result: Result<Option<String>, String>,
    },
    ClientChanged(String, Result<String, String>),
    Versions(u64, Result<Vec<(String, String)>, String>),
    ModsSearchOk {
        generation: u64,
        append: bool,
        kind: ContentKind,
        query: String,
        version: String,
        results: Vec<ModEntry>,
        total_hits: usize,
        next_offset: usize,
        has_more: bool,
    },
    ModsSearchErr {
        generation: u64,
        err: String,
    },
    RestorePlan(Result<Vec<InstalledMod>, String>),
    JarsSelected(Vec<PathBuf>),
    LibraryReport(Result<String, String>),
    ModUpdateChecked {
        root: PathBuf,
        mc: String,
        result: Result<Option<Box<PreparedModUpdate>>, String>,
    },
    ModChangeDone(Result<String, String>),
    ModUpdatesFound {
        generation: u64,
        updates: Vec<ModUpdate>,
    },
    InstalledModsLoaded {
        generation: u64,
        mc: String,
        kind: ContentKind,
        result: Result<Vec<InstalledMod>, String>,
    },
    IconLoaded {
        url: String,
        image: Option<ColorImage>,
    },
}

enum ProfileTransfer {
    Clone,
    Export,
    Import { path: PathBuf, mc: String },
}

struct ProfileTransferDialog {
    action: ProfileTransfer,
    name: String,
    include_worlds: bool,
}

#[derive(Clone)]
struct EventTx {
    tx: Sender<UiEvent>,
    ctx: egui::Context,
}

impl EventTx {
    // xdg-open can wait for the entire lifetime of the file manager.
    fn open_external(&self, target: impl Into<std::ffi::OsString>, create_dir: bool) {
        let target = target.into();
        let tx = self.clone();
        let result = std::thread::Builder::new()
            .name("open-external".into())
            .spawn(move || {
                if create_dir {
                    if let Err(e) = std::fs::create_dir_all(&target) {
                        tx.send(UiEvent::OpenFailed(format!(
                            "Не удалось создать папку {}. {e}",
                            target.to_string_lossy()
                        )));
                        return;
                    }
                }
                if let Err(e) = open::that_detached(&target) {
                    tx.send(UiEvent::OpenFailed(format!(
                        "Не удалось открыть {}. {e}",
                        target.to_string_lossy()
                    )));
                }
            });
        if let Err(e) = result {
            self.send(UiEvent::OpenFailed(format!(
                "Ошибка запуска внешнего приложения. {e}"
            )));
        }
    }

    fn send(&self, ev: UiEvent) {
        let _ = self.tx.send(ev);
        self.ctx.request_repaint();
    }
}

const APP_TITLE: &str = "collective loader";

fn build_viewport(icon: &Option<egui::IconData>, custom_chrome: bool) -> egui::ViewportBuilder {
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(APP_TITLE)
        .with_inner_size([420.0, 530.0])
        .with_min_inner_size([360.0, 440.0])
        .with_resizable(true)
        .with_decorations(!custom_chrome)
        .with_transparent(custom_chrome);
    if let Some(ic) = icon {
        viewport = viewport.with_icon(Arc::new(ic.clone()));
    }
    viewport
}

pub fn run_gui(safe_mode: bool, smoke: bool) -> Result<(), String> {
    let icon = load_window_icon();
    let options = eframe::NativeOptions {
        viewport: build_viewport(&icon, !safe_mode),
        ..Default::default()
    };
    let Err(err) = eframe::run_native(
        "Collective",
        options,
        Box::new(move |cc| Ok(Box::new(CollectiveApp::new(cc, !safe_mode, smoke)))),
    ) else {
        return Ok(());
    };

    // Winit cannot always recreate a failed event loop in the same process.
    // Retry once per backend with native decorations, then try X11 if present.
    let exe = std::env::current_exe().map_err(|e| format!("{err}. {e}"))?;
    let mut retry = std::process::Command::new(exe);
    retry.args(std::env::args_os().skip(1));
    if !safe_mode {
        eprintln!("Не удалось открыть окно: {err}. Пробую упрощённый режим.");
        retry.arg("--safe-mode");
    } else {
        #[cfg(target_os = "linux")]
        {
            let present = |name| std::env::var_os(name).is_some_and(|s| !s.is_empty());
            if !present("DISPLAY") || !(present("WAYLAND_DISPLAY") || present("WAYLAND_SOCKET")) {
                return Err(format!("Ошибка запуска окна: {err}"));
            }
            eprintln!("Не удалось открыть окно Wayland: {err}. Пробую X11.");
            retry
                .env_remove("WAYLAND_DISPLAY")
                .env_remove("WAYLAND_SOCKET");
        }
        #[cfg(not(target_os = "linux"))]
        return Err(format!("Ошибка запуска окна: {err}"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(format!("Ошибка повторного запуска: {}", retry.exec()))
    }
    #[cfg(not(unix))]
    match retry.status() {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(format!("Ошибка запуска окна: {err} ({status})")),
        Err(e) => Err(format!("Ошибка повторного запуска: {e}")),
    }
}

fn load_window_icon() -> Option<egui::IconData> {
    let img = image::load_from_memory(ICON_BYTES).ok()?.into_rgba8();
    let (w, h) = img.dimensions();
    Some(egui::IconData {
        rgba: img.into_raw(),
        width: w,
        height: h,
    })
}

fn install_ui_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let win_dir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".to_string());
    let win_reg = format!("{win_dir}\\Fonts\\segoeui.ttf");
    let win_bold = format!("{win_dir}\\Fonts\\segoeuib.ttf");
    let regular_candidates = [
        "/usr/share/fonts/inter/Inter.ttc",
        "/usr/share/fonts/TTF/Inter-Regular.ttf",
        "/usr/share/fonts/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
        win_reg.as_str(),
        "/System/Library/Fonts/SFNS.ttf",
        "/System/Library/Fonts/Supplemental/Arial.ttf",
        "/System/Library/Fonts/Helvetica.ttc",
    ];
    let bold_candidates = [
        "/usr/share/fonts/noto/NotoSans-Bold.ttf",
        "/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf",
        "/usr/share/fonts/TTF/Inter-Bold.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
        win_bold.as_str(),
        "/System/Library/Fonts/Supplemental/Arial Bold.ttf",
    ];

    let mut has_regular = false;
    for path in regular_candidates {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert("ui_regular".to_owned(), egui::FontData::from_owned(bytes));
            if let Some(vec) = fonts.families.get_mut(&FontFamily::Proportional) {
                vec.insert(0, "ui_regular".to_owned());
            }
            has_regular = true;
            break;
        }
    }

    // Add NotoSans-Regular as secondary fallback for full Cyrillic coverage if Inter.ttc lacked a glyph.
    if let Ok(noto_reg) = std::fs::read("/usr/share/fonts/noto/NotoSans-Regular.ttf") {
        fonts.font_data.insert(
            "noto_regular".to_owned(),
            egui::FontData::from_owned(noto_reg),
        );
        if let Some(vec) = fonts.families.get_mut(&FontFamily::Proportional) {
            let pos = if has_regular { 1 } else { 0 };
            vec.insert(pos.min(vec.len()), "noto_regular".to_owned());
        }
    }

    for (name, data) in [
        (
            "rubik_regular",
            include_bytes!("../../ui/fonts/Rubik-Regular.ttf").as_slice(),
        ),
        (
            "rubik_semibold",
            include_bytes!("../../ui/fonts/Rubik-SemiBold.ttf").as_slice(),
        ),
    ] {
        fonts
            .font_data
            .insert(name.to_owned(), egui::FontData::from_static(data));
    }
    if let Some(proportional) = fonts.families.get_mut(&FontFamily::Proportional) {
        proportional.insert(0, "rubik_regular".to_owned());
    }
    let mut bold_list = vec!["rubik_semibold".to_owned()];
    for path in bold_candidates {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert("ui_bold".to_owned(), egui::FontData::from_owned(bytes));
            bold_list.push("ui_bold".to_owned());
            break;
        }
    }
    if let Some(prop) = fonts.families.get(&FontFamily::Proportional) {
        bold_list.extend(prop.iter().cloned());
    }
    fonts
        .families
        .insert(FontFamily::Name("bold".into()), bold_list);

    ctx.set_fonts(fonts);
}

fn bold_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

struct CollectiveApp {
    rt: Arc<Runtime>,
    tx: EventTx,
    rx: Receiver<UiEvent>,
    props: Properties,
    palette: ThemePalette,
    theme_name: String,

    tab: Tab,
    prep_tasks: usize,
    launch_stage: Option<LaunchStage>,
    preparation: Option<Preparation>,
    offline_launch: bool,
    running_games: usize,
    close_prompt: bool,
    dl_progress: Option<f32>,
    loader_update: Option<(String, String)>,
    client_update: Option<String>,
    client_check_generation: u64,
    client_check_pending: bool,
    client_can_rollback: bool,
    profile_installed: bool,
    log_path: Option<PathBuf>,
    reports: HashMap<String, ReportSource>,
    diagnostic_preview: Option<String>,
    repair_result: Option<String>,
    java_setup_error: Option<String>,
    log_text: String,
    log_last_refresh: Instant,
    status: String,
    mods_status: String,
    error_queue: VecDeque<String>,

    // Install tab
    selected_mc: String,
    install_dir: String,
    profiles: Vec<String>,
    selected_profile: String,
    new_profile: Option<String>,
    profile_transfer: Option<ProfileTransferDialog>,
    install_dir_dirty: bool,
    loaded_profile_dir: Option<PathBuf>,

    // Mods tab
    catalog: catalog::Catalog,
    probe: Option<crate::recovery::Probe>,
    probe_log: Option<PathBuf>,
    mods_subtab: ModsSubTab,
    mod_update: Option<Box<PreparedModUpdate>>,
    rollback_available: bool,
    confirm_mod_rollback: Option<(PathBuf, String)>,
    /// Updates found by the background batch check, keyed by the installed file path.
    available_updates: HashMap<PathBuf, ModUpdate>,
    mod_kind: ContentKind,
    mod_mc: String,
    mod_query: String,
    mod_results: Vec<ModEntry>,
    installed_mods: Vec<InstalledMod>,
    selected_mod_idx: Option<usize>,
    mod_offset: usize,
    last_mod_query: String,
    last_mod_mc: String,
    last_mod_kind: ContentKind,
    search_generation: u64,
    mod_more_enabled: bool,
    icon_cache: HashMap<String, Option<TextureHandle>>,
    icon_retry_at: HashMap<String, Instant>,
    installed_mods_generation: u64,
    icon_inflight: HashSet<String>,

    // Settings tab
    username: String,
    java_mode_custom: bool,
    java_path: String,
    ram_mb: u32,
    max_ram_mb: u32,
    system_ram_mb: u32,
    gc_preset: String,
    extra_jvm_args: String,
    game_width: String,
    game_height: String,
    sync_shared: bool,
    reduce_motion: bool,

    // Visuals, shaders & motion
    custom_chrome: bool,
    smoke_frames: Option<u8>,
    logo_tex: Option<TextureHandle>,
    typing_feedback: HashMap<Id, TypingFeedback>,
    hyprland_requested: bool,
    last_window_height: f32,
    shader: Arc<Mutex<Option<BackdropShader>>>,
    shader_time: f32,
    last_frame_at: Instant,
    shader_mouse: [f32; 2],
    shader_pulse: f32,
    last_activity_at: Instant,
    applied_palette: Option<ThemePalette>,
    tab_anim_start: Option<Instant>,
    tab_slide_dir: f32,
}

mod app;
mod catalog;
mod frame;
mod hyprland;
mod tab_install;
mod tab_mods;
mod tab_settings;
mod widgets;

use hyprland::*;
use widgets::*;

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn typing_feedback_ranges_follow_utf8_boundaries() {
        let after = "а🙂в";
        let range = inserted_text("абв", after).unwrap();
        assert_eq!(&after[range], "🙂");
        assert_eq!(inserted_text("путь", "путь/"), Some(8..9));
        assert_eq!(inserted_text("abc", "ac"), None);
        assert_eq!(inserted_text("abc", "abc"), None);
    }

    #[test]
    fn test_expand_tilde() {
        let home = dirs::home_dir().unwrap();
        assert_eq!(expand_tilde("~"), home.to_string_lossy());
        assert_eq!(
            expand_tilde("~/collective"),
            home.join("collective").to_string_lossy()
        );
        assert_eq!(expand_tilde("/opt/mc"), "/opt/mc");
        assert_eq!(expand_tilde(""), "");
        // `~other` is left untouched (we do not resolve other users' homes).
        assert_eq!(expand_tilde("~root/x"), "~root/x");
    }

    #[test]
    fn folder_creation_failure_reaches_ui() {
        let (tx, rx) = mpsc::channel();
        let events = EventTx {
            tx,
            ctx: egui::Context::default(),
        };
        let invalid = std::env::current_exe().unwrap().join("mods");
        events.open_external(invalid, true);
        assert!(matches!(
            rx.recv_timeout(Duration::from_secs(5)),
            Ok(UiEvent::OpenFailed(message)) if message.contains("создать папку")
        ));
    }

    #[test]
    fn test_event_tx_requests_repaint_wakeup() {
        let ctx = egui::Context::default();
        let woken = Arc::new(AtomicBool::new(false));
        let woken_cb = woken.clone();
        ctx.set_request_repaint_callback(move |_info| {
            woken_cb.store(true, Ordering::SeqCst);
        });

        let (raw_tx, rx) = mpsc::channel();
        let tx = EventTx { tx: raw_tx, ctx };
        tx.send(UiEvent::Status("Готово".to_string()));

        assert!(woken.load(Ordering::SeqCst));
        assert!(matches!(rx.try_recv(), Ok(UiEvent::Status(_))));
    }

    #[test]
    fn test_decode_mod_icon_rejects_oversized_dimensions() {
        // Minimal valid 5000x1 PNG header/IHDR + IEND? Easier: construct valid 2x2 PNG and reject invalid bytes,
        // plus verify a 4097x1 PNG built via image crate is rejected cleanly.
        let mut buf = Vec::new();
        let img = image::RgbaImage::new(4097, 1);
        img.write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png)
            .unwrap();
        assert!(decode_mod_icon_bytes(&buf).is_none());

        let mut ok_buf = Vec::new();
        let ok_img = image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 128, 255]));
        ok_img
            .write_to(
                &mut std::io::Cursor::new(&mut ok_buf),
                image::ImageFormat::Png,
            )
            .unwrap();
        assert!(decode_mod_icon_bytes(&ok_buf).is_some());
    }
}
