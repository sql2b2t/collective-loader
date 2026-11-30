use crate::config::{default_root_dir, find_target, settings_file_path, Properties, TARGETS};
use crate::java;
use crate::launcher;
use crate::modrinth::{self, ContentKind, InstalledMod, ModEntry};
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
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::runtime::Runtime;

const LOGO_BYTES: &[u8] = include_bytes!("../ui/collective-logo.png");
const ICON_BYTES: &[u8] = include_bytes!("../ui/icon.png");
/// How long a failed icon download is remembered before trying again.
const ICON_RETRY_AFTER: Duration = Duration::from_secs(30);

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

enum UiEvent {
    Status(String),
    Progress(Option<f32>),
    LoaderUpdate(String, String),
    GameSpawned,
    GameSetupFailed(String),
    GameExited(Result<(), String>),
    ModsSearchOk {
        generation: u64,
        append: bool,
        kind: ContentKind,
        query: String,
        version: String,
        results: Vec<ModEntry>,
    },
    ModsSearchErr {
        generation: u64,
        err: String,
    },
    ModInstallDone(Result<(), String>),
    ModChangeDone(Result<String, String>),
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

#[derive(Clone)]
struct EventTx {
    tx: Sender<UiEvent>,
    ctx: egui::Context,
}

impl EventTx {
    fn send(&self, ev: UiEvent) {
        let _ = self.tx.send(ev);
        self.ctx.request_repaint();
    }
}

fn build_viewport(icon: &Option<egui::IconData>, custom_chrome: bool) -> egui::ViewportBuilder {
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Collective")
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

pub fn run_gui() -> Result<(), String> {
    let icon = load_window_icon();
    let options = eframe::NativeOptions {
        viewport: build_viewport(&icon, true),
        ..Default::default()
    };

    match eframe::run_native(
        "Collective",
        options,
        Box::new(|cc| Ok(Box::new(CollectiveApp::new(cc, true)))),
    ) {
        Ok(()) => Ok(()),
        Err(first_err) => {
            // Fallback for environments without compositor / alpha framebuffer support (e.g. bare X11 or VMs).
            let fallback_options = eframe::NativeOptions {
                viewport: build_viewport(&icon, false),
                ..Default::default()
            };
            eframe::run_native(
                "Collective",
                fallback_options,
                Box::new(|cc| Ok(Box::new(CollectiveApp::new(cc, false)))),
            )
            .map_err(|second_err| {
                format!("Ошибка запуска окна: {first_err}; резервный запуск: {second_err}")
            })
        }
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

fn install_system_fonts(ctx: &egui::Context) {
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

    let mut bold_list = Vec::new();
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
    running_games: usize,
    dl_progress: Option<f32>,
    loader_update: Option<(String, String)>,
    show_log_modal: bool,
    log_text: String,
    log_last_refresh: Instant,
    status: String,
    mods_status: String,
    error_modal: Option<String>,

    // Install tab
    selected_mc: String,
    install_dir: String,

    // Mods tab
    mods_subtab: ModsSubTab,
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
    gc_preset: String,
    extra_jvm_args: String,
    game_width: String,
    game_height: String,
    sync_shared: bool,
    reduce_motion: bool,

    // Visuals, shaders & motion
    custom_chrome: bool,
    logo_tex: Option<TextureHandle>,
    typing_pulses: HashMap<&'static str, Instant>,
    hyprland_requested: bool,
    last_window_height: f32,
    shader: Arc<Mutex<Option<BackdropShader>>>,
    shader_time: f32,
    last_frame_at: Instant,
    shader_mouse: [f32; 2],
    shader_pulse: f32,
    tab_anim_start: Option<Instant>,
    tab_slide_dir: f32,
}

impl CollectiveApp {
    fn new(cc: &eframe::CreationContext<'_>, custom_chrome: bool) -> Self {
        install_system_fonts(&cc.egui_ctx);
        let rt = Arc::new(
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(4)
                .enable_all()
                .build()
                .expect("tokio runtime"),
        );
        let (raw_tx, rx) = mpsc::channel();
        let tx = EventTx {
            tx: raw_tx,
            ctx: cc.egui_ctx.clone(),
        };
        let (props, init_error, init_status) = match Properties::load_from(&settings_file_path()) {
            Ok(p) => (p, None, "Готов к запуску".to_string()),
            Err(e) => (
                Properties::default(),
                Some(e),
                "Ошибка загрузки настроек".to_string(),
            ),
        };
        let palette = palette_from_props(&props);
        let theme_name = selected_theme(&props);

        let default_mc = {
            let v = props.get("version", "1.21.11");
            if find_target(&v).is_some() {
                v
            } else {
                "1.21.11".to_string()
            }
        };
        let install_dir = props.get("directory", &default_root_dir().to_string_lossy());
        let username = props.get("username", "Player");
        let java_mode_custom = props.get("javaMode", "auto") == "custom";
        let java_path = props.get("java", "");
        // Never offer more RAM than the machine has; keep at least the slider minimum.
        let max_ram_mb = java::system_ram_mb().clamp(1024, 65536);
        let ram_mb = props
            .get("ramMb", "3072")
            .parse::<u32>()
            .unwrap_or(3072)
            .clamp(1024, max_ram_mb);
        let gc_preset = match props.get("jvmGc", "Авто").as_str() {
            "G1GC" => "G1GC".to_string(),
            "ZGC" => "ZGC".to_string(),
            _ => "Авто".to_string(),
        };
        let extra_jvm_args = props.get("jvmArgs", "");
        let game_width = props.get("gameWidth", "");
        let game_height = props.get("gameHeight", "");
        let sync_shared = props.get("syncSharedConfig", "false") == "true";
        let reduce_motion = props.get("reduceMotion", "false") == "true";

        let logo_tex = image::load_from_memory(LOGO_BYTES).ok().map(|img| {
            let rgba = img.into_rgba8();
            let size = [rgba.width() as usize, rgba.height() as usize];
            let cimg = ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
            cc.egui_ctx
                .load_texture("collective_logo", cimg, egui::TextureOptions::NEAREST)
        });

        ResolvedTheme::from_palette(&palette).apply(&cc.egui_ctx);

        let shader_opt = cc.gl.as_ref().and_then(|gl| BackdropShader::new(gl).ok());
        let shader = Arc::new(Mutex::new(shader_opt));

        let initial_tab = match std::env::var("COLLECTIVE_TEST_TAB").ok().as_deref() {
            Some("mods") => Tab::Mods,
            Some("settings") => Tab::Settings,
            _ => Tab::Install,
        };

        let mut app = Self {
            rt,
            tx,
            rx,
            props,
            palette,
            theme_name,
            tab: initial_tab,
            prep_tasks: 0,
            running_games: 0,
            dl_progress: None,
            loader_update: None,
            show_log_modal: false,
            log_text: String::new(),
            log_last_refresh: Instant::now(),
            status: init_status,
            mods_status: "Готово".to_string(),
            error_modal: init_error,
            selected_mc: default_mc.clone(),
            install_dir,
            mods_subtab: ModsSubTab::Catalog,
            mod_kind: ContentKind::Mod,
            mod_mc: default_mc,
            mod_query: String::new(),
            mod_results: Vec::new(),
            installed_mods: Vec::new(),
            selected_mod_idx: None,
            mod_offset: 0,
            last_mod_query: String::new(),
            last_mod_mc: String::new(),
            last_mod_kind: ContentKind::Mod,
            search_generation: 0,
            mod_more_enabled: false,
            icon_cache: HashMap::new(),
            icon_retry_at: HashMap::new(),
            installed_mods_generation: 0,
            icon_inflight: HashSet::new(),
            username,
            java_mode_custom,
            java_path,
            ram_mb,
            max_ram_mb,
            gc_preset,
            extra_jvm_args,
            game_width,
            game_height,
            sync_shared,
            reduce_motion,
            custom_chrome,
            logo_tex,
            typing_pulses: HashMap::new(),
            hyprland_requested: false,
            last_window_height: if initial_tab == Tab::Settings {
                510.0
            } else {
                530.0
            },
            shader,
            shader_time: 0.0,
            last_frame_at: Instant::now(),
            shader_mouse: [0.5, 0.25],
            shader_pulse: 0.0,
            tab_anim_start: None,
            tab_slide_dir: 0.0,
        };
        if initial_tab == Tab::Mods {
            app.mod_results = vec![
                ModEntry {
                    id: "AANobbMI".to_string(),
                    title: "Sodium".to_string(),
                    description:
                        "A modern rendering engine for Minecraft that greatly improves performance."
                            .to_string(),
                    icon_url: String::new(),
                    downloads: 120_000_000,
                },
                ModEntry {
                    id: "PtjYWJkn".to_string(),
                    title: "Sodium Extra".to_string(),
                    description: "Extra options for Sodium.".to_string(),
                    icon_url: String::new(),
                    downloads: 50_000_000,
                },
            ];
        }
        let tx_upd = app.tx.clone();
        app.rt.spawn(async move {
            if let Some((tag, url)) = launcher::check_loader_update().await {
                tx_upd.send(UiEvent::LoaderUpdate(tag, url));
            }
        });
        app
    }

    fn save_props(&mut self) -> Result<(), String> {
        self.props.save_to(&settings_file_path())
    }

    fn poll_events(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                UiEvent::Status(s) => {
                    self.status = s.clone();
                    if self.tab == Tab::Mods {
                        self.mods_status = s;
                    }
                }
                UiEvent::Progress(p) => self.dl_progress = p,
                UiEvent::LoaderUpdate(tag, url) => self.loader_update = Some((tag, url)),
                UiEvent::GameSpawned => {
                    self.prep_tasks = self.prep_tasks.saturating_sub(1);
                    if self.prep_tasks == 0 {
                        self.dl_progress = None;
                    }
                    self.running_games += 1;
                    if self.prep_tasks == 0 {
                        self.status = if self.running_games > 1 {
                            format!("Запущено окон Minecraft: {}", self.running_games)
                        } else {
                            "Minecraft запущен".to_string()
                        };
                    }
                }
                UiEvent::GameSetupFailed(e) => {
                    self.prep_tasks = self.prep_tasks.saturating_sub(1);
                    if self.prep_tasks == 0 {
                        self.dl_progress = None;
                    }
                    if self.prep_tasks == 0 && self.running_games == 0 {
                        self.status = "Ошибка запуска".to_string();
                    }
                    self.error_modal = Some(e);
                }
                UiEvent::GameExited(res) => {
                    self.running_games = self.running_games.saturating_sub(1);
                    if let Err(e) = res {
                        if self.prep_tasks == 0 && self.running_games == 0 {
                            self.status = "Ошибка запуска".to_string();
                        }
                        self.error_modal = Some(e);
                    } else if self.prep_tasks == 0 && self.running_games > 0 {
                        self.status = if self.running_games > 1 {
                            format!("Запущено окон Minecraft: {}", self.running_games)
                        } else {
                            "Minecraft запущен".to_string()
                        };
                    }
                }
                UiEvent::ModsSearchOk {
                    generation,
                    append,
                    kind,
                    query,
                    version,
                    results,
                } => {
                    if generation == self.search_generation {
                        let empty = results.is_empty();
                        if append {
                            self.mod_results.extend(results);
                        } else {
                            self.mod_results = results;
                            self.selected_mod_idx = None;
                        }
                        self.last_mod_kind = kind;
                        self.last_mod_query = query;
                        self.last_mod_mc = version;
                        self.mod_offset += 40;
                        self.mod_more_enabled = !empty;
                        self.mods_status = if self.mod_results.is_empty() {
                            "Ничего не найдено".to_string()
                        } else {
                            format!("Показано: {}", self.mod_results.len())
                        };
                    }
                }
                UiEvent::ModsSearchErr { generation, err } => {
                    if generation == self.search_generation {
                        self.mods_status = format!("Ошибка поиска: {err}");
                        self.mod_more_enabled = false;
                    }
                }
                UiEvent::ModInstallDone(res) => {
                    self.prep_tasks = self.prep_tasks.saturating_sub(1);
                    self.refresh_installed_mods();
                    if let Err(e) = res {
                        self.status = "Ошибка установки".to_string();
                        self.mods_status = self.status.clone();
                        self.error_modal = Some(e);
                    }
                }
                UiEvent::ModChangeDone(res) => {
                    self.prep_tasks = self.prep_tasks.saturating_sub(1);
                    self.refresh_installed_mods();
                    match res {
                        Ok(message) => self.mods_status = message,
                        Err(err) => self.error_modal = Some(err),
                    }
                }
                UiEvent::InstalledModsLoaded {
                    generation,
                    mc,
                    kind,
                    result,
                } => {
                    // Ignore a stale answer if the user already switched version/tab or refreshed meanwhile.
                    if generation == self.installed_mods_generation
                        && mc == self.mod_mc
                        && kind == self.mod_kind
                    {
                        match result {
                            Ok(list) => {
                                if self.mods_status == "Обновление списка…" {
                                    self.mods_status = format!("Установлено: {}", list.len());
                                }
                                self.installed_mods = list;
                            }
                            Err(e) => self.mods_status = e,
                        }
                    }
                }
                UiEvent::IconLoaded { url, image } => {
                    self.icon_inflight.remove(&url);
                    if self.icon_cache.len() > 120 {
                        self.icon_cache.clear();
                    }
                    match image {
                        // Cache decoded textures; a network/decode failure is remembered only briefly
                        // so a flaky connection does not leave the catalog icon-less until restart.
                        Some(img) => {
                            let tex = ctx.load_texture(
                                format!("mod_icon_{url}"),
                                img,
                                egui::TextureOptions::LINEAR,
                            );
                            self.icon_cache.insert(url, Some(tex));
                        }
                        None => {
                            self.icon_retry_at
                                .insert(url, Instant::now() + ICON_RETRY_AFTER);
                        }
                    }
                }
            }
        }
    }

    fn start_install(&mut self) {
        let Some(target) = find_target(&self.selected_mc) else {
            return;
        };
        let dir = expand_tilde(self.install_dir.trim());
        let dir = dir.as_str();
        if dir.is_empty() {
            self.error_modal = Some("Укажи каталог установки.".to_string());
            return;
        }

        let root = std::fs::canonicalize(dir).unwrap_or_else(|_| PathBuf::from(dir));
        let root_abs = if root.is_absolute() {
            root
        } else {
            std::env::current_dir().unwrap_or_default().join(root)
        };

        self.props.set("version", self.selected_mc.clone());
        self.props
            .set("directory", root_abs.to_string_lossy().to_string());
        self.props.set("ramMb", self.ram_mb.to_string());
        if let Err(e) = self.save_props() {
            self.error_modal = Some(e);
            return;
        }

        let user = self.username.clone();
        let custom_mode = self.java_mode_custom;
        let preferred_java = self.java_path.clone();
        let ram_mb = self.ram_mb;
        let gc_preset = self.gc_preset.clone();
        let extra_jvm_args = self.extra_jvm_args.clone();
        let win_width = self
            .game_width
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|&v| v >= 320);
        let win_height = self
            .game_height
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|&v| v >= 240);
        let sync_shared = self.sync_shared;
        let tx = self.tx.clone();

        self.prep_tasks += 1;
        self.dl_progress = None;
        self.status = format!("Подготовка Minecraft {}", target.mc);

        self.rt.spawn(async move {
            let tx_client = tx.clone();
            let tx_client_prog = tx.clone();
            let client_jar = match launcher::ensure_client_jar_with_progress(
                target.mc,
                move |msg| {
                    tx_client.send(UiEvent::Status(msg.to_string()));
                },
                move |prog| {
                    tx_client_prog.send(UiEvent::Progress(prog));
                },
            )
            .await
            {
                Ok(p) => p,
                Err(e) => {
                    tx.send(UiEvent::GameSetupFailed(e));
                    return;
                }
            };

            tx.send(UiEvent::Status(format!("Поиск Java {}…", target.java)));
            let java_res = if custom_mode {
                java::custom(target.java, &preferred_java)
            } else {
                let tx_java = tx.clone();
                let tx_java_prog = tx.clone();
                java::find_or_download_with_progress(
                    target.java,
                    &preferred_java,
                    move |msg| {
                        tx_java.send(UiEvent::Status(msg.to_string()));
                    },
                    move |prog| {
                        tx_java_prog.send(UiEvent::Progress(prog));
                    },
                )
                .await
            };
            let java_bin = match java_res {
                Ok(p) => p,
                Err(e) => {
                    tx.send(UiEvent::GameSetupFailed(e));
                    return;
                }
            };
            tx.send(UiEvent::Status(format!("Java: {}", java_bin.display())));

            let tx_log = tx.clone();
            let tx_started = tx.clone();
            let tx_prog = tx.clone();
            let spawned = Arc::new(AtomicBool::new(false));
            let spawned_cb = spawned.clone();
            let cfg = launcher::LaunchConfig {
                target,
                root: &root_abs,
                user: &user,
                java_path: &java_bin,
                client_jar: &client_jar,
                ram_mb,
                gc_preset: &gc_preset,
                extra_jvm_args: &extra_jvm_args,
                win_width,
                win_height,
                sync_shared,
            };
            let res = launcher::run_game_with_progress(
                cfg,
                move |msg| {
                    tx_log.send(UiEvent::Status(msg.to_string()));
                },
                move || {
                    spawned_cb.store(true, Ordering::SeqCst);
                    tx_started.send(UiEvent::GameSpawned);
                },
                move |prog| {
                    tx_prog.send(UiEvent::Progress(prog));
                },
            )
            .await;

            if spawned.load(Ordering::SeqCst) {
                tx.send(UiEvent::GameExited(res));
            } else {
                let err = res
                    .err()
                    .unwrap_or_else(|| "Не удалось запустить Minecraft".to_string());
                tx.send(UiEvent::GameSetupFailed(err));
            }
        });
    }

