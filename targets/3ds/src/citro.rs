use ember_quad2d::draw::Quad;
use ember_quad2d::texture::Layout;

use crate::texture::st;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CitroQuad {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub angle: f32,
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub colors: [u32; 4],
}

impl CitroQuad {
    pub fn new(quad: &Quad, layout: Layout) -> Self {
        let [u0, v0, u1, v1] = quad.uv;
        let (left, top) = st(layout, u0, v0);
        let (right, bottom) = st(layout, u1, v1);
        let (h, top, bottom) = if top < bottom {
            (-quad.size.y, bottom, top)
        } else {
            (quad.size.y, top, bottom)
        };
        CitroQuad {
            x: quad.center.x,
            y: quad.center.y,
            w: quad.size.x,
            h,
            angle: quad.angle,
            left,
            top,
            right,
            bottom,
            colors: quad.colors,
        }
    }
}

#[cfg(test)]
mod tests {
    use ember_core::Vec2;
    use ember_quad2d::draw::{FULL_UV, Source, WHITE};

    use super::*;
    use crate::texture::layout;

    #[test]
    fn citro_quads_flip_v_through_the_geometry() {
        let layout = layout(30, 20);
        let quad = |size, uv| {
            CitroQuad::new(
                &Quad::new(
                    Source::Texture(1),
                    Vec2::new(5.0, 6.0),
                    size,
                    0.25,
                    uv,
                    WHITE,
                ),
                layout,
            )
        };
        let normal = quad(Vec2::new(8.0, 4.0), FULL_UV);
        let (right, bottom) = (30.0 / 32.0, 1.0 - 20.0 / 32.0);
        assert_eq!(
            normal,
            CitroQuad {
                x: 5.0,
                y: 6.0,
                w: 8.0,
                h: 4.0,
                angle: 0.25,
                left: 0.0,
                top: 1.0,
                right,
                bottom,
                colors: [0xffff_ffff; 4]
            }
        );
        let flipped = quad(Vec2::new(8.0, 4.0), [0.0, 1.0, 1.0, 0.0]);
        assert_eq!(
            (flipped.h, flipped.top, flipped.bottom),
            (-4.0, 1.0, bottom)
        );
        let mirrored = quad(Vec2::new(-8.0, -4.0), FULL_UV);
        assert_eq!((mirrored.w, mirrored.h, mirrored.top), (-8.0, -4.0, 1.0));
        let both = quad(Vec2::new(8.0, -4.0), [0.0, 1.0, 1.0, 0.0]);
        assert_eq!(
            (both.h, both.top),
            (4.0, 1.0),
            "a flipped v on a mirrored quad cancels out"
        );
    }
}
