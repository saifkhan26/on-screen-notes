//! Shapes and text through egui: rectangles, ellipses, lines, arrows, pictures,
//! labels and their boxes, and dashed borders.

use super::*;
use crate::canvas::portal::PortalLink;

/// Number of seconds a laser-pointer stroke takes to fade from full
/// opacity to zero after the user lifts the pen. Tuned for "trail
/// visible long enough to point at a thing across the room, gone
/// before the next sentence starts" — Sticky Notes / Krita /
/// PowerPoint use a similar 0.8–1.5 s window.
pub const LASER_FADE_SECS: f32 = 1.0;

/// Build an `egui::Color32` from raw RGBA bytes, scaling the alpha
/// channel by `layer_opacity` (clamped 0..=1). Every paint helper goes
/// through this function so layer-opacity application is centralised.
pub(super) fn col(c: [u8; 4], layer_opacity: f32) -> egui::Color32 {
    let op = layer_opacity.clamp(0.0, 1.0);
    let a = ((c[3] as f32) * op).round().clamp(0.0, 255.0) as u8;
    egui::Color32::from_rgba_unmultiplied(c[0], c[1], c[2], a)
}

/// A pad's paper grain `g` (`canvas::grain`) over its paper, one textured
/// quad per layer: the paper's four screen corners (in `Obb::corners`
/// order), its width and height in slide units, the slide units a pixel
/// of the pad covers (`pad::unit_per_px`), the view's zoom and the
/// paper's opacity as drawn.
fn paint_grain(
    painter: &egui::Painter,
    corners: &[egui::Pos2],
    size: [f32; 2],
    g: &crate::canvas::grain::Grain,
    unit: f32,
    zoom: f32,
    paper_a: f32,
) {
    if corners.len() != 4 {
        return;
    }
    let plans = crate::canvas::grain::plan(g, unit, zoom * painter.ctx().pixels_per_point());
    if plans.is_empty() {
        return;
    }
    for p in plans {
        let k8 = ((p.alpha * paper_a).clamp(0.0, 1.0) * 255.0).round() as u8;
        let Some(tex) = grain_textures(painter.ctx(), p.tile).get(p.level).map(|t| t.id()) else { continue };
        if k8 == 0 {
            continue;
        }
        // Texture coordinates count tiles from the paper's corner, so the
        // grain is fixed to the sheet: it moves and turns with it.
        let (tile, off) = (p.tile_units(), [p.offset[0] / TILE_F, p.offset[1] / TILE_F]);
        let (u0, v0, u1, v1) = (off[0], off[1], off[0] + size[0] / tile, off[1] + size[1] / tile);
        let uvs = [egui::pos2(u0, v0), egui::pos2(u1, v0), egui::pos2(u1, v1), egui::pos2(u0, v1)];
        let tint = egui::Color32::from_rgba_premultiplied(k8, k8, k8, k8);
        let mut mesh = egui::Mesh::with_texture(tex);
        for (&pos, uv) in corners.iter().zip(uvs) {
            mesh.vertices.push(egui::epaint::Vertex { pos, uv, color: tint });
        }
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        painter.add(egui::Shape::mesh(mesh));
    }
}

const TILE_F: f32 = crate::canvas::grain::TILE as f32;

/// A grain tile's levels as repeating textures, made the first time the
/// tile is drawn and kept for the app's life (both windows share the
/// context, so these too).
fn grain_textures(ctx: &egui::Context, tile: crate::canvas::grain::Tile) -> std::sync::Arc<Vec<egui::TextureHandle>> {
    let id = egui::Id::new(("osn_paper_grain", tile.index()));
    if let Some(t) = ctx.data(|d| d.get_temp::<std::sync::Arc<Vec<egui::TextureHandle>>>(id)) {
        return t;
    }
    let made: Vec<egui::TextureHandle> = crate::canvas::grain::levels(tile)
        .iter()
        .enumerate()
        .map(|(k, l)| {
            let img = egui::ColorImage::from_rgba_premultiplied([l.size, l.size], &l.rgba);
            ctx.load_texture(format!("osn_paper_grain_{tile:?}_{k}"), img, egui::TextureOptions::LINEAR_REPEAT)
        })
        .collect();
    let made = std::sync::Arc::new(made);
    ctx.data_mut(|d| d.insert_temp(id, made.clone()));
    made
}