    fn search_mods(&mut self, append: bool) {
        let query = self.mod_query.trim().to_string();
        let version = self.mod_mc.clone();
        let kind = self.mod_kind;
        if append
            && (query != self.last_mod_query
                || version != self.last_mod_mc
                || kind != self.last_mod_kind)
        {
            self.mod_offset = 0;
            self.search_mods(false);
            return;
        }
        let offset = if append { self.mod_offset } else { 0 };
        if !append {
            self.mod_offset = 0;
        }
        self.search_generation += 1;
        let generation = self.search_generation;
        self.mod_more_enabled = false;
        self.mods_status = "Поиск на Modrinth…".to_string();

        let tx = self.tx.clone();
        self.rt.spawn(async move {
            match modrinth::search_content(kind, &query, &version, offset).await {
                Ok(results) => {
                    tx.send(UiEvent::ModsSearchOk {
                        generation,
                        append,
                        kind,
                        query,
                        version,
                        results,
                    });
                }
                Err(err) => {
                    tx.send(UiEvent::ModsSearchErr { generation, err });
                }
            }
        });
    }

    fn install_selected_mod(&mut self) {
        if self.prep_tasks > 0 {
            return;
        }
        let Some(idx) = self.selected_mod_idx else {
            return;
        };
        let Some(entry) = self.mod_results.get(idx).cloned() else {
            return;
        };
        let version = self.mod_mc.clone();
        let kind = self.mod_kind;
        let root = self.mods_root_dir();

        self.prep_tasks += 1;
        self.status = format!("Установка {}…", entry.title);
        self.mods_status = self.status.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let tx_log = tx.clone();
            let res = modrinth::install_content(kind, &entry.id, &version, &root, move |msg| {
                tx_log.send(UiEvent::Status(msg.to_string()));
            })
            .await;
            if res.is_ok() {
                tx.send(UiEvent::Status(format!("Установлено: {}", entry.title)));
            }
            tx.send(UiEvent::ModInstallDone(res));
        });
    }

    fn request_icon(&mut self, url: &str) {
        if url.is_empty() || self.icon_cache.contains_key(url) || self.icon_inflight.contains(url) {
            return;
        }
        if self
            .icon_retry_at
            .get(url)
            .is_some_and(|t| Instant::now() < *t)
        {
            return;
        }
        self.icon_retry_at.remove(url);
        if !(url.starts_with("https://cdn.modrinth.com/")
            || url.starts_with("https://cdn-raw.modrinth.com/"))
        {
            return;
        }
        self.icon_inflight.insert(url.to_string());
        let url_owned = url.to_string();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let img = fetch_mod_icon(&url_owned).await;
            tx.send(UiEvent::IconLoaded {
                url: url_owned,
                image: img,
            });
        });
    }

    fn request_local_icon(&mut self, item: &InstalledMod) -> String {
        let key = format!("jar:{}", item.path.display());
        if self.icon_cache.contains_key(&key) || self.icon_inflight.contains(&key) {
            return key;
        }
        let Some(ref entry) = item.icon_entry else {
            self.icon_cache.insert(key.clone(), None);
            return key;
        };
        self.icon_inflight.insert(key.clone());
        let jar_path = item.path.clone();
        let entry_name = entry.clone();
        let key_owned = key.clone();
        let tx = self.tx.clone();
        self.rt.spawn_blocking(move || {
            let img = modrinth::read_mod_icon_bytes(&jar_path, &entry_name)
                .and_then(|bytes| decode_mod_icon_bytes(&bytes));
            tx.send(UiEvent::IconLoaded {
                url: key_owned,
                image: img,
            });
        });
        key
    }

    fn save_settings(&mut self) {
        let name = self.username.trim().to_string();
        let java_p = self.java_path.trim().to_string();
        let user_re = Regex::new(r"^[A-Za-z0-9_]{3,16}$").expect("valid regex");
        if !user_re.is_match(&name) {
            self.error_modal = Some(
                "Имя игрока должно содержать от 3 до 16 латинских букв, цифр или символов _."
                    .to_string(),
            );
            return;
        }
        if self.java_mode_custom && java_p.is_empty() {
            self.error_modal = Some("Выбери исполняемый файл Java.".to_string());
            return;
        }
        let gw = parse_optional_dim(&self.game_width, 320, "Ширина окна");
        let gh = parse_optional_dim(&self.game_height, 240, "Высота окна");
        let (gw, gh) = match (gw, gh) {
            (Ok(w), Ok(h)) => (w, h),
            (Err(e), _) | (_, Err(e)) => {
                self.error_modal = Some(e);
                return;
            }
        };
        self.username = name.clone();
        self.java_path = java_p.clone();
        self.props.set("username", name);
        self.props.set("java", java_p);
        self.props.set(
            "javaMode",
            if self.java_mode_custom {
                "custom"
            } else {
                "auto"
            },
        );
        self.props.remove("clientJar");
        self.props.set("ramMb", self.ram_mb.to_string());
        self.props.set("jvmGc", self.gc_preset.clone());
        self.props
            .set("jvmArgs", self.extra_jvm_args.trim().to_string());
        self.props
            .set("gameWidth", gw.map(|v| v.to_string()).unwrap_or_default());
        self.props
            .set("gameHeight", gh.map(|v| v.to_string()).unwrap_or_default());
        self.props
            .set("syncSharedConfig", self.sync_shared.to_string());
        self.props
            .set("reduceMotion", self.reduce_motion.to_string());

        match self.save_props() {
            Ok(()) => {
                self.status = "Настройки сохранены".to_string();
                self.switch_tab(Tab::Install);
            }
            Err(e) => self.error_modal = Some(e),
        }
    }

    fn mods_root_dir(&self) -> PathBuf {
        let dir = expand_tilde(self.install_dir.trim());
        if dir.is_empty() {
            default_root_dir()
        } else {
            PathBuf::from(dir)
        }
    }

    fn refresh_installed_mods(&mut self) {
        // Opens every jar to read fabric.mod.json: keep that off the UI thread.
        let root = self.mods_root_dir();
        let mc = self.mod_mc.clone();
        let kind = self.mod_kind;
        let tx = self.tx.clone();
        self.installed_mods_generation = self.installed_mods_generation.wrapping_add(1);
        let generation = self.installed_mods_generation;
        self.rt.spawn_blocking(move || {
            let result = modrinth::list_installed_content(&root, &mc, kind);
            tx.send(UiEvent::InstalledModsLoaded {
                generation,
                mc,
                kind,
                result,
            });
        });
    }

    fn refresh_game_log(&mut self) {
        let log_path = self
            .mods_root_dir()
            .join(&self.selected_mc)
            .join("game.log");
        let tail = launcher::read_log_tail(&log_path, 120);
        self.log_text = if tail.is_empty() {
            format!("Журнал пока пуст: {}", log_path.display())
        } else {
            tail
        };
        self.log_last_refresh = Instant::now();
    }

    fn switch_tab(&mut self, next: Tab) {
        if self.tab == next {
            return;
        }
        let ord = |t: Tab| match t {
            Tab::Install => 0_i32,
            Tab::Mods => 1_i32,
            Tab::Settings => 2_i32,
        };
        self.tab_slide_dir = if ord(next) > ord(self.tab) { 1.0 } else { -1.0 };
        self.tab_anim_start = Some(Instant::now());
        self.tab = next;
    }

    fn typing_text_edit(
        &mut self,
        ui: &mut egui::Ui,
        opts: TextFieldOpts<'_>,
        value: &mut String,
        theme: &ResolvedTheme,
    ) -> egui::Response {
        let TextFieldOpts {
            id,
            hint,
            enabled,
            width,
        } = opts;
        let now = Instant::now();
        let pulse_alpha = if enabled && !self.reduce_motion {
            if let Some(started) = self.typing_pulses.get(id) {
                let elapsed = now.duration_since(*started).as_secs_f32();
                if elapsed < 0.220 {
                    ui.ctx().request_repaint();
                    if elapsed < 0.035 {
                        (elapsed / 0.035) * 0.95
                    } else if elapsed < 0.080 {
                        0.95 - ((elapsed - 0.035) / 0.045) * 0.35
                    } else {
                        0.60 * (1.0 - (elapsed - 0.080) / 0.140).powi(2)
                    }
                } else {
                    0.0
                }
            } else {
                0.0
            }
        } else {
            0.0
        };

        let edit_id = ui.make_persistent_id(id);
        let is_focused = enabled && ui.memory(|m| m.has_focus(edit_id));
        let anim_dur = if self.reduce_motion { 0.0 } else { 0.14 };
        let focus_t = ui
            .ctx()
            .animate_bool_with_time(edit_id.with("focus"), is_focused, anim_dur);

        let (rect, hover_resp) =
            ui.allocate_exact_size(Vec2::new(width, 38.0), egui::Sense::hover());
        let hover_t = ui.ctx().animate_bool_with_time(
            edit_id.with("hover"),
            enabled && hover_resp.hovered(),
            anim_dur,
        );

        let fill = if !enabled {
            theme.raised_disabled
        } else {
            lerp_color(
                theme.raised,
                theme.raised_hover,
                (hover_t * 0.55).max(focus_t * 0.40),
            )
        };

        // Soft outer typing halo when pulse is active
        if pulse_alpha > 0.01 {
            let expand = 1.5 + 3.0 * pulse_alpha;
            let halo_rect = rect.expand(expand);
            let halo_alpha = (pulse_alpha * 70.0).round() as u8;
            ui.painter().rect_filled(
                halo_rect,
                Rounding::same(10.0 + expand * 0.6),
                Color32::from_rgba_unmultiplied(
                    theme.accent.r(),
                    theme.accent.g(),
                    theme.accent.b(),
                    halo_alpha,
                ),
            );
        }

        let border_t = focus_t.max(pulse_alpha);
        let frame_stroke = if border_t > 0.01 {
            Stroke::new(
                2.0_f32 + 0.6_f32 * pulse_alpha,
                Color32::from_rgba_unmultiplied(
                    theme.accent.r(),
                    theme.accent.g(),
                    theme.accent.b(),
                    (border_t.clamp(0.0, 1.0) * 255.0).round() as u8,
                ),
            )
        } else {
            Stroke::NONE
        };

        let text_col = if enabled { theme.text } else { theme.muted };
        let hint_col = if enabled {
            theme.muted
        } else {
            Color32::from_rgba_unmultiplied(theme.muted.r(), theme.muted.g(), theme.muted.b(), 140)
        };

        ui.painter()
            .rect(rect, Rounding::same(10.0), fill, frame_stroke);

        let inner_rect = rect.shrink2(Vec2::new(10.0, 9.0));
        let mut child_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(inner_rect)
                .layout(Layout::left_to_right(Align::Center)),
        );
        if !enabled {
            child_ui.disable();
        }
        let resp = child_ui.add(
            egui::TextEdit::singleline(value)
                .id(edit_id)
                .font(FontId::proportional(12.5))
                .text_color(text_col)
                .hint_text(RichText::new(hint).color(hint_col).size(12.5))
                .frame(false)
                .desired_width(inner_rect.width()),
        );

        if resp.changed() && resp.has_focus() && !self.reduce_motion {
            self.typing_pulses.insert(id, Instant::now());
            self.shader_pulse = 0.9;
        }
        resp
    }
}

