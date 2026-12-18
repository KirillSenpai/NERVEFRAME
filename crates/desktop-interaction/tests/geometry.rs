// SPDX-License-Identifier: MIT OR Apache-2.0
use openstreamxr_desktop_interaction::*;
use std::f32::consts::FRAC_PI_2;

fn bounds() -> Bounds {
    Bounds {
        min_size: ScreenSize { width_m: 1.0, height_m: 0.5 },
        max_size: ScreenSize { width_m: 6.0, height_m: 5.0 },
        min_distance_m: 1.0,
        max_distance_m: 4.0,
    }
}

fn pose(position_m: Vec3, orientation: Quat) -> RigidPose { RigidPose::new(position_m, orientation).unwrap() }

fn screen() -> ScreenPlacement {
    ScreenPlacement::new(pose(Vec3::new(0.0, 0.0, -2.0), Quat::IDENTITY),
        ScreenSize { width_m: 4.0, height_m: 2.0 }, bounds()).unwrap()
}

fn assert_vec(actual: Vec3, expected: Vec3) {
    assert!(actual.abs_diff_eq(expected, 0.00002), "{actual:?} != {expected:?}");
}

fn assert_pose(actual: RigidPose, expected: RigidPose) {
    assert_vec(actual.position_m, expected.position_m);
    assert!(actual.orientation.dot(expected.orientation).abs() >= 1.0 - 0.00002,
        "orientation {:?} != {:?}", actual.orientation, expected.orientation);
}

#[test]
fn grab_keeps_offset_without_snap_and_rotates_about_the_controller() {
    let mut screen = screen();
    let screen_rotation = Quat::from_rotation_z(0.3);
    let original = pose(Vec3::new(2.0, 1.0, -2.0), screen_rotation);
    screen.set_world_pose(original).unwrap();
    let controller = pose(Vec3::new(1.0, 0.0, 0.0), Quat::IDENTITY);
    screen.begin_grab(controller).unwrap();
    assert_eq!(screen.world_pose(), original);
    screen.update_grab(controller).unwrap();
    assert_pose(screen.world_pose(), original);

    let moved = pose(Vec3::new(-1.0, 2.0, 3.0), Quat::from_rotation_y(FRAC_PI_2));
    screen.update_grab(moved).unwrap();
    // Stored controller-local offset (1, 1, -2), rotated +90° about Y:
    // (-2, 1, -1), then translated by (-1, 2, 3).
    assert_pose(screen.world_pose(), pose(Vec3::new(-3.0, 3.0, 2.0), moved.orientation * screen_rotation));
    let released = screen.world_pose();
    assert!(screen.release_grab());
    assert!(!screen.release_grab());
    assert_eq!(screen.world_pose(), released);
    assert_eq!(screen.update_grab(controller), Err(InteractionError::NoActiveGrab));
    assert_eq!(screen.world_pose(), released);
}

#[test]
fn rotated_controller_start_and_arbitrary_world_screen_do_not_snap() {
    let mut screen = screen();
    let original = pose(Vec3::new(1.7, -0.2, -3.4),
        Quat::from_rotation_y(0.8) * Quat::from_rotation_x(-0.4));
    screen.set_world_pose(original).unwrap();
    let controller = pose(Vec3::new(-0.7, 0.4, 0.2),
        Quat::from_rotation_x(0.6) * Quat::from_rotation_z(-0.9));
    screen.begin_grab(controller).unwrap();
    assert_eq!(screen.world_pose(), original);
    screen.update_grab(controller).unwrap();
    assert_pose(screen.world_pose(), original);
}

#[test]
fn follow_enable_and_disable_preserve_world_pose_and_keep_original_offset() {
    let mut screen = screen();
    screen.set_world_pose(pose(Vec3::new(0.0, 1.0, -2.0), Quat::IDENTITY)).unwrap();
    let head = pose(Vec3::new(0.0, 1.0, 0.0), Quat::IDENTITY);
    let original = screen.world_pose();
    screen.enable_head_follow(head).unwrap();
    assert_eq!(screen.world_pose(), original);
    assert_eq!(screen.mode(), PlacementMode::HeadFollow);

    let moved_head = pose(Vec3::new(1.0, 1.0, 0.0), Quat::from_rotation_y(FRAC_PI_2));
    // Repeated enable must not recapture the offset and cancel head movement.
    screen.enable_head_follow(moved_head).unwrap();
    assert_eq!(screen.world_pose(), original);
    screen.update_head(moved_head).unwrap();
    assert_pose(screen.world_pose(), pose(Vec3::new(-1.0, 1.0, 0.0), moved_head.orientation));
    let retained = screen.world_pose();
    assert!(screen.disable_head_follow());
    assert!(!screen.disable_head_follow());
    screen.update_head(head).unwrap();
    assert_eq!(screen.mode(), PlacementMode::WorldAnchored);
    assert_eq!(screen.world_pose(), retained);
}

