use super::desktop::{action, area, text};
use super::*;
use egui::{pos2, vec2, Align2, Sense, Ui, UiBuilder};

fn line(ui: &Ui, r: Rect, y: f32, t: &ResolvedTheme) {
    ui.painter().hline(
        r.x_range(),
        y,
        Stroke::new(1.0_f32, lerp_color(t.background, t.text, 0.10)),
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

impl CollectiveApp {
    pub(super) fn diagnostics(&mut self, ui: &mut Ui, t: &ResolvedTheme) {
        let compact = ui.available_width() < 740.;
        egui::ScrollArea::vertical()
            .id_salt("diagnostics")
            .show(ui, |ui| {
                let header_h = if compact { 118.0 } else { 82.0 };
                let (header, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), header_h), Sense::hover());
                text(
                    ui,
                    pos2(header.left(), header.top() + 24.0),
                    Align2::LEFT_CENTER,
                    "Диагностика",
                    bold_font(if compact { 22.0 } else { 28.0 }),
                    t.text,
                );
                let log_rect = Rect::from_min_size(
                    pos2(header.right() - 100.0, header.top() + 4.0),
                    vec2(100.0, 40.0),
                );
                if action(ui, log_rect, "terminal", "Журнал", t, false, false).clicked() {
                    self.logs();
                }
                let segment_w = if compact {
                    (header.width() - 4.0).min(260.0)
                } else {
                    240.0
                };
                let segment_x = if compact {
                    header.left()
                } else {
                    header.right() - 100.0 - 12.0 - segment_w
                };
                let segment_y = header.top() + if compact { 58.0 } else { 5.0 };
                let segment =
                    Rect::from_min_size(pos2(segment_x, segment_y), vec2(segment_w, 38.0));
                ui.painter().rect_filled(segment, 10.0, t.surface);
                let k = ui.ctx().animate_bool_with_time(
                    ui.id().with("health_tab"),
                    self.health.system_tab,
                    ui.style().animation_time,
                );
                let selected = Rect::from_min_size(
                    pos2(
                        segment.left() + 3.0 + k * (segment.width() / 2.0),
                        segment.top() + 3.0,
                    ),
                    vec2(segment.width() / 2.0 - 6.0, segment.height() - 6.0),
                );
                ui.painter().rect_filled(selected, 8.0, t.selected);
                for (i, label) in ["Проверка", "Система"].iter().enumerate() {
                    let rect = Rect::from_min_size(
                        pos2(
                            segment.left() + i as f32 * segment.width() / 2.0,
                            segment.top(),
                        ),
                        vec2(segment.width() / 2.0, segment.height()),
                    );
                    if ui
                        .interact(rect, ui.id().with(("health_segment", i)), Sense::click())
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        self.health.system_tab = i == 1;
                    }
                    text(
                        ui,
                        rect.center(),
                        Align2::CENTER_CENTER,
                        label,
                        FontId::proportional(13.0),
                        if self.health.system_tab == (i == 1) {
                            t.text
                        } else {
                            t.muted
                        },
                    );
                }
                let profile = if self.selected_profile.is_empty() {
                    "Основной"
                } else {
                    self.selected_profile.as_str()
                };
                if !compact {
                    text(
                        ui,
                        pos2(header.left(), header.bottom() - 12.0),
                        Align2::LEFT_CENTER,
                        &format!("{profile} · Minecraft {} · Fabric", self.selected_mc),
                        FontId::proportional(14.0),
                        t.muted,
                    );
                }
                line(ui, header, header.bottom() - 1.0, t);
                if self.health.system_tab {
                    self.health_panel(ui, t);
                    return;
                }
                let cols = if compact { 1 } else { 3 };
                let gap = 12.;
                let h = if compact { 531. } else { 370. };
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
                let y = r.top() - 100.0;
                let x = r.left();
                let count = self.installed_mods.iter().filter(|m| m.enabled).count();
                let metrics = [
                    (
                        "blocks",
                        "Клиент",
                        if self.profile_installed {
                            "Установлен"
                        } else {
                            "Не установлен"
                        }
                        .to_owned(),
                    ),
                    (
                        "coffee",
                        "Java",
                        if self.java_mode_custom {
                            "Вручную"
                        } else {
                            "Автопоиск"
                        }
                        .to_owned(),
                    ),
                    ("memory-stick", "Память", format!("{} МБ", self.ram_mb)),
                    ("puzzle", "Активные моды", count.to_string()),
                ];
                for (i, (icon, label, value)) in metrics.iter().enumerate() {
                    let cx = x + (i % 2) as f32 * (r.width() / 2. + 4.);
                    let cy = y + 144. + (i / 2) as f32 * 76.;
                    let offset = if compact { 37. } else { 54. };
                    let center = pos2(cx + offset * 0.38, cy);
                    ui.painter()
                        .rect_filled(area(center, offset * 0.75), 10., t.surface);
                    glyph(
                        ui,
                        icon,
                        area(center, if compact { 16. } else { 20. }),
                        t.accent,
                    );
                    text(
                        ui,
                        pos2(cx + offset, cy - 12.),
                        Align2::LEFT_CENTER,
                        label,
                        FontId::proportional(if compact { 11. } else { 13. }),
                        t.muted,
                    );
                    text(
                        ui,
                        pos2(cx + offset, cy + 11.),
                        Align2::LEFT_CENTER,
                        value,
                        bold_font(if compact { 12. } else { 16. }),
                        t.text,
                    );
                }
                line(ui, r, y + 266., t);
                let row_w = (r.width() - gap * (cols - 1) as f32) / cols as f32;
                let block = if compact { 151. } else { 55. };
                let title_y = y + 282. + block + 25.;
                text(
                    ui,
                    pos2(x, title_y),
                    Align2::LEFT_CENTER,
                    "Если игра вылетает",
                    bold_font(18.),
                    t.text,
                );
                for (i, (icon, label)) in [
                    ("copy", "Отчёт"),
                    ("wrench", "Проверить и восстановить"),
                    ("activity", "Проверить моды"),
                    ("shield-check", "Без пользовательских модов"),
                    ("search", "Найти проблемный мод"),
                    ("history", "Вернуть рабочий набор"),
                ]
                .iter()
                .enumerate()
                {
                    let top = if i < 3 { y + 282. } else { title_y + 25. };
                    let rect = Rect::from_min_size(
                        pos2(
                            x + (i % cols) as f32 * (row_w + gap),
                            top + ((i % 3) / cols) as f32 * 50.,
                        ),
                        vec2(row_w, if compact { 42. } else { 48. }),
                    );
                    let enabled = i == 0 || self.prep_tasks == 0;
                    let mut row = child(ui, rect, label);
                    if !enabled {
                        row.disable()
                    }
                    if action(&row, rect, icon, label, t, true, i == 2).clicked() {
                        match i {
                            0 => {
                                let root = self.mods_root_dir();
                                let source = ReportSource {
                                    minecraft: self.selected_mc.clone(),
                                    log: launcher::latest_game_log(&root.join(&self.selected_mc)),
                                    profile_root: root,
                                    java_major: None,
                                    username: self.username.clone(),
                                    isolated: false,
                                    finding: None,
                                };
                                let tx = self.tx.clone();
                                self.rt.spawn_blocking(move || {
                                    tx.send(UiEvent::DiagnosticReady(source.format("")))
                                });
                            }
                            1 => self.start_install(true),
                            2 => self.inspect_mods(),
                            3 => self.start_game(false, true),
                            4 if self.installed_mods.iter().any(|m| !m.managed && m.enabled) => {
                                self.probe = Some(crate::recovery::Probe::new(
                                    self.mods_root_dir(),
                                    self.selected_mc.clone(),
                                    &self.installed_mods,
                                ))
                            }
                            4 => self.show_error(
                                "Для поиска нужен хотя бы один включённый пользовательский мод.",
                            ),
                            _ => self.restore_mods(),
                        }
                    }
                }
            });
    }
}

