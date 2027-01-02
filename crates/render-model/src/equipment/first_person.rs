//! Where the first-person view holds an item.

use std::f32::consts::{FRAC_PI_2, PI};

use assets::facts::pack::{FaceSlots, face_slots};
use assets::{ModelFamily, NetworkIdMode, RuntimeAssets, registry};
use glam::{Mat4, Vec3};
use render_api::CombatVisuals;

use super::{ItemDisplay, offset_first_person_lead, sprite_item_transform};

/// How the first-person pass lays out a held item.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FirstPersonShape {
    /// A flat sprite; `mirrored_art` items (rods on a stick) turn half a revolution.
    Sprite { mirrored_art: bool },
    /// A block's centred unit cube, with its optional default quarter turn.
    Block { quarter_turn: bool },
    /// A button panel with its item-space placement below the first-person hand.
    Button,
    /// A wall's centered mesh translated to its carried model origin.
    Wall,
}

impl FirstPersonShape {
    /// The layout of the block item `identifier`, which is drawn as `visual` of `world`. Only a
    /// block of the same name gives its family's own placement to the item.
    #[must_use]
    pub fn of_block(world: Option<&RuntimeAssets>, identifier: &str, visual: Option<u32>) -> Self {
        let family = visual
            .filter(|&visual| {
                registry::pinned_block_identity(visual).is_some_and(|(name, _)| name == identifier)
            })
            .and_then(registry::pinned_block_model_family);
        let stair_model = || {
            let (world, visual) = world.zip(visual)?;
            let model = world
                .resolve(NetworkIdMode::Sequential, visual)
                .model_template()?;
            let model = world.model_templates().get(model as usize)?;
            Some(model.flags & assets::MODEL_TEMPLATE_FLAG_STAIR != 0)
        };
        match family {
            Some(ModelFamily::Button) => Self::Button,
            Some(ModelFamily::Wall) => Self::Wall,
            _ => Self::Block {
                quarter_turn: face_slots(identifier) == Some(FaceSlots::Pumpkin)
                    || family == Some(ModelFamily::Stair)
                    || stair_model() == Some(true),
            },
        }
    }
}

/// The arm's state the first-person item follows, interpolated to the frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FirstPersonHand {
    /// 0..1 swing progress.
    pub swing: f32,
    /// 0..1 equip progress.
    pub equip: f32,
    /// Ticks into an eat or drink use and its duration, while one runs.
    pub consume: Option<(f32, f32)>,
    /// Viewport width over height; 1 adds no wide-screen eating offset.
    pub aspect: f32,
}