#[test]
fn grab_exits_head_follow_without_moving_and_follow_cannot_replace_a_grab() {
    let mut screen = screen();
    screen.enable_head_follow(RigidPose::IDENTITY).unwrap();
    let original = screen.world_pose();
    screen.begin_grab(RigidPose::IDENTITY).unwrap();
    assert_eq!(screen.mode(), PlacementMode::WorldAnchored);
    assert_eq!(screen.world_pose(), original);
    assert_eq!(screen.enable_head_follow(RigidPose::IDENTITY), Err(InteractionError::GrabInProgress));
    assert_eq!(screen.set_distance_from(RigidPose::IDENTITY, 3.0), Err(InteractionError::GrabInProgress));
    assert_eq!(screen.begin_grab(RigidPose::IDENTITY), Err(InteractionError::GrabInProgress));
    assert_eq!(screen.world_pose(), original);
    screen.release_grab();
    assert_eq!(screen.mode(), PlacementMode::WorldAnchored);
}

#[test]
fn ray_center_corners_and_physical_distance_use_bottom_left_uv() {
    let screen = screen();
    let hit = screen.controller_hit(RigidPose::IDENTITY).unwrap().unwrap();
    assert_eq!(hit.uv, Vec2::splat(0.5));
    assert_eq!(hit.distance_m, 2.0);
    assert_vec(hit.world_position_m, Vec3::new(0.0, 0.0, -2.0));
    for (origin, uv) in [
        (Vec3::new(-2.0, -1.0, 0.0), Vec2::ZERO),
        (Vec3::new(2.0, -1.0, 0.0), Vec2::new(1.0, 0.0)),
        (Vec3::new(-2.0, 1.0, 0.0), Vec2::new(0.0, 1.0)),
        (Vec3::new(2.0, 1.0, 0.0), Vec2::ONE),
    ] {
        let hit = screen.ray_hit(Ray::new(origin, -Vec3::Z).unwrap()).unwrap().unwrap();
        assert_eq!(hit.uv, uv);
    }
    let direction = Vec3::new(1.0, 0.0, -2.0).normalize();
    let angled = screen.ray_hit(Ray::new(Vec3::ZERO, direction).unwrap()).unwrap().unwrap();
    assert!((angled.distance_m - 5.0_f32.sqrt()).abs() < 0.00001);
    assert!(angled.uv.abs_diff_eq(Vec2::new(0.75, 0.5), 0.00001));
}

#[test]
fn ray_hit_is_correct_for_a_translated_rotated_screen_and_controller() {
    let mut screen = screen();
    let orientation = Quat::from_rotation_y(FRAC_PI_2);
    screen.set_world_pose(pose(Vec3::new(3.0, 2.0, -1.0), orientation)).unwrap();
    let center = screen.controller_hit(pose(Vec3::new(5.0, 2.0, -1.0), orientation)).unwrap().unwrap();
    assert!(center.uv.abs_diff_eq(Vec2::splat(0.5), 0.00001));
    assert!((center.distance_m - 2.0).abs() < 0.00001);
    let corner = screen.controller_hit(pose(Vec3::new(5.0, 3.0, -3.0), orientation)).unwrap().unwrap();
    assert!(corner.uv.abs_diff_eq(Vec2::ONE, 0.00001));
    assert_vec(corner.world_position_m, Vec3::new(3.0, 3.0, -3.0));
}

#[test]
fn rays_reject_backface_parallel_outside_behind_and_invalid_input() {
    let screen = screen();
    for (origin, direction) in [
        (Vec3::new(0.0, 0.0, -3.0), Vec3::Z), // Back face.
        (Vec3::ZERO, Vec3::X), // Parallel.
        (Vec3::ZERO, Vec3::Z), // Points away.
        (Vec3::new(2.01, 0.0, 0.0), -Vec3::Z), // Outside rectangle.
        (Vec3::new(0.0, 0.0, -2.0), -Vec3::Z), // No positive distance.
    ] {
        assert_eq!(screen.ray_hit(Ray::new(origin, direction).unwrap()).unwrap(), None);
    }
    for direction in [Vec3::ZERO, Vec3::new(f32::NAN, 0.0, -1.0), Vec3::new(0.0, 0.0, -2.0)] {
        assert_eq!(screen.ray_hit(Ray { origin_m: Vec3::ZERO, direction }), Err(InteractionError::InvalidRay));
    }
}