pub(super) fn paint_shape(
    painter: &egui::Painter,
    to_screen: &impl Fn([f32; 2]) -> egui::Pos2,
    shape: &Shape,
    zoom: f32,
    layer_opacity: f32,
    raster_tex: Option<egui::TextureId>,
) {
    // A drawing pad's paper goes under its pixels (`canvas::pad`).
    // Premultiplied in the stored values, as its ink is and as copies and
    // thumbnails blend it (`col` premultiplies in linear light, which
    // shows see-through paper lighter than it saves).
    if let Shape::Raster { paper: Some(p), grain, .. } = shape {
        let a = p[3] as f32 / 255.0 * layer_opacity.clamp(0.0, 1.0);
        if a > 0.0 {
            let pm = |c: u8| (c as f32 * a).round() as u8;
            let fill = egui::Color32::from_rgba_premultiplied(pm(p[0]), pm(p[1]), pm(p[2]), (a * 255.0).round() as u8);
            let o = shape.obb();
            let corners: Vec<egui::Pos2> = o.corners().into_iter().map(to_screen).collect();
            painter.add(egui::Shape::convex_polygon(corners.clone(), fill, egui::Stroke::NONE));
            if let (Some(g), Some(unit)) = (grain, crate::canvas::pad::unit_per_px(shape)) {
                paint_grain(painter, &corners, [o.half[0] * 2.0, o.half[1] * 2.0], g, unit, zoom, a);
            }
        }
    }
    match shape {
        // A turned rectangle is no longer an `egui::Rect`, so it is
        // drawn as an outline through its four turned corners instead.
        // Unrotated rectangles fall through to the arm below and paint
        // exactly as they always have.
        Shape::Rect { color, stroke_width, border, rotation, filled, .. } if *rotation != 0.0 => {
            let o = shape.obb();
            let stroke = egui::Stroke::new(*stroke_width * zoom, col(*color, layer_opacity));
            // Same corner radius rule as the unrotated arm, worked out
            // in canvas units and traced as arcs.
            let min_side = o.half[0].min(o.half[1]) * 2.0;
            let corner = (*stroke_width * 2.5).max(0.0).min((min_side * 0.45).max(0.0));
            let rounded = || -> Vec<egui::Pos2> {
                rounded_box_outline(o.half, corner).into_iter().map(|q| to_screen(o.to_canvas(q))).collect()
            };
            if *filled {
                painter.add(egui::Shape::convex_polygon(rounded(), stroke.color, egui::Stroke::NONE));
            }
            match border {
                BorderStyle::Solid => {
                    painter.add(egui::Shape::closed_line(rounded(), stroke));
                }
                BorderStyle::DashedAnimated => {
                    let c = o.corners().map(to_screen);
                    paint_dashed_polyline(painter, &[c[0], c[1], c[2], c[3], c[0]], stroke, zoom);
                }
            }
        }
        Shape::Rect { a, b, color, stroke_width, border, filled, .. } => {
            let r = egui::Rect::from_two_pos(to_screen(*a), to_screen(*b));
            // Corner radius scales gently with stroke width, capped at
            // ~half the shorter side so a tiny rectangle stays a
            // rectangle. `f32::clamp` would panic when the preview
            // rect is near-zero (drag just started, width=0): compute
            // the max first and use plain `min` so we degrade
            // gracefully to a sharp corner on tiny boxes.
            let min_side    = r.width().min(r.height()).abs();
            let want_corner = (*stroke_width * 2.5 * zoom).max(0.0);
            let max_corner  = (min_side * 0.45).max(0.0);
            let corner      = want_corner.min(max_corner);
            let stroke = egui::Stroke::new(*stroke_width * zoom, col(*color, layer_opacity));
            if *filled {
                // egui draws this outline outside the rectangle, so the
                // fill reaches halfway under it: their soft edges never
                // meet in a light seam.
                let h = stroke.width * 0.5;
                painter.rect_filled(r.expand(h), egui::Rounding::same(corner + h), stroke.color);
            }
            match border {
                BorderStyle::Solid => {
                    painter.rect_stroke(r, egui::Rounding::same(corner), stroke);
                }
                BorderStyle::DashedAnimated => {
                    // egui has no rounded-rect dashed stroke; emit four
                    // dashed sides instead. Corner rounding is dropped
                    // for the dashed variant — animated dashes look odd
                    // wrapping a curved corner, so sharp corners are
                    // cleaner and standard for marching-ants outlines.
                    paint_dashed_rect(painter, r, stroke, zoom);
                }
            }
        }
        Shape::Ellipse { a, b, color, stroke_width, border, rotation, filled, portal, .. } => {
            // egui has no native ellipse stroke; approximate with a
            // 64-segment polyline.
            let cx = (a[0] + b[0]) * 0.5;
            let cy = (a[1] + b[1]) * 0.5;
            let rx = ((b[0] - a[0]) * 0.5).abs();
            let ry = ((b[1] - a[1]) * 0.5).abs();
            // A turned ellipse is the same polyline with every point
            // swung about the centre.
            let (rs, rc) = rotation.sin_cos();
            const N: usize = 64;
            let pts: Vec<egui::Pos2> = (0..=N)
                .map(|i| {
                    let t = (i as f32 / N as f32) * std::f32::consts::TAU;
                    let (x, y) = (rx * t.cos(), ry * t.sin());
                    if *rotation == 0.0 {
                        to_screen([cx + x, cy + y])
                    } else {
                        to_screen([cx + rc * x - rs * y, cy + rs * x + rc * y])
                    }
                })
                .collect();
            let stroke = egui::Stroke::new(*stroke_width * zoom, col(*color, layer_opacity));
            if let Some(portal) = portal {
                let r = rx.min(ry) * zoom;
                paint_portal(painter, &pts, to_screen([cx, cy]), r, layer_opacity, stroke, &portal.link);
                return;
            }
            if *filled {
                // The last point repeats the first.
                painter.add(egui::Shape::convex_polygon(pts[..N].to_vec(), stroke.color, egui::Stroke::NONE));
            }
            match border {
                BorderStyle::Solid => {
                    painter.add(egui::Shape::line(pts, stroke));
                }
                BorderStyle::DashedAnimated => {
                    paint_dashed_polyline(painter, &pts, stroke, zoom);
                }
            }
        }
        Shape::Line { a, b, color, stroke_width, border, .. } => {
            let sa = to_screen(*a);
            let sb = to_screen(*b);
            let c = col(*color, layer_opacity);
            match border {
                BorderStyle::Solid => {
                    paint_round_line(painter, sa, sb, *stroke_width * zoom, c);
                }
                BorderStyle::DashedAnimated => {
                    let stroke = egui::Stroke::new(*stroke_width * zoom, c);
                    paint_dashed_polyline(painter, &[sa, sb], stroke, zoom);
                }
            }
        }
        Shape::Arrow { color, stroke_width, border, .. } => {
            let w = *stroke_width * zoom;
            let c = col(*color, layer_opacity);
            let line = shape.arrow_line().unwrap_or_default();
            let pts: Vec<egui::Pos2> = line.iter().map(|p| to_screen(*p)).collect();

            // Shaft: solid round-capped, or dashed-animated.
            match border {
                BorderStyle::Solid => paint_round_polyline(painter, &pts, w, c),
                BorderStyle::DashedAnimated => paint_dashed_polyline(painter, &pts, egui::Stroke::new(w, c), zoom),
            }

            // Two head lines fan out from the tip, length proportional to
            // stroke width so the arrowhead always looks in scale with the
            // line. Both use round caps, and the joint at the tip is
            // covered by the shaft's end disc.
            if let Some(tip) = pts.last() {
                for h in crate::canvas::arrow::head_ends(&line, crate::canvas::arrow::head_len(*stroke_width)) {
                    paint_round_line(painter, *tip, to_screen(h), w, c);
                }
            }
        }
        // A picture still loading (or unreadable) shows as a faint box,
        // so the slide's layout is there at once; a fill shows nothing
        // until it is in.
        Shape::Raster { kind, .. } if raster_tex.is_none() => {
            if *kind == crate::canvas::shape::RasterKind::Image {
                let a = (layer_opacity * 255.0).clamp(0.0, 255.0) / 255.0;
                let fill = egui::Color32::from_rgba_unmultiplied(255, 255, 255, (18.0 * a) as u8);
                let edge = egui::Stroke::new(1.0, egui::Color32::from_rgba_unmultiplied(255, 255, 255, (48.0 * a) as u8));
                let corners: Vec<egui::Pos2> = shape.obb().corners().into_iter().map(to_screen).collect();
                painter.add(egui::Shape::convex_polygon(corners, fill, edge));
            }
        }
        // `Painter::image` only takes an axis-aligned rect, so a turned
        // image goes out as its own two-triangle textured quad. So does a
        // flipped one: its texture coordinates run right to left.
        Shape::Raster { rotation, flip, .. } if *rotation != 0.0 || *flip => {
            if let Some(tex_id) = raster_tex {
                let tint = egui::Color32::from_rgba_unmultiplied(
                    255, 255, 255,
                    (layer_opacity * 255.0).clamp(0.0, 255.0) as u8,
                );
                let uvs = if *flip {
                    [[1.0, 0.0], [0.0, 0.0], [0.0, 1.0], [1.0, 1.0]]
                } else {
                    [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]
                };
                let mut mesh = egui::Mesh::with_texture(tex_id);
                for (p, uv) in shape.obb().corners().into_iter().zip(uvs) {
                    mesh.vertices.push(egui::epaint::Vertex {
                        pos: to_screen(p),
                        uv: egui::pos2(uv[0], uv[1]),
                        color: tint,
                    });
                }
                mesh.add_triangle(0, 1, 2);
                mesh.add_triangle(0, 2, 3);
                painter.add(egui::Shape::mesh(mesh));
            }
        }
        Shape::Raster { pos, size, .. } => {
            if let Some(tex_id) = raster_tex {
                let p0 = to_screen(*pos);
                let p1 = to_screen([pos[0] + size[0], pos[1] + size[1]]);
                let rect = egui::Rect::from_two_pos(p0, p1);
                let tint = egui::Color32::from_rgba_unmultiplied(
                    255, 255, 255,
                    (layer_opacity * 255.0).clamp(0.0, 255.0) as u8,
                );
                painter.image(
                    tex_id,
                    rect,
                    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    tint,
                );
            }
        }
        Shape::Text { pos, content, font_size, color, rotation, background, .. } => {
            let c = col(*color, layer_opacity);
            // The shape's `font_size` is in canvas-local logical px;
            // multiply by zoom so the on-screen height honours the
            // canvas's pan/zoom transform like every other shape.
            let size = (*font_size * zoom).max(2.0);
            // Prefer a "handwritten" family if the app registered one
            // at startup; egui silently falls back to Proportional
            // when the family is unknown, so this is safe regardless
            // of whether a font file is bundled.
            let family = egui::FontFamily::Name("handwritten".into());
            // 1.25 × font_size is the standard "comfortable reading"
            // line height; matches what most browsers default to.
            let line_h = size * 1.25;
            let top_left = to_screen(*pos);
            // Off screen: skip it. Laying it out would still rasterise its
            // glyphs at the zoomed size; zoomed far in, labels nowhere near
            // the view filled the font atlas and stalled every frame.
            // `reach` is generous: no glyph is wider than its size, and the
            // label may be turned any way about its top-left corner.
            let longest = content.split('\n').map(|l| l.chars().count()).max().unwrap_or(0) as f32;
            let reach = longest * size + content.split('\n').count() as f32 * line_h;
            if !painter.clip_rect().expand(reach).contains(top_left) {
                return;
            }
            if let Some(bg) = background {
                let widest = content
                    .split('\n')
                    .map(|l| text_line_width(painter, l, size, &family))
                    .fold(0.0_f32, f32::max);
                let lines = content.split('\n').count();
                paint_text_box(painter, top_left, [widest, line_h * lines as f32], size, *rotation, col(*bg, layer_opacity));
            }
            // Each line is its own galley turned about its top-left,
            // stepped down the label's turned "down" direction so the
            // lines stay stacked.
            let (rs, rc) = rotation.sin_cos();
            for (i, line) in content.split('\n').enumerate() {
                let d = i as f32 * line_h;
                let lp = egui::pos2(top_left.x - rs * d, top_left.y + rc * d);
                paint_text_line(painter, lp, line, size, &family, c, *rotation);
            }
        }
    }
}