use eframe::glow::HasContext;

#[derive(Default)]
pub(super) struct Health {
    gpu: Option<String>,
    system_tab: bool,
    cpu_history: VecDeque<f32>,
    sample: Sample,
    receiver: Option<Receiver<Sample>>,
    requested: Option<Instant>,
    history: VecDeque<f32>,
    cpu_ticks: Option<(u64, u64)>,
    cleanup_receiver: Option<Receiver<Result<(u64, usize), String>>>,
    cleanup_requested: Option<Instant>,
    cleanup_size: Option<(u64, usize)>,
    cleanup_result: Option<String>,
    cleanup_running: bool,
    cleanup_confirm: bool,
}

#[derive(Default)]
struct Sample {
    total_mb: Option<u64>,
    available_mb: Option<u64>,
    cpu_name: Option<String>,
    ticks: Option<(u64, u64)>,
    cpu_percent: Option<f32>,
}

impl Health {
    pub(super) fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let gpu = cc
            .gl
            .as_ref()
            .map(|gl| unsafe { gl.get_parameter_string(eframe::glow::RENDERER) })
            .filter(|name| !name.trim().is_empty());
        Self {
            gpu,
            ..Self::default()
        }
    }

    pub(super) fn sample_usage(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.receiver {
            match rx.try_recv() {
                Ok(mut sample) => {
                    if let (Some((total, idle)), Some((old_total, old_idle))) =
                        (sample.ticks, self.cpu_ticks)
                    {
                        let delta = total.saturating_sub(old_total);
                        if delta > 0 {
                            sample.cpu_percent = Some(
                                (1.0 - idle.saturating_sub(old_idle) as f32 / delta as f32)
                                    .clamp(0.0, 1.0),
                            );
                        }
                    }
                    if let Some(cpu) = sample.cpu_percent {
                        self.cpu_history.push_back(cpu);
                        while self.cpu_history.len() > 60 {
                            self.cpu_history.pop_front();
                        }
                    }
                    self.cpu_ticks = sample.ticks;
                    if let (Some(total), Some(available)) = (sample.total_mb, sample.available_mb) {
                        if total > 0 {
                            self.history
                                .push_back((1.0 - available as f32 / total as f32).clamp(0.0, 1.0));
                            while self.history.len() > 60 {
                                self.history.pop_front();
                            }
                        }
                    }
                    self.sample = sample;
                    self.receiver = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => self.receiver = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if self.receiver.is_none()
            && self
                .requested
                .is_none_or(|at| at.elapsed() >= Duration::from_secs(3))
        {
            let (tx, rx) = mpsc::channel();
            self.receiver = Some(rx);
            self.requested = Some(Instant::now());
            let repaint = ctx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(read_sample());
                repaint.request_repaint();
            });
        }
        ctx.request_repaint_after(Duration::from_secs(3));
    }

    fn poll_cache(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.cleanup_receiver {
            match rx.try_recv() {
                Ok(result) => {
                    if self.cleanup_running {
                        self.cleanup_result = Some(match result {
                            Ok((bytes, count)) => format!(
                                "Удалено файлов: {count} · {:.1} МБ",
                                bytes as f64 / 1_048_576.0
                            ),
                            Err(e) => e,
                        });
                        self.cleanup_requested = None;
                    } else {
                        match result {
                            Ok(size) => self.cleanup_size = Some(size),
                            Err(e) => self.cleanup_result = Some(e),
                        }
                    }
                    self.cleanup_running = false;
                    self.cleanup_receiver = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.cleanup_receiver = None;
                    self.cleanup_running = false;
                    self.cleanup_result = Some("Не удалось проверить кэш".into());
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if self.cleanup_receiver.is_none()
            && self
                .cleanup_requested
                .is_none_or(|at| at.elapsed() >= Duration::from_secs(30))
        {
            self.cleanup_requested = Some(Instant::now());
            self.start_cleanup(false, ctx);
        }
        ctx.request_repaint_after(Duration::from_secs(1));
    }
    fn start_cleanup(&mut self, remove: bool, ctx: &egui::Context) {
        let repaint = ctx.clone();
        let (tx, rx) = mpsc::channel();
        self.cleanup_receiver = Some(rx);
        self.cleanup_running = remove;
        std::thread::spawn(move || {
            let _ = tx.send(crate::cache::cleanup_candidates(remove));
            repaint.request_repaint();
        });
    }
}

fn recommended_ram(mods: usize, max_mb: u32) -> u32 {
    let target: u32 = match mods {
        0..=20 => 3072,
        21..=60 => 4096,
        61..=120 => 6144,
        _ => 8192,
    };
    target.min(max_mb.max(1024))
}

fn section(ui: &mut Ui, t: &ResolvedTheme, icon: &str, title: &str) {
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(19., 19.), Sense::hover());
        glyph(ui, icon, r, t.accent);
        ui.label(RichText::new(title).font(bold_font(16.)).color(t.text));
    });
}
fn card(ui: &mut Ui, t: &ResolvedTheme, body: impl FnOnce(&mut Ui)) {
    egui::Frame::none()
        .fill(t.surface)
        .rounding(15.)
        .inner_margin(17.)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 9.;
            body(ui);
        });
}
fn chart(ui: &mut Ui, data: &VecDeque<f32>, label: &str, color: Color32, t: &ResolvedTheme) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 98.), Sense::hover());
    let p = ui.painter();
    p.rect_filled(r, 10., t.background);
    let r = r.shrink(12.);
    text(
        ui,
        r.left_top(),
        Align2::LEFT_TOP,
        label,
        bold_font(13.),
        t.muted,
    );
    text(
        ui,
        r.right_top(),
        Align2::RIGHT_TOP,
        &data
            .back()
            .map(|f| format!("{:.0} %", 100. * f))
            .unwrap_or_else(|| "…".into()),
        bold_font(16.),
        color,
    );
    let plot = Rect::from_min_max(r.min + vec2(0., 29.), r.max);
    for i in 0..=2 {
        p.hline(
            plot.x_range(),
            plot.top() + i as f32 * plot.height() / 2.,
            Stroke::new(1.0_f32, lerp_color(t.background, t.text, 0.09)),
        );
    }
    let Some(last) = data.back() else { return };
    let mut points = Vec::new();
    for (i, sample) in data.iter().rev().enumerate() {
        points.push(pos2(
            plot.right() - plot.width() * i as f32 / (data.len().max(14) - 1) as f32,
            plot.bottom() - sample * plot.height(),
        ))
    }
    let end = pos2(plot.right(), plot.bottom() - last * plot.height());
    let mut gradient = egui::Mesh::default();
    for (i, pt) in points.iter().enumerate() {
        gradient.colored_vertex(*pt, color.gamma_multiply(0.26));
        gradient.colored_vertex(pos2(pt.x, plot.bottom()), Color32::TRANSPARENT);
        let b = i as u32 * 2;
        if i > 0 {
            gradient.add_triangle(b - 2, b - 1, b);
            gradient.add_triangle(b - 1, b, b + 1);
        }
    }
    if points.len() > 1 {
        p.add(Shape::mesh(gradient));
        p.add(Shape::line(points, Stroke::new(2.0_f32, color)));
    }
    p.circle_filled(end, 3., color);
}
impl CollectiveApp {
    fn health_panel(&mut self, ui: &mut Ui, t: &ResolvedTheme) {
        if self.running_games == 0 {
            self.health.sample_usage(ui.ctx());
        }
        self.health.poll_cache(ui.ctx());
        ui.add_space(9.);
        ui.spacing_mut().item_spacing = vec2(15., 14.);
        if ui.available_width() >= 715. {
            ui.columns(2, |cols| {
                self.monitor(&mut cols[0], t);
                self.health_actions(&mut cols[1], t);
            });
        } else {
            self.monitor(ui, t);
            self.health_actions(ui, t);
        }
    }

