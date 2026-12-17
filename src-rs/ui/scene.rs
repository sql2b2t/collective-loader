use super::CollectiveApp;
use egui::{Color32, ColorImage, Id, Mesh, Pos2, Rect, Shape, TextureHandle, TextureOptions, Vec2};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct SceneState {
    textures: std::collections::HashMap<String, TextureHandle>,
    last_texture: Option<(TextureHandle, Color32)>,
    transition: Option<((TextureHandle, Color32), Instant)>,
    phase_checked: Option<Instant>,
    local_hour: u8,
    offset: Vec2,
    last_frame: Option<Instant>,
}

pub(super) const WORLDS: &[(&str, &str)] = &[
    ("sakura", "Сакура"),
    ("bg1", "Долина"),
    ("bg2", "Рассвет"),
    ("bg3", "Замок"),
    ("bg4", "Туман"),
];

pub(super) fn selected_world(value: &str) -> &'static str {
    WORLDS
        .iter()
        .find(|(key, _)| *key == value)
        .unwrap_or(&WORLDS[0])
        .0
}

fn scene_bytes(world: &str, phase: &str) -> &'static [u8] {
    match (world, phase) {
        ("bg1", _) => include_bytes!("scene/bg1.jpg"),
        ("bg2", _) => include_bytes!("scene/bg2.jpg"),
        ("bg3", _) => include_bytes!("scene/bg3.jpg"),
        ("bg4", _) => include_bytes!("scene/bg4.jpg"),
        (_, "day") => include_bytes!("scene/sakura-day.png"),
        (_, "night") => include_bytes!("scene/sakura-night.png"),
        _ => include_bytes!("scene/sakura-dusk.png"),
    }
}

// Keep the focal point slightly below center and leave room for parallax.
pub(super) fn cover_uv(size: Vec2, frame: Vec2, parallax: bool, offset: Vec2) -> Rect {
    let scale = (frame.x / size.x).max(frame.y / size.y) * if parallax { 1.035 } else { 1. };
    let scaled = size * scale;
    let visible = (frame / scaled).min(Vec2::splat(1.));
    let margin = Vec2::splat(1.) - visible;
    let origin = margin * Vec2::new(0.5, 0.55) + offset * Vec2::new(12., 6.) / scaled;
    Rect::from_min_size(origin.clamp(Vec2::ZERO, margin).to_pos2(), visible)
}

// A triangle fan gives both the image and the vignette the same rounded edge.
pub(super) fn rounded_mesh(
    rect: Rect,
    radius: f32,
    texture: egui::TextureId,
    uv: Rect,
    color: impl Fn(Pos2) -> Color32,
) -> Mesh {
    let mut mesh = Mesh::with_texture(texture);
    let center = rect.center();
    let map_uv = |p: Pos2| {
        Pos2::new(
            egui::remap(p.x, rect.x_range(), uv.x_range()),
            egui::remap(p.y, rect.y_range(), uv.y_range()),
        )
    };
    mesh.vertices.push(egui::epaint::Vertex {
        pos: center,
        uv: map_uv(center),
        color: color(center),
    });
    let r = radius.min(rect.width() * 0.5).min(rect.height() * 0.5);
    let corners = [
        (
            Pos2::new(rect.right() - r, rect.top() + r),
            -std::f32::consts::FRAC_PI_2,
        ),
        (Pos2::new(rect.right() - r, rect.bottom() - r), 0.0),
        (
            Pos2::new(rect.left() + r, rect.bottom() - r),
            std::f32::consts::FRAC_PI_2,
        ),
        (
            Pos2::new(rect.left() + r, rect.top() + r),
            std::f32::consts::PI,
        ),
    ];
    for (c, a) in corners {
        for i in 0..=8 {
            let t = a + i as f32 * std::f32::consts::FRAC_PI_2 / 8.0;
            let p = c + Vec2::new(t.cos(), t.sin()) * r;
            mesh.vertices.push(egui::epaint::Vertex {
                pos: p,
                uv: map_uv(p),
                color: color(p),
            });
        }
    }
    for i in 1..=36 {
        mesh.add_triangle(0, i, if i == 36 { 1 } else { i + 1 });
    }
    mesh
}

