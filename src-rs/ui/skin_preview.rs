//! Small software-projected Minecraft model rendered with egui meshes.
use super::*;

#[derive(Clone, Copy)]
struct V(f32, f32, f32);
impl V {
    fn rotate(self, yaw: f32, pitch: f32) -> Self {
        let (sy, cy) = yaw.sin_cos();
        let (sp, cp) = pitch.sin_cos();
        let x = self.0 * cy + self.2 * sy;
        let z = -self.0 * sy + self.2 * cy;
        V(x, self.1 * cp - z * sp, self.1 * sp + z * cp)
    }
}
struct Face {
    points: [V; 4],
    uv: [f32; 4],
    mirror: bool,
    shade: u8,
}
fn cube(out: &mut Vec<Face>, center: V, size: V, uv: (f32, f32), mirror: bool, inflate: f32) {
    let (x, y, z) = (center.0, center.1, center.2);
    let (w, h, d) = (size.0, size.1, size.2);
    let (a, b, c) = (w / 2. + inflate, h / 2. + inflate, d / 2. + inflate);
    let (u, v) = uv;
    // Vertices are wound clockwise as seen from outside; UV coordinates follow the vanilla net.
    let specs = [
        (
            [
                V(x - a, y - b, z - c),
                V(x + a, y - b, z - c),
                V(x + a, y + b, z - c),
                V(x - a, y + b, z - c),
            ],
            [u + d, v + d, u + d + w, v + d + h],
            255,
        ),
        (
            [
                V(x + a, y - b, z + c),
                V(x - a, y - b, z + c),
                V(x - a, y + b, z + c),
                V(x + a, y + b, z + c),
            ],
            [u + 2. * d + w, v + d, u + 2. * d + 2. * w, v + d + h],
            190,
        ),
        (
            [
                V(x - a, y - b, z + c),
                V(x - a, y - b, z - c),
                V(x - a, y + b, z - c),
                V(x - a, y + b, z + c),
            ],
            [u, v + d, u + d, v + d + h],
            205,
        ),
        (
            [
                V(x + a, y - b, z - c),
                V(x + a, y - b, z + c),
                V(x + a, y + b, z + c),
                V(x + a, y + b, z - c),
            ],
            [u + d + w, v + d, u + 2. * d + w, v + d + h],
            225,
        ),
        (
            [
                V(x - a, y - b, z + c),
                V(x + a, y - b, z + c),
                V(x + a, y - b, z - c),
                V(x - a, y - b, z - c),
            ],
            [u + d, v, u + d + w, v + d],
            255,
        ),
        (
            [
                V(x - a, y + b, z - c),
                V(x + a, y + b, z - c),
                V(x + a, y + b, z + c),
                V(x - a, y + b, z + c),
            ],
            [u + d + w, v, u + d + 2. * w, v + d],
            175,
        ),
    ];
    for (index, (points, mut uv, shade)) in specs.into_iter().enumerate() {
        if mirror && index == 2 {
            uv = specs[3].1;
        }
        if mirror && index == 3 {
            uv = specs[2].1;
        }
        out.push(Face {
            points,
            uv,
            mirror,
            shade,
        });
    }
}