/// Camera-space placement of the first-person held item, from vanilla's first-person item
/// transforms: the swing offset (or the eat/drink raise), the equip dip, the swing turns and
/// the 0.4 hand scale, then the item's default transforms. Use poses are the same for every
/// `profile`, which selects lookup trig for ordinary legacy attacks.
#[must_use]
pub fn first_person_display(
    shape: FirstPersonShape,
    hand: FirstPersonHand,
    profile: CombatVisuals,
) -> ItemDisplay {
    let held = if profile == CombatVisuals::Legacy112
        && hand.consume.is_none()
        && hand.swing.is_finite()
        && hand.equip.is_finite()
    {
        crate::legacy_combat::legacy_item_swing(
            hand.swing,
            hand.equip,
            Mat4::from_rotation_y(render_api::BEDROCK_112.arm_base_yaw),
        )
    } else {
        let swing = hand.swing;
        let (sine, root_sine) = ((swing * PI).sin(), (swing.sqrt() * PI).sin());
        let lead = match hand.consume {
            Some((elapsed, duration)) if duration > 0.0 => {
                eating_lead(elapsed, duration, hand.aspect)
            }
            _ => Mat4::from_translation(Vec3::new(
                root_sine * -0.4,
                (swing.sqrt() * PI * 2.0).sin() * 0.2,
                sine * -0.2,
            )),
        };
        lead * Mat4::from_translation(Vec3::new(0.56, -0.52, -0.72))
            * Mat4::from_translation(Vec3::new(0.0, (1.0 - hand.equip) * -0.6, 0.0))
            * Mat4::from_rotation_y(45.0_f32.to_radians())
            * Mat4::from_rotation_y(((swing * swing * PI).sin() * -20.0).to_radians())
            * Mat4::from_rotation_z((root_sine * -20.0).to_radians())
            * Mat4::from_rotation_x((root_sine * -80.0).to_radians())
            * Mat4::from_scale(Vec3::splat(0.4))
    };
    ItemDisplay::from_matrix(match shape {
        FirstPersonShape::Sprite { mirrored_art } => {
            let turn = if mirrored_art {
                Mat4::from_rotation_y(PI)
            } else {
                Mat4::IDENTITY
            };
            // The 1.5 scale and tilt that seat vanilla's held-sprite mesh
            // (`held_sprite_vertices`) in the grip.
            held * turn * sprite_item_transform()
        }
        FirstPersonShape::Block { quarter_turn: true } => held * Mat4::from_rotation_y(-FRAC_PI_2),
        FirstPersonShape::Block {
            quarter_turn: false,
        } => held,
        FirstPersonShape::Button => held * Mat4::from_translation(Vec3::new(0.5, -0.5, 0.5 - 0.45)),
        FirstPersonShape::Wall => held * Mat4::from_translation(Vec3::splat(0.5)),
    })
}

/// Camera-space placement of a first-person item with render offsets, whose `table` follows the
/// swing and equip lead instead of the retail anchor and hand scale. An eat or drink use replaces
/// the swing with its own raise.
#[must_use]
pub fn first_person_offset_display(table: ItemDisplay, hand: FirstPersonHand) -> ItemDisplay {
    let lead = match hand.consume {
        Some((elapsed, duration)) if duration > 0.0 => {
            eating_lead(elapsed, duration, hand.aspect) * offset_first_person_lead(0.0, hand.equip)
        }
        _ => offset_first_person_lead(hand.swing, hand.equip),
    };
    table.under(lead)
}