fn md_combo_h(
    ui: &mut egui::Ui,
    id: &str,
    selected: &mut String,
    options: &[&str],
    width: f32,
    height: f32,
    theme: &ResolvedTheme,
) -> bool {
    let combo_id = ui.make_persistent_id(id);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), egui::Sense::click());
    let open = ui.memory(|m| m.is_popup_open(combo_id));
    if resp.clicked() {
        ui.memory_mut(|m| m.toggle_popup(combo_id));
    }

    let anim_dur = if ui.ctx().input(|_| false) { 0.0 } else { 0.14 };
    let hover_t =
        ui.ctx()
            .animate_bool_with_time(combo_id.with("hover"), resp.hovered() || open, anim_dur);
    let bg = lerp_color(theme.raised, theme.raised_hover, hover_t);
    let focus_t = ui
        .ctx()
        .animate_bool_with_time(combo_id.with("open"), open, anim_dur);
    let stroke = if focus_t > 0.01 {
        Stroke::new(
            2.0_f32,
            Color32::from_rgba_unmultiplied(
                theme.accent.r(),
                theme.accent.g(),
                theme.accent.b(),
                (focus_t * 255.0).round() as u8,
            ),
        )
    } else {
        Stroke::NONE
    };
    ui.painter().rect(rect, Rounding::same(12.0), bg, stroke);

    let text_pos = Pos2::new(rect.left() + 16.0, rect.center().y);
    ui.painter().text(
        text_pos,
        egui::Align2::LEFT_CENTER,
        selected.as_str(),
        FontId::proportional(13.0),
        theme.text,
    );

    // Pink downward arrow triangle on the right
    let cx = rect.right() - 18.0;
    let cy = rect.center().y;
    let tri = vec![
        Pos2::new(cx - 4.5, cy - 2.5),
        Pos2::new(cx + 4.5, cy - 2.5),
        Pos2::new(cx, cy + 3.0),
    ];
    ui.painter()
        .add(Shape::convex_polygon(tri, theme.accent, Stroke::NONE));

    let mut changed = false;
    egui::popup_below_widget(
        ui,
        combo_id,
        &resp,
        egui::PopupCloseBehavior::CloseOnClick,
        |ui| {
            ui.set_min_width(width - 10.0);
            ui.set_max_height(240.0);
            egui::Frame::none()
                .fill(theme.raised)
                .rounding(Rounding::same(12.0))
                .inner_margin(egui::Margin::same(5.0))
                .show(ui, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        for &opt in options {
                            let is_sel = *selected == opt;
                            let (item_rect, item_resp) = ui.allocate_exact_size(
                                Vec2::new(ui.available_width(), 34.0),
                                egui::Sense::click(),
                            );
                            let item_bg = if is_sel || item_resp.hovered() {
                                theme.selected
                            } else {
                                Color32::TRANSPARENT
                            };
                            ui.painter()
                                .rect_filled(item_rect, Rounding::same(8.0), item_bg);
                            ui.painter().text(
                                Pos2::new(item_rect.left() + 12.0, item_rect.center().y),
                                egui::Align2::LEFT_CENTER,
                                opt,
                                FontId::proportional(13.0),
                                theme.text,
                            );
                            if item_resp.clicked() {
                                if *selected != opt {
                                    *selected = opt.to_string();
                                    changed = true;
                                }
                                ui.memory_mut(|m| m.close_popup());
                            }
                        }
                    });
                });
        },
    );
    changed
}

fn md_combo(
    ui: &mut egui::Ui,
    id: &str,
    selected: &mut String,
    options: &[&str],
    width: f32,
    theme: &ResolvedTheme,
) -> bool {
    md_combo_h(ui, id, selected, options, width, 46.0, theme)
}

