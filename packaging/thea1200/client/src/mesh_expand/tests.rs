use super::*;
use glam::Vec3;
use meshing::{Face, PackedQuad};

#[test]
fn cube_expansion_preserves_outward_winding_and_lighting() {
    let assets = RuntimeAssets::diagnostic();
    let atlas = TextureAtlasPlan::from_assets(&assets, 256);
    let biome = PackedBiomeRecord::fallback();
    let tints = assets.biome_assets().resolve_live(&[]).unwrap();

    let normals = [
        Vec3::NEG_X,
        Vec3::X,
        Vec3::NEG_Y,
        Vec3::Y,
        Vec3::NEG_Z,
        Vec3::Z,
    ];
    for (face, expected_normal) in Face::ALL.into_iter().zip(normals) {
        let quad = PackedQuad::new([2, 3, 4], face, 3, 2, 0);
        let mesh = ChunkMesh::from_streams(
            vec![quad],
            vec![],
            vec![],
            vec![],
            vec![],
            vec![],
            Default::default(),
        );
        let expanded = expand_chunk_mesh(
            SubChunkKey::new(0, 0, 0, 0),
            &mesh,
            &assets,
            &atlas,
            &biome,
            &tints,
        );
        assert_eq!(expanded.vertices.len(), 4);
        assert_eq!(expanded.spans.len(), 1);
        let p: [Vec3; 4] = std::array::from_fn(|i| {
            Vec3::from_array(expanded.vertices[i].position.map(|c| f32::from(c) / 256.0))
        });
        let cross = (p[1] - p[0]).cross(p[2] - p[0]);
        assert!(
            (cross - expected_normal * 6.0).length() < 1e-3,
            "face {face:?}: got {cross:?}, expected {:?}",
            expected_normal * 6.0
        );
        assert_eq!(
            expanded.vertices[0].light_shade[0],
            meshing::FULL_BRIGHT_BLOCK_LIGHT
        );
        assert_eq!(
            expanded.vertices[0].light_shade[1],
            meshing::FULL_BRIGHT_SKY_LIGHT
        );
    }
}