    fn monitor(&self, ui: &mut Ui, t: &ResolvedTheme) {
        let sample = &self.health.sample;
        card(ui, t, |ui| {
            section(ui, t, "monitor", "Компьютер");
            ui.add_space(2.);
            for (name, value) in [
                ("CPU", sample.cpu_name.as_deref()),
                ("GPU", self.health.gpu.as_deref()),
            ] {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(name).color(t.muted).font(bold_font(12.)));
                    ui.add(
                        egui::Label::new(RichText::new(value.unwrap_or("Нет данных")).size(13.5))
                            .truncate(),
                    )
                    .on_hover_text(value.unwrap_or_default());
                });
            }
            let ram = match (sample.total_mb, sample.available_mb) {
                (Some(total), Some(free)) => format!(
                    "{:.1} ГБ свободно из {:.1} ГБ",
                    free as f32 / 1024.,
                    total as f32 / 1024.
                ),
                (Some(total), None) => format!("{:.1} ГБ", total as f32 / 1024.),
                _ => "Нет данных".to_owned(),
            };
            ui.horizontal(|ui| {
                ui.label(RichText::new("ОЗУ").color(t.muted).font(bold_font(12.)));
                ui.label(RichText::new(ram).size(13.5));
            });
            ui.add_space(2.);
            chart(
                ui,
                &self.health.cpu_history,
                "Загрузка процессора",
                t.accent,
                t,
            );
            chart(
                ui,
                &self.health.history,
                "Использование памяти",
                Color32::from_rgb(124, 211, 197),
                t,
            );
            ui.label(
                RichText::new("Вся система  ·  обновление каждые 3 секунды")
                    .size(12.)
                    .color(t.muted),
            );
        });
    }

    fn health_actions(&mut self, ui: &mut Ui, t: &ResolvedTheme) {
        card(ui, t, |ui| {
            section(ui, t, "memory-stick", "Память клиента");
            let count = self.installed_mods.iter().filter(|m| m.enabled).count();
            let recommended = recommended_ram(count, self.max_ram_mb);
            ui.label(
                RichText::new(format!(
                    "Выделено {} МБ  ·  рекомендуем {} МБ",
                    self.ram_mb, recommended
                ))
                .size(13.),
            );
            ui.label(RichText::new(format!("Активных модов — {count}. С тяжёлыми шейдерами может понадобиться больше памяти.")).size(12.).color(t.muted));
            if let Some(available) = self.health.sample.available_mb {
                if u64::from(self.ram_mb) > available {
                    ui.label(RichText::new("Сейчас свободно меньше, чем выделено игре. Закрой лишние программы перед запуском.").color(t.accent));
                }
            }
            let same = self.ram_mb == recommended;
            let response = ui.add_enabled(
                !same && self.prep_tasks == 0,
                egui::Button::new(if same {
                    "Уже выбрано"
                } else {
                    "Применить рекомендацию"
                })
                .min_size(vec2(ui.available_width(), 34.)),
            );
            if response.clicked() {
                let result = if let Some(path) = self.profile_settings_path() {
                    Properties::load_from(&path).and_then(|mut data| {
                        data.set("ramMb", recommended.to_string());
                        data.save_to(&path)
                    })
                } else {
                    let mut data = self.props.clone();
                    data.set("ramMb", recommended.to_string());
                    data.save_to(&settings_file_path())
                        .map(|()| self.props = data)
                };
                match result {
                    Ok(()) => {
                        self.ram_mb = recommended;
                        self.status = "Память сохранена".into();
                    }
                    Err(e) => self.show_error(e),
                }
            }
        });
        card(ui, t, |ui| {
            section(ui, t, "activity", "Готовность к запуску");
            let client = if self.profile_installed {
                "Клиент установлен"
            } else if self.offline_launch {
                "Для первой установки нужен интернет"
            } else {
                "Клиент установится при запуске"
            };
            let java = if self.java_mode_custom && self.java_path.trim().is_empty() {
                "Выбери Java в настройках"
            } else if self.java_mode_custom {
                "Своя Java · проверим версию при запуске"
            } else {
                "Автопоиск Java"
            };
            ui.label(RichText::new(client).size(13.));
            ui.label(RichText::new(java).size(13.).color(t.muted));
            ui.separator();
            let cache_text = match self.health.cleanup_size {
                Some((_, 0)) => "Кэш уже очищен".into(),
                Some((bytes, count)) => {
                    format!("Кэш  ·  {}  ·  файлов {count}", modrinth::file_size(bytes))
                }
                None if self.health.cleanup_running => "Очистка кэша…".into(),
                None => "Подсчёт кэша…".into(),
            };
            ui.label(RichText::new(cache_text).size(13.));
            let idle = self.prep_tasks == 0
                && self.running_games == 0
                && self.health.cleanup_receiver.is_none();
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.;
                if ui
                    .add_enabled(
                        idle && self.health.cleanup_size.is_some_and(|(_, count)| count > 0),
                        egui::Button::new("Очистить кэш").min_size(vec2(112., 36.)),
                    )
                    .clicked()
                {
                    self.health.cleanup_confirm = true;
                }
                let (r, _) = ui.allocate_exact_size(vec2(196., 36.), Sense::hover());
                if action(ui, r, "history", "Точки восстановления", t, false, false).clicked()
                {
                    self.open_snapshots();
                }
            });
            if let Some(result) = &self.health.cleanup_result {
                ui.label(RichText::new(result).size(12.).color(t.muted));
            }
            if self.health.cleanup_confirm {
                ui.label("Очистить индексы проверок и удалить незавершённые загрузки клиента старше семи дней?");
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(idle, egui::Button::new("Очистить"))
                        .clicked()
                    {
                        self.health.cleanup_confirm = false;
                        self.health.cleanup_size = None;
                        self.health.start_cleanup(true, ui.ctx());
                    }
                    if ui.button("Отмена").clicked() {
                        self.health.cleanup_confirm = false;
                    }
                });
            }
        });
    }
}

