//! Profile preferences. Only display options may be copied from the global settings.
use super::*;
use crate::{accounts::Account, profiles};
use egui::{vec2, Align2, Sense, Ui};

use profiles::VISUAL_KEYS;

pub(super) fn appearance(global: &Properties, profile: Option<&Properties>) -> Properties {
    let mut result = Properties::default();
    for &(key, default) in VISUAL_KEYS {
        let v = profile
            .and_then(|p| p.get_opt(key))
            .or_else(|| global.get_opt(key))
            .unwrap_or(default);
        if !v.is_empty() {
            result.set(key, v);
        }
    }
    let files = profile
        .filter(|p| p.get_opt("sceneWorld").is_some())
        .unwrap_or(global);
    if let Some(file) = files.get_opt("sceneFile") {
        result.set("sceneFile", file);
    }
    result
}

fn write_appearance(settings: &mut Properties, look: &Properties) {
    if let Some(file) = look.get_opt("sceneFile") {
        settings.set("sceneFile", file);
    } else {
        settings.remove("sceneFile");
    }
    for &(key, _) in VISUAL_KEYS {
        if let Some(value) = look.get_opt(key) {
            settings.set(key, value);
        } else {
            settings.remove(key);
        }
    }
}

fn account_id(account: &Account) -> String {
    match &account.ely_id {
        Some(id) => format!("ely:{id}"),
        None => format!("local:{}", account.name.to_ascii_lowercase()),
    }
}

#[derive(Default)]
pub(super) struct Manager {
    binding: String,
    edit: Option<profiles::Edit>,
    trash: Vec<profiles::Trashed>,
    history: profiles::PlayHistory,
    loaded: Option<PathBuf>,
    show_trash: bool,
    query: String,
}

impl CollectiveApp {
    pub(super) fn apply_profile_preferences(&mut self, local: Option<&Properties>) {
        self.wallpaper = Default::default();
        self.appearance = appearance(&self.props, local);
        self.theme_name = selected_theme(&self.appearance);
        self.palette = palette_from_props(&self.appearance);
        self.manager.binding = if self.selected_profile.is_empty() {
            self.props.get(&format!("account.{}", self.selected_mc), "")
        } else {
            local.map(|p| p.get("account", "")).unwrap_or_default()
        };
        self.activate_binding();
    }

    fn activate_binding(&mut self) {
        if self.manager.binding.is_empty() {
            return;
        }
        if let Some(i) = self
            .accounts
            .list
            .items
            .iter()
            .position(|a| account_id(a) == self.manager.binding)
        {
            self.accounts.list.active = i;
            self.username = self.accounts.list.current().name.clone();
        } else {
            self.status = "Аккаунт профиля удалён. Выбери другой в «Профилях».".into();
        }
    }

    pub(super) fn save_appearance(&mut self) {
        self.theme_name = selected_theme(&self.appearance);
        self.palette = palette_from_props(&self.appearance);
        let result = if let Some(path) = self.profile_settings_path() {
            Properties::load_from(&path).and_then(|mut data| {
                write_appearance(&mut data, &self.appearance);
                data.save_to(&path)
            })
        } else {
            write_appearance(&mut self.props, &self.appearance);
            self.save_props()
        };
        if let Err(err) = result {
            self.show_error(err);
        }
    }

    fn bind_account(&mut self, binding: String) {
        let result = if let Some(path) = self.profile_settings_path() {
            Properties::load_from(&path).and_then(|mut data| {
                data.set("account", &binding);
                data.save_to(&path)
            })
        } else {
            self.props
                .set(format!("account.{}", self.selected_mc), &binding);
            self.save_props()
        };
        if let Err(err) = result {
            self.show_error(err);
            return;
        }
        self.manager.binding = binding;
        self.activate_binding();
    }
}

