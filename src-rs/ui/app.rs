//! Application state transitions: background tasks, events, settings and profiles.

use super::*;

impl CollectiveApp {
    pub(super) fn new(cc: &eframe::CreationContext<'_>, custom_chrome: bool, smoke: bool) -> Self {
        install_ui_fonts(&cc.egui_ctx);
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
        let (props, init_error, init_status) = match if smoke {
            Ok(Properties::default())
        } else {
            Properties::load_from(&settings_file_path())
        } {
            Ok(p) => (p, None, String::new()),
            Err(e) => {
                // Move the unreadable file aside so later autosaves don't silently
                // overwrite the user's settings with defaults.
                let path = settings_file_path();
                let stamp = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let backup = path.with_extension(format!("properties.corrupt-{stamp}"));
                let mut defaults = Properties::default();
                let note = match std::fs::rename(&path, &backup) {
                    Ok(()) => format!(
                        "{e}\n\nПовреждённый файл сохранён как {}. Настройки сброшены.",
                        backup.display()
                    ),
                    Err(reason) => {
                        defaults.write_blocked = true;
                        format!("{e}\nНе удалось сохранить резервную копию: {reason}. Запись настроек заблокирована до перезапуска.")
                    }
                };
                (defaults, Some(note), "Ошибка загрузки настроек".to_string())
            }
        };
        let appearance = manager::appearance(&props, None);
        let palette = palette_from_props(&appearance);
        let theme_name = selected_theme(&appearance);

        let default_mc = {
            let v = props.get("version", "1.21.11");
            if find_target(&v).is_some() {
                v
            } else {
                "1.21.11".to_string()
            }
        };
        let install_dir = props.get("directory", &default_root_dir().to_string_lossy());
        let accounts = accounts_ui::AccountUi::new(&props);
        let username = accounts.list.current().name.clone();
        let system_ram_mb = java::system_ram_mb();
        // Leave ~2 GB for the OS and the launcher itself.
        let max_ram_mb = system_ram_mb.saturating_sub(2048).clamp(1024, 65536);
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

        let shader_opt = cc.gl.as_ref().filter(|_| custom_chrome).and_then(|gl| {
            BackdropShader::new(gl)
                .inspect_err(|e| eprintln!("{e}"))
                .ok()
        });
        let shader = Arc::new(Mutex::new(shader_opt));

        let initial_tab = match std::env::var("COLLECTIVE_TEST_TAB").ok().as_deref() {
            Some("diagnostics") => Tab::Diagnostics,
            Some("mods") => Tab::Mods,
            Some("settings") => Tab::Settings,
            _ => Tab::Install,
        };

        let mut app = Self {
            rt,
            tx,
            rx,
            offline_launch: props.get("offlineLaunch", "false") == "true",
            props,
            appearance,
            manager: Default::default(),
            wallpaper: Default::default(),
            scene_state: Default::default(),
            startup: Default::default(),
            glass: glass::Glass::new(cc.gl.as_deref().filter(|_| custom_chrome)),
            health: health::Health::new(cc),
            review: None,
            palette,
            theme_name,
            tab: initial_tab,
            sheet: None,
            prep_tasks: 0,
            launch_stage: None,
            preparation: None,
            running_games: 0,
            close_prompt: false,
            dl_progress: None,
            loader_update: None,
            client_update: None,
            client_check_generation: 0,
            client_check_pending: false,
            client_can_rollback: false,
            profile_installed: false,
            log_path: None,
            reports: HashMap::new(),
            diagnostic_preview: None,
            repair_result: None,
            java_setup_error: None,
            log_text: String::new(),
            log_last_refresh: Instant::now(),
            status: init_status,
            mods_status: "Готово".to_string(),
            error_queue: init_error.into_iter().collect(),
            selected_mc: default_mc.clone(),
            install_dir,
            profiles: Vec::new(),
            selected_profile: String::new(),
            new_profile: None,
            profile_transfer: None,
            install_dir_dirty: false,
            loaded_profile_dir: None,
            catalog: Default::default(),
            probe: None,
            probe_log: None,
            mods_subtab: if std::env::var("COLLECTIVE_TEST_SUBTAB").as_deref() == Ok("installed") {
                ModsSubTab::Installed
            } else {
                ModsSubTab::Catalog
            },
            mod_update: None,
            rollback_available: false,
            confirm_mod_rollback: None,
            available_updates: HashMap::new(),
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
            accounts,
            username,
            java_mode_custom: false,
            java_path: String::new(),
            ram_mb: 3072,
            max_ram_mb,
            system_ram_mb,
            gc_preset: String::new(),
            extra_jvm_args: String::new(),
            game_width,
            game_height,
            sync_shared,
            reduce_motion,
            custom_chrome,
            smoke_frames: smoke.then_some(3),
            logo_tex,
            typing_feedback: HashMap::new(),
            hyprland_requested: false,
            last_window_height: 692.0,
            shader,
            shader_time: 0.0,
            last_frame_at: Instant::now(),
            shader_mouse: [0.5, 0.25],
            shader_pulse: 0.0,
            last_activity_at: Instant::now(),
            applied_palette: None,
            palette_fade: None,
            tab_anim_start: None,
            tab_slide_dir: 0.0,
        };
        if smoke {
            return app;
        }
        app.refresh_profiles();
        if initial_tab == Tab::Diagnostics {
            app.refresh_installed_mods();
        } else if initial_tab == Tab::Mods {
            if app.mods_subtab == ModsSubTab::Installed {
                app.refresh_installed_mods();
            } else {
                app.refresh_catalog();
            }
        }
        let tx_upd = app.tx.clone();
        app.rt.spawn(async move {
            if let Some((tag, url)) = launcher::check_loader_update().await {
                tx_upd.send(UiEvent::LoaderUpdate(tag, url));
            }
        });
        // Leftovers of an interrupted Modrinth install/update (older than 1 h).
        let cleanup_root = app.install_root();
        app.rt
            .spawn_blocking(move || modrinth::cleanup_stale_staging(&cleanup_root));
        app.check_client_update(false);
        app
    }

    /// Queues an error for the modal; repeated identical errors are not stacked.
    pub(super) fn show_error(&mut self, err: impl Into<String>) {
        let err = err.into();
        if self.error_queue.iter().any(|queued| queued == &err) {
            return;
        }
        if self.error_queue.len() >= 8 {
            if let Some(old) = self.error_queue.pop_front() {
                self.reports.remove(&old);
            }
        }
        self.error_queue.push_back(err);
    }

