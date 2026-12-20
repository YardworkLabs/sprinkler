use ember_core::Vec2;
use ember_ui::paint::{
    Affine, Color, DecorationPaint, Fill, GlyphPaint, GradientStop, ImagePaint, PaintCmd,
    PaintList, Rect, RectPaint, ShadowPaint,
};
use ember_ui::style::TextDecorationStyle;

use crate::draw::{Blend, FULL_UV, Frame, Quad, Source, rgba32, scissor};
use crate::mask::{Mask, Plane, quantize};
use crate::texture::srgb_encode;

const GRADIENT_CELL: f32 = 16.0;
const MAX_CELLS: usize = 64;

pub fn collect(list: &PaintList, target: Vec2, max_mask: u32, frame: &mut Frame) {
    let scale = if list.scale > 0.0 { list.scale } else { 1.0 };
    let screen = [0.0, 0.0, target.x, target.y];
    let max_mask = max_mask as f32;
    let (mut clips, mut opacities) = (
        std::mem::take(&mut frame.scratch.clips),
        std::mem::take(&mut frame.scratch.opacities),
    );
    clips.clear();
    opacities.clear();
    let mut painter = Painter {
        frame,
        scale,
        target,
        screen,
        max_mask,
        clip: None,
        clips,
        opacity: 1.0,
        opacities,
    };
    for cmd in &list.cmds {
        painter.cmd(cmd);
    }
    let Painter {
        frame,
        clips,
        opacities,
        ..
    } = painter;
    frame.scratch.clips = clips;
    frame.scratch.opacities = opacities;
}

#[derive(Clone, Copy)]
struct Place {
    offset: [f32; 2],
    view: u16,
}

struct Painter<'a> {
    frame: &'a mut Frame,
    scale: f32,
    target: Vec2,
    screen: [f32; 4],
    max_mask: f32,
    clip: Option<[f32; 4]>,
    clips: Vec<Option<[f32; 4]>>,
    opacity: f32,
    opacities: Vec<f32>,
}

