//! Pages of many small pictures, in one piece only where something keeps reading them.

use std::{
    borrow::Cow,
    sync::{Arc, OnceLock},
};

use sha2::{Digest, Sha256};

use super::{Pixels, UiTextureFormat, UiTexturePage, page_bytes};
use crate::ui::UiRenderRejectReason;

/// How far a page repeats the edges of a picture outward, for filters that read past them.
pub const UI_SPRITE_GUTTER: u32 = 1;

/// An RGBA picture and its place on a page, where nothing else may lie within its gutter.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UiPlacedSprite {
    pub origin: [u32; 2],
    pub size: [u32; 2],
    pub rgba8: assets::IconTexels,
}

/// RGBA texels borrowed from wherever they lie.
#[derive(Clone, Copy, Debug)]
pub struct UiTexels<'a> {
    pixels: &'a [u8],
    stride: usize,
    row_bytes: usize,
}

impl<'a> UiTexels<'a> {
    /// The texels of one row, which must be one of theirs.
    pub fn row(&self, y: usize) -> &'a [u8] {
        &self.pixels[y * self.stride..][..self.row_bytes]
    }
}

#[derive(Debug)]
pub(super) struct SpritePage {
    dimensions: [u32; 2],
    sprites: Box<[UiPlacedSprite]>,
    /// The page in one piece, once something borrowed it.
    whole: OnceLock<Box<[u8]>>,
}

impl PartialEq for SpritePage {
    fn eq(&self, other: &Self) -> bool {
        self.dimensions == other.dimensions && self.sprites == other.sprites
    }
}

impl Eq for SpritePage {}

impl SpritePage {
    pub(super) fn whole(&self) -> &[u8] {
        self.whole.get_or_init(|| self.compose())
    }

    /// The sprite that covers exactly `size` at `origin`.
    fn sprite(&self, origin: [u32; 2], size: [u32; 2]) -> Option<&UiPlacedSprite> {
        let mut sprites = self.sprites.iter();
        sprites.find(|sprite| sprite.origin == origin && sprite.size == size)
    }

    fn compose(&self) -> Box<[u8]> {
        let row_bytes = self.dimensions[0] as usize * 4;
        let mut page = vec![0; row_bytes * self.dimensions[1] as usize];
        for sprite in &self.sprites {
            let [left, top] = sprite.origin.map(|side| side - UI_SPRITE_GUTTER);
            let [width, height] = sprite.size;
            let edge =
                |padded: u32, side: u32| padded.saturating_sub(UI_SPRITE_GUTTER).min(side - 1);
            for y in 0..height + 2 * UI_SPRITE_GUTTER {
                let source = (edge(y, height) * width) as usize * 4;
                let target = (top + y) as usize * row_bytes + left as usize * 4;
                for x in 0..width + 2 * UI_SPRITE_GUTTER {
                    let from = source + edge(x, width) as usize * 4;
                    let to = target + x as usize * 4;
                    page[to..to + 4].copy_from_slice(&sprite.rgba8[from..from + 4]);
                }
            }
        }
        page.into()
    }
}

impl UiTexturePage {
    /// A transparent page with `sprites` on it, which it shares instead of copying them.
    pub fn sprites(
        dimensions: [u32; 2],
        sprites: Vec<UiPlacedSprite>,
    ) -> Result<Self, UiRenderRejectReason> {
        page_bytes(dimensions)?;
        let mut identity = Sha256::new();
        identity.update(b"sprite page");
        for side in dimensions {
            identity.update(side.to_le_bytes());
        }
        for sprite in &sprites {
            let fits = (0..2).all(|axis| {
                let end = sprite.origin[axis].checked_add(sprite.size[axis]);
                sprite.size[axis] > 0
                    && sprite.origin[axis] >= UI_SPRITE_GUTTER
                    && end.is_some_and(|end| end <= dimensions[axis] - UI_SPRITE_GUTTER)
            });
            if !fits || sprite.rgba8.len() != page_bytes(sprite.size)? {
                return Err(UiRenderRejectReason::InvalidTextureExtent);
            }
            for side in sprite.origin.into_iter().chain(sprite.size) {
                identity.update(side.to_le_bytes());
            }
            identity.update(&sprite.rgba8);
        }
        let mut pixels = sprites.iter().flat_map(|sprite| sprite.rgba8.iter());
        Ok(Self {
            dimensions,
            identity: identity.finalize().into(),
            format: UiTextureFormat::Rgba8,
            blank: pixels.all(|&byte| byte == 0),
            pixels: Pixels::Sprites(Arc::new(SpritePage {
                dimensions,
                sprites: sprites.into(),
                whole: OnceLock::new(),
            })),
            repeat_content: None,
            mips: Arc::from([]),
        })
    }