// Soft ellipses use a transparent outer ring, avoiding expensive blur passes.
pub(super) fn soft_ellipse(
    painter: &egui::Painter,
    center: Pos2,
    radii: Vec2,
    rgb: [u8; 3],
    alpha: u8,
) {
    let mut mesh = Mesh::default();
    let color = |a| Color32::from_rgba_unmultiplied(rgb[0], rgb[1], rgb[2], a);
    mesh.vertices.push(egui::epaint::Vertex {
        pos: center,
        uv: egui::epaint::WHITE_UV,
        color: color(alpha),
    });
    const N: u32 = 24;
    for i in 0..=N {
        let angle = i as f32 * std::f32::consts::TAU / N as f32;
        mesh.vertices.push(egui::epaint::Vertex {
            pos: center + Vec2::new(angle.cos() * radii.x, angle.sin() * radii.y),
            uv: egui::epaint::WHITE_UV,
            color: Color32::TRANSPARENT,
        });
        if i > 0 {
            mesh.add_triangle(0, i, i + 1);
        }
    }
    painter.add(Shape::mesh(mesh));
}

fn photo_effects(
    painter: &egui::Painter,
    rect: Rect,
    world: &str,
    phase: &str,
    t: f32,
    amount: f32,
) {
    let density = (amount / 100.0).clamp(0.0, 1.0);
    let brightness = if phase == "night" {
        1.0
    } else if phase == "dusk" {
        0.8
    } else {
        0.48
    };
    if world == "bg3" {
        let inner = rect.shrink(32.0);
        if inner.width() <= 0.0 || inner.height() <= 0.0 {
            return;
        }
        let random = |seed: f32| (seed.sin() * 43758.547).fract().abs();
        for i in 0..(density * 32.0).round() as usize {
            let f = i as f32 + 1.0;
            let x =
                random(f * 127.1) + (t * (0.08 + random(f * 41.0) * 0.09) + f * 3.1).sin() * 0.025;
            let y =
                random(f * 311.7) + (t * (0.09 + random(f * 61.0) * 0.1) + f * 7.0).cos() * 0.04;
            let p = Pos2::new(
                egui::lerp(inner.x_range(), x.clamp(0.0, 1.0)),
                egui::lerp(inner.y_range(), y.clamp(0.0, 1.0)),
            );
            let glow = (0.5 + 0.5 * (t * 1.1 + f * 4.7).sin()).powi(2);
            soft_ellipse(
                painter,
                p,
                Vec2::splat(8.0),
                [255, 222, 125],
                (glow * brightness * 100.0 * density) as u8,
            );
            painter.circle_filled(
                p,
                1.2 + glow,
                Color32::from_rgba_unmultiplied(
                    255,
                    239,
                    177,
                    (glow * brightness * 220.0 * density) as u8,
                ),
            );
        }
    } else {
        // Software fallback: small, fully contained glows, so no rectangular crop is visible.
        let inner = rect.shrink(45.0);
        if inner.width() <= 0.0 || inner.height() <= 0.0 {
            return;
        }
        let tint = if world == "bg2" {
            [255, 218, 176]
        } else {
            [220, 226, 232]
        };
        for i in 0..3 {
            let x = 0.2 + i as f32 * 0.3 + (t * 0.06 + i as f32).sin() * 0.025;
            let p = Pos2::new(
                egui::lerp(inner.x_range(), x),
                egui::lerp(inner.y_range(), 0.52),
            );
            soft_ellipse(
                painter,
                p,
                Vec2::new(
                    35.0_f32.min(inner.width() * 0.1),
                    18.0_f32.min(inner.height() * 0.2),
                ),
                tint,
                (density * 18.0) as u8,
            );
        }
    }
}

