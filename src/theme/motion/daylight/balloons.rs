//! The WebPs contain the sky and the balloons in the same opaque layer.
//! Restore the sky in fixed painting coordinates and move just the cloth,
//! suspension lines and passengers over it.
use super::Region;
use eframe::egui::{Color32, Mesh, Rect, Vec2, epaint::Vertex, vec2};

const SIDEBAR: Vec2 = vec2(351., 887.);
const EDITOR: Vec2 = vec2(1024., 887.);

struct Lift {
    drift: Vec2,
    neck: f32,
    swing: Vec2,
}

impl Lift {
    fn new(neck: f32, t: f32, amplitude: f32) -> Self {
        let wind = vec2(
            0.67 * (t * 0.51).sin(),
            (t * 0.77).cos() + 0.17 * (t * 1.45).sin(),
        );
        let angle = 0.008 * amplitude * (t * 0.51 - 1.16).sin();
        Self {
            drift: wind * amplitude,
            neck,
            swing: vec2(angle.sin(), angle.cos() - 1.),
        }
    }

    fn sidebar(time: f32, strength: f32) -> Self {
        Self::new(559., time, 6. * strength)
    }

    // The canopy rises as one piece. The ropes and basket lag behind it.
    fn position(&self, p: Vec2) -> Vec2 {
        p + self.drift + self.swing * (p.y - self.neck).max(0.)
    }
}

// The burner and the cat's eyelids use the same transform as the painting.
pub(in crate::theme::motion) fn basket(p: Vec2, time: f32) -> Vec2 {
    Lift::sidebar(time, 1.).position(p * SIDEBAR) / SIDEBAR
}

// A strip has two opaque vertices per row and a soft edge on each side.
fn strip<T>(mesh: &mut Mesh, rows: &[T], vertex: impl Fn(&T, bool, bool) -> Vertex) {
    for (i, row) in rows.iter().enumerate() {
        let end = i == 0 || i + 1 == rows.len();
        let start = mesh.vertices.len() as u32;
        for (right, outer) in [(false, true), (false, false), (true, false), (true, true)] {
            let mut v = vertex(row, right, outer);
            if end {
                v.color = Color32::TRANSPARENT;
            }
            mesh.vertices.push(v);
        }
        if i > 0 {
            for k in start..start + 3 {
                mesh.add_triangle(k - 4, k - 3, k);
                mesh.add_triangle(k - 3, k, k + 1);
            }
        }
    }
}

struct Balloon<'a> {
    sky: &'a mut Mesh,
    art: &'a mut Mesh,
    rect: Rect,
    size: Vec2,
    lift: Lift,
}

