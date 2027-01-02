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
        let Vertices::Cubes(vertices) = &expanded.vertices else {
            panic!("integral cube corners should stay compact");
        };
        assert_eq!(vertices.len(), 4);
        assert_eq!(expanded.upload_data().1.len(), 64);
        assert_eq!(expanded.spans.len(), 1);
        let p: [Vec3; 4] =
            std::array::from_fn(|i| Vec3::from_array(vertices[i].position.map(f32::from)));
        let cross = (p[1] - p[0]).cross(p[2] - p[0]);
        assert!(
            (cross - expected_normal * 6.0).length() < 1e-3,
            "face {face:?}: got {cross:?}, expected {:?}",
            expected_normal * 6.0
        );
        let facing = expanded.spans[0]
            .facing
            .expect("the GPU leaves out its back");
        let middle = (p[0] + p[2]) / 2.0;
        assert!(facing.seen_from(middle + expected_normal * 0.01));
        assert!(!facing.seen_from(middle));
        assert!(!facing.seen_from(middle - expected_normal * 0.01));
        assert_eq!(vertices[0].light_shade[0], meshing::FULL_BRIGHT_BLOCK_LIGHT);
        assert_eq!(vertices[0].light_shade[1], meshing::FULL_BRIGHT_SKY_LIGHT);
    }
}

#[test]
fn cube_corners_retain_tile_boundaries_when_mixed_with_models() {
    let v = CubeVertex {
        position: [16, 0, 15],
        padding: 0,
        layer: 513,
        uv: [16, 3],
        tint: [7, 91, 214, 47],
        light_shade: [9, 15, 128, 1],
    };
    let mixed = TerrainVertex::from(v);
    assert_eq!(mixed.position, [4096, 0, 3840]);
    assert_eq!(mixed.uv, [16., 3.]);
    assert_eq!(
        (mixed.layer, mixed.tint, mixed.light_shade),
        (v.layer, v.tint, v.light_shade)
    );
}

#[test]
fn single_bucket_retains_its_allocation_and_mixed_passes_stay_ordered() {
    let cube = CubeVertex::default();
    let mut builder = SpanBuilder::default();
    builder.push_quad(RenderPass::Solid, 1, [cube; 4]);
    let ptr = builder.buckets.values().next().unwrap().vertices.as_ptr();
    let (vertices, _) = builder.finish();
    assert_eq!(vertices.as_ptr(), ptr);

    let mut builder = SpanBuilder::default();
    builder.push_quad(RenderPass::Blend, 2, [cube; 4]);
    builder.push_quad(RenderPass::Solid, 1, [cube; 4]);
    builder.push_quad(RenderPass::Solid, 1, [cube; 4]);
    let (vertices, spans) = builder.finish();
    assert_eq!(vertices.len(), 12);
    assert_eq!(
        spans,
        [
            DrawSpan {
                pass: RenderPass::Solid,
                shard: 1,
                facing: None,
                first_quad: 0,
                quad_count: 2
            },
            DrawSpan {
                pass: RenderPass::Blend,
                shard: 2,
                facing: None,
                first_quad: 2,
                quad_count: 1
            },
        ]
    );
}

/// A quad whose corners lie at `corners`, in blocks.
fn quad(corners: [[u8; 3]; 4]) -> [CubeVertex; 4] {
    corners.map(|position| CubeVertex {
        position,
        ..Default::default()
    })
}

#[test]
fn quads_are_kept_apart_by_the_way_they_face() {
    let up = |y| [[0, y, 0], [0, y, 1], [1, y, 1], [1, y, 0]];
    let mut down = up(5);
    down.reverse();
    let mut builder = SpanBuilder::default();
    for corners in [up(9), down, up(3)] {
        builder.push_quad(RenderPass::Solid, 0, quad(corners));
    }
    let (_, spans) = builder.finish();
    let seen = |y: f32| {
        let eye = Vec3::new(40.0, y, 0.0);
        let seen = |span: &&DrawSpan| span.facing.unwrap().seen_from(eye);
        spans
            .iter()
            .filter(seen)
            .map(|span| span.quad_count)
            .sum::<u32>()
    };
    // An eye between both tops sees one of them, and gets both.
    assert_eq!([2.0, 4.0, 6.0].map(seen), [1, 3, 2]);
}

#[test]
fn what_shows_both_sides_or_lies_askew_has_no_facing() {
    let flat = [[0, 0, 0], [0, 0, 1], [1, 0, 1], [1, 0, 0]];
    let askew = [[0, 0, 0], [0, 0, 1], [1, 1, 1], [1, 1, 0]];
    let bent = [[0, 0, 0], [0, 0, 1], [1, 0, 1], [1, 1, 0]];
    let twisted = [[0, 0, 0], [0, 0, 1], [1, 0, 0], [1, 0, 1]];
    let facing = |pass, corners| {
        let mut builder = SpanBuilder::default();
        builder.push_quad(pass, 0, quad(corners));
        builder.finish().1[0].facing
    };
    assert!(facing(RenderPass::Cutout, flat).is_some());
    for pass in [RenderPass::CutoutTwoSided, RenderPass::Blend] {
        assert_eq!(facing(pass, flat), None);
    }
    for corners in [askew, bent, twisted] {
        assert_eq!(facing(RenderPass::Solid, corners), None);
    }
}
