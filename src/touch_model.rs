// SPDX-License-Identifier: MIT OR Apache-2.0
//! Original ringless controllers, generated once in OpenXR grip space.
//! Profiles are in millimetres. Positive Y points out of the deck before tilt.
use glam::{Quat, Vec3, vec3};
use std::f32::consts::TAU;

pub struct Vertex {
    pub position: Vec3,
    pub normal: Vec3,
    pub color: Vec3,
    pub part: f32,
}
#[derive(Default)]
pub struct Mesh {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u16>,
}
const PEARL: Vec3 = vec3(0.58, 0.69, 0.76);
const LIGHT: Vec3 = vec3(0.8, 0.91, 0.94);
const RUBBER: Vec3 = vec3(0.023, 0.04, 0.058);
const INK: Vec3 = vec3(0.008, 0.014, 0.024);
const GRAPHITE: Vec3 = vec3(0.058, 0.085, 0.105);
const ICE: Vec3 = vec3(0.055, 0.71, 0.94);
const BODY: f32 = 1.;
const STICK: f32 = 2.;
const MAIN: f32 = 3.;
const ALT: f32 = 4.;
const TRIGGER: f32 = 5.;
const GRIP: f32 = 6.;
const STRIP: f32 = 7.;

impl Mesh {
    fn vertex(&mut self, p: Vec3, n: Vec3, color: Vec3, part: f32) -> u16 {
        let id = u16::try_from(self.vertices.len()).expect("controller mesh size");
        self.vertices.push(Vertex {
            position: p * 0.001,
            normal: n.normalize(),
            color,
            part,
        });
        id
    }
    fn quad(&mut self, a: u16, b: u16, c: u16, d: u16) {
        self.indices.extend_from_slice(&[a, b, c, a, c, d]);
    }
    // A chain of offset oval cross-sections, (height, z, radius-x, radius-z).
    // Analytic normals account for the moving centre of the grip.
    fn shell(
        &mut self,
        origin: Vec3,
        rot: Quat,
        profile: &[[f32; 4]],
        steps: u16,
        color: Vec3,
        part: f32,
    ) {
        let first = self.vertices.len() as u16;
        for (row, [y, z, rx, rz]) in profile.iter().copied().enumerate() {
            let lower = profile[row.saturating_sub(1)];
            let upper = profile[(row + 1).min(profile.len() - 1)];
            for i in 0..steps {
                let (s, c) = (TAU * i as f32 / steps as f32).sin_cos();
                let tangent = vec3(-rx * s, 0., rz * c);
                let up = vec3(
                    (upper[2] - lower[2]) * c,
                    upper[0] - lower[0],
                    upper[1] - lower[1] + (upper[3] - lower[3]) * s,
                );
                let id = self.vertex(
                    origin + rot * vec3(rx * c, y, z + rz * s),
                    rot * up.cross(tangent),
                    color,
                    part,
                );
                if row > 0 {
                    let j = if i + 1 == steps {
                        id + 1 - steps
                    } else {
                        id + 1
                    };
                    self.quad(id - steps, id, j, j - steps);
                }
            }
        }
        let last = self.vertices.len() as u16 - steps;
        for (base, top) in [(first, false), (last, true)] {
            let [y, z, _, _] = profile[if top { profile.len() - 1 } else { 0 }];
            let center = self.vertex(
                origin + rot * vec3(0., y, z),
                rot * (if top { Vec3::Y } else { Vec3::NEG_Y }),
                color,
                part,
            );
            for i in 0..steps {
                let a = base + i;
                let b = base + (i + 1) % steps;
                self.indices.extend_from_slice(
                    if top { [center, b, a] } else { [center, a, b] }.as_slice(),
                );
            }
        }
    }
    fn disc(&mut self, origin: Vec3, r: f32, h: f32, color: Vec3, part: f32) {
        self.shell(
            origin,
            Quat::IDENTITY,
            &[
                [0., 0., r * 0.94, r * 0.94],
                [h * 0.25, 0., r, r],
                [h * 0.76, 0., r, r],
                [h, 0., r * 0.84, r * 0.84],
            ],
            20,
            color,
            part,
        );
    }
    fn line(&mut self, origin: Vec3, a: [f32; 2], b: [f32; 2], w: f32, color: Vec3, part: f32) {
        let start = origin + vec3(a[0], 0., a[1]);
        let end = origin + vec3(b[0], 0., b[1]);
        let extension = (end - start).normalize() * (w * 0.32);
        let half = Vec3::Y.cross(extension.normalize()) * (w * 0.5);
        let [a, b, c, d] = [
            start - extension - half,
            start - extension + half,
            end + extension + half,
            end + extension - half,
        ]
        .map(|p| self.vertex(p, Vec3::Y, color, part));
        self.quad(a, b, c, d);
    }
    fn glyph(&mut self, origin: Vec3, ch: char, part: f32) {
        let lines: &[[f32; 4]] = match ch {
            'A' => &[
                [-2., 2.4, 0., -2.4],
                [0., -2.4, 2., 2.4],
                [-1.3, 0.7, 1.3, 0.7],
            ],
            'B' => &[
                [-1.5, 2.4, -1.5, -2.4],
                [-1.5, -2.4, 0.8, -2.4],
                [0.8, -2.4, 1.6, -1.6],
                [1.6, -1.6, 1.6, -0.8],
                [1.6, -0.8, 0.8, 0.],
                [0.8, 0., -1.5, 0.],
                [0.8, 0., 1.8, 0.8],
                [1.8, 0.8, 1.8, 1.6],
                [1.8, 1.6, 0.8, 2.4],
                [0.8, 2.4, -1.5, 2.4],
            ],
            'X' => &[[-1.8, -2.3, 1.8, 2.3], [1.8, -2.3, -1.8, 2.3]],
            _ => &[[-1.9, -2.4, 0., 0.], [1.9, -2.4, 0., 0.], [0., 0., 0., 2.4]],
        };
        for &[x, y, u, v] in lines {
            self.line(origin, [x, y], [u, v], 0.84, LIGHT, part);
        }
    }
}

