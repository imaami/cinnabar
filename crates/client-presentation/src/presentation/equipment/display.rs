//! Composition of an item's display placement with the hand bone's pose.

use bevy::math::{Mat4, Vec3};
use render_model::RenderBoneTransform;
#[cfg(test)]
use render_model::equipment::{FirstPersonHand, FirstPersonShape};
use render_model::equipment::{ItemDisplay, eating_lead};

pub(crate) const LAYER_OFF_HAND: u8 = 2;
pub(super) const LAYER_HELMET: u8 = 3;
pub(super) const LAYER_CHESTPLATE: u8 = 4;
pub(super) const LAYER_LEGGINGS: u8 = 5;
pub(super) const LAYER_BOOTS: u8 = 6;

/// Camera-space placement of the first-person held item with the default combat visuals.
#[cfg(test)]
pub(super) fn first_person_display(shape: FirstPersonShape, hand: FirstPersonHand) -> ItemDisplay {
    render_model::equipment::first_person_display(shape, hand, render_api::DEFAULT_COMBAT_VISUALS)
}

/// Mirror the existing eating motion about the camera, keeping the sprite's own grip and scale.
pub(super) fn offhand_consume(
    mut bone: RenderBoneTransform,
    consume: Option<(f32, f32, f32)>,
) -> Option<RenderBoneTransform> {
    if let Some((elapsed, duration, aspect)) = consume.filter(|(_, duration, _)| *duration > 0.0) {
        let mirror = Mat4::from_scale(Vec3::new(-1.0, 1.0, 1.0));
        let lead = mirror * eating_lead(elapsed, duration, aspect) * mirror;
        let [x, y, z, scale] = bone.translation_scale;
        let position = lead.transform_point3(Vec3::new(x, y, z));
        bone.translation_scale = [position.x, position.y, position.z, scale];
        bone.rotation = (bevy::math::Quat::from_mat4(&lead)
            * bevy::math::Quat::from_array(bone.rotation))
        .to_array();
    }
    bone.is_finite().then_some(bone)
}

/// A camera-space item bone from `display`; `None` for a non-finite placement.
pub fn view_bone(display: ItemDisplay) -> Option<RenderBoneTransform> {
    let bone = RenderBoneTransform {
        rotation: display.rotation.to_array(),
        translation_scale: [
            display.translation.x,
            display.translation.y,
            display.translation.z,
            display.scale,
        ],
        axis_scale: [
            display.axis_scale.x,
            display.axis_scale.y,
            display.axis_scale.z,
            1.0,
        ],
    };
    bone.is_finite().then_some(bone)
}

#[cfg(test)]
mod tests {
    #[test]
    fn offhand_consume_moves_the_sprite_without_rescaling_it() {
        let idle = super::super::first_person::offhand_sprite_pose(false, [16, 16]).unwrap();
        assert_eq!(
            offhand_consume(idle, None).unwrap().translation_scale,
            idle.translation_scale
        );
        let raised = offhand_consume(idle, Some((10.0, 32.0, 1.5))).unwrap();
        assert_ne!(raised.rotation, idle.rotation);
        assert_ne!(&raised.translation_scale[..3], &idle.translation_scale[..3]);
        assert_eq!(raised.translation_scale[3], idle.translation_scale[3]);
    }

    use {
        super::*,
        bevy::math::Quat,
        render_model::equipment::{attach_to_bone, head_block_display},
    };

    #[test]
    fn worn_pumpkin_face_follows_the_front_of_the_posed_head() {
        // The sample's pumpkin face is the south tile (+Z on the carried cube).
        let face_normal = Vec3::Z;
        for head_rotation in [
            Quat::IDENTITY,
            Quat::from_rotation_y(0.8) * Quat::from_rotation_x(-0.4),
        ] {
            let head = RenderBoneTransform {
                rotation: head_rotation.to_array(),
                translation_scale: [0.3, 1.5, -0.2, 1.0],
                axis_scale: render_model::UNIT_AXIS_SCALE,
            };
            let worn = attach_to_bone(head, head_block_display()).unwrap();
            let worn_rotation = Quat::from_array(worn.rotation);
            assert!((worn_rotation * face_normal).abs_diff_eq(head_rotation * -Vec3::Z, 1e-6));
        }
    }
}