/// The eat or drink raise and bob `elapsed` ticks into a `duration`-tick use: the food bobs from
/// the first tick and wider viewports pull it back toward the centre.
#[must_use]
pub fn eating_lead(elapsed: f32, duration: f32, aspect: f32) -> Mat4 {
    let remaining = duration - elapsed + 1.0;
    let progress = 1.0 - remaining / duration;
    let bob = if progress > 0.0 {
        (remaining * 0.25 * PI).cos().abs() * 0.1
    } else {
        0.0
    };
    let raise = 1.0 - (1.0 - progress).clamp(0.0, 1.0).powi(27);
    let x = raise * 0.6 - 0.1 * raise * (aspect - 1.0);
    Mat4::from_translation(Vec3::new(0.0, bob, 0.0))
        * Mat4::from_translation(Vec3::new(x, raise * -0.5, 0.0))
        * Mat4::from_rotation_y((raise * 90.0).to_radians())
        * Mat4::from_rotation_x((raise * 10.0).to_radians())
        * Mat4::from_rotation_z((raise * 30.0).to_radians())
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Quat;

    const IDENTITY_TABLE: ItemDisplay = ItemDisplay {
        rotation: Quat::IDENTITY,
        translation: Vec3::ZERO,
        scale: 1.0,
        axis_scale: Vec3::ONE,
    };

    /// Regression: mid-swing, an offset item follows its own arc rather than the 1.12 or modern
    /// retail hand stack, which pulled a server pick across the view centre.
    #[test]
    fn offset_items_keep_their_swing_arc_for_every_combat_profile() {
        let hand = FirstPersonHand {
            swing: 0.25,
            equip: 1.0,
            consume: None,
            aspect: 1.0,
        };
        let display = first_person_offset_display(IDENTITY_TABLE, hand);
        let peak = (0.5 * PI).sin() * -0.8;
        assert!((display.translation.x - peak).abs() < 1e-5);
        assert!(display.translation.y.abs() < 1e-5);
    }

    #[test]
    fn eating_an_offset_item_replaces_the_swing_with_the_raise() {
        let (elapsed, duration, aspect) = (10.0, 32.0, 1.0);
        let hand = FirstPersonHand {
            swing: 0.25,
            equip: 1.0,
            consume: Some((elapsed, duration)),
            aspect,
        };
        let display = first_person_offset_display(IDENTITY_TABLE, hand);
        let expected = eating_lead(elapsed, duration, aspect);
        assert!(
            display
                .translation
                .abs_diff_eq(expected.w_axis.truncate(), 1e-5)
        );
    }

    #[test]
    fn block_quarter_turn_keeps_the_anchor_and_rotates_the_authored_faces() {
        let hand = FirstPersonHand {
            swing: 0.,
            equip: 1.,
            consume: None,
            aspect: 1.,
        };
        for profile in [CombatVisuals::Legacy112, CombatVisuals::Modern] {
            let display = first_person_display(
                FirstPersonShape::Block { quarter_turn: true },
                hand,
                profile,
            );
            assert!(
                display
                    .translation
                    .abs_diff_eq(Vec3::new(0.56, -0.52, -0.72), 1e-6)
            );
            assert!((display.scale - 0.4).abs() < 1e-6);
            let diagonal = std::f32::consts::FRAC_1_SQRT_2;
            assert!(
                (display.rotation * Vec3::X).abs_diff_eq(Vec3::new(diagonal, 0., diagonal), 1e-6)
            );
            assert!((display.rotation * Vec3::Y).abs_diff_eq(Vec3::Y, 1e-6));
        }
    }

    #[test]
    fn profiles_select_the_held_attack_trig_and_preserve_use_poses() {
        let shape = FirstPersonShape::Block {
            quarter_turn: false,
        };
        let hand = FirstPersonHand {
            swing: 0.37,
            equip: 0.8,
            consume: None,
            aspect: 1.0,
        };
        let legacy = first_person_display(shape, hand, CombatVisuals::Legacy112);
        let modern = first_person_display(shape, hand, CombatVisuals::Modern);
        let expected = crate::legacy_combat::legacy_item_swing(
            hand.swing,
            hand.equip,
            Mat4::from_rotation_y(render_api::BEDROCK_112.arm_base_yaw),
        );
        let matrix = |display: ItemDisplay| {
            Mat4::from_scale_rotation_translation(
                Vec3::splat(display.scale),
                display.rotation,
                display.translation,
            )
        };
        assert!(matrix(legacy).abs_diff_eq(expected, 1e-6));
        assert!(!matrix(legacy).abs_diff_eq(matrix(modern), 1e-6));
        let use_hand = FirstPersonHand {
            consume: Some((8.0, 32.0)),
            ..hand
        };
        assert_eq!(
            first_person_display(shape, use_hand, CombatVisuals::Legacy112),
            first_person_display(shape, use_hand, CombatVisuals::Modern)
        );
    }

    /// Eating bobs from its first tick and pulls the raised food centreward on wide viewports.
    #[test]
    fn eating_bobs_from_the_start_and_centres_on_wide_viewports() {
        let raise = 1.0 - (31.0_f32 / 32.0).powi(27);
        let bob = (31.0 * 0.25 * PI).cos().abs() * 0.1;
        for aspect in [1.0, 16.0 / 9.0] {
            let lead = eating_lead(2.0, 32.0, aspect).w_axis.truncate();
            let expected = Vec3::new(
                raise * 0.6 - 0.1 * raise * (aspect - 1.0),
                bob - raise * 0.5,
                0.0,
            );
            assert!(
                lead.abs_diff_eq(expected, 1e-6),
                "aspect {aspect}: {lead} vs {expected}"
            );
        }
    }
}