/// The text in a circle, as shares of its radius: the sizes the slide's
/// name is tried at, the small line over it and the gap between them, and
/// how far out the text may reach.
const NAME_SIZES: [f32; 5] = [0.34, 0.31, 0.28, 0.25, 0.225];
const NUMBER_SIZE: f32 = 0.2;
const NUMBER_GAP: f32 = 0.04;
const TEXT_REACH: f32 = 0.88;
/// A line's height, in units of its text size.
const LINE: f32 = 1.2;

/// A circle that leads to another slide (`canvas::portal`), drawn like the
/// UI's cards: a disc of dark glass with a soft shadow, that slide's name in
/// it and its number, small, over the name. The ring is the arrows' colour,
/// broken once the partner is gone. `ring` is the outline, closed, on
/// screen, `r` its radius.
#[allow(clippy::too_many_arguments)]
fn paint_portal(
    painter: &egui::Painter,
    ring: &[egui::Pos2],
    centre: egui::Pos2,
    r: f32,
    opacity: f32,
    stroke: egui::Stroke,
    link: &PortalLink,
) {
    use crate::ui::theme;
    let bounds = egui::Rect::from_points(ring);
    if !painter.clip_rect().expand(r).intersects(bounds) {
        return;
    }
    let shadow = egui::epaint::Shadow {
        offset: egui::vec2(0.0, r * 0.09),
        blur: r * 0.42,
        spread: 0.0,
        color: egui::Color32::from_black_alpha((110.0 * opacity) as u8),
    };
    painter.add(shadow.as_shape(bounds, egui::Rounding::same(r)));
    let disc = col(crate::canvas::shape::PORTAL_DISC, opacity);
    painter.add(egui::Shape::convex_polygon(ring[..ring.len() - 1].to_vec(), disc, egui::Stroke::NONE));
    if *link == PortalLink::Gone {
        // Still, unlike a dashed border: nothing repaints for it.
        let faint = egui::Stroke::new(stroke.width, stroke.color.gamma_multiply(0.75));
        painter.extend(egui::Shape::dashed_line(ring, faint, (r * 0.16).max(2.0), (r * 0.13).max(2.0)));
    } else {
        painter.add(egui::Shape::closed_line(ring[..ring.len() - 1].to_vec(), stroke));
    }
    // Too small to read: laying text out costs.
    if r < 9.0 {
        return;
    }
    let (over, name, ink) = match link {
        PortalLink::To { slide, name } if name.trim().is_empty() => ("Slide".to_string(), (slide + 1).to_string(), theme::TEXT_PRIMARY),
        PortalLink::To { slide, name } => ((slide + 1).to_string(), name.trim().to_string(), theme::TEXT_PRIMARY),
        PortalLink::Unread => (String::new(), "…".to_string(), theme::TEXT_MUTED),
        PortalLink::Gone => (String::new(), "Link is gone".to_string(), theme::TEXT_MUTED),
    };
    let family = egui::FontFamily::Name("semibold".into());
    // Measured at one size, whatever the zoom: egui keeps the layout.
    let wide = |s: &str| text_line_width(painter, s, 16.0, &family) / 16.0;
    let (size, lines) = if matches!(link, PortalLink::To { name, .. } if name.trim().is_empty()) {
        (0.66, vec![name])
    } else {
        lines_in_disc(&name, !over.is_empty(), wide)
    };
    let line = |words: &str, size: f32, top: f32, ink: egui::Color32| {
        let (size, w) = (size * r, wide(words) * size * r);
        paint_text_line(painter, centre + egui::vec2(-w * 0.5, top * r), words, size, &family, ink.gamma_multiply(opacity), 0.0);
    };
    let head = if over.is_empty() { 0.0 } else { NUMBER_SIZE * LINE + NUMBER_GAP };
    let mut top = -(head + lines.len() as f32 * size * LINE) * 0.5;
    if !over.is_empty() {
        line(&over, NUMBER_SIZE, top, theme::TEXT_MUTED);
        top += head;
    }
    for words in &lines {
        line(words, size, top, ink);
        top += size * LINE;
    }
}

