//! Shared timing and geometry for both egui widgets and the hand-painted controls.
use super::*;

pub(super) fn percent(props: &Properties, key: &str, default: u32, min: u32, max: u32) -> u32 {
    props
        .get_opt(key)
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(default)
        .clamp(min, max)
}

fn factor(props: &Properties, key: &str, min: u32, max: u32) -> f32 {
    percent(props, key, 100, min, max) as f32 * 0.01
}
pub(super) fn radius(props: &Properties) -> f32 {
    factor(props, "uiCorners", 0, 160)
}
pub(super) fn speed(ctx: &egui::Context) -> f32 {
    ctx.data(|d| d.get_temp::<f32>(Id::new("ui-speed")))
        .unwrap_or(1.)
}

fn fit_scale(scale: f32, size: Vec2) -> f32 {
    // At the minimum window size preserve access to every control, including reset.
    scale.min((size.x / 360.).min(size.y / 440.).max(1.))
}
pub(super) fn begin(ctx: &egui::Context, props: &Properties) -> f32 {
    let speed = factor(props, "uiSpeed", 40, 200);
    ctx.data_mut(|d| d.insert_temp(Id::new("ui-speed"), speed));
    let current = ctx.zoom_factor();
    let zoom = fit_scale(
        factor(props, "uiScale", 80, 140),
        ctx.screen_rect().size() * current,
    );
    if (zoom - current).abs() > 0.002 && !ctx.input(|i| i.pointer.any_down()) {
        ctx.set_zoom_factor(zoom);
    }
    speed
}

fn adjust(shape: &mut Shape, k: f32) {
    match shape {
        Shape::Vec(group) => {
            for s in group {
                adjust(s, k);
            }
        }
        Shape::Rect(r) if r.rect.height() >= 14. && r.rect.width() >= 14. => {
            let max = 0.5 * r.rect.width().min(r.rect.height());
            for v in [
                &mut r.rounding.nw,
                &mut r.rounding.ne,
                &mut r.rounding.sw,
                &mut r.rounding.se,
            ] {
                *v = (*v * k).min(max);
            }
        }
        _ => {}
    }
}

pub(super) fn finish(ctx: &egui::Context, k: f32) {
    if k == 1. {
        return;
    }
    let mut ids = ctx.memory(|m| m.layer_ids().collect::<Vec<_>>());
    if !ids.contains(&egui::LayerId::background()) {
        ids.push(egui::LayerId::background());
    }
    ctx.graphics_mut(|layers| {
        for id in ids {
            let Some(list) = layers.get_mut(id) else {
                continue;
            };
            for i in 0..list.next_idx().0 {
                list.mutate_shape(egui::layers::ShapeIdx(i), |s| adjust(&mut s.shape, k));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scaling_never_hides_settings_in_the_smallest_window() {
        assert_eq!(fit_scale(1.4, Vec2::new(360., 440.)), 1.);
        assert_eq!(fit_scale(1.4, Vec2::new(1010., 692.)), 1.4);
        assert_eq!(fit_scale(0.8, Vec2::new(360., 440.)), 0.8);
        let mut props = Properties::default();
        props.set("uiCorners", "NaN");
        assert_eq!(radius(&props), 1.);
        props.set("uiSpeed", "9000");
        assert_eq!(factor(&props, "uiSpeed", 40, 200), 2.);
    }
}
