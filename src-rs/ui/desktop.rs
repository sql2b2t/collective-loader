use super::*;
use egui::{pos2, vec2, Align2, Sense, Ui, UiBuilder};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Sheet {
    Profiles,
    Install,
    Updates,
    Scene,
}

pub(super) fn area(center: Pos2, size: f32) -> Rect {
    Rect::from_center_size(center, Vec2::splat(size))
}
pub(super) fn text(ui: &Ui, at: Pos2, align: Align2, label: &str, font: FontId, color: Color32) {
    ui.painter().text(at, align, label, font, color);
}
fn line(ui: &Ui, r: Rect, y: f32, t: &ResolvedTheme) {
    ui.painter().hline(
        r.x_range(),
        y,
        Stroke::new(1_f32, lerp_color(t.background, t.text, 0.10)),
    );
}
fn child(ui: &mut Ui, r: Rect, id: &str) -> Ui {
    let mut panel = ui.new_child(
        UiBuilder::new()
            .id_salt(id)
            .max_rect(r)
            .layout(Layout::top_down(Align::Min)),
    );
    panel.set_clip_rect(ui.clip_rect().intersect(r));
    panel
}
pub(super) fn action(
    ui: &Ui,
    r: Rect,
    icon: &str,
    label: &str,
    t: &ResolvedTheme,
    filled: bool,
    primary: bool,
) -> egui::Response {
    let resp = ui
        .interact(r, ui.id().with((label, icon)), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let hover = ui.ctx().animate_bool_with_time(
        resp.id.with("over"),
        resp.hovered() || resp.has_focus(),
        ui.style().animation_time,
    );
    let press = ui.ctx().animate_bool_with_time(
        resp.id.with("down"),
        resp.is_pointer_button_down_on(),
        ui.style().animation_time * 0.55,
    );
    let base = if primary {
        t.accent
    } else if filled {
        t.surface
    } else {
        Color32::TRANSPARENT
    };
    let fg = if primary {
        t.on_accent
    } else if filled {
        t.text
    } else {
        lerp_color(t.muted, t.accent, hover)
    };
    let bg = if primary {
        lerp_color(base, t.accent_hover, hover)
    } else if filled {
        lerp_color(base, t.selected, hover)
    } else {
        t.selected.gamma_multiply(hover * 0.65)
    };
    let rect = r.shrink(press * 1.6);
    ui.painter().rect_filled(rect, 11., bg);
    let size = if r.width() > 270. {
        14.
    } else if r.width() > 170. {
        13.
    } else {
        12.
    };
    let font = FontId::proportional(size);
    let width = ui
        .painter()
        .layout_no_wrap(label.into(), font.clone(), fg)
        .size()
        .x;
    let show_icon = label.is_empty() || width + 36. < r.width();
    let center = r.center();
    if show_icon {
        glyph(
            ui,
            icon,
            area(
                center
                    - vec2(
                        if label.is_empty() {
                            0.
                        } else {
                            width / 2. + 5.
                        },
                        hover * 1.3,
                    ),
                18.,
            ),
            fg,
        );
    }
    if !label.is_empty() {
        text(
            ui,
            center + vec2(if show_icon { 14. } else { 0. }, 0.),
            Align2::CENTER_CENTER,
            label,
            font,
            fg,
        );
    }
    resp
}

impl CollectiveApp {
    pub(super) fn desktop(&mut self, ui: &mut Ui, t: &ResolvedTheme, busy: bool) {
        let bounds = ui.max_rect();
        let small = bounds.width() < 820.;
        let pad = if small { 14. } else { 28. };
        let r = bounds.shrink2(vec2(pad, 0.));
        let height = if small { 105. } else { 78. };
        let footer = if small { 42. } else { 58. };
        let body = Rect::from_min_max(r.min + vec2(0., height), r.max - vec2(0., footer));
        ui.painter().rect_stroke(
            bounds.shrink(0.5),
            if self.custom_chrome { 21. } else { 0. },
            Stroke::new(1_f32, lerp_color(t.background, t.text, 0.17)),
        );
        let modal = self.catalog.detail.is_some()
            || self.sheet.is_some()
            || self.review.is_some()
            || self.accounts.open
            || self.diagnostic_preview.is_some()
            || self.log_path.is_some()
            || self.close_prompt
            || self.new_profile.is_some()
            || self.profile_transfer.is_some()
            || !self.error_queue.is_empty()
            || self.mod_update.is_some()
            || self.repair_result.is_some()
            || self.confirm_mod_rollback.is_some();
        if modal {
            ui.disable()
        }
        self.header(ui, r, t, small, busy);
        let mut offset = 0.;
        let mut opacity = 1.;
        if let Some(start) = self.tab_anim_start {
            let p = (start.elapsed().as_secs_f32() * editor::speed(ui.ctx()) / 0.32).min(1.);
            if !self.reduce_motion && p < 1. {
                offset = (1. - p).powi(4) * self.tab_slide_dir * 18.;
                opacity = 1. - 0.65 * (1. - p).powi(3);
                ui.ctx().request_repaint();
            } else {
                self.tab_anim_start = None
            }
        }
        let mut panel = child(ui, body.translate(vec2(offset, 0.)), "content");
        panel.set_opacity(opacity);
        match self.tab {
            Tab::Install => self.render_install_tab(&mut panel, t),
            Tab::Mods => self.render_mods_tab(&mut panel, t),
            Tab::Diagnostics => self.diagnostics(&mut panel, t),
            Tab::Settings => self.render_settings_tab(&mut panel, t),
        }
        self.footer(ui, r, body.bottom(), t, small);
        let shade = ui.ctx().animate_bool_with_time(
            Id::new("modal_shade"),
            modal,
            ui.style().animation_time,
        );
        if shade > 0. {
            ui.painter()
                .rect_filled(bounds, 20., Color32::from_black_alpha((95. * shade) as u8));
        }
    }

    fn header(&mut self, ui: &mut Ui, r: Rect, t: &ResolvedTheme, small: bool, busy: bool) {
        let y = r.top() + if small { 27. } else { 39. };
        let x = r.left();
        let ctx = ui.ctx();
        let chrome = if self.custom_chrome { 66. } else { 0. };
        let user_right = r.right() - chrome;
        let user_w = if r.width() < 450. { 117. } else { 132. };
        let account = Rect::from_min_size(pos2(user_right - user_w, y - 21.), vec2(user_w, 42.));
        let brand = Rect::from_min_max(r.min, pos2(account.left(), y + 24.));
        if self.custom_chrome
            && ui
                .interact(brand, ui.id().with("drag"), Sense::drag())
                .drag_started()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        if let Some(logo) = &self.logo_tex {
            egui::Image::new(logo).paint_at(ui, area(pos2(x + 15., y), 44.));
        }
        let brand_size = if r.width() < 450. {
            12.
        } else if r.width() < 900. {
            15.
        } else {
            17.
        };
        text(
            ui,
            pos2(x + 39., y),
            Align2::LEFT_CENTER,
            APP_TITLE,
            bold_font(brand_size),
            t.text,
        );
        let response = ui
            .interact(account, ui.id().with("player"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let hover = ctx.animate_bool_with_time(
            response.id.with("h"),
            response.hovered(),
            if self.reduce_motion {
                0.
            } else {
                0.22 / editor::speed(ui.ctx())
            },
        );
        ui.painter()
            .rect_filled(account, 10., t.selected.gamma_multiply(hover * 0.6));
        let avatar = self.accounts.avatar(ctx);
        egui::Image::new(&avatar)
            .rounding(8.)
            .paint_at(ui, area(pos2(account.left() + 21., y), 32. + hover * 2.));
        let name = Rect::from_min_max(account.min + vec2(43., 0.), account.max - vec2(18., 0.));
        let galley =
            ui.painter()
                .layout_no_wrap(self.username.clone(), FontId::proportional(14.), t.text);
        ui.painter().with_clip_rect(name).galley(
            pos2(name.left(), y - galley.size().y / 2.),
            galley,
            t.text,
        );
        glyph(
            ui,
            "chevron-down",
            area(pos2(account.right() - 10., y), 15.),
            t.muted,
        );
        if response
            .on_hover_text(format!("{} · Сменить аккаунт", self.username))
            .clicked()
        {
            self.accounts.open = true;
        }
        if self.custom_chrome {
            for (index, icon) in ["minus", "x"].iter().enumerate() {
                if action(
                    ui,
                    area(pos2(r.right() - 45. + index as f32 * 32., y), 29.),
                    icon,
                    "",
                    t,
                    false,
                    false,
                )
                .clicked()
                {
                    if index == 0 {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true))
                    } else {
                        self.commit_directory();
                        if busy {
                            self.close_prompt = true
                        } else {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close)
                        }
                    }
                }
            }
        }
        let nav = if small {
            Rect::from_min_size(pos2(x, r.top() + 56.), vec2(r.width(), 40.))
        } else {
            let left = x + if r.width() < 900. { 177. } else { 210. };
            Rect::from_min_size(
                pos2(left, y - 22.),
                vec2((account.left() - left - 9.).min(516.), 44.),
            )
        };
        let narrow = nav.width() < 456.;
        let entries = [
            (Tab::Install, "house", "Главная", 0.23),
            (Tab::Mods, "blocks", "Моды", 0.19),
            (Tab::Diagnostics, "activity", "Диагностика", 0.30),
            (Tab::Settings, "settings", "Настройки", 0.28),
        ];
        let mut left = nav.left();
        for (tab, _, _, weight) in entries {
            let width = nav.width() * if nav.width() < 385. { 0.25 } else { weight };
            let rect = Rect::from_min_size(pos2(left, nav.top()), vec2(width - 3., nav.height()));
            left += width;
            if self.tab == tab {
                let x = motion::glide(ctx, Id::new("nav-x"), rect.left(), 23., self.reduce_motion);
                let w = motion::glide(ctx, Id::new("nav-w"), rect.width(), 25., self.reduce_motion);
                ui.painter().rect_filled(
                    Rect::from_min_size(pos2(x, rect.top()), vec2(w, rect.height())),
                    11.,
                    t.selected,
                );
            }
        }
        left = nav.left();
        for (tab, icon, label, weight) in entries {
            let width = nav.width() * if nav.width() < 385. { 0.25 } else { weight };
            let rect = Rect::from_min_size(pos2(left, nav.top()), vec2(width - 3., nav.height()));
            left += width;
            let response = ui
                .interact(rect, ui.id().with(label), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            let active = self.tab == tab;
            let h = ctx.animate_bool_with_time(
                response.id.with("nav"),
                active || response.hovered(),
                if self.reduce_motion {
                    0.
                } else {
                    0.18 / editor::speed(ui.ctx())
                },
            );
            let color = lerp_color(t.muted, t.accent, h);
            let font = if active {
                bold_font(if narrow { 12. } else { 14. })
            } else {
                FontId::proportional(if narrow { 12. } else { 14. })
            };
            let tw = ui
                .painter()
                .layout_no_wrap(label.into(), font.clone(), color)
                .size()
                .x;
            let icons_only = nav.width() < 385.;
            if !narrow || icons_only {
                glyph(
                    ui,
                    icon,
                    area(
                        rect.center() - vec2(if icons_only { 0. } else { tw * 0.5 + 5. }, h),
                        19.,
                    ),
                    color,
                );
            }
            if !icons_only {
                text(
                    ui,
                    rect.center() + vec2(if narrow { 0. } else { 14. }, 0.),
                    Align2::CENTER_CENTER,
                    label,
                    font,
                    color,
                )
            }
            if response.on_hover_text(label).clicked() && !active {
                self.commit_directory();
                self.switch_tab(tab);
                match tab {
                    Tab::Mods if self.mods_subtab == ModsSubTab::Installed => {
                        self.refresh_installed_mods()
                    }
                    Tab::Mods => self.refresh_catalog(),
                    Tab::Diagnostics => {
                        self.mod_kind = ContentKind::Mod;
                        self.mod_mc = self.selected_mc.clone();
                        self.refresh_installed_mods();
                    }
                    _ => {}
                }
            }
        }
    }
    fn footer(&mut self, ui: &mut Ui, r: Rect, top: f32, t: &ResolvedTheme, small: bool) {
        let y = (top + r.bottom()) * 0.5;
        line(ui, r, top, t);
        let busy = self.prep_tasks > 0;
        if busy {
            let mut progress = child(
                ui,
                Rect::from_min_size(pos2(r.left(), top), vec2(r.width(), 6.)),
                "progress",
            );
            draw_progress_bar(&mut progress, true, self.dl_progress, self.reduce_motion, t);
        }
        let status = match self.tab {
            Tab::Mods => &self.mods_status,
            Tab::Diagnostics if busy && !self.mods_status.is_empty() => &self.mods_status,
            _ => &self.status,
        };
        let status = if !status.is_empty() {
            status.as_str()
        } else if self.profile_installed {
            "Готов к запуску"
        } else {
            "Нужна установка"
        };
        let size_w = if small { 45. } else { 198. };
        let end = r.right() - size_w;
        let dot = if busy || !self.profile_installed {
            t.accent
        } else {
            Color32::from_rgb(131, 223, 189)
        };
        ui.painter().circle_filled(pos2(r.left() + 4., y), 4., dot);
        let status_rect =
            Rect::from_min_max(pos2(r.left() + 16., top + 3.), pos2(end - 8., r.bottom()));
        ui.painter().with_clip_rect(status_rect).text(
            status_rect.left_center(),
            Align2::LEFT_CENTER,
            status,
            FontId::proportional(13.),
            t.muted,
        );
        if ui
            .interact(status_rect, ui.id().with("status"), Sense::click())
            .on_hover_text(status)
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
            && self.tab != Tab::Diagnostics
        {
            self.switch_tab(Tab::Diagnostics);
            self.mod_kind = ContentKind::Mod;
            self.mod_mc = self.selected_mc.clone();
            self.refresh_installed_mods();
        }
        if action(
            ui,
            area(pos2(end + 18., y), 32.),
            if small { "expand" } else { "shrink" },
            "",
            t,
            false,
            false,
        )
        .on_hover_text(if small {
            "Полный размер"
        } else {
            "Компактный режим"
        })
        .clicked()
        {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::InnerSize(if small {
                    vec2(1010., 692.)
                } else {
                    vec2(536., 632.)
                }));
        }
        if !small {
            let ver = Rect::from_min_max(pos2(end + 39., top), r.max);
            if let Some((tag, url)) = &self.loader_update {
                if action(
                    ui,
                    ver,
                    "download",
                    &format!("Обновить {tag}"),
                    t,
                    false,
                    false,
                )
                .clicked()
                {
                    self.tx.open_external(url, false);
                }
            } else {
                text(
                    ui,
                    ver.right_center(),
                    Align2::RIGHT_CENTER,
                    concat!("Collective Loader · ", env!("CARGO_PKG_VERSION")),
                    FontId::proportional(13.),
                    t.muted,
                );
            }
        }
    }
    pub(super) fn logs(&mut self) {
        self.log_path = Some(launcher::latest_game_log(
            &self.mods_root_dir().join(&self.selected_mc),
        ));
        self.refresh_game_log();
    }

    pub(super) fn desktop_sheet(&mut self, ctx: &egui::Context, t: &ResolvedTheme) {
        let Some(sheet) = self.sheet else { return };
        if sheet == Sheet::Profiles {
            self.profile_manager(ctx, t);
            return;
        }
        let title = match sheet {
            Sheet::Profiles => "Профили",
            Sheet::Install => "Установка",
            Sheet::Updates => "Обновления",
            Sheet::Scene => "Пейзаж",
        };
        let mut open = true;
        let mut done = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        egui::Window::new(title)
            .open(&mut open)
            .anchor(Align2::CENTER_CENTER, [0., 0.])
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.set_width((ctx.screen_rect().width() - 60.).min(430.));
                ui.spacing_mut().item_spacing.y = 10.;
                let idle = self.prep_tasks == 0;
                match sheet {
                    Sheet::Scene => {
                        ui.set_max_height(ctx.screen_rect().height() - 110.);
                        egui::ScrollArea::vertical()
                            .id_salt("landscape-list")
                            .max_height(ctx.screen_rect().height() - 110.)
                            .show(ui, |ui| {
                                ui.set_width((ctx.screen_rect().width() - 60.).min(430.));
                                for (title, key, options, default) in [
                                    ("Мир", "sceneWorld", super::scene::WORLDS, "sakura"),
                                    (
                                        "Время суток",
                                        if self.appearance.get_opt("sceneWorld") == Some("custom") {
                                            "sceneFilePhase"
                                        } else {
                                            "scenePhase"
                                        },
                                        &[
                                            ("auto", "Авто"),
                                            ("day", "День"),
                                            ("dusk", "Закат"),
                                            ("night", "Ночь"),
                                        ][..],
                                        "auto",
                                    ),
                                ] {
                                    ui.label(RichText::new(title).color(t.muted));
                                    ui.horizontal_wrapped(|ui| {
                                        for (value, label) in options {
                                            let current =
                                                self.appearance.get_opt(key).unwrap_or(default);
                                            let selected = if key == "sceneWorld" {
                                                current != "custom"
                                                    && super::scene::selected_world(current)
                                                        == *value
                                            } else {
                                                current == *value
                                            };
                                            let response = if key == "sceneWorld" {
                                                super::scene::thumbnail(
                                                    ui, value, label, selected, t,
                                                )
                                            } else {
                                                ui.selectable_label(selected, *label)
                                            };
                                            if response.clicked() {
                                                if key == "sceneWorld" {
                                                    self.set_builtin(value)
                                                } else {
                                                    self.appearance.set(key, *value);
                                                    self.save_appearance()
                                                }
                                            }
                                        }
                                    });
                                }
                                self.wallpaper_controls(ui, t);
                                self.weather_choice(ui, t);
                                let mut auto = self.theme_name == crate::theme::SCENE;
                                if ui
                                    .checkbox(&mut auto, "Цвета интерфейса по пейзажу")
                                    .changed()
                                {
                                    if auto {
                                        self.appearance.set("theme.previous", &self.theme_name);
                                        self.appearance.set("theme", crate::theme::SCENE);
                                    } else {
                                        self.appearance.set(
                                            "theme",
                                            self.appearance
                                                .get("theme.previous", crate::theme::PINK),
                                        );
                                    }
                                    self.save_appearance();
                                }
                                if ui.button("Настройки оформления").clicked() {
                                    ctx.data_mut(|d| {
                                        d.insert_temp(Id::new("settings_page"), 1_usize)
                                    });
                                    self.switch_tab(Tab::Settings);
                                    done = true;
                                }
                            });
                    }
                    Sheet::Profiles => unreachable!(),
                    Sheet::Install => {
                        ui.label(format!("{} · Fabric", self.selected_mc));
                        ui.label(RichText::new("Папка установки").color(t.muted));
                        ui.add_enabled_ui(idle, |ui| {
                            ui.horizontal(|ui| {
                                if ui
                                    .add(
                                        egui::TextEdit::singleline(&mut self.install_dir)
                                            .desired_width(ui.available_width() - 100.),
                                    )
                                    .changed()
                                {
                                    self.install_dir_dirty = true
                                }
                                if ui.button("Обзор").clicked() {
                                    let tx = self.tx.clone();
                                    self.rt.spawn(async move {
                                        if let Some(folder) = rfd::AsyncFileDialog::new()
                                            .set_title("Каталог установки")
                                            .pick_folder()
                                            .await
                                        {
                                            tx.send(UiEvent::PickedInstallDir(
                                                folder.path().to_path_buf(),
                                            ));
                                        }
                                    });
                                }
                            });
                            self.offline_checkbox(ui);
                            if sheet_action(ui, "folder-open", "Открыть папку", t) {
                                self.commit_directory();
                                self.tx.open_external(
                                    self.mods_root_dir().join(&self.selected_mc),
                                    true,
                                )
                            }
                            if sheet_action(ui, "wrench", "Проверить и восстановить", t)
                            {
                                self.commit_directory();
                                self.start_install(true);
                                done = true
                            }
                            if primary_button(
                                ui,
                                "Готово",
                                true,
                                ui.available_width(),
                                self.reduce_motion,
                                t,
                            )
                            .clicked()
                            {
                                done = true
                            }
                        });
                    }
                    Sheet::Updates => {
                        ui.label(format!("Collective Loader · {}", env!("CARGO_PKG_VERSION")));
                        if let Some((tag, url)) = &self.loader_update {
                            if ui.button(format!("Скачать {tag}")).clicked() {
                                self.tx.open_external(url, false);
                            }
                        }
                        ui.separator();
                        ui.label(format!("Collective Client · {}", self.selected_mc));
                        if launcher::client_override_enabled() {
                            ui.label("Используется локальный файл клиента.");
                        } else {
                            if let Some(tag) = &self.client_update {
                                if ui
                                    .add_enabled(
                                        idle,
                                        egui::Button::new(format!("Обновить клиент до {tag}")),
                                    )
                                    .clicked()
                                {
                                    self.change_client(false);
                                    done = true
                                }
                            } else if ui
                                .add_enabled(
                                    idle && !self.client_check_pending,
                                    egui::Button::new(if self.client_check_pending {
                                        "Проверка…"
                                    } else {
                                        "Проверить обновления"
                                    }),
                                )
                                .clicked()
                            {
                                self.check_client_update(true)
                            }
                            if self.client_can_rollback
                                && ui
                                    .add_enabled(
                                        idle,
                                        egui::Button::new("Вернуть предыдущую версию"),
                                    )
                                    .clicked()
                            {
                                self.change_client(true);
                                done = true
                            }
                            ui.label(&self.status);
                        }
                    }
                }
            });
        if !open || done {
            self.sheet = None;
            if sheet == Sheet::Install {
                self.commit_directory()
            }
        }
    }
}

fn sheet_action(ui: &mut Ui, icon: &str, label: &str, t: &ResolvedTheme) -> bool {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.), Sense::hover());
    let resp = ui
        .interact(r, ui.id().with(label), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let hover = ui.ctx().animate_bool_with_time(
        resp.id.with("sheet"),
        resp.hovered(),
        ui.style().animation_time,
    );
    ui.painter()
        .rect_filled(r, 10., lerp_color(t.surface, t.selected, hover));
    glyph(
        ui,
        icon,
        area(r.left_center() + vec2(23., 0.), 18.),
        t.accent,
    );
    text(
        ui,
        r.left_center() + vec2(46., 0.),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(14.),
        t.text,
    );
    resp.clicked()
}