impl Balloon<'_> {
    // Native y, left and right edges and the sky colors just beyond them.
    // Continue the local bands of blue and rose through the vacated space
    // without stretching a strip of the neighboring clouds.
    fn restore(&mut self, rows: &[(f32, f32, f32, u32, u32)]) {
        strip(self.sky, rows, |&(y, l, r, a, b), right, edge| {
            let (x, c) = if right { (r, b) } else { (l, a) };
            let fade = if edge { 4. } else { 0. };
            let p = vec2(x + if right { fade } else { -fade }, y);
            let color = if edge {
                Color32::TRANSPARENT
            } else {
                Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
            };
            Vertex::untextured(self.rect.lerp_inside(p / self.size), color)
        });
    }

    // Trace each part separately so the gaps between ropes stay transparent.
    fn cutout(&mut self, rows: &[[f32; 3]]) {
        strip(self.art, rows, |&[y, l, r], right, edge| {
            let feather = if edge { 0.55 } else { -0.55 };
            let p = vec2(if right { r + feather } else { l - feather }, y);
            Vertex {
                pos: self.rect.lerp_inside(self.lift.position(p) / self.size),
                uv: (p / self.size).to_pos2(),
                color: if edge {
                    Color32::TRANSPARENT
                } else {
                    Color32::WHITE
                },
            }
        });
    }

    fn rope(&mut self, [x0, y0]: [f32; 2], [x1, y1]: [f32; 2], radius: f32) {
        let row = |y| {
            let x = x0 + (x1 - x0) * (y - y0) / (y1 - y0);
            [y, x - radius, x + radius]
        };
        self.cutout(&[row(y0), row(y0 + 1.), row(y1 - 1.), row(y1)]);
    }

    fn sidebar(&mut self) {
        self.restore(&[
            (332., 133., 198., 0xeae7fa, 0xe1e0f6),
            (338., 133., 198., 0xe6e5f9, 0xdfdff8),
            (343., 120., 210., 0xe9e8fa, 0xeee0f3),
            (350., 108., 225., 0xebe9fb, 0xe9dff8),
            (361., 90., 243., 0xf5eaf7, 0xe2e3fc),
            (371., 77., 254., 0xf8e8f2, 0xcfd9f8),
            (382., 65., 266., 0xe0e0fa, 0xccd9fc),
            (395., 54., 276., 0xe3e3fc, 0xefd3ed),
            (409., 47., 284., 0xf3e8f3, 0xd2d5f9),
            (417., 44., 287., 0xf0e5f7, 0xb3c5f8),
            (424., 42., 289., 0xbcd4f8, 0x9dc6fb),
            (450., 39., 292., 0xadcdfc, 0xaccbfd),
            (480., 45., 287., 0x9cc6f8, 0xa6c7f9),
            (500., 54., 278., 0xa9c7f3, 0xa7cbfd),
            (505., 56., 275., 0xf9faf8, 0xa8ccf8),
            (517., 68., 265., 0xf6d9e3, 0xb4d1fc),
            (529., 81., 252., 0xfdd1e2, 0xb6cdf8),
            (534., 88., 246., 0xd0cdf3, 0xb7d0f6),
            (542., 99., 241., 0xb3c8f3, 0xc0dafa),
            (557., 108., 234., 0xc5d8f8, 0xbbd2f6),
            (576., 115., 226., 0xacd0fb, 0xc0daf9),
            (590., 121., 221., 0xc4d7f6, 0xf5e2df),
            (599., 124., 218., 0xf2deef, 0xf4cfe6),
            (605., 123., 218., 0xe9d4ec, 0xb8cdf8),
            (612., 124., 218., 0xc4d5fa, 0xa9c8fa),
            (632., 128., 214., 0xb6caf8, 0xadc7f9),
            (645., 129., 212., 0xeccfe5, 0xa4c7fa),
            (659., 135., 206., 0xbac9f8, 0x9abdfd),
            (664., 143., 201., 0xb0c9f8, 0x9abdfa),
            (669., 143., 201., 0xb3ccf9, 0x9bbefc),
        ]);
        self.cutout(&[
            [340., 152., 177.],
            [341.5, 147., 183.],
            [345., 132., 201.],
            [350., 117., 215.],
            [360., 98., 234.],
            [370., 83., 247.],
            [380., 73., 258.],
            [390., 64., 267.],
            [400., 57., 274.],
            [415., 49., 282.],
            [430., 45., 286.],
            [448., 42.5, 288.5],
            [460., 44., 287.],
            [475., 47., 284.],
            [490., 54., 279.],
            [505., 62., 270.],
            [517., 72., 260.],
            [530., 86., 247.],
            [540., 102., 233.],
            [546., 113., 223.],
            [552., 129., 214.],
            [558., 132., 211.],
            [562., 138., 204.],
            [565., 152., 191.],
            [566.5, 161., 181.],
        ]);
        self.rope([108.8, 542.], [137.6, 617.], 1.55);
        self.rope([238.8, 532.], [206.9, 614.], 1.6);
        self.rope([138., 557.], [148., 614.], 1.5);
        self.rope([142., 568.], [136., 615.], 1.6);
        self.rope([202., 557.], [197., 584.], 1.5);
        // Ears, face and paw over the wicker rim.
        self.cutout(&[
            [575., 167., 169.],
            [576., 166., 170.],
            [584., 165., 179.],
            [591., 165., 179.],
        ]);
        self.cutout(&[
            [577., 199., 201.],
            [578., 198., 202.],
            [585., 188., 202.],
            [592., 188., 201.],
        ]);
        self.cutout(&[
            [582.5, 177., 190.],
            [584., 174., 193.],
            [590., 166., 200.],
            [600., 163., 202.],
            [604., 162., 202.],
            [608., 158., 199.],
            [614., 158., 193.],
        ]);
        self.cutout(&[
            [608., 203., 208.],
            [609., 201., 210.],
            [615., 198., 213.],
            [619., 200., 212.],
        ]);
        self.cutout(&[
            [609., 148., 183.],
            [610., 144., 191.],
            [613., 134., 206.],
            [617., 129., 214.],
            [622., 129., 214.],
            [626., 132., 210.],
            [649., 135., 206.],
            [654., 138., 203.],
            [658., 147., 195.],
            [660., 158., 185.],
            [661.5, 163., 180.],
        ]);
    }

    fn near(&mut self) {
        self.restore(&[
            (473., 788., 821., 0xd5bdef, 0xd2c4f0),
            (478., 788., 821., 0xd7c5f4, 0xd6c7f5),
            (486., 772., 837., 0xdccaf5, 0xcfbcf0),
            (497., 762., 847., 0xdfc1ee, 0xc0c0f2),
            (507., 757., 852., 0xeeb9de, 0xcacaf6),
            (522., 755., 854., 0xe8c2e7, 0xbcbfea),
            (532., 759., 852., 0xf0c0dc, 0xcfbce3),
            (548., 771., 841., 0xbbc0e8, 0xb4c1ef),
            (561., 784., 826., 0xbfc5ed, 0xb5cdf4),
            (572., 790., 821., 0xcac1dd, 0xa9c2f6),
            (583., 790., 819., 0xcacfef, 0xb7c3f0),
            (590., 792., 818., 0xc3cbef, 0xf3d0da),
            (595., 792., 818., 0xd3d0ef, 0xecd3e1),
        ]);
        self.cutout(&[
            [481., 796., 812.],
            [482., 794., 814.],
            [484., 786., 823.],
            [490., 775., 834.],
            [500., 765., 844.],
            [508., 761., 848.],
            [518., 759.5, 850.],
            [527., 761., 849.],
            [536., 765., 846.],
            [545., 773., 839.],
            [554., 784., 828.],
            [558., 790., 822.],
            [561., 792., 818.],
            [564., 793., 817.],
            [565.5, 796., 814.],
        ]);
        self.rope([785.7, 553.], [797., 577.], 0.95);
        self.rope([825.6, 553.], [812., 577.], 0.95);
        self.rope([796., 563.], [798., 576.], 0.85);
        self.rope([814., 563.], [812., 576.], 0.85);
        self.cutout(&[
            [570., 802., 809.],
            [571., 802., 809.],
            [575., 803., 807.],
            [576., 803., 807.],
        ]);
        self.cutout(&[
            [573., 795., 814.],
            [575., 794., 815.],
            [578., 794., 816.],
            [585., 795., 814.],
            [587., 797., 813.],
            [588., 797., 813.],
        ]);
    }

    fn far(&mut self) {
        self.restore(&[
            (556., 678., 703., 0xd7c9ee, 0xeacde5),
            (560., 678., 704., 0xddcbed, 0xdecae8),
            (571., 670., 713., 0xe3c6e1, 0xdec3e1),
            (582., 668., 714., 0xf5ccd9, 0xd5c5e0),
            (592., 675., 708., 0xfcd1cc, 0xfed1c4),
            (602., 682., 701., 0xffd8ca, 0xfcd6d1),
            (610., 684., 700., 0xe2c5de, 0xdbcae8),
            (614., 684., 700., 0xd9c7e9, 0xe7d1e4),
        ]);
        self.cutout(&[
            [562., 687., 695.],
            [563.5, 686., 696.],
            [566., 681., 702.],
            [572., 674., 708.],
            [578., 672., 710.],
            [584., 673., 709.],
            [589., 677., 705.],
            [595., 684., 698.],
            [598., 686., 696.],
            [599., 687., 695.],
        ]);
        self.rope([683., 594.], [688., 604.], 0.9);
        self.rope([699., 594.], [695., 604.], 0.9);
        self.cutout(&[
            [601., 687., 696.],
            [602., 687., 696.],
            [607., 688., 695.],
            [608., 689., 694.],
        ]);
    }
}

