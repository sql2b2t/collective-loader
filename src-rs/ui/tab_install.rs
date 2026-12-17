//! Home, profile selection and launch controls.
use super::desktop::{action, area, text};
use super::*;
use egui::{pos2, vec2, Align2, Sense, Ui};

fn selector(
    ui: &mut Ui,
    rect: Rect,
    icon: &str,
    label: &str,
    current: &str,
    options: &[&str],
    t: &ResolvedTheme,
) -> Option<String> {
    let id = ui.make_persistent_id(label);
    let response = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if response.clicked() {
        ui.memory_mut(|m| m.toggle_popup(id));
    }
    let active = ui.memory(|m| m.is_popup_open(id));
    let hover = ui.ctx().animate_bool_with_time(
        id.with("over"),
        response.hovered() || active,
        ui.style().animation_time,
    );
    ui.painter()
        .rect_filled(rect, 13., lerp_color(t.surface, t.selected, hover * 0.4));
    ui.painter().rect_stroke(
        rect,
        13.,
        Stroke::new(
            1_f32,
            lerp_color(lerp_color(t.surface, t.text, 0.10), t.accent, hover),
        ),
    );
    let small = rect.width() < 222.;
    let start = rect.left() + if small { 12. } else { 55. };
    let center = rect.center().y;
    if !small {
        glyph(
            ui,
            icon,
            area(pos2(rect.left() + 30., center), 22.),
            lerp_color(t.muted, t.accent, 0.38),
        );
    }
    let paint = ui
        .painter()
        .with_clip_rect(Rect::from_min_max(rect.min, rect.max - vec2(27., 0.)));
    paint.text(
        pos2(start, center - 12.),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(if small { 11. } else { 13. }),
        t.muted,
    );
    paint.text(
        pos2(start, center + 11.),
        Align2::LEFT_CENTER,
        current,
        bold_font(if small { 13. } else { 15. }),
        t.text,
    );
    glyph(
        ui,
        if active { "chevron-up" } else { "chevron-down" },
        area(pos2(rect.right() - 19., center), 16.),
        t.muted,
    );
    let mut result = None;
    egui::popup_above_or_below_widget(
        ui,
        id,
        &response,
        egui::AboveOrBelow::Above,
        egui::PopupCloseBehavior::CloseOnClick,
        |ui| {
            ui.set_width((rect.width() - 36.).max(146.));
            egui::ScrollArea::vertical()
                .max_height(225.)
                .show(ui, |ui| {
                    for option in options {
                        if ui
                            .add_sized(
                                [ui.available_width(), 32.],
                                egui::Button::new(*option)
                                    .selected(*option == current)
                                    .truncate(),
                            )
                            .on_hover_text(*option)
                            .clicked()
                        {
                            result = Some(option.to_string());
                            ui.memory_mut(|m| m.close_popup())
                        }
                    }
                });
        },
    );
    result
}

