use super::*;
use modrinth::{SearchFilter, CATEGORIES, SORTS};

#[derive(Default)]
pub(super) struct Catalog {
    pub filter: SearchFilter,
    pub favorites: bool,
    pub loading: bool,
    pub local_query: String,
    pub detail: Option<Detail>,
    serial: u64,
    batch: Option<Batch>,
}

pub(super) struct Detail {
    pub id: u64,
    pub versions: Option<Result<Vec<(String, String)>, String>>,
    choice: usize,
    image: usize,
    project: ModEntry,
}

impl CollectiveApp {
    fn favorite_key(&self) -> String {
        format!("favorites.{}.{}", self.mod_mc, self.mod_kind.folder_name())
    }
    pub(super) fn favorites(&self) -> Vec<ModEntry> {
        self.props
            .get_opt(&self.favorite_key())
            .and_then(|v| serde_json::from_str(v).ok())
            .unwrap_or_default()
    }

    pub(super) fn catalog_toolbar(&mut self, ui: &mut egui::Ui) {
        let before = (self.catalog.filter, self.catalog.favorites);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.;
            let filter = &mut self.catalog.filter;
            ui.add_enabled_ui(!self.catalog.favorites, |ui| {
                ui.menu_button(
                    if filter.sort == 2 {
                        "Обновлены"
                    } else {
                        SORTS[filter.sort].0
                    },
                    |ui| {
                        for (i, (label, _)) in SORTS.iter().enumerate() {
                            if ui.selectable_value(&mut filter.sort, i, *label).clicked() {
                                ui.close_menu();
                            }
                        }
                    },
                );
                if self.mod_kind == ContentKind::Mod {
                    ui.menu_button(
                        if filter.category == 0 {
                            "Категория"
                        } else {
                            CATEGORIES[filter.category].0
                        },
                        |ui| {
                            for (i, (label, _)) in CATEGORIES.iter().enumerate() {
                                if ui
                                    .selectable_value(&mut filter.category, i, *label)
                                    .clicked()
                                {
                                    ui.close_menu();
                                }
                            }
                        },
                    )
                    .response
                    .on_hover_text(CATEGORIES[filter.category].0);
                }
            });
            ui.toggle_value(&mut self.catalog.favorites, "Избранное");
        });
        if before != (self.catalog.filter, self.catalog.favorites) {
            if before.1 != self.catalog.favorites {
                self.mod_query.clear();
            }
            self.search_mods(false);
        }
    }

    pub(super) fn catalog_row(
        &mut self,
        ui: &mut egui::Ui,
        idx: usize,
        entry: &ModEntry,
        theme: &ResolvedTheme,
    ) {
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 68.), egui::Sense::click());
        if !ui.is_rect_visible(rect) {
            return;
        }
        self.request_icon(&entry.icon_url);
        let selected = self.selected_mod_idx == Some(idx);
        let p = ui.painter();
        if selected || response.hovered() {
            p.rect_filled(
                rect,
                8.,
                if selected {
                    theme.selected
                } else {
                    theme.surface
                },
            );
        }
        let icon = Rect::from_min_size(rect.min + Vec2::new(8., 11.), Vec2::splat(46.));
        p.rect_filled(icon, 8., theme.raised);
        if let Some(Some(tex)) = self.icon_cache.get(&entry.icon_url) {
            egui::Image::new(tex).rounding(7.).paint_at(ui, icon);
        } else {
            p.text(
                icon.center(),
                egui::Align2::CENTER_CENTER,
                entry.title.chars().next().unwrap_or('?'),
                bold_font(18.),
                theme.accent,
            );
        }
        let x = icon.right() + 10.;
        let text_rect =
            Rect::from_min_max(Pos2::new(x, rect.top() + 6.), rect.max - Vec2::new(8., 3.));
        let mut row = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(text_rect)
                .layout(Layout::top_down(Align::Min)),
        );
        row.spacing_mut().item_spacing.y = 2.;
        for text in [
            RichText::new(&entry.title)
                .font(bold_font(13.))
                .color(theme.text),
            RichText::new(format!(
                "{}  ·  {} загрузок",
                entry.author,
                format_downloads(entry.downloads)
            ))
            .size(11.)
            .color(theme.accent),
            RichText::new(&entry.description)
                .size(11.)
                .color(theme.muted),
        ] {
            row.add(
                egui::Label::new(text)
                    .selectable(false)
                    .sense(egui::Sense::hover())
                    .truncate(),
            );
        }
        if response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
            && self.catalog_matches_filters()
        {
            self.selected_mod_idx = Some(idx);
            self.catalog.serial += 1;
            let id = self.catalog.serial;
            self.catalog.detail = Some(Detail {
                id,
                project: entry.clone(),
                choice: 0,
                image: 0,
                versions: None,
            });
            let (kind, project, mc, tx) = (
                self.mod_kind,
                entry.id.clone(),
                self.mod_mc.clone(),
                self.tx.clone(),
            );
            self.rt.spawn(async move {
                tx.send(UiEvent::Versions(
                    id,
                    modrinth::versions(kind, &project, &mc).await,
                ));
            });
        }
    }

    pub(super) fn project_dialog(&mut self, ctx: &egui::Context, theme: &ResolvedTheme) {
        let Some(mut d) = self.catalog.detail.take() else {
            return;
        };
        let m = &d.project;
        if !self.catalog_matches_filters()
            || self.mods_subtab != ModsSubTab::Catalog
            || self
                .selected_mod_idx
                .and_then(|i| self.mod_results.get(i))
                .is_none_or(|it| it.id != m.id)
        {
            return;
        }
        let mut close = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut install = false;
        let mut favorites = self.favorites();
        let favorite = favorites.iter().any(|e| e.id == m.id);
        let w = (ctx.screen_rect().width() - 50.).min(355.);
        egui::Window::new("Проект Modrinth")
            .id(Id::new(("project", d.id)))
            .anchor(egui::Align2::CENTER_CENTER, [0., 0.])
            .collapsible(false)
            .resizable(false)
            .fixed_size([w, 290.])
            .show(ctx, |ui| {
                ui.set_width(w);
                ui.horizontal(|ui| {
                    if ui
                        .button(if favorite {
                            "Убрать из избранного"
                        } else {
                            "В избранное"
                        })
                        .clicked()
                    {
                        if favorite {
                            favorites.retain(|e| e.id != m.id);
                        } else {
                            favorites.push(m.clone());
                        }
                        if let Ok(value) = serde_json::to_string(&favorites) {
                            self.props.set(self.favorite_key(), value);
                            self.autosave();
                            if self.catalog.favorites {
                                self.search_mods(false);
                                close = true;
                            }
                        }
                    }
                    if ui.button("Modrinth ↗").clicked() {
                        let kind = match self.mod_kind {
                            ContentKind::Mod => "mod",
                            ContentKind::Shader => "shader",
                            ContentKind::ResourcePack => "resourcepack",
                        };
                        ui.ctx().open_url(egui::OpenUrl::new_tab(format!(
                            "https://modrinth.com/{kind}/{}",
                            urlencoding::encode(&m.id)
                        )));
                    }
                });
                egui::ScrollArea::vertical()
                    .max_height((ctx.screen_rect().height() - 215.).min(275.))
                    .show(ui, |ui| {
                        ui.label(RichText::new(&m.title).font(bold_font(18.)));
                        ui.label(
                            RichText::new(format!(
                                "{} · {} загрузок",
                                m.author,
                                format_downloads(m.downloads)
                            ))
                            .color(theme.accent),
                        );
                        ui.label(&m.description);
                        if let Some(url) = m.gallery.get(d.image) {
                            self.request_image(url, true);
                            if let Some(Some(tex)) = self.icon_cache.get(url) {
                                ui.add(
                                    egui::Image::new(tex)
                                        .max_size(Vec2::new(w - 20., 170.))
                                        .rounding(6.),
                                );
                            } else if !self.icon_inflight.contains(url) {
                                ui.label("Изображение недоступно");
                            } else {
                                ui.spinner();
                            }
                            if m.gallery.len() > 1 {
                                ui.horizontal(|ui| {
                                    if ui.button("Назад").clicked() {
                                        d.image = (d.image + m.gallery.len() - 1) % m.gallery.len();
                                    }
                                    ui.label(format!("{} / {}", d.image + 1, m.gallery.len()));
                                    if ui.button("Далее").clicked() {
                                        d.image = (d.image + 1) % m.gallery.len();
                                    }
                                });
                            }
                        }
                    });
                ui.label(format!("Версия для Minecraft {}", self.mod_mc));
                match &d.versions {
                    Some(Ok(list)) => {
                        let label = if d.choice == 0 {
                            "Автовыбор"
                        } else {
                            list[d.choice - 1].1.as_str()
                        };
                        egui::ComboBox::from_id_salt("versions")
                            .width(w - 8.)
                            .truncate()
                            .selected_text(label)
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut d.choice, 0, "Автовыбор");
                                for (idx, (_, label)) in list.iter().enumerate() {
                                    ui.selectable_value(&mut d.choice, idx + 1, label);
                                }
                            });
                    }
                    Some(Err(e)) => {
                        ui.add(egui::Label::new(e).truncate()).on_hover_text(e);
                    }
                    None => {
                        ui.label("Получаю список версий…");
                    }
                }
                ui.horizontal(|ui| {
                    install = primary_button(
                        ui,
                        self.mod_kind.install_button(),
                        !close && self.prep_tasks == 0,
                        w - 100.,
                        self.reduce_motion,
                        theme,
                    )
                    .clicked();
                    close |= ui.button("Закрыть").clicked();
                });
            });
        if install {
            let version = d
                .choice
                .checked_sub(1)
                .and_then(|i| d.versions.as_ref()?.as_ref().ok()?.get(i))
                .cloned();
            self.install_selected_mod(version);
        } else if !close {
            self.catalog.detail = Some(d);
        }
    }

    pub(super) fn installed_toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.catalog.local_query)
                    .desired_width((ui.available_width() - 163.).max(95.))
                    .hint_text("Найти файл"),
            );
            ui.add_enabled_ui(self.prep_tasks == 0, |ui| {
                ui.menu_button("Действия", |ui| {
                    if self.mod_kind == ContentKind::Mod {
                        if ui
                            .add_enabled(
                                self.probe.is_none()
                                    && self.installed_mods.iter().any(|m| !m.managed && m.enabled),
                                egui::Button::new("Найти проблемный мод…"),
                            )
                            .clicked()
                        {
                            self.probe = Some(crate::recovery::Probe::new(
                                self.mods_root_dir(),
                                self.mod_mc.clone(),
                                &self.installed_mods,
                            ));
                            ui.close_menu();
                        }
                        if ui.button("Вернуть последний рабочий набор…").clicked()
                        {
                            self.restore_mods();
                            ui.close_menu();
                        }
                        let query = self.catalog.local_query.trim().to_lowercase();
                        for (enabled, label) in [(true, "Отключить"), (false, "Включить")]
                        {
                            let items: Vec<_> = self
                                .installed_mods
                                .iter()
                                .filter(|m| {
                                    !m.managed
                                        && m.enabled == enabled
                                        && format!("{} {} {}", m.name, m.filename, m.version)
                                            .to_lowercase()
                                            .contains(&query)
                                })
                                .cloned()
                                .collect();
                            if ui
                                .add_enabled(
                                    !items.is_empty(),
                                    egui::Button::new(format!(
                                        "{label} найденные ({})",
                                        items.len()
                                    )),
                                )
                                .clicked()
                            {
                                self.ask_batch(Batch::Toggle(items));
                                ui.close_menu();
                            }
                        }
                        if ui
                            .add_enabled(
                                !self.available_updates.is_empty(),
                                egui::Button::new(format!(
                                    "Обновить всё ({})",
                                    self.available_updates.len()
                                )),
                            )
                            .clicked()
                        {
                            let mut updates: Vec<_> =
                                self.available_updates.values().cloned().collect();
                            updates.sort_by_key(|u| u.item.name.clone());
                            self.ask_batch(Batch::Updates(updates));
                            ui.close_menu();
                        }
                        if self.rollback_available
                            && ui.button("Откатить обновление мода").clicked()
                        {
                            self.confirm_mod_rollback =
                                Some((self.mods_root_dir(), self.mod_mc.clone()));
                            ui.close_menu();
                        }
                        if ui.button("Импортировать JAR…").clicked() {
                            self.prep_tasks += 1;
                            let tx = self.tx.clone();
                            self.rt.spawn(async move {
                                let paths = rfd::AsyncFileDialog::new()
                                    .add_filter("Fabric", &["jar"])
                                    .pick_files()
                                    .await
                                    .unwrap_or_default()
                                    .into_iter()
                                    .map(|f| f.path().to_owned())
                                    .collect();
                                tx.send(UiEvent::JarsSelected(paths));
                            });
                            ui.close_menu();
                        }
                    }
                    if ui.button("История изменений").clicked() {
                        let history = self.history();
                        self.repair_result = Some(if history.is_empty() {
                            "В этом профиле пока нет записей".into()
                        } else {
                            history.join("\n\n")
                        });
                        ui.close_menu();
                    }
                });
            });
            ui.label(modrinth::file_size(
                self.installed_mods.iter().map(|m| m.bytes).sum(),
            ));
        });
    }
}

