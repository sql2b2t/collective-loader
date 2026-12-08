//! The «Mods» tab: Modrinth catalog and installed content.

use super::*;

impl CollectiveApp {
    pub(super) fn render_mods_tab(&mut self, ui: &mut egui::Ui, theme: &ResolvedTheme) {
        let compact = ui.available_height() < 245.0;
        ui.spacing_mut().item_spacing.y = if compact { 5.0 } else { LAYOUT_GAP };
        let avail_w = ui.available_width();
        // Left column = everything but the shared right-hand button column.
        let main_w = avail_w - SIDE_BUTTON_W - LAYOUT_GAP;
        let half_w = ((main_w - LAYOUT_GAP) * 0.5).max(80.0);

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
                ui.painter()
                    .rect_filled(rect, Rounding::same(SUBTAB_H * 0.5), fill);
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
                        self.mods_status = "Обновление списка…".to_string();
                        self.refresh_installed_mods();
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
        let mut selected_mc = self.mod_mc.clone();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = LAYOUT_GAP;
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

        if !self.selected_profile.is_empty() {
            ui.label(
                RichText::new(format!("Профиль «{}»", self.selected_profile)).color(theme.muted),
            );
        }
        if self.mods_subtab == ModsSubTab::Installed {
            let list_h = if compact {
                (ui.available_height() - 58.0).max(30.0)
            } else {
                (ui.available_height() - 48.0).max(120.0)
            };
            let mut action_toggle: Option<InstalledMod> = None;
            let mut action_delete: Option<InstalledMod> = None;
            let mut action_update: Option<InstalledMod> = None;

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
                            .min_scrolled_height(if compact { 0.0 } else { 64.0 })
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

            if let Some(item) = action_update {
                match self.available_updates.get(&item.path) {
                    Some(update) => self.mod_update = Some(Box::new(update.clone())),
                    None => self.check_mod_update(item),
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
                self.rt.spawn_blocking(move || {
                    // A panic must still produce an event, otherwise `prep_tasks` never returns
                    // to zero and every action button stays disabled until restart.
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        if delete {
                            modrinth::delete_installed_mod_with_shared(&root, &shared_root, &item)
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
                Vec2::new(avail_w, ROW_H),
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

        let list_h = if compact {
            (ui.available_height() - 64.0).max(28.0)
        } else {
            (ui.available_height() - 53.0).max(48.0)
        };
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
                        .min_scrolled_height(if compact { 0.0 } else { 64.0 })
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
            ui.spacing_mut().item_spacing.x = LAYOUT_GAP;
            let can_install = self.selected_mod_idx.is_some() && self.prep_tasks == 0;
            let install_w = main_w;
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
                Vec2::new(SIDE_BUTTON_W, PRIMARY_H),
                self.reduce_motion,
                theme,
            )
            .clicked()
            {
                self.search_mods(true);
            }
        });
    }
}