fn texture(ctx: &egui::Context, value: Option<&str>) -> (TextureHandle, bool, bool) {
    let key = value.unwrap_or("default");
    let id = Id::new(("skin-preview", key));
    if let Some(cached) = ctx.data_mut(|d| d.get_temp::<(TextureHandle, bool, bool)>(id)) {
        return cached;
    }
    let decoded = value.and_then(crate::skins::skin_data);
    let old_face = if decoded.is_none() {
        value
            .and_then(|v| hex::decode(v).ok())
            .filter(|v| v.len() == 256)
    } else {
        None
    };
    let (bytes, slim) = decoded.unwrap_or_else(|| (crate::skins::default_skin().to_vec(), false));
    let img = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
        .or_else(|_| {
            image::load_from_memory_with_format(
                crate::skins::default_skin(),
                image::ImageFormat::Png,
            )
        })
        .expect("embedded skin")
        .into_rgba8();
    let legacy = img.height() == 32;
    let mut pixels = img.into_raw();
    if let Some(face) = old_face {
        for y in 0..8 {
            for x in 0..8 {
                let dest = ((y + 8) * 64 + x + 8) * 4;
                let source = (y * 8 + x) * 4;
                pixels[dest..dest + 4].copy_from_slice(&face[source..source + 4]);
                pixels[((y + 8) * 64 + x + 40) * 4 + 3] = 0;
            }
        }
    }
    // The base layer is always opaque. Legacy skins sometimes use an entirely opaque unused hat.
    if legacy {
        let opaque_hat = (0..16).all(|y| (32..64).all(|x| pixels[(y * 64 + x) * 4 + 3] == 255));
        if opaque_hat {
            for y in 0..16 {
                for x in 32..64 {
                    pixels[(y * 64 + x) * 4 + 3] = 0;
                }
            }
        }
    }
    for (x0, y0, x1, y1) in [(0, 0, 32, 16), (0, 16, 56, 32)] {
        for y in y0..y1 {
            for x in x0..x1 {
                pixels[(y * 64 + x) * 4 + 3] = 255;
            }
        }
    }
    if !legacy {
        for (x0, y0, x1, y1) in [(16, 48, 32, 64), (32, 48, 48, 64)] {
            for y in y0..y1 {
                for x in x0..x1 {
                    pixels[(y * 64 + x) * 4 + 3] = 255;
                }
            }
        }
    }
    if legacy {
        pixels.resize(64 * 64 * 4, 0);
    }
    let handle = ctx.load_texture(
        format!("skin-preview-{:?}", id),
        ColorImage::from_rgba_unmultiplied([64, 64], &pixels),
        egui::TextureOptions::NEAREST,
    );
    let result = (handle, slim, legacy);
    ctx.data_mut(|d| d.insert_temp(id, result.clone()));
    result
}

