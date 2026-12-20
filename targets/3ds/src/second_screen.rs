use ember_core::ember_gfx::{HudQuad, TextureId};

#[derive(Debug, PartialEq)]
pub struct Shown {
    clear: u32,
    quads: Vec<HudQuad>,
    revisions: Vec<u64>,
}

impl Shown {
    pub fn new(clear: u32, quads: &[HudQuad], revision: impl Fn(TextureId) -> u64) -> Shown {
        Shown {
            clear,
            quads: quads.to_vec(),
            revisions: quads.iter().map(|q| revision(q.texture)).collect(),
        }
    }

    pub fn shows(
        &self,
        clear: u32,
        quads: &[HudQuad],
        revision: impl Fn(TextureId) -> u64,
    ) -> bool {
        self.clear == clear
            && self.quads == quads
            && self
                .quads
                .iter()
                .map(|q| revision(q.texture))
                .eq(self.revisions.iter().copied())
    }
}

#[cfg(test)]
mod tests {
    use ember_core::ember_gfx::Vec4;

    use super::*;

    const CLEAR: u32 = 0xff00_0000;

    fn quad(texture: u64) -> HudQuad {
        HudQuad {
            texture: TextureId(texture),
            rect: Vec4::new(1.0, 2.0, 30.0, 40.0),
            color: Vec4::ONE,
            ..Default::default()
        }
    }

    fn revisions(written: u64) -> impl Fn(TextureId) -> u64 {
        move |id| match id.0 {
            1 => 7,
            2 => written,
            _ => 0,
        }
    }

    #[test]
    fn the_touch_screen_shows_its_picture_until_its_colour_quads_or_their_textures_change() {
        let quads = [quad(1), quad(2)];
        let shown = Shown::new(CLEAR, &quads, revisions(3));
        assert!(shown.shows(CLEAR, &quads, revisions(3)));
        assert!(
            !shown.shows(0xff00_00ff, &quads, revisions(3)),
            "clear colour"
        );
        assert!(!shown.shows(CLEAR, &quads[..1], revisions(3)), "quads");
        assert!(
            !shown.shows(CLEAR, &[quad(1), quad(3)], revisions(3)),
            "another texture"
        );
        assert!(
            !shown.shows(CLEAR, &quads, revisions(4)),
            "a texture written or reloaded"
        );
        assert!(
            !shown.shows(CLEAR, &quads, revisions(0)),
            "a texture removed"
        );
    }

    #[test]
    fn textures_the_touch_screen_does_not_draw_do_not_redraw_it() {
        let quads = [quad(1)];
        let shown = Shown::new(CLEAR, &quads, revisions(3));
        assert!(shown.shows(CLEAR, &quads, revisions(4)));
    }
}
