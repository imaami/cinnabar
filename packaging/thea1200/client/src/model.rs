//! Models of objects together with their pictures.

use assets::{ActorTexture, IconSprite};
use render_model::dropped_item::{DroppedItemModel, ItemMeshVertex};
use render_model::{ActorRigVertex, DroppedItemCube, DroppedItemSprite, OPAQUE_WHITE};
use std::sync::Arc;

/// RGBA pixels from the top left.
#[derive(Clone, Copy, Debug)]
pub struct Picture<'a> {
    pub width: u32,
    pub height: u32,
    pub rgba8: &'a [u8],
}

impl<'a> From<&'a IconSprite> for Picture<'a> {
    fn from(sprite: &'a IconSprite) -> Self {
        Self {
            width: sprite.width.into(),
            height: sprite.height.into(),
            rgba8: &sprite.rgba8,
        }
    }
}

impl<'a> From<&'a ActorTexture> for Picture<'a> {
    fn from(texture: &'a ActorTexture) -> Self {
        Self {
            width: texture.width.into(),
            height: texture.height.into(),
            rgba8: &texture.rgba8,
        }
    }
}

impl<'a> From<&'a DroppedItemSprite> for Picture<'a> {
    fn from(sprite: &'a DroppedItemSprite) -> Self {
        Self {
            width: sprite.width,
            height: sprite.height,
            rgba8: &sprite.rgba8,
        }
    }
}

/// Triangles and the pictures on them, each in a square of one common size.
#[derive(Debug, PartialEq)]
pub struct Model {
    pub vertices: Vec<ItemMeshVertex>,
    pub picture_side: u32,
    /// RGBA pixels, one square after the other.
    pub pictures: Vec<u8>,
    /// Whether nobody can see the rear of a face.
    pub closed: bool,
}

impl Model {
    /// `None` for a model without faces or with a broken picture.
    pub fn of_item(model: &DroppedItemModel) -> Option<Self> {
        let pictures: Vec<Picture<'_>> = match model {
            DroppedItemModel::Vacant => return None,
            DroppedItemModel::Sprite(sprite) | DroppedItemModel::NativeSprite(sprite) => {
                vec![sprite.into()]
            }
            DroppedItemModel::Cube(DroppedItemCube { tile, faces, .. }) => faces
                .iter()
                .map(|face| Picture {
                    width: *tile,
                    height: *tile,
                    rgba8: face,
                })
                .collect(),
            DroppedItemModel::Block(block) => block
                .materials
                .iter()
                .map(|(sprite, _)| sprite.into())
                .collect(),
        };
        let (picture_side, pictures) = squares(&pictures)?;
        Some(Self {
            vertices: model
                .mesh(picture_side, 0)
                .filter(|mesh| !mesh.is_empty())?,
            picture_side,
            pictures,
            closed: model.can_cull_back_faces(),
        })
    }

    /// A shape whose faces all show parts of one picture.
    pub fn of_shape(vertices: &[ActorRigVertex], picture: Picture<'_>) -> Option<Self> {
        let (picture_side, pictures) = squares(&[picture])?;
        let covered = [picture.width, picture.height].map(|size| size as f32 / picture_side as f32);
        let vertices: Vec<_> = vertices
            .iter()
            .map(|vertex| ItemMeshVertex {
                position: vertex.position,
                uv: [vertex.uv[0] * covered[0], vertex.uv[1] * covered[1]],
                normal: vertex.normal,
                layer: 0,
                color: OPAQUE_WHITE,
                glint_scale: [0.0; 2],
            })
            .collect();
        (!vertices.is_empty()).then_some(Self {
            vertices,
            picture_side,
            pictures,
            closed: false,
        })
    }

    /// A picture that fills `[left, bottom, right, top]` and faces +Z.
    pub fn card(picture: Picture<'_>, [left, bottom, right, top]: [f32; 4]) -> Option<Self> {
        let corner = |position: [f32; 2], uv| ActorRigVertex {
            position: [position[0], position[1], 0.0],
            normal: [0.0, 0.0, 1.0],
            uv,
            ..Default::default()
        };
        let low_left = corner([left, bottom], [0.0, 1.0]);
        let low_right = corner([right, bottom], [1.0, 1.0]);
        let high_right = corner([right, top], [1.0, 0.0]);
        let high_left = corner([left, top], [0.0, 0.0]);
        let quad = [
            low_left, low_right, high_right, low_left, high_right, high_left,
        ];
        Self::of_shape(&quad, picture)
    }

    /// A cube of one block in a single color.
    pub fn plain(color: [u8; 4]) -> Self {
        let white: Arc<[u8]> = Arc::from([255; 4]);
        Self::of_item(&DroppedItemModel::Cube(DroppedItemCube {
            tile: 1,
            faces: std::array::from_fn(|_| Arc::clone(&white)),
            tints: [u32::from_le_bytes(color); 6],
        }))
        .expect("six white pixels are a cube")
    }
}

