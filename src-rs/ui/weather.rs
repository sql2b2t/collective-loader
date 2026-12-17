//! Subtle, deterministic weather overlays for landscape backgrounds.
use egui::{Color32, Painter, Pos2, Rect, Stroke, Vec2};

fn hash(n: u32) -> f32 {
    let mut x = n.wrapping_add(0x9e37_79b9);
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    (x as f64 / u32::MAX as f64) as f32
}

// Distance to the outside of a rounded rectangle, positive inside.
fn inset(rect: Rect, radius: f32, p: Pos2) -> f32 {
    let r = radius.max(0.).min(rect.width().min(rect.height()) * 0.5);
    let q = (p - rect.center()).abs() - rect.size() * 0.5 + Vec2::splat(r);
    let outside = Vec2::new(q.x.max(0.), q.y.max(0.)).length();
    -(outside + q.x.max(q.y).min(0.) - r)
}

fn alpha(rect: Rect, radius: f32, p: Pos2, margin: f32) -> f32 {
    ((inset(rect, radius, p) - margin) / 22.).clamp(0., 1.)
}

fn color(rgb: [u8; 3], a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(rgb[0], rgb[1], rgb[2], (a.clamp(0., 1.) * 255.) as u8)
}

// A small tile of five noise octaves is generated once. The repeating X axis
// lets both layers cross the viewport without jumping at a wrap point.
fn noise(x: f32, y: f32, width: u32) -> f32 {
    let a = x.floor() as u32;
    let b = y.floor() as u32;
    let smooth = |v: f32| v * v * (3. - 2. * v);
    let at = |i: u32, j: u32| hash(i % width + j * 337 + width * 7109);
    let u = smooth(x.fract());
    let v = smooth(y.fract());
    egui::lerp(
        egui::lerp(at(a, b)..=at(a + 1, b), u)..=egui::lerp(at(a, b + 1)..=at(a + 1, b + 1), u),
        v,
    )
}

fn vapor_texture(ctx: &egui::Context, fog: bool) -> egui::TextureHandle {
    let id = egui::Id::new(("atmosphere-vapor", fog));
    if let Some(texture) = ctx.data(|d| d.get_temp::<egui::TextureHandle>(id)) {
        return texture;
    }
    let mut image = egui::ColorImage::new([384, 160], Color32::TRANSPARENT);
    for y in 0..160 {
        let v = (y as f32 + 0.5) / 160.;
        for x in 0..384 {
            let u = (x as f32 + 0.5) / 384.;
            let mut field = 0.;
            for octave in 0..5 {
                let k = 1 << octave;
                let width = if fog { 3 * k } else { 5 * k };
                let fy = if fog { 6.5 } else { 3.8 };
                field += noise(u * width as f32, v * fy * k as f32, width) * (0.50 / k as f32);
            }
            let height = if fog {
                (v - 0.64) / 0.28
            } else {
                (v - 0.22) / 0.23
            };
            let falloff = (-height * height).exp();
            let a = if fog {
                ((field - 0.19) * 1.95).clamp(0., 1.)
            } else {
                ((field - 0.38) * 3.1).clamp(0., 1.)
            };
            let density = a * a * (3. - 2. * a) * falloff;
            image[(x, y)] = Color32::WHITE.gamma_multiply(density);
        }
    }
    let tex = ctx.load_texture(
        "atmospheric-noise",
        image,
        egui::TextureOptions::LINEAR_REPEAT,
    );
    ctx.data_mut(|d| d.insert_temp(id, tex.clone()));
    tex
}

fn vapor(painter: &Painter, rect: Rect, radius: f32, fog: bool, time: f32, amount: f32) {
    let tex = vapor_texture(painter.ctx(), fog);
    let (near, far) = if fog { (0.016, 0.008) } else { (0.011, 0.005) };
    let tint = if fog {
        Color32::from_rgb(203, 218, 237)
    } else {
        Color32::from_rgb(244, 239, 250)
    };
    for (offset, rate, scale, opacity) in [(0., near, 1., 0.38), (0.37, far, 0.78, 0.24)] {
        let left = (offset - time * rate).rem_euclid(1.);
        let uv = Rect::from_min_size(Pos2::new(left, 0.), Vec2::new(scale, 1.));
        let color = tint.gamma_multiply(opacity * amount);
        painter.add(egui::Shape::mesh(super::scene::rounded_mesh(
            rect,
            radius,
            tex.id(),
            uv,
            |_| color,
        )));
    }
}

