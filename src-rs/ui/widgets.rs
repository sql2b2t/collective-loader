//! Reusable painted widgets (buttons, combo boxes, progress bar) and icon loading.

use super::*;

pub(super) fn paint_combo_label(ui: &egui::Ui, rect: Rect, text: &str, color: Color32) -> bool {
    let mut job =
        egui::text::LayoutJob::simple_singleline(text.into(), FontId::proportional(13.0), color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width());
    let galley = ui.painter().layout_job(job);
    let pos = Pos2::new(rect.left(), rect.center().y - galley.size().y * 0.5);
    let elided = galley.elided;
    ui.painter().galley(pos, galley, color);
    elided
}

#[allow(clippy::too_many_arguments)]
pub(super) fn md_combo_h(
    ui: &mut egui::Ui,
    id: &str,
    selected: &mut String,
    options: &[&str],
    width: f32,
    height: f32,
    reduce_motion: bool,
    theme: &ResolvedTheme,
) -> bool {
    let combo_id = ui.make_persistent_id(id);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), egui::Sense::click());
    let open = ui.memory(|m| m.is_popup_open(combo_id));
    if resp.clicked() {
        ui.memory_mut(|m| m.toggle_popup(combo_id));
    }

    let anim_dur = if reduce_motion {
        0.0
    } else {
        0.14 / editor::speed(ui.ctx())
    };
    let hover_t =
        ui.ctx()
            .animate_bool_with_time(combo_id.with("hover"), resp.hovered() || open, anim_dur);
    let bg = lerp_color(theme.raised, theme.raised_hover, hover_t);
    let focus_t =
        ui.ctx()
            .animate_bool_with_time(combo_id.with("open"), open || resp.has_focus(), anim_dur);
    let stroke = if focus_t > 0.01 {
        Stroke::new(
            2.0_f32,
            Color32::from_rgba_unmultiplied(
                theme.accent.r(),
                theme.accent.g(),
                theme.accent.b(),
                (focus_t * 255.0).round() as u8,
            ),
        )
    } else {
        Stroke::NONE
    };
    ui.painter().rect(rect, Rounding::same(12.0), bg, stroke);

    let label_rect = Rect::from_min_max(
        Pos2::new(rect.left() + 12.0, rect.top()),
        Pos2::new(rect.right() - 25.0, rect.bottom()),
    );
    let resp = if paint_combo_label(ui, label_rect, selected, theme.text) {
        resp.on_hover_text(selected.as_str())
    } else {
        resp
    };

    // Pink downward arrow triangle on the right
    let cx = rect.right() - 18.0;
    let cy = rect.center().y;
    let rotation = egui::emath::Rot2::from_angle(
        std::f32::consts::PI
            * ui.ctx()
                .animate_bool_with_time(combo_id.with("arrow"), open, anim_dur),
    );
    let tri = [
        Vec2::new(-4.5, -2.5),
        Vec2::new(4.5, -2.5),
        Vec2::new(0.0, 3.0),
    ]
    .into_iter()
    .map(|point| Pos2::new(cx, cy) + rotation * point)
    .collect();
    ui.painter()
        .add(Shape::convex_polygon(tri, theme.accent, Stroke::NONE));

    let mut changed = false;
    let above = resp.rect.top() - ui.ctx().screen_rect().top();
    let below = ui.ctx().screen_rect().bottom() - resp.rect.bottom();
    let height = (above.max(below) - 30.).clamp(75., 302.);
    let side = if below < (options.len() as f32 * 42. + 20.).min(320.) && above > below {
        egui::AboveOrBelow::Above
    } else {
        egui::AboveOrBelow::Below
    };
    egui::popup_above_or_below_widget(
        ui,
        combo_id,
        &resp,
        side,
        egui::PopupCloseBehavior::CloseOnClick,
        |ui| {
            ui.set_min_width(width - 10.0);
            ui.set_max_height(height + 10.);
            egui::Frame::none()
                .rounding(Rounding::same(12.0))
                .inner_margin(egui::Margin::same(5.0))
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(height)
                        .show(ui, |ui| {
                            for &opt in options {
                                let is_sel = *selected == opt;
                                let (item_rect, item_resp) = ui.allocate_exact_size(
                                    Vec2::new(ui.available_width(), 34.0),
                                    egui::Sense::click(),
                                );
                                let item_bg = if is_sel || item_resp.hovered() {
                                    theme.selected
                                } else {
                                    Color32::TRANSPARENT
                                };
                                ui.painter()
                                    .rect_filled(item_rect, Rounding::same(8.0), item_bg);
                                let label_rect = item_rect.shrink2(Vec2::new(12.0, 0.0));
                                let item_resp =
                                    if paint_combo_label(ui, label_rect, opt, theme.text) {
                                        item_resp.on_hover_text(opt)
                                    } else {
                                        item_resp
                                    };
                                if item_resp.clicked() {
                                    if *selected != opt {
                                        *selected = opt.to_string();
                                        changed = true;
                                    }
                                    ui.memory_mut(|m| m.close_popup());
                                }
                            }
                        });
                });
        },
    );
    changed
}