pub(super) fn local_date(secs: u64) -> String {
    let Ok(timestamp) = libc::time_t::try_from(secs) else {
        return "—".into();
    };
    let mut time = std::mem::MaybeUninit::<libc::tm>::uninit();
    // SAFETY: localtime_r/localtime_s initialise tm on success, without shared buffers.
    let time = unsafe {
        #[cfg(unix)]
        if libc::localtime_r(&timestamp, time.as_mut_ptr()).is_null() {
            return "—".into();
        }
        #[cfg(windows)]
        if libc::localtime_s(time.as_mut_ptr(), &timestamp) != 0 {
            return "—".into();
        }
        time.assume_init()
    };
    format!(
        "{:02}.{:02}.{}  {:02}:{:02}",
        time.tm_mday,
        time.tm_mon + 1,
        time.tm_year + 1900,
        time.tm_hour,
        time.tm_min
    )
}

fn elapsed(seconds: u64) -> String {
    match seconds {
        0..=59 => format!("{seconds} с"),
        60..=3599 => format!("{} мин", seconds / 60),
        _ => format!("{} ч {} мин", seconds / 3600, seconds / 60 % 60),
    }
}

fn button(ui: &mut Ui, t: &ResolvedTheme, icon: &str, label: &str, primary: bool) -> bool {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.), Sense::hover());
    desktop::action(ui, r, icon, label, t, true, primary).clicked()
}

impl CollectiveApp {
    pub(super) fn invalidate_manager(&mut self) {
        self.manager.loaded = None;
    }

    fn edit_profile(&mut self, edit: profiles::Edit) {
        if self.prep_tasks > 0 {
            return;
        }
        let (root, mc, name, tx) = (
            self.install_root(),
            self.selected_mc.clone(),
            self.selected_profile.clone(),
            self.tx.clone(),
        );
        self.status = "Обновление профиля…".into();
        self.prep_tasks += 1;
        self.rt.spawn_blocking(move || {
            tx.send(UiEvent::ProfileEdited(profiles::edit(
                &root, &mc, &name, &edit,
            )));
        });
    }

    pub(super) fn profile_manager(&mut self, ctx: &egui::Context, t: &ResolvedTheme) {
        let path = self.mods_root_dir().join(&self.selected_mc);
        if self.manager.loaded.as_ref() != Some(&path) && self.prep_tasks == 0 {
            self.manager.trash = profiles::trash_list(&self.install_root(), &self.selected_mc);
            self.manager.history = profiles::PlayHistory::load(&path);
            self.manager.loaded = Some(path);
        }
        let mut open = true;
        let mut done = false;
        let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        if esc && !ctx.memory(|m| m.any_popup_open()) && self.manager.edit.take().is_none() {
            if self.manager.show_trash {
                self.manager.show_trash = false
            } else {
                done = true
            }
        }
        let w = (ctx.screen_rect().width() - 56.).min(706.);
        let wide = w >= 604.;
        egui::Window::new("Профили")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_height(585.)
            .anchor(Align2::CENTER_CENTER, [0., 0.])
            .show(ctx, |ui| {
                ui.set_width(w);
                ui.set_max_height(ctx.screen_rect().height() - 110.);
                ui.spacing_mut().item_spacing = vec2(10., 9.);
                egui::ScrollArea::vertical()
                    .id_salt("manager-scroll")
                    .max_height((ctx.screen_rect().height() - 110.).max(200.))
                    .show(ui, |ui| {
                        ui.set_width(w);
                        if self.prep_tasks != 0 || !self.error_queue.is_empty() {
                            ui.disable()
                        }
                        if self.manager.edit.is_some() {
                            self.profile_confirmation(ui, t);
                        } else if self.manager.show_trash {
                            self.profile_trash(ui, t);
                        } else if wide {
                            ui.horizontal_top(|ui| {
                                ui.vertical(|ui| {
                                    ui.set_width(235.);
                                    self.profile_list(ui, t, &mut done, true);
                                });
                                ui.add_space(6.);
                                ui.vertical(|ui| {
                                    ui.set_width(w - 261.);
                                    self.profile_details(ui, t, &mut done);
                                });
                            });
                        } else {
                            self.profile_list(ui, t, &mut done, false);
                            ui.separator();
                            self.profile_details(ui, t, &mut done);
                        }
                    });
            });
        if !open || done {
            self.sheet = None;
            self.manager.edit = None;
            self.manager.show_trash = false;
            self.manager.query.clear();
            self.invalidate_manager();
        }
    }

