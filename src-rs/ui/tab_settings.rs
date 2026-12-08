//! The «Настройки» tab.

use super::*;

impl CollectiveApp {
    pub(super) fn render_settings_tab(&mut self, ui: &mut egui::Ui, theme: &ResolvedTheme) {
        ui.spacing_mut().item_spacing.y = 8.0;
        let avail_w = ui.available_width();

        ui.label(
            RichText::new(if self.selected_profile.is_empty() {
                "Параметры запуска".into()
            } else {
                format!("Параметры профиля «{}»", self.selected_profile)
            })
            .color(theme.text)
            .font(bold_font(16.0)),
        );
        let scroll_h = (ui.available_height() - 64.0).max(38.0);
        egui::ScrollArea::vertical()
            .max_height(scroll_h)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                let label_w = 72.0_f32;
                let gap = LAYOUT_GAP;
                let browse_w = ROW_H;
                let scroll_pad = 14.0_f32;
                // Every control fills the same column; only «Путь» makes room for «…».
                let mid_w = (avail_w - label_w - gap - scroll_pad).max(112.0);
                let path_w = (mid_w - browse_w - gap).max(80.0);

                let fixed_label = |ui: &mut egui::Ui, text: &str, h: f32, color: Color32| {
                    let (r, _) =
                        ui.allocate_exact_size(Vec2::new(label_w, h), egui::Sense::hover());
                    paint_combo_label(ui, r, text, color);
                };

                // Row 0: Ник
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    fixed_label(ui, "Ник", ROW_H, theme.muted);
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
                    fixed_label(ui, "Java", ROW_H, theme.muted);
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
                        ROW_H,
                        self.reduce_motion,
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
                    fixed_label(ui, "Путь", ROW_H, col);
                    let mut jp = self.java_path.clone();
                    self.typing_text_edit(
                        ui,
                        TextFieldOpts {
                            id: "java_path",
                            hint: "Путь к java",
                            enabled: self.java_mode_custom,
                            width: path_w,
                        },
                        &mut jp,
                        theme,
                    );
                    self.java_path = jp;
                    if tonal_button(
                        ui,
                        "…",
                        self.java_mode_custom,
                        Vec2::new(browse_w, ROW_H),
                        self.reduce_motion,
                        theme,
                    )
                    .clicked()
                    {
                        let tx = self.tx.clone();
                        self.rt.spawn(async move {
                            if let Some(f) = rfd::AsyncFileDialog::new()
                                .set_title("Выбрать Java")
                                .pick_file()
                                .await
                            {
                                tx.send(UiEvent::PickedJava(f.path().to_path_buf()));
                            }
                        });
                    }
                });

                // Row 3: Память (RAM)
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    fixed_label(ui, "Память", ROW_H, theme.muted);
                    let ram_label = format!("{:.1} ГБ", self.ram_mb as f32 / 1024.0);
                    let slider_w = (mid_w - 56.0).max(90.0);
                    ui.allocate_ui(Vec2::new(slider_w, ROW_H), |ui| {
                        ui.style_mut().visuals.widgets.inactive.bg_fill = theme.raised;
                        ui.style_mut().visuals.widgets.hovered.bg_fill = theme.selected;
                        ui.style_mut().visuals.widgets.active.bg_fill = theme.accent;
                        // egui sizes sliders from the style, not from add_sized.
                        ui.spacing_mut().slider_width = slider_w;
                        let slider = egui::Slider::new(&mut self.ram_mb, 1024..=self.max_ram_mb)
                            .step_by(512.0)
                            .show_value(false);
                        ui.add_sized([slider_w, 24.0], slider);
                    });
                    let ram_high = self.system_ram_mb > 0
                        && u64::from(self.ram_mb) * 4 > u64::from(self.system_ram_mb) * 3;
                    let ram_color = if ram_high {
                        Color32::from_rgb(0xff, 0xb4, 0x50)
                    } else {
                        theme.text
                    };
                    let label = ui.label(RichText::new(ram_label).color(ram_color).size(12.0));
                    if ram_high {
                        label.on_hover_text(
                            "Больше 75% оперативной памяти системы: возможны подвисания и своп",
                        );
                    }
                });

                // Row 4: Тема
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    fixed_label(ui, "Тема", ROW_H, theme.muted);
                    let names = theme_names();
                    let prev_theme = self.theme_name.clone();
                    if md_combo_h(
                        ui,
                        "theme_select",
                        &mut self.theme_name,
                        &names,
                        mid_w,
                        ROW_H,
                        self.reduce_motion,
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
                            fixed_label(ui, label, ROW_H, theme.muted);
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
                    fixed_label(ui, "Сборщик", ROW_H, theme.muted);
                    md_combo_h(
                        ui,
                        "jvm_gc",
                        &mut self.gc_preset,
                        &["Авто", "G1GC", "ZGC"],
                        mid_w,
                        ROW_H,
                        self.reduce_motion,
                        theme,
                    );
                });

                // Extra JVM flags
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    fixed_label(ui, "JVM флаги", ROW_H, theme.muted);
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
                    fixed_label(ui, "Окно игры", ROW_H, theme.muted);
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
