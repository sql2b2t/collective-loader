use super::*;
use modrinth::{SearchFilter, CATEGORIES, SORTS};

#[derive(Default)]
pub(super) struct Catalog {
    pub filter: SearchFilter,
    pub favorites: bool,
    pub loading: bool,
    pub search_due: Option<Instant>,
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

    pub(super) fn catalog_row(&mut self, ui: &mut egui::Ui, idx: usize, theme: &ResolvedTheme) {
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 68.), egui::Sense::click());
        if !ui.is_rect_visible(rect) {
            return;
        }
        self.request_icon(&self.mod_results[idx].icon_url.clone());
        let entry = &self.mod_results[idx];
        let selected = self.selected_mod_idx == Some(idx);
        let p = ui.painter();
        let hover = ui.ctx().animate_bool_with_time(
            response.id.with("catalog_hover"),
            response.hovered(),
            if self.reduce_motion {
                0.
            } else {
                0.18 / editor::speed(ui.ctx())
            },
        );
        let focus = ui.ctx().animate_bool_with_time(
            response.id.with("catalog_selection"),
            selected,
            if self.reduce_motion {
                0.
            } else {
                0.24 / editor::speed(ui.ctx())
            },
        );
        let strength = hover.max(focus);
        if strength > 0. {
            p.rect_filled(
                rect,
                8.,
                lerp_color(theme.raised, theme.selected, focus).gamma_multiply(strength),
            );
            let center = Pos2::new(rect.left() + 2., rect.center().y);
            p.rect_filled(
                Rect::from_center_size(center, Vec2::new(3., 34. * strength)),
                2.,
                theme.accent.gamma_multiply(strength),
            );
        }
        let icon = Rect::from_min_size(rect.min + Vec2::new(8., 11.), Vec2::splat(46.));
        let x = icon.right() + 10.;
        let icon = icon.expand(if self.reduce_motion { 0. } else { 1.8 * hover });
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

    fn open_catalog_entry(&mut self, idx: usize, entry: &ModEntry) {
        if !self.catalog_matches_filters() {
            return;
        }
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

    pub(super) fn wide_mods_header(&mut self, ui: &mut egui::Ui, theme: &ResolvedTheme) {
        let width = ui.available_width();
        ui.spacing_mut().item_spacing = Vec2::new(10., 10.);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(self.mod_kind.label())
                    .font(bold_font(27.))
                    .color(theme.text),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let size = Vec2::new(290., 44.);
                let (outer, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                ui.painter().rect_filled(outer, 12., theme.raised_disabled);
                let x = motion::glide(
                    ui.ctx(),
                    Id::new("mods_segment"),
                    if self.mods_subtab == ModsSubTab::Catalog {
                        0.
                    } else {
                        141.
                    },
                    27.,
                    self.reduce_motion,
                );
                ui.painter().rect_filled(
                    Rect::from_min_size(outer.min + Vec2::new(4. + x, 4.), Vec2::new(141., 36.)),
                    9.,
                    theme.selected,
                );
                for (i, (sub, label)) in [
                    (ModsSubTab::Catalog, "Каталог"),
                    (ModsSubTab::Installed, "Установленные"),
                ]
                .into_iter()
                .enumerate()
                {
                    let rect = Rect::from_min_size(
                        outer.min + Vec2::new(4. + i as f32 * 141., 4.),
                        Vec2::new(141., 36.),
                    );
                    let response = ui.interact(
                        rect,
                        ui.id().with(("wide_segment", i)),
                        egui::Sense::click(),
                    );
                    let active = self.mods_subtab == sub;
                    if !active && response.hovered() {
                        ui.painter().rect_filled(
                            rect,
                            9.,
                            if active { theme.selected } else { theme.raised },
                        );
                    }
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        label,
                        FontId::proportional(13.),
                        if active { theme.accent } else { theme.muted },
                    );
                    if response.clicked() && !active {
                        self.mods_subtab = sub;
                        if sub == ModsSubTab::Catalog {
                            self.refresh_catalog();
                        } else {
                            self.mods_status = "Обновление списка…".into();
                            self.refresh_installed_mods();
                        }
                    }
                }
            });
        });
        ui.add_space(4.);
        let versions: Vec<&str> = TARGETS.iter().map(|t| t.mc).collect();
        let kinds = [
            ContentKind::Mod.label(),
            ContentKind::Shader.label(),
            ContentKind::ResourcePack.label(),
        ];
        let mut kind = self.mod_kind.label().to_string();
        let mut mc = self.mod_mc.clone();
        let mut profile = if self.selected_profile.is_empty() {
            DEFAULT_PROFILE.to_string()
        } else {
            self.selected_profile.clone()
        };
        let options: Vec<String> = std::iter::once(DEFAULT_PROFILE.to_string())
            .chain(self.profiles.iter().cloned())
            .collect();
        let option_refs: Vec<&str> = options.iter().map(String::as_str).collect();
        let mut changed = false;
        ui.horizontal(|ui| {
            if md_combo_h(
                ui,
                "wide_kind",
                &mut kind,
                &kinds,
                width * 0.26,
                42.,
                self.reduce_motion,
                theme,
            ) {
                self.mod_kind = match kind.as_str() {
                    "Шейдеры" => ContentKind::Shader,
                    "Ресурспаки" => ContentKind::ResourcePack,
                    _ => ContentKind::Mod,
                };
                changed = true;
            }
            if md_combo_h(
                ui,
                "wide_mc",
                &mut mc,
                &versions,
                width * 0.19,
                42.,
                self.reduce_motion,
                theme,
            ) {
                self.change_minecraft_version(mc);
                changed = true;
            }
            if md_combo_h(
                ui,
                "wide_profile",
                &mut profile,
                &option_refs,
                (width * 0.55 - 130.).max(120.),
                42.,
                self.reduce_motion,
                theme,
            ) {
                self.select_profile(if profile == DEFAULT_PROFILE {
                    String::new()
                } else {
                    profile
                });
                changed = true;
            }
            if wide_icon_button(ui, "folder", "Папка", Vec2::new(98., 42.), false, theme).clicked()
            {
                self.tx.open_external(
                    self.mods_root_dir()
                        .join(&self.mod_mc)
                        .join(self.mod_kind.folder_name()),
                    true,
                );
            }
        });
        if changed {
            self.refresh_installed_mods();
            if self.mods_subtab == ModsSubTab::Catalog {
                self.search_mods(false);
            } else {
                self.mods_status = "Обновление списка…".into();
            }
        }
    }

    pub(super) fn render_wide_catalog(&mut self, ui: &mut egui::Ui, theme: &ResolvedTheme) {
        self.project_dialog(ui.ctx(), theme);
        let width = ui.available_width();
        self.wide_mods_header(ui, theme);
        ui.horizontal(|ui| {
            let gap = 10.;
            let search_w = width * 0.41;
            let favorite_w = 148.;
            let rest = (width - search_w - favorite_w - gap * 3.).max(200.);
            let has_category = self.mod_kind == ContentKind::Mod;
            let sort_w = if has_category { rest * 0.55 } else { rest };
            let category_w = rest - sort_w;
            let (rect, _) = ui.allocate_exact_size(Vec2::new(search_w, 42.), egui::Sense::hover());
            ui.painter().rect(
                rect,
                10.,
                theme.raised,
                egui::Stroke::new(1_f32, lerp_color(theme.raised, theme.muted, 0.21)),
            );
            super::glyph(
                ui,
                "search",
                Rect::from_min_size(rect.min + Vec2::new(14., 13.), Vec2::splat(16.)),
                theme.muted,
            );
            let edit_rect =
                Rect::from_min_max(rect.min + Vec2::new(40., 7.), rect.max - Vec2::new(10., 7.));
            let response = ui.put(
                edit_rect,
                egui::TextEdit::singleline(&mut self.mod_query)
                    .id_salt("wide_mod_query")
                    .hint_text("Поиск на Modrinth")
                    .frame(false)
                    .desired_width(edit_rect.width()),
            );
            if response.changed() {
                self.catalog.search_due = Some(Instant::now() + Duration::from_millis(240));
            }
            if let Some(deadline) = self.catalog.search_due {
                if Instant::now() >= deadline
                    || (response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                {
                    self.search_mods(false);
                } else {
                    ui.ctx()
                        .request_repaint_after(deadline.saturating_duration_since(Instant::now()));
                }
            }
            ui.add_space(10.);
            let before = (self.catalog.filter, self.catalog.favorites);
            let sort_labels: Vec<&str> = SORTS.iter().map(|v| v.0).collect();
            let mut sort = sort_labels[self.catalog.filter.sort].to_string();
            ui.add_enabled_ui(!self.catalog.favorites, |ui| {
                if md_combo_h(
                    ui,
                    "wide_sort",
                    &mut sort,
                    &sort_labels,
                    sort_w,
                    42.,
                    self.reduce_motion,
                    theme,
                ) {
                    if let Some(i) = sort_labels.iter().position(|v| *v == sort) {
                        self.catalog.filter.sort = i;
                    }
                }
                if has_category {
                    let category_labels: Vec<&str> = CATEGORIES.iter().map(|v| v.0).collect();
                    let mut category = category_labels[self.catalog.filter.category].to_string();
                    if md_combo_h(
                        ui,
                        "wide_category",
                        &mut category,
                        &category_labels,
                        category_w,
                        42.,
                        self.reduce_motion,
                        theme,
                    ) {
                        if let Some(i) = category_labels.iter().position(|v| *v == category) {
                            self.catalog.filter.category = i;
                        }
                    }
                }
            });
            if wide_icon_button(
                ui,
                "star",
                "Избранное",
                Vec2::new(favorite_w, 42.),
                self.catalog.favorites,
                theme,
            )
            .clicked()
            {
                self.catalog.favorites = !self.catalog.favorites;
            }
            if before != (self.catalog.filter, self.catalog.favorites) {
                if before.1 != self.catalog.favorites {
                    self.mod_query.clear();
                }
                self.search_mods(false);
            }
        });
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Режим просмотра")
                    .size(12.)
                    .color(theme.muted),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let mut grid = ui.ctx().data_mut(|d| {
                    d.get_temp::<bool>(Id::new("wide_mod_grid"))
                        .unwrap_or(false)
                });
                for (value, icon) in [(true, "layout-grid"), (false, "list")] {
                    let (rect, response) =
                        ui.allocate_exact_size(Vec2::splat(32.), egui::Sense::click());
                    if grid == value || response.hovered() {
                        ui.painter().rect_filled(
                            rect,
                            7.,
                            if grid == value {
                                theme.selected
                            } else {
                                theme.raised
                            },
                        );
                    }
                    super::glyph(
                        ui,
                        icon,
                        rect.shrink(8.),
                        if grid == value {
                            theme.accent
                        } else {
                            theme.muted
                        },
                    );
                    if response.clicked() {
                        grid = value;
                        ui.ctx()
                            .data_mut(|d| d.insert_temp(Id::new("wide_mod_grid"), grid));
                    }
                }
            });
        });
        let grid = ui.ctx().data_mut(|d| {
            d.get_temp::<bool>(Id::new("wide_mod_grid"))
                .unwrap_or(false)
        });
        let rows = self.mod_results.len();
        let mut favorites = self.favorites();
        let mut more = false;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if rows == 0 {
                    ui.add_space(30.);
                    ui.label(
                        RichText::new(if self.catalog.loading {
                            "Поиск…"
                        } else {
                            "Нет результатов — попробуй другой запрос"
                        })
                        .color(theme.muted),
                    );
                } else if grid {
                    let card_w = (ui.available_width() - 20.) / 3.;
                    for start in (0..rows).step_by(3) {
                        ui.horizontal(|ui| {
                            for idx in start..(start + 3).min(rows) {
                                self.wide_catalog_card(
                                    ui,
                                    idx,
                                    theme,
                                    card_w,
                                    true,
                                    &mut favorites,
                                );
                            }
                        });
                    }
                } else {
                    ui.spacing_mut().item_spacing.y = 1.;
                    for idx in 0..rows {
                        self.wide_catalog_card(
                            ui,
                            idx,
                            theme,
                            ui.available_width(),
                            false,
                            &mut favorites,
                        );
                    }
                }
                more = self.mod_more_enabled && ui.button("Показать ещё").clicked();
                if self.catalog.loading {
                    ui.spinner();
                }
            });
        if more {
            self.search_mods(true);
        }
    }

    fn wide_catalog_card(
        &mut self,
        ui: &mut egui::Ui,
        idx: usize,
        theme: &ResolvedTheme,
        width: f32,
        grid: bool,
        favorites: &mut Vec<ModEntry>,
    ) {
        let height = if grid { 145. } else { 68. };
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(width, height), egui::Sense::click());
        if !ui.is_rect_visible(rect) {
            return;
        }
        let Some(entry) = self.mod_results.get(idx).cloned() else {
            return;
        };
        let entry = &entry;
        let hover = ui.ctx().animate_bool_with_time(
            response.id.with("hover"),
            response.hovered(),
            ui.style().animation_time,
        );
        if grid {
            ui.painter().rect_filled(
                rect,
                12.,
                lerp_color(theme.surface, theme.selected, hover * 0.8),
            );
        } else {
            ui.painter()
                .rect_filled(rect, 8., theme.raised.gamma_multiply(hover * 0.7));
            ui.painter().line_segment(
                [rect.left_bottom(), rect.right_bottom()],
                egui::Stroke::new(1_f32, theme.raised),
            );
        }
        self.request_icon(&entry.icon_url);
        let icon = Rect::from_min_size(
            rect.min + Vec2::new(if grid { 12. } else { 0. }, 12.),
            Vec2::splat(42.),
        );
        ui.painter().rect_filled(icon, 9., theme.mod_icon_bg);
        if let Some(Some(tex)) = self.icon_cache.get(&entry.icon_url) {
            egui::Image::new(tex).rounding(9.).paint_at(ui, icon);
        } else {
            ui.painter().text(
                icon.center(),
                egui::Align2::CENTER_CENTER,
                entry.title.chars().next().unwrap_or('?'),
                bold_font(18.),
                theme.accent,
            );
        }
        let text_x = icon.right() + 14.;
        let max_x = if grid {
            rect.right() - 12.
        } else {
            rect.right() - 205.
        };
        let text_rect = Rect::from_min_max(
            Pos2::new(text_x, rect.top() + 9.),
            Pos2::new(max_x.max(text_x + 10.), rect.top() + 60.),
        );
        let mut text_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(text_rect)
                .layout(Layout::top_down(Align::Min)),
        );
        text_ui.spacing_mut().item_spacing.y = 3.;
        text_ui.add(
            egui::Label::new(
                RichText::new(&entry.title)
                    .font(bold_font(14.))
                    .color(theme.text),
            )
            .selectable(false)
            .sense(egui::Sense::hover())
            .truncate(),
        );
        text_ui.add(
            egui::Label::new(
                RichText::new(&entry.description)
                    .size(12.)
                    .color(theme.muted),
            )
            .selectable(false)
            .sense(egui::Sense::hover())
            .truncate(),
        );
        let favorite = favorites.iter().any(|e| e.id == entry.id);
        let star_rect = Rect::from_min_size(
            Pos2::new(
                rect.right() - if grid { 207. } else { 200. },
                rect.bottom() - 50.,
            ),
            Vec2::splat(36.),
        );
        let star = ui.interact(
            star_rect,
            ui.id().with(("favorite", &entry.id)),
            egui::Sense::click(),
        );
        super::glyph(
            ui,
            "star",
            star_rect.shrink(10.),
            if favorite { theme.accent } else { theme.muted },
        );
        if star.clicked() {
            if favorite {
                favorites.retain(|e| e.id != entry.id);
            } else {
                favorites.push(entry.clone());
            }
            if let Ok(value) = serde_json::to_string(favorites) {
                self.props.set(self.favorite_key(), value);
                self.autosave();
                if self.catalog.favorites {
                    self.search_mods(false);
                }
            }
        }
        let button_rect = Rect::from_min_size(
            Pos2::new(
                rect.right() - if grid { 166. } else { 154. },
                rect.bottom() - 51.,
            ),
            Vec2::new(154., 40.),
        );
        let installed = self
            .installed_mods
            .iter()
            .any(|m| m.name.eq_ignore_ascii_case(&entry.title));
        let install_response = ui.interact(
            button_rect,
            ui.id().with(("wide_install", &entry.id)),
            egui::Sense::click(),
        );
        ui.painter().rect_filled(
            button_rect,
            10.,
            if install_response.hovered() {
                theme.raised_hover
            } else {
                theme.selected
            },
        );
        super::glyph(
            ui,
            if installed {
                "circle-check"
            } else {
                "download"
            },
            Rect::from_min_size(button_rect.min + Vec2::new(23., 12.), Vec2::splat(16.)),
            theme.accent,
        );
        ui.painter().text(
            button_rect.center() + Vec2::new(10., 0.),
            egui::Align2::CENTER_CENTER,
            if installed {
                "Установлен"
            } else {
                "Установить"
            },
            FontId::proportional(13.),
            theme.accent,
        );
        let install = install_response.clicked();
        if (response.clicked() && !star.hovered()) || install {
            self.open_catalog_entry(idx, entry);
        }
    }

    pub(super) fn project_dialog(&mut self, ctx: &egui::Context, theme: &ResolvedTheme) {
        let Some(mut d) = self.catalog.detail.take() else {
            return;
        };
        if ctx.screen_rect().width() >= 800. {
            self.wide_project_dialog(ctx, theme, d);
            return;
        }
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

    fn wide_project_dialog(&mut self, ctx: &egui::Context, theme: &ResolvedTheme, mut d: Detail) {
        let m = d.project.clone();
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
        let screen = ctx.screen_rect();
        let w = (screen.width() * 0.42).clamp(340., 470.);
        let h = (screen.height() - 48.).max(260.);
        let mut favorites = self.favorites();
        let favorite = favorites.iter().any(|e| e.id == m.id);
        let drawer = Id::new(("wide_project", d.id));
        let opened = ctx.data_mut(|data| {
            *data.get_temp_mut_or_insert_with(drawer.with("opened"), Instant::now)
        });
        let progress = if self.reduce_motion {
            1.
        } else {
            (opened.elapsed().as_secs_f32() * editor::speed(ctx) / 0.34).min(1.)
        };
        let dx = (1. - progress).powi(4) * (w + 24.);
        if progress < 1. {
            ctx.request_repaint();
        }
        egui::Area::new(drawer)
            .constrain(false)
            .movable(false)
            .order(egui::Order::Foreground)
            .fixed_pos(Pos2::new(screen.right() - w - 24. + dx, screen.top() + 24.))
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(theme.surface)
                    .stroke(egui::Stroke::new(1_f32, theme.raised))
                    .rounding(14.)
                    .inner_margin(egui::Margin::same(18.))
                    .show(ui, |ui| {
                        ui.set_width(w - 36.);
                        ui.set_height(h - 36.);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("О проекте")
                                    .font(bold_font(18.))
                                    .color(theme.text),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let (r, _) =
                                    ui.allocate_exact_size(Vec2::splat(32.), egui::Sense::hover());
                                if desktop::action(ui, r, "x", "", theme, false, false)
                                    .on_hover_text("Закрыть")
                                    .clicked()
                                {
                                    close = true;
                                }
                            });
                        });
                        ui.add_space(8.);
                        egui::ScrollArea::vertical()
                            .id_salt("project_drawer_scroll")
                            .max_height((h - 140.).max(120.))
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                let cover_w = ui.available_width();
                                let (cover, _) = ui.allocate_exact_size(
                                    Vec2::new(cover_w, 155.),
                                    egui::Sense::hover(),
                                );
                                ui.painter().rect_filled(cover, 10., theme.raised);
                                if let Some(url) = m.gallery.get(d.image) {
                                    self.request_image(url, true);
                                    if let Some(Some(tex)) = self.icon_cache.get(url) {
                                        egui::Image::new(tex).rounding(10.).paint_at(ui, cover);
                                    } else {
                                        ui.painter().text(
                                            cover.center(),
                                            egui::Align2::CENTER_CENTER,
                                            "Загрузка изображения…",
                                            FontId::proportional(12.),
                                            theme.muted,
                                        );
                                    }
                                } else {
                                    super::glyph(
                                        ui,
                                        "package",
                                        Rect::from_center_size(
                                            cover.center() - Vec2::new(0., 12.),
                                            Vec2::splat(28.),
                                        ),
                                        theme.muted,
                                    );
                                    ui.painter().text(
                                        cover.center() + Vec2::new(0., 17.),
                                        egui::Align2::CENTER_CENTER,
                                        "Скриншотов пока нет",
                                        FontId::proportional(12.),
                                        theme.muted,
                                    );
                                }
                                if m.gallery.len() > 1 {
                                    ui.horizontal(|ui| {
                                        if ui.button("←").clicked() {
                                            d.image =
                                                (d.image + m.gallery.len() - 1) % m.gallery.len();
                                        }
                                        ui.label(format!("{} / {}", d.image + 1, m.gallery.len()));
                                        if ui.button("→").clicked() {
                                            d.image = (d.image + 1) % m.gallery.len();
                                        }
                                    });
                                }
                                ui.add_space(12.);
                                ui.horizontal(|ui| {
                                    let (icon, _) = ui.allocate_exact_size(
                                        Vec2::splat(54.),
                                        egui::Sense::hover(),
                                    );
                                    ui.painter().rect_filled(icon, 10., theme.raised);
                                    self.request_icon(&m.icon_url);
                                    if let Some(Some(tex)) = self.icon_cache.get(&m.icon_url) {
                                        egui::Image::new(tex).rounding(10.).paint_at(ui, icon);
                                    }
                                    ui.vertical(|ui| {
                                        ui.label(
                                            RichText::new(self.mod_kind.label())
                                                .size(11.)
                                                .color(theme.muted),
                                        );
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&m.title)
                                                    .font(bold_font(20.))
                                                    .color(theme.text),
                                            )
                                            .wrap(),
                                        );
                                    });
                                });
                                ui.add_space(7.);
                                ui.label(
                                    RichText::new(&m.description).size(13.).color(theme.muted),
                                );
                                ui.add_space(12.);
                                egui::Frame::none()
                                    .fill(theme.raised)
                                    .rounding(8.)
                                    .inner_margin(egui::Margin::same(12.))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.label(
                                            RichText::new(format!("Minecraft {}", self.mod_mc))
                                                .font(bold_font(13.))
                                                .color(theme.text),
                                        );
                                        ui.label(
                                            RichText::new("Версии проекта для выбранного клиента")
                                                .size(12.)
                                                .color(theme.muted),
                                        );
                                    });
                                ui.add_space(12.);
                                ui.label(
                                    RichText::new("Версия")
                                        .font(bold_font(15.))
                                        .color(theme.text),
                                );
                                ui.label(
                                    RichText::new(format!("Для Minecraft {}", self.mod_mc))
                                        .size(12.)
                                        .color(theme.muted),
                                );
                                match &d.versions {
                                    Some(Ok(list)) => {
                                        let label = d
                                            .choice
                                            .checked_sub(1)
                                            .and_then(|i| list.get(i))
                                            .map(|v| v.1.as_str())
                                            .unwrap_or("Автовыбор");
                                        egui::ComboBox::from_id_salt(("wide_versions", d.id))
                                            .width(ui.available_width() - 8.)
                                            .truncate()
                                            .selected_text(label)
                                            .show_ui(ui, |ui| {
                                                ui.selectable_value(&mut d.choice, 0, "Автовыбор");
                                                for (i, (_, label)) in list.iter().enumerate() {
                                                    ui.selectable_value(
                                                        &mut d.choice,
                                                        i + 1,
                                                        label,
                                                    );
                                                }
                                            });
                                    }
                                    Some(Err(e)) => {
                                        ui.add(egui::Label::new(e).wrap()).on_hover_text(e);
                                    }
                                    None => {
                                        ui.label("Получаю список версий…");
                                    }
                                }
                                ui.add_space(8.);
                                ui.label(
                                    RichText::new(format!(
                                        "{} · {} загрузок",
                                        m.author,
                                        format_downloads(m.downloads)
                                    ))
                                    .size(12.)
                                    .color(theme.muted),
                                );
                                if ui.link("Открыть на Modrinth ↗").clicked() {
                                    let kind = match self.mod_kind {
                                        ContentKind::Mod => "mod",
                                        ContentKind::Shader => "shader",
                                        ContentKind::ResourcePack => "resourcepack",
                                    };
                                    ctx.open_url(egui::OpenUrl::new_tab(format!(
                                        "https://modrinth.com/{kind}/{}",
                                        urlencoding::encode(&m.id)
                                    )));
                                }
                            });
                        ui.separator();
                        ui.horizontal(|ui| {
                            let (star, _) =
                                ui.allocate_exact_size(Vec2::splat(40.), egui::Sense::hover());
                            if desktop::action(ui, star, "star", "", theme, favorite, false)
                                .on_hover_text(if favorite {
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
                            install = primary_button(
                                ui,
                                self.mod_kind.install_button(),
                                !close && self.prep_tasks == 0,
                                (ui.available_width() - 2.).max(100.),
                                self.reduce_motion,
                                theme,
                            )
                            .clicked();
                        });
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
                        if ui.button("Точки восстановления…").clicked() {
                            self.open_snapshots();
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
            if matches!(batch,Batch::Updates(_)){ui.label("Обновления применяются по очереди с обязательными зависимостями. Весь набор можно вернуть через «Точки восстановления».");}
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
                                modrinth::apply_mod_update_batch_item(&plan, count == 0, |_| {})
                                    .await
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
                ui.label("Проверяй один и тот же сценарий в отдельной папке. После выхода лоадер разделит набор на группы и добавит нужные зависимости. Исходные моды и миры останутся на месте.");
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

fn wide_icon_button(
    ui: &mut egui::Ui,
    icon: &str,
    label: &str,
    size: Vec2,
    active: bool,
    theme: &ResolvedTheme,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let fill = if active {
        theme.selected
    } else if response.hovered() {
        theme.raised_hover
    } else {
        theme.raised
    };
    ui.painter().rect_filled(rect, 10., fill);
    let color = if active { theme.accent } else { theme.text };
    let text_width = ui
        .painter()
        .layout_no_wrap(label.to_string(), FontId::proportional(13.), color)
        .size()
        .x;
    let left = rect.center().x - (text_width + 24.) * 0.5;
    super::glyph(
        ui,
        icon,
        Rect::from_min_size(Pos2::new(left, rect.center().y - 8.), Vec2::splat(16.)),
        color,
    );
    ui.painter().text(
        Pos2::new(left + 24., rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        FontId::proportional(13.),
        color,
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}