fn md_color_picker(
    ui: &mut egui::Ui,
    id: &str,
    rgb: &mut [u8; 3],
    width: f32,
    theme: &ResolvedTheme,
) -> bool {
    let popup_id = ui.make_persistent_id(id);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 34.0), egui::Sense::click());
    let open = ui.memory(|m| m.is_popup_open(popup_id));
    if resp.clicked() {
        ui.memory_mut(|m| m.toggle_popup(popup_id));
    }

    let bg = if resp.hovered() || open {
        theme.selected
    } else {
        theme.raised
    };
    let stroke = if open {
        Stroke::new(2.0_f32, theme.accent)
    } else {
        Stroke::NONE
    };
    ui.painter().rect(rect, Rounding::same(12.0), bg, stroke);

    let swatch_rect = Rect::from_center_size(
        Pos2::new(rect.left() + 18.0, rect.center().y),
        Vec2::new(16.0, 16.0),
    );
    ui.painter().rect(
        swatch_rect,
        Rounding::same(4.0),
        Color32::from_rgb(rgb[0], rgb[1], rgb[2]),
        Stroke::new(1.0_f32, Color32::from_white_alpha(40)),
    );
    ui.painter().text(
        Pos2::new(rect.left() + 34.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        to_hex(*rgb),
        FontId::proportional(12.5),
        theme.text,
    );

    let cx = rect.right() - 16.0;
    let cy = rect.center().y;
    let tri = vec![
        Pos2::new(cx - 4.0, cy - 2.0),
        Pos2::new(cx + 4.0, cy - 2.0),
        Pos2::new(cx, cy + 3.0),
    ];
    ui.painter()
        .add(Shape::convex_polygon(tri, theme.accent, Stroke::NONE));

    let mut changed = false;
    egui::popup_below_widget(
        ui,
        popup_id,
        &resp,
        egui::PopupCloseBehavior::CloseOnClickOutside,
        |ui| {
            egui::Frame::none()
                .fill(theme.surface)
                .rounding(Rounding::same(16.0))
                .inner_margin(egui::Margin::same(12.0))
                .show(ui, |ui| {
                    let mut c = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
                    if egui::color_picker::color_picker_color32(
                        ui,
                        &mut c,
                        egui::color_picker::Alpha::Opaque,
                    ) {
                        *rgb = [c.r(), c.g(), c.b()];
                        changed = true;
                    }
                });
        },
    );
    changed
}

async fn fetch_mod_icon(url: &str) -> Option<ColorImage> {
    const MAX_ICON_BYTES: usize = 3 * 1024 * 1024;
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(15))
        .user_agent("collective-local-launcher/1.0")
        .build()
        .ok()?;
    let mut resp = client.get(url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    if resp
        .content_length()
        .is_some_and(|len| len > MAX_ICON_BYTES as u64)
    {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = resp.chunk().await.ok()? {
        if bytes.len().saturating_add(chunk.len()) > MAX_ICON_BYTES {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    decode_mod_icon_bytes(&bytes)
}

fn decode_mod_icon_bytes(bytes: &[u8]) -> Option<ColorImage> {
    use image::{ImageDecoder, ImageReader, Limits};
    use std::io::Cursor;

    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);

    let decoder = reader.into_decoder().ok()?;
    let (w, h) = decoder.dimensions();
    if w == 0 || h == 0 || w > 4096 || h > 4096 || (w as u64) * (h as u64) > 16_777_216 {
        return None;
    }

    let img = image::DynamicImage::from_decoder(decoder).ok()?;
    let thumb = img.resize(96, 96, image::imageops::FilterType::Triangle);
    let rgba = thumb.into_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Some(ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()))
}

fn primary_button(
    ui: &mut egui::Ui,
    label: &str,
    enabled: bool,
    width: f32,
    reduce_motion: bool,
    theme: &ResolvedTheme,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(width, 44.0),
        if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    let anim_dur = if reduce_motion { 0.0 } else { 0.14 };
    let hover_t =
        ui.ctx()
            .animate_bool_with_time(resp.id.with("hover"), enabled && resp.hovered(), anim_dur);
    let fill = if !enabled {
        theme.accent_disabled
    } else {
        lerp_color(theme.accent, theme.accent_hover, hover_t)
    };
    let text_col = if enabled {
        theme.on_accent
    } else {
        theme.on_accent_disabled
    };
    ui.painter().rect_filled(rect, Rounding::same(22.0), fill);
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        bold_font(13.0),
        text_col,
    );
    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}

fn tonal_button(
    ui: &mut egui::Ui,
    label: &str,
    enabled: bool,
    size: Vec2,
    reduce_motion: bool,
    theme: &ResolvedTheme,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(
        size,
        if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    let anim_dur = if reduce_motion { 0.0 } else { 0.14 };
    let hover_t =
        ui.ctx()
            .animate_bool_with_time(resp.id.with("hover"), enabled && resp.hovered(), anim_dur);
    let fill = if !enabled {
        theme.selected_disabled
    } else {
        lerp_color(theme.selected, theme.scroll_thumb, hover_t * 0.65)
    };
    let text_col = if enabled { theme.text } else { theme.muted };
    ui.painter().rect_filled(rect, Rounding::same(16.0), fill);
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        FontId::proportional(13.0),
        text_col,
    );
    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}

fn handle_window_resize(ctx: &egui::Context) {
    let rect = ctx.screen_rect();
    let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) else {
        return;
    };
    let edge = 6.0_f32;
    let corner = 12.0_f32;
    let left = pos.x <= rect.left() + edge;
    let right = pos.x >= rect.right() - edge;
    let top = pos.y <= rect.top() + edge;
    let bottom = pos.y >= rect.bottom() - edge;

    let near_left = pos.x <= rect.left() + corner;
    let near_right = pos.x >= rect.right() - corner;
    let near_top = pos.y <= rect.top() + corner;
    let near_bottom = pos.y >= rect.bottom() - corner;

    let dir = if (left || top) && near_left && near_top {
        Some((
            egui::ResizeDirection::NorthWest,
            egui::CursorIcon::ResizeNorthWest,
        ))
    } else if (right || top) && near_right && near_top {
        Some((
            egui::ResizeDirection::NorthEast,
            egui::CursorIcon::ResizeNorthEast,
        ))
    } else if (left || bottom) && near_left && near_bottom {
        Some((
            egui::ResizeDirection::SouthWest,
            egui::CursorIcon::ResizeSouthWest,
        ))
    } else if (right || bottom) && near_right && near_bottom {
        Some((
            egui::ResizeDirection::SouthEast,
            egui::CursorIcon::ResizeSouthEast,
        ))
    } else if left {
        Some((
            egui::ResizeDirection::West,
            egui::CursorIcon::ResizeHorizontal,
        ))
    } else if right {
        Some((
            egui::ResizeDirection::East,
            egui::CursorIcon::ResizeHorizontal,
        ))
    } else if top {
        Some((
            egui::ResizeDirection::North,
            egui::CursorIcon::ResizeVertical,
        ))
    } else if bottom {
        Some((
            egui::ResizeDirection::South,
            egui::CursorIcon::ResizeVertical,
        ))
    } else {
        None
    };

    if let Some((resize_dir, cursor)) = dir {
        ctx.set_cursor_icon(cursor);
        if ctx.input(|i| i.pointer.primary_pressed()) {
            #[cfg(target_os = "macos")]
            {
                ctx.data_mut(|d| d.insert_temp(Id::new("mac_resize_dir"), resize_dir));
            }
            #[cfg(not(target_os = "macos"))]
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(resize_dir));
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        if !ctx.input(|i| i.pointer.primary_down()) {
            ctx.data_mut(|d| d.remove::<egui::ResizeDirection>(Id::new("mac_resize_dir")));
        } else if let Some(active_dir) =
            ctx.data(|d| d.get_temp::<egui::ResizeDirection>(Id::new("mac_resize_dir")))
        {
            let delta = ctx.input(|i| i.pointer.delta());
            if delta != Vec2::ZERO {
                let cur = rect.size();
                let mut next = cur;
                match active_dir {
                    egui::ResizeDirection::East => next.x += delta.x,
                    egui::ResizeDirection::South => next.y += delta.y,
                    egui::ResizeDirection::SouthEast => {
                        next.x += delta.x;
                        next.y += delta.y;
                    }
                    egui::ResizeDirection::NorthEast => {
                        next.x += delta.x;
                    }
                    egui::ResizeDirection::SouthWest => {
                        next.y += delta.y;
                    }
                    _ => {}
                }
                next.x = next.x.max(360.0);
                next.y = next.y.max(440.0);
                if next != cur {
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(next));
                }
            }
        }
    }
}

fn parse_optional_dim(raw: &str, min_val: u32, label: &str) -> Result<Option<u32>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let val = trimmed
        .parse::<u32>()
        .map_err(|_| format!("{label}: введи целое число или оставь пустым"))?;
    if val < min_val || val > 7680 {
        return Err(format!("{label}: допустимо от {min_val} до 7680"));
    }
    Ok(Some(val))
}

fn draw_diamond_icon(painter: &egui::Painter, center: Pos2, radius: f32, color: Color32) {
    let pts = vec![
        Pos2::new(center.x, center.y - radius),
        Pos2::new(center.x + radius, center.y),
        Pos2::new(center.x, center.y + radius),
        Pos2::new(center.x - radius, center.y),
    ];
    painter.add(Shape::convex_polygon(pts, color, Stroke::NONE));
}

fn draw_progress_bar(
    ui: &mut egui::Ui,
    busy: bool,
    progress: Option<f32>,
    reduce_motion: bool,
    theme: &ResolvedTheme,
) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 4.0), egui::Sense::hover());
    let dur = if reduce_motion { 0.0 } else { 0.20 };
    let active_t = ui
        .ctx()
        .animate_bool_with_time(Id::new("busy_progress"), busy, dur);
    if active_t <= 0.01 {
        ui.painter()
            .rect_filled(rect, Rounding::same(2.0), theme.track_idle);
        return;
    }
    let track = lerp_color(theme.track_idle, theme.raised, active_t);
    ui.painter().rect_filled(rect, Rounding::same(2.0), track);
    let bar_col = Color32::from_rgba_unmultiplied(
        theme.accent.r(),
        theme.accent.g(),
        theme.accent.b(),
        (active_t * 255.0).round() as u8,
    );
    if let Some(frac) = progress {
        let filled_w = (width * frac.clamp(0.0, 1.0)).max(2.0);
        let bar_rect =
            Rect::from_min_max(rect.min, Pos2::new(rect.left() + filled_w, rect.bottom()));
        ui.painter()
            .rect_filled(bar_rect, Rounding::same(2.0), bar_col);
        return;
    }
    if reduce_motion {
        ui.painter()
            .rect_filled(rect, Rounding::same(2.0), theme.accent);
        return;
    }
    let raw_t = (ui.ctx().input(|i| i.time) as f32 * 0.85).fract();
    let t = raw_t * raw_t * (3.0 - 2.0 * raw_t);
    let seg_w = (width * 0.35).max(30.0);
    let x0 = rect.left() - seg_w + (width + seg_w) * t;
    let bar_rect = Rect::from_min_max(
        Pos2::new(x0.max(rect.left()), rect.top()),
        Pos2::new((x0 + seg_w).min(rect.right()), rect.bottom()),
    );
    if bar_rect.width() > 0.0 {
        ui.painter()
            .rect_filled(bar_rect, Rounding::same(2.0), bar_col);
    }
}