    pub(super) fn dismiss_error(&mut self) {
        if let Some(err) = self.error_queue.pop_front() {
            self.reports.remove(&err);
            if self.java_setup_error.as_deref() == Some(err.as_str()) {
                self.java_setup_error = None;
            }
        }
    }

    pub(super) fn save_props(&mut self) -> Result<(), String> {
        self.props.save_to(&settings_file_path())
    }

    pub(super) fn offline_checkbox(&mut self, ui: &mut egui::Ui) {
        if ui
            .checkbox(&mut self.offline_launch, "Офлайн-запуск")
            .changed()
        {
            self.props
                .set("offlineLaunch", self.offline_launch.to_string());
            self.autosave();
        }
    }

    pub(super) fn autosave(&mut self) {
        if let Err(e) = self.save_props() {
            self.show_error(e);
        }
    }

    pub(super) fn commit_directory(&mut self) {
        if !self.install_dir_dirty {
            return;
        }
        self.install_dir_dirty = false;
        self.install_dir = self.install_dir.trim().to_owned();
        if self.install_dir.is_empty() {
            self.install_dir = self
                .props
                .get("directory", &default_root_dir().to_string_lossy());
        }
        self.props.set("directory", self.install_dir.clone());
        self.autosave();
        self.refresh_profiles();
    }

    pub(super) fn catalog_matches_filters(&self) -> bool {
        !self.catalog.loading
            && self.last_mod_kind == self.mod_kind
            && self.last_mod_mc == self.mod_mc
            && self.last_mod_query == self.mod_query.trim()
    }

    pub(super) fn refresh_catalog(&mut self) {
        self.refresh_installed_mods();
        if self.mod_results.is_empty() || !self.catalog_matches_filters() {
            self.search_mods(false);
        } else {
            self.mods_status = format!("Показано: {}", self.mod_results.len());
        }
    }

