//! Single pictures out of an actor carrier, for clients too small to hold all of them.
use std::io::{Read, Seek, SeekFrom};

use sha2::{Digest, Sha256};

use super::{ActorTexture, Header, TextureHeader, invalid};
use crate::{AssetError, RuntimeEntityAssets};

/// Reads the pictures at `paths`, such as `textures/entity/arrows`, skipping all others. A path
/// the carrier has no picture for gives `None`.
///
/// The carrier must be compiled against exactly the carrier `entities` was decoded from. Its own
/// digest takes reading all of it, so each picture is checked against the picture's digest.
pub fn read_actor_textures<const N: usize>(
    carrier: &mut (impl Read + Seek),
    entities: &RuntimeEntityAssets,
    paths: [&str; N],
) -> Result<[Option<ActorTexture>; N], AssetError> {
    let header = Header::decode(&field(carrier)?)?;
    header.check_origin(entities)?;
    let mut found = [const { None }; N];
    for _ in 0..header.texture_count {
        if found.iter().all(Option::is_some) {
            break;
        }
        let texture = TextureHeader::decode(&field(carrier)?)?;
        let length = texture.pixel_length()?;
        let source = entities.sources().get(texture.source as usize);
        let path = source.and_then(|source| Some(source.path.rsplit_once('.')?.0));
        let Some(wanted) = paths.iter().position(|wanted| Some(*wanted) == path) else {
            let skipped = carrier.seek(SeekFrom::Current(length as i64));
            skipped.map_err(|_| truncated())?;
            continue;
        };
        let mut rgba8 = Vec::new();
        let read = carrier.take(length as u64).read_to_end(&mut rgba8);
        if read.ok() != Some(length) {
            return Err(truncated());
        }
        if Sha256::digest(&rgba8).as_slice() != texture.pixel_sha256 {
            return Err(invalid("actor picture does not match its digest"));
        }
        found[wanted] = Some(texture.with_pixels(rgba8.into()));
    }
    Ok(found)
}

fn field<const N: usize>(reader: &mut impl Read) -> Result<[u8; N], AssetError> {
    let mut bytes = [0; N];
    reader.read_exact(&mut bytes).map_err(|_| truncated())?;
    Ok(bytes)
}

fn truncated() -> AssetError {
    invalid("truncated actor carrier")
}
