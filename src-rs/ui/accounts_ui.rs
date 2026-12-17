#[path = "skin_preview.rs"]
mod skin_preview;
use super::*;
use crate::accounts::{login, Account, Accounts};

fn account_face_texture(ctx: &egui::Context, face: Option<&str>) -> TextureHandle {
    let key = face
        .map(|f| f.split(':').next().unwrap_or(f))
        .unwrap_or("steve");
    let id = Id::new(("account_face", key));
    if let Some(texture) = ctx.data_mut(|d| d.get_temp::<TextureHandle>(id)) {
        return texture;
    }
    let pixels = face
        .and_then(|s| hex::decode(s.split(':').next().unwrap_or(s)).ok())
        .filter(|v| v.len() == 8 * 8 * 4)
        .unwrap_or_else(|| crate::skins::steve_face().to_vec());
    let texture = ctx.load_texture(
        format!("account-face-{key}"),
        ColorImage::from_rgba_unmultiplied([8, 8], &pixels),
        egui::TextureOptions::NEAREST,
    );
    ctx.data_mut(|d| d.insert_temp(id, texture.clone()));
    texture
}

struct Pending {
    result: Receiver<Result<Account, String>>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Pending {
    fn drop(&mut self) {
        self.task.abort();
    }
}
type FaceResult = (String, Option<String>, Result<Option<String>, String>);

struct Download {
    name: String,
    id: Option<String>,
    task: tokio::task::JoinHandle<()>,
    result: Receiver<Result<Option<String>, &'static str>>,
}
impl Drop for Download {
    fn drop(&mut self) {
        self.task.abort();
    }
}
fn now_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub(super) struct AccountUi {
    download: Option<Download>,
    offline: bool,
    pub list: Accounts,
    pub open: bool,
    ely: bool,
    name: String,
    password: String,
    code: String,
    error: String,
    remove: Option<usize>,
    pending: Option<Pending>,
    face_pending: Option<Receiver<FaceResult>>,
}
impl AccountUi {
    pub fn new(props: &Properties) -> Self {
        Self {
            list: Accounts::load(props),
            open: false,
            ely: false,
            name: String::new(),
            password: String::new(),
            code: String::new(),
            error: String::new(),
            remove: None,
            pending: None,
            face_pending: None,
            download: None,
            offline: false,
        }
    }
    pub(super) fn avatar(&self, ctx: &egui::Context) -> TextureHandle {
        account_face_texture(ctx, self.list.current().visible_face())
    }
    fn update_skins(&mut self, ctx: &egui::Context, rt: &Runtime, offline: bool) -> bool {
        self.offline = offline;
        if offline {
            self.download = None;
            return false;
        }
        let mut changed = false;
        let now = now_seconds();
        if let Some(job) = self.download.as_ref() {
            let result = match job.result.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => return false,
                Err(_) => Err("Загрузка скина прервана."),
            };
            if let Some(account) = self
                .list
                .items
                .iter_mut()
                .find(|a| a.name == job.name && a.ely_id == job.id)
            {
                match result {
                    Ok(face) => {
                        account.skin_face = face;
                        account.skin_checked = now;
                        account.skin_failure = None;
                        changed = true;
                    }
                    Err(message) => account.skin_failure = Some((Instant::now(), message)),
                }
            }
            self.download = None;
            ctx.request_repaint();
        }
        // Refresh old face-only remote caches once to obtain a full skin.
        for account in &mut self.list.items {
            if account.face.is_none()
                && account
                    .skin_face
                    .as_deref()
                    .is_some_and(|s| !s.contains(':'))
            {
                account.skin_checked = 0;
            }
        }
        let current = self.list.current();
        let next = if current.skin_due(now) {
            Some(current)
        } else if self.open {
            self.list.items.iter().find(|a| a.skin_due(now))
        } else {
            None
        };
        if let Some(account) = next {
            let name = account.name.clone();
            let ely = account.ely_id.is_some();
            let (tx, result) = mpsc::channel();
            let repaint = ctx.clone();
            let task = rt.spawn(async move {
                let _ = tx.send(crate::skins::fetch(&name, ely).await);
                repaint.request_repaint();
            });
            self.download = Some(Download {
                name: account.name.clone(),
                id: account.ely_id.clone(),
                result,
                task,
            });
        } else {
            ctx.request_repaint_after(Duration::from_secs(300));
        }
        changed
    }

