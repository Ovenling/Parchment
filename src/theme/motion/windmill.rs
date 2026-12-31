use super::layers::patch;
use eframe::egui::{Color32, Mesh, Painter, Rect, Shape, Stroke, TextureId, Vec2, pos2, vec2};
use std::f32::consts::FRAC_PI_2;

// Work in the original illustration's coordinates so the axle remains fixed
// even when only a cropped corner of the landscape is visible.
pub(super) fn paint(painter: &Painter, rect: Rect, texture: TextureId, time: f32) {
    let size = vec2(1123., 793.);
    let scale = rect.size() / size;
    let at = |x, y| rect.min + vec2(x, y) * scale;
    let hub = at(909., 381.);
    if !painter
        .clip_rect()
        .intersects(Rect::from_center_size(hub, scale * 160.))
    {
        return;
    }

    // Sample adjacent stretches of sky behind the four painted sails, and
    // the sunlit plaster just below the one that crosses the tower.
    let mut sky = Mesh::with_texture(texture);
    for (area, offset, feather) in [
        ([853., 320., 970., 376.], vec2(135., -13.), 15.),
        ([852., 365., 898., 435.], vec2(-51., 0.), 3.),
        ([890., 371., 915., 388.], vec2(-68., 0.), 4.),
        ([954., 403., 967., 430.], vec2(17., -6.), 3.),
    ] {
        patch(&mut sky, rect, size, area, offset, feather);
    }
    sky.add_rect_with_uv(
        Rect::from_min_max(at(919., 393.), at(956., 432.)),
        Rect::from_min_max(
            pos2(919. / size.x, 430. / size.y),
            pos2(956. / size.x, 439. / size.y),
        ),
        Color32::WHITE,
    );
    painter.add(sky);

    // Complete the short span of roof and its eave under the axle.
    let wood = Color32::from_rgb(117, 61, 23);
    let tile = Color32::from_rgb(188, 76, 21);
    let s = scale.min_elem();
    let peak = at(926., 366.);
    let left = at(894., 398.);
    let ridge = at(939., 393.);
    painter.add(Shape::convex_polygon(
        vec![peak, at(959., 397.), ridge],
        tile,
        Stroke::new(1.3 * s, wood),
    ));
    painter.add(Shape::convex_polygon(
        vec![left, peak, ridge],
        Color32::from_rgb(248, 135, 40),
        Stroke::new(1.5 * s, tile),
    ));
    painter.line_segment(
        [peak, at(945., 394.)],
        Stroke::new(2.5 * s, Color32::from_rgb(228, 106, 38)),
    );
    painter.line_segment([peak, at(952., 395.)], Stroke::new(1.2 * s, wood));
    painter.line_segment(
        [at(917., 396.), at(955., 399.)],
        Stroke::new(5. * s, Color32::from_black_alpha(40)),
    );
    painter.line(
        vec![left, at(920., 394.), ridge, at(959., 397.)],
        Stroke::new(2.2 * s, wood),
    );

    // A slow gust modulates all four sails together. Keep their edges and
    // lattice continuous through the full turn, including at low zoom.
    let angle = -0.78 + time * 0.36 + 0.11 * (time * 0.52).sin();
    for i in 0..4 {
        let axis = Vec2::angled(angle + i as f32 * FRAC_PI_2);
        let point = |r, w| hub + (axis * r - axis.rot90() * w) * scale;
        let frame = Color32::from_rgb(147, 89, 42);
        painter.line_segment([hub, point(24., 0.)], Stroke::new(2.8 * s, wood));
        painter.add(Shape::convex_polygon(
            vec![
                point(21., -6.),
                point(69., -6.),
                point(69., 6.),
                point(21., 6.),
            ],
            Color32::from_rgba_unmultiplied(255, 243, 210, 155),
            Stroke::new(1.6 * s, frame),
        ));
        let rail = Stroke::new(s, frame);
        painter.line_segment([point(21., 0.), point(69., 0.)], rail);
        for j in 1..8 {
            let r = 21. + 6. * j as f32;
            painter.line_segment([point(r, -6.), point(r, 6.)], rail);
        }
    }
    painter.circle_filled(hub, 4. * s, wood);
    painter.circle_filled(hub - scale, 1.6 * s, Color32::from_rgb(228, 160, 77));
}