#[test]
fn resize_bounds_and_uniform_aspect_are_explicit() {
    let mut screen = screen();
    let pose = screen.world_pose();
    let larger = screen.resize_uniform(10.0).unwrap();
    assert_eq!(larger, ScreenSize { width_m: 6.0, height_m: 3.0 });
    let smaller = screen.resize_uniform(0.01).unwrap();
    assert_eq!(smaller, ScreenSize { width_m: 1.0, height_m: 0.5 });
    let free = screen.resize(ScreenSize { width_m: 2.0, height_m: 100.0 }).unwrap();
    assert_eq!(free, ScreenSize { width_m: 2.0, height_m: 5.0 });
    assert_eq!(screen.world_pose(), pose);
}

#[test]
fn distance_clamps_radially_preserves_orientation_and_updates_follow_offset() {
    let mut screen = screen();
    let rotation = Quat::from_rotation_z(0.4);
    screen.set_world_pose(pose(Vec3::new(1.0, 2.0, -2.0), rotation)).unwrap();
    let head = pose(Vec3::new(1.0, 2.0, 0.0), Quat::IDENTITY);
    assert_eq!(screen.set_distance_from(head, 100.0).unwrap(), 4.0);
    assert_pose(screen.world_pose(), pose(Vec3::new(1.0, 2.0, -4.0), rotation));
    screen.enable_head_follow(head).unwrap();
    assert_eq!(screen.set_distance_from(head, 0.1).unwrap(), 1.0);
    screen.update_head(pose(Vec3::new(2.0, 2.0, 0.0), Quat::IDENTITY)).unwrap();
    assert_pose(screen.world_pose(), pose(Vec3::new(2.0, 2.0, -1.0), rotation));
}

#[test]
fn coincident_distance_uses_head_forward_without_changing_screen_rotation() {
    let mut screen = screen();
    let head = pose(Vec3::new(1.0, 2.0, 0.0), Quat::from_rotation_y(FRAC_PI_2));
    let screen_rotation = Quat::from_rotation_z(0.2);
    screen.set_world_pose(pose(head.position_m, screen_rotation)).unwrap();
    screen.set_distance_from(head, 2.0).unwrap();
    assert_pose(screen.world_pose(), pose(Vec3::new(-1.0, 2.0, 0.0), screen_rotation));
}

#[test]
fn invalid_updates_are_rejected_without_changing_interaction_state() {
    let mut screen = screen();
    screen.begin_grab(RigidPose::IDENTITY).unwrap();
    let original = screen.clone();
    for bad in [
        RigidPose { position_m: Vec3::ZERO, orientation: Quat::from_xyzw(0.0, 0.0, 0.0, 0.0) },
        RigidPose { position_m: Vec3::ZERO, orientation: Quat::from_xyzw(0.0, 0.0, 0.0, 2.0) },
        RigidPose { position_m: Vec3::splat(f32::NAN), orientation: Quat::IDENTITY },
    ] {
        assert_eq!(screen.update_grab(bad), Err(InteractionError::InvalidPose));
        assert_eq!(screen.set_world_pose(bad), Err(InteractionError::InvalidPose));
        assert_eq!(screen, original);
    }
    assert_eq!(screen.resize(ScreenSize { width_m: f32::NAN, height_m: 2.0 }), Err(InteractionError::InvalidSize));
    assert_eq!(screen.resize_uniform(-1.0), Err(InteractionError::InvalidScale));
    assert_eq!(screen, original);
}

#[test]
fn invalid_bounds_initial_size_and_unrepresentable_distance_are_rejected() {
    let mut invalid = bounds();
    invalid.min_distance_m = 5.0;
    assert_eq!(ScreenPlacement::new(RigidPose::IDENTITY, screen().size(), invalid), Err(InteractionError::InvalidBounds));
    assert_eq!(ScreenPlacement::new(RigidPose::IDENTITY, ScreenSize { width_m: 0.5, height_m: 1.0 }, bounds()), Err(InteractionError::SizeOutsideBounds));
    let mut screen = screen();
    screen.set_world_pose(pose(Vec3::splat(f32::MAX), Quat::IDENTITY)).unwrap();
    let original = screen.clone();
    let head = pose(Vec3::splat(-f32::MAX), Quat::IDENTITY);
    assert_eq!(screen.set_distance_from(head, 2.0), Err(InteractionError::UnrepresentableGeometry));
    assert_eq!(screen, original);
}