    fn pick_face(&mut self, ctx: &egui::Context) {
        if self.face_pending.is_some() {
            return;
        }
        let name = self.list.current().name.clone();
        let ely_id = self.list.current().ely_id.clone();
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = (|| -> Result<Option<String>, String> {
                let Some(path) = rfd::FileDialog::new()
                    .add_filter("PNG", &["png"])
                    .pick_file()
                else {
                    return Ok(None);
                };
                if std::fs::metadata(&path).is_ok_and(|m| m.len() > 3_000_000) {
                    return Err("Файл скина слишком большой.".into());
                }
                let bytes = std::fs::read(path)
                    .map_err(|_| "Не удалось прочитать файл скина.".to_owned())?;
                if bytes.len() > 3_000_000 {
                    return Err("Файл скина слишком большой.".into());
                }
                crate::skins::manual_skin_png(&bytes).map(Some)
            })();
            let _ = tx.send((name, ely_id, result));
            ctx.request_repaint();
        });
        self.face_pending = Some(rx);
    }
    fn poll_face(&mut self) -> bool {
        let Some(rx) = &self.face_pending else {
            return false;
        };
        let result = match rx.try_recv() {
            Ok(v) => v,
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(_) => {
                self.face_pending = None;
                self.error = "Выбор скина прерван.".into();
                return false;
            }
        };
        self.face_pending = None;
        match result {
            (name, id, Ok(Some(face))) => {
                if let Some(account) = self
                    .list
                    .items
                    .iter_mut()
                    .find(|a| a.name == name && a.ely_id == id)
                {
                    account.face = Some(face);
                    self.error.clear();
                    return true;
                }
            }
            (_, _, Err(error)) => self.error = error,
            _ => {}
        }
        false
    }
    fn reset(&mut self) {
        self.pending = None;
        self.password = String::new();
        self.code = String::new();
        self.name.clear();
        self.error.clear();
        self.remove = None;
    }
    pub fn require_login(&mut self, message: String) {
        self.reset();
        self.open = true;
        self.ely = true;
        self.name = self.list.current().name.clone();
        self.error = message;
    }
    fn poll(&mut self) -> bool {
        let Some(pending) = &self.pending else {
            return false;
        };
        match pending.result.try_recv() {
            Ok(Ok(a)) => {
                self.list.add(a);
                self.reset();
                true
            }
            Err(mpsc::TryRecvError::Empty) => false,
            other => {
                self.pending = None;
                self.error = match other {
                    Ok(Err(e)) => e,
                    _ => "Вход прерван".into(),
                };
                false
            }
        }
    }
    fn submit(&mut self, rt: &Runtime, ctx: &egui::Context) -> bool {
        self.error.clear();
        if !self.ely {
            match Account::local(self.name.trim()) {
                Ok(a) => {
                    self.list.add(a);
                    self.reset();
                    return true;
                }
                Err(e) => self.error = e,
            }
        } else if self.name.trim().is_empty() || self.password.is_empty() {
            self.error = "Введи логин и пароль Ely.by".into();
        } else {
            let (tx, result) = mpsc::channel();
            let ctx = ctx.clone();
            let future = login(
                self.name.clone(),
                std::mem::take(&mut self.password),
                std::mem::take(&mut self.code),
            );
            let task = rt.spawn(async move {
                let _ = tx.send(future.await);
                ctx.request_repaint();
            });
            self.pending = Some(Pending { result, task });
        }
        false
    }
}
impl CollectiveApp {
    pub(super) fn account_button(&mut self, ui: &mut egui::Ui, w: f32, h: f32) {
        let account = self.accounts.list.current();
        let label = if h < 30.0 {
            account.name.clone()
        } else {
            format!("{} · {}", account.name, account.provider())
        };
        if ui
            .add_sized([w, h], egui::Button::new(label).truncate())
            .on_hover_text("Сменить аккаунт")
            .clicked()
        {
            self.accounts.open = true;
        }
    }
    pub(super) fn account_window(&mut self, ctx: &egui::Context) {
        let a = &mut self.accounts;
        let remote_changed = a.update_skins(
            ctx,
            &self.rt,
            self.offline_launch || self.smoke_frames.is_some(),
        );
        let face_changed = a.poll_face() || remote_changed;
        if face_changed {
            a.list.save(&mut self.props);
        }
        if !a.open {
            if face_changed {
                self.autosave();
            }
            return;
        }
        let mut close = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut changed = a.poll() || face_changed;
        let mut open = true;
        egui::Window::new("Аккаунты")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0., 0.])
            .default_height(610.)
            .default_width((ctx.screen_rect().width() - 60.).min(488.))
            .show(ctx, |ui| {
                ui.set_width((ctx.screen_rect().width() - 60.).min(488.));
                ui.set_max_height(ctx.screen_rect().height() - 115.);
                ui.spacing_mut().item_spacing.y = 6.;
                egui::ScrollArea::vertical()
                    .max_height((ctx.screen_rect().height() - 115.).max(140.))
                    .show(ui, |ui| {
                        a.contents(
                            ui,
                            &self.rt,
                            self.prep_tasks != 0,
                            self.reduce_motion,
                            &mut close,
                            &mut changed,
                        );
                    });
            });
        if close || !open {
            a.open = false;
            a.reset()
        }
        if changed {
            self.username = a.list.current().name.clone();
            a.list.save(&mut self.props);
            self.autosave();
        }
    }
}