fn local_hour() -> u8 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as libc::time_t;
    let mut time = std::mem::MaybeUninit::<libc::tm>::uninit();
    // SAFETY: both APIs write a complete tm on success, without using shared static storage.
    unsafe {
        #[cfg(unix)]
        if libc::localtime_r(&now, time.as_mut_ptr()).is_null() {
            return 12;
        }
        #[cfg(windows)]
        if libc::localtime_s(time.as_mut_ptr(), &now) != 0 {
            return 12;
        }
        time.assume_init().tm_hour as u8
    }
}
impl CollectiveApp {
    pub(super) fn paint_scene(&mut self, ui: &mut egui::Ui, rect: Rect) {
        if rect.width() <= 0.0 || rect.height() <= 0.0 {
            return;
        }
        let ctx = ui.ctx().clone();
        let state = &mut self.scene_state;
        let now = Instant::now();
        if state
            .phase_checked
            .is_none_or(|v| now.duration_since(v) >= Duration::from_secs(60))
        {
            state.local_hour = local_hour();
            state.phase_checked = Some(now);
        }
        let custom = self.wallpaper.texture();
        let world = if custom.is_some() {
            "custom"
        } else {
            selected_world(self.appearance.get_opt("sceneWorld").unwrap_or_default())
        };
        let radius = 22. * super::editor::radius(&self.appearance);
        let speed = super::editor::speed(&ctx);
        let photo = world != "sakura";
        let phase_prop = if custom.is_some() {
            self.appearance.get("sceneFilePhase", "day")
        } else {
            self.appearance.get("scenePhase", "auto")
        };
        let phase = match phase_prop.as_str() {
            "day" => "day",
            "dusk" => "dusk",
            "night" => "night",
            _ if state.local_hour >= 21 || state.local_hour < 6 => "night",
            _ if state.local_hour >= 17 || state.local_hour < 8 => "dusk",
            _ => "day",
        };
        let key = if photo {
            world.to_owned()
        } else {
            format!("{world}-{phase}")
        };
        let tint = match (photo, phase) {
            (true, "dusk") => Color32::from_rgb(255, 202, 189),
            (true, "night") => Color32::from_rgb(104, 119, 170),
            _ => Color32::WHITE,
        };
        let texture = custom.cloned().unwrap_or_else(|| {
            state
                .textures
                .entry(key.clone())
                .or_insert_with(|| {
                    let image = image::load_from_memory(scene_bytes(world, phase))
                        .expect("embedded scene")
                        .to_rgba8();
                    let size = [image.width() as usize, image.height() as usize];
                    ctx.load_texture(
                        format!("scene-{key}"),
                        ColorImage::from_rgba_unmultiplied(size, image.as_raw()),
                        if photo {
                            TextureOptions::LINEAR
                        } else {
                            TextureOptions::NEAREST
                        },
                    )
                })
                .clone()
        });
        if let Some(last) = state.last_texture.replace((texture.clone(), tint)) {
            if last.0.id() != texture.id() || last.1 != tint {
                state.transition = Some((last, now));
            }
        }
        let effects = self.appearance.get_opt("scenePetals") != Some("false");
        let weather = self.appearance.get_opt("sceneWeather").unwrap_or("auto");
        let petals = effects && weather == "auto" && custom.is_none();
        let water = !photo && self.appearance.get("sceneWater", "true") == "true";
        let parallax =
            self.appearance.get("sceneParallax", "true") == "true" && !self.reduce_motion;
        let amount = super::editor::percent(&self.appearance, "sceneAmount", 58, 0, 100) as f32;
        let strength =
            super::editor::percent(&self.appearance, "sceneStrength", 62, 0, 100) as f32 / 100.;
        let pointer = ctx.input(|i| i.pointer.hover_pos());
        let target = if parallax {
            pointer
                .filter(|p| rect.contains(*p))
                .map(|p| {
                    Vec2::new(
                        (p.x - rect.center().x) * 2.0 / rect.width(),
                        (p.y - rect.center().y) * 2.0 / rect.height(),
                    )
                })
                .unwrap_or(Vec2::ZERO)
        } else {
            Vec2::ZERO
        };
        let dt = state
            .last_frame
            .map_or(0.016, |t| now.duration_since(t).as_secs_f32().min(0.05));
        state.last_frame = Some(now);
        state.offset += (target - state.offset) * (1.0 - (-7.5 * dt * speed).exp());
        if !parallax {
            state.offset = Vec2::ZERO;
        }
        let moving = parallax && (state.offset - target).length_sq() > 0.00001;
        let animated = !self.reduce_motion
            && (((petals || (effects && weather != "auto")) && amount > 0.0)
                || (water && strength > 0.0)
                || (phase == "night" && !photo));
        if animated || moving {
            super::motion::animate_visible(&ctx);
        } else if phase_prop == "auto" {
            ctx.request_repaint_after(Duration::from_secs(60));
        }
        let t = self.shader_time;
        let scene_uv = |size| cover_uv(size, rect.size(), parallax, state.offset);
        let uv = scene_uv(texture.size_vec2());
        let painter = ui.painter().with_clip_rect(rect);
        painter.add(Shape::mesh(rounded_mesh(
            rect,
            radius,
            texture.id(),
            uv,
            |_| tint,
        )));
        if let Some(((previous, previous_tint), start)) = &state.transition {
            let progress = start.elapsed().as_secs_f32() * speed / 0.58;
            if progress < 1. && !self.reduce_motion {
                let fade = (1. - progress).powi(2);
                painter.add(Shape::mesh(rounded_mesh(
                    rect,
                    radius,
                    previous.id(),
                    scene_uv(previous.size_vec2()),
                    |_| previous_tint.gamma_multiply(fade),
                )));
                ctx.request_repaint();
            } else {
                state.transition = None;
            }
        }
        let to_screen = |x: f32, y: f32| {
            Pos2::new(
                rect.left() + (x / 480.0 - uv.left()) / uv.width() * rect.width(),
                rect.top() + (y / 183.0 - uv.top()) / uv.height() * rect.height(),
            )
        };
        let unit = rect.width() / (uv.width() * 480.0);
        if animated {
            if water && strength > 0.0 {
                if state.transition.is_none() {
                    // A small UV mesh displaces only the lake, leaving the skyline and shore fixed.
                    let mut lake = Mesh::with_texture(texture.id());
                    let cols = 16u32;
                    let smooth = |v: f32| {
                        let v = v.clamp(0., 1.);
                        v * v * (3. - 2. * v)
                    };
                    for y in 129..=176u32 {
                        let fy = y as f32 / 183.;
                        let amp = strength / 0.65
                            * smooth((fy - 0.71) / 0.03)
                            * smooth((0.96 - fy) / 0.08);
                        for x in 0..=cols {
                            let fx = 0.28 + 0.48 * x as f32 / cols as f32;
                            let weight =
                                amp * smooth((fx - 0.28) / 0.2) * smooth((0.76 - fx) / 0.08);
                            let delta = ((y as f32 * 2.7 + t * 1.35 + fx * 11.).sin()
                                + 0.55 * (y as f32 * 5.2 - t * 1.85).sin())
                                * weight
                                * 0.0055;
                            let pos = to_screen(fx * 480., y as f32);
                            lake.vertices.push(egui::epaint::Vertex {
                                pos,
                                uv: Pos2::new(fx + delta, fy),
                                color: Color32::WHITE,
                            });
                            if x > 0 && y > 129 {
                                let i = lake.vertices.len() as u32 - 1;
                                lake.add_triangle(i - cols - 2, i - 1, i);
                                lake.add_triangle(i - cols - 2, i, i - cols - 1);
                            }
                        }
                    }
                    painter
                        .with_clip_rect(rect.shrink(8.))
                        .add(Shape::mesh(lake));
                }
                for i in 0..45 {
                    let f = i as f32;
                    let p = to_screen(
                        292.0 + (f * 14.0).sin() * 38.0 + (t * 1.35 + f).sin() * 6.0,
                        131.0 + (i * 7 % 26) as f32,
                    );
                    let alpha =
                        (0.46 * strength * (t * 2.2 + f * 4.0).sin().max(0.0) * 255.0) as u8;
                    if rect.shrink(22.0).contains(p) {
                        painter.rect_filled(
                            Rect::from_min_size(
                                p,
                                Vec2::new((3 + i % 11) as f32 * unit, unit.max(1.0)),
                            ),
                            0.0,
                            Color32::from_rgba_unmultiplied(255, 230, 174, alpha),
                        );
                    }
                }
            }
            if !photo {
                for i in 0..27 {
                    let a = (t * 1.4 + i as f32 * 8.0).sin().max(0.0).powi(5);
                    let p = to_screen((37 + i * 29 % 319) as f32, (5 + i * 19 % 46) as f32);
                    if rect.shrink(22.0).contains(p) {
                        painter.rect_filled(
                            Rect::from_min_size(p, Vec2::splat(unit.max(1.0))),
                            0.0,
                            Color32::from_rgba_unmultiplied(255, 241, 222, (a * 219.0) as u8),
                        );
                    }
                }
            }
            if effects && weather != "auto" && amount > 0.0 {
                super::weather::paint(&painter, rect, radius, weather, t, amount);
            }
            if photo && petals && amount > 0.0 {
                let fade = state.transition.as_ref().map_or(1.0, |(_, start)| {
                    1.0 - (1.0 - (start.elapsed().as_secs_f32() * speed / 0.58).clamp(0.0, 1.0))
                        .powi(2)
                });
                let shader_mode = match world {
                    "bg1" => 1.0,
                    "bg2" => 2.0,
                    "bg4" => 3.0,
                    _ => 0.0,
                };
                let has_shader =
                    shader_mode > 0.0 && self.shader.lock().map(|g| g.is_some()).unwrap_or(false);
                if has_shader {
                    let phase_light = if phase == "night" {
                        0.28
                    } else if phase == "dusk" {
                        0.75
                    } else {
                        1.0
                    };
                    let uniforms = crate::shader::ShaderUniforms {
                        width: rect.width(),
                        height: rect.height(),
                        time: t,
                        bg: [0.0; 3],
                        surface: [0.0; 3],
                        accent: [0.0; 3],
                        mouse: [0.0; 2],
                        pulse: 0.0,
                        radius,
                    };
                    let scene = crate::shader::SceneUniforms {
                        mode: shader_mode,
                        amount: amount / 100.0 * fade * phase_light,
                        uv: [uv.left(), uv.top(), uv.right(), uv.bottom()],
                    };
                    painter.add(crate::shader::make_scene_callback(
                        rect,
                        self.shader.clone(),
                        uniforms,
                        scene,
                    ));
                } else {
                    photo_effects(&painter, rect, world, phase, t, amount * fade);
                }
            }
            if petals && !photo {
                for i in 0..((amount * 0.64).round() as usize).min(64) {
                    let f = i as f32;
                    let z = 0.35 + 0.65 * ((i * 113 % 71) as f32) / 71.0;
                    let phase = f * 4.8;
                    let x = (f * 199.7 - t * (8.0 + 13.0 * z)
                        + (t * 0.92 + phase).sin() * 10.0
                        + (t * 0.5).sin() * 9.0)
                        .rem_euclid(550.0)
                        - 18.0;
                    let y = (f * 73.9 + t * (6.0 + 10.0 * z) + (t * 1.4 + phase).sin() * 3.0)
                        .rem_euclid(207.0)
                        - 12.0;
                    if x < 184.0 && y > 90.0 {
                        continue;
                    }
                    let p = to_screen(x, y);
                    if !rect.shrink(22.0).contains(p) {
                        continue;
                    }
                    let color = if world == "sakura" {
                        [255, 148, 177]
                    } else {
                        [207, 234, 255]
                    };
                    let w =
                        (5.0 * z * (0.45 + 0.55 * (t * 2.0 + phase).cos().abs()) * unit).max(1.0);
                    let h = (3.0 * z * unit).max(1.0);
                    let alpha = ((0.38 + z * 0.58) * 225.0) as u8;
                    let rotation =
                        egui::emath::Rot2::from_angle((phase + t * 1.7).sin() * 1.1 - 0.55);
                    let petal = |points: &[(f32, f32)], fill| {
                        let polygon = points
                            .iter()
                            .map(|(x, y)| p + rotation * Vec2::new(x * w, y * h))
                            .collect();
                        painter.add(Shape::convex_polygon(polygon, fill, egui::Stroke::NONE));
                    };
                    petal(
                        &[
                            (-0.55, -0.15),
                            (-0.18, -0.53),
                            (0.5, -0.32),
                            (0.45, 0.22),
                            (0.1, 0.58),
                            (-0.55, 0.24),
                        ],
                        Color32::from_rgba_unmultiplied(color[0], color[1], color[2], alpha),
                    );
                    petal(
                        &[(-0.25, -0.4), (0.35, -0.45), (0.15, -0.1), (-0.22, 0.)],
                        Color32::from_white_alpha(alpha / 2),
                    );
                }
            }
        }
        // A multi-stop mesh reproduces the left-to-right text scrim and bottom shade.
        let scrim = rounded_mesh(
            rect,
            radius,
            egui::TextureId::default(),
            Rect::from_min_max(Pos2::ZERO, Pos2::ZERO),
            |p| {
                let x = (p.x - rect.left()) / rect.width();
                let y = (p.y - rect.top()) / rect.height();
                let left = if x <= 0.36 {
                    egui::lerp(230.0..=107.0, x / 0.36)
                } else if x <= 0.65 {
                    egui::lerp(107.0..=0.0, (x - 0.36) / 0.29)
                } else {
                    0.0
                };
                let bottom = if y > 0.6 { 94.0 * (y - 0.6) / 0.4 } else { 0.0 };
                Color32::from_rgba_unmultiplied(
                    24,
                    20,
                    35,
                    (left + bottom * (1.0 - left / 255.0)) as u8,
                )
            },
        );
        painter.add(Shape::mesh(scrim));
    }
}

