//! The «Установка» tab.

use super::*;

impl CollectiveApp {
    pub(super) fn render_install_tab(&mut self, ui: &mut egui::Ui, theme: &ResolvedTheme) {
        let gap = if ui.ctx().screen_rect().height() < 530.0 && ui.available_height() < 238.0 {
            5.0
        } else {
            LAYOUT_GAP
        };
        let field_height = ROW_H;
        let action_height = ROW_H;
        let launch_height = PRIMARY_H;
        let side_width = SIDE_BUTTON_W;
        let version_width = 84.0;
        ui.spacing_mut().item_spacing = Vec2::new(gap, gap);
        let width = ui.available_width();
        let main_width = width - side_width - gap;

        ui.horizontal(|ui| {
            ui.label(RichText::new("Версия и профиль").color(theme.muted).size(12.0));
            let (summary, hint, color) = if self.install_dir.trim().is_empty() {
                ("Укажите папку", "Выберите папку установки для профиля.", theme.muted)
            } else if !self.profile_installed {
                ("Нужна установка", "Файл collective client пока отсутствует в этом профиле.", theme.muted)
            } else if self.client_update.is_some() {
                ("Есть обновление", "Доступна новая версия collective client.", theme.accent)
            } else {
                ("Клиент установлен", "Файл collective client есть в профиле. Java и игровые файлы проверяются при запуске.", theme.accent)
            };
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add(egui::Label::new(RichText::new(summary).color(color).size(11.0)).truncate())
                    .on_hover_text(hint);
            });
        });
        ui.horizontal(|ui| {
            // While a launch is being prepared the status/Play label describe that
            // selection; switching version or profile mid-way would be misleading.
            if self.prep_tasks > 0 {
                ui.disable();
            }
            let versions: Vec<&str> = TARGETS.iter().map(|t| t.mc).collect();
            let mut selected = self.selected_mc.clone();
            if md_combo_h(
                ui,
                "mc_version",
                &mut selected,
                &versions,
                version_width,
                field_height,
                self.reduce_motion,
                theme,
            ) {
                self.change_minecraft_version(selected);
            }
            let mut options = vec![DEFAULT_PROFILE];
            options.extend(self.profiles.iter().map(String::as_str));
            let mut profile = if self.selected_profile.is_empty() {
                DEFAULT_PROFILE.to_string()
            } else {
                self.selected_profile.clone()
            };
            if md_combo_h(
                ui,
                "launch_profile",
                &mut profile,
                &options,
                main_width - version_width - gap,
                field_height,
                self.reduce_motion,
                theme,
            ) {
                let profile = if profile == DEFAULT_PROFILE {
                    String::new()
                } else {
                    profile
                };
                self.select_profile(profile);
            }
            ui.menu_button("Профиль", |ui| {
                ui.add_enabled_ui(self.prep_tasks == 0, |ui| {
                    if ui.button("Новый профиль").clicked() {
                        self.new_profile = Some(String::new());
                        ui.close_menu();
                    }
                    for (label, action) in [
                        ("Клонировать профиль", ProfileTransfer::Clone),
                        ("Экспортировать профиль", ProfileTransfer::Export),
                    ] {
                        if ui.button(label).clicked() {
                            self.profile_transfer = Some(ProfileTransferDialog {
                                action,
                                name: String::new(),
                                include_worlds: false,
                            });
                            ui.close_menu();
                        }
                    }
                    if ui.button("Импортировать профиль").clicked() {
                        self.pick_profile_archive();
                        ui.close_menu();
                    }
                    if ui.button("Проверить и восстановить").clicked() {
                        self.start_install(true);
                        ui.close_menu();
                    }
                    if ui
                        .button("Запустить без пользовательских модов")
                        .on_hover_text("Отдельный каталог без миров и настроек профиля")
                        .clicked()
                    {
                        self.start_game(false, true);
                        ui.close_menu();
                    }
                    ui.checkbox(&mut self.offline_launch, "Офлайн-запуск");
                });
            });
        });

        ui.add_space(4.0);
        ui.label(
            RichText::new("Папка установки")
                .color(theme.muted)
                .size(12.0),
        );
        let previous_install_dir = self.install_dir.clone();
        let mut commit_install_dir = false;
        ui.horizontal(|ui| {
            let mut dir_val = self.install_dir.clone();
            let dir_field = self.typing_text_edit(
                ui,
                TextFieldOpts {
                    id: "install_dir",
                    hint: "Путь",
                    enabled: self.prep_tasks == 0,
                    width: main_width,
                },
                &mut dir_val,
                theme,
            );
            self.install_dir = dir_val;
            if dir_field.lost_focus() {
                commit_install_dir = true;
            }

            if tonal_button(
                ui,
                "Обзор",
                self.prep_tasks == 0,
                Vec2::new(side_width, field_height),
                self.reduce_motion,
                theme,
            )
            .clicked()
            {
                let tx = self.tx.clone();
                self.rt.spawn(async move {
                    if let Some(folder) = rfd::AsyncFileDialog::new()
                        .set_title("Каталог установки")
                        .pick_folder()
                        .await
                    {
                        tx.send(UiEvent::PickedInstallDir(folder.path().to_path_buf()));
                    }
                });
            }
        });

        // Re-reading profiles touches the disk: do it when editing finishes, not per keystroke.
        if self.install_dir != previous_install_dir {
            self.install_dir_dirty = true;
        }
        if commit_install_dir {
            self.commit_directory();
        }

        let show_client_actions = !launcher::client_override_enabled();
        let footer_height = if show_client_actions {
            action_height + gap + launch_height
        } else {
            launch_height
        };
        ui.add_space((ui.available_height() - footer_height).max(0.0));

        if show_client_actions {
            ui.horizontal(|ui| {
                let idle = self.prep_tasks == 0;
                let update_width = if self.client_can_rollback {
                    main_width
                } else {
                    width
                };
                let update_size = Vec2::new(update_width, action_height);
                if let Some(tag) = self.client_update.as_deref() {
                    if tonal_button(
                        ui,
                        "Обновить клиент",
                        idle,
                        update_size,
                        self.reduce_motion,
                        theme,
                    )
                    .on_hover_text(format!("Доступна версия {tag}"))
                    .clicked()
                    {
                        self.change_client(false);
                    }
                } else {
                    let text = if self.client_check_pending {
                        "Проверяю обновления…"
                    } else {
                        "Проверить обновления"
                    };
                    if tonal_button(
                        ui,
                        text,
                        idle && !self.client_check_pending,
                        update_size,
                        self.reduce_motion,
                        theme,
                    )
                    .clicked()
                    {
                        self.check_client_update(true);
                    }
                }
                if self.client_can_rollback
                    && tonal_button(
                        ui,
                        "Откат",
                        idle,
                        Vec2::new(side_width, action_height),
                        self.reduce_motion,
                        theme,
                    )
                    .on_hover_text("Вернуть предыдущую версию Collective")
                    .clicked()
                {
                    self.change_client(true);
                }
            });
        }

        let directory_selected = !self.install_dir.trim().is_empty();
        let launch_label = if let Some(stage) = self.launch_stage {
            stage.label()
        } else if self.offline_launch {
            "Играть офлайн"
        } else if self.profile_installed {
            "Играть"
        } else if main_width < 175.0 {
            "Установить и играть"
        } else {
            "Установить и запустить"
        };
        ui.horizontal(|ui| {
            let launch = primary_button(
                ui,
                launch_label,
                self.prep_tasks == 0 && directory_selected,
                main_width,
                self.reduce_motion,
                theme,
            );
            let launch = if directory_selected {
                launch
            } else {
                launch.on_hover_text("Укажите папку установки.")
            };
            if launch.clicked() {
                self.start_install(false);
            }
            if let Some(preparation) = &self.preparation {
                if tonal_button(
                    ui,
                    "Отмена",
                    preparation.cancellable(),
                    Vec2::new(side_width, launch_height),
                    self.reduce_motion,
                    theme,
                )
                .clicked()
                    && preparation.cancel()
                {
                    self.status = "Отменяем подготовку…".into();
                }
                return;
            }
            if tonal_button(
                ui,
                "Журнал",
                true,
                Vec2::new(side_width, launch_height),
                self.reduce_motion,
                theme,
            )
            .clicked()
            {
                let game_dir = self.mods_root_dir().join(&self.selected_mc);
                self.log_path = Some(launcher::latest_game_log(&game_dir));
                self.refresh_game_log();
            }
        });
    }
}