impl AccountUi {
    fn contents(
        &mut self,
        ui: &mut egui::Ui,
        rt: &Runtime,
        busy: bool,
        reduce_motion: bool,
        close: &mut bool,
        changed: &mut bool,
    ) {
        let ctx = ui.ctx().clone();
        let a = self;
        if busy {
            ui.label("Дождись завершения подготовки клиента.");
            return;
        }
        if a.pending.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Вход в Ely.by…");
                if ui.button("Отмена").clicked() {
                    a.reset()
                }
            });
            return;
        }
        let mut select = None;
        let mut remove = None;
        for (i, item) in a.list.items.iter().enumerate() {
            ui.push_id(i, |ui| {
                let selected = i == a.list.active;
                let status = if item.launch().is_err() {
                    "Ely.by · войти"
                } else {
                    item.provider()
                };
                let (r, _) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), 60.),
                    egui::Sense::hover(),
                );
                let delete =
                    Rect::from_center_size(r.right_center() - Vec2::new(26., 0.), Vec2::splat(35.));
                let select_area =
                    Rect::from_min_max(r.min, Pos2::new(delete.left() - 3., r.bottom()));
                let response = ui
                    .interact(select_area, ui.id().with("choose"), egui::Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                let hover = ctx.animate_bool_with_time(
                    response.id.with("hover"),
                    response.hovered(),
                    ui.style().animation_time,
                );
                let colors = ui.visuals();
                let accent = colors.selection.stroke.color;
                let base = colors.widgets.noninteractive.bg_fill;
                let fg = colors.text_color();
                let stroke = if selected {
                    accent
                } else {
                    lerp_color(base, fg, 0.12 + hover * 0.18)
                };
                ui.painter().rect_filled(
                    r,
                    13.,
                    lerp_color(base, accent, if selected { 0.12 } else { 0.07 * hover }),
                );
                ui.painter()
                    .rect_stroke(r.shrink(0.5), 13., Stroke::new(1_f32, stroke));
                let face = account_face_texture(&ctx, item.visible_face());
                egui::Image::new(&face).rounding(8.).paint_at(
                    ui,
                    Rect::from_center_size(r.left_center() + Vec2::new(30., 0.), Vec2::splat(40.)),
                );
                let origin = r.left_center() + Vec2::new(62., 0.);
                let label_area =
                    Rect::from_min_max(r.min, Pos2::new(delete.left() - 32., r.bottom()));
                let painter = ui.painter().with_clip_rect(label_area);
                painter.text(
                    origin - Vec2::new(0., 10.),
                    egui::Align2::LEFT_CENTER,
                    &item.name,
                    bold_font(15.),
                    fg,
                );
                painter.text(
                    origin + Vec2::new(0., 11.),
                    egui::Align2::LEFT_CENTER,
                    status,
                    FontId::proportional(12.),
                    lerp_color(fg, base, 0.27),
                );
                glyph(
                    ui,
                    if selected {
                        "circle-check"
                    } else {
                        "chevron-right"
                    },
                    Rect::from_center_size(delete.center() - Vec2::new(36., 0.), Vec2::splat(18.)),
                    if selected { accent } else { fg },
                );
                if response
                    .on_hover_text(format!("Выбрать {}", item.name))
                    .clicked()
                {
                    select = Some(i);
                }
                if a.list.items.len() > 1 {
                    let trash = ui
                        .interact(delete, ui.id().with("delete"), egui::Sense::click())
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    glyph(
                        ui,
                        "trash-2",
                        delete.shrink(9.),
                        if trash.hovered() {
                            colors.error_fg_color
                        } else {
                            fg
                        },
                    );
                    if trash.on_hover_text("Удалить из списка").clicked() {
                        remove = Some(i);
                    }
                }
            });
        }
        if let Some(i) = remove {
            a.remove = Some(i);
        }
        if let Some(i) = select {
            a.reset();
            a.list.active = i;
            *changed = true;
            if let Err(message) = a.list.current().launch() {
                a.require_login(message)
            } else {
                *close = true
            }
        }
        if let Some(i) = a.remove {
            ui.label(format!("Удалить {} из списка?", a.list.items[i].name));
            ui.horizontal(|ui| {
                if ui.button("Удалить").clicked() {
                    a.list.remove(i);
                    a.reset();
                    *changed = true
                }
                if ui.button("Отмена").clicked() {
                    a.remove = None
                }
            });
            return;
        }
        if matches!(a.list.current().launch(), Ok(Some(_)))
            && ui.small_button("Завершить сеанс Ely.by").clicked()
        {
            a.list.items[a.list.active].logout();
            a.require_login("Сеанс завершён".into());
        }
        ui.separator();
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = if ui.available_width() >= 370. {
                18.
            } else {
                10.
            };
            skin_preview::show(ui, a.list.current().visible_face(), reduce_motion);
            ui.vertical(|ui| {
                let current = a.list.current();
                let loading = a
                    .download
                    .as_ref()
                    .is_some_and(|job| job.name == current.name && job.id == current.ely_id);
                let label = if current.face.is_some() {
                    "Свой PNG"
                } else if loading {
                    "Загрузка скина…"
                } else if current.skin_face.is_some() {
                    if current.ely_id.is_some() {
                        "Скин Ely.by"
                    } else {
                        "Скин Minecraft по нику"
                    }
                } else if a.offline {
                    "Стив · офлайн"
                } else if current.skin_failure.is_some() {
                    "Стив · скин недоступен"
                } else if current.skin_checked != 0 {
                    "Стив · скин не найден"
                } else {
                    "Скин игрока"
                };
                ui.set_width(ui.available_width());
                let wide = ui.available_width() > 220.;
                if wide {
                    ui.add_space(12.);
                }
                ui.add(
                    egui::Label::new(RichText::new(&current.name).font(bold_font(if wide {
                        19.
                    } else {
                        15.
                    })))
                    .truncate(),
                );
                ui.label(RichText::new(label).color(ui.visuals().selection.stroke.color));
                ui.label(
                    RichText::new("Потяни модель мышью, чтобы повернуть.")
                        .size(12.)
                        .color(ui.visuals().weak_text_color()),
                );
                if wide {
                    ui.add_space(4.);
                }
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.;
                    ui.spacing_mut().button_padding = Vec2::new(9., 6.);
                    if ui
                        .add_enabled(
                            a.face_pending.is_none(),
                            egui::Button::new(if wide { "Выбрать PNG" } else { "PNG" }),
                        )
                        .clicked()
                    {
                        a.pick_face(&ctx);
                    }
                    if a.list.current().face.is_some() {
                        if ui.button("Сбросить").clicked() {
                            a.list.items[a.list.active].face = None;
                            *changed = true;
                        }
                    } else if ui
                        .add_enabled(!loading && !a.offline, egui::Button::new("Обновить"))
                        .clicked()
                    {
                        let item = &mut a.list.items[a.list.active];
                        item.skin_checked = 0;
                        item.skin_failure = None;
                        ctx.request_repaint();
                    }
                });
            });
        });
        if let Some((_, message)) = a
            .list
            .current()
            .skin_failure
            .filter(|_| a.list.current().face.is_none() && !a.offline)
        {
            ui.small(message);
        }
        ui.label(
            RichText::new("Выбранный PNG меняет скин только в лоадере.")
                .size(12.)
                .color(ui.visuals().weak_text_color()),
        );
        ui.separator();
        ui.horizontal(|ui| {
            let width = (ui.available_width() - ui.spacing().item_spacing.x) / 2.;
            for (ely, label) in [(false, "По нику"), (true, "Ely.by")] {
                if ui
                    .add_sized(
                        [width, 35.],
                        egui::Button::new(label).selected(a.ely == ely),
                    )
                    .clicked()
                    && a.ely != ely
                {
                    a.reset();
                    a.ely = ely
                }
            }
        });
        let enter = ctx.input(|i| i.key_pressed(egui::Key::Enter));
        ui.spacing_mut().interact_size.y = 34.;
        let mut submit = ui
            .add(
                egui::TextEdit::singleline(&mut a.name)
                    .hint_text(if a.ely {
                        "Ник или почта Ely.by"
                    } else {
                        "Ник игрока"
                    })
                    .desired_width(f32::INFINITY),
            )
            .lost_focus()
            && enter;

        let t = if reduce_motion {
            1.
        } else {
            motion::glide(
                &ctx,
                ui.id().with("ely_fields"),
                a.ely as u8 as f32,
                24.,
                false,
            )
        };
        if a.ely || (!reduce_motion && t > 0.) {
            ui.scope(|ui| {
                if !a.ely {
                    ui.disable();
                }
                ui.set_opacity(t);
                submit |= ui
                    .add(
                        egui::TextEdit::singleline(&mut a.password)
                            .password(true)
                            .hint_text("Пароль Ely.by")
                            .desired_width(f32::INFINITY),
                    )
                    .lost_focus()
                    && enter;
                submit |= ui
                    .add(
                        egui::TextEdit::singleline(&mut a.code)
                            .password(true)
                            .hint_text("Код 2FA, если включён")
                            .desired_width(f32::INFINITY),
                    )
                    .lost_focus()
                    && enter;
                ui.small("Пароль не сохраняется. Сеанс действует до часа или до закрытия лоадера.");
            });
        }
        if !a.error.is_empty() {
            ui.colored_label(ui.visuals().error_fg_color, &a.error);
        }
        if ui
            .add_sized(
                [ui.available_width(), 34.],
                egui::Button::new(if a.ely {
                    "Войти в Ely.by"
                } else {
                    "Добавить и выбрать"
                }),
            )
            .clicked()
            || submit
        {
            *changed |= a.submit(rt, &ctx);
        }
    }
}
