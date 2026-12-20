use ember_quad2d::console;
use ember_quad2d::draw::Quad;
use ember_quad2d::texture::Layout;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vertex {
    pub x: f32,
    pub y: f32,
    pub u: f32,
    pub v: f32,
    pub color: [u8; 4],
}

pub fn vertices(quad: &Quad, layout: Layout) -> [Vertex; 4] {
    console::corners(quad, layout, |x, y, u, v, color: u32| Vertex {
        x,
        y,
        u,
        v,
        color: color.to_le_bytes(),
    })
}

#[cfg(test)]
mod tests {
    use ember_core::Vec2;
    use ember_quad2d::draw::{FULL_UV, Source, WHITE};

    use super::*;

    #[test]
    fn colours_are_red_first_in_memory() {
        let layout = Layout::for_image(8, 8, 8..=2048);
        let quad = Quad {
            colors: [0x80_30_20_10; 4],
            ..Quad::new(
                Source::White,
                Vec2::new(10.0, 10.0),
                Vec2::new(4.0, 4.0),
                0.0,
                FULL_UV,
                WHITE,
            )
        };
        assert_eq!(vertices(&quad, layout)[0].color, [0x10, 0x20, 0x30, 0x80]);
        assert_eq!(size_of::<Vertex>(), 20, "the shim's stride");
    }
}