impl eframe::App for CollectiveApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        if let Some(gl_ctx) = gl {
            if let Ok(mut guard) = self.shader.lock() {
                if let Some(s) = guard.take() {
                    s.destroy(gl_ctx);
                }
            }
        }
        // A running Minecraft is awaited from a `spawn_blocking` task. Dropping the runtime the
        // normal way blocks *forever* until that task (i.e. the game) exits, so the launcher
        // process would linger invisibly after its window is gone. Shut down in the background
        // instead: the game keeps running, the launcher exits immediately.
        let old_rt = std::mem::replace(
            &mut self.rt,
            Arc::new(
                tokio::runtime::Builder::new_current_thread()
                    .build()
                    .expect("current-thread runtime"),
            ),
        );
        match Arc::try_unwrap(old_rt) {
            Ok(rt) => rt.shutdown_background(),
            // Any other holder keeps the runtime alive; nothing to do here then.
            Err(rt) => std::mem::forget(rt),
        }
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if !self.hyprland_requested {
            self.hyprland_requested = true;
            request_hyprland_floating(self.last_window_height as u32);
        }

        let now = Instant::now();
        let dt = now
            .duration_since(self.last_frame_at)
            .as_secs_f32()
            .min(0.1);
        self.last_frame_at = now;

        if !self.reduce_motion {
            self.shader_time += dt;
            if self.prep_tasks > 0 {
                self.shader_pulse = (self.shader_pulse + dt * 1.5).min(0.75);
            } else {
                self.shader_pulse = (self.shader_pulse - dt * 2.4).max(0.0);
            }
            if let Some(pos) = ctx.pointer_latest_pos() {
                let scr = ctx.screen_rect();
                let target_mx = (pos.x / scr.width().max(1.0)).clamp(0.0, 1.0);
                let target_my = (pos.y / scr.height().max(1.0)).clamp(0.0, 1.0);
                let k = 1.0 - (-10.0 * dt).exp();
                self.shader_mouse[0] += (target_mx - self.shader_mouse[0]) * k;
                self.shader_mouse[1] += (target_my - self.shader_mouse[1]) * k;
            }
            let focused = ctx.input(|i| i.focused);
            if focused || self.prep_tasks > 0 {
                ctx.request_repaint_after(Duration::from_millis(16));
            }
        } else {
            self.shader_pulse = 0.0;
        }

        self.poll_events(ctx);
        if self.custom_chrome {
            handle_window_resize(ctx);
        }
        let theme = ResolvedTheme::from_palette(&self.palette);
        theme.apply(ctx);

        let screen_rect = ctx.screen_rect();
        let corner_radius = if self.custom_chrome { 24.0 } else { 0.0 };
        let uniforms = ShaderUniforms {
            width: screen_rect.width(),
            height: screen_rect.height(),
            time: self.shader_time,
            bg: color_to_vec3(theme.background),
            surface: color_to_vec3(theme.surface),
            accent: color_to_vec3(theme.accent),
            mouse: self.shader_mouse,
            pulse: self.shader_pulse,
            radius: corner_radius,
        };

        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(Color32::TRANSPARENT)
                    .rounding(Rounding::same(corner_radius))
                    .stroke(Stroke::NONE)
                    .inner_margin(egui::Margin::same(0.0)),
            )
            .show(ctx, |ui| {
                let has_shader = self.shader.lock().map(|g| g.is_some()).unwrap_or(false);
                if has_shader {
                    ui.painter().add(make_paint_callback(
                        screen_rect,
                        self.shader.clone(),
                        uniforms,
                    ));
                } else {
                    ui.painter().rect_filled(
                        screen_rect,
                        Rounding::same(corner_radius),
                        theme.background,
                    );
                }

                ui.spacing_mut().item_spacing.y = 0.0;
                if self.custom_chrome {
                    // Titlebar: padding 8 12 0 12, spacing 4, buttons 34x34
                    egui::Frame::none()
                        .inner_margin(egui::Margin {
                            left: 12.0,
                            right: 12.0,
                            top: 8.0,
                            bottom: 0.0,
                        })
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                let drag_w = (ui.available_width() - 76.0).max(40.0);
                                let drag_area = ui.allocate_response(
                                    Vec2::new(drag_w, 34.0),
                                    egui::Sense::drag(),
                                );
                                if drag_area.drag_started_by(egui::PointerButton::Primary) {
                                    ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                                }

                                for (sym, is_close) in [("—", false), ("×", true)] {
                                    let (brect, bresp) = ui.allocate_exact_size(
                                        Vec2::new(34.0, 34.0),
                                        egui::Sense::click(),
                                    );
                                    let h_dur = if self.reduce_motion { 0.0 } else { 0.12 };
                                    let h_t = ctx.animate_bool_with_time(
                                        bresp.id.with("win_btn"),
                                        bresp.hovered(),
                                        h_dur,
                                    );
                                    if h_t > 0.01 {
                                        ui.painter().rect_filled(
                                            brect,
                                            Rounding::same(20.0),
                                            Color32::from_rgba_unmultiplied(
                                                theme.raised.r(),
                                                theme.raised.g(),
                                                theme.raised.b(),
                                                (h_t * 255.0).round() as u8,
                                            ),
                                        );
                                    }
                                    ui.painter().text(
                                        brect.center(),
                                        egui::Align2::CENTER_CENTER,
                                        sym,
                                        FontId::proportional(16.0),
                                        lerp_color(theme.muted, theme.text, h_t),
                                    );
                                    if bresp.clicked() {
                                        if is_close {
                                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                                        } else {
                                            ctx.send_viewport_cmd(
                                                egui::ViewportCommand::Minimized(true),
                                            );
                                        }
                                    }
                                }
                            });
                        });
                } else {
                    ui.add_space(12.0);
                }

                // Hero with smooth logo collapse/expand
                let hero_dur = if self.reduce_motion { 0.0 } else { 0.22 };
                let hero_t = ctx.animate_bool_with_time(
                    Id::new("hero_logo"),
                    self.tab != Tab::Mods,
                    hero_dur,
                );
                let hero_bottom = 12.0 + 4.0 * hero_t;
                egui::Frame::none()
                    .inner_margin(egui::Margin {
                        left: 20.0,
                        right: 20.0,
                        top: 0.0,
                        bottom: hero_bottom,
                    })
                    .show(ui, |ui| {
                        ui.vertical_centered(|ui| {
                            ui.spacing_mut().item_spacing.y = 4.0 + 3.0 * hero_t;
                            if hero_t > 0.02 {
                                if let Some(tex) = &self.logo_tex {
                                    let h = 72.0 * hero_t;
                                    let tint = Color32::from_rgba_unmultiplied(
                                        255,
                                        255,
                                        255,
                                        (hero_t * 255.0).round() as u8,
                                    );
                                    ui.add(
                                        egui::Image::new(tex)
                                            .fit_to_exact_size(Vec2::new(h, h))
                                            .tint(tint),
                                    );
                                }
                            }
                            ui.label(RichText::new("COLLECTIVE").color(theme.text).size(18.0));
                            let sub = if self.tab == Tab::Mods {
                                "Каталог Modrinth"
                            } else {
                                "Minecraft client"
                            };
                            ui.label(RichText::new(sub).color(theme.muted).size(12.0));
                        });
                    });

                // Navigation with smooth sliding pill indicator
                egui::Frame::none()
                    .inner_margin(egui::Margin {
                        left: 24.0,
                        right: 24.0,
                        top: 0.0,
                        bottom: 12.0,
                    })
                    .show(ui, |ui| {
                        let gap = if self.tab == Tab::Mods { 3.0 } else { 8.0 };
                        ui.spacing_mut().item_spacing.x = gap;
                        ui.horizontal(|ui| {
                            let widths = [110.0_f32, 78.0, 108.0];
                            let total_tabs_w: f32 = widths.iter().sum::<f32>() + gap * 2.0;
                            let pad = ((ui.available_width() - total_tabs_w) / 2.0).max(0.0);
                            ui.add_space(pad);

                            let nav_origin_x = ui.cursor().left();
                            let nav_top_y = ui.cursor().top();
                            let active_idx = match self.tab {
                                Tab::Install => 0,
                                Tab::Mods => 1,
                                Tab::Settings => 2,
                            };
                            let target_x = nav_origin_x
                                + widths.iter().take(active_idx).sum::<f32>()
                                + gap * (active_idx as f32);
                            let target_w = widths[active_idx];

                            let pill_dur = if self.reduce_motion { 0.0 } else { 0.22 };
                            let pill_x = ctx.animate_value_with_time(
                                Id::new("nav_pill_x"),
                                target_x,
                                pill_dur,
                            );
                            let pill_w = ctx.animate_value_with_time(
                                Id::new("nav_pill_w"),
                                target_w,
                                pill_dur,
                            );
                            let pill_rect = Rect::from_min_size(
                                Pos2::new(pill_x, nav_top_y),
                                Vec2::new(pill_w, 34.0),
                            );
                            ui.painter().rect_filled(
                                pill_rect,
                                Rounding::same(22.0),
                                theme.selected,
                            );

                            for ((tab_id, label), w) in [
                                (Tab::Install, "Установка"),
                                (Tab::Mods, "Mods"),
                                (Tab::Settings, "Настройки"),
                            ]
                            .into_iter()
                            .zip(widths)
                            {
                                let active = self.tab == tab_id;
                                let (nrect, nresp) = ui
                                    .allocate_exact_size(Vec2::new(w, 34.0), egui::Sense::click());
                                let h_dur = if self.reduce_motion { 0.0 } else { 0.14 };
                                let h_t = ctx.animate_bool_with_time(
                                    nresp.id.with("nav_hover"),
                                    !active && nresp.hovered(),
                                    h_dur,
                                );
                                if h_t > 0.01 {
                                    ui.painter().rect_filled(
                                        nrect,
                                        Rounding::same(22.0),
                                        Color32::from_rgba_unmultiplied(
                                            theme.raised.r(),
                                            theme.raised.g(),
                                            theme.raised.b(),
                                            (h_t * 255.0).round() as u8,
                                        ),
                                    );
                                }
                                let fg = if active {
                                    theme.text
                                } else {
                                    lerp_color(theme.muted, theme.text, h_t * 0.5)
                                };
                                ui.painter().text(
                                    nrect.center(),
                                    egui::Align2::CENTER_CENTER,
                                    label,
                                    FontId::proportional(13.0),
                                    fg,
                                );
                                let nresp = nresp.on_hover_cursor(egui::CursorIcon::PointingHand);
                                if nresp.clicked() && self.tab != tab_id {
                                    if self.tab == Tab::Install && tab_id == Tab::Mods {
                                        self.props.set("version", self.selected_mc.clone());
                                        self.props.set("directory", self.install_dir.clone());
                                        let _ = self.save_props();
                                        self.mod_mc = self.selected_mc.clone();
                                    }
                                    self.switch_tab(tab_id);
                                    if tab_id == Tab::Mods && self.mod_results.is_empty() {
                                        self.search_mods(false);
                                    }
                                }
                            }
                        });
                    });

                // Smooth tab slide transition offset
                let (slide_offset, fade_veil) = if !self.reduce_motion {
                    if let Some(started) = self.tab_anim_start {
                        let elapsed = started.elapsed().as_secs_f32();
                        let dur = 0.20;
                        if elapsed < dur {
                            ctx.request_repaint();
                            let p = (elapsed / dur).clamp(0.0, 1.0);
                            let ease = 1.0 - (1.0 - p).powi(3);
                            ((1.0 - ease) * 14.0 * self.tab_slide_dir, 1.0 - ease)
                        } else {
                            self.tab_anim_start = None;
                            (0.0, 0.0)
                        }
                    } else {
                        (0.0, 0.0)
                    }
                } else {
                    self.tab_anim_start = None;
                    (0.0, 0.0)
                };

                // Content card: outer margin 0 16, inner padding 20 32, radius 24
                let content_outer_h = (ui.available_height() - 52.0).max(160.0);
                let surface_fill = Color32::from_rgba_unmultiplied(
                    theme.surface.r(),
                    theme.surface.g(),
                    theme.surface.b(),
                    236,
                );
                let card_resp = egui::Frame::none()
                    .fill(surface_fill)
                    .rounding(Rounding::same(24.0))
                    .outer_margin(egui::Margin::symmetric(16.0, 0.0))
                    .inner_margin(egui::Margin {
                        left: 32.0 + slide_offset,
                        right: 32.0 - slide_offset,
                        top: 20.0,
                        bottom: 20.0,
                    })
                    .show(ui, |ui| {
                        let inner_h = (content_outer_h - 40.0).max(120.0);
                        ui.set_min_height(inner_h);
                        ui.set_max_height(inner_h);
                        match self.tab {
                            Tab::Install => self.render_install_tab(ui, &theme),
                            Tab::Mods => self.render_mods_tab(ui, &theme),
                            Tab::Settings => self.render_settings_tab(ui, &theme),
                        }
                    })
                    .response;
                if fade_veil > 0.01 {
                    ui.painter().rect_filled(
                        card_resp.rect,
                        Rounding::same(24.0),
                        Color32::from_rgba_unmultiplied(
                            theme.surface.r(),
                            theme.surface.g(),
                            theme.surface.b(),
                            (fade_veil * 180.0).round() as u8,
                        ),
                    );
                }

                // Status bar: padding 14 28 16 28, spacing 5
                egui::Frame::none()
                    .inner_margin(egui::Margin {
                        left: 28.0,
                        right: 28.0,
                        top: 14.0,
                        bottom: 14.0,
                    })
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 5.0;
                        let active_status = if self.tab == Tab::Mods {
                            &self.mods_status
                        } else {
                            &self.status
                        };
                        ui.horizontal(|ui| {
                            let upd_w = if self.loader_update.is_some() {
                                130.0
                            } else {
                                0.0
                            };
                            let st_w = (ui.available_width() - upd_w).max(80.0);
                            ui.allocate_ui(Vec2::new(st_w, 16.0), |ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(active_status).color(theme.muted).size(11.0),
                                    )
                                    .truncate(),
                                )
                                .on_hover_text(active_status);
                            });
                            if let Some((tag, url)) = self.loader_update.clone() {
                                let lbl = RichText::new(format!("Обновить {tag}"))
                                    .color(theme.accent)
                                    .size(11.0);
                                if ui
                                    .add(egui::Button::new(lbl).frame(false))
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .clicked()
                                {
                                    let _ = open::that(&url);
                                }
                            }
                        });
                        draw_progress_bar(
                            ui,
                            self.prep_tasks > 0,
                            self.dl_progress,
                            self.reduce_motion,
                            &theme,
                        );
                    });
            });

        // Error modal with scrollable crash log & copy button
        if let Some(err) = self.error_modal.clone() {
            let reduce = self.reduce_motion;
            egui::Window::new("Collective")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .fixed_size([360.0, 220.0])
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(155.0)
                        .show(ui, |ui| {
                            ui.label(RichText::new(&err).color(theme.text).size(12.0));
                        });
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if primary_button(ui, "ОК", true, 90.0, reduce, &theme).clicked() {
                            self.error_modal = None;
                        }
                        if tonal_button(
                            ui,
                            "Копировать",
                            true,
                            Vec2::new(108.0, 38.0),
                            reduce,
                            &theme,
                        )
                        .clicked()
                        {
                            ctx.copy_text(err.clone());
                        }
                    });
                });
        }

        // Live game.log viewer modal
        if self.show_log_modal {
            if self.log_last_refresh.elapsed() >= Duration::from_secs(1) {
                self.refresh_game_log();
            }
            ctx.request_repaint_after(Duration::from_secs(1));
            let reduce = self.reduce_motion;
            egui::Window::new("Журнал game.log")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .fixed_size([380.0, 320.0])
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(245.0)
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(&self.log_text)
                                    .color(theme.text)
                                    .size(10.5)
                                    .monospace(),
                            );
                        });
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if primary_button(ui, "Закрыть", true, 88.0, reduce, &theme).clicked()
                        {
                            self.show_log_modal = false;
                        }
                        if tonal_button(
                            ui,
                            "Копировать",
                            true,
                            Vec2::new(98.0, 38.0),
                            reduce,
                            &theme,
                        )
                        .clicked()
                        {
                            ctx.copy_text(self.log_text.clone());
                        }
                        if tonal_button(ui, "Папка", true, Vec2::new(72.0, 38.0), reduce, &theme)
                            .clicked()
                        {
                            let dir = self.mods_root_dir().join(&self.selected_mc);
                            let _ = std::fs::create_dir_all(&dir);
                            let _ = open::that(&dir);
                        }
                    });
                });
        }
    }
}