    fn profile_list(&mut self, ui: &mut Ui, t: &ResolvedTheme, done: &mut bool, wide: bool) {
        ui.label(
            RichText::new(format!("Версия клиента  ·  {}", self.selected_mc))
                .color(t.muted)
                .size(13.),
        );
        if wide {
            if self.profiles.len() > 5 {
                ui.add(
                    egui::TextEdit::singleline(&mut self.manager.query)
                        .hint_text("Найти профиль")
                        .desired_width(f32::INFINITY),
                );
            } else {
                self.manager.query.clear()
            }
            let query = self.manager.query.to_lowercase();
            let mut choice = None;
            egui::ScrollArea::vertical()
                .id_salt("profile-list")
                .auto_shrink([false, false])
                .max_height(if self.profiles.len() > 5 { 161. } else { 199. })
                .show(ui, |ui| {
                    let mut found = false;
                    for name in std::iter::once("").chain(self.profiles.iter().map(String::as_str))
                    {
                        let label = if name.is_empty() {
                            DEFAULT_PROFILE
                        } else {
                            name
                        };
                        if !label.to_lowercase().contains(&query) {
                            continue;
                        }
                        found = true;
                        let active = name == self.selected_profile;
                        let (r, resp) =
                            ui.allocate_exact_size(vec2(ui.available_width(), 42.), Sense::click());
                        let hover = ui.ctx().animate_bool_with_time(
                            resp.id.with("focus"),
                            resp.hovered(),
                            ui.style().animation_time,
                        );
                        let color = if active { t.accent } else { t.text };
                        ui.painter().rect_filled(
                            r,
                            10.,
                            if active {
                                t.selected
                            } else {
                                lerp_color(t.surface, t.selected, hover * 0.65)
                            },
                        );
                        glyph(
                            ui,
                            if active { "circle-check" } else { "layers" },
                            desktop::area(r.left_center() + vec2(21., 0.), 17.),
                            color,
                        );
                        ui.painter().with_clip_rect(r.shrink(5.)).text(
                            r.left_center() + vec2(39., 0.),
                            Align2::LEFT_CENTER,
                            label,
                            bold_font(13.),
                            color,
                        );
                        if resp
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text(label)
                            .clicked()
                        {
                            choice = Some(name.to_owned())
                        }
                    }
                    if !found {
                        ui.weak("Нет совпадений");
                    }
                });
            if let Some(name) = choice {
                self.select_profile(name);
                self.invalidate_manager();
            }
        } else {
            let mut active = if self.selected_profile.is_empty() {
                DEFAULT_PROFILE.into()
            } else {
                self.selected_profile.clone()
            };
            let profiles = std::iter::once(DEFAULT_PROFILE)
                .chain(self.profiles.iter().map(String::as_str))
                .collect::<Vec<_>>();
            if md_combo_h(
                ui,
                "active_profile",
                &mut active,
                &profiles,
                ui.available_width(),
                40.,
                self.reduce_motion,
                t,
            ) {
                self.select_profile(if active == DEFAULT_PROFILE {
                    String::new()
                } else {
                    active
                });
                self.invalidate_manager();
            }
        }
        if button(ui, t, "plus", "Новый профиль", true) {
            self.new_profile = Some(String::new());
            *done = true;
        }
        if button(ui, t, "download", "Импортировать ZIP", false) {
            self.pick_profile_archive();
            *done = true;
        }
        if button(
            ui,
            t,
            "trash-2",
            &format!("Корзина  ·  {}", self.manager.trash.len()),
            false,
        ) {
            self.manager.show_trash = true;
        }
    }