pub fn build(left: bool) -> Mesh {
    let side = if left { -1. } else { 1. };
    let mut m = Mesh::default();
    let flat = Quat::IDENTITY;
    // The grip origin is inside the palm. The tail sweeps outwards towards
    // the wrist (+Z after tilt) and the upper deck sits slightly inboard.
    m.shell(
        Vec3::ZERO,
        flat,
        &[
            [-49., 45., 4., 5.],
            [-47., 45., 8., 12.],
            [-43., 43., 11., 17.],
            [-38., 40., 13.5, 22.],
            [-31., 35., 15., 26.],
            [-24., 30., 16., 30.],
            [-18., 21., 17., 34.],
            [-12., 12., 19., 36.],
            [-5., 4., 24., 36.],
            [1., -5., 28., 37.],
            [6., -11., 31., 36.],
            [8., -18., 32., 32.],
        ],
        32,
        PEARL,
        BODY,
    );
    for v in &mut m.vertices {
        let sweep = (0.004 - v.position.y) / 0.025;
        v.position.x += side * (-0.004 + 0.0144 * sweep.clamp(0., 1.));
        if (0.0..1.0).contains(&sweep) {
            // Inverse transpose of the lateral shear in the palm.
            v.normal.y += side * (0.0144 / 0.025) * v.normal.x;
            v.normal = v.normal.normalize();
        }
    }
    // Recessed gasket, light strip and circular deck.
    let rim = vec3(-4. * side, 0., -18.);
    m.shell(
        rim,
        flat,
        &[[7.9, 0., 31.8, 31.8], [9.8, 0., 32.2, 32.2]],
        32,
        INK,
        BODY,
    );
    m.shell(
        rim,
        flat,
        &[[8.35, 0., 32.3, 32.3], [9.4, 0., 32.3, 32.3]],
        32,
        ICE,
        STRIP,
    );
    m.shell(
        rim,
        flat,
        &[
            [9.7, 0., 32.2, 32.2],
            [12.6, 0., 33., 33.],
            [14.8, 0., 32.4, 32.4],
            [15.8, 0., 31., 31.],
        ],
        32,
        LIGHT,
        BODY,
    );
    m.shell(
        rim,
        flat,
        &[
            [15.65, 0., 30.4, 30.4],
            [16.6, 0., 29.8, 29.8],
            [17., 0., 29., 29.],
        ],
        32,
        RUBBER,
        BODY,
    );
    // Trigger under the front lip, side squeeze paddle on the inside.
    m.shell(
        vec3(-9.5 * side, -4.9, -34.9),
        Quat::from_rotation_x(-0.56),
        &[
            [-14., 0., 7., 6.],
            [-12., 0., 12., 9.],
            [-6., 0., 14., 11.],
            [6., 0., 14.5, 11.5],
            [12., 0., 12., 8.],
            [14., 0., 7., 5.],
        ],
        16,
        GRAPHITE,
        TRIGGER,
    );
    m.shell(
        vec3(-6.4 * side, -9.5, 11.1),
        Quat::from_rotation_z(0.82 * side) * Quat::from_rotation_x(-0.63),
        &[
            [-17., 0., 4., 4.],
            [-13., 0., 9.5, 6.5],
            [-8., 0., 11., 8.5],
            [3., 0., 13., 9.],
            [11., 0., 12., 8.],
            [16., 0., 6., 4.],
        ],
        16,
        GRAPHITE,
        GRIP,
    );
    // Touch Plus layout. Stick and system button are on the outside of
    // each hand. Mirror the positions only, keeping the lettering readable.
    let stick = vec3(9. * side, 16.9, -26.8);
    m.disc(stick, 11.4, 0.70, GRAPHITE, BODY);
    m.disc(stick + Vec3::Y * 0.5, 10., 0.95, INK, BODY);
    m.shell(
        stick,
        flat,
        &[
            [1., 0., 6., 6.],
            [2.4, 0., 4., 4.],
            [4., 0., 4., 4.],
            [5.4, 0., 7.9, 7.9],
            [6.5, 0., 8.6, 8.6],
            [7.6, 0., 8.3, 8.3],
            [8., 0., 7.3, 7.3],
            [7.7, 0., 6., 6.],
        ],
        24,
        GRAPHITE,
        STICK,
    );
    m.disc(stick + Vec3::Y * 7.6, 5.9, 0.28, RUBBER, STICK);
    for (x, z, part, letter) in [
        (-2.1, -9.4, MAIN, if left { 'X' } else { 'A' }),
        (-12.7, -22., ALT, if left { 'Y' } else { 'B' }),
    ] {
        let center = vec3(x * side, 16.95, z);
        m.disc(center, 6., 0.7, INK, BODY);
        m.disc(center, 5.1, 3.25, GRAPHITE, part);
        m.glyph(center + Vec3::Y * 3.4, letter, part);
    }
    m.disc(vec3(-23. * side, 16.95, -16.), 5.1, 0.5, GRAPHITE, BODY);
    let system = vec3(11. * side, 16.9, -5.);
    m.disc(system, 5.1, 0.55, INK, BODY);
    m.disc(system, 4.3, 1.25, GRAPHITE, BODY);
    let mark = system + Vec3::Y * 1.4;
    if left {
        for z in [-1.5, 0., 1.5] {
            m.line(mark, [-2., z], [2., z], 0.6, LIGHT, BODY);
        }
    } else {
        for [a, b] in [
            [[-2.1, 1.8], [-1.2, -1.8]],
            [[-1.2, -1.8], [1.2, 1.8]],
            [[1.2, 1.8], [2.1, -1.8]],
        ] {
            m.line(mark, a, b, 0.84, ICE, STRIP);
        }
    }
    // Keep the stick and button displacement directions in the vertex
    // shader aligned with this rotation. Tracking and the aim ray stay in XR.
    let tilt = Quat::from_rotation_x(-0.65);
    for v in &mut m.vertices {
        v.position = tilt * v.position;
        v.normal = tilt * v.normal;
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn finite_small_and_complete() {
        for left in [true, false] {
            let m = build(left);
            assert!(m.vertices.len() < 2500 && m.indices.len() < 13000);
            assert_eq!(m.indices.len() % 3, 0);
            for v in &m.vertices {
                assert!(v.position.is_finite() && v.position.length() < 0.1);
                assert!(v.normal.is_finite() && (v.normal.length() - 1.).abs() < 1e-4);
            }
            for t in m.indices.chunks_exact(3) {
                let [a, b, c] = [t[0], t[1], t[2]].map(|i| m.vertices[i as usize].position);
                assert!((b - a).cross(c - a).length() > 1e-10);
            }
            for part in 1..=7 {
                assert!(m.vertices.iter().any(|v| v.part == part as f32));
            }
        }
    }
    #[test]
    fn grip_space_landmarks_in_millimetres() {
        for left in [true, false] {
            let m = build(left);
            let side = if left { -1. } else { 1. };
            // These are the centres of the bottom caps in XR coordinates,
            // independent of the deck transform used to generate them.
            for (part, expected) in [
                (MAIN, vec3(-2.1 * side, 7.8, -17.7)),
                (ALT, vec3(-12.7 * side, 0.2, -27.8)),
                (STICK, vec3(9. * side, -2., -31.8)),
                (BODY, vec3(10.4 * side, -11.8, 65.5)),
            ] {
                assert!(
                    m.vertices
                        .iter()
                        .any(|v| v.part == part && (v.position * 1000. - expected).length() < 1.),
                    "left={left} part={part} expected={expected}"
                );
            }
        }
    }
    #[test]
    fn stick_and_grip_mirror_without_mirroring_letters() {
        for left in [true, false] {
            let m = build(left);
            for part in [STICK, GRIP] {
                let total: f32 = m
                    .vertices
                    .iter()
                    .filter(|v| v.part == part)
                    .map(|v| v.position.x)
                    .sum();
                assert_eq!(total > 0., if part == STICK { !left } else { left });
            }
        }
    }
}