impl CollectiveApp {
    fn render_install_tab(&mut self, ui: &mut egui::Ui, theme: &ResolvedTheme) {
        ui.spacing_mut().item_spacing.y = 12.0;
        let avail_w = ui.available_width();

        ui.label(RichText::new("Сборка").color(theme.muted).size(12.0));
        let versions: Vec<&str> = TARGETS.iter().map(|t| t.mc).collect();
        md_combo(
            ui,
            "mc_version",
            &mut self.selected_mc,
            &versions,
            avail_w,
            theme,
        );

        ui.label(
            RichText::new("Папка установки")
                .color(theme.muted)
                .size(12.0),
        );
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let field_w = avail_w - 86.0;
            let mut dir_val = self.install_dir.clone();
            self.typing_text_edit(
                ui,
                TextFieldOpts {
                    id: "install_dir",
                    hint: "Путь",
                    enabled: true,
                    width: field_w,
                },
                &mut dir_val,
                theme,
            );
            self.install_dir = dir_val;

            if tonal_button(
                ui,
                "Обзор",
                true,
                Vec2::new(78.0, 38.0),
                self.reduce_motion,
                theme,
            )
            .clicked()
            {
                if let Some(folder) = rfd::FileDialog::new()
                    .set_title("Каталог установки")
                    .pick_folder()
                {
                    self.install_dir = folder.to_string_lossy().to_string();
                }
            }
        });

        let spacer = (ui.available_height() - 50.0).max(8.0);
        ui.add_space(spacer);

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let launch_w = (avail_w - 72.0).max(140.0);
            if primary_button(
                ui,
                "Установить и запустить",
                true,
                launch_w,
                self.reduce_motion,
                theme,
            )
            .clicked()
            {
                self.start_install();
            }
            if tonal_button(
                ui,
                "Лог",
                true,
                Vec2::new(64.0, 44.0),
                self.reduce_motion,
                theme,
            )
            .clicked()
            {
                self.refresh_game_log();
                self.show_log_modal = true;
            }
        });
    }

    fn render_mods_tab(&mut self, ui: &mut egui::Ui, theme: &ResolvedTheme) {
        ui.spacing_mut().item_spacing.y = 8.0;
        let avail_w = ui.available_width();

        // Sub-navigation: Каталог / Установленные + Папка
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let folder_w = 68.0_f32;
            let sub_w = ((avail_w - folder_w - 12.0) * 0.5).max(80.0);
            for (sub, label) in [
                (ModsSubTab::Catalog, "Каталог"),
                (ModsSubTab::Installed, "Установленные"),
            ] {
                let active = self.mods_subtab == sub;
                let (rect, resp) =
                    ui.allocate_exact_size(Vec2::new(sub_w, 30.0), egui::Sense::click());
                let dur = if self.reduce_motion { 0.0 } else { 0.14 };
                let hover_t = ui.ctx().animate_bool_with_time(
                    resp.id.with("sub_hover"),
                    !active && resp.hovered(),
                    dur,
                );
                let fill = if active {
                    theme.selected
                } else {
                    lerp_color(theme.raised_disabled, theme.raised, hover_t)
                };
                ui.painter().rect_filled(rect, Rounding::same(14.0), fill);
                ui.painter().text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    label,
                    FontId::proportional(12.0),
                    if active { theme.text } else { theme.muted },
                );
                if resp
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                    && self.mods_subtab != sub
                {
                    self.mods_subtab = sub;
                    if sub == ModsSubTab::Installed {
                        self.refresh_installed_mods();
                        self.mods_status =
                            format!("{}: {}", self.mod_kind.label(), self.installed_mods.len());
                    }
                }
            }

            if tonal_button(
                ui,
                "Папка",
                true,
                Vec2::new(folder_w, 30.0),
                self.reduce_motion,
                theme,
            )
            .clicked()
            {
                let target_dir = self
                    .mods_root_dir()
                    .join(&self.mod_mc)
                    .join(self.mod_kind.folder_name());
                let _ = std::fs::create_dir_all(&target_dir);
                let _ = open::that(&target_dir);
            }
        });

        let versions: Vec<&str> = TARGETS.iter().map(|t| t.mc).collect();
        let kinds = [
            ContentKind::Mod.label(),
            ContentKind::Shader.label(),
            ContentKind::ResourcePack.label(),
        ];
        let mut kind_str = self.mod_kind.label().to_string();
        let mut filter_changed = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let ver_w = (avail_w * 0.42).max(96.0);
            let kind_w = (avail_w - ver_w - 6.0).max(110.0);
            if md_combo_h(
                ui,
                "mod_mc_version",
                &mut self.mod_mc,
                &versions,
                ver_w,
                36.0,
                theme,
            ) {
                self.props.set("version", self.mod_mc.clone());
                let _ = self.save_props();
                filter_changed = true;
            }
            if md_combo_h(
                ui,
                "mod_content_kind",
                &mut kind_str,
                &kinds,
                kind_w,
                36.0,
                theme,
            ) {
                self.mod_kind = match kind_str.as_str() {
                    "Шейдеры" => ContentKind::Shader,
                    "Ресурспаки" => ContentKind::ResourcePack,
                    _ => ContentKind::Mod,
                };
                filter_changed = true;
            }
        });
        if filter_changed {
            if self.mods_subtab == ModsSubTab::Catalog {
                self.search_mods(false);
            } else {
                self.refresh_installed_mods();
                self.mods_status =
                    format!("{}: {}", self.mod_kind.label(), self.installed_mods.len());
            }
        }

        if self.mods_subtab == ModsSubTab::Installed {
            let list_h = (ui.available_height() - 48.0).max(120.0);
            let mut action_toggle: Option<InstalledMod> = None;
            let mut action_delete: Option<InstalledMod> = None;

            egui::Frame::none()
                .fill(theme.mod_list_bg)
                .rounding(Rounding::same(12.0))
                .inner_margin(egui::Margin::same(4.0))
                .show(ui, |ui| {
                    ui.set_min_height(list_h);
                    ui.set_max_height(list_h);
                    if self.installed_mods.is_empty() {
                        ui.centered_and_justified(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "В папке {} пока пусто",
                                    self.mod_kind.folder_name()
                                ))
                                .color(theme.muted)
                                .size(12.0),
                            );
                        });
                    } else {
                        let list = self.installed_mods.clone();
                        let icon_keys: Vec<String> =
                            list.iter().map(|it| self.request_local_icon(it)).collect();
                        egui::ScrollArea::vertical()
                            .max_height(list_h - 8.0)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 4.0;
                                for (item, icon_key) in list.into_iter().zip(icon_keys) {
                                    let row_w = (ui.available_width() - 12.0).max(180.0);
                                    egui::Frame::none()
                                        .fill(theme.surface)
                                        .rounding(Rounding::same(8.0))
                                        .inner_margin(egui::Margin::symmetric(8.0, 8.0))
                                        .show(ui, |ui| {
                                            ui.set_width(row_w - 16.0);
                                            ui.horizontal(|ui| {
                                                ui.spacing_mut().item_spacing.x = 10.0;
                                                let (icon_rect, _) = ui.allocate_exact_size(
                                                    Vec2::new(40.0, 40.0),
                                                    egui::Sense::hover(),
                                                );
                                                ui.painter().rect_filled(
                                                    icon_rect,
                                                    Rounding::same(10.0),
                                                    theme.mod_icon_bg,
                                                );
                                                if let Some(Some(tex)) =
                                                    self.icon_cache.get(&icon_key)
                                                {
                                                    egui::Image::new(tex)
                                                        .rounding(Rounding::same(10.0))
                                                        .paint_at(ui, icon_rect);
                                                } else {
                                                    draw_diamond_icon(
                                                        ui.painter(),
                                                        icon_rect.center(),
                                                        6.5,
                                                        theme.accent,
                                                    );
                                                }

                                                let info_w = if item.managed {
                                                    (row_w - 134.0).max(80.0)
                                                } else {
                                                    (row_w - 170.0).max(80.0)
                                                };
                                                ui.allocate_ui(Vec2::new(info_w, 0.0), |ui| {
                                                    ui.vertical(|ui| {
                                                        ui.spacing_mut().item_spacing.y = 2.0;
                                                        let name_col = if item.enabled {
                                                            theme.text
                                                        } else {
                                                            theme.muted
                                                        };
                                                        ui.add(
                                                            egui::Label::new(
                                                                RichText::new(&item.name)
                                                                    .color(name_col)
                                                                    .font(bold_font(12.5)),
                                                            )
                                                            .truncate(),
                                                        );
                                                        let sub = if item.version.is_empty() {
                                                            item.filename.clone()
                                                        } else {
                                                            format!(
                                                                "{} · {}",
                                                                item.version, item.filename
                                                            )
                                                        };
                                                        ui.add(
                                                            egui::Label::new(
                                                                RichText::new(sub)
                                                                    .color(theme.muted)
                                                                    .size(10.5),
                                                            )
                                                            .truncate(),
                                                        );
                                                    });
                                                });

                                                if item.managed {
                                                    ui.label(
                                                        RichText::new("Встроен")
                                                            .color(theme.accent)
                                                            .size(11.0),
                                                    );
                                                } else {
                                                    let toggle_lbl = if item.enabled {
                                                        "Вкл"
                                                    } else {
                                                        "Выкл"
                                                    };
                                                    if tonal_button(
                                                        ui,
                                                        toggle_lbl,
                                                        self.prep_tasks == 0,
                                                        Vec2::new(48.0, 28.0),
                                                        self.reduce_motion,
                                                        theme,
                                                    )
                                                    .clicked()
                                                    {
                                                        action_toggle = Some(item.clone());
                                                    }
                                                    if tonal_button(
                                                        ui,
                                                        "×",
                                                        self.prep_tasks == 0,
                                                        Vec2::new(28.0, 28.0),
                                                        self.reduce_motion,
                                                        theme,
                                                    )
                                                    .clicked()
                                                    {
                                                        action_delete = Some(item.clone());
                                                    }
                                                }
                                            });
                                        });
                                }
                            });
                    }
                });

            if let Some((item, delete)) = action_toggle
                .map(|item| (item, false))
                .or_else(|| action_delete.map(|item| (item, true)))
            {
                let root = self.mods_root_dir();
                let tx = self.tx.clone();
                self.prep_tasks += 1;
                self.mods_status = format!("Изменение: {}…", item.name);
                self.rt.spawn_blocking(move || {
                    // A panic must still produce an event, otherwise `prep_tasks` never returns
                    // to zero and every action button stays disabled until restart.
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        if delete {
                            modrinth::delete_installed_mod(&root, &item)
                                .map(|()| format!("Удалён: {}", item.name))
                        } else {
                            modrinth::toggle_installed_mod(&root, &item).map(|enabled| {
                                let status = if enabled {
                                    "Включён"
                                } else {
                                    "Отключён"
                                };
                                format!("{status}: {}", item.name)
                            })
                        }
                    }))
                    .unwrap_or_else(|_| Err("Внутренняя ошибка при изменении мода".to_string()));
                    tx.send(UiEvent::ModChangeDone(result));
                });
            }

            if tonal_button(
                ui,
                "Обновить список",
                true,
                Vec2::new(avail_w, 38.0),
                self.reduce_motion,
                theme,
            )
            .clicked()
            {
                self.mods_status = "Обновление списка…".to_string();
                self.refresh_installed_mods();
            }
            return;
        }

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 7.0;
            let field_w = avail_w - 79.0;
            let mut q = self.mod_query.clone();
            let resp = self.typing_text_edit(
                ui,
                TextFieldOpts {
                    id: "mod_query",
                    hint: "Поиск на Modrinth",
                    enabled: true,
                    width: field_w,
                },
                &mut q,
                theme,
            );
            self.mod_query = q;
            let enter_pressed = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if enter_pressed
                || tonal_button(
                    ui,
                    "Найти",
                    true,
                    Vec2::new(72.0, 38.0),
                    self.reduce_motion,
                    theme,
                )
                .clicked()
            {
                self.search_mods(false);
            }
        });

        let list_h = (ui.available_height() - 50.0).max(100.0);
        egui::Frame::none()
            .fill(theme.mod_list_bg)
            .rounding(Rounding::same(12.0))
            .inner_margin(egui::Margin::same(4.0))
            .show(ui, |ui| {
                ui.set_min_height(list_h);
                ui.set_max_height(list_h);
                if self.mod_results.is_empty() {
                    ui.centered_and_justified(|ui| {
                        ui.label(
                            RichText::new("Нет результатов — попробуй другой запрос")
                                .color(theme.muted)
                                .size(12.0),
                        );
                    });
                } else {
                    let entries = self.mod_results.clone();
                    for e in &entries {
                        self.request_icon(&e.icon_url);
                    }
                    egui::ScrollArea::vertical()
                        .max_height(list_h - 8.0)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            for (idx, entry) in entries.iter().enumerate() {
                                let selected = self.selected_mod_idx == Some(idx);
                                let row_w = (ui.available_width() - 12.0).max(180.0);
                                let text_w = (row_w - 16.0 - 48.0 - 11.0).max(80.0);
                                let row_resp = egui::Frame::none()
                                    .fill(if selected {
                                        theme.selected
                                    } else {
                                        Color32::TRANSPARENT
                                    })
                                    .rounding(Rounding::same(8.0))
                                    .inner_margin(egui::Margin::same(8.0))
                                    .show(ui, |ui| {
                                        ui.set_width(row_w - 16.0);
                                        ui.with_layout(Layout::left_to_right(Align::Min), |ui| {
                                            ui.spacing_mut().item_spacing.x = 11.0;
                                            let (icon_rect, _) = ui.allocate_exact_size(
                                                Vec2::new(48.0, 48.0),
                                                egui::Sense::hover(),
                                            );
                                            ui.painter().rect_filled(
                                                icon_rect,
                                                Rounding::same(10.0),
                                                theme.mod_icon_bg,
                                            );
                                            if let Some(Some(tex)) =
                                                self.icon_cache.get(&entry.icon_url)
                                            {
                                                egui::Image::new(tex)
                                                    .rounding(Rounding::same(10.0))
                                                    .paint_at(ui, icon_rect);
                                            } else {
                                                draw_diamond_icon(
                                                    ui.painter(),
                                                    icon_rect.center(),
                                                    7.5,
                                                    theme.accent,
                                                );
                                            }

                                            ui.allocate_ui_with_layout(
                                                Vec2::new(text_w, 48.0),
                                                Layout::top_down(Align::LEFT),
                                                |ui| {
                                                    ui.spacing_mut().item_spacing.y = 2.0;
                                                    ui.set_max_width(text_w);
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(&entry.title)
                                                                .color(theme.text)
                                                                .font(bold_font(13.0)),
                                                        )
                                                        .wrap(),
                                                    );
                                                    let desc =
                                                        if entry.description.trim().is_empty() {
                                                            "Описание отсутствует"
                                                        } else {
                                                            &entry.description
                                                        };
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(desc)
                                                                .color(theme.muted)
                                                                .size(11.0),
                                                        )
                                                        .wrap(),
                                                    );
                                                    ui.label(
                                                        RichText::new(format!(
                                                            "{} загрузок",
                                                            format_downloads(entry.downloads)
                                                        ))
                                                        .color(theme.muted)
                                                        .size(10.0),
                                                    );
                                                },
                                            );
                                        });
                                    })
                                    .response;
                                if row_resp.interact(egui::Sense::click()).clicked() {
                                    self.selected_mod_idx = Some(idx);
                                }
                            }
                        });
                }
            });

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let can_install = self.selected_mod_idx.is_some() && self.prep_tasks == 0;
            let install_w = avail_w - 76.0;
            if primary_button(
                ui,
                self.mod_kind.install_button(),
                can_install,
                install_w,
                self.reduce_motion,
                theme,
            )
            .clicked()
            {
                self.install_selected_mod();
            }
            if tonal_button(
                ui,
                "Ещё",
                self.mod_more_enabled,
                Vec2::new(68.0, 44.0),
                self.reduce_motion,
                theme,
            )
            .clicked()
            {
                self.search_mods(true);
            }
        });
    }

    fn render_settings_tab(&mut self, ui: &mut egui::Ui, theme: &ResolvedTheme) {
        ui.spacing_mut().item_spacing.y = 8.0;
        let avail_w = ui.available_width();

        ui.label(
            RichText::new("Параметры запуска")
                .color(theme.text)
                .font(bold_font(16.0)),
        );
        let scroll_h = (ui.available_height() - 56.0).max(120.0);
        egui::ScrollArea::vertical()
            .max_height(scroll_h)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                let label_w = 50.0_f32;
                let gap = 6.0_f32;
                let browse_w = 40.0_f32;
                let scroll_pad = 14.0_f32;
                let mid_w = (avail_w - label_w - browse_w - gap * 2.0 - scroll_pad).max(140.0);

                let fixed_label = |ui: &mut egui::Ui, text: &str, h: f32, color: Color32| {
                    let (r, _) =
                        ui.allocate_exact_size(Vec2::new(label_w, h), egui::Sense::hover());
                    ui.painter().text(
                        Pos2::new(r.left(), r.center().y),
                        egui::Align2::LEFT_CENTER,
                        text,
                        FontId::proportional(12.0),
                        color,
                    );
                };

                // Row 0: Ник
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    fixed_label(ui, "Ник", 38.0, theme.muted);
                    let mut u = self.username.clone();
                    self.typing_text_edit(
                        ui,
                        TextFieldOpts {
                            id: "username",
                            hint: "Player",
                            enabled: true,
                            width: mid_w,
                        },
                        &mut u,
                        theme,
                    );
                    self.username = u;
                });

                // Row 1: Java (java-selector: height 34)
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    fixed_label(ui, "Java", 34.0, theme.muted);
                    let mut mode_str = if self.java_mode_custom {
                        "Своя Java".to_string()
                    } else {
                        "Автопоиск".to_string()
                    };
                    if md_combo_h(
                        ui,
                        "java_mode",
                        &mut mode_str,
                        &["Автопоиск", "Своя Java"],
                        mid_w,
                        34.0,
                        theme,
                    ) {
                        self.java_mode_custom = mode_str == "Своя Java";
                    }
                });

                // Row 2: Путь
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    let col = if self.java_mode_custom {
                        theme.muted
                    } else {
                        Color32::from_rgba_unmultiplied(
                            theme.muted.r(),
                            theme.muted.g(),
                            theme.muted.b(),
                            140,
                        )
                    };
                    fixed_label(ui, "Путь", 38.0, col);
                    let mut jp = self.java_path.clone();
                    self.typing_text_edit(
                        ui,
                        TextFieldOpts {
                            id: "java_path",
                            hint: "Путь к java",
                            enabled: self.java_mode_custom,
                            width: mid_w,
                        },
                        &mut jp,
                        theme,
                    );
                    self.java_path = jp;
                    if tonal_button(
                        ui,
                        "…",
                        self.java_mode_custom,
                        Vec2::new(browse_w, 38.0),
                        self.reduce_motion,
                        theme,
                    )
                    .clicked()
                    {
                        if let Some(f) =
                            rfd::FileDialog::new().set_title("Выбрать Java").pick_file()
                        {
                            self.java_path = f.to_string_lossy().to_string();
                        }
                    }
                });

                // Row 3: Память (RAM)
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    fixed_label(ui, "Память", 34.0, theme.muted);
                    let ram_label = format!("{:.1} ГБ", self.ram_mb as f32 / 1024.0);
                    let slider_w = (mid_w - 56.0).max(90.0);
                    ui.allocate_ui(Vec2::new(slider_w, 34.0), |ui| {
                        ui.style_mut().visuals.widgets.inactive.bg_fill = theme.raised;
                        ui.style_mut().visuals.widgets.hovered.bg_fill = theme.selected;
                        ui.style_mut().visuals.widgets.active.bg_fill = theme.accent;
                        let slider = egui::Slider::new(&mut self.ram_mb, 1024..=self.max_ram_mb)
                            .step_by(512.0)
                            .show_value(false);
                        ui.add_sized([slider_w, 24.0], slider);
                    });
                    ui.label(RichText::new(ram_label).color(theme.text).size(12.0));
                });

                // Row 4: Тема
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    fixed_label(ui, "Тема", 38.0, theme.muted);
                    let names = theme_names();
                    let prev_theme = self.theme_name.clone();
                    if md_combo_h(
                        ui,
                        "theme_select",
                        &mut self.theme_name,
                        &names,
                        mid_w,
                        38.0,
                        theme,
                    ) {
                        if self.theme_name == CUSTOM
                            && prev_theme != CUSTOM
                            && self.props.get_opt("theme.background").is_none()
                        {
                            self.props
                                .set("theme.background", to_hex(self.palette.background));
                            self.props
                                .set("theme.surface", to_hex(self.palette.surface));
                            self.props.set("theme.accent", to_hex(self.palette.accent));
                            self.props.set("theme.text", to_hex(self.palette.text));
                        }
                        self.props.set("theme", self.theme_name.clone());
                        let _ = self.save_props();
                        self.palette = palette_from_props(&self.props);
                    }
                });

                // Rows 5..8: Фон, Панель, Акцент, Текст — только для кастомной темы
                if self.theme_name == CUSTOM {
                    let mut changed_color = false;
                    for (cid, label, key, rgb) in [
                        (
                            "cp_bg",
                            "Фон",
                            "theme.background",
                            &mut self.palette.background,
                        ),
                        (
                            "cp_sf",
                            "Панель",
                            "theme.surface",
                            &mut self.palette.surface,
                        ),
                        ("cp_ac", "Акцент", "theme.accent", &mut self.palette.accent),
                        ("cp_tx", "Текст", "theme.text", &mut self.palette.text),
                    ] {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = gap;
                            fixed_label(ui, label, 34.0, theme.muted);
                            if md_color_picker(ui, cid, rgb, mid_w, theme) {
                                self.props.set(key, to_hex(*rgb));
                                changed_color = true;
                            }
                        });
                    }
                    if changed_color {
                        let _ = self.save_props();
                    }
                }

                // JVM GC preset
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    fixed_label(ui, "Сборщик", 34.0, theme.muted);
                    md_combo_h(
                        ui,
                        "jvm_gc",
                        &mut self.gc_preset,
                        &["Авто", "G1GC", "ZGC"],
                        mid_w,
                        34.0,
                        theme,
                    );
                });

                // Extra JVM flags
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    fixed_label(ui, "JVM флаги", 38.0, theme.muted);
                    let mut flags = self.extra_jvm_args.clone();
                    self.typing_text_edit(
                        ui,
                        TextFieldOpts {
                            id: "jvm_args",
                            hint: "-XX:+UseStringDeduplication",
                            enabled: true,
                            width: mid_w,
                        },
                        &mut flags,
                        theme,
                    );
                    self.extra_jvm_args = flags;
                });

                // Minecraft window dimensions
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    fixed_label(ui, "Окно игры", 38.0, theme.muted);
                    let dim_w = ((mid_w - 18.0) * 0.5).max(58.0);
                    let mut gw = self.game_width.clone();
                    self.typing_text_edit(
                        ui,
                        TextFieldOpts {
                            id: "game_width",
                            hint: "Ширина",
                            enabled: true,
                            width: dim_w,
                        },
                        &mut gw,
                        theme,
                    );
                    self.game_width = gw;
                    ui.label(RichText::new("×").color(theme.muted).size(12.0));
                    let mut gh = self.game_height.clone();
                    self.typing_text_edit(
                        ui,
                        TextFieldOpts {
                            id: "game_height",
                            hint: "Высота",
                            enabled: true,
                            width: dim_w,
                        },
                        &mut gh,
                        theme,
                    );
                    self.game_height = gh;
                });

                ui.add_space(4.0);
                if ui
                    .checkbox(
                        &mut self.sync_shared,
                        RichText::new("Общие настройки и паки (1.21.4 / 1.21.11 / 26.2)")
                            .color(theme.muted)
                            .size(12.0),
                    )
                    .changed()
                {
                    self.props
                        .set("syncSharedConfig", self.sync_shared.to_string());
                    let _ = self.save_props();
                }

                if ui
                    .checkbox(
                        &mut self.reduce_motion,
                        RichText::new("Уменьшить движение")
                            .color(theme.muted)
                            .size(12.0),
                    )
                    .changed()
                {
                    self.props
                        .set("reduceMotion", self.reduce_motion.to_string());
                    let _ = self.save_props();
                }
            });

        ui.add_space(6.0);
        if primary_button(ui, "Сохранить", true, avail_w, self.reduce_motion, theme).clicked()
        {
            self.save_settings();
        }
    }
}