    /// The RGBA texels of `size` at `origin`, if the page has them. Those of one sprite come from
    /// the sprite itself, without putting its page together.
    pub fn texels(&self, origin: [u32; 2], size: [u32; 2]) -> Option<UiTexels<'_>> {
        let fits = (0..2).all(|axis| {
            let end = origin[axis].checked_add(size[axis]);
            size[axis] > 0 && end.is_some_and(|end| end <= self.dimensions[axis])
        });
        if !fits || self.format != UiTextureFormat::Rgba8 {
            return None;
        }
        let row_bytes = size[0] as usize * 4;
        if let Pixels::Sprites(page) = &self.pixels
            && let Some(sprite) = page.sprite(origin, size)
        {
            return Some(UiTexels {
                pixels: &sprite.rgba8,
                stride: row_bytes,
                row_bytes,
            });
        }
        let stride = self.dimensions[0] as usize * 4;
        Some(UiTexels {
            pixels: &self.pixels()[origin[1] as usize * stride + origin[0] as usize * 4..],
            stride,
            row_bytes,
        })
    }

    /// The source level for a renderer that needs it once. Unlike [`Self::pixels`], this keeps no
    /// page of sprites in one piece.
    pub fn pixels_once(&self) -> Cow<'_, [u8]> {
        match &self.pixels {
            Pixels::Sprites(page) => match page.whole.get() {
                Some(whole) => Cow::Borrowed(whole),
                None => Cow::Owned(page.compose().into()),
            },
            _ => Cow::Borrowed(self.pixels()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sprite(origin: [u32; 2], size: [u32; 2], first: u8) -> UiPlacedSprite {
        let texels = (0..size[0] * size[1]).flat_map(|index| [first + index as u8; 4]);
        UiPlacedSprite {
            origin,
            size,
            rgba8: texels.collect(),
        }
    }

    #[test]
    fn a_page_shows_its_sprites_with_their_edges_repeated() {
        let sprites = vec![sprite([1, 1], [2, 1], 10), sprite([5, 1], [1, 2], 20)];
        let page = UiTexturePage::sprites([7, 4], sprites).unwrap();
        let texels = page
            .pixels()
            .as_chunks::<4>()
            .0
            .iter()
            .map(|texel| texel[0]);
        #[rustfmt::skip]
        let expected = [
            10, 10, 11, 11, 20, 20, 20,
            10, 10, 11, 11, 20, 20, 20,
            10, 10, 11, 11, 21, 21, 21,
             0,  0,  0,  0, 21, 21, 21,
        ];
        assert_eq!(texels.collect::<Vec<_>>(), expected);
        assert_eq!(page.byte_len(), 7 * 4 * 4);
        assert!(!page.is_blank());
    }

    #[test]
    fn uploading_a_page_leaves_no_copy_of_it_behind() {
        let page = UiTexturePage::sprites([8, 8], vec![sprite([1, 1], [4, 4], 1)]).unwrap();
        let uploaded = page.pixels_once().into_owned();
        assert!(matches!(page.pixels_once(), Cow::Owned(_)));
        assert_eq!(page.pixels(), uploaded);
        assert!(matches!(page.pixels_once(), Cow::Borrowed(_)));
    }

    #[test]
    fn reading_a_sprite_leaves_its_page_in_pieces() {
        let sprites = vec![sprite([1, 1], [2, 2], 10), sprite([5, 2], [2, 1], 20)];
        let page = UiTexturePage::sprites([8, 8], sprites).unwrap();
        let rows = |page: &UiTexturePage, origin, size: [u32; 2]| {
            let texels = page.texels(origin, size).unwrap();
            let rows = (0..size[1] as usize).map(|y| texels.row(y).to_vec());
            rows.collect::<Vec<_>>()
        };
        let pieces = [([1, 1], [2, 2]), ([5, 2], [2, 1])];
        let read = pieces.map(|(origin, size)| rows(&page, origin, size));
        assert_eq!(
            read[0],
            [[[10; 4], [11; 4]], [[12; 4], [13; 4]]].map(|row| row.concat())
        );
        assert_eq!(read[1], [[[20; 4], [21; 4]].concat()]);
        assert!(matches!(page.pixels_once(), Cow::Owned(_)));

        // Anything else comes from the whole page, which shows the same.
        let whole = UiTexturePage::owned([8, 8], page.pixels_once().into()).unwrap();
        for (origin, size) in [pieces[0], pieces[1], ([0, 0], [4, 3]), ([2, 1], [6, 7])] {
            assert_eq!(rows(&page, origin, size), rows(&whole, origin, size));
        }
        for (origin, size) in [([7, 1], [2, 1]), ([1, 1], [0, 2]), ([u32::MAX, 1], [2, 2])] {
            assert!(page.texels(origin, size).is_none());
        }
    }

    #[test]
    fn pages_differ_where_their_sprites_do() {
        let page = |sprite| UiTexturePage::sprites([8, 8], vec![sprite]).unwrap();
        let plain = page(sprite([1, 1], [2, 2], 1));
        let same = page(sprite([1, 1], [2, 2], 1));
        let _ = same.pixels();
        assert_eq!((&plain, plain.identity()), (&same, same.identity()));
        for other in [
            sprite([2, 1], [2, 2], 1),
            sprite([1, 1], [1, 4], 1),
            sprite([1, 1], [2, 2], 2),
        ] {
            let other = page(other);
            assert_ne!(plain, other);
            assert_ne!(plain.identity(), other.identity());
        }
    }

    #[test]
    fn sprites_must_fit_with_their_gutter() {
        let refused = |sprite| UiTexturePage::sprites([8, 8], vec![sprite]).is_err();
        assert!(!refused(sprite([1, 1], [6, 6], 1)));
        assert!(refused(sprite([0, 1], [2, 2], 1)));
        assert!(refused(sprite([1, 2], [6, 6], 1)));
        assert!(refused(sprite([u32::MAX, 1], [2, 2], 1)));
        let mut short = sprite([1, 1], [2, 2], 1);
        short.size = [2, 3];
        assert!(refused(short));
    }
}