pub(super) fn draw(
    sky: &mut Mesh,
    art: &mut Mesh,
    rect: Rect,
    region: Region,
    time: f32,
    strength: f32,
) {
    if region == Region::Sidebar {
        // Match the sidebar phase used by the cat blink and burner in Scene.
        Balloon {
            sky,
            art,
            rect,
            size: SIDEBAR,
            lift: Lift::sidebar(time + 2.3, strength),
        }
        .sidebar();
    } else {
        let mut balloon = Balloon {
            sky,
            art,
            rect,
            size: EDITOR,
            lift: Lift::new(562., time, 9. * strength),
        };
        balloon.near();
        balloon.lift = Lift::new(597., time * 0.87 + 2.3, 5. * strength);
        balloon.far();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Pos2, TextureId};

    // Test triangle interiors in the original WebP, including the space
    // between the suspension lines where a bounding-box check would fail.
    fn covers(mesh: &Mesh, p: Vec2, point: impl Fn(Vertex) -> Vec2) -> bool {
        mesh.triangles().any(|indices| {
            let [a, b, c] = indices.map(|i| point(mesh.vertices[i as usize]));
            let side = |x: Vec2, y: Vec2| (y - x).rot90().dot(p - x);
            let signs = [side(a, b), side(b, c), side(c, a)];
            signs.iter().all(|s| *s >= 0.) || signs.iter().all(|s| *s <= 0.)
        })
    }

    #[test]
    fn balloons_leave_the_clouds_and_rope_gaps_stationary() {
        for (region, size, clouds, subjects) in [
            (
                Region::Sidebar,
                SIDEBAR,
                [vec2(55., 505.), vec2(154., 590.), vec2(220., 638.)],
                [vec2(165., 350.), vec2(181., 596.), vec2(170., 652.)],
            ),
            (
                Region::Editor,
                EDITOR,
                [vec2(748., 515.), vec2(805., 568.), vec2(666., 578.)],
                [vec2(805., 490.), vec2(805., 583.), vec2(691., 580.)],
            ),
        ] {
            let rect = Rect::from_min_size(Pos2::ZERO, size);
            let frame = |time| {
                let mut sky = Mesh::default();
                let mut art = Mesh::with_texture(TextureId::Managed(1));
                draw(&mut sky, &mut art, rect, region, time, 1.);
                (sky, art)
            };
            let (sky, art) = frame(0.);
            let (later_sky, later_art) = frame(3.);
            assert!(sky == later_sky && art != later_art);
            let sample = |v: Vertex| v.uv.to_vec2() * size;
            for p in clouds {
                assert!(!covers(&art, p, sample), "{region:?} carries sky at {p:?}");
            }
            for p in subjects {
                assert!(covers(&art, p, sample), "{region:?} omitted {p:?}");
                assert!(
                    covers(&sky, p, |v| v.pos.to_vec2()),
                    "{region:?} left a ghost at {p:?}"
                );
            }
        }
    }
}
