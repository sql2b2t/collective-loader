//! Per-frame rendering: backdrop shader, window chrome, tabs and modal dialogs.

use super::*;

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
        // Normal close waits for game exit. Do not block forced shutdown on worker tasks.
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
        if let Some(frames) = &mut self.smoke_frames {
            if *frames == 0 {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                return;
            }
            *frames -= 1;
            ctx.request_repaint();
        } else if !self.hyprland_requested {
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
            let (focused, active) = ctx.input(|i| {
                (
                    i.focused,
                    !i.events.is_empty() || i.pointer.is_moving() || i.pointer.any_down(),
                )
            });
            if active {
                self.last_activity_at = now;
            }
            // Smooth 60 fps only while something happens; an idle focused window drops to
            // ~30 fps and stops animating altogether after a while to save CPU/GPU.
            let idle_for = now.duration_since(self.last_activity_at);
            if self.prep_tasks > 0 || (focused && idle_for < Duration::from_secs(2)) {
                ctx.request_repaint_after(Duration::from_millis(16));
            } else if focused && idle_for < Duration::from_secs(20) {
                ctx.request_repaint_after(Duration::from_millis(33));
            }
        } else {
            self.shader_pulse = 0.0;
        }

        self.poll_events(ctx);
        self.library_dialog(ctx);
        let busy = self.running_games > 0 || self.prep_tasks > 0;
        if ctx.input(|i| i.viewport().close_requested()) {
            self.commit_directory();
            if busy {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.close_prompt = true;
            }
        }
        if !busy {
            self.close_prompt = false;
        }
        if self.close_prompt {
            let message = if self.running_games > 0 {
                "Пока Minecraft работает, лаунчер защищает профиль от изменений. Закрой игру перед выходом или сверни окно."
            } else {
                "Дождись завершения операции или отмени подготовку перед выходом."
            };
            egui::Window::new("Закрытие лаунчера")
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .collapsible(false)
                .resizable(false)
                .default_width(290.0)
                .show(ctx, |ui| {
                    ui.label(message);
                    ui.horizontal(|ui| {
                        if ui.button("Свернуть").clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                            self.close_prompt = false;
                        }
                        if ui.button("Остаться").clicked() {
                            self.close_prompt = false;
                        }
                    });
                });
        }
        if self.custom_chrome {
            handle_window_resize(ctx);
        }
        let theme = ResolvedTheme::from_palette(&self.palette);
        if self.applied_palette.as_ref() != Some(&self.palette) {
            theme.apply(ctx);
            self.applied_palette = Some(self.palette.clone());
        }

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
                                            self.commit_directory();
                                            if busy {
                                                self.close_prompt = true;
                                                ctx.request_repaint();
                                            } else {
                                                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                                            }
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

                let compact = screen_rect.height() < 475.0;
                let install_tab = self.tab == Tab::Install;
                if install_tab {
                    let logo_scale = ((screen_rect.height() - 440.0) / 90.0).clamp(0.0, 1.0);
                    egui::Frame::none()
                        .inner_margin(egui::Margin {
                            left: 20.0,
                            right: 20.0,
                            top: 0.0,
                            bottom: 12.0 + 4.0 * logo_scale,
                        })
                        .show(ui, |ui| {
                            ui.vertical_centered(|ui| {
                                ui.spacing_mut().item_spacing.y = 4.0 + 3.0 * logo_scale;
                                if logo_scale > 0.02 {
                                    if let Some(texture) = &self.logo_tex {
                                        ui.add(
                                            egui::Image::new(texture)
                                                .fit_to_exact_size(Vec2::splat(72.0 * logo_scale)),
                                        );
                                    }
                                }
                                ui.label(RichText::new(APP_TITLE).color(theme.text).size(18.0));
                            });
                        });
                } else if self.tab != Tab::Mods {
                    let badge_size = if compact { 42.0 } else { 50.0 };
                    egui::Frame::none()
                        .inner_margin(egui::Margin::symmetric(
                            25.0,
                            if compact { 5.0 } else { 9.0 },
                        ))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 13.0;
                                let (badge, _) = ui.allocate_exact_size(
                                    Vec2::splat(badge_size),
                                    egui::Sense::hover(),
                                );
                                ui.painter().rect_filled(
                                    badge,
                                    Rounding::same(17.0),
                                    lerp_color(theme.surface, theme.accent, 0.17),
                                );
                                if let Some(tex) = &self.logo_tex {
                                    ui.painter().image(
                                        tex.id(),
                                        Rect::from_center_size(
                                            badge.center(),
                                            Vec2::splat(badge_size + 5.0),
                                        ),
                                        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                        Color32::WHITE,
                                    );
                                }
                                ui.label(
                                    RichText::new(APP_TITLE)
                                        .color(theme.text)
                                        .font(bold_font(22.0)),
                                );
                            });
                        });
                }

                // Navigation with smooth sliding pill indicator
                egui::Frame::none()
                    .inner_margin(egui::Margin {
                        left: 24.0,
                        right: 24.0,
                        top: 0.0,
                        bottom: 12.0,
                    })
                    .show(ui, |ui| {
                        let gap = 6.0;
                        ui.spacing_mut().item_spacing.x = gap;
                        ui.horizontal(|ui| {
                            let unit = (ui.available_width() - gap * 2.0) / 3.0;
                            let widths = [unit; 3];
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
                                (Tab::Mods, "Моды"),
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
                                    if self.tab == Tab::Install {
                                        self.commit_directory();
                                    }
                                    self.switch_tab(tab_id);
                                    if tab_id == Tab::Mods {
                                        if self.mods_subtab == ModsSubTab::Installed {
                                            self.mods_status = "Обновление списка…".into();
                                            self.refresh_installed_mods();
                                        } else {
                                            self.refresh_catalog();
                                        }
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

                let classic_install = install_tab && !compact;
                let status_height = if classic_install { 52.0 } else { 48.0 };
                let content_outer_h = (ui.available_height() - status_height).max(140.0);
                let content_radius = if classic_install { 24.0 } else { 22.0 };
                let content_padding_x = 24.0;
                let content_padding_y = if classic_install {
                    20.0
                } else if compact {
                    12.0
                } else {
                    16.0
                };
                let content_border = if classic_install {
                    Stroke::NONE
                } else {
                    Stroke::new(1.0_f32, lerp_color(theme.surface, theme.muted, 0.13))
                };
                let surface_fill = Color32::from_rgba_unmultiplied(
                    theme.surface.r(),
                    theme.surface.g(),
                    theme.surface.b(),
                    236,
                );
                let card_resp = egui::Frame::none()
                    .fill(surface_fill)
                    .stroke(content_border)
                    .rounding(Rounding::same(content_radius))
                    .outer_margin(egui::Margin::symmetric(16.0, 0.0))
                    .inner_margin(egui::Margin {
                        left: content_padding_x + slide_offset,
                        right: content_padding_x - slide_offset,
                        top: content_padding_y,
                        bottom: content_padding_y,
                    })
                    .show(ui, |ui| {
                        let inner_h = (content_outer_h
                            - 2.0 * (content_padding_y + content_border.width))
                            .max(106.0);
                        ui.set_min_height(inner_h);
                        ui.set_max_height(inner_h);
                        match self.tab {
                            Tab::Install if screen_rect.height() >= 530.0 => {
                                self.render_install_tab(ui, &theme);
                            }
                            Tab::Install => {
                                egui::ScrollArea::vertical()
                                    .id_salt("install_content")
                                    .max_height(inner_h)
                                    .auto_shrink([false, false])
                                    .show(ui, |ui| self.render_install_tab(ui, &theme));
                            }
                            Tab::Mods => self.render_mods_tab(ui, &theme),
                            Tab::Settings => self.render_settings_tab(ui, &theme),
                        }
                    })
                    .response;
                if fade_veil > 0.01 {
                    ui.painter().rect_filled(
                        card_resp.rect,
                        Rounding::same(content_radius),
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
                        top: if classic_install { 14.0 } else { 10.0 },
                        bottom: if classic_install { 14.0 } else { 9.0 },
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
                            let st_w = (ui.available_width() - upd_w - ui.spacing().item_spacing.x)
                                .max(32.0);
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
                                    self.tx.open_external(url, false);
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

        if let Some(update) = self.mod_update.take() {
            let mut apply = false;
            let mut cancel = ctx.input(|input| input.key_pressed(egui::Key::Escape));
            egui::Window::new("Обновление мода")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .default_width(345.0)
                .show(ctx, |ui| {
                    ui.label(&update.update.item.name);
                    ui.label(format!(
                        "{} → {}",
                        update.update.current_version, update.update.available_version
                    ));
                    egui::ScrollArea::vertical().max_height(155.0).show(ui, |ui| {
                        if !update.dependencies.is_empty() {
                            ui.label("Обязательные зависимости. Отсутствующие загрузятся при обновлении.");
                            for dependency in &update.dependencies {
                                ui.label(dependency);
                            }
                        }
                        for warning in &update.warnings {
                            ui.label(warning);
                        }
                        if !update.changelog.is_empty() {
                            ui.label(RichText::new("Что изменилось").strong());
                            ui.label(&update.changelog);
                        }
                    });
                    ui.horizontal(|ui| {
                        apply = ui
                            .add_enabled(self.prep_tasks == 0, egui::Button::new("Обновить"))
                            .clicked();
                        cancel |= ui.button("Отмена").clicked();
                    });
                });
            if apply {
                self.apply_mod_update(update);
            } else if !cancel {
                self.mod_update = Some(update);
            }
        }

        if let Some(target) = self.confirm_mod_rollback.take() {
            let mut rollback = false;
            let mut cancel = ctx.input(|input| input.key_pressed(egui::Key::Escape));
            egui::Window::new("Откат обновления мода")
                .collapsible(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label("Вернуть предыдущую версию и убрать зависимости, добавленные при обновлении?");
                    ui.horizontal(|ui| {
                        rollback = ui.add_enabled(self.prep_tasks == 0, egui::Button::new("Откатить")).clicked();
                        cancel |= ui.button("Отмена").clicked();
                    });
                });
            if rollback {
                self.rollback_mods(target.0, target.1);
            } else if !cancel {
                self.confirm_mod_rollback = Some(target);
            }
        }

        if let Some(mut name) = self.new_profile.take() {
            let mut close = false;
            let mut create = false;
            egui::Window::new("Новый профиль")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    let width = ui.available_width().clamp(170.0, 270.0);
                    let field = self.typing_text_edit(
                        ui,
                        TextFieldOpts {
                            id: "profile_name",
                            hint: "Название профиля",
                            enabled: true,
                            width,
                        },
                        &mut name,
                        &theme,
                    );
                    create =
                        field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                    ui.horizontal(|ui| {
                        create |= ui.button("Создать").clicked();
                        close = ui.button("Отмена").clicked();
                    });
                });
            if create {
                match self.create_profile(name.clone()) {
                    Ok(()) => close = true,
                    Err(err) => self.show_error(err),
                }
            }
            if !close {
                self.new_profile = Some(name);
            }
        }

        if let Some(mut dialog) = self.profile_transfer.take() {
            let title = match dialog.action {
                ProfileTransfer::Clone => "Клонирование профиля",
                ProfileTransfer::Export => "Экспорт профиля",
                ProfileTransfer::Import { .. } => "Импорт профиля",
            };
            let mut action = false;
            let mut cancel = ctx.input(|input| input.key_pressed(egui::Key::Escape));
            egui::Window::new(title)
                .collapsible(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    if let ProfileTransfer::Import { ref mc, .. } = dialog.action {
                        ui.label(format!("Minecraft {mc}"));
                    }
                    if !matches!(dialog.action, ProfileTransfer::Export) {
                        ui.label("Имя нового профиля");
                        ui.text_edit_singleline(&mut dialog.name);
                    }
                    if !matches!(dialog.action, ProfileTransfer::Import { .. }) {
                        ui.checkbox(&mut dialog.include_worlds, "Включить сохранённые миры");
                    }
                    if matches!(dialog.action, ProfileTransfer::Export) {
                        ui.label("Архив включает файлы модов и их настройки.");
                    }
                    ui.horizontal(|ui| {
                        action = ui
                            .add_enabled(self.prep_tasks == 0, egui::Button::new("Продолжить"))
                            .clicked();
                        cancel |= ui.button("Отмена").clicked();
                    });
                });
            if action {
                self.transfer_profile(dialog);
            } else if !cancel {
                self.profile_transfer = Some(dialog);
            }
        }

        // Error modal with scrollable crash log & copy button
        if let Some(err) = self
            .error_queue
            .front()
            .cloned()
            .filter(|_| self.diagnostic_preview.is_none())
        {
            let pending = self.error_queue.len();
            let reduce = self.reduce_motion;
            egui::Window::new(APP_TITLE)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .default_width((ctx.screen_rect().width()-48.).min(350.))
                .show(ctx, |ui| {
                    let source=self.reports.get(&err).cloned();
                    let current=source.as_ref().is_some_and(|s|!s.isolated && s.minecraft==self.selected_mc && dunce::canonicalize(&s.profile_root).ok().zip(dunce::canonicalize(self.mods_root_dir()).ok()).is_some_and(|(a,b)|a==b));
                    egui::ScrollArea::vertical().max_height((ctx.screen_rect().height()-215.).clamp(120.,270.)).show(ui,|ui|{
                        if let Some(f)=source.as_ref().and_then(|s|s.finding.as_ref()){
                            ui.label(RichText::new(f.title).font(bold_font(16.)).color(theme.accent));
                            ui.label(&f.advice);
                            if current && self.prep_tasks==0 {
                                use crate::diagnostics::Action;
                                if f.action==Action::Settings && ui.button("Параметры Java и памяти").clicked(){
                                    self.dismiss_error();self.switch_tab(Tab::Settings);
                                }
                                if f.action==Action::Mods && ui.button("Проверить установленные моды").clicked(){
                                    self.dismiss_error();self.open_installed();self.inspect_mods();
                                }
                            }
                            ui.collapsing("Технические подробности",|ui|{ui.label(RichText::new(&err).size(12.));});
                        }else {ui.label(RichText::new(&err).color(theme.text).size(12.));}
                    });
                    if pending > 1 {
                        ui.label(
                            RichText::new(format!("Ещё ошибок: {}", pending - 1))
                                .color(theme.muted)
                                .size(11.0),
                        );
                    }
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        if primary_button(ui, "ОК", true, 90.0, reduce, &theme).clicked() {
                            self.dismiss_error();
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
                        if self.java_setup_error.as_deref() == Some(err.as_str())
                            && ui.button("Настройки Java").clicked()
                        {
                            self.dismiss_error();
                            self.switch_tab(Tab::Settings);
                        }
                        if let Some(source) = source {
                            if current && self.prep_tasks==0 && ui.button("Без пользовательских модов").on_hover_text("Отдельная папка без миров, паков и настроек профиля. Встроенные моды остаются.").clicked(){
                                self.dismiss_error();self.start_game(false,true);return;
                            }
                            if current && self.prep_tasks==0 && ui.button("Вернуть набор модов").on_hover_text("Сравнить с последним успешным запуском перед применением").clicked(){
                                self.dismiss_error();self.restore_mods();return;
                            }
                            if self.prep_tasks == 0
                                && current
                                && ui.button("Восстановить профиль").clicked()
                            {
                                self.dismiss_error();
                                self.start_install(true);
                                return;
                            }
                            if ui.button("Диагностический отчёт").clicked() {
                                let tx = self.tx.clone();
                                let error = err.clone();
                                self.rt.spawn_blocking(move || {
                                    tx.send(UiEvent::DiagnosticReady(source.format(&error)))
                                });
                            } else if source.log.is_file() && ui.button("Открыть журнал").clicked()
                            {
                                self.dismiss_error();
                                self.log_path = Some(source.log);
                                self.refresh_game_log();
                            }
                        }
                    });
                });
        }

        if let Some(mut report) = self.diagnostic_preview.take() {
            let mut close = ctx.input(|input| input.key_pressed(egui::Key::Escape));
            egui::Window::new("Диагностика")
                .collapsible(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .default_width(345.0)
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(240.0)
                        .show(ui, |ui| {
                            ui.add(
                                egui::TextEdit::multiline(&mut report)
                                    .desired_width(330.0)
                                    .code_editor(),
                            );
                        });
                    ui.horizontal(|ui| {
                        if ui.button("Скопировать отчёт").clicked() {
                            ctx.copy_text(report.clone());
                            self.status = "Отчёт скопирован".into();
                        }
                        close |= ui.button("Закрыть").clicked();
                    });
                });
            if !close {
                self.diagnostic_preview = Some(report);
            }
        }
        if let Some(summary) = self.repair_result.take() {
            let mut close = ctx.input(|input| input.key_pressed(egui::Key::Escape));
            egui::Window::new("Результат операции")
                .collapsible(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .default_width(345.0)
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(240.0)
                        .show(ui, |ui| {
                            ui.label(&summary);
                        });
                    close |= ui.button("Закрыть").clicked();
                });
            if !close {
                self.repair_result = Some(summary);
            }
        }

        if let Some(log_path) = self.log_path.clone() {
            if self.log_last_refresh.elapsed() >= Duration::from_secs(1) {
                self.refresh_game_log();
            }
            ctx.request_repaint_after(Duration::from_secs(1));
            let reduce = self.reduce_motion;
            egui::Window::new("Журнал Minecraft")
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
                            self.log_path = None;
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
                            if let Some(dir) = log_path.parent() {
                                self.tx.open_external(dir, false);
                            }
                        }
                    });
                });
        }
    }
}