/// Copies `pictures` to the top left of squares that are as large as the largest needs.
fn squares(pictures: &[Picture<'_>]) -> Option<(u32, Vec<u8>)> {
    let side = pictures
        .iter()
        .flat_map(|picture| [picture.width, picture.height])
        .max()? as usize;
    let mut pixels = vec![0; side * side * 4 * pictures.len()];
    for (square, picture) in pixels
        .chunks_exact_mut((side * side * 4).max(1))
        .zip(pictures)
    {
        let [width, height] = [picture.width, picture.height].map(|size| size as usize);
        if width == 0 || height == 0 || picture.rgba8.len() != width * height * 4 {
            return None;
        }
        for (to, from) in square
            .chunks_exact_mut(side * 4)
            .zip(picture.rgba8.chunks_exact(width * 4))
        {
            to[..from.len()].copy_from_slice(from);
        }
    }
    (side > 0).then_some((side as u32, pixels))
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: [u8; 4] = [255, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];

    fn sprite(width: u32, height: u32, color: [u8; 4]) -> DroppedItemSprite {
        DroppedItemSprite {
            width,
            height,
            rgba8: color.repeat((width * height) as usize).into(),
        }
    }

    /// The color that `vertex` shows, sampled just inside its face.
    fn color_at(model: &Model, vertex: &ItemMeshVertex) -> [u8; 4] {
        let side = model.picture_side as usize;
        let [x, y] = vertex
            .uv
            .map(|axis| ((axis * side as f32 - 0.5).max(0.0) as usize).min(side - 1));
        let start = ((vertex.layer as usize * side + y) * side + x) * 4;
        model.pictures[start..start + 4].try_into().unwrap()
    }

    #[test]
    fn a_picture_that_is_not_square_covers_its_face() {
        let picture = sprite(4, 2, RED);
        let model = Model::card((&picture).into(), [0.0, 0.0, 1.0, 1.0]).unwrap();
        assert_eq!(model.picture_side, 4);
        assert_eq!(model.pictures.len(), 4 * 4 * 4);
        let uvs = model.vertices.iter().map(|vertex| vertex.uv);
        assert_eq!(
            uvs.fold([0.0_f32; 2], |most, uv| [
                most[0].max(uv[0]),
                most[1].max(uv[1])
            ]),
            [1.0, 0.5]
        );
        for vertex in &model.vertices {
            assert_eq!(color_at(&model, vertex), RED);
        }
    }

    #[test]
    fn pictures_of_different_sizes_keep_their_own_faces() {
        let quad = |material: u32, z: i16| assets::ModelQuad {
            positions: [[0, 0, z], [256, 0, z], [256, 256, z], [0, 256, z]],
            uvs: [[0, 4096], [4096, 4096], [4096, 0], [0, 0]],
            material,
            flags: 6,
        };
        let model = Model::of_item(&DroppedItemModel::Block(render_model::DroppedItemBlock {
            materials: Arc::from([
                (sprite(2, 2, RED), OPAQUE_WHITE),
                (sprite(8, 8, BLUE), OPAQUE_WHITE),
            ]),
            quads: Arc::from([quad(0, 0), quad(1, 256)]),
            rotation: 0,
        }))
        .unwrap();
        assert_eq!(model.picture_side, 8);
        for vertex in &model.vertices {
            let color = if vertex.position[2] < 0.0 { RED } else { BLUE };
            assert_eq!(color_at(&model, vertex), color);
        }
    }

    #[test]
    fn a_broken_picture_gives_no_model() {
        let picture = Picture {
            width: 2,
            height: 2,
            rgba8: &[255; 4],
        };
        assert_eq!(Model::card(picture, [0.0, 0.0, 1.0, 1.0]), None);
        assert_eq!(Model::of_item(&DroppedItemModel::Vacant), None);
    }
}
