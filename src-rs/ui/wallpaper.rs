//! User-selected local wallpapers. Keep the current wallpaper while validating a
//! replacement, and only persist the choice once a real frame has arrived.
use super::*;
use std::path::Path;
mod decoder;

const EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "webp", "gif", "mp4", "m4v", "webm", "mkv", "mov", "avi",
];

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|v| v.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

struct Playback {
    file: PathBuf,
    stream: Option<decoder::Stream>,
    texture: Option<TextureHandle>,
    next: Instant,
    sampled: Option<Instant>,
    colors: Option<ThemePalette>,
}

impl Playback {
    fn new(file: PathBuf, ctx: &egui::Context) -> Result<Self, String> {
        if file.to_str().is_none() {
            return Err("Для обоев выбери файл с именем в UTF-8.".to_owned());
        }
        let stream = decoder::Stream::start(file.clone(), ctx.clone())?;
        Ok(Self {
            file,
            stream: Some(stream),
            texture: None,
            next: Instant::now(),
            sampled: None,
            colors: None,
        })
    }

    fn poll(&mut self, ctx: &egui::Context, playing: bool) -> Result<(), String> {
        let Some(stream) = &self.stream else {
            return Ok(());
        };
        let now = Instant::now();
        if self.texture.is_some() {
            if !playing {
                return Ok(());
            }
            if self.next > now {
                ctx.request_repaint_after(self.next - now);
                return Ok(());
            }
        }
        let frame = match stream.rx.try_recv() {
            Ok(frame) => frame?,
            Err(mpsc::TryRecvError::Empty) => {
                if self.texture.is_none() {
                    if self.next.elapsed() >= Duration::from_secs(20) {
                        return Err(
                            "Не удалось загрузить первый кадр за 20 секунд. Проверь файл обоев."
                                .into(),
                        );
                    }
                    ctx.request_repaint_after(Duration::from_secs(1));
                }
                return Ok(());
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.stream = None;
                return if self.texture.is_some() {
                    Ok(())
                } else {
                    Err("Не удалось загрузить обои.".into())
                };
            }
        };
        // Re-evaluate the palette occasionally for clips, never on every frame.
        if self
            .sampled
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(5))
        {
            let colors = crate::theme::from_image(&frame.image);
            if self.colors.as_ref().is_none_or(|c| {
                c.accent
                    .iter()
                    .zip(colors.accent)
                    .any(|(a, b)| a.abs_diff(b) > 20)
            }) {
                self.colors = Some(colors);
            }
            self.sampled = Some(now);
        }
        let options = egui::TextureOptions::LINEAR;
        if let Some(texture) = &mut self.texture {
            texture.set(frame.image, options);
        } else {
            self.texture = Some(ctx.load_texture("personal-wallpaper", frame.image, options));
        }
        if let Some(delay) = frame.duration {
            let delay = delay.div_f32(editor::speed(ctx));
            let expected = self.next + delay;
            self.next = if expected <= now || !playing {
                now + delay
            } else {
                expected
            };
            if playing {
                ctx.request_repaint_after(self.next.saturating_duration_since(now));
            }
        } else {
            self.stream = None;
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Wallpaper {
    active: Option<Playback>,
    pending: Option<Playback>,
    picker: Option<Receiver<Option<PathBuf>>>,
    failed: Option<PathBuf>,
    warning: Option<String>,
}

impl Wallpaper {
    pub fn texture(&self) -> Option<&TextureHandle> {
        self.active.as_ref()?.texture.as_ref()
    }
    pub fn colors(&self) -> Option<&ThemePalette> {
        self.active.as_ref()?.colors.as_ref()
    }
    fn choose(&mut self, ctx: &egui::Context, path: PathBuf) {
        self.warning = None;
        self.pending = None;
        match Playback::new(path, ctx) {
            Ok(player) => self.pending = Some(player),
            Err(err) => self.warning = Some(err),
        }
    }
}

impl CollectiveApp {
    pub(super) fn set_builtin(&mut self, world: &str) {
        self.wallpaper = Wallpaper::default();
        self.appearance.set("sceneWorld", world);
        self.save_appearance();
    }

    pub(super) fn update_wallpaper(&mut self, ctx: &egui::Context) {
        let visible = self.tab == Tab::Install
            || (self.tab == Tab::Settings
                && ctx.data(|d| d.get_temp::<usize>(Id::new("settings_page"))) == Some(1));
        let playing = visible
            && !self.reduce_motion
            && ctx.input(|i| i.focused && i.viewport().minimized != Some(true))
            && self.appearance.get_opt("wallpaperPaused") != Some("true");
        let p = &mut self.wallpaper;
        if let Some(rx) = &p.picker {
            match rx.try_recv() {
                Ok(selected) => {
                    p.picker = None;
                    if let Some(path) = selected {
                        p.choose(ctx, path);
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => p.picker = None,
            }
        }
        if visible
            && !self.accounts.open
            && self.error_queue.is_empty()
            && matches!(self.sheet, None | Some(Sheet::Scene))
            && self.prep_tasks == 0
            && self.review.is_none()
        {
            if let Some(path) = ctx.input(|i| {
                i.raw
                    .dropped_files
                    .iter()
                    .filter_map(|f| f.path.as_ref())
                    .find(|path| EXTENSIONS.contains(&extension(path).as_str()))
                    .cloned()
            }) {
                p.choose(ctx, path);
            }
        }
        let wanted = self
            .appearance
            .get_opt("sceneFile")
            .filter(|_| self.appearance.get_opt("sceneWorld") == Some("custom"))
            .map(Path::new);
        if p.active.as_ref().map(|a| a.file.as_path()) != wanted {
            p.active = None;
            if let Some(path) = wanted.filter(|path| Some(*path) != p.failed.as_deref()) {
                match Playback::new(path.to_path_buf(), ctx) {
                    Ok(player) => p.active = Some(player),
                    Err(message) => {
                        p.failed = Some(path.to_path_buf());
                        p.warning = Some(message);
                    }
                }
            }
        }
        if let Some(player) = &mut p.active {
            if let Err(message) = player.poll(ctx, playing) {
                p.failed = Some(player.file.clone());
                p.warning = Some(message);
                p.active = None;
            }
        }
        if let Some(player) = &mut p.pending {
            match player.poll(ctx, playing) {
                Err(message) => {
                    p.pending = None;
                    p.warning = Some(message.clone());
                    if matches!(self.sheet, Some(Sheet::Scene)) {
                        self.sheet = None;
                    }
                    self.show_error(message);
                    return;
                }
                Ok(()) if player.texture.is_some() => {
                    self.appearance
                        .set("sceneFile", player.file.to_string_lossy().to_string());
                    self.appearance.set("sceneWorld", "custom");
                    self.appearance.set("wallpaperPaused", "false");
                    p.active = p.pending.take();
                    p.failed = None;
                    p.warning = None;
                    self.save_appearance();
                }
                _ => {}
            }
        }
        if self.theme_name == crate::theme::SCENE
            && self.appearance.get_opt("sceneWorld") == Some("custom")
        {
            if let Some(palette) = self.wallpaper.colors() {
                self.palette = palette.clone();
            }
        }
    }

    pub(super) fn wallpaper_controls(&mut self, ui: &mut egui::Ui, t: &ResolvedTheme) {
        let path = self.appearance.get_opt("sceneFile").map(PathBuf::from);
        let selected = self.appearance.get_opt("sceneWorld") == Some("custom");
        let busy = self.wallpaper.picker.is_some() || self.wallpaper.pending.is_some();
        let label = if busy {
            "Загрузка…"
        } else if path.is_some() {
            "Заменить файл"
        } else {
            "Выбрать файл"
        };
        let (row, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 56.), egui::Sense::hover());
        let target = Rect::from_min_size(row.min, Vec2::new(78., 52.));
        let mut left = target.left();
        if let Some(texture) = self.wallpaper.texture() {
            egui::Image::new(texture)
                .uv(scene::cover_uv(
                    texture.size_vec2(),
                    target.size(),
                    false,
                    Vec2::ZERO,
                ))
                .rounding(9.)
                .paint_at(ui, target);
            left += 88.;
        }
        let mut rect = Rect::from_min_max(egui::pos2(left, row.top()), row.max);
        let button_width = if row.width() < 360. { 120. } else { 142. };
        let button = Rect::from_center_size(
            egui::pos2(row.right() - button_width / 2., row.center().y),
            Vec2::new(button_width, 38.),
        );
        rect.max.x = button.left() - 8.;
        let text = path
            .as_deref()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            .unwrap_or("Свои обои");
        let kind = path
            .as_deref()
            .map(extension)
            .unwrap_or_default()
            .to_uppercase();
        let desc = if selected && !kind.is_empty() && rect.width() < 130. {
            &kind
        } else if !selected && path.is_some() {
            "Последний файл"
        } else if selected {
            "Локальный файл"
        } else {
            "Фото, GIF или видео"
        };
        let click = ui.interact(rect, ui.id().with("apply-file"), egui::Sense::click());
        if let Some(path) = &path {
            if click
                .clone()
                .on_hover_text(path.display().to_string())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
                && !busy
            {
                self.wallpaper.choose(ui.ctx(), path.clone());
            }
        }
        let line_h = rect.height() / 2.;
        paint_combo_label(
            ui,
            Rect::from_min_size(rect.min, Vec2::new(rect.width(), line_h)),
            text,
            t.text,
        );
        paint_combo_label(
            ui,
            Rect::from_min_size(
                rect.min + Vec2::new(0., line_h - 3.),
                Vec2::new(rect.width(), line_h),
            ),
            desc,
            if path.is_some() && !selected {
                t.accent
            } else {
                t.muted
            },
        );
        if desktop::action(ui, button, "image-plus", label, t, true, false)
            .on_hover_text("PNG, JPG, WebP, GIF, MP4, MOV, WebM, MKV, AVI")
            .clicked()
            && !busy
        {
            let (tx, rx) = mpsc::channel();
            let ctx = ui.ctx().clone();
            self.wallpaper.picker = Some(rx);
            self.rt.spawn(async move {
                let file = rfd::AsyncFileDialog::new()
                    .set_title("Обои Collective Loader")
                    .add_filter("Изображения, GIF и видео", EXTENSIONS)
                    .pick_file()
                    .await;
                let _ = tx.send(file.map(|f| f.path().to_path_buf()));
                ctx.request_repaint();
            });
        }
        if path.is_some() {
            ui.horizontal_wrapped(|ui| {
                if selected
                    && self
                        .wallpaper
                        .active
                        .as_ref()
                        .is_some_and(|p| p.stream.is_some())
                    && !self.reduce_motion
                {
                    let paused = self.appearance.get_opt("wallpaperPaused") == Some("true");
                    if ui
                        .button(if paused {
                            "Продолжить"
                        } else {
                            "Пауза"
                        })
                        .clicked()
                    {
                        self.appearance
                            .set("wallpaperPaused", (!paused).to_string());
                        self.save_appearance();
                    }
                }
                if !selected && ui.button("Применить").clicked() {
                    if let Some(path) = &path {
                        self.wallpaper.choose(ui.ctx(), path.clone());
                    }
                }
                if ui
                    .button("Убрать")
                    .on_hover_text("Исходный файл останется на диске")
                    .clicked()
                {
                    self.appearance.remove("sceneFile");
                    if selected {
                        self.appearance.set("sceneWorld", "sakura");
                    }
                    self.wallpaper = Wallpaper::default();
                    self.save_appearance();
                }
            });
        }
        if let Some(message) = &self.wallpaper.warning {
            ui.label(RichText::new(message).color(t.accent).size(12.));
        }
    }
}