#[cfg(target_os = "linux")]
fn read_sample() -> Sample {
    let mut sample = Sample::default();
    if let Ok(info) = std::fs::read_to_string("/proc/meminfo") {
        for line in info.lines() {
            let value = line
                .split_whitespace()
                .nth(1)
                .and_then(|v| v.parse::<u64>().ok())
                .map(|kb| kb / 1024);
            if line.starts_with("MemTotal:") {
                sample.total_mb = value;
            }
            if line.starts_with("MemAvailable:") {
                sample.available_mb = value;
            }
        }
    }
    if let Ok(info) = std::fs::read_to_string("/proc/cpuinfo") {
        sample.cpu_name = info.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            matches!(key.trim(), "model name" | "Hardware" | "Processor")
                .then(|| value.trim().to_owned())
        });
    }
    if let Ok(stat) = std::fs::read_to_string("/proc/stat") {
        if let Some(line) = stat.lines().next() {
            let values: Vec<u64> = line
                .split_whitespace()
                .skip(1)
                .filter_map(|v| v.parse().ok())
                .collect();
            if values.len() >= 4 {
                // guest and guest_nice are already included in user and nice.
                let total = values.iter().take(8).sum();
                let idle = values[3] + values.get(4).copied().unwrap_or(0);
                sample.ticks = Some((total, idle));
            }
        }
    }
    sample
}