/// `name` broken into the lines a circle of radius 1 has room for, and
/// their text size: as large as it all fits, on three lines at most, else
/// the smallest, cut short. `numbered` leaves room for the slide's number
/// over it. `wide` measures text of size 1.
fn lines_in_disc(name: &str, numbered: bool, wide: impl Fn(&str) -> f32) -> (f32, Vec<String>) {
    const MOST: usize = 3;
    let head = if numbered { NUMBER_SIZE * LINE + NUMBER_GAP } else { 0.0 };
    // How wide line `k` of `n` may be: the circle's width where the line's
    // top or bottom is further out.
    let room = |size: f32, n: usize, k: usize| {
        let top = -(head + n as f32 * size * LINE) * 0.5 + head + k as f32 * size * LINE;
        let out = top.abs().max((top + size * LINE).abs());
        2.0 * (TEXT_REACH * TEXT_REACH - out * out).max(0.0).sqrt() / size
    };
    let words: Vec<&str> = name.split_whitespace().collect();
    for size in NAME_SIZES {
        for n in 1..=MOST {
            let mut lines = vec![String::new()];
            let all = words.iter().all(|word| {
                let k = lines.len() - 1;
                let longer = if lines[k].is_empty() { word.to_string() } else { format!("{} {word}", lines[k]) };
                if wide(&longer) <= room(size, n, k) {
                    lines[k] = longer;
                    return true;
                }
                if lines[k].is_empty() || lines.len() == n || wide(word) > room(size, n, k + 1) {
                    return false;
                }
                lines.push(word.to_string());
                true
            });
            if all && lines.len() == n {
                return (size, lines);
            }
        }
    }
    // Too long, or a word wider than the circle: filled letter by letter.
    let size = NAME_SIZES[NAME_SIZES.len() - 1];
    let mut lines = vec![String::new()];
    let mut rest = words.join(" ");
    while let Some(c) = rest.chars().next() {
        let k = lines.len() - 1;
        let last = k + 1 == MOST;
        let longer = format!("{}{c}", lines[k]);
        if wide(&longer) <= room(size, MOST, k) {
            lines[k] = longer;
            rest.remove(0);
        } else if !last && !lines[k].is_empty() {
            // The line ends at its last space, when that is not far back.
            if let Some(at) = lines[k].rfind(' ').filter(|&at| c != ' ' && lines[k].len() - at <= 9) {
                rest.insert_str(0, &lines[k][at + 1..]);
                lines[k].truncate(at);
            }
            rest = rest.trim_start().to_string();
            lines.push(String::new());
        } else {
            while !lines[k].is_empty() && wide(&format!("{}…", lines[k].trim_end())) > room(size, MOST, k) {
                lines[k].pop();
            }
            lines[k] = format!("{}…", lines[k].trim_end());
            break;
        }
    }
    (size, lines)
}