pub(super) fn md_color_picker(
    ui: &mut egui::Ui,
    id: &str,
    rgb: &mut [u8; 3],
    width: f32,
    theme: &ResolvedTheme,
) -> bool {
    let popup_id = ui.make_persistent_id(id);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, ROW_H), egui::Sense::click());
    let open = ui.memory(|m| m.is_popup_open(popup_id));
    if resp.clicked() {
        ui.memory_mut(|m| m.toggle_popup(popup_id));
    }

    let bg = if resp.hovered() || open {
        theme.selected
    } else {
        theme.raised
    };
    let stroke = if open {
        Stroke::new(2.0_f32, theme.accent)
    } else {
        Stroke::NONE
    };
    ui.painter().rect(rect, Rounding::same(12.0), bg, stroke);

    let swatch_rect = Rect::from_center_size(
        Pos2::new(rect.left() + 18.0, rect.center().y),
        Vec2::new(16.0, 16.0),
    );
    ui.painter().rect(
        swatch_rect,
        Rounding::same(4.0),
        Color32::from_rgb(rgb[0], rgb[1], rgb[2]),
        Stroke::new(1.0_f32, Color32::from_white_alpha(40)),
    );
    ui.painter().text(
        Pos2::new(rect.left() + 34.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        to_hex(*rgb),
        FontId::proportional(12.5),
        theme.text,
    );

    let cx = rect.right() - 16.0;
    let cy = rect.center().y;
    let tri = vec![
        Pos2::new(cx - 4.0, cy - 2.0),
        Pos2::new(cx + 4.0, cy - 2.0),
        Pos2::new(cx, cy + 3.0),
    ];
    ui.painter()
        .add(Shape::convex_polygon(tri, theme.accent, Stroke::NONE));

    let mut changed = false;
    egui::popup_below_widget(
        ui,
        popup_id,
        &resp,
        egui::PopupCloseBehavior::CloseOnClickOutside,
        |ui| {
            egui::Frame::none()
                .rounding(Rounding::same(16.0))
                .inner_margin(egui::Margin::same(12.0))
                .show(ui, |ui| {
                    let mut c = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
                    if egui::color_picker::color_picker_color32(
                        ui,
                        &mut c,
                        egui::color_picker::Alpha::Opaque,
                    ) {
                        *rgb = [c.r(), c.g(), c.b()];
                        changed = true;
                    }
                });
        },
    );
    changed
}

