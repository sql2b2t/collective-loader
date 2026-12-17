//! The «Mods» tab: Modrinth catalog and installed content.

use super::*;

impl CollectiveApp {
    pub(super) fn render_mods_tab(&mut self, ui: &mut egui::Ui, theme: &ResolvedTheme) {
        if ui.available_width() >= 740.0 && self.mods_subtab == ModsSubTab::Catalog {
            self.render_wide_catalog(ui, theme);
            return;
        }
        self.project_dialog(ui.ctx(), theme);
        let wide = ui.available_width() >= 740.0;
        if wide {
            self.wide_mods_header(ui, theme);
        }
        let compact = ui.available_height() < 245.0;
        ui.spacing_mut().item_spacing.y = if compact { 5.0 } else { LAYOUT_GAP };
        let avail_w = ui.available_width();
        // Left column = everything but the shared right-hand button column.
        let main_w = avail_w - SIDE_BUTTON_W - LAYOUT_GAP;
        let half_w = ((main_w - LAYOUT_GAP) * 0.5).max(80.0);

        if !wide {
            // Sub-navigation: Каталог / Установленные + Папка
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = LAYOUT_GAP;
                let sub_w = half_w;
                for (sub, label) in [
                    (ModsSubTab::Catalog, "Каталог"),
                    (ModsSubTab::Installed, "Установленные"),
                ] {
                    let active = self.mods_subtab == sub;
                    let (rect, resp) =
                        ui.allocate_exact_size(Vec2::new(sub_w, SUBTAB_H), egui::Sense::click());
                    let dur = if self.reduce_motion {
                        0.0
                    } else {
                        0.14 / editor::speed(ui.ctx())
                    };
                    let hover_t = ui.ctx().animate_bool_with_time(
                        resp.id.with("sub_hover"),
                        !active && resp.hovered(),
                        dur,
                    );
                    let selected = motion::glide(
                        ui.ctx(),
                        resp.id.with("selected"),
                        active as u8 as f32,
                        24.,
                        self.reduce_motion,
                    );
                    let base = lerp_color(theme.raised_disabled, theme.raised, hover_t);
                    let fill = lerp_color(base, theme.selected, selected);
                    ui.painter()
                        .rect_filled(rect, Rounding::same(SUBTAB_H * 0.5), fill);
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        label,
                        FontId::proportional(12.0),
                        lerp_color(theme.muted, theme.text, selected),
                    );
                    if resp
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                        && self.mods_subtab != sub
                    {
                        self.mods_subtab = sub;
                        if sub == ModsSubTab::Installed {
                            self.mods_status = "Обновление списка…".to_string();
                            self.refresh_installed_mods();
                        } else {
                            self.refresh_catalog();
                        }
                    }
                }

                if tonal_button(
                    ui,
                    "Папка",
                    true,
                    Vec2::new(SIDE_BUTTON_W, SUBTAB_H),
                    self.reduce_motion,
                    theme,
                )
                .clicked()
                {
                    let target_dir = self
                        .mods_root_dir()
                        .join(&self.mod_mc)
                        .join(self.mod_kind.folder_name());
                    self.tx.open_external(target_dir, true);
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
            let mut selected_mc = self.mod_mc.clone();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = LAYOUT_GAP;
                if self.prep_tasks > 0 {
                    ui.disable();
                }
                // Version sits under «Каталог», type spans «Установленные» + «Папка».
                let ver_w = half_w;
                let kind_w = (avail_w - ver_w - LAYOUT_GAP).max(110.0);
                if md_combo_h(
                    ui,
                    "mod_mc_version",
                    &mut selected_mc,
                    &versions,
                    ver_w,
                    ROW_H,
                    self.reduce_motion,
                    theme,
                ) {
                    self.change_minecraft_version(selected_mc.clone());
                    filter_changed = true;
                }
                if md_combo_h(
                    ui,
                    "mod_content_kind",
                    &mut kind_str,
                    &kinds,
                    kind_w,
                    ROW_H,
                    self.reduce_motion,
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
                    self.mods_status = "Обновление списка…".to_string();
                    self.refresh_installed_mods();
                }
            }
        }
        if !wide && !self.selected_profile.is_empty() {
            ui.label(
                RichText::new(format!("Профиль «{}»", self.selected_profile)).color(theme.muted),
            );
        }
        if self.mods_subtab == ModsSubTab::Installed {
            self.installed_toolbar(ui);
            if wide {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Режим просмотра")
                            .size(12.)
                            .color(theme.muted),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let mut grid = ui.ctx().data_mut(|d| {
                            d.get_temp::<bool>(Id::new("wide_installed_grid"))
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
                                ui.ctx().data_mut(|d| {
                                    d.insert_temp(Id::new("wide_installed_grid"), grid)
                                });
                            }
                        }
                    });
                });
            }
            let grid = wide
                && ui.ctx().data_mut(|d| {
                    d.get_temp::<bool>(Id::new("wide_installed_grid"))
                        .unwrap_or(false)
                });
            let list_h = (ui.available_height() - 48.0).max(30.0);
            let mut action_toggle: Option<InstalledMod> = None;
            let mut action_delete: Option<InstalledMod> = None;
            let mut action_update: Option<InstalledMod> = None;

            egui::Frame::none()
                .fill(if wide {
                    Color32::TRANSPARENT
                } else {
                    theme.mod_list_bg
                })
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
                        let q = self.catalog.local_query.trim().to_lowercase();
                        let list: Vec<_> = self
                            .installed_mods
                            .iter()
                            .enumerate()
                            .filter_map(|(index, it)| {
                                (q.is_empty()
                                    || format!("{} {} {}", it.name, it.filename, it.version)
                                        .to_lowercase()
                                        .contains(&q))
                                .then_some(index)
                            })
                            .collect();
                        if list.is_empty() {
                            ui.label("Нет совпадений");
                        }
                        // The fixed row height keeps the scroll position independent of
                        // how many cards were drawn above the viewport.
                        const HEIGHT: f32 = 56.;
                        const GAP: f32 = 8.;
                        let columns = if grid { 2 } else { 1 };
                        ui.spacing_mut().item_spacing.y = 5.;
                        egui::ScrollArea::vertical()
                            .max_height(list_h - 8.0)
                            .min_scrolled_height(if compact { 0.0 } else { 64.0 })
                            .auto_shrink([false, false])
                            .show_rows(ui, HEIGHT, list.len().div_ceil(columns), |ui, rows| {
                                let width = (ui.available_width() - 10.).max(180.);
                                let row_w = if grid { (width - GAP) / 2. } else { width };
                                for row in rows {
                                    let (bounds, _) = ui.allocate_exact_size(
                                        Vec2::new(width, HEIGHT),
                                        egui::Sense::hover(),
                                    );
                                    for col in 0..columns {
                                        let Some(&index) = list.get(row * columns + col) else {
                                            break;
                                        };
                                        let item = self.installed_mods[index].clone();
                                        let icon_key = self.request_local_icon(&item);
                                        let card = Rect::from_min_size(
                                            bounds.min + Vec2::new(col as f32 * (row_w + GAP), 0.),
                                            Vec2::new(row_w, HEIGHT),
                                        );
                                        ui.painter().rect_filled(card, 8., theme.surface);
                                        let mut child = ui.new_child(
                                            egui::UiBuilder::new()
                                                .id_salt(("installed", &item.path))
                                                .max_rect(card.shrink(8.))
                                                .layout(Layout::left_to_right(Align::Center)),
                                        );
                                        let ui = &mut child;
                                        ui.spacing_mut().item_spacing.x = GAP;
                                        let (icon_rect, _) = ui.allocate_exact_size(
                                            Vec2::new(40.0, 40.0),
                                            egui::Sense::hover(),
                                        );
                                        ui.painter().rect_filled(
                                            icon_rect,
                                            Rounding::same(10.0),
                                            theme.mod_icon_bg,
                                        );
                                        if let Some(Some(tex)) = self.icon_cache.get(&icon_key) {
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

                                        let controls_w = if item.managed {
                                            64.
                                        } else if self.mod_kind == ContentKind::Mod {
                                            28. + 48. + 28. + GAP * 2.
                                        } else {
                                            48. + 28. + GAP
                                        };
                                        let info_w =
                                            (ui.available_width() - controls_w - GAP).max(38.);
                                        ui.allocate_ui_with_layout(
                                            Vec2::new(info_w, 40.),
                                            Layout::top_down(Align::Min),
                                            |ui| {
                                                ui.set_width(info_w);
                                                ui.add_space(3.);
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
                                                    format!("{} · {}", item.version, item.filename)
                                                };
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(format!(
                                                            "{} · {sub}",
                                                            modrinth::file_size(item.bytes)
                                                        ))
                                                        .color(theme.muted)
                                                        .size(10.5),
                                                    )
                                                    .truncate(),
                                                );
                                            },
                                        );

                                        if item.managed {
                                            ui.label(
                                                RichText::new("Встроен")
                                                    .color(theme.accent)
                                                    .size(11.0),
                                            );
                                        } else {
                                            let known_update =
                                                self.available_updates.get(&item.path);
                                            if self.mod_kind == ContentKind::Mod {
                                                let (label, hint) = match known_update {
                                                    Some(update) => (
                                                        "⬆",
                                                        format!(
                                                            "Доступно обновление: {} → {}",
                                                            update.current_version,
                                                            update.available_version
                                                        ),
                                                    ),
                                                    None => (
                                                        "↻",
                                                        "Проверить обновление на Modrinth"
                                                            .to_string(),
                                                    ),
                                                };
                                                if tonal_button(
                                                    ui,
                                                    label,
                                                    self.prep_tasks == 0,
                                                    Vec2::new(28.0, 28.0),
                                                    self.reduce_motion,
                                                    theme,
                                                )
                                                .on_hover_text(hint)
                                                .clicked()
                                                {
                                                    action_update = Some(item.clone());
                                                }
                                            }

                                            let toggle_lbl =
                                                if item.enabled { "Вкл" } else { "Выкл" };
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
                                    }
                                }
                            });
                    }
                });

            if let Some(item) = action_update {
                match self.available_updates.get(&item.path) {
                    Some(update) => self.check_mod_update(item, Some(update.clone())),
                    None => self.check_mod_update(item, None),
                }
            }

            if let Some((item, delete)) = action_toggle
                .map(|item| (item, false))
                .or_else(|| action_delete.map(|item| (item, true)))
            {
                let root = self.mods_root_dir();
                let shared_root = self.install_root();
                let tx = self.tx.clone();
                self.prep_tasks += 1;
                self.mods_status = format!("Изменение: {}…", item.name);
                let profile = if self.selected_profile.is_empty() {
                    DEFAULT_PROFILE.to_string()
                } else {
                    self.selected_profile.clone()
                };
                let mc = self.mod_mc.clone();
                let kind = self.mod_kind;
                self.rt.spawn_blocking(move || {
                    // A panic must still produce an event, otherwise `prep_tasks` never returns
                    // to zero and every action button stays disabled until restart.
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        if delete {
                            if rfd::MessageDialog::new()
                                .set_title("Удалить файл из профиля?")
                                .set_description(format!(
                                    "Профиль «{profile}» · Minecraft {mc}\n{}\n{}",
                                    item.filename,
                                    if kind == ContentKind::Mod && crate::snapshots::excluded_mod(&item.filename, &item.path) {
                                        "Этот файл нельзя включить в точку восстановления. Он будет перемещён в removed-mods в папке версии. Вернуть его можно вручную."
                                    } else if kind == ContentKind::Mod {
                                        "Перед удалением будет создана точка восстановления."
                                    } else {
                                        "Удаление нельзя отменить."
                                    }
                                ))
                                .set_level(rfd::MessageLevel::Warning)
                                .set_buttons(rfd::MessageButtons::YesNo)
                                .show()
                                != rfd::MessageDialogResult::Yes
                            {
                                return Ok("Удаление отменено".into());
                            }
                            modrinth::delete_installed_mod_with_shared(&root, &shared_root, &item)
                                .map(|backup| match backup {
                                    Some(path) => format!("Файл перемещён в {}", path.display()),
                                    None => format!("Удалён: {}", item.name),
                                })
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

            ui.horizontal(|ui| {
                if ui.button("Обновить список").clicked() {
                    self.mods_status = "Обновление списка…".into();
                    self.refresh_installed_mods();
                }
                if self.mod_kind == ContentKind::Mod
                    && ui
                        .add_enabled(self.prep_tasks == 0, egui::Button::new("Проверить моды"))
                        .clicked()
                {
                    self.inspect_mods();
                }
            });
            return;
        }

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = LAYOUT_GAP;
            let field_w = main_w;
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
                    Vec2::new(SIDE_BUTTON_W, ROW_H),
                    self.reduce_motion,
                    theme,
                )
                .clicked()
            {
                self.search_mods(false);
            }
        });

        self.catalog_toolbar(ui);
        let list_h = (ui.available_height() - 9.).max(40.);
        egui::Frame::none()
            .fill(theme.mod_list_bg)
            .rounding(Rounding::same(12.0))
            .inner_margin(egui::Margin::same(4.0))
            .show(ui, |ui| {
                ui.set_min_height(list_h);
                ui.set_max_height(list_h);
                if self.mod_results.is_empty() {
                    ui.centered_and_justified(|ui| {
                        if self.mod_more_enabled && ui.button("Ещё").clicked() {
                            self.search_mods(true);
                            return;
                        }
                        ui.label(
                            RichText::new(if self.catalog.loading {
                                "Поиск…"
                            } else if self.catalog.favorites {
                                "Здесь появятся избранные проекты"
                            } else {
                                "Нет результатов — попробуй другой запрос"
                            })
                            .color(theme.muted)
                            .size(12.0),
                        );
                    });
                } else {
                    egui::ScrollArea::vertical()
                        .max_height(list_h - 8.0)
                        .min_scrolled_height(if compact { 0.0 } else { 64.0 })
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            for idx in 0..self.mod_results.len() {
                                self.catalog_row(ui, idx, theme);
                            }
                            if self.mod_more_enabled
                                && ui
                                    .add_sized(
                                        [ui.available_width(), 32.],
                                        egui::Button::new("Показать ещё"),
                                    )
                                    .clicked()
                            {
                                self.search_mods(true);
                            }
                            if self.catalog.loading {
                                ui.spinner();
                            }
                        });
                }
            });
    }
}