/// Largest text, in physical pixels, that glyphs are rasterised at.
/// egui draws each glyph into its font atlas at the size it is shown and
/// panics on one wider than the atlas (about 8k pixels), which zooming
/// far into a label would reach; bigger text is laid out at this size
/// and its mesh stretched, so it is a little soft but the right size.
/// Kept modest: zooming in rasterises a label once per step up to here,
/// and at 512 the atlas grew to 8192×4096 in one zoom, a stall of
/// almost half a second while it was re-uploaded.
pub(super) const MAX_GLYPH_PX: f32 = 256.0;

/// Glyphs bigger than this (physical px) are rasterised at the next of a
/// few fixed sizes up, and the mesh shrunk to fit. Zooming changes the
/// size every frame; rasterising at each exact size filled egui's font
/// atlas until it was cleared and re-uploaded whole, again and again.
pub(super) const EXACT_GLYPH_PX: f32 = 24.0;
/// Fixed sizes are this far apart (a factor of 2^¼, so a glyph is at most
/// ~16 % bigger than shown).
pub(super) const GLYPH_STEPS_PER_OCTAVE: f32 = 4.0;

/// The size (physical px) to rasterise glyphs at to show them `px` tall.
pub(super) fn glyph_px(px: f32) -> f32 {
    if px <= EXACT_GLYPH_PX {
        return px;
    }
    let steps = (px.log2() * GLYPH_STEPS_PER_OCTAVE).ceil();
    (steps / GLYPH_STEPS_PER_OCTAVE).exp2().min(MAX_GLYPH_PX)
}

/// How wide one line of a text label `size` logical px tall is drawn,
/// in logical px — the width `paint_text_line` gives it.
pub(crate) fn text_line_width(painter: &egui::Painter, line: &str, size: f32, family: &egui::FontFamily) -> f32 {
    let ppp = painter.ctx().pixels_per_point();
    let px = size * ppp;
    let glyph = glyph_px(px);
    let drawn = if glyph == px { size } else { glyph / ppp };
    let galley = painter.layout_no_wrap(line.to_string(), egui::FontId::new(drawn, family.clone()), egui::Color32::WHITE);
    galley.size().x * size / drawn
}

/// The rounded box behind a text label: `text` is the size of its lines
/// (`[widest, all lines' height]`, screen points) from `top_left`, the
/// corner the label turns about by `angle`; `size` is its text height,
/// which sets the padding and the corner radius.
pub(crate) fn paint_text_box(
    painter: &egui::Painter,
    top_left: egui::Pos2,
    text: [f32; 2],
    size: f32,
    angle: f32,
    fill: egui::Color32,
) {
    let pad = crate::canvas::shape::text_box_pad(size);
    let half = [text[0] * 0.5 + pad[0], text[1] * 0.5 + pad[1]];
    let centre = [text[0] * 0.5, text[1] * 0.5];
    let (s, c) = angle.sin_cos();
    let pts: Vec<egui::Pos2> = rounded_box_outline(half, size * 0.3)
        .into_iter()
        .map(|q| {
            let (x, y) = (centre[0] + q[0], centre[1] + q[1]);
            egui::pos2(top_left.x + c * x - s * y, top_left.y + s * x + c * y)
        })
        .collect();
    painter.add(egui::Shape::convex_polygon(pts, fill, egui::Stroke::NONE));
}

/// A rounded box round `centre` (screen points), `half` its half
/// size, turned by `angle`; `corner` its corners' radius.
pub(crate) fn box_ring(centre: egui::Pos2, half: [f32; 2], angle: f32, corner: f32) -> Vec<egui::Pos2> {
    let (s, c) = angle.sin_cos();
    rounded_box_outline(half, corner)
        .into_iter()
        .map(|[x, y]| egui::pos2(centre.x + c * x - s * y, centre.y + s * x + c * y))
        .collect()
}

/// The outline of the box a text label is drawn in, in screen points:
/// its lines `size` points tall from `top_left` (the corner it turns
/// about by `angle`), plus its background box's padding when `boxed`,
/// grown by `extra` all round. The shape `paint_text_box` fills, measured
/// the way `paint_text_line` lays the lines out.
pub(crate) fn text_box_ring(
    painter: &egui::Painter,
    content: &str,
    size: f32,
    boxed: bool,
    angle: f32,
    top_left: egui::Pos2,
    extra: f32,
) -> Vec<egui::Pos2> {
    let family = egui::FontFamily::Name("handwritten".into());
    let widest = content.split('\n').map(|l| text_line_width(painter, l, size, &family)).fold(0.0_f32, f32::max);
    let text = [widest, size * 1.25 * content.split('\n').count() as f32];
    let pad = if boxed { crate::canvas::shape::text_box_pad(size) } else { [0.0, 0.0] };
    let half = [text[0] * 0.5 + pad[0] + extra, text[1] * 0.5 + pad[1] + extra];
    let corner = if boxed { size * 0.3 } else { 0.0 } + extra;
    let centre = [text[0] * 0.5, text[1] * 0.5];
    let (s, c) = angle.sin_cos();
    rounded_box_outline(half, corner)
        .into_iter()
        .map(|q| {
            let (x, y) = (centre[0] + q[0], centre[1] + q[1]);
            egui::pos2(top_left.x + c * x - s * y, top_left.y + s * x + c * y)
        })
        .collect()
}

