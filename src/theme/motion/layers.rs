//! Restore the scenery behind a moving subject with a feathered sample of
//! adjacent sky, plaster, etc. Landmarks use pixels of the uncropped WebP.
use super::{Region, Theme};
use eframe::egui::{Color32, Mesh, Painter, Rect, TextureId, Vec2, epaint::Vertex, pos2, vec2};

// Use a tapered margin round each subject, wider than its excursion. The
// moving silhouette stays opaque and the margin blends into the same sky.
pub(super) fn rig(
    mesh: &mut Mesh,
    rect: Rect,
    size: Vec2,
    rows: &[[f32; 3]],
    margin: f32,
    position: impl Fn(Vec2) -> Vec2,
) {
    for (row, &[y, left, right]) in rows.iter().enumerate() {
        for (col, x) in [
            left - margin,
            left - margin * 0.5,
            left,
            (left + right) * 0.5,
            right,
            right + margin * 0.5,
            right + margin,
        ]
        .into_iter()
        .enumerate()
        {
            let edge = col == 0 || col == 6 || row == 0 || row + 1 == rows.len();
            let p = vec2(x, y);
            let i = mesh.vertices.len() as u32;
            mesh.vertices.push(Vertex {
                pos: rect.lerp_inside(position(p) / size),
                uv: (p / size).to_pos2(),
                color: if edge {
                    Color32::TRANSPARENT
                } else {
                    Color32::WHITE
                },
            });
            if row > 0 && col > 0 {
                mesh.add_triangle(i - 8, i - 7, i);
                mesh.add_triangle(i - 8, i, i - 1);
            }
        }
    }
}

pub(super) fn patch(
    mesh: &mut Mesh,
    rect: Rect,
    size: Vec2,
    [l, t, r, b]: [f32; 4],
    offset: Vec2,
    feather: f32,
) {
    let x = (l + r) * 0.5;
    let row = |y| [y, x, (r - l) * 0.5, x + offset.x, y + offset.y, feather];
    surface(
        mesh,
        rect,
        size,
        &[row(t - feather), row(t), row(b), row(b + feather)],
    );
}

// Each scan line gives the destination y, center and half-width, the source
// center (u, v) and the feather on each side. Follow narrow, curved plumes
// so the rim of a cup or the edge of a window stays perfectly still.
fn surface(mesh: &mut Mesh, rect: Rect, size: Vec2, rows: &[[f32; 6]]) {
    for (row, &[y, x, r, u, v, edge]) in rows.iter().enumerate() {
        for (col, dx) in [-r - edge, -r, r, r + edge].into_iter().enumerate() {
            let opaque = row > 0 && row + 1 < rows.len() && matches!(col, 1 | 2);
            let i = mesh.vertices.len() as u32;
            let uv = vec2(u + dx, v) / size;
            mesh.vertices.push(Vertex {
                pos: rect.lerp_inside(vec2(x + dx, y) / size),
                uv: pos2(uv.x, uv.y),
                color: if opaque {
                    Color32::WHITE
                } else {
                    Color32::TRANSPARENT
                },
            });
            if row > 0 && col > 0 {
                mesh.add_triangle(i - 5, i - 4, i);
                mesh.add_triangle(i - 5, i, i - 1);
            }
        }
    }
}

pub(super) fn behind(
    painter: &Painter,
    rect: Rect,
    texture: TextureId,
    theme: Theme,
    region: Region,
) {
    let mut mesh = Mesh::with_texture(texture);
    match (theme, region) {
        (Theme::Wildflower, Region::Sidebar) => {
            patch(
                &mut mesh,
                rect,
                vec2(400., 793.),
                [252., 202., 345., 290.],
                vec2(-116., 0.),
                14.,
            );
        }
        (Theme::CloudNine, Region::Editor) => {
            patch(
                &mut mesh,
                rect,
                vec2(1024., 887.),
                [195., 510., 296., 558.],
                vec2(0., -65.),
                13.,
            );
        }
        (Theme::Matcha, Region::Sidebar) => {
            surface(
                &mut mesh,
                rect,
                vec2(412., 783.),
                &[
                    [302., 176., 3., 164., 309., 14.],
                    [325., 163., 12., 127., 340., 17.],
                    [339., 157., 10., 119., 355., 18.],
                    [360., 168., 12., 103., 373., 10.],
                    [379., 162., 15., 91., 385., 11.],
                    [395., 143., 19., 84., 397., 20.],
                    [418., 139., 17., 88., 413., 21.],
                    [427., 158., 21., 87., 421., 15.],
                    [442., 175., 17., 105., 429., 11.],
                    [458., 169., 12., 111., 441., 14.],
                    // Never sample across the lip of the bowl. Leave
                    // the first wisp inside it on the original ceramic.
                    [463., 166., 11., 111., 447., 9.],
                    [477., 165., 10., 111., 453., 7.],
                ],
            );
        }
        (Theme::Ember, Region::Editor) => {
            let size = vec2(1048., 793.);
            ember_chimney(&mut mesh, rect);
            surface(
                &mut mesh,
                rect,
                size,
                &[
                    [476., 911., 3., 871., 480., 5.],
                    [495., 916., 20., 830., 507., 14.],
                    [509., 915., 28., 810., 521., 12.],
                    [523., 897., 27., 802., 536., 21.],
                    [543., 881., 27., 803., 544., 17.],
                    [556., 886., 20., 807., 552., 15.],
                    [565., 885., 16., 800., 557., 10.],
                    [567., 885., 16., 800., 559., 10.],
                ],
            );
        }
        (Theme::Aurora, Region::Editor) => {
            surface(
                &mut mesh,
                rect,
                vec2(1088., 793.),
                &[
                    [476., 969., 3., 989., 474., 5.],
                    [488., 969., 6., 989., 486., 6.],
                    [497., 966., 7., 986., 495., 6.],
                    [510., 964., 4., 982., 508., 4.],
                    [516., 964., 2., 982., 514., 3.],
                    [517., 964., 1., 982., 515., 2.],
                ],
            );
        }
        (Theme::Aurora, Region::Ai) => {
            surface(
                &mut mesh,
                rect,
                vec2(479., 793.),
                &[
                    [542., 431., 5., 442., 510., 5.],
                    [554., 429., 10., 441., 526., 4.],
                    [568., 425., 12., 441., 534., 5.],
                    [581., 426., 14., 438., 539., 5.],
                    [593., 425., 9., 443., 545., 4.],
                    [600., 426., 5., 446., 550., 4.],
                    [601., 426., 4., 446., 551., 3.],
                ],
            );
        }
        _ => return,
    }
    painter.add(mesh);
}

fn ember_chimney(mesh: &mut Mesh, rect: Rect) {
    let size = vec2(1048., 793.);
    surface(
        mesh,
        rect,
        size,
        &[
            [233., 999., 4., 942., 234., 14.],
            [269., 937., 28., 834., 276., 25.],
            [292., 915., 34., 815., 300., 19.],
            [308., 892., 25., 824., 321., 19.],
            [329., 892., 23., 806., 334., 16.],
            [342., 876., 19., 811., 342., 13.],
            [352., 864., 16., 818., 351., 10.],
            [366., 860., 11., 828., 355., 7.],
            [377., 856., 5., 842., 361., 5.],
            [384., 856., 3., 844., 375., 3.],
            [385., 856., 2., 844., 376., 2.],
        ],
    );
}
