//! Resolve launch warnings and select a whole mod set without blocking the GUI thread.
use super::*;
use crate::{lock, snapshots};
use tokio::sync::oneshot;

pub(super) enum Dialog {
    Compatibility {
        warnings: Vec<String>,
        proceed: oneshot::Sender<()>,
    },
    Points {
        result: Receiver<Result<(Vec<snapshots::Snapshot>, usize), String>>,
        skipped: usize,
        points: Option<Vec<snapshots::Snapshot>>,
        selected: Option<usize>,
    },
}

pub(super) async fn preflight(root: PathBuf, mc: &'static str, tx: &EventTx) -> Result<(), String> {
    let warnings = tokio::task::spawn_blocking(move || {
        lock::with_install_lock(&root, || {
            snapshots::recover_locked(&root, mc)?;
            crate::library::compatibility(&root, mc).map(|(_, issues)| issues)
        })
    })
    .await
    .map_err(|e| e.to_string())??;
    if warnings.is_empty() {
        return Ok(());
    }
    let (proceed, rx) = oneshot::channel();
    tx.send(UiEvent::Review(Dialog::Compatibility { warnings, proceed }));
    rx.await.map_err(|_| CANCELLED.to_owned())
}

fn stamp(point: &snapshots::Snapshot) -> String {
    point
        .id
        .split('-')
        .next()
        .and_then(|v| v.parse::<u64>().ok())
        .map(|ns| manager::local_date(ns / 1_000_000_000))
        .unwrap_or_default()
}

impl CollectiveApp {
    pub(super) fn open_snapshots(&mut self) {
        if self.prep_tasks != 0 || self.review.is_some() {
            return;
        }
        let root = self.mods_root_dir();
        let mc = self.selected_mc.clone();
        let ctx = self.tx.ctx.clone();
        let (tx, result) = mpsc::channel();
        self.review = Some(Dialog::Points {
            result,
            skipped: 0,
            points: None,
            selected: None,
        });
        self.rt.spawn_blocking(move || {
            let _ = tx.send(snapshots::history(&root, &mc));
            ctx.request_repaint();
        });
    }

    pub(super) fn review_dialog(&mut self, ctx: &egui::Context, t: &ResolvedTheme) {
        let Some(mut review) = self.review.take() else {
            return;
        };
        let title = match &mut review {
            Dialog::Compatibility { proceed, .. } => {
                if proceed.is_closed() {
                    return;
                }
                "Проверь совместимость модов"
            }
            Dialog::Points {
                result,
                points,
                skipped,
                ..
            } => {
                if points.is_none() {
                    match result.try_recv() {
                        Ok(Ok((list, count))) => {
                            *skipped = count;
                            *points = Some(list);
                        }
                        Ok(Err(err)) => {
                            self.show_error(err);
                            return;
                        }
                        Err(mpsc::TryRecvError::Disconnected) => {
                            self.show_error("Не удалось прочитать точки восстановления");
                            return;
                        }
                        Err(mpsc::TryRecvError::Empty) => {}
                    }
                }
                "Точки восстановления"
            }
        };
        let mut open = true;
        let mut cancel = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut proceed = false;
        let mut manage = false;
        let mut apply = None;
        egui::Window::new(title).open(&mut open).collapsible(false).resizable(false)
            .anchor(egui::Align2::CENTER_CENTER,[0.,0.]).show(ctx,|ui|{
            ui.set_width((ctx.screen_rect().width()-60.).min(515.));
            ui.spacing_mut().item_spacing.y=9.;
            let name=if self.selected_profile.is_empty(){DEFAULT_PROFILE}else{&self.selected_profile};
            ui.label(RichText::new(format!("{name}  ·  {}",self.selected_mc)).color(t.accent));
            let max_h=(ctx.screen_rect().height()-258.).clamp(94.,325.);
            match &mut review {
                Dialog::Compatibility{warnings,..}=>{
                    ui.label("Проверка Fabric нашла возможные проблемы. Игра может не запуститься.");
                    egui::ScrollArea::vertical().max_height(max_h).show(ui,|ui|{
                        for warning in warnings.iter(){ui.separator();ui.label(warning);}
                    });
                    ui.horizontal_wrapped(|ui|{
                        manage=ui.button("Открыть моды").clicked();
                        proceed=ui.button("Всё равно играть").clicked();
                        cancel|=ui.button("Отмена").clicked();
                    });
                }
                Dialog::Points{points:Some(list),selected,skipped,..}=>{
                    if *skipped > 0 {
                        ui.label(format!("Пропущено повреждённых точек: {skipped}. Их файлы сохранены."));
                    }
                    if let Some(point)=selected.and_then(|i|list.get(i)) {
                        egui::ScrollArea::vertical().id_salt(&point.id).max_height(max_h+40.).show(ui,|ui|{
                            ui.label(RichText::new(&point.description).font(bold_font(16.)));
                            ui.label(format!("{}  ·  файлов {}",stamp(point),point.names.len()));
                            if point.names.is_empty() {
                                ui.label("В этом наборе нет модов. Пользовательские моды с поддерживаемыми именами будут убраны из профиля.");
                            } else {
                                ui.label("Моды с поддерживаемыми именами заменятся файлами из этого набора.");
                            }
                            ui.label(RichText::new("Сохраним текущий набор отдельной точкой. Миры, настройки и встроенные моды останутся на месте.").color(t.muted));
                            for name in &point.names {
                                ui.separator();
                                if name.to_ascii_lowercase().ends_with(".disabled") {
                                    ui.label(RichText::new(format!("{}  ·  выключен", &name[..name.len()-".disabled".len()])).color(t.muted));
                                } else {
                                    ui.label(name);
                                }
                            }
                        });
                        ui.horizontal_wrapped(|ui|{
                            if ui.button("Восстановить").clicked(){apply=Some(point.id.clone())}
                            if ui.button("Назад").clicked(){*selected=None}
                        });
                    } else if list.is_empty() {
                        ui.label("Пока нет сохранённых наборов. Перед изменением модов лоадер создаст первую точку.");
                    } else {
                        ui.label(RichText::new("Хранится до 20 наборов пользовательских модов. Выбери точку для просмотра.").color(t.muted));
                        egui::ScrollArea::vertical().max_height(max_h).show(ui,|ui|{
                            for (i,p) in list.iter().enumerate() {
                                let label=format!("{}\n{}  ·  файлов {}",p.description,stamp(p),p.names.len());
                                if ui.add_sized([ui.available_width(),55.],egui::Button::new(label).wrap()).clicked(){*selected=Some(i)}
                            }
                        });
                    }
                }
                _=>{ui.spinner();}
            }
        });
        if !open || cancel {
            return;
        }
        if let Some(id) = apply {
            let (root, mc, tx) = (
                self.mods_root_dir(),
                self.selected_mc.clone(),
                self.tx.clone(),
            );
            self.prep_tasks += 1;
            self.status = "Восстанавливаю моды…".into();
            self.rt.spawn_blocking(move || {
                let res =
                    snapshots::apply(&root, &mc, &id).map(|_| "Набор модов восстановлен".into());
                tx.send(UiEvent::ModChangeDone(res))
            });
        } else if manage {
            self.open_installed()
        } else if proceed {
            if let Dialog::Compatibility { proceed, .. } = review {
                let _ = proceed.send(());
            }
        } else {
            self.review = Some(review)
        }
    }
}