    fn profile_details(&mut self, ui: &mut Ui, t: &ResolvedTheme, done: &mut bool) {
        let name = if self.selected_profile.is_empty() {
            DEFAULT_PROFILE
        } else {
            &self.selected_profile
        };
        ui.add(egui::Label::new(RichText::new(name).font(bold_font(19.)).color(t.text)).truncate())
            .on_hover_text(name);
        let history = &self.manager.history;
        ui.label(
            RichText::new(format!(
                "{} МБ  ·  {}  ·  запусков {}",
                self.ram_mb,
                elapsed(history.total_seconds),
                history.launches
            ))
            .size(13.)
            .color(t.muted),
        );
        if !history.recent.is_empty() {
            ui.collapsing("Последние запуски", |ui| {
                for s in &history.recent {
                    ui.label(format!(
                        "{}   ·   {}{}",
                        local_date(s.start),
                        elapsed(s.seconds),
                        if s.success { "" } else { "   ·   Сбой" }
                    ));
                }
            });
        }
        ui.separator();
        ui.label(RichText::new("Аккаунт при выборе профиля").color(t.muted));
        let mut accounts = vec![(String::new(), "Оставить текущий".to_owned())];
        accounts.extend(
            self.accounts
                .list
                .items
                .iter()
                .map(|a| (account_id(a), format!("{}  ·  {}", a.name, a.provider()))),
        );
        let mut account = accounts
            .iter()
            .find(|(id, _)| *id == self.manager.binding)
            .map(|(_, label)| label.clone())
            .unwrap_or("Аккаунт удалён".into());
        let labels = accounts
            .iter()
            .map(|(_, label)| label.as_str())
            .collect::<Vec<_>>();
        if md_combo_h(
            ui,
            "binding",
            &mut account,
            &labels,
            ui.available_width(),
            38.,
            self.reduce_motion,
            t,
        ) {
            if let Some((id, _)) = accounts.iter().find(|(_, label)| *label == account) {
                self.bind_account(id.clone());
            }
        }
        let world =
            scene::selected_world(self.appearance.get_opt("sceneWorld").unwrap_or_default());
        let label = if self.appearance.get_opt("sceneWorld") == Some("custom") {
            "Свои обои"
        } else {
            scene::WORLDS.iter().find(|(id, _)| *id == world).unwrap().1
        };
        ui.label(
            RichText::new(format!("Пейзаж «{label}»  ·  {}", self.theme_name))
                .size(13.)
                .color(t.muted),
        );
        let compact = ui.available_width() < 350.;
        ui.columns(2, |cols| {
            if button(&mut cols[0], t, "palette", "Оформление", false) {
                ui_settings_page(self, cols[0].ctx(), 1);
                *done = true;
            }
            if button(&mut cols[1], t, "folder-open", "Папка", false) {
                self.tx
                    .open_external(self.mods_root_dir().join(&self.selected_mc), true);
            }
        });
        ui.columns(2, |cols| {
            for (i, (icon, label, action)) in [
                ("copy", "Клонировать", ProfileTransfer::Clone),
                ("archive", "Экспорт ZIP", ProfileTransfer::Export),
            ]
            .into_iter()
            .enumerate()
            {
                if button(&mut cols[i], t, icon, label, false) {
                    self.profile_transfer = Some(ProfileTransferDialog {
                        action,
                        name: String::new(),
                        include_worlds: false,
                    });
                    *done = true;
                }
            }
        });
        if !self.selected_profile.is_empty() {
            ui.columns(2, |cols| {
                if button(&mut cols[0], t, "pencil", "Переименовать", false) {
                    self.manager.edit = Some(profiles::Edit::Rename(self.selected_profile.clone()));
                }
                if button(&mut cols[1], t, "trash-2", "В корзину", false) {
                    self.manager.edit = Some(profiles::Edit::Trash);
                }
            });
        }
        ui.separator();
        ui.columns(2, |cols| {
            if button(
                &mut cols[0],
                t,
                "wrench",
                if compact {
                    "Проверка"
                } else {
                    "Восстановить файлы"
                },
                false,
            ) {
                self.start_install(true);
                *done = true;
            }
            if button(
                &mut cols[1],
                t,
                "shield-check",
                if compact {
                    "Без модов"
                } else {
                    "Без своих модов"
                },
                false,
            ) {
                self.start_game(false, true);
                *done = true;
            }
        });
        self.offline_checkbox(ui);
    }