pub(super) async fn fetch_mod_icon(url: &str, preview: bool) -> Option<ColorImage> {
    const MAX_ICON_BYTES: usize = 3 * 1024 * 1024;
    // One shared client: reuses TLS connections across the ~40 icons of a result page.
    static CLIENT: std::sync::OnceLock<Option<reqwest::Client>> = std::sync::OnceLock::new();
    let client = CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(15))
                .user_agent("collective-local-launcher/1.0")
                .build()
                .ok()
        })
        .as_ref()?;
    let mut resp = client.get(url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    if resp
        .content_length()
        .is_some_and(|len| len > MAX_ICON_BYTES as u64)
    {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = resp.chunk().await.ok()? {
        if bytes.len().saturating_add(chunk.len()) > MAX_ICON_BYTES {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    tokio::task::spawn_blocking(move || decode_image(&bytes, if preview { 640 } else { 96 }))
        .await
        .ok()
        .flatten()
}

pub(super) fn decode_mod_icon_bytes(bytes: &[u8]) -> Option<ColorImage> {
    decode_image(bytes, 96)
}
fn decode_image(bytes: &[u8], size: u32) -> Option<ColorImage> {
    use image::{ImageDecoder, ImageReader, Limits};
    use std::io::Cursor;

    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);

    let decoder = reader.into_decoder().ok()?;
    let (w, h) = decoder.dimensions();
    if w == 0 || h == 0 || w > 4096 || h > 4096 || (w as u64) * (h as u64) > 16_777_216 {
        return None;
    }

    let img = image::DynamicImage::from_decoder(decoder).ok()?;
    let thumb = img.resize(size, size, image::imageops::FilterType::Triangle);
    let rgba = thumb.into_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Some(ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()))
}

pub(super) fn primary_button(
    ui: &mut egui::Ui,
    label: &str,
    enabled: bool,
    width: f32,
    reduce_motion: bool,
    theme: &ResolvedTheme,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(width, 44.0),
        if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    let anim_dur = if reduce_motion {
        0.0
    } else {
        0.14 / editor::speed(ui.ctx())
    };
    let hover_t =
        ui.ctx()
            .animate_bool_with_time(resp.id.with("hover"), enabled && resp.hovered(), anim_dur);
    let fill = if !enabled {
        theme.accent_disabled
    } else {
        lerp_color(theme.accent, theme.accent_hover, hover_t)
    };
    let press = ui.ctx().animate_bool_with_time(
        resp.id.with("press"),
        enabled && resp.is_pointer_button_down_on(),
        if reduce_motion {
            0.0
        } else {
            0.09 / editor::speed(ui.ctx())
        },
    );
    let surface = if reduce_motion {
        rect
    } else {
        rect.shrink(press * 1.5)
            .translate(Vec2::new(0., -1.6 * hover_t * (1. - press)))
    };
    if !reduce_motion && hover_t > 0. {
        for radius in [2., 4., 6.] {
            ui.painter().rect_filled(
                surface.expand(radius),
                22. + radius,
                theme.accent.gamma_multiply(0.055 * hover_t * (1. - press)),
            );
        }
    }
    let fill = lerp_color(fill, theme.background, press * 0.12);
    let text_col = if enabled {
        theme.on_accent
    } else {
        theme.on_accent_disabled
    };
    ui.painter()
        .rect_filled(surface, Rounding::same(22.0), fill);
    if resp.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(2.0),
            Rounding::same(23.0),
            Stroke::new(1.5_f32, theme.accent),
        );
    }
    ui.painter().text(
        surface.center(),
        egui::Align2::CENTER_CENTER,
        label,
        bold_font(13.0),
        text_col,
    );
    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}