fn format_downloads(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(' ');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

fn request_hyprland_floating(height: u32) {
    if !cfg!(target_os = "linux") {
        return;
    }
    if std::env::var("HYPRLAND_INSTANCE_SIGNATURE")
        .map(|s| s.is_empty())
        .unwrap_or(true)
    {
        return;
    }
    let pid = std::process::id();
    std::thread::spawn(move || {
        for _ in 0..30 {
            let Ok(output) = std::process::Command::new("hyprctl")
                .args(["-j", "clients"])
                .output()
            else {
                return;
            };
            if !output.status.success() {
                return;
            }
            if let Ok(clients) = serde_json::from_slice::<serde_json::Value>(&output.stdout) {
                if let Some(arr) = clients.as_array() {
                    if let Some(found) = arr.iter().find(|c| {
                        c["pid"].as_u64() == Some(pid as u64)
                            && c["title"].as_str() == Some("Collective")
                    }) {
                        if let Some(addr) = found["address"].as_str() {
                            if addr.starts_with("0x") {
                                let sel = format!("address:{addr}");
                                let dispatch = |args: &[&str]| -> bool {
                                    let Ok(out) = std::process::Command::new("hyprctl")
                                        .arg("dispatch")
                                        .args(args)
                                        .output()
                                    else {
                                        return false;
                                    };
                                    out.status.success()
                                        && String::from_utf8_lossy(&out.stdout).trim() == "ok"
                                };
                                let lua_float =
                                    format!("hl.dsp.window.float({{window='{sel}',action='set'}})");
                                if dispatch(&[&lua_float]) {
                                    let lua_resize = format!(
                                        "hl.dsp.window.resize({{window='{sel}',x=420,y={height}}})"
                                    );
                                    let lua_center =
                                        format!("hl.dsp.window.center({{window='{sel}'}})");
                                    let _ = dispatch(&[&lua_resize]);
                                    let _ = dispatch(&[&lua_center]);
                                } else {
                                    let _ = dispatch(&["setfloating", &sel]);
                                    let _ = dispatch(&[
                                        "resizewindowpixel",
                                        &format!("exact 420 {height},{sel}"),
                                    ]);
                                    let _ = dispatch(&["setprop", &sel, "rounding", "24"]);
                                }
                                return;
                            }
                        }
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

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