#[cfg(windows)]
fn read_sample() -> Sample {
    #[repr(C)]
    struct MemoryStatus {
        length: u32,
        load: u32,
        total: u64,
        available: u64,
        page_total: u64,
        page_available: u64,
        virtual_total: u64,
        virtual_available: u64,
        extended: u64,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalMemoryStatusEx(status: *mut MemoryStatus) -> i32;
        fn GetSystemTimes(idle: *mut FileTime, kernel: *mut FileTime, user: *mut FileTime) -> i32;
    }
    #[repr(C)]
    #[derive(Default)]
    struct FileTime {
        low: u32,
        high: u32,
    }
    impl FileTime {
        fn ticks(&self) -> u64 {
            (u64::from(self.high) << 32) | u64::from(self.low)
        }
    }
    let mut status = MemoryStatus {
        length: std::mem::size_of::<MemoryStatus>() as u32,
        load: 0,
        total: 0,
        available: 0,
        page_total: 0,
        page_available: 0,
        virtual_total: 0,
        virtual_available: 0,
        extended: 0,
    };
    let mut sample = Sample::default();
    if unsafe { GlobalMemoryStatusEx(&mut status) } != 0 {
        sample.total_mb = Some(status.total / 1_048_576);
        sample.available_mb = Some(status.available / 1_048_576);
    }
    // Kernel time includes idle time; total must not count idle twice.
    let (mut idle, mut kernel, mut user) = (
        FileTime::default(),
        FileTime::default(),
        FileTime::default(),
    );
    if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } != 0 {
        sample.ticks = Some((kernel.ticks().saturating_add(user.ticks()), idle.ticks()));
    }
    sample.cpu_name = windows_cpu_name().or_else(|| {
        std::env::var("PROCESSOR_IDENTIFIER")
            .ok()
            .filter(|s| !s.trim().is_empty())
    });
    sample
}