impl CollectiveApp {
    pub(super) fn render_install_tab(&mut self, ui: &mut Ui, t: &ResolvedTheme) {
        let r = ui.max_rect();
        let small = r.width() < 695.;
        let short = r.height() < 435.;
        let gap = if small || short { 9. } else { 20. };
        let field_h = if short {
            54.
        } else if small {
            64.
        } else {
            74.
        };
        let play_h = if short { 44. } else { 56. };
        let tools_h = if short { 42. } else { 72. };
        let mut scene = r;
        scene.max.y -= field_h + tools_h + gap + if small { play_h + 10. } else { 0. };
        self.paint_scene(ui, scene);
        let entering = motion::glide(
            ui.ctx(),
            Id::new("launch_panel"),
            self.launch_stage.is_some() as u8 as f32,
            18.,
            self.reduce_motion,
        );
        if entering > 0.001 {
            self.launch_panel(ui, scene, t, entering);
        }
        if entering < 0.7 {
            let mut layer = ui.new_child(egui::UiBuilder::new().max_rect(scene));
            layer.set_opacity(1. - entering);
            let ui = &layer;
            let x = scene.left() + if small { 18. } else { 32. };
            let y = scene.bottom() - if small || short { 24. } else { 45. };
            let size = (scene.width() * 0.088)
                .min((scene.height() * 0.3).clamp(23., 60.))
                .min(62.);
            let white = Color32::from_rgb(252, 245, 250);
            text(
                ui,
                pos2(x, y - 17.),
                Align2::LEFT_BOTTOM,
                APP_TITLE,
                bold_font(size),
                white,
            );
            text(
                ui,
                pos2(x, y),
                Align2::LEFT_CENTER,
                &format!("Minecraft {} · Fabric", self.selected_mc),
                FontId::proportional(if small { 13. } else { 17. }),
                white,
            );
            let picker = area(scene.right_top() + vec2(-38., 38.), 41.);
            ui.painter()
                .rect_filled(picker, 12., Color32::from_black_alpha(115));
            ui.painter().rect_stroke(
                picker,
                12.,
                Stroke::new(1_f32, Color32::from_white_alpha(48)),
            );
            let icon = match self.appearance.get_opt(
                if self.appearance.get_opt("sceneWorld") == Some("custom") {
                    "sceneFilePhase"
                } else {
                    "scenePhase"
                },
            ) {
                Some("night") => "moon",
                Some("dusk") => "sunset",
                Some("day") => "sun",
                _ => "sun-moon",
            };
            if action(ui, picker, icon, "", t, false, false)
                .on_hover_text("Сменить пейзаж")
                .clicked()
            {
                self.sheet = Some(Sheet::Scene)
            }
        }
        let control_y = scene.bottom() + gap;
        let width = if small {
            (r.width() - 10.) / 2.
        } else {
            (r.width() - 24.) / 3.06
        };
        let profile_rect = Rect::from_min_size(pos2(r.left(), control_y), vec2(width, field_h));
        let version_rect = profile_rect.translate(vec2(width + if small { 10. } else { 12. }, 0.));
        let play = if small {
            Rect::from_min_size(
                pos2(r.left(), profile_rect.bottom() + 10.),
                vec2(r.width(), play_h),
            )
        } else {
            Rect::from_min_max(
                pos2(version_rect.right() + 12., control_y),
                pos2(r.right(), profile_rect.bottom()),
            )
        };
        let mut inputs =
            ui.new_child(egui::UiBuilder::new().max_rect(profile_rect.union(version_rect)));
        if self.prep_tasks != 0 {
            inputs.disable()
        }
        let mut profiles = vec![DEFAULT_PROFILE];
        profiles.extend(self.profiles.iter().map(String::as_str));
        let profile = if self.selected_profile.is_empty() {
            DEFAULT_PROFILE
        } else {
            &self.selected_profile
        };
        if let Some(selected) = selector(
            &mut inputs,
            profile_rect,
            "user",
            "Профиль",
            profile,
            &profiles,
            t,
        ) {
            self.select_profile(if selected == DEFAULT_PROFILE {
                String::new()
            } else {
                selected
            });
        }
        let versions: Vec<_> = TARGETS.iter().map(|target| target.mc).collect();
        if let Some(mc) = selector(
            &mut inputs,
            version_rect,
            "blocks",
            "Версия клиента",
            &self.selected_mc,
            &versions,
            t,
        ) {
            self.change_minecraft_version(mc);
        }
        self.play_button(ui, play, t);
        let tools = Rect::from_min_max(pos2(r.left(), play.bottom()), r.max);
        for (i, (icon, label, sheet)) in [
            ("files", "Профили", Some(Sheet::Profiles)),
            ("folder", "Установка", Some(Sheet::Install)),
            ("refresh-cw", "Обновления", Some(Sheet::Updates)),
            ("terminal", "Журнал", None),
        ]
        .iter()
        .enumerate()
        {
            let w = tools.width() / 4.;
            let rect = Rect::from_center_size(
                pos2(tools.left() + (i as f32 + 0.5) * w, tools.center().y),
                vec2(w - 2., tools.height().min(44.)),
            );
            if i != 0 {
                ui.painter().vline(
                    rect.left() - 1.,
                    rect.center().y - 10.0..=rect.center().y + 10.,
                    Stroke::new(1_f32, lerp_color(t.background, t.text, 0.11)),
                );
            }
            if action(ui, rect, icon, label, t, false, false).clicked() {
                if let Some(page) = sheet {
                    self.sheet = Some(*page)
                } else {
                    self.logs()
                }
            }
            if i == 2 && (self.client_update.is_some() || self.loader_update.is_some()) {
                ui.painter()
                    .circle_filled(rect.right_top() + vec2(-8., 7.), 3., t.accent);
            }
        }
    }

    fn launch_panel(&self, ui: &Ui, scene: Rect, t: &ResolvedTheme, entering: f32) {
        let Some(stage) = self.launch_stage else {
            return;
        };
        let paint = ui.painter().with_clip_rect(scene);
        paint.rect_filled(
            scene,
            22.,
            Color32::from_black_alpha((154. * entering) as u8),
        );
        let center = scene.center() + vec2(0., (1. - entering) * 15.);
        let white = Color32::WHITE.gamma_multiply(entering);
        let compact = scene.height() < 205.;
        if !compact {
            if let Some(logo) = &self.logo_tex {
                let size = (scene.height() * 0.36).min(142.) * (0.8 + 0.2 * entering);
                paint.image(
                    logo.id(),
                    area(center - vec2(0., size * 0.52), size),
                    Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
                    white,
                );
            }
        }
        let title = center + vec2(0., if compact { -26. } else { 25. });
        paint.text(
            title,
            Align2::CENTER_CENTER,
            APP_TITLE,
            bold_font(if compact { 19. } else { 28. }),
            white,
        );
        let bar = Rect::from_center_size(
            title + vec2(0., 30.),
            vec2((scene.width() - 54.).min(385.), 6.),
        );
        paint.rect_filled(bar, 3., Color32::from_white_alpha((48. * entering) as u8));
        let fraction = motion::glide(
            ui.ctx(),
            Id::new("launch_meter"),
            self.dl_progress.unwrap_or_default().clamp(0., 1.),
            22.,
            self.reduce_motion || self.dl_progress.is_none(),
        );
        let mut fill = bar;
        if let Some(value) = self.dl_progress {
            fill.max.x = bar.left() + bar.width() * fraction;
            paint.text(
                bar.right_bottom() + vec2(0., 10.),
                Align2::RIGHT_TOP,
                format!("{:.0}%", value * 100.),
                FontId::proportional(13.),
                white,
            );
        } else if !self.reduce_motion {
            let k = (self.shader_time * 0.65).fract();
            let x = bar.left() + bar.width() * (1.3 * k - 0.3);
            fill.min.x = x.max(bar.left());
            fill.max.x = (x + bar.width() * 0.3).min(bar.right());
            ui.ctx().request_repaint_after(Duration::from_millis(16));
        }
        paint.rect_filled(fill, 3., t.accent.gamma_multiply(entering));
        paint.text(
            bar.left_bottom() + vec2(0., 10.),
            Align2::LEFT_TOP,
            stage.label(),
            FontId::proportional(14.),
            white,
        );
    }

