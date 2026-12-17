//! Non-blocking introduction and game preparation overlay.
use super::*;

pub(super) struct Startup {
    intro_done: bool,
    intro_time: f32,
    was_preparing: bool,
    hidden: bool,
    animation_time: f32,
}

impl Default for Startup {
    fn default() -> Self {
        Self {
            intro_done: false,
            intro_time: 0.0,
            was_preparing: false,
            hidden: false,
            animation_time: 0.0,
        }
    }
}

impl CollectiveApp {
    pub(super) fn startup_overlay(&mut self, ctx: &egui::Context, t: &ResolvedTheme) {
        let preparing = self.preparation.is_some() && self.launch_stage.is_some();
        if preparing && !self.startup.was_preparing {
            self.startup.hidden = false;
            self.startup.intro_done = true;
            self.startup.animation_time = 0.0;
        }
        self.startup.was_preparing = preparing;
        if self.reduce_motion || self.smoke_frames.is_some() {
            self.startup.intro_done = true;
        }
        let intro = !self.startup.intro_done && !preparing;
        if (!intro && !preparing) || (preparing && self.startup.hidden) {
            return;
        }
        // Do not cover dialogs, especially the compatibility confirmation awaited by
        // the preparation worker. Resume automatically once the dialog is closed.
        if self.catalog.detail.is_some()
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
            || self.confirm_mod_rollback.is_some()
        {
            return;
        }
        let dt = ctx.input(|i| i.stable_dt.min(0.06));
        let speed = super::editor::speed(ctx).max(0.01);
        if !self.reduce_motion {
            self.startup.animation_time += dt * speed;
            if intro {
                self.startup.intro_time += dt * speed;
                if self.startup.intro_time >= 1.65 {
                    self.startup.intro_done = true;
                    return;
                }
            }
            ctx.request_repaint_after(Duration::from_millis(16));
        }
        let time = self.startup.animation_time;
        let screen = ctx.screen_rect();
        let compact = screen.width() < 520.0 || screen.height() < 560.0;
        let entering = if self.reduce_motion {
            1.0
        } else {
            (time / 0.45).clamp(0.0, 1.0)
        };
        let entering = 1.0 - (1.0 - entering).powi(3);
        let fade = if intro {
            ((1.65 - self.startup.intro_time) / 0.28).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let alpha = entering * fade;
        let mut skip = intro
            && ctx.input(|i| i.key_pressed(egui::Key::Escape) || i.key_pressed(egui::Key::Enter));
        let mut hide = false;
        let mut cancel = false;
        egui::Area::new(Id::new("startup_overlay"))
            .order(egui::Order::Middle)
            .movable(false)
            .fade_in(false)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                ui.set_min_size(screen.size());
                let rect = Rect::from_min_size(ui.min_rect().min, screen.size());
                let response = ui.interact(rect, Id::new("startup_backdrop"), egui::Sense::click());
                if intro && response.clicked() {
                    skip = true;
                }
                let p = ui.painter().with_clip_rect(rect);
                p.rect_filled(
                    rect,
                    if self.custom_chrome { 21.0 } else { 0.0 },
                    t.background.gamma_multiply(fade),
                );
                let center = rect.center();
                let radius = rect.width().min(rect.height()) * 0.42;
                let halo = if self.reduce_motion {
                    1.
                } else {
                    1. + 0.065 * (time * 2.3).sin()
                };
                let glow_center = center - Vec2::new(0., if compact { 65. } else { 80. });
                let accent = [t.accent.r(), t.accent.g(), t.accent.b()];
                scene::soft_ellipse(
                    &p,
                    glow_center,
                    Vec2::new(radius * 0.88, radius * 0.7) * halo,
                    accent,
                    (5. * alpha) as u8,
                );
                for i in 0..36 {
                    let seed = i as f32;
                    let angle = seed * 2.399_963
                        + if self.reduce_motion {
                            0.0
                        } else {
                            time * (0.035 + (seed % 3.0) * 0.012)
                        };
                    let distance = radius * (0.49 + ((seed * 0.618_034).fract()) * 0.65);
                    let pos =
                        center + Vec2::new(angle.cos() * distance, angle.sin() * distance * 0.7);
                    let glow = if self.reduce_motion {
                        0.45
                    } else {
                        0.35 + 0.2 * (time * 1.4 + seed).sin()
                    };
                    p.circle_filled(
                        pos,
                        1.0 + (seed % 3.0) * 0.5,
                        t.accent.gamma_multiply(glow * alpha),
                    );
                }
                let logo_size = if compact { 92.0 } else { 128.0 };
                let top = center.y - if compact { 125.0 } else { 155.0 } + (1.0 - entering) * 14.0;
                let logo_rect = Rect::from_center_size(
                    Pos2::new(center.x, top + logo_size * 0.5),
                    Vec2::splat(logo_size),
                );
                if let Some(logo) = &self.logo_tex {
                    p.image(
                        logo.id(),
                        logo_rect,
                        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                        Color32::WHITE.gamma_multiply(alpha),
                    );
                }
                let title_y = logo_rect.bottom() + 24.0;
                p.text(
                    Pos2::new(center.x, title_y),
                    egui::Align2::CENTER_CENTER,
                    APP_TITLE,
                    bold_font(if compact { 22.0 } else { 28.0 }),
                    t.text.gamma_multiply(alpha),
                );
                if intro {
                    let progress = (self.startup.intro_time / 1.36).min(1.);
                    let progress = progress * progress * (3. - 2. * progress);
                    let bar = Rect::from_center_size(
                        Pos2::new(center.x, title_y + 37.),
                        Vec2::new(if compact { 160. } else { 222. }, 4.),
                    );
                    p.rect_filled(bar, 2., t.surface.gamma_multiply(alpha));
                    let end = bar.left() + bar.width() * progress;
                    p.rect_filled(
                        Rect::from_min_max(bar.min, Pos2::new(end, bar.bottom())),
                        2.,
                        t.accent.gamma_multiply(alpha),
                    );
                    p.text(
                        Pos2::new(center.x, title_y + 65.0),
                        egui::Align2::CENTER_CENTER,
                        "Нажми, чтобы пропустить",
                        FontId::proportional(12.0),
                        t.muted.gamma_multiply(alpha),
                    );
                } else {
                    let width = (rect.width() - 64.0).clamp(120.0, 390.0);
                    let bar = Rect::from_center_size(
                        Pos2::new(center.x, title_y + 55.0),
                        Vec2::new(width, 6.0),
                    );
                    p.rect_filled(bar, 3.0, t.track_idle);
                    if let Some(value) = self.dl_progress.filter(|v| v.is_finite()) {
                        let fraction = motion::glide(
                            ctx,
                            Id::new("startup_progress"),
                            value.clamp(0.0, 1.0),
                            10.0,
                            self.reduce_motion,
                        )
                        .clamp(0.0, 1.0);
                        if fraction > 0.0 {
                            p.rect_filled(
                                Rect::from_min_max(
                                    bar.min,
                                    Pos2::new(bar.left() + bar.width() * fraction, bar.bottom()),
                                ),
                                3.0,
                                t.accent,
                            );
                        }
                    } else if !self.reduce_motion {
                        let x = (time * 0.55).fract() * 1.3 - 0.3;
                        let left = (bar.left() + bar.width() * x).max(bar.left());
                        let right = (bar.left() + bar.width() * (x + 0.3)).min(bar.right());
                        if right > left {
                            p.rect_filled(
                                Rect::from_min_max(
                                    Pos2::new(left, bar.top()),
                                    Pos2::new(right, bar.bottom()),
                                ),
                                3.0,
                                t.accent,
                            );
                        }
                    }
                    let label = self
                        .launch_stage
                        .map(LaunchStage::label)
                        .unwrap_or("Подготовка игры…");
                    let stage = if let Some(value) = self.dl_progress.filter(|v| v.is_finite()) {
                        format!(
                            "{}  ·  {:.0}%",
                            label.trim_end_matches('…'),
                            value.clamp(0., 1.) * 100.
                        )
                    } else {
                        label.to_owned()
                    };
                    p.text(
                        Pos2::new(center.x, bar.bottom() + 20.0),
                        egui::Align2::CENTER_CENTER,
                        &stage,
                        FontId::proportional(14.0),
                        t.text,
                    );
                    let status = self.status.lines().next().unwrap_or("");
                    if !status.is_empty() && status != label {
                        let status_rect = Rect::from_center_size(
                            Pos2::new(center.x, bar.bottom() + 42.0),
                            Vec2::new(width, 20.0),
                        );
                        p.with_clip_rect(status_rect).text(
                            status_rect.center(),
                            egui::Align2::CENTER_CENTER,
                            status,
                            FontId::proportional(12.0),
                            t.muted,
                        );
                    }
                    let y = bar.bottom() + 62.0;
                    let gap = 8.0;
                    let button_width = ((width - gap) * 0.5).min(160.0);
                    let start = center.x - button_width - gap * 0.5;
                    let cancellable = self
                        .preparation
                        .as_ref()
                        .is_some_and(Preparation::cancellable);
                    cancel = ui
                        .put(
                            Rect::from_min_size(Pos2::new(start, y), Vec2::new(button_width, 38.0)),
                            egui::Button::new("Отмена").sense(if cancellable {
                                egui::Sense::click()
                            } else {
                                egui::Sense::hover()
                            }),
                        )
                        .clicked()
                        && cancellable;
                    hide = ui
                        .put(
                            Rect::from_min_size(
                                Pos2::new(center.x + gap * 0.5, y),
                                Vec2::new(button_width, 38.0),
                            ),
                            egui::Button::new("В фоновый режим"),
                        )
                        .clicked();
                }
            });
        if skip {
            self.startup.intro_done = true;
        }
        if hide {
            self.startup.hidden = true;
        }
        if cancel {
            if let Some(prep) = &self.preparation {
                if prep.cancel() {
                    self.status = "Отменяем подготовку…".into();
                }
            }
        }
    }
}