    pub(super) fn poll_events(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                UiEvent::Review(dialog) => self.review = Some(dialog),
                UiEvent::OpenFailed(err) => self.show_error(err),
                UiEvent::Status(s) => {
                    self.status = s.clone();
                    if self.tab == Tab::Mods {
                        self.mods_status = s;
                    }
                }
                UiEvent::Progress(p) => self.dl_progress = p,
                UiEvent::LoaderUpdate(tag, url) => self.loader_update = Some((tag, url)),
                UiEvent::LaunchStage(stage) => {
                    self.launch_stage = Some(stage);
                    self.dl_progress = None;
                }
                UiEvent::GameSpawned => {
                    self.launch_stage = None;
                    self.preparation = None;
                    self.prep_tasks = self.prep_tasks.saturating_sub(1);
                    if self.prep_tasks == 0 {
                        self.dl_progress = None;
                    }
                    self.running_games += 1;
                    if self.props.get("minimizeOnLaunch", "true") == "true"
                        && self.probe_log.is_none()
                    {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                    }
                    self.refresh_launch_state();
                    if self.prep_tasks == 0 {
                        self.status = if self.running_games > 1 {
                            format!("Запущено окон Minecraft: {}", self.running_games)
                        } else {
                            "Minecraft запущен".to_string()
                        };
                    }
                }
                UiEvent::GameSetupFailed(e, source) => {
                    if self.probe_log.as_ref() == Some(&source.log) {
                        self.probe_log = None;
                        self.probe = None;
                    }
                    self.preparation = None;
                    self.java_setup_error =
                        matches!(self.launch_stage.take(), Some(LaunchStage::Java))
                            .then(|| e.clone());
                    self.prep_tasks = self.prep_tasks.saturating_sub(1);
                    if self.prep_tasks == 0 {
                        self.dl_progress = None;
                    }
                    if self.prep_tasks == 0 && self.running_games == 0 {
                        self.status = "Ошибка запуска".to_string();
                    }
                    self.refresh_launch_state();
                    if e == CANCELLED {
                        self.status = CANCELLED.into();
                        self.java_setup_error = None;
                        continue;
                    }
                    self.reports.insert(e.clone(), source);
                    self.show_error(e);
                }
                UiEvent::RepairFinished(summary) => {
                    self.preparation = None;
                    self.launch_stage = None;
                    self.prep_tasks = self.prep_tasks.saturating_sub(1);
                    self.dl_progress = None;
                    self.refresh_launch_state();
                    self.status = "Профиль проверен".into();
                    self.repair_result = Some(summary);
                }
                UiEvent::ProfileEdited(result) => {
                    self.prep_tasks = self.prep_tasks.saturating_sub(1);
                    match result {
                        Ok(name) => {
                            self.select_profile(name);
                            self.status = "Профили обновлены".into();
                        }
                        Err(err) => {
                            self.status = "Профиль не изменён".into();
                            self.show_error(err)
                        }
                    }
                    self.invalidate_manager();
                }
                UiEvent::ProfileArchiveSelected(result) => {
                    self.prep_tasks = self.prep_tasks.saturating_sub(1);
                    match result {
                        Ok((path, name, mc)) => {
                            self.profile_transfer = Some(ProfileTransferDialog {
                                action: ProfileTransfer::Import { path, mc },
                                name,
                                include_worlds: false,
                            });
                        }
                        Err(error) => self.show_error(error),
                    }
                }
                UiEvent::ProfileTransferFinished(result) => {
                    self.prep_tasks = self.prep_tasks.saturating_sub(1);
                    match result {
                        Ok(Some((mc, name))) => {
                            self.change_minecraft_version(mc);
                            self.select_profile(name);
                            self.status = "Профиль готов".into();
                        }
                        Ok(None) => self.status = "Готово".into(),
                        Err(err) => self.show_error(err),
                    }
                }
                UiEvent::GameExited(res, source) => {
                    self.invalidate_manager();
                    if self.probe_log.as_ref() == Some(&source.log) {
                        self.probe_log = None;
                        if let Some(probe) = self.probe.as_mut() {
                            probe.result = Some(res.is_err());
                        }
                    } else if source.isolated && res.is_ok() {
                        self.repair_result=Some(format!("Пробный запуск завершён без ошибки. Проверь пользовательские моды, паки и настройки исходного профиля.\n\nПапка теста сохранена отдельно\n{}",source.profile_root.display()));
                    }
                    self.running_games = self.running_games.saturating_sub(1);
                    if self.running_games == 0
                        && self.props.get("minimizeOnLaunch", "true") == "true"
                    {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    }
                    if let Err(e) = res {
                        if self.prep_tasks == 0 && self.running_games == 0 {
                            self.status = "Minecraft завершился с ошибкой".to_string();
                        }
                        self.reports.insert(e.clone(), source);
                        self.show_error(e);
                    } else if self.prep_tasks == 0 {
                        self.status = match self.running_games {
                            0 => "Minecraft завершён".to_string(),
                            1 => "Minecraft запущен".to_string(),
                            count => format!("Запущено окон Minecraft: {count}"),
                        };
                    }
                }
                UiEvent::DiagnosticReady(report) => self.diagnostic_preview = Some(report),
                UiEvent::ClientUpdateChecked {
                    mc,
                    generation,
                    manual,
                    result,
                } => {
                    if mc == self.selected_mc && generation == self.client_check_generation {
                        self.client_check_pending = false;
                        match result {
                            Ok(update) => {
                                self.client_update = update;
                                if manual && self.launch_stage.is_none() {
                                    self.status = if self.client_update.is_some() {
                                        "Доступно обновление Collective".into()
                                    } else {
                                        "Установлена актуальная версия Collective".into()
                                    };
                                }
                            }
                            Err(err) if manual => self.show_error(err),
                            Err(_) => {}
                        }
                    }
                }
                UiEvent::ClientChanged(mc, result) => {
                    self.prep_tasks = self.prep_tasks.saturating_sub(1);
                    self.dl_progress = None;
                    match result {
                        Ok(message) => {
                            self.status = message;
                            if self.selected_mc == mc {
                                self.refresh_launch_state();
                                self.client_update = None;
                                self.check_client_update(false);
                            }
                        }
                        Err(err) => {
                            self.status = "Ошибка обновления Collective".into();
                            self.show_error(err);
                        }
                    }
                }
                UiEvent::Versions(id, list) => {
                    if let Some(detail) = self.catalog.detail.as_mut().filter(|d| d.id == id) {
                        detail.versions = Some(list);
                    }
                }
                UiEvent::ModsSearchOk {
                    generation,
                    append,
                    kind,
                    query,
                    version,
                    results,
                    total_hits,
                    next_offset,
                    has_more,
                } => {
                    if generation == self.search_generation {
                        self.catalog.loading = false;
                        if append {
                            self.mod_results.extend(results);
                        } else {
                            self.mod_results = results;
                            self.selected_mod_idx = None;
                        }
                        self.last_mod_kind = kind;
                        self.last_mod_query = query;
                        self.last_mod_mc = version;
                        // Page by Modrinth's own offsets: client-side filtering can shrink
                        // a page (even to zero) while more results still exist.
                        self.mod_offset = next_offset;
                        self.mod_more_enabled = has_more;
                        self.mods_status = if self.mod_results.is_empty() && !has_more {
                            "Ничего не найдено".to_string()
                        } else if self.mod_results.is_empty() {
                            "На этой странице нет клиентских модов — нажми «Ещё»".to_string()
                        } else {
                            format!("Показано: {} из {}", self.mod_results.len(), total_hits)
                        };
                    }
                }
                UiEvent::ModsSearchErr { generation, err } => {
                    if generation == self.search_generation {
                        self.catalog.loading = false;
                        if !self.catalog_matches_filters() {
                            self.mod_results.clear();
                            self.selected_mod_idx = None;
                        }
                        self.mods_status = format!("Ошибка поиска: {err}");
                        self.mod_more_enabled = false;
                    }
                }
                UiEvent::RestorePlan(result) => {
                    self.prep_tasks = self.prep_tasks.saturating_sub(1);
                    self.confirm_restore(result);
                }
                UiEvent::JarsSelected(paths) => {
                    self.prep_tasks = self.prep_tasks.saturating_sub(1);
                    self.ask_import(paths);
                }
                UiEvent::LibraryReport(res) => {
                    self.prep_tasks = self.prep_tasks.saturating_sub(1);
                    match res {
                        Ok(msg) => {
                            self.mods_status = "Проверка завершена".into();
                            self.repair_result = Some(msg);
                        }
                        Err(e) => self.show_error(e),
                    }
                }
                UiEvent::ModUpdateChecked { root, mc, result } => {
                    self.prep_tasks = self.prep_tasks.saturating_sub(1);
                    if self.mod_mc != mc
                        || self.mods_root_dir() != root
                        || self.mod_kind != ContentKind::Mod
                    {
                        continue;
                    }
                    match result {
                        Ok(Some(update)) => {
                            self.mods_status = "Доступно обновление".into();
                            self.mod_update = Some(update);
                        }
                        Ok(None) => self.mods_status = "Нет более новой совместимой версии".into(),
                        Err(err) => {
                            self.mods_status = "Ошибка проверки обновления".into();
                            self.show_error(err);
                        }
                    }
                }
                UiEvent::ModChangeDone(res) => {
                    if self.tab != Tab::Mods {
                        self.status = match &res {
                            Ok(msg) => msg.lines().next().unwrap_or_default().into(),
                            Err(_) => "Не удалось изменить набор модов".into(),
                        };
                    }
                    self.prep_tasks = self.prep_tasks.saturating_sub(1);
                    self.refresh_installed_mods();
                    match res {
                        Ok(message) => {
                            if !message.contains("отменено") {
                                self.remember_change(&message);
                            }
                            self.mods_status = message.lines().next().unwrap_or_default().into();
                            if message.contains('\n') {
                                self.repair_result = Some(message);
                            }
                        }
                        Err(err) => self.show_error(err),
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
                                self.check_all_mod_updates(generation);
                            }
                            Err(e) => self.mods_status = e,
                        }
                    }
                }
                UiEvent::ModUpdatesFound {
                    generation,
                    updates,
                } => {
                    if generation == self.installed_mods_generation {
                        self.available_updates = updates
                            .into_iter()
                            .map(|update| (update.item.path.clone(), update))
                            .collect();
                        if !self.available_updates.is_empty()
                            && self.mods_status.starts_with("Установлено:")
                        {
                            self.mods_status = format!(
                                "Установлено: {} · обновлений: {}",
                                self.installed_mods.len(),
                                self.available_updates.len()
                            );
                        }
                    }
                }
                UiEvent::PickedInstallDir(folder) => {
                    if self.prep_tasks == 0 {
                        self.install_dir = folder.to_string_lossy().to_string();
                        self.install_dir_dirty = true;
                        self.commit_directory();
                    }
                }
                UiEvent::PickedJava(path) => {
                    self.java_path = path.to_string_lossy().to_string();
                }
                UiEvent::IconLoaded { url, image } => {
                    self.icon_inflight.remove(&url);
                    if self.icon_cache.len() >= ICON_CACHE_SOFT_LIMIT {
                        self.evict_unused_icons();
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

    pub(super) fn check_client_update(&mut self, manual: bool) {
        self.client_check_generation = self.client_check_generation.wrapping_add(1);
        self.client_check_pending = !launcher::client_override_enabled();
        if !self.client_check_pending {
            return;
        }
        let generation = self.client_check_generation;
        let mc = self.selected_mc.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let result = launcher::check_client_update(&mc).await;
            tx.send(UiEvent::ClientUpdateChecked {
                mc,
                generation,
                manual,
                result,
            });
        });
    }

    pub(super) fn change_client(&mut self, rollback: bool) {
        let mc = self.selected_mc.clone();
        let installed = self.installed_client_path();
        let tx = self.tx.clone();
        self.prep_tasks += 1;
        self.dl_progress = None;
        self.status = if rollback {
            "Переключаю версию Collective…"
        } else {
            "Обновление Collective…"
        }
        .into();
        self.rt.spawn(async move {
            let result = if rollback {
                launcher::rollback_client(&mc)
                    .await
                    .map(|()| "Выбрана предыдущая версия Collective".into())
            } else {
                let status = tx.clone();
                let progress = tx.clone();
                launcher::update_client(
                    &mc,
                    &installed,
                    move |msg| status.send(UiEvent::Status(msg.into())),
                    move |value| progress.send(UiEvent::Progress(value)),
                )
                .await
                .map(|_| "Collective обновлён".into())
            };
            tx.send(UiEvent::ClientChanged(mc, result));
        });
    }

    pub(super) fn start_install(&mut self, repair: bool) {
        self.start_game(repair, false)
    }

    pub(super) fn start_game(&mut self, repair: bool, isolated: bool) {
        self.launch(repair, isolated, None);
    }
    pub(super) fn launch(
        &mut self,
        repair: bool,
        isolated: bool,
        probe: Option<crate::recovery::Probe>,
    ) {
        if self.prep_tasks != 0 {
            return;
        }
        let Some(target) = find_target(&self.selected_mc) else {
            return;
        };
        self.commit_directory();
        let ely = if repair {
            None
        } else {
            match self.accounts.list.current().launch() {
                Ok(session) => session,
                Err(message) => {
                    self.accounts.require_login(message);
                    return;
                }
            }
        };
        let settings = if repair {
            Ok((None, None))
        } else {
            self.validate_settings()
        };
        let (win_width, win_height) = match settings {
            Ok(dims) => dims,
            Err(e) => {
                self.show_error(e);
                return;
            }
        };
        let dir = expand_tilde(self.install_dir.trim());
        let dir = dir.as_str();
        if dir.is_empty() {
            self.show_error("Укажи каталог установки.".to_string());
            return;
        }

        let root = dunce::canonicalize(dir).unwrap_or_else(|_| PathBuf::from(dir));
        let root_abs = if root.is_absolute() {
            root
        } else {
            std::env::current_dir().unwrap_or_default().join(root)
        };

        self.props.set("version", self.selected_mc.clone());
        self.props
            .set("directory", root_abs.to_string_lossy().to_string());
        if self.selected_profile.is_empty() {
            self.props.set("ramMb", self.ram_mb.to_string());
        }
        if let Err(e) = self.save_props() {
            self.show_error(e);
            return;
        }

        let profile_dir = profile_root(&root_abs, target.mc, &self.selected_profile);
        let game_dir = profile_dir.join(target.mc);
        let run_root = if isolated {
            profile_dir
                .join(".diagnostic")
                .join(launcher::unique_stamp())
        } else {
            profile_dir.clone()
        };
        let log_path = launcher::new_game_log(&game_dir);
        if let Some(session) = &probe {
            if session.root != self.mods_root_dir() || session.mc != self.selected_mc {
                self.show_error("Профиль изменился. Начни проверку заново.");
                return;
            }
            self.probe = probe.clone();
            self.probe_log = Some(log_path.clone());
        }
        let user = self.username.trim().to_string();
        let custom_mode = self.java_mode_custom;
        let preferred_java = self.java_path.trim().to_string();
        let ram_mb = self.ram_mb;
        let gc_preset = self.gc_preset.clone();
        let extra_jvm_args = self.extra_jvm_args.trim().to_string();
        let sync_shared = self.sync_shared && !isolated;
        let tx = self.tx.clone();
        let offline = self.offline_launch && !repair;
        let preparation = Preparation::new();
        self.preparation = Some(preparation.clone());

        self.prep_tasks += 1;
        self.dl_progress = None;
        self.launch_stage = Some(if isolated || repair {
            LaunchStage::Client
        } else {
            LaunchStage::Mods
        });
        self.status = format!("Подготовка Minecraft {}…", target.mc);

        self.rt.spawn(async move {
            let mut source = ReportSource {
                minecraft: target.mc.into(),
                profile_root: run_root.clone(),
                isolated,
                finding: None,
                log: log_path.clone(),
                java_major: None,
                username: user.clone(),
            };
            if let Some(session) = probe {
                let dest = run_root.clone();
                if let Err(e) = tokio::task::spawn_blocking(move || session.stage(&dest))
                    .await
                    .unwrap_or_else(|e| Err(e.to_string()))
                {
                    tx.send(UiEvent::GameSetupFailed(e.clone(), source.diagnose(&e)));
                    return;
                }
            }
            if !isolated && !repair {
                if let Err(e) = preparation
                    .wait(review::preflight(run_root.clone(), target.mc, &tx))
                    .await
                {
                    tx.send(UiEvent::GameSetupFailed(e, source));
                    return;
                }
                tx.send(UiEvent::LaunchStage(LaunchStage::Client));
            }
            let tx_client = tx.clone();
            let tx_client_prog = tx.clone();
            let client_jar = match preparation
                .wait(launcher::ensure_client_jar_with_progress(
                    target.mc,
                    &game_dir.join("mods").join("collective.jar"),
                    offline,
                    repair,
                    move |msg| {
                        tx_client.send(UiEvent::Status(msg.to_string()));
                    },
                    move |prog| {
                        tx_client_prog.send(UiEvent::Progress(prog));
                    },
                ))
                .await
            {
                Ok(p) => p,
                Err(e) => {
                    tx.send(UiEvent::GameSetupFailed(e.clone(), source.diagnose(&e)));
                    return;
                }
            };

            tx.send(UiEvent::LaunchStage(LaunchStage::Java));
            tx.send(UiEvent::Status(format!("Поиск Java {}…", target.java)));
            let java_res = if custom_mode {
                preparation
                    .wait(java::custom_async(target.java, &preferred_java))
                    .await
            } else {
                let tx_java = tx.clone();
                let tx_java_prog = tx.clone();
                preparation
                    .wait(java::find_or_download_with_progress(
                        target.java,
                        &preferred_java,
                        offline,
                        move |msg| {
                            tx_java.send(UiEvent::Status(msg.to_string()));
                        },
                        move |prog| {
                            tx_java_prog.send(UiEvent::Progress(prog));
                        },
                    ))
                    .await
            };
            let java_bin = match java_res {
                Ok(p) => p,
                Err(e) => {
                    tx.send(UiEvent::GameSetupFailed(e.clone(), source.diagnose(&e)));
                    return;
                }
            };
            tx.send(UiEvent::LaunchStage(LaunchStage::Files));
            tx.send(UiEvent::Status("Подготовка файлов Minecraft…".into()));

            let tx_log = tx.clone();
            let tx_started = tx.clone();
            let tx_prog = tx.clone();
            let tx_transfer = tx.clone();
            let report_transfer = move |msg: &str| tx_transfer.send(UiEvent::Status(msg.into()));
            let java_major = std::sync::atomic::AtomicU32::new(0);
            let set_major = |major| java_major.store(major, Ordering::Relaxed);
            let options = launcher::LaunchOptions {
                offline,
                repair,
                preparation: &preparation,
                transfer: &report_transfer,
                java_detected: &set_major,
            };
            let spawned = Arc::new(AtomicBool::new(false));
            let spawned_cb = spawned.clone();
            let cfg = launcher::LaunchConfig {
                target,
                root: &run_root,
                resources_root: &root_abs,
                user: &user,
                ely: ely.as_deref(),
                java_path: &java_bin,
                client_jar: &client_jar,
                ram_mb,
                gc_preset: &gc_preset,
                extra_jvm_args: &extra_jvm_args,
                win_width,
                win_height,
                sync_shared,
                log_path: &log_path,
            };
            let res = launcher::run_game_with_progress(
                cfg,
                &options,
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

            if let Err(err) = &res {
                source = source.diagnose(err);
            }
            let major = java_major.load(Ordering::Relaxed);
            source.java_major = (major > 0).then_some(major);
            match res {
                Ok(launcher::LaunchOutcome::Repaired(summary)) => {
                    tx.send(UiEvent::RepairFinished(summary))
                }
                Ok(launcher::LaunchOutcome::Played) => tx.send(UiEvent::GameExited(Ok(()), source)),
                Err(err) if spawned.load(Ordering::SeqCst) => {
                    tx.send(UiEvent::GameExited(Err(err), source))
                }
                Err(err) => tx.send(UiEvent::GameSetupFailed(err, source)),
            }
        });
    }

    pub(super) fn search_mods(&mut self, append: bool) {
        self.catalog.search_due = None;
        let query = self.mod_query.trim().to_string();
        let version = self.mod_mc.clone();
        let kind = self.mod_kind;
        self.catalog.detail = None;
        self.catalog.loading = false;
        if self.catalog.favorites {
            self.search_generation += 1;
            self.mod_results = self
                .favorites()
                .into_iter()
                .filter(|m| {
                    format!("{} {}", m.title, m.author)
                        .to_lowercase()
                        .contains(&query.to_lowercase())
                })
                .collect();
            self.selected_mod_idx = None;
            self.mod_more_enabled = false;
            self.last_mod_query = query;
            self.last_mod_mc = version;
            self.last_mod_kind = kind;
            self.mods_status = format!("В избранном: {}", self.mod_results.len());
            return;
        }
        let filter = self.catalog.filter;
        let matches = self.catalog_matches_filters();
        let append = append && matches;
        self.catalog.loading = true;
        if !append {
            self.mod_offset = 0;
            self.mod_results.clear();
            self.selected_mod_idx = None;
        }
        let offset = self.mod_offset;
        self.search_generation += 1;
        let generation = self.search_generation;
        self.mod_more_enabled = false;
        self.mods_status = "Поиск на Modrinth…".to_string();

        let tx = self.tx.clone();
        self.rt.spawn(async move {
            match modrinth::search_content_page(kind, &query, &version, offset, filter).await {
                Ok(page) => {
                    tx.send(UiEvent::ModsSearchOk {
                        generation,
                        append,
                        kind,
                        query,
                        version,
                        results: page.entries,
                        total_hits: page.total_hits,
                        next_offset: page.next_offset,
                        has_more: page.has_more,
                    });
                }
                Err(err) => {
                    tx.send(UiEvent::ModsSearchErr { generation, err });
                }
            }
        });
    }

    pub(super) fn install_selected_mod(&mut self, version_choice: Option<(String, String)>) {
        if self.prep_tasks > 0 {
            return;
        }
        let Some(idx) = self.selected_mod_idx else {
            return;
        };
        let Some(entry) = self.mod_results.get(idx).cloned() else {
            return;
        };
        // Install with the filters the results were fetched for, not the current pickers.
        if !self.catalog_matches_filters() {
            return;
        }
        let version = self.last_mod_mc.clone();
        let kind = self.last_mod_kind;
        let root = self.mods_root_dir();

        self.prep_tasks += 1;
        self.status = format!("Установка {}…", entry.title);
        self.mods_status = self.status.clone();
        let tx = self.tx.clone();
        let (preferred, label) = match version_choice {
            Some((id, label)) => (Some(id), label),
            None => (None, "автовыбор".to_string()),
        };
        self.rt.spawn(async move {
            let tx_log = tx.clone();
            let res = modrinth::install_content(
                kind,
                preferred.as_deref(),
                &entry.id,
                &version,
                &root,
                move |msg| {
                    tx_log.send(UiEvent::Status(msg.to_string()));
                },
            )
            .await;
            if res.is_ok() {
                tx.send(UiEvent::Status(format!("Установлено: {}", entry.title)));
            }
            tx.send(UiEvent::ModChangeDone(
                res.map(|_| format!("Установлено: {} ({})", entry.title, label)),
            ));
        });
    }

    pub(super) fn check_mod_update(&mut self, item: InstalledMod, cached: Option<ModUpdate>) {
        let root = self.mods_root_dir();
        let mc = self.mod_mc.clone();
        let tx = self.tx.clone();
        self.prep_tasks += 1;
        self.mods_status = format!("Проверка обновления {}…", item.name);
        self.rt.spawn(async move {
            let found = match cached {
                Some(update) => Ok(Some(update)),
                None => modrinth::check_mod_update(root.clone(), mc.clone(), item).await,
            };
            let result = match found {
                Ok(Some(update)) => modrinth::prepare_mod_update(update)
                    .await
                    .map(|plan| Some(Box::new(plan))),
                Ok(None) => Ok(None),
                Err(error) => Err(error),
            };
            tx.send(UiEvent::ModUpdateChecked { root, mc, result });
        });
    }

    pub(super) fn apply_mod_update(&mut self, update: Box<PreparedModUpdate>) {
        self.prep_tasks += 1;
        self.mods_status = format!("Обновление {}…", update.update.item.name);
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let status = tx.clone();
            let result = modrinth::apply_mod_update(&update, move |message| {
                status.send(UiEvent::Status(message.into()))
            })
            .await
            .map(|()| {
                format!(
                    "Обновлён: {} · {} → {}",
                    update.update.item.name,
                    update.update.current_version,
                    update.update.available_version
                )
            });
            tx.send(UiEvent::ModChangeDone(result));
        });
    }

    pub(super) fn rollback_mods(&mut self, root: PathBuf, mc: String) {
        self.prep_tasks += 1;
        self.mods_status = "Восстанавливаем моды…".into();
        let tx = self.tx.clone();
        self.rt.spawn_blocking(move || {
            let result = crate::mod_rollback::rollback(&root, &mc)
                .map(|()| "Последнее обновление модов отменено".into());
            tx.send(UiEvent::ModChangeDone(result));
        });
    }

    /// Drops cached icons that no visible list references any more. Icons still shown
    /// are kept, so a long result list never thrashes (clear → refetch → clear).
    pub(super) fn evict_unused_icons(&mut self) {
        let mut referenced: HashSet<String> = self
            .mod_results
            .iter()
            .map(|entry| entry.icon_url.clone())
            .collect();
        referenced.extend(
            self.installed_mods
                .iter()
                .map(|item| format!("jar:{}", item.path.display())),
        );
        self.icon_cache.retain(|key, _| referenced.contains(key));
        self.icon_retry_at.retain(|key, _| referenced.contains(key));
    }

    pub(super) fn request_icon(&mut self, url: &str) {
        self.request_image(url, false)
    }
    pub(super) fn request_image(&mut self, url: &str, preview: bool) {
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
            let img = fetch_mod_icon(&url_owned, preview).await;
            tx.send(UiEvent::IconLoaded {
                url: url_owned,
                image: img,
            });
        });
    }

    pub(super) fn request_local_icon(&mut self, item: &InstalledMod) -> String {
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

    /// Checks the Settings fields that a launch depends on. Shared by Save and Play so a
    /// bad nickname is reported before Java and the client are downloaded.
    pub(super) fn validate_settings(&self) -> Result<(Option<u32>, Option<u32>), String> {
        static USER_RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
        let user_re =
            USER_RE.get_or_init(|| Regex::new(r"^[A-Za-z0-9_]{3,16}$").expect("valid regex"));
        if !user_re.is_match(self.username.trim()) {
            return Err(
                "Имя игрока должно содержать от 3 до 16 латинских букв, цифр или символов _."
                    .to_string(),
            );
        }
        if self.java_mode_custom && self.java_path.trim().is_empty() {
            return Err("Выбери исполняемый файл Java.".to_string());
        }
        launcher::split_cli_args(self.extra_jvm_args.trim())
            .map_err(|e| format!("Дополнительные аргументы JVM: {e}"))?;
        let gw = parse_optional_dim(&self.game_width, 320, "Ширина окна")?;
        let gh = parse_optional_dim(&self.game_height, 240, "Высота окна")?;
        Ok((gw, gh))
    }

    pub(super) fn save_settings(&mut self) {
        let name = self.username.trim().to_string();
        let java_p = self.java_path.trim().to_string();
        let (gw, gh) = match self.validate_settings() {
            Ok(dims) => dims,
            Err(e) => {
                self.show_error(e);
                return;
            }
        };
        self.username = name.clone();
        self.java_path = java_p.clone();
        self.props.set("username", name);
        let profile_settings = self.profile_settings_path();
        let mut profile_props = match profile_settings
            .as_ref()
            .map(|path| Properties::load_from(path))
            .transpose()
        {
            Ok(props) => props,
            Err(err) => {
                self.show_error(err);
                return;
            }
        };
        let jvm_props = profile_props.as_mut().unwrap_or(&mut self.props);
        jvm_props.set("java", java_p);
        jvm_props.set(
            "javaMode",
            if self.java_mode_custom {
                "custom"
            } else {
                "auto"
            },
        );
        jvm_props.set("ramMb", self.ram_mb.to_string());
        jvm_props.set("jvmGc", self.gc_preset.clone());
        jvm_props.set("jvmArgs", self.extra_jvm_args.trim().to_string());
        if let Some((path, props)) = profile_settings.zip(profile_props) {
            if let Err(err) = props.save_to(&path) {
                self.show_error(err);
                return;
            }
        }
        self.props.remove("clientJar");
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
            Err(e) => self.show_error(e),
        }
    }

    pub(super) fn install_root(&self) -> PathBuf {
        let dir = expand_tilde(self.install_dir.trim());
        if dir.is_empty() {
            default_root_dir()
        } else {
            PathBuf::from(dir)
        }
    }

    pub(super) fn mods_root_dir(&self) -> PathBuf {
        profile_root(
            &self.install_root(),
            &self.selected_mc,
            &self.selected_profile,
        )
    }

    pub(super) fn profile_key(&self) -> String {
        format!("profile.{}", self.selected_mc)
    }

    pub(super) fn profile_settings_path(&self) -> Option<PathBuf> {
        (!self.selected_profile.is_empty())
            .then(|| self.mods_root_dir().join("launcher.properties"))
    }

    pub(super) fn load_profile_settings(&mut self) {
        let profile = match self
            .profile_settings_path()
            .as_ref()
            .map(|path| Properties::load_from(path))
            .transpose()
        {
            Ok(profile) => profile,
            Err(err) => {
                self.show_error(err);
                None
            }
        };
        let get = |key, default| {
            profile
                .as_ref()
                .and_then(|props| props.get_opt(key))
                .map(str::to_string)
                .unwrap_or_else(|| self.props.get(key, default))
        };
        self.java_mode_custom = get("javaMode", "auto") == "custom";
        self.java_path = get("java", "");
        self.ram_mb = get("ramMb", "3072")
            .parse::<u32>()
            .unwrap_or(3072)
            .clamp(1024, self.max_ram_mb);
        self.gc_preset = match get("jvmGc", "Авто").as_str() {
            "G1GC" => "G1GC".into(),
            "ZGC" => "ZGC".into(),
            _ => "Авто".into(),
        };
        self.extra_jvm_args = get("jvmArgs", "");
        self.apply_profile_preferences(profile.as_ref());
    }

    pub(super) fn installed_client_path(&self) -> PathBuf {
        self.mods_root_dir()
            .join(&self.selected_mc)
            .join("mods")
            .join("collective.jar")
    }

    pub(super) fn refresh_launch_state(&mut self) {
        self.client_can_rollback = launcher::client_rollback_available(&self.selected_mc);
        self.profile_installed = self.installed_client_path().is_file();
    }

    pub(super) fn refresh_profiles(&mut self) {
        self.catalog.detail = None;
        self.profiles = list_profiles(&self.install_root(), &self.selected_mc);
        let profile = self.props.get(&self.profile_key(), "");
        self.selected_profile = if self.profiles.contains(&profile) {
            profile
        } else {
            String::new()
        };
        // Only reload Java/JVM fields when the effective profile actually changed, so
        // unsaved edits in Settings survive unrelated refreshes.
        let profile_dir = self.mods_root_dir();
        self.rollback_available = crate::mod_rollback::available(&profile_dir, &self.mod_mc);
        if self.loaded_profile_dir.as_ref() != Some(&profile_dir.join(&self.selected_mc)) {
            self.load_profile_settings();
            self.loaded_profile_dir = Some(profile_dir.join(&self.selected_mc));
        }
        self.refresh_launch_state();
        self.mod_update = None;
        self.installed_mods.clear();
        self.installed_mods_generation = self.installed_mods_generation.wrapping_add(1);
    }

    pub(super) fn select_profile(&mut self, profile: String) {
        self.props.set(self.profile_key(), profile);
        self.props.set("directory", self.install_dir.clone());
        self.props.set("version", self.selected_mc.clone());
        if let Err(err) = self.save_props() {
            self.show_error(err);
        }
        self.refresh_profiles();
    }

    pub(super) fn change_minecraft_version(&mut self, mc: String) {
        self.selected_mc = mc.clone();
        self.mod_mc = mc.clone();
        self.props.set("version", mc);
        self.autosave();
        self.refresh_profiles();
        self.client_update = None;
        self.check_client_update(false);
    }

    pub(super) fn create_profile(&mut self, name: String) -> Result<(), String> {
        let name = name.trim();
        if name.to_lowercase() == DEFAULT_PROFILE.to_lowercase() {
            return Err("Это имя основного профиля".into());
        }
        if !valid_profile_name(name) {
            return Err(
                "Имя профиля должно содержать до 24 букв, цифр, пробелов, дефисов или символов _."
                    .into(),
            );
        }
        if self.prep_tasks != 0 {
            return Err("Дождись завершения текущей операции".into());
        }
        let root = self.install_root();
        let mc = self.selected_mc.clone();
        let name = name.to_owned();
        let tx = self.tx.clone();
        self.prep_tasks += 1;
        self.status = "Создание профиля…".into();
        self.rt.spawn(async move {
            let result = tokio::task::spawn_blocking(move || {
                crate::config::create_profile(&root, &mc, &name)?;
                Ok(Some((mc, name)))
            })
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
            tx.send(UiEvent::ProfileTransferFinished(result));
        });
        Ok(())
    }

    pub(super) fn pick_profile_archive(&mut self) {
        self.prep_tasks += 1;
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let Some(file) = rfd::AsyncFileDialog::new()
                .add_filter("Профиль Collective", &["zip"])
                .pick_file()
                .await
            else {
                tx.send(UiEvent::ProfileTransferFinished(Ok(None)));
                return;
            };
            let path = file.path().to_path_buf();
            let result = tokio::task::spawn_blocking(move || {
                let (name, mc) = crate::profiles::inspect_profile_archive(&path)?;
                Ok((path, name, mc))
            })
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
            tx.send(UiEvent::ProfileArchiveSelected(result));
        });
    }

    pub(super) fn transfer_profile(&mut self, dialog: ProfileTransferDialog) {
        let name = dialog.name.trim().to_string();
        if !matches!(dialog.action, ProfileTransfer::Export)
            && (!valid_profile_name(&name) || name.to_lowercase() == DEFAULT_PROFILE.to_lowercase())
        {
            self.show_error(
                "Введи новое имя профиля (до 24 букв, цифр, пробелов, дефисов или символов _).",
            );
            self.profile_transfer = Some(dialog);
            return;
        }
        let root = self.install_root();
        let mc = self.selected_mc.clone();
        let old_name = self.selected_profile.clone();
        let appearance = self.appearance.clone();
        let ram_mb = self.ram_mb;
        let gc = self.gc_preset.clone();
        let extra = self.extra_jvm_args.clone();
        let java = self.java_mode_custom.then(|| self.java_path.clone());
        let tx = self.tx.clone();
        self.prep_tasks += 1;
        self.status = "Перенос профиля…".into();
        self.rt.spawn(async move {
            let output = if matches!(dialog.action, ProfileTransfer::Export) {
                let label = if old_name.is_empty() {
                    "Collective"
                } else {
                    &old_name
                };
                let Some(file) = rfd::AsyncFileDialog::new()
                    .add_filter("Профиль Collective", &["zip"])
                    .set_file_name(format!("{label}-{mc}.zip"))
                    .save_file()
                    .await
                else {
                    tx.send(UiEvent::ProfileTransferFinished(Ok(None)));
                    return;
                };
                Some(file.path().to_path_buf())
            } else {
                None
            };
            let result = tokio::task::spawn_blocking(move || {
                let source = crate::profiles::ProfileSource {
                    root: &root,
                    mc: &mc,
                    name: &old_name,
                    ram_mb,
                    gc: &gc,
                    include_worlds: dialog.include_worlds,
                    appearance: &appearance,
                };
                match dialog.action {
                    ProfileTransfer::Clone => {
                        crate::profiles::clone_profile(&source, &name, &extra, java.as_deref())?;
                        Ok(Some((mc, name)))
                    }
                    ProfileTransfer::Export => {
                        crate::profiles::export_profile(
                            &source,
                            output.as_deref().expect("export path was selected"),
                        )?;
                        Ok(None)
                    }
                    ProfileTransfer::Import { path, mc } => {
                        crate::profiles::import_profile(&root, &path, &mc, &name)?;
                        Ok(Some((mc, name)))
                    }
                }
            })
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
            tx.send(UiEvent::ProfileTransferFinished(result));
        });
    }

    /// One batched Modrinth request for every installed mod; failures (offline) are silent
    /// because the per-mod ↻ button still works.
    pub(super) fn check_all_mod_updates(&mut self, generation: u64) {
        if self.mod_kind != ContentKind::Mod || self.installed_mods.is_empty() {
            return;
        }
        let items = self.installed_mods.clone();
        let root = self.mods_root_dir();
        let mc = self.mod_mc.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            if let Ok(found) = modrinth::check_mod_updates_batch(&items, &mc, &root).await {
                let updates = found.into_iter().filter_map(|(_, update)| update).collect();
                tx.send(UiEvent::ModUpdatesFound {
                    generation,
                    updates,
                });
            }
        });
    }

    pub(super) fn open_installed(&mut self) {
        self.switch_tab(Tab::Mods);
        self.mods_subtab = ModsSubTab::Installed;
        self.catalog.local_query.clear();
        self.mod_kind = ContentKind::Mod;
        self.refresh_installed_mods();
    }
    pub(super) fn refresh_installed_mods(&mut self) {
        self.rollback_available =
            crate::mod_rollback::available(&self.mods_root_dir(), &self.mod_mc);
        // Opens every jar to read fabric.mod.json: keep that off the UI thread.
        self.available_updates.clear();
        self.installed_mods.clear();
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

    pub(super) fn refresh_game_log(&mut self) {
        let Some(log_path) = self.log_path.as_ref() else {
            return;
        };
        let tail = launcher::read_log_tail(log_path, 120);
        self.log_text = if tail.is_empty() {
            format!("Журнал пока пуст: {}", log_path.display())
        } else {
            tail
        };
        self.log_last_refresh = Instant::now();
    }

    pub(super) fn switch_tab(&mut self, next: Tab) {
        if self.tab == next {
            return;
        }
        let ord = |t: Tab| match t {
            Tab::Install => 0_i32,
            Tab::Mods => 1_i32,
            Tab::Diagnostics => 2_i32,
            Tab::Settings => 3_i32,
        };
        self.tab_slide_dir = if ord(next) > ord(self.tab) { 1.0 } else { -1.0 };
        self.tab_anim_start = Some(Instant::now());
        self.tab = next;
    }

    pub(super) fn typing_text_edit(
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
        let edit_id = ui.make_persistent_id(id);
        let is_focused = enabled && ui.memory(|m| m.has_focus(edit_id));
        let anim_dur = if self.reduce_motion {
            0.0
        } else {
            0.14 / editor::speed(ui.ctx())
        };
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

        let frame_stroke = Stroke::new(
            1.0 + focus_t,
            lerp_color(lerp_color(fill, theme.muted, 0.21), theme.accent, focus_t),
        );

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
        child_ui.set_clip_rect(child_ui.clip_rect().intersect(rect.shrink(2.0)));
        child_ui.style_mut().visuals.selection.bg_fill = theme.selected;
        child_ui.style_mut().visuals.text_cursor.stroke = Stroke::new(1.5_f32, theme.accent);
        let animate_typing = enabled && !self.reduce_motion;
        let before = animate_typing.then(|| value.clone());
        let active = self.typing_feedback.get(&edit_id).and_then(|feedback| {
            let elapsed = feedback.started.elapsed();
            (elapsed < TYPING_FEEDBACK_DURATION).then(|| {
                (
                    feedback.bytes.clone(),
                    1.0 - elapsed.as_secs_f32() / TYPING_FEEDBACK_DURATION.as_secs_f32(),
                )
            })
        });
        let input_font = FontId::proportional(12.5);
        let mut layouter = |ui: &egui::Ui, text: &str, _: f32| {
            let highlight = before.as_ref().and_then(|before| {
                if text == before {
                    active.clone()
                } else {
                    inserted_text(before, text).map(|range| (range, 1.0))
                }
            });
            let mut job = egui::text::LayoutJob::simple_singleline(
                text.to_owned(),
                input_font.clone(),
                text_col,
            );
            let Some((range, remaining)) =
                highlight.filter(|(range, _)| text.get(range.clone()).is_some())
            else {
                return ui.fonts(|fonts| fonts.layout_job(job));
            };

            // Mark only the inserted glyphs, then animate their painted vertices while
            // leaving the logical metrics used by the caret and selection intact.
            let marker = if text_col == Color32::from_rgb(1, 2, 3) {
                Color32::from_rgb(4, 5, 6)
            } else {
                Color32::from_rgb(1, 2, 3)
            };
            let normal = egui::text::TextFormat::simple(input_font.clone(), text_col);
            let inserted = egui::text::TextFormat::simple(input_font.clone(), marker);
            job.sections.clear();
            job.text.clear();
            job.append(&text[..range.start], 0.0, normal.clone());
            job.append(&text[range.clone()], 0.0, inserted);
            job.append(&text[range.end..], 0.0, normal);

            let mut galley = ui.fonts(|fonts| fonts.layout_job(job));
            let easing = remaining.powi(2);
            let offset = 4.0 * easing;
            let color =
                lerp_color(text_col, theme.accent, easing).gamma_multiply(1.0 - 0.27 * easing);
            let galley_mut = Arc::make_mut(&mut galley);
            galley_mut.mesh_bounds.max.y += offset;
            for row in &mut galley_mut.rows {
                row.visuals.mesh_bounds.max.y += offset;
                for vertex in &mut row.visuals.mesh.vertices[row.visuals.glyph_vertex_range.clone()]
                {
                    if vertex.color == marker {
                        vertex.pos.y += offset;
                        vertex.color = color;
                    }
                }
            }
            galley
        };
        let mut edit = egui::TextEdit::singleline(value)
            .id(edit_id)
            .font(input_font.clone())
            .text_color(text_col)
            .hint_text(RichText::new(hint).color(hint_col).size(12.5))
            .frame(false)
            .desired_width(inner_rect.width());
        if animate_typing {
            edit = edit.layouter(&mut layouter);
        }
        let output = edit.show(&mut child_ui);

        if output.response.changed() {
            if let Some(bytes) = before
                .as_ref()
                .and_then(|before| inserted_text(before, value))
            {
                self.typing_feedback.insert(
                    edit_id,
                    TypingFeedback {
                        bytes,
                        started: Instant::now(),
                    },
                );
                ui.ctx().request_repaint();
            } else {
                self.typing_feedback.remove(&edit_id);
            }
        } else if animate_typing && output.response.has_focus() && active.is_some() {
            ui.ctx().request_repaint();
        } else {
            self.typing_feedback.remove(&edit_id);
        }
        output.response
    }
}
