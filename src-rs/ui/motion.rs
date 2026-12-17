//! Critically damped motion. Redirecting a moving control preserves its velocity.
use super::*;

/// Keep continuous effects in sync with fast displays. A short lower bound
/// prevents an unbounded busy loop on backends that ignore the swap interval.
pub(super) fn animate_visible(ctx: &egui::Context) {
    let delay = ctx.input(|i| {
        (i.focused && i.viewport().minimized != Some(true)).then(|| {
            // egui 0.29 subtracts predicted_dt from a requested delay.
            let idle =
                i.pointer.time_since_last_movement() > 3. && i.pointer.time_since_last_click() > 3.;
            let interval = if idle { 1. / 60. } else { 1. / 240. };
            Duration::from_secs_f32(i.predicted_dt + interval)
        })
    });
    if let Some(delay) = delay {
        ctx.request_repaint_after(delay);
    }
}

#[derive(Clone, Copy)]
struct Spring {
    position: f32,
    velocity: f32,
    frame: u64,
}

impl Spring {
    fn step(&mut self, target: f32, dt: f32, rate: f32) {
        let offset = self.position - target;
        let slope = self.velocity + rate * offset;
        let decay = (-rate * dt).exp();
        self.position = target + (offset + slope * dt) * decay;
        self.velocity = (self.velocity - rate * slope * dt) * decay;
    }
}

pub(super) fn glide(ctx: &egui::Context, id: Id, target: f32, rate: f32, reduced: bool) -> f32 {
    let frame = ctx.cumulative_pass_nr();
    let dt = ctx.input(|i| i.stable_dt.min(0.06));
    let settled = Spring {
        position: target,
        velocity: 0.,
        frame,
    };
    let mut spring = ctx
        .data(|data| data.get_temp::<Spring>(id))
        .unwrap_or(settled);
    if reduced || frame > spring.frame + 1 {
        spring = settled;
    } else if spring.frame != frame {
        spring.step(target, dt, rate * editor::speed(ctx));
        spring.frame = frame;
    }
    if (spring.position - target).abs() < 0.001 && spring.velocity.abs() < 0.02 {
        spring = settled;
    } else {
        ctx.request_repaint();
    }
    ctx.data_mut(|data| data.insert_temp(id, spring));
    spring.position
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn motion_is_frame_rate_independent() {
        let run = |fps: u32| {
            let mut s = Spring {
                position: 0.,
                velocity: 0.,
                frame: 0,
            };
            for _ in 0..fps / 4 {
                let x = s.position;
                s.step(1., 1. / fps as f32, 22.);
                assert!((x..=1.).contains(&s.position));
            }
            s.position
        };
        assert!((run(60) - run(144)).abs() < 0.00001);
        assert!(run(60) > 0.96);
    }
    #[test]
    fn reduced_motion_snaps_to_target() {
        let ctx = egui::Context::default();
        let id = Id::new("spring");
        assert_eq!(glide(&ctx, id, 4., 20., false), 4.);
        assert_eq!(glide(&ctx, id, 38., 20., true), 38.);
    }
}