    fn profile_confirmation(&mut self, ui: &mut Ui, t: &ResolvedTheme) {
        let Some(mut op) = self.manager.edit.take() else {
            return;
        };
        let (title, action, name) = match &mut op {
            profiles::Edit::Rename(name) => ("Переименовать профиль", "Сохранить", Some(name)),
            profiles::Edit::Trash => ("Переместить профиль в корзину?", "В корзину", None),
            profiles::Edit::Restore(_, name) => {
                ("Вернуть профиль из корзины", "Восстановить", Some(name))
            }
        };
        ui.label(RichText::new(title).font(bold_font(17.)));
        let mut enter = false;
        if let Some(value) = name {
            let field = ui.add(
                egui::TextEdit::singleline(value)
                    .char_limit(24)
                    .desired_width(f32::INFINITY),
            );
            enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        } else {
            ui.label(format!("«{}» исчезнет из списка. Все миры, настройки и моды останутся в корзине этой версии клиента.",self.selected_profile));
        }
        let mut cancel = false;
        ui.columns(2, |cols| {
            cancel = button(&mut cols[0], t, "x", "Отмена", false);
            enter |= button(&mut cols[1], t, "check", action, true);
        });
        if enter {
            self.manager.show_trash = false;
            self.manager.query.clear();
            self.edit_profile(op);
        } else if !cancel {
            self.manager.edit = Some(op);
        }
    }

    fn profile_trash(&mut self, ui: &mut Ui, t: &ResolvedTheme) {
        ui.horizontal(|ui| {
            if ui.button("Назад").clicked() {
                self.manager.show_trash = false
            }
            ui.label(
                RichText::new(format!("Корзина  ·  {}", self.selected_mc)).font(bold_font(16.)),
            );
        });
        if self.manager.trash.is_empty() {
            ui.weak("Здесь появятся удалённые профили этой версии клиента.");
        }
        for entry in &self.manager.trash {
            ui.push_id(entry.key(), |ui| {
                ui.label(RichText::new(&entry.name).font(bold_font(15.)));
                ui.label(
                    RichText::new(format!("Удалён  {}", local_date(entry.time))).color(t.muted),
                );
                if button(ui, t, "history", "Восстановить", false) {
                    self.manager.edit =
                        Some(profiles::Edit::Restore(entry.clone(), entry.name.clone()))
                }
            });
        }
    }
}

fn ui_settings_page(app: &mut CollectiveApp, ctx: &egui::Context, page: usize) {
    ctx.data_mut(|d| d.insert_temp(Id::new("settings_page"), page));
    app.switch_tab(Tab::Settings);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn looks_inherit_until_customized_and_never_copy_account_or_java() {
        let mut main = Properties::default();
        main.set("sceneWorld", "bg4");
        main.set("username", "MyName");
        main.set("java", "global");
        let mut local = Properties::default();
        local.set("java", "own");
        local.set("account", "local:demo");
        let look = appearance(&main, Some(&local));
        assert_eq!(look.get_opt("sceneWorld"), Some("bg4"));
        assert_eq!(selected_theme(&look), crate::theme::SCENE);
        assert!(look.get_opt("account").is_none());
        assert!(look.get_opt("username").is_none());
        write_appearance(&mut local, &look);
        main.set("sceneWorld", "bg1");
        assert_eq!(
            appearance(&main, Some(&local)).get_opt("sceneWorld"),
            Some("bg4")
        );
        assert_eq!(local.get_opt("java"), Some("own"));
        assert_eq!(local.get_opt("account"), Some("local:demo"));
    }

    #[test]
    fn bindings_use_provider_identity_not_list_indices() {
        let mut a = Account::local("Alice").unwrap();
        let local = account_id(&a);
        assert_eq!(local, account_id(&Account::local("ALICE").unwrap()));
        a.ely_id = Some("abc".into());
        assert_ne!(local, account_id(&a));
        let ely = account_id(&a);
        a.name = "new_name".into();
        assert_eq!(ely, account_id(&a));
    }
}
