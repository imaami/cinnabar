//! Reading single pictures out of an actor carrier.

use std::io::{self, Cursor, Read, Seek, SeekFrom};

use assets::{ActorTexture, RuntimeEntityAssets, encode_actor_catalog, read_actor_textures};
use sha2::{Digest, Sha256};

const PATHS: [&str; 3] = [
    "textures/entity/arrow.png",
    "textures/entity/bat.tga",
    "textures/entity/cat.png",
];
/// The bytes before the pixels of the first picture, and before those of each later one.
const HEADER: usize = 128;
const PICTURE_HEADER: usize = 40;

/// Three pictures of different sizes, the second much larger than the others.
fn pictures() -> [ActorTexture; 3] {
    [(1, [2, 1]), (2, [64, 64]), (3, [1, 3])].map(|(source, [width, height])| {
        let pixels = usize::from(width) * usize::from(height);
        let rgba8 = [source as u8, 7, 9, 255].repeat(pixels);
        ActorTexture {
            source,
            width,
            height,
            pixel_sha256: Sha256::digest(&rgba8).into(),
            rgba8: rgba8.into(),
        }
    })
}

/// The encoded carrier of [`pictures`] and the entities it belongs to.
fn carrier() -> (Vec<u8>, RuntimeEntityAssets) {
    let entities = super::entities_with_sources(&PATHS);
    let carrier = encode_actor_catalog(&entities, &pictures(), &[]).unwrap();
    (carrier, RuntimeEntityAssets::decode(&entities).unwrap())
}

/// Counts the bytes read, which skipping past them does not.
struct Counted {
    inner: Cursor<Vec<u8>>,
    read: usize,
}

impl Read for Counted {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.inner.read(buffer)?;
        self.read += read;
        Ok(read)
    }
}

impl Seek for Counted {
    fn seek(&mut self, target: SeekFrom) -> io::Result<u64> {
        self.inner.seek(target)
    }
}

#[test]
fn the_named_pictures_are_read_and_all_others_skipped() {
    let (carrier, entities) = carrier();
    let [arrow, bat, cat] = pictures();
    let mut counted = Counted {
        inner: Cursor::new(carrier),
        read: 0,
    };
    let wanted = [
        "textures/entity/cat",
        "textures/entity/dog",
        "textures/entity/arrow",
    ];
    let found = read_actor_textures(&mut counted, &entities, wanted).unwrap();
    let pixels = arrow.rgba8.len() + cat.rgba8.len();
    assert_eq!(found, [Some(cat), None, Some(arrow)]);
    assert_eq!(counted.read, HEADER + 3 * PICTURE_HEADER + pixels);
    assert!(bat.rgba8.len() > counted.read);
}

#[test]
fn a_damaged_cut_or_foreign_carrier_gives_no_picture() {
    let (good, entities) = carrier();
    let read = |carrier: &[u8], entities: &RuntimeEntityAssets| {
        read_actor_textures(&mut Cursor::new(carrier), entities, ["textures/entity/cat"])
    };
    let cat =
        HEADER + 3 * PICTURE_HEADER + pictures()[..2].iter().map(|p| p.rgba8.len()).sum::<usize>();
    assert!(read(&good, &entities).unwrap()[0].is_some());

    let mut damaged = good.clone();
    damaged[cat] ^= 1;
    assert!(read(&damaged, &entities).is_err());
    for length in [0, HEADER - 1, HEADER + 7, cat - 1, cat + 5] {
        assert!(read(&good[..length], &entities).is_err(), "{length} bytes");
    }
    // The format, its version, the source files, the entities and the materials.
    for field in [0, 8, 24, 56, 88] {
        let mut other = good.clone();
        other[field] ^= 1;
        assert!(read(&other, &entities).is_err(), "byte {field}");
    }
    let others = super::entities_with_sources(&PATHS[..2]);
    assert!(read(&good, &RuntimeEntityAssets::decode(&others).unwrap()).is_err());
}