/// One line of a text label, `size` logical px tall, its top-left at
/// `lp`, turned by `angle` about that corner.
pub(super) fn paint_text_line(
    painter: &egui::Painter,
    lp: egui::Pos2,
    line: &str,
    size: f32,
    family: &egui::FontFamily,
    color: egui::Color32,
    angle: f32,
) {
    let ctx = painter.ctx();
    let ppp = ctx.pixels_per_point();
    let px = size * ppp;
    let glyph = glyph_px(px);
    let drawn = if glyph == px { size } else { glyph / ppp };
    let galley = painter.layout_no_wrap(line.to_string(), egui::FontId::new(drawn, family.clone()), color);
    let shape = egui::epaint::TextShape::new(lp, galley, color).with_angle(angle);
    if drawn == size {
        painter.add(shape);
        return;
    }
    let (tex_size, discs) = ctx.fonts(|f| (f.font_image_size(), f.texture_atlas().lock().prepared_discs()));
    let options = ctx.tessellation_options(|o| *o);
    let mut mesh = egui::Mesh::default();
    egui::epaint::Tessellator::new(ppp, options, tex_size, discs).tessellate_text(&shape, &mut mesh);
    let k = size / drawn;
    for v in &mut mesh.vertices {
        v.pos = lp + (v.pos - lp) * k;
    }
    painter.add(egui::Shape::mesh(mesh));
}

/// Outline of a rounded box centred on the origin, as points in the
/// box's own frame, clockwise from the top edge. `corner` is the corner
/// radius; zero gives the four plain corners.
pub(super) fn rounded_box_outline(half: [f32; 2], corner: f32) -> Vec<[f32; 2]> {
    let [hw, hh] = half;
    let r = corner.min(hw).min(hh).max(0.0);
    if r < 0.01 {
        return vec![[-hw, -hh], [hw, -hh], [hw, hh], [-hw, hh]];
    }
    // Arc centres with the angle each quarter-turn starts from:
    // top-right, bottom-right, bottom-left, top-left.
    let arcs = [
        ([hw - r, -hh + r], -std::f32::consts::FRAC_PI_2),
        ([hw - r, hh - r], 0.0),
        ([-hw + r, hh - r], std::f32::consts::FRAC_PI_2),
        ([-hw + r, -hh + r], std::f32::consts::PI),
    ];
    const STEPS: usize = 6;
    let mut pts = Vec::with_capacity(arcs.len() * (STEPS + 1));
    for (c, start) in arcs {
        for k in 0..=STEPS {
            let t = start + std::f32::consts::FRAC_PI_2 * (k as f32 / STEPS as f32);
            pts.push([c[0] + r * t.cos(), c[1] + r * t.sin()]);
        }
    }
    pts
}

/// Walk `pts` and emit dashed line segments using the global
/// `dash_phase()` so consecutive frames march in lock-step. `zoom`
/// scales the dash pattern so dashes stay readable at low canvas
/// zoom and don't turn into one long block at high zoom.
pub(crate) fn paint_dashed_polyline(
    painter: &egui::Painter,
    pts: &[egui::Pos2],
    stroke: egui::Stroke,
    zoom: f32,
) {
    if pts.len() < 2 { return; }
    // Scale the dash pattern by zoom so it reads at a consistent size
    // in screen space. Floor at 2 px so dashes are never sub-pixel.
    let on  = (DASH_ON  * zoom).max(2.0);
    let off = (DASH_OFF * zoom).max(1.0);
    for dash in dash_runs(pts, on, off, dash_phase() * zoom) {
        paint_dash(painter, &dash, stroke.width, stroke.color);
    }
}

/// The dashes along `pts`: `on` long, `off` apart, the pattern moved
/// on by `phase`. Each is the points it runs through, so a dash going
/// round a corner (or along a curve) is one dash, not one per side.
fn dash_runs(pts: &[egui::Pos2], on: f32, off: f32, phase: f32) -> Vec<Vec<egui::Pos2>> {
    let period = on + off;
    // `cursor` is the distance along the pattern, in [0, period): inside
    // [0, on) it draws, after that it skips. Shifted back by `phase` so
    // the dashes march forward as time goes on.
    let mut cursor = (-phase).rem_euclid(period);
    let mut out: Vec<Vec<egui::Pos2>> = Vec::new();
    let mut open: Option<Vec<egui::Pos2>> = None;
    for win in pts.windows(2) {
        let (p0, p1) = (win[0], win[1]);
        let d = p1 - p0;
        let seg_len = d.length();
        if seg_len < 1e-4 { continue; }
        let mut walked = 0.0;
        while walked < seg_len {
            let in_on = cursor < on;
            let remaining_in_phase = if in_on { on - cursor } else { period - cursor };
            let chunk = remaining_in_phase.min(seg_len - walked);
            if in_on {
                let a = p0 + d * (walked / seg_len);
                let b = p0 + d * ((walked + chunk) / seg_len);
                let run = open.get_or_insert_with(|| vec![a]);
                // A sliver of a dash at a corner adds no point: points a
                // hair apart give its outline no sure direction.
                if (b - run[run.len() - 1]).length() > 0.01 {
                    run.push(b);
                }
            }
            walked += chunk;
            cursor += chunk;
            if cursor >= on {
                if let Some(run) = open.take() { out.push(run); }
            }
            if cursor >= period { cursor -= period; }
        }
    }
    out.extend(open);
    out
}

/// One dash: a band `width` wide along `run` with round ends, drawn as
/// one filled outline so its ends are exactly half its width round —
/// a line with discs on its ends let the line's square corners poke
/// out past them. A sharp corner splits it into pieces that meet in
/// round joins.
fn paint_dash(painter: &egui::Painter, run: &[egui::Pos2], width: f32, color: egui::Color32) {
    let r = width * 0.5;
    if run.is_empty() || r <= 0.0 { return; }
    if run.len() == 1 {
        painter.circle_filled(run[0], r, color);
        return;
    }
    let mut start = 0;
    for i in 1..run.len() - 1 {
        let (u, v) = (run[i] - run[i - 1], run[i + 1] - run[i]);
        let turn = u.normalized().dot(v.normalized());
        // More than ~25°: the outline would fold on the inside.
        if turn < 0.9 {
            painter.add(capsule(&run[start..=i], r, color));
            start = i;
        }
    }
    painter.add(capsule(&run[start..], r, color));
}