pub(super) fn paint(
    painter: &Painter,
    rect: Rect,
    radius: f32,
    kind: &str,
    time: f32,
    amount: f32,
) {
    if !rect.is_positive() || !time.is_finite() || !amount.is_finite() {
        return;
    }
    let amount = (amount / 100.).clamp(0., 1.);
    if amount <= 0. {
        return;
    }
    let painter = painter.with_clip_rect(rect);
    let w = rect.width();
    let h = rect.height();
    let density = (w * h / 120_000.).clamp(0.35, 3.);
    match kind {
        "rain" | "snow" | "fireflies" => {
            let base = match kind {
                "rain" => 85.,
                "snow" => 48.,
                _ => 18.,
            };
            let count = (base * density * amount.sqrt()).round() as u32;
            for i in 0..count {
                let seed = i * 7 + 11;
                let depth = 0.35 + hash(seed + 1) * 0.65;
                let phase = hash(seed + 2);
                let x0 = hash(seed + 3);
                let y0 = hash(seed + 4);
                let (x, y) = match kind {
                    "rain" => (
                        (x0 + time * (0.013 + depth * 0.012)).rem_euclid(1.),
                        (y0 + time * (0.28 + depth * 0.48)).rem_euclid(1.),
                    ),
                    "snow" => (
                        (x0 + time * 0.009
                            + (time * 0.45 + phase * std::f32::consts::TAU).sin() * 0.025)
                            .rem_euclid(1.),
                        (y0 + time * (0.035 + depth * 0.055)).rem_euclid(1.),
                    ),
                    _ => (
                        (x0 + (time * 0.18 + phase * std::f32::consts::TAU).sin() * 0.035)
                            .rem_euclid(1.),
                        (y0 + (time * 0.24 + phase * 8.).cos() * 0.035).rem_euclid(1.),
                    ),
                };
                let p = rect.min + Vec2::new(x * w, y * h);
                match kind {
                    "rain" => {
                        let len = 5. + depth * 11.;
                        let end = p + Vec2::new(-len * 0.23, -len);
                        let fade = alpha(rect, radius, p, 1.).min(alpha(rect, radius, end, 1.));
                        painter.line_segment(
                            [p, end],
                            Stroke::new(
                                0.6 + depth * 0.55,
                                color([190, 218, 237], amount * fade * (0.16 + depth * 0.23)),
                            ),
                        );
                    }
                    "snow" => {
                        let size = 0.8 + depth * 2.;
                        let fade = alpha(rect, radius, p, size + 1.);
                        painter.circle_filled(
                            p,
                            size,
                            color([241, 248, 255], amount * fade * (0.28 + depth * 0.42)),
                        );
                    }
                    _ => {
                        let twinkle =
                            0.35 + 0.65 * (time * (0.8 + phase) + phase * 9.).sin().powi(2);
                        let opacity = amount * twinkle * (0.45 + depth * 0.5);
                        let size = (5. + depth * 5.).min(inset(rect, radius, p));
                        if size > 0.5 {
                            super::scene::soft_ellipse(
                                &painter,
                                p,
                                Vec2::splat(size),
                                [255, 222, 125],
                                (opacity * 70.) as u8,
                            );
                        }
                        let fade = alpha(rect, radius, p, 2.);
                        painter.circle_filled(
                            p,
                            0.8 + depth,
                            color([255, 239, 177], opacity * fade),
                        );
                    }
                }
            }
        }
        "fog" | "clouds" => vapor(&painter, rect, radius, kind == "fog", time, amount),
        _ => {}
    }
}