pub(super) fn tonal_button(
    ui: &mut egui::Ui,
    label: &str,
    enabled: bool,
    size: Vec2,
    reduce_motion: bool,
    theme: &ResolvedTheme,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(
        size,
        if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    let anim_dur = if reduce_motion {
        0.0
    } else {
        0.14 / editor::speed(ui.ctx())
    };
    let hover_t =
        ui.ctx()
            .animate_bool_with_time(resp.id.with("hover"), enabled && resp.hovered(), anim_dur);
    let fill = if !enabled {
        theme.selected_disabled
    } else {
        lerp_color(theme.selected, theme.scroll_thumb, hover_t * 0.65)
    };
    let press = ui.ctx().animate_bool_with_time(
        resp.id.with("press"),
        enabled && resp.is_pointer_button_down_on(),
        if reduce_motion {
            0.0
        } else {
            0.09 / editor::speed(ui.ctx())
        },
    );
    let surface = if reduce_motion {
        rect
    } else {
        rect.shrink(press * 1.5)
    };
    let fill = lerp_color(fill, theme.background, press * 0.12);
    let text_col = if enabled { theme.text } else { theme.muted };
    ui.painter()
        .rect_filled(surface, Rounding::same(16.0), fill);
    if resp.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(2.0),
            Rounding::same(17.0),
            Stroke::new(1.5_f32, theme.accent),
        );
    }
    if let Some(icon) = match label {
        "↻" => Some("refresh-cw"),
        "×" => Some("x"),
        _ => None,
    } {
        glyph(
            ui,
            icon,
            Rect::from_center_size(rect.center(), Vec2::splat(15.)),
            text_col,
        );
    } else {
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            label,
            FontId::proportional(13.0),
            text_col,
        );
    }
    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}

pub(super) fn handle_window_resize(ctx: &egui::Context) {
    let rect = ctx.screen_rect();
    let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) else {
        return;
    };
    let edge = 6.0_f32;
    let corner = 12.0_f32;
    let left = pos.x <= rect.left() + edge;
    let right = pos.x >= rect.right() - edge;
    let top = pos.y <= rect.top() + edge;
    let bottom = pos.y >= rect.bottom() - edge;

    let near_left = pos.x <= rect.left() + corner;
    let near_right = pos.x >= rect.right() - corner;
    let near_top = pos.y <= rect.top() + corner;
    let near_bottom = pos.y >= rect.bottom() - corner;

    let dir = if (left || top) && near_left && near_top {
        Some((
            egui::ResizeDirection::NorthWest,
            egui::CursorIcon::ResizeNorthWest,
        ))
    } else if (right || top) && near_right && near_top {
        Some((
            egui::ResizeDirection::NorthEast,
            egui::CursorIcon::ResizeNorthEast,
        ))
    } else if (left || bottom) && near_left && near_bottom {
        Some((
            egui::ResizeDirection::SouthWest,
            egui::CursorIcon::ResizeSouthWest,
        ))
    } else if (right || bottom) && near_right && near_bottom {
        Some((
            egui::ResizeDirection::SouthEast,
            egui::CursorIcon::ResizeSouthEast,
        ))
    } else if left {
        Some((
            egui::ResizeDirection::West,
            egui::CursorIcon::ResizeHorizontal,
        ))
    } else if right {
        Some((
            egui::ResizeDirection::East,
            egui::CursorIcon::ResizeHorizontal,
        ))
    } else if top {
        Some((
            egui::ResizeDirection::North,
            egui::CursorIcon::ResizeVertical,
        ))
    } else if bottom {
        Some((
            egui::ResizeDirection::South,
            egui::CursorIcon::ResizeVertical,
        ))
    } else {
        None
    };

    if let Some((resize_dir, cursor)) = dir {
        ctx.set_cursor_icon(cursor);
        if ctx.input(|i| i.pointer.primary_pressed()) {
            #[cfg(target_os = "macos")]
            {
                ctx.data_mut(|d| d.insert_temp(Id::new("mac_resize_dir"), resize_dir));
            }
            #[cfg(not(target_os = "macos"))]
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(resize_dir));
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        if !ctx.input(|i| i.pointer.primary_down()) {
            ctx.data_mut(|d| d.remove::<egui::ResizeDirection>(Id::new("mac_resize_dir")));
        } else if let Some(active_dir) =
            ctx.data(|d| d.get_temp::<egui::ResizeDirection>(Id::new("mac_resize_dir")))
        {
            let delta = ctx.input(|i| i.pointer.delta());
            if delta != Vec2::ZERO {
                let cur = rect.size();
                let mut next = cur;
                match active_dir {
                    egui::ResizeDirection::East => next.x += delta.x,
                    egui::ResizeDirection::South => next.y += delta.y,
                    egui::ResizeDirection::SouthEast => {
                        next.x += delta.x;
                        next.y += delta.y;
                    }
                    egui::ResizeDirection::NorthEast => {
                        next.x += delta.x;
                    }
                    egui::ResizeDirection::SouthWest => {
                        next.y += delta.y;
                    }
                    _ => {}
                }
                next.x = next.x.max(360.0);
                next.y = next.y.max(440.0);
                if next != cur {
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(next));
                }
            }
        }
    }
}

