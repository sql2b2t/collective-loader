//! Per-frame rendering: backdrop shader, window chrome, tabs and modal dialogs.

use super::*;

impl eframe::App for CollectiveApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        self.wallpaper = Default::default();
        if let Some(gl_ctx) = gl {
            self.glass.destroy(gl_ctx);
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
            #[cfg(debug_assertions)]
            if let Some(path) = std::env::var_os("COLLECTIVE_TEST_CAPTURE") {
                if *frames == 3 {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot);
                }
                if let Some(image) = ctx.input(|i| {
                    i.events.iter().find_map(|e| match e {
                        egui::Event::Screenshot { image, .. } => Some(image.clone()),
                        _ => None,
                    })
                }) {
                    let bytes: Vec<u8> = image.pixels.iter().flat_map(|p| p.to_array()).collect();
                    image::save_buffer(
                        path,
                        &bytes,
                        image.width() as u32,
                        image.height() as u32,
                        image::ColorType::Rgba8,
                    )
                    .expect("save GUI test capture");
                }
            }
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
        let speed = editor::begin(ctx, &self.appearance);
        let dt = now
            .duration_since(self.last_frame_at)
            .as_secs_f32()
            .min(0.1)
            * speed;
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
            // Let the swap interval follow the current display during interactions.
            // Static tabs need no continuous updates once the cursor glow settles.
            let idle_for = now.duration_since(self.last_activity_at);
            if focused && (self.prep_tasks > 0 || idle_for < Duration::from_millis(500)) {
                ctx.request_repaint();
            }
        } else {
            self.shader_pulse = 0.0;
        }

        self.poll_events(ctx);
        self.update_wallpaper(ctx);
        if self.running_games != 0 {
            self.health.sample_usage(ctx);
        }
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
                "Пока Minecraft работает, лоадер защищает профиль от изменений. Закрой игру перед выходом или сверни окно."
            } else {
                "Дождись завершения операции или отмени подготовку перед выходом."
            };
            egui::Window::new("Закрытие лоадера")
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
        let displayed = self.display_palette(ctx, now);
        let theme = ResolvedTheme::from_palette(&displayed);
        if self.applied_palette.as_ref() != Some(&displayed) {
            theme.apply(ctx);
            self.applied_palette = Some(displayed);
        }

        let animation_time = if self.reduce_motion { 0. } else { 0.18 / speed };
        if ctx.style().animation_time != animation_time {
            ctx.style_mut(|v| v.animation_time = animation_time);
        }
        let screen_rect = ctx.screen_rect();
        let corner_radius = if self.custom_chrome {
            21.0 * editor::radius(&self.appearance)
        } else {
            0.0
        };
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
                let has_shader =
                    !self.reduce_motion && self.shader.lock().is_ok_and(|g| g.is_some());
                if has_shader {
                    ui.painter().add(make_paint_callback(
                        screen_rect,
                        self.shader.clone(),
                        uniforms,
                    ));
                } else {
                    ui.painter().rect_filled(
                        screen_rect,
                        Rounding::same(if self.custom_chrome { 21. } else { 0. }),
                        theme.background,
                    );
                }

                self.desktop(ui, &theme, busy);
            });
        self.startup_overlay(ctx, &theme);
        self.desktop_sheet(ctx, &theme);
        self.account_window(ctx);
        self.review_dialog(ctx, &theme);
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
                        ui.label("В архив войдут моды, настройки и оформление профиля.");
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
            egui::Window::new("Диагностический отчёт")
                .collapsible(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .default_width((ctx.screen_rect().width() - 60.).min(600.))
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(ctx.screen_rect().height() * 0.55)
                        .show(ui, |ui| {
                            ui.add(
                                egui::TextEdit::multiline(&mut report)
                                    .desired_width(ui.available_width())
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
                .default_width((ctx.screen_rect().width() - 60.).min(600.))
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(ctx.screen_rect().height() * 0.55)
                        .show(ui, |ui| {
                            ui.label(&summary);
                        });
                    close |= ui.button("Закрыть").clicked();
                });
            if !close {
                self.repair_result = Some(summary);
            }
        }

        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.log_path = None;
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
                .fixed_size([
                    (ctx.screen_rect().width() - 54.).min(760.),
                    ctx.screen_rect().height() * 0.66,
                ])
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(ctx.screen_rect().height() * 0.54)
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(&self.log_text)
                                    .color(theme.text)
                                    .size(12.5)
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
        editor::finish(ctx, editor::radius(&self.appearance));
        if self.appearance.get_opt("uiGlass") != Some("false") {
            let opacity = editor::percent(&self.appearance, "uiOpacity", 76, 40, 100) as f32 / 100.;
            self.glass.apply(ctx, opacity);
        }
    }
}

impl CollectiveApp {
    // When the user clicks through several landscapes quickly, start the next
    // fade with the colours currently on screen.
    fn display_palette(&mut self, ctx: &egui::Context, now: Instant) -> ThemePalette {
        let Some(last) = &self.applied_palette else {
            return self.palette.clone();
        };
        if self.reduce_motion || self.theme_name == CUSTOM || *last == self.palette {
            self.palette_fade = None;
            return self.palette.clone();
        }
        if self
            .palette_fade
            .as_ref()
            .is_none_or(|(_, target, _)| target != &self.palette)
        {
            self.palette_fade = Some((last.clone(), self.palette.clone(), now));
        }
        let (from, to, start) = self.palette_fade.as_ref().unwrap();
        let k = (now.duration_since(*start).as_secs_f32() * editor::speed(ctx) / 0.40).min(1.);
        let mix = |a, b| crate::theme::mix_rgb(a, b, k * k * (3. - 2. * k));
        ctx.request_repaint();
        ThemePalette {
            background: mix(from.background, to.background),
            surface: mix(from.surface, to.surface),
            text: mix(from.text, to.text),
            accent: mix(from.accent, to.accent),
        }
    }
}
