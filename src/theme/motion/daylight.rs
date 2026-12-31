//! Move the balloons and sailboat on their own rigs. Positions are in the
//! original painting's pixels, shared by the picture, lights and rigging.
use super::{AnimationLevel, HONEY, Region, Scene, Theme, envelope, layers::rig};
use eframe::egui::{Color32, Mesh, Painter, Rect, TextureId, Vec2, vec2};
use std::f32::consts::PI;

mod balloons;
pub(super) use balloons::basket;

pub(super) fn paint(
    painter: &Painter,
    rect: Rect,
    texture: TextureId,
    theme: Theme,
    region: Region,
    time: f32,
    level: AnimationLevel,
) {
    let mut mesh = Mesh::with_texture(texture);
    let lively = level == AnimationLevel::Lively;
    let strength = if lively { 1. } else { 0.44 };
    match (theme, region) {
        (Theme::CloudNine, Region::Editor | Region::Sidebar) => {
            let mut sky = Mesh::default();
            balloons::draw(&mut sky, &mut mesh, rect, region, time, strength);
            painter.add(sky);
        }
        (Theme::CloudNine, Region::Ai) => {
            // The dart pitches into the breeze at the end of its gold trail.
            let pivot = vec2(405., 315.);
            let angle = strength * (0.083 * (time * 1.11).sin() + 0.029 * (time * 2.).cos());
            let along = Vec2::angled(angle);
            rig(
                &mut mesh,
                rect,
                vec2(550., 941.),
                &[
                    [240., 432., 473.],
                    [251., 425., 477.],
                    [262., 440., 478.],
                    [274., 410., 466.],
                    [285., 379., 458.],
                    [299., 397., 445.],
                    [318., 400., 435.],
                    [329., 401., 431.],
                    [341., 397., 436.],
                ],
                24.,
                |p| pivot + along * (p.x - pivot.x) - along.rot90() * (p.y - pivot.y),
            );
        }
        (Theme::Riviera, Region::Editor) => {
            // Roll about the waterline. Both sails fill and ease in the
            // gusts while the mast, deck and hull travel together.
            let roll = strength * (0.031 * (time * 1.98).sin() + 0.017 * (time * 3.21).sin());
            let deck = Vec2::angled(roll);
            let keel = vec2(222., 589.);
            let heave = vec2(0., 1.65 * strength * (time * 1.98 - 0.8).sin());
            rig(
                &mut mesh,
                rect,
                vec2(1057., 784.),
                &[
                    [469., 222., 224.],
                    [476., 222., 224.],
                    [483., 221., 226.],
                    [500., 220., 228.],
                    [523., 211., 238.],
                    [551., 199., 249.],
                    [573., 186., 258.],
                    [582., 184., 261.],
                    [591., 189., 256.],
                    [594., 189., 256.],
                    [599., 189., 256.],
                ],
                12.,
                |p| {
                    let v = ((p.y - 500.) / 75.).clamp(0., 1.);
                    let sail = (p.x - 223.) / (34. * v + 1.);
                    let billow = 1.65
                        * strength
                        * (v * PI).sin()
                        * (2.9 * time - 5. * v).sin()
                        * (sail * PI).sin();
                    keel + heave + deck * (p.x - keel.x + billow) - deck.rot90() * (p.y - keel.y)
                },
            );
        }
        (Theme::Riviera, Region::Sidebar) => {
            // The tip follows the movement at the base of the cat's tail.
            rig(
                &mut mesh,
                rect,
                vec2(436., 784.),
                &[
                    [504., 136., 162.],
                    [510., 134., 161.],
                    [524., 128., 148.],
                    [548., 127., 146.],
                    [561., 129., 153.],
                    [574., 137., 181.],
                    [586., 151., 180.],
                    [594., 151., 180.],
                    [601., 151., 180.],
                ],
                19.,
                |p| {
                    let s = ((p.y - 514.) / 67.).clamp(0., 1.);
                    let curl = 0.094 * strength * s * (1.96 * time - 1.73 * s).sin();
                    let axis = Vec2::angled(curl);
                    vec2(139., 514.) + axis * (p.x - 139.) - axis.rot90() * (p.y - 514.)
                },
            );
        }
        _ => return,
    }
    painter.add(mesh);
}

impl Scene {
    pub(super) fn daylight(&mut self, theme: Theme, region: Region, lively: bool) {
        if theme == Theme::CloudNine {
            // Long, overlapping tufts of sunlit vapour, swept at different
            // speeds by the high and low winds. Leave the balloon unobscured.
            let rect = self.rect;
            let base = match region {
                Region::Sidebar => 0.789,
                Region::Ai => 0.64,
                _ => 0.755,
            };
            for i in 0..if lively { 8 } else { 4 } {
                let n = i as f32;
                let u = (n * 0.361 + self.time / (16. + 2.1 * n)).fract();
                let center = self.at(u, base + 0.061 * (n * 1.84).sin());
                let half = rect.width() * 0.139;
                let alpha = envelope(u) * if lively { 0.31 } else { 0.19 };
                self.ribbon(22, |v| {
                    let d = vec2((2. * v - 1.) * half, -0.035 * half * (v * 6. + n).cos());
                    let width =
                        half * (PI * v).sin().max(0.) * (0.159 + 0.041 * (v * 18. + n).cos());
                    (
                        center + d,
                        vec2(0., width),
                        Color32::WHITE.gamma_multiply(alpha),
                    )
                });
            }
            if region == Region::Ai && lively {
                self.rays(vec2(0.35, 0.696), vec2(0.49, 0.37), HONEY);
            }
        } else if theme == Theme::Riviera {
            // Wind catches petals in the pots and the climbing bougainvillea.
            let (start, tint) = match region {
                Region::Sidebar => (vec2(0.82, 0.64), Color32::from_rgb(201, 44, 46)),
                Region::Ai => (vec2(0.95, 0.595), Color32::from_rgb(244, 84, 55)),
                _ => (vec2(0.95, 0.634), Color32::from_rgb(230, 31, 128)),
            };
            for i in 0..if lively { 11 } else { 5 } {
                let n = i as f32;
                let u = (n * 0.618 + self.time / (5.2 + 0.29 * n)).fract();
                let phase = 12. * u + 3.74 * n;
                let v = start
                    + vec2(
                        -u * 0.45 + 0.022 * phase.cos(),
                        0.33 * u * u - 0.035 * phase.sin() - 0.072 * (n * 1.6).cos(),
                    );
                let axis = Vec2::angled(n + u * 8. + 0.72 * phase.sin())
                    * self.scale
                    * (3. + 1.63 * (n * 0.72).cos());
                let width = axis.rot90() * (0.36 + 0.28 * (1.63 * phase).cos());
                let shade = tint.gamma_multiply(envelope(u) * 0.85);
                self.oval(
                    self.at(v.x, v.y),
                    axis,
                    width,
                    [
                        shade,
                        shade.lerp_to_gamma(Color32::WHITE.gamma_multiply(envelope(u)), 0.49),
                    ],
                );
            }
        }
    }
}