pub(super) fn thumbnail(
    ui: &mut egui::Ui,
    world: &str,
    label: &str,
    selected: bool,
    t: &super::ResolvedTheme,
) -> egui::Response {
    let id = Id::new(("preview", world));
    let texture = ui
        .ctx()
        .data(|d| d.get_temp::<TextureHandle>(id))
        .unwrap_or_else(|| {
            let img = image::load_from_memory(scene_bytes(world, "dusk"))
                .unwrap()
                .to_rgba8();
            let texture = ui.ctx().load_texture(
                world,
                ColorImage::from_rgba_unmultiplied(
                    [img.width() as usize, img.height() as usize],
                    img.as_raw(),
                ),
                TextureOptions::LINEAR,
            );
            ui.ctx().data_mut(|d| d.insert_temp(id, texture.clone()));
            texture
        });
    let count = WORLDS.len() as f32;
    let w = ((ui.max_rect().width() - count - ui.spacing().item_spacing.x * (count - 1.)) / count)
        .clamp(44., 136.);
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(w, if w < 62. { 74. } else { 88. }),
        egui::Sense::click(),
    );
    let image = Rect::from_min_size(rect.min, Vec2::new(w, if w < 62. { 48. } else { 60. }));
    egui::Image::new(&texture)
        .uv(cover_uv(
            texture.size_vec2(),
            image.size(),
            false,
            Vec2::ZERO,
        ))
        .rounding(10.)
        .paint_at(ui, image);
    let active = selected || response.hovered();
    if active {
        ui.painter()
            .rect_stroke(image, 10., egui::Stroke::new(2_f32, t.accent));
    }
    ui.painter().text(
        rect.center_bottom(),
        egui::Align2::CENTER_BOTTOM,
        label,
        egui::FontId::proportional(if w < 62. { 11. } else { 13. }),
        if active { t.accent } else { t.text },
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn embedded_worlds_match_the_canvas() {
        for &(world, _) in WORLDS {
            for phase in ["day", "dusk", "night"] {
                let image = image::load_from_memory(scene_bytes(world, phase)).unwrap();
                let size = Vec2::new(image.width() as f32, image.height() as f32);
                for offset in [Vec2::splat(-1.), Vec2::splat(1.)] {
                    let uv = cover_uv(size, Vec2::new(900., 250.), true, offset);
                    assert!(Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.)).contains_rect(uv));
                    assert!((uv.width() * size.x / (uv.height() * size.y) - 3.6).abs() < 0.001);
                }
            }
        }
    }

    #[test]
    fn rounded_frame_has_valid_texture_coordinates() {
        let rect = Rect::from_min_size(Pos2::new(14., 105.), Vec2::new(332., 125.));
        let uv = Rect::from_min_max(Pos2::new(0.1, 0.2), Pos2::new(0.9, 0.8));
        let mesh = rounded_mesh(rect, 22., egui::TextureId::Managed(1), uv, |_| {
            Color32::WHITE
        });
        assert!(mesh.is_valid());
        for v in mesh.vertices {
            assert!(rect.expand(0.001).contains(v.pos));
            assert!(uv.expand(0.001).contains(v.uv));
        }
    }
}