    fn play_button(&mut self, ui: &Ui, rect: Rect, t: &ResolvedTheme) {
        let cancel = self
            .preparation
            .as_ref()
            .is_some_and(Preparation::cancellable);
        let enabled = cancel || self.prep_tasks == 0;
        let label = if cancel {
            "Отмена"
        } else if let Some(stage) = self.launch_stage {
            stage.label()
        } else if self.offline_launch {
            "Играть офлайн"
        } else if self.profile_installed {
            "Играть"
        } else {
            "Установить и играть"
        };
        let response = ui.interact(
            rect,
            ui.id().with("play"),
            if enabled {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        let hover = ui.ctx().animate_bool_with_time(
            response.id.with("hover"),
            response.hovered() && enabled,
            if self.reduce_motion {
                0.
            } else {
                0.22 / editor::speed(ui.ctx())
            },
        );
        let down = ui.ctx().animate_bool_with_time(
            response.id.with("down"),
            response.is_pointer_button_down_on(),
            if self.reduce_motion {
                0.
            } else {
                0.10 / editor::speed(ui.ctx())
            },
        );
        let shape = rect
            .shrink(down * 2.)
            .translate(vec2(0., if self.reduce_motion { 0. } else { -2. * hover }));
        if !self.reduce_motion && hover > 0. {
            for n in 1..=5 {
                ui.painter().rect_filled(
                    shape.expand(n as f32 * 1.6),
                    13. + n as f32,
                    t.accent.gamma_multiply(hover * 0.036),
                );
            }
        }
        ui.painter().rect_filled(
            shape,
            13.,
            if enabled {
                lerp_color(t.accent, t.accent_hover, hover)
            } else {
                t.accent_disabled
            },
        );
        if enabled && !self.reduce_motion {
            let time = (self.shader_time / 5.2).fract();
            if time > 0.55 {
                let w = shape.width() * 0.16;
                let x = egui::lerp(shape.left() - w..=shape.right() + w, (time - 0.55) / 0.45);
                let mut shine = egui::Mesh::default();
                for (offset, alpha) in [(-w, 0), (0., 56), (w, 0)] {
                    for y in [shape.top(), shape.bottom()] {
                        let skew = (shape.center().y - y) * 0.28;
                        let fade = ((x - shape.left()).min(shape.right() - x) / w).clamp(0., 1.);
                        shine.colored_vertex(
                            pos2(x + offset + skew, y),
                            Color32::from_white_alpha((alpha as f32 * fade) as u8),
                        );
                    }
                }
                for i in [0_u32, 2] {
                    shine.add_triangle(i, i + 1, i + 2);
                    shine.add_triangle(i + 1, i + 2, i + 3);
                }
                ui.painter()
                    .with_clip_rect(shape.shrink2(vec2(12., 0.)))
                    .add(Shape::mesh(shine));
            }
        }
        let font = bold_font(if label.chars().count() > 13 {
            (rect.width() / 14.).clamp(13., 18.)
        } else {
            21.
        });
        let w = ui
            .painter()
            .layout_no_wrap(label.into(), font.clone(), t.on_accent)
            .size()
            .x;
        let center = shape.center();
        let p = center - vec2(w / 2. + 8. - hover * 2., 0.);
        if cancel {
            glyph(ui, "x", area(p, 20.), t.on_accent)
        } else {
            ui.painter().add(Shape::convex_polygon(
                vec![p + vec2(-6., -9.), p + vec2(8., 0.), p + vec2(-6., 9.)],
                t.on_accent,
                Stroke::NONE,
            ));
        }
        text(
            ui,
            center + vec2(13., 0.),
            Align2::CENTER_CENTER,
            label,
            font,
            t.on_accent,
        );
        if enabled
            && response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
        {
            if let Some(prep) = &self.preparation {
                if prep.cancel() {
                    self.status = "Отменяем подготовку…".into()
                }
            } else if self.install_dir.trim().is_empty() {
                self.sheet = Some(Sheet::Install)
            } else {
                self.start_install(false)
            }
        }
    }
}