/// The outline of a band `r` either side of `run` (at least two points,
/// gently curved at most) with half-disc ends, filled.
fn capsule(run: &[egui::Pos2], r: f32, color: egui::Color32) -> egui::Shape {
    let n = run.len();
    let dir = |i: usize| {
        let (a, b) = if i == 0 { (run[0], run[1]) } else if i == n - 1 { (run[n - 2], run[n - 1]) } else { (run[i - 1], run[i + 1]) };
        let d = b - a;
        if d.length() > 1e-6 { d.normalized() } else { egui::vec2(1.0, 0.0) }
    };
    // A short arc per 2 px of cap, smooth however wide the dash is.
    let steps = ((std::f32::consts::PI * r / 2.0).ceil() as usize).clamp(3, 24);
    let mut outline = Vec::with_capacity(2 * n + 2 * steps);
    let half_turn = |out: &mut Vec<egui::Pos2>, c: egui::Pos2, from: egui::Vec2| {
        // Swing from `from` through 180° (clockwise on screen) round `c`.
        for k in 1..steps {
            let t = std::f32::consts::PI * k as f32 / steps as f32;
            let (s, co) = t.sin_cos();
            out.push(c + egui::vec2(from.x * co - from.y * s, from.x * s + from.y * co) * r);
        }
    };
    // One side of the band, `sign` the side. On the inside of a bend an
    // offset point can land behind the one before it; it is left out (the
    // end kept), or the outline would double back on itself and egui's
    // soft edge there would shoot out a spike.
    let side = |sign: f32| -> Vec<egui::Pos2> {
        let mut out: Vec<egui::Pos2> = Vec::with_capacity(n);
        for (i, &p) in run.iter().enumerate() {
            let t = dir(i);
            let q = p + egui::vec2(t.y, -t.x) * (r * sign);
            if let Some(&last) = out.last() {
                if (q - last).dot(t) <= 0.05 {
                    if i + 1 < n || out.len() < 2 {
                        continue;
                    }
                    out.pop();
                }
            }
            out.push(q);
        }
        out
    };
    // Left side forward, round the far end, right side back, round the
    // near end.
    outline.extend(side(1.0));
    let t = dir(n - 1);
    half_turn(&mut outline, run[n - 1], egui::vec2(t.y, -t.x));
    outline.extend(side(-1.0).into_iter().rev());
    let t = dir(0);
    half_turn(&mut outline, run[0], egui::vec2(-t.y, t.x));
    egui::Shape::convex_polygon(outline, color, egui::Stroke::NONE)
}

/// Specialise the polyline dash walker for an axis-aligned rectangle.
/// We walk the four sides in clockwise order so dashes flow around
/// the perimeter rather than restarting on each side.
pub(super) fn paint_dashed_rect(
    painter: &egui::Painter,
    r: egui::Rect,
    stroke: egui::Stroke,
    zoom: f32,
) {
    let pts = [
        r.left_top(),
        r.right_top(),
        r.right_bottom(),
        r.left_bottom(),
        r.left_top(),
    ];
    paint_dashed_polyline(painter, &pts, stroke, zoom);
}

/// Paint a thick line with **round caps** by stroking the line and
/// stamping a filled disc of the same radius at both endpoints.
/// epaint 0.29 has no round-cap option on `Stroke`; this is the
/// cheapest portable round-cap.
pub(super) fn paint_round_line(
    painter: &egui::Painter,
    a: egui::Pos2,
    b: egui::Pos2,
    width: f32,
    color: egui::Color32,
) {
    painter.line_segment([a, b], egui::Stroke::new(width, color));
    let r = width * 0.5;
    if r >= 0.5 {
        painter.circle_filled(a, r, color);
        painter.circle_filled(b, r, color);
    }
}

/// `paint_round_line` through more points than two.
fn paint_round_polyline(painter: &egui::Painter, pts: &[egui::Pos2], width: f32, color: egui::Color32) {
    if let [a, b] = pts {
        return paint_round_line(painter, *a, *b, width, color);
    }
    let (Some(a), Some(b)) = (pts.first(), pts.last()) else { return };
    painter.add(egui::Shape::line(pts.to_vec(), egui::Stroke::new(width, color)));
    let r = width * 0.5;
    if r >= 0.5 {
        painter.circle_filled(*a, r, color);
        painter.circle_filled(*b, r, color);
    }
}

#[cfg(test)]
mod dash_tests {
    use super::*;

    /// Dashes run on round a corner as one dash, and each is `on` long
    /// (the last one cut short where the path ends).
    #[test]
    fn dashes_are_whole_runs_round_corners() {
        let p = |x: f32, y: f32| egui::pos2(x, y);
        let runs = dash_runs(&[p(0.0, 0.0), p(10.0, 0.0), p(10.0, 10.0)], 6.0, 2.0, 0.0);
        let len = |r: &Vec<egui::Pos2>| r.windows(2).map(|w| (w[1] - w[0]).length()).sum::<f32>();
        assert_eq!(runs.len(), 3, "{runs:?}");
        assert_eq!(runs[1], vec![p(8.0, 0.0), p(10.0, 0.0), p(10.0, 4.0)], "the second dash turns the corner");
        let lens: Vec<f32> = runs.iter().map(len).collect();
        assert!((lens[0] - 6.0).abs() < 1e-3 && (lens[1] - 6.0).abs() < 1e-3 && (lens[2] - 4.0).abs() < 1e-3, "{lens:?}");
    }

    /// A dash's outline never steps backwards, whatever the bend or the
    /// width, so egui's soft edge has no corner to shoot a spike from.
    #[test]
    fn a_curved_dash_outline_never_doubles_back() {
        // A dash round a tight-ish curve with a sliver first piece, as an
        // ellipse's many short sides give.
        let run: Vec<egui::Pos2> = [0.0_f32, 0.02, 3.0, 6.0, 9.0]
            .iter()
            .map(|&a: &f32| {
                let t = a / 12.0;
                egui::pos2(20.0 * t.sin(), 20.0 - 20.0 * t.cos())
            })
            .collect();
        let egui::Shape::Path(path) = capsule(&run, 7.0, egui::Color32::BLACK) else { panic!("one outline") };
        let pts = &path.points;
        // Each turn along the outline is less than a U-turn.
        for i in 0..pts.len() {
            let (a, b, c) = (pts[i], pts[(i + 1) % pts.len()], pts[(i + 2) % pts.len()]);
            let (u, v) = (b - a, c - b);
            if u.length() > 1e-4 && v.length() > 1e-4 {
                assert!(u.normalized().dot(v.normalized()) > -0.5, "doubles back at {b:?}");
            }
        }
    }