enum Batch {
    Restore(Vec<InstalledMod>),
    Import(Vec<PathBuf>),
    Toggle(Vec<InstalledMod>),
    Updates(Vec<ModUpdate>),
}

impl CollectiveApp {
    fn history_key(&self) -> String {
        use sha2::Digest;
        let dir = self.mods_root_dir().join(&self.mod_mc);
        let path = dunce::canonicalize(&dir).unwrap_or(dir);
        format!(
            "history.{}",
            hex::encode(sha2::Sha256::digest(path.to_string_lossy().as_bytes()))
        )
    }
    fn history(&self) -> Vec<String> {
        self.props
            .get_opt(&self.history_key())
            .and_then(|v| serde_json::from_str(v).ok())
            .unwrap_or_default()
    }
    pub(super) fn remember_change(&mut self, msg: &str) {
        let mut entries = self.history();
        entries.insert(0, msg.chars().take(2000).collect());
        entries.truncate(50);
        if let Ok(value) = serde_json::to_string(&entries) {
            self.props.set(self.history_key(), value);
            self.autosave();
        }
    }

    pub(super) fn inspect_mods(&mut self) {
        if self.prep_tasks != 0 {
            return;
        }
        self.prep_tasks += 1;
        self.mods_status = "Проверяю метаданные Fabric…".into();
        let (root, mc, tx) = (
            self.mods_root_dir(),
            self.selected_mc.clone(),
            self.tx.clone(),
        );
        self.rt.spawn_blocking(move || {
            tx.send(UiEvent::LibraryReport(crate::library::inspect(&root, &mc)));
        });
    }

