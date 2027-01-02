//! Moves glyphs onto a page no larger than they need.

use std::cmp::Reverse;

use super::*;

const PAGE_WIDTH: usize = 1024;

impl CompiledFontCatalog {
    /// The same face with its own glyphs on one page, for a [`Self::subset`] that uses little of
    /// its pages. A face whose glyphs don't fit on one page stays as it is.
    pub fn repacked(mut self) -> Self {
        let mut glyphs = self.glyphs.to_vec();
        let size = |glyph: &GlyphMetrics| {
            let [left, top, right, bottom] = glyph.uv.map(usize::from);
            [right - left, bottom - top]
        };
        // Rows of equally high glyphs, one clear texel apart.
        glyphs.sort_by_key(|glyph| Reverse(size(glyph)[1]));
        let mut texels = Vec::new();
        let (mut x, mut y, mut next_row) = (0, 0, 0);
        for glyph in &mut glyphs {
            let [width, height] = size(glyph);
            if x + width > PAGE_WIDTH {
                (x, y) = (0, next_row);
            }
            if width > PAGE_WIDTH || y + height > MAX_FONT_PAGE_SIDE as usize {
                return self;
            }
            next_row = next_row.max(y + height + 1);
            texels.resize(next_row * PAGE_WIDTH, [0; 4]);
            let page = &self.pages[usize::from(glyph.page)];
            let [left, top] = [glyph.uv[0], glyph.uv[1]].map(usize::from);
            for row in 0..height {
                let source = (top + row) * page.width as usize + left;
                let target = &mut texels[(y + row) * PAGE_WIDTH + x..][..width];
                for (column, texel) in target.iter_mut().enumerate() {
                    *texel = page.pixels.texel(source + column).unwrap_or_default();
                }
            }
            glyph.page = 0;
            glyph.uv = [x, y, x + width, y + height].map(|side| side as u16);
            x += width + 1;
        }
        let Some(source) = self.pages.first() else {
            return self;
        };
        texels.resize(texels.len().max(PAGE_WIDTH), [0; 4]);
        let rgba8 = texels.as_flattened();
        let page = FontTexturePage {
            pixels_sha256: Sha256::digest(rgba8).into(),
            width: PAGE_WIDTH as u32,
            height: (texels.len() / PAGE_WIDTH) as u32,
            pixels: FontPixels::Rgba8(rgba8.into()),
            ..source.clone()
        };
        let mut hash = Sha256::new();
        hash.update(self.identity.carrier_sha256);
        hash.update(b"repacked");
        self.identity.carrier_sha256 = hash.finalize().into();
        glyphs.sort_by_key(|glyph| glyph.codepoint);
        self.glyphs = glyphs.into();
        self.pages = [page].into();
        self.with_coverage_pages()
    }
}
