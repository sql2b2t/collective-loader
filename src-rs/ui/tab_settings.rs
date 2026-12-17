//! The «Настройки» tab.

use super::*;

impl CollectiveApp {
    pub(super) fn render_settings_tab(&mut self, ui: &mut egui::Ui, theme: &ResolvedTheme) {
        let narrow = ui.available_width() < 740.;
        let id = egui::Id::new("settings_page");
        let mut page = ui.data_mut(|d| d.get_temp::<usize>(id).unwrap_or(0));
        let width = ui.available_width();
        let (header, _) = ui.allocate_exact_size(Vec2::new(width, 44.0), egui::Sense::hover());
        ui.painter().text(
            header.left_center(),
            egui::Align2::LEFT_CENTER,
            "Настройки",
            bold_font(26.0),
            theme.text,
        );
        let segment = if narrow {
            ui.allocate_exact_size(Vec2::new(width, 42.), egui::Sense::hover())
                .0
        } else {
            egui::Rect::from_center_size(header.center(), Vec2::new(256.0, 42.0))
        };
        let sw = (segment.width() - 8.) / 2.;
        ui.painter().rect_filled(segment, 10.0, theme.raised);
        let segment_position = motion::glide(
            ui.ctx(),
            id.with("offset"),
            page as f32,
            27.,
            self.reduce_motion,
        );
        ui.painter().rect_filled(
            Rect::from_min_size(
                segment.min + Vec2::new(4. + sw * segment_position, 4.),
                Vec2::new(sw, 34.),
            ),
            8.,
            theme.selected,
        );
        for (i, title) in ["Запуск", "Оформление"].iter().enumerate() {
            let rect = egui::Rect::from_min_size(
                segment.min + Vec2::new(4.0 + i as f32 * sw, 4.0),
                Vec2::new(sw, 34.0),
            );
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                *title,
                egui::FontId::proportional(13.0),
                if page == i { theme.accent } else { theme.muted },
            );
            if ui
                .interact(rect, id.with(i), egui::Sense::click())
                .clicked()
            {
                page = i;
            }
        }
        let save = egui::Rect::from_min_size(
            egui::pos2(header.right() - 134.0, header.top() + 1.0),
            Vec2::new(134.0, 42.0),
        );
        let response = ui.interact(save, id.with("save"), egui::Sense::click());
        ui.painter().rect_filled(
            save,
            10.0,
            if response.hovered() {
                theme.accent_hover
            } else {
                theme.accent
            },
        );
        super::glyph(
            ui,
            "circle-check",
            egui::Rect::from_center_size(
                egui::pos2(save.left() + 23.0, save.center().y),
                Vec2::splat(16.0),
            ),
            theme.on_accent,
        );
        ui.painter().text(
            egui::pos2(save.left() + 41.0, save.center().y),
            egui::Align2::LEFT_CENTER,
            "Сохранить",
            bold_font(13.0),
            theme.on_accent,
        );
        if response.clicked() {
            self.save_settings();
        }
        ui.data_mut(|d| d.insert_temp(id, page));
        ui.add_space(if narrow { 8. } else { 24. });
        egui::ScrollArea::vertical()
            .id_salt(("preferences", page, narrow))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if narrow {
                    if page == 0 {
                        self.settings_launch_left(ui, theme);
                        ui.add_space(16.);
                        self.settings_launch_right(ui, theme);
                    } else {
                        self.settings_visual_left(ui, theme);
                        ui.add_space(16.);
                        self.settings_visual_right(ui, theme);
                    }
                    return;
                }
                ui.spacing_mut().item_spacing.x = 36.0;
                ui.columns(2, |cols| {
                    for col in &mut *cols {
                        col.spacing_mut().item_spacing.x = 8.;
                    }
                    if page == 0 {
                        self.settings_launch_left(&mut cols[0], theme);
                        self.settings_launch_right(&mut cols[1], theme);
                    } else {
                        self.settings_visual_left(&mut cols[0], theme);
                        self.settings_visual_right(&mut cols[1], theme);
                    }
                });
            });
    }

    fn settings_launch_left(&mut self, ui: &mut egui::Ui, theme: &ResolvedTheme) {
        settings_heading(
            ui,
            &format!(
                "Профиль · {}",
                if self.selected_profile.is_empty() {
                    "Основной"
                } else {
                    &self.selected_profile
                }
            ),
            theme,
        );
        let w = (ui.available_width() * 0.56).max(120.0);
        settings_row(ui, "Ник", theme, |ui| {
            self.account_button(ui, w, ROW_H);
        });
        ui.add_space(8.0);
        let (account_rect, account_response) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 70.0), egui::Sense::click());
        let icon =
            egui::Rect::from_min_size(account_rect.min + Vec2::new(14.0, 10.0), Vec2::splat(16.0));
        super::glyph(ui, "user-round", icon, theme.text);
        ui.painter().text(
            account_rect.min + Vec2::new(40.0, 18.0),
            egui::Align2::LEFT_CENTER,
            "Управлять аккаунтами",
            bold_font(13.0),
            theme.text,
        );
        ui.painter().text(
            account_rect.min + Vec2::new(0.0, 52.0),
            egui::Align2::LEFT_CENTER,
            self.accounts.list.current().provider(),
            egui::FontId::proportional(12.0),
            theme.muted,
        );
        if account_response.clicked() {
            self.accounts.open = true;
        }

        settings_row(ui, "Java", theme, |ui| {
            let mut mode = if self.java_mode_custom {
                "Своя Java"
            } else {
                "Автопоиск"
            }
            .to_owned();
            if md_combo_h(
                ui,
                "wide_java",
                &mut mode,
                &["Автопоиск", "Своя Java"],
                w,
                ROW_H,
                self.reduce_motion,
                theme,
            ) {
                self.java_mode_custom = mode == "Своя Java";
            }
        });
        if self.java_mode_custom {
            settings_row(ui, "Путь к Java", theme, |ui| {
                let mut path = self.java_path.clone();
                self.typing_text_edit(
                    ui,
                    TextFieldOpts {
                        id: "wide_java_path",
                        hint: "Путь к java",
                        enabled: true,
                        width: w - ROW_H - 8.0,
                    },
                    &mut path,
                    theme,
                );
                self.java_path = path;
                if tonal_button(
                    ui,
                    "…",
                    true,
                    Vec2::new(ROW_H, ROW_H),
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
        }
        if self.gc_preset.is_empty() {
            self.gc_preset = "Авто".to_owned();
        }
        settings_row(ui, "Сборщик", theme, |ui| {
            md_combo_h(
                ui,
                "wide_gc",
                &mut self.gc_preset,
                &["Авто", "G1GC", "ZGC"],
                w,
                ROW_H,
                self.reduce_motion,
                theme,
            );
        });
        settings_row(ui, "JVM-флаги", theme, |ui| {
            let mut flags = self.extra_jvm_args.clone();
            self.typing_text_edit(
                ui,
                TextFieldOpts {
                    id: "wide_jvm",
                    hint: "-XX:+UseStringDeduplication",
                    enabled: true,
                    width: w,
                },
                &mut flags,
                theme,
            );
            self.extra_jvm_args = flags;
        });
    }

    fn settings_launch_right(&mut self, ui: &mut egui::Ui, theme: &ResolvedTheme) {
        settings_heading(ui, "Окно и производительность", theme);
        let w = (ui.available_width() * 0.56).max(120.0);
        let high = self.system_ram_mb > 0
            && u64::from(self.ram_mb) * 4 > u64::from(self.system_ram_mb) * 3;
        let title = format!("Память · {:.1} ГБ", self.ram_mb as f32 / 1024.0);
        settings_row(ui, &title, theme, |ui| {
            let mut value = self.ram_mb as f32;
            let response = settings_slider(
                ui,
                &mut value,
                1024.0,
                self.max_ram_mb as f32,
                512.0,
                w,
                theme,
            );
            self.ram_mb = value as u32;
            if high {
                response.on_hover_text(
                    "Больше 75% оперативной памяти системы: возможны подвисания и своп",
                );
            }
        });
        settings_row(ui, "Окно игры", theme, |ui| {
            let dim = (w - 28.0) / 2.0;
            let mut value = self.game_width.clone();
            self.typing_text_edit(
                ui,
                TextFieldOpts {
                    id: "wide_game_width",
                    hint: "Ширина",
                    enabled: true,
                    width: dim,
                },
                &mut value,
                theme,
            );
            self.game_width = value;
            ui.label(RichText::new("×").color(theme.muted));
            let mut value = self.game_height.clone();
            self.typing_text_edit(
                ui,
                TextFieldOpts {
                    id: "wide_game_height",
                    hint: "Высота",
                    enabled: true,
                    width: dim,
                },
                &mut value,
                theme,
            );
            self.game_height = value;
        });
        settings_row(
            ui,
            "Общие настройки и паки",
            theme,
            |ui| {
                if settings_toggle(ui, &mut self.sync_shared, theme).changed() {
                    self.props
                        .set("syncSharedConfig", self.sync_shared.to_string());
                    self.autosave();
                }
            },
        );
        let mut minimize = self.props.get("minimizeOnLaunch", "true") == "true";
        settings_row(
            ui,
            "Свернуть после запуска",
            theme,
            |ui| {
                if settings_toggle(ui, &mut minimize, theme).changed() {
                    self.props.set("minimizeOnLaunch", minimize.to_string());
                    self.autosave();
                }
            },
        );
    }

    fn settings_visual_left(&mut self, ui: &mut egui::Ui, theme: &ResolvedTheme) {
        settings_heading(ui, "Пейзаж и цвета", theme);
        if !self.selected_profile.is_empty() {
            ui.label(
                RichText::new(format!("Оформление профиля «{}»", self.selected_profile))
                    .size(12.)
                    .color(theme.muted),
            );
        }
        let w = (ui.available_width() * 0.56).max(120.0);
        let world = self.appearance.get("sceneWorld", "sakura");
        ui.horizontal_wrapped(|ui| {
            for &(key, label) in super::scene::WORLDS {
                if super::scene::thumbnail(ui, key, label, world == key, theme).clicked() {
                    self.set_builtin(key);
                }
            }
        });
        ui.add_space(4.);
        self.wallpaper_controls(ui, theme);
        ui.label(
            RichText::new("Перетащи файл сюда или на главную. Для видео нужен FFmpeg.")
                .size(12.)
                .color(theme.muted),
        );
        ui.add_space(4.);
        {
            let phase_key = if world == "custom" {
                "sceneFilePhase"
            } else {
                "scenePhase"
            };
            let phases = ["По времени", "День", "Закат", "Ночь"];
            let keys = ["auto", "day", "dusk", "night"];
            let current = self
                .appearance
                .get(phase_key, if world == "custom" { "day" } else { "auto" });
            let mut phase = phases[keys.iter().position(|k| *k == current).unwrap_or(0)].to_owned();
            settings_row(ui, "Время суток", theme, |ui| {
                if md_combo_h(
                    ui,
                    "scene_phase",
                    &mut phase,
                    &phases,
                    w,
                    ROW_H,
                    self.reduce_motion,
                    theme,
                ) {
                    self.appearance.set(
                        phase_key,
                        keys[phases.iter().position(|p| *p == phase).unwrap_or(0)],
                    );
                    self.save_appearance();
                }
            });
        }
        settings_row(ui, "Тема", theme, |ui| {
            let names = theme_names();
            let previous = self.theme_name.clone();
            if md_combo_h(
                ui,
                "wide_theme",
                &mut self.theme_name,
                &names,
                w,
                ROW_H,
                self.reduce_motion,
                theme,
            ) {
                if self.theme_name == CUSTOM
                    && previous != CUSTOM
                    && self.appearance.get_opt("theme.background").is_none()
                {
                    self.appearance
                        .set("theme.background", to_hex(self.palette.background));
                    self.appearance
                        .set("theme.surface", to_hex(self.palette.surface));
                    self.appearance
                        .set("theme.accent", to_hex(self.palette.accent));
                    self.appearance.set("theme.text", to_hex(self.palette.text));
                }
                if self.theme_name == crate::theme::SCENE && previous != crate::theme::SCENE {
                    self.appearance.set("theme.previous", previous);
                }
                self.appearance.set("theme", self.theme_name.clone());
                self.save_appearance();
                self.palette = palette_from_props(&self.appearance);
            }
        });
        if self.theme_name == CUSTOM {
            let mut changed = false;
            for (id, label, key, color) in [
                (
                    "wide_bg",
                    "Фон",
                    "theme.background",
                    &mut self.palette.background,
                ),
                (
                    "wide_surface",
                    "Панель",
                    "theme.surface",
                    &mut self.palette.surface,
                ),
                (
                    "wide_accent",
                    "Акцент",
                    "theme.accent",
                    &mut self.palette.accent,
                ),
                ("wide_text", "Текст", "theme.text", &mut self.palette.text),
            ] {
                settings_row(ui, label, theme, |ui| {
                    if md_color_picker(ui, id, color, w, theme) {
                        self.appearance.set(key, to_hex(*color));
                        changed = true;
                    }
                });
            }
            if changed {
                self.save_appearance();
            }
        }
        self.landscape_effects(ui, theme);
    }

    pub(super) fn weather_choice(&mut self, ui: &mut egui::Ui, theme: &ResolvedTheme) {
        let w = ui.available_width() * 0.56;
        let names = [
            "По пейзажу",
            "Дождь",
            "Снег",
            "Туман",
            "Светлячки",
            "Облака",
            "Выкл.",
        ];
        let keys = ["auto", "rain", "snow", "fog", "fireflies", "clouds", "off"];
        let key = if self.appearance.get_opt("scenePetals") == Some("false") {
            "off"
        } else {
            self.appearance.get_opt("sceneWeather").unwrap_or("auto")
        };
        let mut current = names[keys.iter().position(|k| *k == key).unwrap_or(0)].to_owned();
        settings_row(ui, "Атмосфера", theme, |ui| {
            if md_combo_h(
                ui,
                "weather",
                &mut current,
                &names,
                w,
                ROW_H,
                self.reduce_motion,
                theme,
            ) {
                let key = keys[names.iter().position(|n| *n == current).unwrap_or(0)];
                self.appearance.set("sceneWeather", key);
                self.appearance
                    .set("scenePetals", (key != "off").to_string());
                self.save_appearance();
            }
        });
    }

    fn settings_visual_right(&mut self, ui: &mut egui::Ui, theme: &ResolvedTheme) {
        settings_heading(ui, "Интерфейс", theme);
        let mut glass = self.appearance.get_opt("uiGlass") != Some("false");
        settings_row(ui, "Стекло", theme, |ui| {
            if settings_toggle(ui, &mut glass, theme)
                .on_hover_text("Размывать фон под окнами и меню")
                .changed()
            {
                self.appearance.set("uiGlass", glass.to_string());
                self.save_appearance();
            }
        });
        if !self.glass.available() {
            ui.label(
                RichText::new("Размытие недоступно в текущем режиме графики.")
                    .color(theme.muted)
                    .size(12.),
            );
        }
        let width = ui.available_width() * 0.56;
        for (label, key, default, min, max, step) in [
            ("Прозрачность", "uiOpacity", 76, 40, 100, 2),
            ("Скругление", "uiCorners", 100, 0, 160, 5),
            ("Масштаб", "uiScale", 100, 80, 140, 5),
            ("Скорость", "uiSpeed", 100, 40, 200, 5),
        ] {
            let value = editor::percent(&self.appearance, key, default, min, max);
            let invert = key == "uiOpacity";
            let mut shown = if invert { 100 - value } else { value } as f32;
            let (start, end) = if invert { (0, 100 - min) } else { (min, max) };
            let title = format!("{label} · {shown:.0}%");
            settings_row(ui, &title, theme, |ui| {
                ui.add_enabled_ui(!invert || (glass && self.glass.available()), |ui| {
                    let resp = settings_slider(
                        ui,
                        &mut shown,
                        start as f32,
                        end as f32,
                        step as f32,
                        width,
                        theme,
                    );
                    if resp.changed() {
                        let n = if invert {
                            100 - shown as u32
                        } else {
                            shown as u32
                        };
                        self.appearance.set(key, n.to_string());
                    }
                    if resp.drag_stopped() || resp.clicked() {
                        self.save_appearance();
                    }
                });
            });
        }
        if ui.button("Сбросить параметры интерфейса").clicked() {
            for &(key, value) in crate::profiles::VISUAL_KEYS {
                if key.starts_with("ui") {
                    self.appearance.set(key, value)
                }
            }
            self.save_appearance();
        }
        ui.add_space(12.);
        settings_row(ui, "Уменьшить движение", theme, |ui| {
            if settings_toggle(ui, &mut self.reduce_motion, theme).changed() {
                self.props
                    .set("reduceMotion", self.reduce_motion.to_string());
                self.autosave();
            }
        });
        if self.reduce_motion {
            ui.label(
                RichText::new("Погода, автоповорот, GIF и видео приостановлены.")
                    .size(12.)
                    .color(theme.muted),
            );
        }
    }

    fn landscape_effects(&mut self, ui: &mut egui::Ui, theme: &ResolvedTheme) {
        ui.add_space(12.);
        settings_heading(ui, "Движение пейзажа", theme);
        self.weather_choice(ui, theme);
        if self.appearance.get_opt("scenePetals") != Some("false") {
            self.settings_scene_slider(ui, "Интенсивность", "sceneAmount", "58", theme);
        }
        for (label, key) in [
            ("Параллакс", "sceneParallax"),
            ("Отражения на воде", "sceneWater"),
        ] {
            if key == "sceneWater" && self.appearance.get_opt("sceneWorld") != Some("sakura") {
                continue;
            }
            let mut value = self.appearance.get_opt(key) != Some("false");
            settings_row(ui, label, theme, |ui| {
                if settings_toggle(ui, &mut value, theme).changed() {
                    self.appearance.set(key, value.to_string());
                    self.save_appearance();
                }
            });
            if key == "sceneWater" {
                self.settings_scene_slider(ui, "Сила шейдера", "sceneStrength", "62", theme);
            }
        }
    }

    fn settings_scene_slider(
        &mut self,
        ui: &mut egui::Ui,
        label: &str,
        key: &str,
        default: &str,
        theme: &ResolvedTheme,
    ) {
        let mut value = self
            .appearance
            .get(key, default)
            .parse::<u32>()
            .unwrap_or(65)
            .min(100);
        let title = format!("{} · {}%", label, value);
        let width = ui.available_width() * 0.56;
        settings_row(ui, &title, theme, |ui| {
            let mut slider_value = value as f32;
            let resp = settings_slider(ui, &mut slider_value, 0.0, 100.0, 1.0, width, theme);
            if resp.changed() {
                value = slider_value as u32;
                self.appearance.set(key, value.to_string());
            }
            if resp.drag_stopped() || resp.clicked() {
                self.save_appearance();
            }
        });
    }
}

fn settings_heading(ui: &mut egui::Ui, text: &str, theme: &ResolvedTheme) {
    ui.label(
        RichText::new(text)
            .font(bold_font(14.0))
            .color(theme.accent),
    );
    ui.add_space(12.0);
}

fn settings_row(
    ui: &mut egui::Ui,
    label: &str,
    theme: &ResolvedTheme,
    content: impl FnOnce(&mut egui::Ui),
) {
    let width = ui.available_width();
    let (row, _) = ui.allocate_exact_size(Vec2::new(width, 54.), egui::Sense::hover());
    let control_width = width * 0.56;
    let field = Rect::from_min_max(egui::pos2(row.right() - control_width, row.top()), row.max);
    let galley =
        ui.painter()
            .layout_no_wrap(label.to_string(), FontId::proportional(13.), theme.text);
    ui.painter().galley(
        row.left_center() - Vec2::new(0., galley.size().y / 2.),
        galley,
        theme.text,
    );
    let mut field_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(field)
            .layout(Layout::left_to_right(Align::Center)),
    );
    field_ui.spacing_mut().item_spacing.x = 8.;
    content(&mut field_ui);
    let rect = ui.available_rect_before_wrap();
    ui.painter().line_segment(
        [rect.left_top(), egui::pos2(rect.right(), rect.top())],
        egui::Stroke::new(1.0_f32, theme.raised),
    );
    ui.add_space(1.0);
}