    fn ask_batch(&mut self, batch: Batch) {
        if self.prep_tasks != 0 {
            return;
        }
        self.prep_tasks += 1;
        self.catalog.batch = Some(batch);
    }
    pub(super) fn ask_import(&mut self, paths: Vec<PathBuf>) {
        if !paths.is_empty() {
            self.ask_batch(Batch::Import(paths));
        }
    }

    pub(super) fn library_dialog(&mut self, ctx: &egui::Context) {
        self.probe_dialog(ctx);
        if self.prep_tasks == 0
            && self.tab == Tab::Mods
            && self.mod_kind == ContentKind::Mod
            && self.catalog.detail.is_none()
        {
            let files = ctx.input(|i| {
                i.raw
                    .dropped_files
                    .iter()
                    .filter_map(|f| f.path.clone())
                    .collect::<Vec<_>>()
            });
            self.ask_import(files);
        }
        let Some(batch) = self.catalog.batch.take() else {
            return;
        };
        let (title, names): (&str, Vec<String>) = match &batch {
            Batch::Restore(items) => (
                "Вернуть состояния модов?",
                items
                    .iter()
                    .map(|m| {
                        format!(
                            "{} {}",
                            if m.enabled {
                                "Отключить"
                            } else {
                                "Включить"
                            },
                            m.filename
                        )
                    })
                    .collect(),
            ),
            Batch::Import(paths) => (
                "Добавить локальные моды?",
                paths
                    .iter()
                    .map(|p| {
                        p.file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .to_string()
                    })
                    .collect(),
            ),
            Batch::Toggle(items) => (
                if items.first().is_some_and(|m| m.enabled) {
                    "Отключить моды?"
                } else {
                    "Включить моды?"
                },
                items.iter().map(|m| m.filename.clone()).collect(),
            ),
            Batch::Updates(items) => (
                "Обновить все моды?",
                items
                    .iter()
                    .map(|u| {
                        format!(
                            "{} · {} → {}",
                            u.item.name, u.current_version, u.available_version
                        )
                    })
                    .collect(),
            ),
        };
        let mut cancel = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut apply = false;
        egui::Window::new(title).collapsible(false).resizable(false).default_width(310.).anchor(egui::Align2::CENTER_CENTER,[0.,0.]).show(ctx,|ui|{
            ui.label(format!("{} · Minecraft {} · файлов {}",if self.selected_profile.is_empty(){DEFAULT_PROFILE}else{&self.selected_profile},self.mod_mc,names.len()));
            egui::ScrollArea::vertical().max_height(155.).show(ui,|ui|for name in &names{ui.label(name);});
            if matches!(batch,Batch::Import(_)){ui.label("Будут скопированы локальные JAR. Добавляй моды только из доверенных источников. Зависимости проверь после импорта.");}
            if matches!(batch,Batch::Updates(_)){ui.label("Обновления применяются по очереди с обязательными зависимостями. Откат доступен по одному моду.");}
            ui.horizontal(|ui|{
                apply=ui.button("Продолжить").clicked();
                cancel|=ui.button("Отмена").clicked();
            });
        });
        if cancel {
            self.prep_tasks = self.prep_tasks.saturating_sub(1);
            return;
        }
        if !apply {
            self.catalog.batch = Some(batch);
            return;
        }
        let (root, mc, tx) = (self.mods_root_dir(), self.mod_mc.clone(), self.tx.clone());
        self.mods_status = "Применяю изменения…".into();
        self.rt.spawn(async move {
            let result = match batch {
                Batch::Updates(items) => {
                    let mut lines = Vec::new();
                    let mut count = 0;
                    for item in items {
                        let label = format!(
                            "{} · {} → {}",
                            item.item.name, item.current_version, item.available_version
                        );
                        tx.send(UiEvent::Status(format!("Обновление {label}")));
                        let result = match modrinth::prepare_mod_update(item).await {
                            Ok(plan) if plan.warnings.is_empty() => {
                                modrinth::apply_mod_update(&plan, |_| {}).await
                            }
                            Ok(plan) => Err(plan.warnings.join(", ")),
                            Err(e) => Err(e),
                        };
                        match result {
                            Ok(()) => {
                                count += 1;
                                lines.push(format!("Обновлён {label}"));
                            }
                            Err(e) => lines.push(format!("Пропущен {label} — {e}")),
                        }
                    }
                    Ok(format!(
                        "Обновлено: {count} из {}\n{}",
                        lines.len(),
                        lines.join("\n")
                    ))
                }
                op => tokio::task::spawn_blocking(move || match op {
                    Batch::Restore(items) => {
                        let current = crate::recovery::restore_plan(&root, &mc)?;
                        if current
                            .iter()
                            .map(|m| &m.path)
                            .ne(items.iter().map(|m| &m.path))
                        {
                            return Err("Список модов изменился. Повтори восстановление.".into());
                        }
                        crate::library::toggle_group(&root, &mc, &current)
                            .map(|_| "Возвращён последний рабочий набор модов".into())
                    }
                    Batch::Toggle(items) => crate::library::toggle_group(&root, &mc, &items),
                    Batch::Import(paths) => crate::library::import_jars(&root, &mc, &paths),
                    _ => unreachable!(),
                })
                .await
                .unwrap_or_else(|e| Err(e.to_string())),
            };
            tx.send(UiEvent::ModChangeDone(result));
        });
    }
}

