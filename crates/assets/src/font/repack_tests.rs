//! Repacking keeps how a face looks and drops the texels none of its glyphs use.

use super::*;

/// Two 64-texel pages on which every texel differs from its neighbours.
fn pages() -> Vec<FontTexturePage> {
    (1..=2u8)
        .map(|seed| {
            let pixels: Vec<u8> = (0..64 * 64u32).map(|i| (i * 7) as u8 ^ seed).collect();
            FontTexturePage {
                source_path: format!("font/fixture-{seed}.png").into(),
                source_bytes: 1,
                source_sha256: [seed; 32],
                pixels_sha256: Sha256::digest(&pixels).into(),
                width: 64,
                height: 64,
                pixels: FontPixels::Coverage(pixels.into()),
            }
        })
        .collect()
}

fn catalog(glyphs: &[(char, u16, [u16; 4])]) -> CompiledFontCatalog {
    let glyphs: Vec<_> = glyphs
        .iter()
        .map(|&(codepoint, page, uv)| GlyphMetrics {
            codepoint,
            page,
            uv,
            bearing: [1, -5],
            advance_64: 320,
        })
        .collect();
    let bytes = encode_font_catalog([1; 32], &glyphs, &pages()).unwrap();
    CompiledFontCatalog::decode(&bytes, [1; 32]).unwrap()
}

fn texels(face: &CompiledFontCatalog, codepoint: char) -> Vec<Option<[u8; 4]>> {
    let glyph = face.glyph(codepoint).unwrap();
    let page = &face.pages()[usize::from(glyph.page)];
    let [left, top, right, bottom] = glyph.uv.map(usize::from);
    (top..bottom)
        .flat_map(|y| (left..right).map(move |x| (x, y)))
        .map(|(x, y)| page.pixels.texel(y * page.width as usize + x))
        .collect()
}

#[test]
fn a_repacked_subset_keeps_its_glyphs_on_one_smaller_page() {
    let face = catalog(&[
        ('a', 0, [3, 5, 9, 12]),
        ('b', 1, [40, 30, 51, 46]),
        ('ä', 1, [0, 0, 6, 10]),
        ('中', 0, [20, 20, 60, 60]),
    ]);
    let subset = face.subset(|codepoint| codepoint != '中');
    let repacked = subset.clone().repacked();

    assert_eq!(repacked.pages().len(), 1);
    assert!(repacked.pages()[0].height < 64);
    assert_ne!(repacked.identity(), subset.identity());
    assert!(repacked.glyph('中').is_none());
    for codepoint in ['a', 'b', 'ä'] {
        assert_eq!(texels(&repacked, codepoint), texels(&face, codepoint));
        let [old, new] = [&face, &repacked].map(|face| *face.glyph(codepoint).unwrap());
        assert_eq!((old.bearing, old.advance_64), (new.bearing, new.advance_64));
    }
    let places: Vec<_> = repacked.glyphs().iter().map(|glyph| glyph.uv).collect();
    for (index, a) in places.iter().enumerate() {
        for b in &places[index + 1..] {
            let apart = a[2] < b[0] || b[2] < a[0] || a[3] < b[1] || b[3] < a[1];
            assert!(apart, "{a:?} touches {b:?}");
        }
    }
}

#[test]
fn a_face_without_glyphs_still_has_a_page() {
    let repacked = catalog(&[('a', 0, [0, 0, 4, 4])])
        .subset(|_| false)
        .repacked();
    assert!(repacked.glyphs().is_empty());
    let page = &repacked.pages()[0];
    let texels = (page.width * page.height) as usize;
    assert!(texels > 0 && page.pixels.bytes().len() == texels);
}