    /// Dashed and filled shapes, thick, as in the user's report (a dashed
    /// border's dashes had little square corners at their ends).
    #[test]
    #[ignore = "writes PNGs to OSN_SNAP_DIR"]
    fn snapshot_dashed_and_filled_shapes() {
        use crate::canvas::shape::BorderStyle::{DashedAnimated as Dashed, Solid};
        let orange = [255, 160, 40, 255];
        let rect = |a: [f32; 2], b: [f32; 2], border, filled, rotation| Shape::Rect {
            a, b, color: orange, stroke_width: 14.0, border, filled, rotation, pin: 0, group: 0, tags: Vec::new(), turn: 0.0, anchor: 0,
        };
        let ellipse = |a: [f32; 2], b: [f32; 2], border, filled| Shape::Ellipse {
            a, b, color: orange, stroke_width: 14.0, border, filled, rotation: 0.0, pin: 0, group: 0, tags: Vec::new(), turn: 0.0, anchor: 0, portal: None,
        };
        let shapes = vec![
            rect([30.0, 30.0], [230.0, 170.0], Dashed, false, 0.0),
            ellipse([270.0, 30.0], [500.0, 170.0], Dashed, false),
            Shape::Line { a: [540.0, 40.0], b: [860.0, 160.0], color: orange, stroke_width: 14.0, border: Dashed, pin: 0, group: 0, tags: Vec::new(), turn: 0.0, anchor: 0 },
            Shape::Arrow { a: [540.0, 120.0], b: [860.0, 200.0], color: [40, 120, 255, 140], stroke_width: 10.0, border: Dashed, pin: 0, group: 0, tags: Vec::new(), turn: 0.0, anchor: 0, route: None },
            rect([30.0, 230.0], [230.0, 380.0], Solid, true, 0.0),
            ellipse([270.0, 230.0], [500.0, 380.0], Solid, true),
            rect([560.0, 240.0], [760.0, 360.0], Solid, true, 0.3),
            rect([780.0, 240.0], [880.0, 380.0], Dashed, true, 0.0),
        ];
        crate::ui::snapshot::shoot("shapes", [900.0, 410.0], 2.0, &[crate::ui::snapshot::Step::Idle], |ctx| {
            let painter = ctx.layer_painter(egui::LayerId::background());
            painter.rect_filled(ctx.screen_rect(), 0.0, egui::Color32::WHITE);
            for s in &shapes {
                paint_shape(&painter, &|p: [f32; 2]| egui::pos2(p[0], p[1]), s, 1.0, 1.0, None);
            }
        });
    }
}

#[cfg(test)]
mod disc_tests {
    use super::*;

    /// Whatever a slide is called, its name stays inside the circle and as
    /// much of it shows as there is room for.
    #[test]
    fn a_slides_name_fits_its_circle() {
        let wide = |s: &str| s.chars().count() as f32 * 0.55;
        let check = |name: &str| {
            let (size, lines) = lines_in_disc(name, true, wide);
            let head = NUMBER_SIZE * LINE + NUMBER_GAP;
            let top = -(head + lines.len() as f32 * size * LINE) * 0.5 + head;
            for (k, l) in lines.iter().enumerate() {
                for y in [top + k as f32 * size * LINE, top + (k + 1) as f32 * size * LINE] {
                    let out = (wide(l) * size * 0.5).hypot(y);
                    assert!(out <= TEXT_REACH + 1e-3, "{name:?}: line {l:?} reaches {out}");
                }
                assert!(!l.is_empty() && l.trim() == l, "{name:?}: {lines:?}");
            }
            (size, lines)
        };
        assert_eq!(check("Poses"), (NAME_SIZES[0], vec!["Poses".to_string()]), "a short one is large");
        let (size, lines) = check("Hands and feet");
        assert!(size > 0.25 && lines.join(" ") == "Hands and feet", "{size} {lines:?}");
        let (_, lines) = check("Character sheets and poses for the walk cycle of the second film");
        assert!(lines.len() == 3 && lines[0] == "Character" && lines[2].ends_with('…'), "{lines:?}");
        let (_, lines) = check("CharacterSheetsAndPosesForTheWalkCycleFinal2");
        assert!(lines.len() == 3 && lines[0].starts_with("Character") && lines[2].ends_with('…'), "{lines:?}");
        for name in ["a", "日本語のスライドの名前がとても長い場合", "x y z w v u t s r q p o n m l k", "  spaced   out  name "] {
            check(name);
        }
    }
}

#[cfg(test)]
mod glyph_tests {
    use super::*;

    #[test]
    fn glyph_sizes_snap_to_a_few_steps_above_small_text() {
        // Small text stays exact, so it stays crisp.
        assert_eq!(glyph_px(13.0), 13.0);
        // Above, every size within a step rasterises at the same size,
        // never smaller than shown, within a quarter octave.
        let a = glyph_px(100.0);
        assert_eq!(glyph_px(101.0), a);
        assert!(a >= 100.0 && a <= 100.0 * 2f32.powf(0.25) + 1e-3);
        // A zoom from 25 px to far past the cap touches only a few sizes.
        let mut seen: Vec<f32> = (25..=4000).map(|p| glyph_px(p as f32)).collect();
        seen.dedup();
        assert!(seen.len() <= 15, "{} sizes", seen.len());
        assert_eq!(glyph_px(5000.0), MAX_GLYPH_PX);
    }
}