impl CollectiveApp {
    pub(super) fn restore_mods(&mut self) {
        if self.prep_tasks != 0 {
            return;
        }
        self.prep_tasks += 1;
        let (root, mc, tx) = (
            self.mods_root_dir(),
            self.selected_mc.clone(),
            self.tx.clone(),
        );
        self.mods_status = "Сравниваю моды с последним успешным запуском…".into();
        self.rt.spawn_blocking(move || {
            tx.send(UiEvent::RestorePlan(crate::recovery::restore_plan(
                &root, &mc,
            )));
        });
    }

    pub(super) fn confirm_restore(&mut self, result: Result<Vec<InstalledMod>, String>) {
        self.mods_status = "Сравнение завершено".into();
        match result {
            Err(e) => self.show_error(e),
            Ok(items) if items.is_empty() => {
                self.repair_result =
                    Some("Уже включён набор модов последнего успешного запуска.".into())
            }
            Ok(items) => self.ask_batch(Batch::Restore(items)),
        }
    }

    fn probe_dialog(&mut self, ctx: &egui::Context) {
        if self.probe_log.is_some()
            || !self.error_queue.is_empty()
            || self.prep_tasks != 0
            || self.diagnostic_preview.is_some()
        {
            return;
        }
        let Some(mut session) = self.probe.take() else {
            return;
        };
        let mut start = false;
        let mut answer = None;
        let mut cancel = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        egui::Window::new("Поиск проблемного мода")
            .anchor(egui::Align2::CENTER_CENTER,[0.,0.]).default_width(310.).resizable(false).collapsible(false).show(ctx,|ui|{
            if let Some(crash)=session.result{
                ui.label(if crash{"Игра завершилась с ошибкой. Это тот же сбой?"}else{"Игра закрылась штатно. Проблема повторилась?"});
                ui.horizontal(|ui|{
                    if ui.button("Да").clicked(){answer=Some(true);}
                    if ui.button("Нет").clicked(){answer=Some(false);}
                });
            }else{
                ui.label("Проверяй один и тот же сценарий в отдельной папке. После выхода лаунчер разделит набор на группы и добавит нужные зависимости. Исходные моды и миры останутся на месте.");
                ui.label(format!("В следующем запуске — {} модов и их зависимости.",session.files.len()));
                egui::ScrollArea::vertical().max_height(105.).show(ui,|ui|for name in &session.files {ui.label(name);});
                start=ui.button("Запустить проверку").clicked();
            }
            cancel|=ui.button("Остановить поиск").clicked();
        });
        if cancel {
            return;
        }
        if start {
            self.launch(false, true, Some(session));
            return;
        }
        if let Some(failed) = answer {
            if let Some(summary) = session.answer(failed) {
                self.repair_result = Some(summary);
                return;
            }
        }
        self.probe = Some(session);
    }
}