#[cfg(windows)]
fn windows_cpu_name() -> Option<String> {
    use std::ffi::c_void;
    #[link(name = "advapi32")]
    extern "system" {
        fn RegGetValueW(
            key: *mut c_void,
            subkey: *const u16,
            value: *const u16,
            flags: u32,
            kind: *mut u32,
            data: *mut c_void,
            size: *mut u32,
        ) -> i32;
    }
    let key: Vec<u16> = "HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0"
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let value: Vec<u16> = "ProcessorNameString"
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let mut data = [0u16; 256];
    let mut size = std::mem::size_of_val(&data) as u32;
    // HKEY_LOCAL_MACHINE is a predefined sign-extended handle, not a closable handle.
    let hkey = (0x80000002u32 as i32 as isize) as *mut c_void;
    let result = unsafe {
        RegGetValueW(
            hkey,
            key.as_ptr(),
            value.as_ptr(),
            2,
            std::ptr::null_mut(),
            data.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if result != 0 {
        return None;
    }
    let len = data.iter().position(|&c| c == 0).unwrap_or(data.len());
    let name = String::from_utf16_lossy(&data[..len]).trim().to_owned();
    (!name.is_empty()).then_some(name)
}

#[cfg(target_os = "macos")]
fn read_sample() -> Sample {
    fn command(program: &str, args: &[&str]) -> Option<String> {
        let out = std::process::Command::new(program)
            .args(args)
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
    }
    let mut sample = Sample::default();
    sample.cpu_name = command("sysctl", &["-n", "machdep.cpu.brand_string"])
        .filter(|s| !s.is_empty())
        .or_else(|| command("sysctl", &["-n", "hw.model"]).filter(|s| !s.is_empty()));
    sample.ticks = mac_cpu_ticks();
    sample.total_mb = command("sysctl", &["-n", "hw.memsize"])
        .and_then(|s| s.parse::<u64>().ok())
        .map(|b| b / 1_048_576);
    // Free, inactive and speculative pages can be reclaimed; omit compressed pages.
    if let Some(vm) = command("vm_stat", &[]) {
        let page_size = vm
            .lines()
            .next()
            .and_then(|s| s.split("page size of ").nth(1))
            .and_then(|s| s.split_whitespace().next())
            .and_then(|s| s.parse::<u64>().ok());
        if let Some(page_size) = page_size {
            let pages: u64 = vm
                .lines()
                .filter_map(|line| {
                    let (key, value) = line.split_once(':')?;
                    matches!(
                        key.trim(),
                        "Pages free" | "Pages inactive" | "Pages speculative"
                    )
                    .then(|| value.trim().trim_end_matches('.').parse::<u64>().ok())
                    .flatten()
                })
                .sum();
            sample.available_mb = Some(pages.saturating_mul(page_size) / 1_048_576);
        }
    }
    sample
}

// Mach reports aggregate 32-bit tick counters in user, system, idle, nice order.
#[cfg(target_os = "macos")]
fn mac_cpu_ticks() -> Option<(u64, u64)> {
    extern "C" {
        fn mach_port_deallocate(
            task: libc::mach_port_t,
            name: libc::mach_port_t,
        ) -> libc::kern_return_t;
    }
    let mut ticks = [0u32; 4];
    let mut count = libc::HOST_CPU_LOAD_INFO_COUNT;
    // The host port is a send right and must be released after host_statistics.
    let result = unsafe {
        let host = libc::mach_host_self();
        let result = libc::host_statistics(
            host,
            libc::HOST_CPU_LOAD_INFO,
            ticks.as_mut_ptr().cast(),
            &mut count,
        );
        mach_port_deallocate(libc::mach_task_self(), host);
        result
    };
    if result != libc::KERN_SUCCESS || count < libc::HOST_CPU_LOAD_INFO_COUNT {
        return None;
    }
    Some((
        ticks.iter().map(|&v| u64::from(v)).sum(),
        u64::from(ticks[libc::CPU_STATE_IDLE as usize]),
    ))
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn read_sample() -> Sample {
    Sample::default()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recommendation_scales_and_respects_limit() {
        assert_eq!(recommended_ram(0, 16384), 3072);
        assert_eq!(recommended_ram(50, 16384), 4096);
        assert_eq!(recommended_ram(200, 4096), 4096);
    }
}