pub(super) fn parse_optional_dim(
    raw: &str,
    min_val: u32,
    label: &str,
) -> Result<Option<u32>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let val = trimmed
        .parse::<u32>()
        .map_err(|_| format!("{label}: введи целое число или оставь пустым"))?;
    if val < min_val || val > 7680 {
        return Err(format!("{label}: допустимо от {min_val} до 7680"));
    }
    Ok(Some(val))
}

pub(super) fn draw_diamond_icon(
    painter: &egui::Painter,
    center: Pos2,
    radius: f32,
    color: Color32,
) {
    let pts = vec![
        Pos2::new(center.x, center.y - radius),
        Pos2::new(center.x + radius, center.y),
        Pos2::new(center.x, center.y + radius),
        Pos2::new(center.x - radius, center.y),
    ];
    painter.add(Shape::convex_polygon(pts, color, Stroke::NONE));
}

pub(super) fn draw_progress_bar(
    ui: &mut egui::Ui,
    busy: bool,
    progress: Option<f32>,
    reduce_motion: bool,
    theme: &ResolvedTheme,
) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 4.0), egui::Sense::hover());
    let dur = if reduce_motion {
        0.0
    } else {
        0.20 / editor::speed(ui.ctx())
    };
    let active_t = ui
        .ctx()
        .animate_bool_with_time(Id::new("busy_progress"), busy, dur);
    let fraction = motion::glide(
        ui.ctx(),
        Id::new("download_fraction"),
        progress.unwrap_or_default().clamp(0., 1.),
        29.,
        reduce_motion || progress.is_none() || !busy,
    );
    if active_t <= 0.01 {
        ui.painter()
            .rect_filled(rect, Rounding::same(2.0), theme.track_idle);
        return;
    }
    let track = lerp_color(theme.track_idle, theme.raised, active_t);
    ui.painter().rect_filled(rect, Rounding::same(2.0), track);
    let bar_col = Color32::from_rgba_unmultiplied(
        theme.accent.r(),
        theme.accent.g(),
        theme.accent.b(),
        (active_t * 255.0).round() as u8,
    );
    if progress.is_some() {
        let filled_w = (width * fraction).max(2.0);
        let bar_rect =
            Rect::from_min_max(rect.min, Pos2::new(rect.left() + filled_w, rect.bottom()));
        ui.painter()
            .rect_filled(bar_rect, Rounding::same(2.0), bar_col);
        return;
    }
    if reduce_motion {
        ui.painter()
            .rect_filled(rect, Rounding::same(2.0), theme.accent);
        return;
    }
    let raw_t = (ui.ctx().input(|i| i.time) as f32 * editor::speed(ui.ctx()) * 0.85).fract();
    let t = raw_t * raw_t * (3.0 - 2.0 * raw_t);
    let seg_w = (width * 0.35).max(30.0);
    let x0 = rect.left() - seg_w + (width + seg_w) * t;
    let bar_rect = Rect::from_min_max(
        Pos2::new(x0.max(rect.left()), rect.top()),
        Pos2::new((x0 + seg_w).min(rect.right()), rect.bottom()),
    );
    if bar_rect.width() > 0.0 {
        ui.painter()
            .rect_filled(bar_rect, Rounding::same(2.0), bar_col);
    }
}

pub(super) fn format_downloads(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(' ');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}
