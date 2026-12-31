//! Shoulder and wrist strokes in the coordinates of lagoon-sidebar.webp.
//! The two paddles pitch in opposite directions in projection, but rise
//! together. The rigid shell follows the impulse with a short delay.
use super::super::{grid, layers, lit_vertex};
use eframe::egui::{Mesh, Rect, Vec2, vec2};

const SIZE: Vec2 = vec2(363., 801.);

struct Stroke {
    phase: f32,
    strength: f32,
    glide: Vec2,
    pitch: Vec2,
}

impl Stroke {
    fn new(time: f32, lively: bool) -> Self {
        let phase = time * if lively { 1.52 } else { 1.09 };
        let strength = if lively { 1. } else { 0.56 };
        let glide = vec2(
            2.6 * (phase - 1.12).sin(),
            3.4 * (phase - 0.91).sin() + 1.18 * (0.48 * phase).sin(),
        ) * strength;
        let pitch = Vec2::angled(0.012 * strength * (phase - 1.83).sin());
        Self {
            phase,
            strength,
            glide,
            pitch,
        }
    }

    fn body(&self, point: Vec2) -> Vec2 {
        let center = vec2(172., 481.);
        let offset = point - center;
        let mut p = center + self.pitch * offset.x - self.pitch.rot90() * offset.y + self.glide;
        // The rear flipper exits at the left edge of the painting.
        p.x = point.x + (p.x - point.x) * (point.x / 36.).min(1.);
        p
    }

    fn paddle(&self, point: Vec2, near: bool) -> Vec2 {
        let (shoulder, wrist, sign) = if near {
            (vec2(163., 507.), vec2(118., 558.), 1.)
        } else {
            (vec2(270., 484.), vec2(319., 520.), -1.)
        };
        let reach = point - shoulder;
        let along = reach.dot((wrist - shoulder).normalized());
        let follow = ((along - 20.) / 49.).clamp(0., 1.);
        let t = self.phase - 0.17 * sign;
        let sweep = t.sin() + 0.18 * (2. * t).sin();
        let rotate = |p: Vec2, joint: Vec2, angle: f32| {
            let d = p - joint;
            let axis = Vec2::angled(angle * sign * self.strength * follow);
            joint + axis * d.x - axis.rot90() * d.y
        };
        let folded = rotate(point, wrist, 0.066 * (t - 1.06).sin() * follow);
        let mut p = rotate(folded, shoulder, 0.105 * sweep + 0.032);
        // On the recovery stroke the blade turns edge-on toward the viewer.
        p.y -= reach.y * follow * self.strength * 0.052 * (1. + (t - 0.68).cos());
        self.body(p)
    }
}

pub(super) fn swim(mesh: &mut Mesh, rect: Rect, time: f32, lively: bool) {
    let pose = Stroke::new(time, lively);
    // Only the water revealed behind the moving tips needs replacing. Take
    // a stationary sample clear of both the animal and the branching coral.
    for bounds in [[48., 529., 177., 612.], [274., 488., 345., 578.]] {
        layers::patch(mesh, rect, SIZE, bounds, vec2(0., -236.), 9.);
    }
    // Feather the shell into the open water. Stop the body layer just
    // below each shoulder so that it cannot leave a second paddle behind.
    grid(mesh, 48, 32, |u, v| {
        let x = u * SIZE.x;
        let y = 373. + v * 192.;
        let p = vec2(x, y);
        let lower = if x < 99. {
            565.
        } else if x < 264. {
            542.
        } else {
            500.
        };
        let fade = ((y - 373.) / 14.)
            .min((lower - y) / 9.)
            .min((363. - x) / 14.)
            .clamp(0., 1.);
        lit_vertex(rect, pose.body(p) / SIZE, p / SIZE, [1.; 3], fade)
    });
    // Cross sections follow the scalloped flipper edges, starting in the
    // same rigid material as the torso before the first joint bends.
    layers::rig(
        mesh,
        rect,
        SIZE,
        &[
            [462., 270., 296.],
            [473., 261., 292.],
            [477., 261., 305.],
            [487., 261., 321.],
            [497., 268., 330.],
            [506., 278., 336.],
            [518., 287., 342.],
            [533., 297., 345.],
            [546., 304., 345.],
            [562., 311., 341.],
            [573., 315., 335.],
            [578., 317., 330.],
            [583., 317., 330.],
        ],
        5.,
        |p| pose.paddle(p, false),
    );
    layers::rig(
        mesh,
        rect,
        SIZE,
        &[
            [499., 145., 184.],
            [509., 134., 190.],
            [519., 120., 186.],
            [532., 105., 180.],
            [543., 98., 172.],
            [555., 87., 162.],
            [565., 75., 152.],
            [577., 64., 138.],
            [591., 55., 117.],
            [601., 49., 99.],
            [609., 49., 80.],
            [613., 49., 69.],
            [617., 49., 69.],
        ],
        5.,
        |p| pose.paddle(p, true),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shoulders_stay_attached_while_the_tips_rise_together() {
        for lively in [false, true] {
            let mut ranges = [(f32::MAX, f32::MIN); 2];
            for frame in 0..240 {
                let stroke = Stroke::new(frame as f32 / 30., lively);
                for (i, (joint, tip)) in [
                    (vec2(163., 507.), vec2(56., 608.)),
                    (vec2(270., 484.), vec2(323., 574.)),
                ]
                .into_iter()
                .enumerate()
                {
                    assert!((stroke.paddle(joint, i == 0) - stroke.body(joint)).length() < 0.01);
                    let pos = stroke.paddle(tip, i == 0);
                    assert!(pos.y < 621. && pos.x < SIZE.x);
                    let dy = pos.y - stroke.body(tip).y;
                    ranges[i].0 = ranges[i].0.min(dy);
                    ranges[i].1 = ranges[i].1.max(dy);
                }
            }
            for (lo, hi) in ranges {
                assert!(hi - lo > if lively { 14. } else { 7. });
            }
        }
    }
}