impl Painter<'_> {
    fn cmd(&mut self, cmd: &PaintCmd) {
        match cmd {
            PaintCmd::Rect(r) => self.rect(r),
            PaintCmd::Shadow(s) => self.shadow(s),
            PaintCmd::Image(i) => self.image(i),
            PaintCmd::Glyphs(g) => self.glyphs(g),
            PaintCmd::Decoration(d) => self.decoration(d),
            PaintCmd::PushClip {
                rect, transform, ..
            } => {
                let rect = snap_to_device(rect, transform, self.scale);
                let corners = [
                    (rect.x, rect.y),
                    (rect.right(), rect.y),
                    (rect.x, rect.bottom()),
                    (rect.right(), rect.bottom()),
                ]
                .map(|(x, y)| transform.apply(x, y));
                let s = self.scale;
                let (xs, ys) = (corners.map(|c| c.0 * s), corners.map(|c| c.1 * s));
                let bounds = [
                    xs.into_iter().fold(f32::INFINITY, f32::min),
                    ys.into_iter().fold(f32::INFINITY, f32::min),
                    xs.into_iter().fold(f32::NEG_INFINITY, f32::max),
                    ys.into_iter().fold(f32::NEG_INFINITY, f32::max),
                ];
                let parent = self.clip.unwrap_or(self.screen);
                self.clips.push(self.clip);
                self.clip = Some([
                    bounds[0].max(parent[0]),
                    bounds[1].max(parent[1]),
                    bounds[2].min(parent[2]),
                    bounds[3].min(parent[3]),
                ]);
            }
            PaintCmd::PopClip => self.clip = self.clips.pop().flatten(),
            PaintCmd::PushOpacity(o) => {
                self.opacities.push(self.opacity);
                self.opacity *= o.clamp(0.0, 1.0);
            }
            PaintCmd::PopOpacity => self.opacity = self.opacities.pop().unwrap_or(1.0),
            PaintCmd::PushMask(_) | PaintCmd::PopMask | PaintCmd::Backdrop(_) => {}
        }
    }

    fn place(&mut self, transform: &Affine) -> Option<Place> {
        let [a, b, c, d, e, f] = transform.0;
        let s = self.scale;
        if (a, b, c, d) == (1.0, 0.0, 0.0, 1.0) {
            return Some(Place {
                offset: [s * e, s * f],
                view: 0,
            });
        }
        let view = self.frame.view([
            [a, c, 0.0, s * e],
            [b, d, 0.0, s * f],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ])?;
        Some(Place {
            offset: [0.0, 0.0],
            view,
        })
    }

    fn device(&self, place: Place, rect: &Rect) -> ([f32; 2], [f32; 2]) {
        let s = self.scale;
        let lo = [s * rect.x + place.offset[0], s * rect.y + place.offset[1]];
        (lo, [lo[0] + s * rect.width, lo[1] + s * rect.height])
    }

    fn color(&self, c: &Color) -> u32 {
        rgba32(Color {
            a: c.a * self.opacity,
            ..*c
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn push(
        &mut self,
        place: Place,
        source: Source,
        lo: [f32; 2],
        hi: [f32; 2],
        uv: [f32; 4],
        colors: [u32; 4],
        blend: Blend,
    ) {
        let cut = self.clip.map(|c| scissor(c, self.target));
        if cut.is_some_and(|[x0, y0, x1, y1]| x0 >= x1 || y0 >= y1) {
            return;
        }
        if place.view == 0 {
            let c = self.clip.unwrap_or(self.screen);
            if hi[0] <= c[0] || lo[0] >= c[2] || hi[1] <= c[1] || lo[1] >= c[3] {
                return;
            }
        }
        let center = Vec2::new((lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5);
        let size = Vec2::new(hi[0] - lo[0], hi[1] - lo[1]);
        let quad = Quad {
            source,
            center,
            size,
            angle: 0.0,
            uv,
            colors,
            blend,
            adjust: None,
            scissor: cut,
            view: place.view,
        };
        self.frame.quads.push(quad);
    }

    fn domain(&self, place: Place, lo: [f32; 2], hi: [f32; 2]) -> Option<([f32; 2], [f32; 2])> {
        let (mut x0, mut y0, mut x1, mut y1) =
            (lo[0].floor(), lo[1].floor(), hi[0].ceil(), hi[1].ceil());
        if place.view == 0 {
            let c = self.clip.unwrap_or(self.screen);
            (x0, y0, x1, y1) = (
                x0.max(c[0].floor()),
                y0.max(c[1].floor()),
                x1.min(c[2].ceil()),
                y1.min(c[3].ceil()),
            );
        }
        (x1 > x0 && y1 > y0).then_some(([x0, y0], [x1 - x0, y1 - y0]))
    }

    fn mask(&mut self, mask: Mask) -> Source {
        self.frame.masks.push(mask);
        Source::Mask((self.frame.masks.len() - 1) as u32)
    }

    fn rect(&mut self, r: &RectPaint) {
        if self.opacity <= 0.0 {
            return;
        }
        let rect = snap_to_device(&r.rect, &r.transform, self.scale);
        let Some(place) = self.place(&r.transform) else {
            return;
        };
        let (lo, hi) = self.device(place, &rect);
        let s = self.scale;
        let widths = r.border_widths.map(|w| w.max(0.0) * s);
        let shaped = !r.radii.is_zero() || widths.iter().any(|&w| w > 0.0);
        let Some((origin, size)) = self.domain(place, lo, hi) else {
            return;
        };
        if !shaped || size[0] > self.max_mask || size[1] > self.max_mask {
            if let Some(fill) = &r.fill {
                self.fill(place, fill, lo, hi, None);
            }
            return;
        }
        let at = |v: [f32; 2]| [quantize(v[0] - origin[0]), quantize(v[1] - origin[1])];
        let (rlo, rhi) = (at(lo), at(hi));
        let texels = (size[0] as u16, size[1] as u16);
        let base = Mask {
            size: texels,
            rect: [rlo[0], rlo[1], rhi[0], rhi[1]],
            radii: r.radii.0.map(|v| quantize(v.max(0.0) * s)),
            widths: widths.map(quantize),
            plane: Plane::Fill,
        };
        let far = [origin[0] + size[0], origin[1] + size[1]];
        if let Some(fill) = &r.fill {
            let source = self.mask(base);
            self.fill(place, fill, origin, far, Some((source, origin, size)));
        }
        let drawn: [bool; 4] =
            std::array::from_fn(|i| widths[i] > 0.0 && r.border_colors[i].a > 0.0);
        let mut done = 0u8;
        for side in 0..4 {
            if !drawn[side] || done & (1 << side) != 0 {
                continue;
            }
            let sides = (side..4)
                .filter(|&j| drawn[j] && r.border_colors[j] == r.border_colors[side])
                .fold(0u8, |m, j| m | 1 << j);
            done |= sides;
            let source = self.mask(Mask {
                plane: Plane::Border(sides),
                ..base
            });
            let color = self.color(&r.border_colors[side]);
            self.push(
                place,
                source,
                origin,
                far,
                FULL_UV,
                [color; 4],
                Blend::Alpha,
            );
        }
    }

    fn fill(
        &mut self,
        place: Place,
        fill: &Fill,
        lo: [f32; 2],
        hi: [f32; 2],
        mask: Option<(Source, [f32; 2], [f32; 2])>,
    ) {
        let source = mask.map_or(Source::White, |(source, ..)| source);
        let uv = |a: [f32; 2], b: [f32; 2]| match mask {
            Some((_, origin, size)) => [
                (a[0] - origin[0]) / size[0],
                (a[1] - origin[1]) / size[1],
                (b[0] - origin[0]) / size[0],
                (b[1] - origin[1]) / size[1],
            ],
            None => FULL_UV,
        };
        if let Fill::Solid(c) = fill {
            let color = self.color(c);
            self.push(place, source, lo, hi, uv(lo, hi), [color; 4], Blend::Alpha);
            return;
        }
        let (s, offset, opacity) = (self.scale, place.offset, self.opacity);
        let scratch = &mut self.frame.scratch;
        let (mut xs, mut ys, mut stops) = (
            std::mem::take(&mut scratch.columns),
            std::mem::take(&mut scratch.rows),
            std::mem::take(&mut scratch.stop_colors),
        );
        cells(
            fill,
            lo,
            hi,
            |v, axis| s * v + offset[axis],
            [&mut xs, &mut ys],
        );
        stop_colors(fill, &mut stops);
        let color = |p: [f32; 2]| {
            premul32(
                gradient(
                    fill,
                    &stops,
                    ((p[0] - offset[0]) / s, (p[1] - offset[1]) / s),
                ),
                opacity,
            )
        };
        for y in ys.windows(2) {
            for x in xs.windows(2) {
                let (a, b) = ([x[0], y[0]], [x[1], y[1]]);
                let colors = [color(a), color([b[0], a[1]]), color([a[0], b[1]]), color(b)];
                self.push(place, source, a, b, uv(a, b), colors, Blend::Premultiplied);
            }
        }
        let scratch = &mut self.frame.scratch;
        (scratch.columns, scratch.rows, scratch.stop_colors) = (xs, ys, stops);
    }

    fn shadow(&mut self, sh: &ShadowPaint) {
        if self.opacity <= 0.0 || sh.color.a <= 0.0 {
            return;
        }
        let Some(place) = self.place(&sh.transform) else {
            return;
        };
        let s = self.scale;
        let sigma = (sh.blur * 0.5).max(0.0) * s;
        let (lo, hi) = self.device(place, &sh.rect);
        let moved = Rect::new(
            sh.rect.x + sh.offset.0,
            sh.rect.y + sh.offset.1,
            sh.rect.width,
            sh.rect.height,
        );
        let (shape, radii, dlo, dhi) = if sh.inset {
            let hole = Rect::new(
                moved.x + sh.spread,
                moved.y + sh.spread,
                moved.width - 2.0 * sh.spread,
                moved.height - 2.0 * sh.spread,
            );
            let (slo, shi) = self.device(place, &hole);
            (
                [slo[0], slo[1], shi[0], shi[1]],
                sh.radii.0.map(|r| (r - sh.spread).max(0.0) * s),
                lo,
                hi,
            )
        } else {
            let grown = Rect::new(
                moved.x - sh.spread,
                moved.y - sh.spread,
                moved.width + 2.0 * sh.spread,
                moved.height + 2.0 * sh.spread,
            );
            if grown.is_empty() {
                return;
            }
            let (slo, shi) = self.device(place, &grown);
            let reach = 3.0 * sigma;
            (
                [slo[0], slo[1], shi[0], shi[1]],
                sh.radii
                    .0
                    .map(|r| if r > 0.0 { (r + sh.spread) * s } else { 0.0 }),
                [slo[0] - reach, slo[1] - reach],
                [shi[0] + reach, shi[1] + reach],
            )
        };
        let Some((origin, size)) = self
            .domain(place, dlo, dhi)
            .filter(|(_, size)| size[0] <= self.max_mask && size[1] <= self.max_mask)
        else {
            return;
        };
        let q = |v: f32, axis: usize| quantize(v - origin[axis]);
        let plane = Plane::Shadow {
            shape: [
                q(shape[0], 0),
                q(shape[1], 1),
                q(shape[2], 0),
                q(shape[3], 1),
            ],
            radii: radii.map(quantize),
            sigma: quantize(sigma),
            inset: sh.inset,
        };
        let mask = Mask {
            size: (size[0] as u16, size[1] as u16),
            rect: [q(lo[0], 0), q(lo[1], 1), q(hi[0], 0), q(hi[1], 1)],
            radii: sh.radii.0.map(|r| quantize(r.max(0.0) * s)),
            widths: [0.0; 4],
            plane,
        };
        let source = self.mask(mask);
        let color = self.color(&sh.color);
        self.push(
            place,
            source,
            origin,
            [origin[0] + size[0], origin[1] + size[1]],
            FULL_UV,
            [color; 4],
            Blend::Alpha,
        );
    }

    fn image(&mut self, im: &ImagePaint) {
        if self.opacity <= 0.0 {
            return;
        }
        let rect = snap_to_device(&im.rect, &im.transform, self.scale);
        let Some(place) = self.place(&im.transform) else {
            return;
        };
        let (lo, hi) = self.device(place, &rect);
        let source = if im.texture == 0 {
            Source::White
        } else {
            Source::Texture(im.texture)
        };
        let uv = [im.uv_min.0, im.uv_min.1, im.uv_max.0, im.uv_max.1];
        let color = self.color(&im.tint);
        let (color, blend) = if im.mode.premultiplied {
            (premultiply(color), Blend::Premultiplied)
        } else {
            (color, Blend::Alpha)
        };
        self.push(place, source, lo, hi, uv, [color; 4], blend);
    }

    fn glyphs(&mut self, g: &GlyphPaint) {
        if self.opacity <= 0.0 {
            return;
        }
        let Some(place) = self.place(&g.transform) else {
            return;
        };
        let color = self.color(&g.color);
        let s = self.scale;
        for q in &g.quads {
            let (lo, hi) = (
                [s * q.x0 + place.offset[0], s * q.y0 + place.offset[1]],
                [s * q.x1 + place.offset[0], s * q.y1 + place.offset[1]],
            );
            self.push(
                place,
                Source::Glyphs(q.page),
                lo,
                hi,
                [q.u0, q.v0, q.u1, q.v1],
                [color; 4],
                Blend::Alpha,
            );
        }
    }

    fn decoration(&mut self, d: &DecorationPaint) {
        if self.opacity <= 0.0 {
            return;
        }
        let Some(place) = self.place(&d.transform) else {
            return;
        };
        let color = self.color(&d.color);
        let (lo, hi) = self.device(place, &d.rect);
        self.push(
            place,
            Source::White,
            lo,
            hi,
            FULL_UV,
            [color; 4],
            Blend::Alpha,
        );
        if d.style == TextDecorationStyle::Double {
            let gap = 2.0 * self.scale * d.rect.height;
            self.push(
                place,
                Source::White,
                [lo[0], lo[1] + gap],
                [hi[0], hi[1] + gap],
                FULL_UV,
                [color; 4],
                Blend::Alpha,
            );
        }
    }
}

fn snap_to_device(rect: &Rect, transform: &Affine, scale: f32) -> Rect {
    let [a, b, c, d, e, f] = transform.0;
    if (a, b, c, d) != (1.0, 0.0, 0.0, 1.0)
        || !(e.is_finite() && f.is_finite())
        || rect.width.max(rect.height) * scale < 2.0
    {
        return *rect;
    }
    let snap = |v: f32, origin: f32| ((v + origin) * scale).round() / scale - origin;
    let (x0, y0, x1, y1) = (
        snap(rect.x, e),
        snap(rect.y, f),
        snap(rect.right(), e),
        snap(rect.bottom(), f),
    );
    if x1 > x0 && y1 > y0 {
        Rect::new(x0, y0, x1 - x0, y1 - y0)
    } else {
        *rect
    }
}

fn cells(
    fill: &Fill,
    lo: [f32; 2],
    hi: [f32; 2],
    device: impl Fn(f32, usize) -> f32,
    edges: [&mut Vec<f32>; 2],
) {
    let uniform = |axis: usize, out: &mut Vec<f32>| {
        let n = ((hi[axis] - lo[axis]) / GRADIENT_CELL)
            .ceil()
            .clamp(1.0, MAX_CELLS as f32) as usize;
        out.extend((0..=n).map(|i| lo[axis] + (hi[axis] - lo[axis]) * i as f32 / n as f32));
    };
    let span = |axis: usize, out: &mut Vec<f32>| out.extend([lo[axis], hi[axis]]);
    let [xs, ys] = edges;
    xs.clear();
    ys.clear();
    let along = match fill {
        Fill::Linear { start, end, .. } => match (end.0 != start.0, end.1 != start.1) {
            (true, false) => Some(0),
            (false, true) => Some(1),
            _ => None,
        },
        _ => None,
    };
    let (
        Some(axis),
        Fill::Linear {
            start,
            end,
            stops,
            repeating,
        },
    ) = (along, fill)
    else {
        uniform(0, xs);
        uniform(1, ys);
        return;
    };
    let (out, across) = if axis == 0 { (xs, ys) } else { (ys, xs) };
    span(1 - axis, across);
    if *repeating {
        uniform(axis, out);
        return;
    }
    let (from, length) = if axis == 0 {
        (start.0, end.0 - start.0)
    } else {
        (start.1, end.1 - start.1)
    };
    span(axis, out);
    out.extend(stops.iter().map(|s| device(from + s.offset * length, axis)));
    out.retain(|&e| e >= lo[axis] && e <= hi[axis]);
    out.sort_unstable_by(f32::total_cmp);
    out.dedup_by(|a, b| (*a - *b).abs() < 1e-3);
}

fn stop_colors(fill: &Fill, out: &mut Vec<[f32; 4]>) {
    out.clear();
    match fill {
        Fill::Solid(c) => out.push(premul(c)),
        Fill::Linear { stops, .. } | Fill::Radial { stops, .. } | Fill::Conic { stops, .. } => {
            out.extend(stops.iter().map(|s| premul(&s.color)))
        }
    }
}

fn gradient(fill: &Fill, colors: &[[f32; 4]], (x, y): (f32, f32)) -> [f32; 4] {
    let (g, stops, repeating) = match fill {
        Fill::Solid(_) => return colors[0],
        Fill::Linear {
            start,
            end,
            stops,
            repeating,
        } => {
            let dir = (end.0 - start.0, end.1 - start.1);
            let len2 = dir.0 * dir.0 + dir.1 * dir.1;
            let g = if len2 > 1e-12 {
                ((x - start.0) * dir.0 + (y - start.1) * dir.1) / len2
            } else {
                1.0
            };
            (g, stops, *repeating)
        }
        Fill::Radial {
            center,
            radius,
            stops,
            repeating,
        } => {
            let (dx, dy) = (
                (x - center.0) / radius.0.max(1e-6),
                (y - center.1) / radius.1.max(1e-6),
            );
            (dx.hypot(dy), stops, *repeating)
        }
        Fill::Conic {
            center,
            angle,
            stops,
            repeating,
        } => {
            let turn = (x - center.0).atan2(-(y - center.1)) / std::f32::consts::TAU;
            (
                (turn - angle / std::f32::consts::TAU).rem_euclid(1.0),
                stops,
                *repeating,
            )
        }
    };
    match stops.len() {
        0 => [0.0; 4],
        1 => colors[0],
        _ => sample(stops, colors, g, repeating),
    }
}

fn sample(stops: &[GradientStop], colors: &[[f32; 4]], g: f32, repeating: bool) -> [f32; 4] {
    let (first, last) = (stops[0].offset, stops[stops.len() - 1].offset);
    let span = last - first;
    let u = if span > 1e-6 {
        let u = (g - first) / span;
        if repeating {
            u - u.floor()
        } else {
            u.clamp(0.0, 1.0)
        }
    } else if g >= first {
        1.0
    } else {
        0.0
    };
    let g = first + u * span;
    let k = stops.iter().rposition(|s| s.offset <= g).unwrap_or(0);
    if u >= 1.0 || k + 1 >= stops.len() {
        return colors[stops.len() - 1];
    }
    if g < first {
        return colors[0];
    }
    let (a, b) = (&stops[k], &stops[k + 1]);
    let f = ((g - a.offset) / (b.offset - a.offset).max(1e-9)).clamp(0.0, 1.0);
    let (pa, pb) = (colors[k], colors[k + 1]);
    std::array::from_fn(|i| pa[i] + (pb[i] - pa[i]) * f)
}

fn premul(c: &Color) -> [f32; 4] {
    let a = c.a.clamp(0.0, 1.0);
    [
        srgb_encode(c.r.clamp(0.0, 1.0)) * a,
        srgb_encode(c.g.clamp(0.0, 1.0)) * a,
        srgb_encode(c.b.clamp(0.0, 1.0)) * a,
        a,
    ]
}

fn premul32(c: [f32; 4], opacity: f32) -> u32 {
    let byte = |v: f32| (v.clamp(0.0, 1.0) * opacity * 255.0 + 0.5) as u32;
    byte(c[0]) | byte(c[1]) << 8 | byte(c[2]) << 16 | byte(c[3]) << 24
}

fn premultiply(c: u32) -> u32 {
    let a = c >> 24;
    let scale = |shift: u32| (((c >> shift) & 0xff) * a + 127) / 255;
    scale(0) | scale(8) << 8 | scale(16) << 16 | a << 24
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ember_ui::paint::{GlyphQuad, Radii};

    use super::*;

    const TOP: Vec2 = Vec2::new(400.0, 240.0);
    const RED: Color = Color {
        r: 1.0,
        g: 0.0,
        b: 0.0,
        a: 1.0,
    };
    const BLUE: Color = Color {
        r: 0.0,
        g: 0.0,
        b: 1.0,
        a: 1.0,
    };

    fn paint(cmds: Vec<PaintCmd>) -> Frame {
        let mut frame = Frame::default();
        frame.clear();
        collect(
            &PaintList {
                cmds,
                viewport: (400.0, 240.0),
                scale: 1.0,
            },
            TOP,
            1024,
            &mut frame,
        );
        frame
    }

    fn rect(rect: Rect, fill: Fill) -> RectPaint {
        RectPaint {
            rect,
            radii: Radii::ZERO,
            fill: Some(fill),
            border_widths: [0.0; 4],
            border_colors: [RED; 4],
            border_styles: Default::default(),
            transform: Affine::translate(10.0, 20.0),
        }
    }

    #[test]
    fn a_plain_rect_is_one_snapped_quad() {
        let frame = paint(vec![PaintCmd::Rect(rect(
            Rect::new(0.4, 0.0, 30.2, 10.0),
            Fill::Solid(RED),
        ))]);
        assert_eq!(frame.quads.len(), 1);
        let q = frame.quads[0];
        assert_eq!(
            (q.source, q.center, q.size, q.colors[0]),
            (
                Source::White,
                Vec2::new(25.5, 25.0),
                Vec2::new(31.0, 10.0),
                0xff00_00ff
            )
        );
        assert!(frame.masks.is_empty());
    }

    #[test]
    fn rounded_and_bordered_rects_draw_through_masks() {
        let mut r = rect(Rect::new(0.0, 0.0, 40.0, 20.0), Fill::Solid(BLUE));
        r.radii = Radii([4.0; 4]);
        r.border_widths = [2.0; 4];
        r.border_colors = [RED, RED, RED, BLUE];
        let frame = paint(vec![PaintCmd::Rect(r)]);
        let planes: Vec<_> = frame.masks.iter().map(|m| m.plane).collect();
        assert_eq!(
            planes,
            [Plane::Fill, Plane::Border(0b0111), Plane::Border(0b1000)]
        );
        assert_eq!(
            (
                frame.masks[0].size,
                frame.masks[0].rect,
                frame.masks[0].radii
            ),
            ((40, 20), [0.0, 0.0, 40.0, 20.0], [4.0; 4])
        );
        assert!(
            frame
                .quads
                .iter()
                .all(|q| q.center == Vec2::new(30.0, 30.0) && q.size == Vec2::new(40.0, 20.0))
        );
        assert_eq!(
            frame.quads.iter().map(|q| q.source).collect::<Vec<_>>(),
            [Source::Mask(0), Source::Mask(1), Source::Mask(2)]
        );
    }

    #[test]
    fn masks_are_cut_to_the_clip() {
        let mut r = rect(Rect::new(-100.0, 0.0, 600.0, 20.0), Fill::Solid(BLUE));
        r.radii = Radii([4.0; 4]);
        let frame = paint(vec![PaintCmd::Rect(r)]);
        assert_eq!(
            (frame.masks[0].size, frame.masks[0].rect),
            ((400, 20), [-90.0, 0.0, 510.0, 20.0])
        );
    }

    #[test]
    fn a_gradient_along_an_axis_is_cut_at_its_stops() {
        let stops: Arc<[GradientStop]> = vec![
            GradientStop {
                offset: 0.0,
                color: RED,
            },
            GradientStop {
                offset: 0.5,
                color: BLUE,
            },
            GradientStop {
                offset: 1.0,
                color: RED,
            },
        ]
        .into();
        let fill = Fill::Linear {
            start: (0.0, 0.0),
            end: (40.0, 0.0),
            stops,
            repeating: false,
        };
        let frame = paint(vec![PaintCmd::Rect(rect(
            Rect::new(0.0, 0.0, 40.0, 10.0),
            fill,
        ))]);
        assert_eq!(frame.quads.len(), 2);
        let [left, right] = [frame.quads[0], frame.quads[1]];
        assert_eq!(
            (left.center.x, left.size.x, right.center.x),
            (20.0, 20.0, 40.0)
        );
        assert_eq!(
            left.colors,
            [0xff00_00ff, 0xffff_0000, 0xff00_00ff, 0xffff_0000]
        );
        assert_eq!(right.colors[1], 0xff00_00ff);
    }

    #[test]
    fn gradient_corners_are_premultiplied_so_a_clear_stop_adds_no_colour() {
        let clear = Color {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.0,
        };
        let stops: Arc<[GradientStop]> = vec![
            GradientStop {
                offset: 0.0,
                color: clear,
            },
            GradientStop {
                offset: 1.0,
                color: RED,
            },
        ]
        .into();
        let fill = Fill::Linear {
            start: (0.0, 0.0),
            end: (40.0, 0.0),
            stops,
            repeating: false,
        };
        let frame = paint(vec![
            PaintCmd::PushOpacity(0.4),
            PaintCmd::Rect(rect(Rect::new(0.0, 0.0, 40.0, 10.0), fill)),
            PaintCmd::PopOpacity,
        ]);
        let q = frame.quads[0];
        assert_eq!(
            (q.blend, q.colors),
            (Blend::Premultiplied, [0, 0x6600_0066, 0, 0x6600_0066])
        );
    }

    fn close(a: [f32; 4], b: [f32; 4]) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-4)
    }

    fn at(fill: &Fill, p: (f32, f32)) -> [f32; 4] {
        let mut colors = Vec::new();
        stop_colors(fill, &mut colors);
        gradient(fill, &colors, p)
    }

    fn edges(fill: &Fill, lo: [f32; 2], hi: [f32; 2]) -> (Vec<f32>, Vec<f32>) {
        let (mut xs, mut ys) = (vec![-1.0], vec![-1.0]);
        cells(fill, lo, hi, |v, _| v, [&mut xs, &mut ys]);
        (xs, ys)
    }

    #[test]
    fn radial_conic_and_repeating_gradients_sample_like_ui_wgsl() {
        let stops: Arc<[GradientStop]> = vec![
            GradientStop {
                offset: 0.0,
                color: RED,
            },
            GradientStop {
                offset: 1.0,
                color: BLUE,
            },
        ]
        .into();
        let (red, blue, half) = (
            [1.0, 0.0, 0.0, 1.0],
            [0.0, 0.0, 1.0, 1.0],
            [0.5, 0.0, 0.5, 1.0],
        );
        let radial = Fill::Radial {
            center: (10.0, 10.0),
            radius: (10.0, 5.0),
            stops: Arc::clone(&stops),
            repeating: false,
        };
        assert!(close(at(&radial, (10.0, 10.0)), red));
        assert!(
            close(at(&radial, (20.0, 10.0)), blue),
            "the radius is per axis"
        );
        assert!(close(at(&radial, (10.0, 12.5)), half));
        let conic = |angle| Fill::Conic {
            center: (0.0, 0.0),
            angle,
            stops: Arc::clone(&stops),
            repeating: false,
        };
        assert!(close(at(&conic(0.0), (0.0, -1.0)), red));
        assert!(close(at(&conic(0.0), (0.0, 1.0)), half));
        assert!(close(
            at(&conic(std::f32::consts::FRAC_PI_2), (1.0, 0.0)),
            red
        ));
        assert!(close(
            at(&conic(2.5 * std::f32::consts::TAU), (0.0, 1.0)),
            red
        ));
        assert!(close(
            at(&conic(2.5 * std::f32::consts::TAU), (0.0, -1.0)),
            half
        ));
        assert!(close(
            at(&conic(-1.5 * std::f32::consts::TAU), (0.0, 1.0)),
            red
        ));
        let linear = |repeating| Fill::Linear {
            start: (0.0, 0.0),
            end: (10.0, 0.0),
            stops: Arc::clone(&stops),
            repeating,
        };
        assert!(close(at(&linear(true), (15.0, 0.0)), half));
        assert!(close(at(&linear(false), (15.0, 0.0)), blue));
        let (xs, ys) = edges(&linear(true), [0.0, 0.0], [40.0, 10.0]);
        assert_eq!(
            (xs.len(), ys),
            (4, vec![0.0, 10.0]),
            "a repeating gradient is not cut at its stops"
        );
        let (xs, ys) = edges(&radial, [0.0, 0.0], [40.0, 10.0]);
        assert_eq!((xs.len(), ys.len()), (4, 2));
        let vertical = Fill::Linear {
            start: (0.0, 0.0),
            end: (0.0, 10.0),
            stops: Arc::clone(&stops),
            repeating: false,
        };
        assert_eq!(
            edges(&vertical, [0.0, -5.0], [40.0, 20.0]),
            (vec![0.0, 40.0], vec![-5.0, 0.0, 10.0, 20.0]),
            "cut at the stops along its axis"
        );
    }

    #[test]
    fn painting_again_reuses_the_frame_buffers() {
        let stops: Arc<[GradientStop]> = vec![
            GradientStop {
                offset: 0.0,
                color: RED,
            },
            GradientStop {
                offset: 0.5,
                color: BLUE,
            },
            GradientStop {
                offset: 1.0,
                color: RED,
            },
        ]
        .into();
        let fill = Fill::Linear {
            start: (0.0, 0.0),
            end: (40.0, 0.0),
            stops,
            repeating: false,
        };
        let list = PaintList {
            cmds: vec![
                PaintCmd::PushOpacity(0.5),
                PaintCmd::PushClip {
                    rect: Rect::new(0.0, 0.0, 300.0, 200.0),
                    radii: Radii::ZERO,
                    transform: Affine::IDENTITY,
                },
                PaintCmd::Rect(rect(Rect::new(0.0, 0.0, 40.0, 10.0), fill)),
                PaintCmd::PopClip,
                PaintCmd::PopOpacity,
            ],
            viewport: (400.0, 240.0),
            scale: 1.0,
        };
        let mut frame = Frame::default();
        collect(&list, TOP, 1024, &mut frame);
        let buffers = |f: &Frame| {
            let s = &f.scratch;
            [
                s.clips.as_ptr() as usize,
                s.opacities.as_ptr() as usize,
                s.columns.as_ptr() as usize,
                s.rows.as_ptr() as usize,
                s.stop_colors.as_ptr() as usize,
            ]
        };
        let first = (buffers(&frame), frame.quads.clone());
        assert!(frame.scratch.columns.capacity() > 0 && frame.scratch.clips.capacity() > 0);
        frame.clear();
        collect(&list, TOP, 1024, &mut frame);
        assert_eq!((buffers(&frame), frame.quads.clone()), first);
    }

    #[test]
    fn a_transform_past_the_last_view_is_not_drawn() {
        let mut frame = Frame::default();
        frame.views.resize(1 << 16, [[2.0; 4]; 4]);
        let turned = RectPaint {
            transform: Affine([0.0, 1.0, -1.0, 0.0, 10.0, 20.0]),
            ..rect(Rect::new(0.0, 0.0, 40.0, 10.0), Fill::Solid(RED))
        };
        collect(
            &PaintList {
                cmds: vec![PaintCmd::Rect(turned)],
                viewport: (400.0, 240.0),
                scale: 1.0,
            },
            TOP,
            1024,
            &mut frame,
        );
        assert!(frame.quads.is_empty());
        assert_eq!(frame.views.len(), 1 << 16);
    }

    #[test]
    fn premultiply_scales_the_colour_by_its_alpha() {
        assert_eq!(premultiply(0x80ff_8040), 0x8080_4020);
        assert_eq!(premultiply(0xff12_3456), 0xff12_3456);
        assert_eq!(premultiply(0x00ff_ffff), 0);
    }

    #[test]
    fn glyphs_clips_and_opacity_follow_the_list() {
        let quad = GlyphQuad {
            page: 1,
            x0: 2.0,
            y0: 3.0,
            x1: 10.0,
            y1: 15.0,
            u0: 0.0,
            v0: 0.0,
            u1: 0.25,
            v1: 0.5,
            run: 0,
            tag: 0,
        };
        let glyphs = |x| {
            PaintCmd::Glyphs(GlyphPaint {
                quads: vec![GlyphQuad {
                    x0: x,
                    x1: x + 8.0,
                    ..quad
                }],
                color: RED,
                transform: Affine::translate(100.0, 0.0),
            })
        };
        let frame = paint(vec![
            PaintCmd::PushOpacity(0.5),
            PaintCmd::PushClip {
                rect: Rect::new(0.0, 0.0, 50.0, 50.0),
                radii: Radii::ZERO,
                transform: Affine::translate(100.0, 0.0),
            },
            glyphs(2.0),
            glyphs(60.0),
            PaintCmd::PopClip,
            PaintCmd::PopOpacity,
            glyphs(60.0),
        ]);
        assert_eq!(frame.quads.len(), 2, "the second glyph is outside the clip");
        let (clipped, free) = (frame.quads[0], frame.quads[1]);
        assert_eq!(
            (
                clipped.source,
                clipped.center,
                clipped.uv,
                clipped.colors[0] >> 24
            ),
            (
                Source::Glyphs(1),
                Vec2::new(106.0, 9.0),
                [0.0, 0.0, 0.25, 0.5],
                128
            )
        );
        assert_eq!(
            (clipped.scissor, free.scissor, free.colors[0] >> 24),
            (Some([100, 0, 150, 50]), None, 255)
        );
    }

    #[test]
    fn transformed_commands_draw_through_a_view() {
        let mut r = rect(Rect::new(0.0, 0.0, 10.0, 10.0), Fill::Solid(RED));
        r.transform = Affine([0.0, 1.0, -1.0, 0.0, 50.0, 60.0]);
        let frame = paint(vec![PaintCmd::Rect(r)]);
        let q = frame.quads[0];
        assert_eq!((q.center, q.view), (Vec2::new(5.0, 5.0), 1));
        assert_eq!(frame.views[1][0], [0.0, -1.0, 0.0, 50.0]);
    }

    #[test]
    fn shadows_reach_three_sigma_past_their_shape() {
        let shadow = ShadowPaint {
            rect: Rect::new(10.0, 10.0, 20.0, 10.0),
            radii: Radii::ZERO,
            offset: (2.0, 0.0),
            blur: 4.0,
            spread: 1.0,
            color: RED,
            inset: false,
            transform: Affine::IDENTITY,
        };
        let frame = paint(vec![PaintCmd::Shadow(shadow)]);
        let m = frame.masks[0];
        assert_eq!((m.size, m.rect), ((34, 24), [5.0, 7.0, 25.0, 17.0]));
        assert_eq!(
            m.plane,
            Plane::Shadow {
                shape: [6.0, 6.0, 28.0, 18.0],
                radii: [0.0; 4],
                sigma: 2.0,
                inset: false
            }
        );
    }
}