fn settings_toggle(ui: &mut egui::Ui, value: &mut bool, theme: &ResolvedTheme) -> egui::Response {
    ui.add_space((ui.available_width() - 40.).max(0.));
    let (rect, mut response) = ui.allocate_exact_size(Vec2::new(40.0, 24.0), egui::Sense::click());
    if response.clicked() {
        *value = !*value;
        response.mark_changed();
    }
    let k = ui.ctx().animate_bool_with_time(
        response.id.with("toggle"),
        *value,
        ui.style().animation_time,
    );
    ui.painter()
        .rect_filled(rect, 12., lerp_color(theme.raised_hover, theme.accent, k));
    let x = rect.left() + 12. + k * (rect.width() - 24.);
    ui.painter().circle_filled(
        egui::pos2(x, rect.center().y),
        9.0,
        if *value {
            theme.surface
        } else {
            Color32::WHITE
        },
    );
    response
}

fn settings_slider(
    ui: &mut egui::Ui,
    value: &mut f32,
    min: f32,
    max: f32,
    step: f32,
    width: f32,
    theme: &ResolvedTheme,
) -> egui::Response {
    let (rect, mut response) =
        ui.allocate_exact_size(Vec2::new(width, 32.0), egui::Sense::click_and_drag());
    let left = rect.left() + 9.0;
    let right = rect.right() - 9.0;
    if (response.dragged() || response.clicked()) && max > min {
        if let Some(pos) = response.interact_pointer_pos() {
            let next = (min + ((pos.x - left) / (right - left)).clamp(0.0, 1.0) * (max - min)
                - min)
                / step;
            let next = (min + next.round() * step).clamp(min, max);
            if *value != next {
                *value = next;
                response.mark_changed();
            }
        }
    }
    let fraction = if max > min {
        ((*value - min) / (max - min)).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let y = rect.center().y;
    let x = left + fraction * (right - left);
    ui.painter().line_segment(
        [egui::pos2(left, y), egui::pos2(right, y)],
        egui::Stroke::new(6.0_f32, theme.raised),
    );
    ui.painter().line_segment(
        [egui::pos2(left, y), egui::pos2(x, y)],
        egui::Stroke::new(6.0_f32, theme.accent),
    );
    ui.painter()
        .circle_filled(egui::pos2(x, y), 9.0, theme.accent);
    response
}