pub(super) fn show(ui: &mut egui::Ui, value: Option<&str>, reduce_motion: bool) {
    let compact = ui.available_width() < 370.;
    let size = if compact {
        Vec2::new(108., 154.)
    } else {
        Vec2::new(152., 190.)
    };
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
    let accent = ui.visuals().selection.stroke.color;
    let base = ui.visuals().widgets.noninteractive.bg_fill;
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect, 14., lerp_color(base, accent, 0.07));
    painter.rect_stroke(
        rect.shrink(0.5),
        14.,
        Stroke::new(1.0_f32, lerp_color(base, accent, 0.19)),
    );
    painter.add(egui::epaint::EllipseShape::filled(
        rect.center_bottom() - Vec2::new(0., size.y * 0.105),
        Vec2::new(size.x * 0.25, 4.),
        Color32::from_black_alpha(65),
    ));
    let control = Rect::from_center_size(rect.right_bottom() - Vec2::splat(15.), Vec2::splat(24.));
    let toggle = ui.interact(
        control,
        response.id.with("auto-toggle"),
        egui::Sense::click(),
    );
    let id = response.id.with("rotation-v2");
    // Keep elapsed time and velocity in the state so resuming never jumps to wall-clock time.
    let now = ui.input(|i| i.time);
    let (mut yaw, mut pitch, mut paused, mut velocity, last_time, mut last_drag) =
        ui.ctx().data_mut(|d| {
            d.get_temp::<(f32, f32, bool, f32, f64, f64)>(id)
                .unwrap_or((-0.35, -0.10, false, 0., now, -100.))
        });
    let dt = (now - last_time).clamp(0., 0.1) as f32;
    if toggle.clicked() {
        paused = !paused;
    }
    if response.double_clicked() && !toggle.hovered() {
        yaw = -0.35;
        pitch = -0.10;
        velocity = 0.;
        last_drag = now;
    }
    if response.dragged() && !toggle.is_pointer_button_down_on() {
        let delta = ui.input(|i| i.pointer.delta());
        yaw += delta.x * 0.015;
        pitch = (pitch + delta.y * 0.01).clamp(-1.1, 1.1);
        velocity = 0.;
        last_drag = now;
    }
    let active = !paused && !reduce_motion && ui.is_rect_visible(rect) && ui.input(|i| i.focused);
    let target = if active && now - last_drag > 1.0 {
        0.38 * super::editor::speed(ui.ctx()).max(0.)
    } else {
        0.
    };
    velocity += (target - velocity) * (1. - (-3. * dt).exp());
    if !response.dragged() && active {
        yaw = (yaw + velocity * dt).rem_euclid(std::f32::consts::TAU);
    }
    if active {
        motion::animate_visible(ui.ctx());
    }
    ui.ctx()
        .data_mut(|d| d.insert_temp(id, (yaw, pitch, paused, velocity, now, last_drag)));
    glyph(
        ui,
        if paused {
            "circle-play"
        } else {
            "circle-pause"
        },
        control.shrink(4.),
        accent,
    );
    toggle.on_hover_text(if paused {
        "Включить автоповорот"
    } else {
        "Приостановить автоповорот"
    });
    response
        .on_hover_cursor(egui::CursorIcon::Grab)
        .on_hover_text("Перетащи для поворота. Двойной щелчок вернёт исходный вид.");
    let (texture, slim, legacy) = texture(ui.ctx(), value);
    let mut faces = Vec::new();
    let arm = if slim { 3. } else { 4. };
    cube(
        &mut faces,
        V(0., -12., 0.),
        V(8., 8., 8.),
        (0., 0.),
        false,
        0.,
    );
    cube(
        &mut faces,
        V(0., -2., 0.),
        V(8., 12., 4.),
        (16., 16.),
        false,
        0.,
    );
    cube(
        &mut faces,
        V(-4. - arm / 2., -2., 0.),
        V(arm, 12., 4.),
        (40., 16.),
        false,
        0.,
    );
    cube(
        &mut faces,
        V(4. + arm / 2., -2., 0.),
        V(arm, 12., 4.),
        if legacy { (40., 16.) } else { (32., 48.) },
        legacy,
        0.,
    );
    cube(
        &mut faces,
        V(-2., 10., 0.),
        V(4., 12., 4.),
        (0., 16.),
        false,
        0.,
    );
    cube(
        &mut faces,
        V(2., 10., 0.),
        V(4., 12., 4.),
        if legacy { (0., 16.) } else { (16., 48.) },
        legacy,
        0.,
    );
    cube(
        &mut faces,
        V(0., -12., 0.),
        V(8., 8., 8.),
        (32., 0.),
        false,
        0.25,
    );
    if !legacy {
        cube(
            &mut faces,
            V(0., -2., 0.),
            V(8., 12., 4.),
            (16., 32.),
            false,
            0.25,
        );
        cube(
            &mut faces,
            V(-4. - arm / 2., -2., 0.),
            V(arm, 12., 4.),
            (40., 32.),
            false,
            0.25,
        );
        cube(
            &mut faces,
            V(4. + arm / 2., -2., 0.),
            V(arm, 12., 4.),
            (48., 48.),
            false,
            0.25,
        );
        cube(
            &mut faces,
            V(-2., 10., 0.),
            V(4., 12., 4.),
            (0., 32.),
            false,
            0.25,
        );
        cube(
            &mut faces,
            V(2., 10., 0.),
            V(4., 12., 4.),
            (0., 48.),
            false,
            0.25,
        );
    }
    let mut visible = Vec::new();
    for face in faces {
        let p = face.points.map(|v| v.rotate(yaw, pitch));
        let cross = (p[1].0 - p[0].0) * (p[2].1 - p[0].1) - (p[1].1 - p[0].1) * (p[2].0 - p[0].0);
        if cross <= 0. {
            continue;
        }
        let depth = p.iter().map(|p| p.2).sum::<f32>() / 4.;
        visible.push((depth, p, face));
    }
    visible.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut mesh = egui::Mesh::with_texture(texture.id());
    let scale = rect.height() / 40.;
    for (_, points, face) in visible {
        let [u0, v0, u1, v1] = face.uv;
        let (u0, u1) = if face.mirror { (u1, u0) } else { (u0, u1) };
        let uv = [
            egui::pos2(u0 / 64., v0 / 64.),
            egui::pos2(u1 / 64., v0 / 64.),
            egui::pos2(u1 / 64., v1 / 64.),
            egui::pos2(u0 / 64., v1 / 64.),
        ];
        let start = mesh.vertices.len() as u32;
        for (p, uv) in points.into_iter().zip(uv) {
            mesh.vertices.push(egui::epaint::Vertex {
                pos: rect.center() + Vec2::new(p.0 * scale, p.1 * scale),
                uv,
                color: egui::Color32::from_gray(face.shade),
            });
        }
        mesh.indices
            .extend_from_slice(&[start, start + 1, start + 2, start, start + 2, start + 3]);
    }
    painter.add(egui::Shape::mesh(mesh));
}
