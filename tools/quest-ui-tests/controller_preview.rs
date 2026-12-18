// SPDX-License-Identifier: MIT OR Apache-2.0
//! Offline geometry inspection only. No XR session, GPU, input or capture.
//! The actual mesh and linear vertex colours come from the Quest client.
use crate::touch_model;
use glam::{Quat, Vec2, Vec3};
use std::{
    env,
    fs::File,
    io::{self, BufWriter, Write},
    path::PathBuf,
};

const SS: usize = 2;
const WIDTH: usize = 1440 * SS;
const HEIGHT: usize = 1080 * SS;

#[derive(Clone, Copy)]
struct Point {
    pos: Vec3,
    normal: Vec3,
    color: Vec3,
}

fn light(color: Vec3, n: Vec3) -> Vec3 {
    // View space. Depth increases towards the eye.
    let key = Vec3::new(-0.49, 0.71, 0.51).normalize();
    let edge = Vec3::new(0.74, 0.45, -0.5).normalize();
    let half = (key + Vec3::Z).normalize();
    let diffuse = 0.23 + 0.12 * n.y + 0.77 * n.dot(key).max(0.0);
    let shine = 0.15 * n.dot(half).max(0.0).powi(38);
    let fresnel = (1.0 - n.z.abs()).max(0.0).powi(3);
    let rim = n.dot(edge).max(0.0) * (0.07 + 0.44 * fresnel);
    color * diffuse + Vec3::splat(shine) + Vec3::new(0.26, 0.76, 1.0) * rim
}

fn paint(points: [Point; 3], depth: &mut [f32], rgb: &mut [Vec3]) {
    let [a, b, c] = points;
    let low = a.pos.min(b.pos).min(c.pos).floor().max(Vec3::ZERO);
    let high = a.pos.max(b.pos).max(c.pos).ceil();
    let u = (b.pos - a.pos).truncate();
    let v = (c.pos - a.pos).truncate();
    let area = u.perp_dot(v);
    if area.abs() < 1e-5 {
        return;
    }
    // Orthographic projection keeps vertex attributes affine. Test both
    // windings so this preview also makes a flipped vertex normal obvious.
    for y in low.y as usize..HEIGHT.min(high.y as usize) {
        for x in low.x as usize..WIDTH.min(high.x as usize) {
            let d = Vec2::new(x as f32 + 0.5, y as f32 + 0.5) - a.pos.truncate();
            let s = d.perp_dot(v) / area;
            let t = u.perp_dot(d) / area;
            let w = 1.0 - s - t;
            if w.min(s).min(t) < -1e-6 {
                continue;
            }
            let idx = y * WIDTH + x;
            let z = a.pos.z * w + b.pos.z * s + c.pos.z * t;
            if z > depth[idx] {
                depth[idx] = z;
                let n = (a.normal * w + b.normal * s + c.normal * t).normalize_or_zero();
                rgb[idx] = light(a.color * w + b.color * s + c.color * t, n);
            }
        }
    }
}

fn srgb(value: f32) -> u8 {
    let x = value.clamp(0.0, 1.0);
    let encoded = if x <= 0.0031308 {
        x * 12.92
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    };
    (encoded * 255.0).round() as u8
}

#[test]
#[ignore = "set NERVEFRAME_TOUCH_PPM to an output .ppm path"]
fn render_touch_preview() -> io::Result<()> {
    let path = PathBuf::from(env::var_os("NERVEFRAME_TOUCH_PPM").expect("output path required"));
    assert_eq!(path.extension().and_then(|x| x.to_str()), Some("ppm"));
    let mut depth = vec![f32::NEG_INFINITY; WIDTH * HEIGHT];
    let mut rgb = vec![Vec3::ZERO; WIDTH * HEIGHT];
    let models = [true, false].map(|left| {
        let mesh = touch_model::build(left);
        assert!(!mesh.indices.is_empty());
        assert_eq!(mesh.indices.len() % 3, 0);
        let yaw = if left { -25.0_f32 } else { 25.0_f32 };
        let view =
            Quat::from_rotation_x(85.0_f32.to_radians()) * Quat::from_rotation_y(yaw.to_radians());
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        let points: Vec<_> = mesh
            .vertices
            .iter()
            .map(|vertex| {
                let pos = view * vertex.position;
                let normal = view * vertex.normal;
                let color = vertex.color;
                assert!(pos.is_finite() && normal.is_finite() && color.is_finite());
                min = min.min(pos);
                max = max.max(pos);
                Point { pos, normal, color }
            })
            .collect();
        (points, mesh.indices, (max + min) * 0.5, max - min)
    });
    // Fit the union of both extents once. A size mismatch must remain visible.
    let size = models[0].3.max(models[1].3);
    let scale = (0.405 * WIDTH as f32 / size.x).min(0.83 * HEIGHT as f32 / size.y);
    assert!(scale > 0.0 && scale.is_finite());
    for (side, (mut points, indices, center, _)) in models.into_iter().enumerate() {
        let offset = Vec3::new(
            (0.25 + 0.5 * side as f32) * WIDTH as f32,
            HEIGHT as f32 * 0.5,
            0.0,
        );
        for point in &mut points {
            point.pos = (point.pos - center) * Vec3::new(scale, -scale, scale) + offset;
        }
        for tri in indices.chunks_exact(3) {
            paint(
                [0, 1, 2].map(|k| points[tri[k] as usize]),
                &mut depth,
                &mut rgb,
            );
        }
    }
    let mut pixels = [0_usize; 2];
    for (i, z) in depth.iter().enumerate() {
        let x = i % WIDTH;
        let y = i / WIDTH;
        if z.is_finite() {
            pixels[usize::from(x >= WIDTH / 2)] += 1;
        } else {
            let dx = (x % (WIDTH / 2)) as f32 / (WIDTH as f32 * 0.5) - 0.5;
            let dy = y as f32 / HEIGHT as f32 - 0.43;
            let halo = (1.0 - 2.8 * (dx * dx + dy * dy)).max(0.0).powi(2);
            rgb[i] = Vec3::new(0.003, 0.008, 0.015) + halo * Vec3::new(0.015, 0.043, 0.067);
        }
    }
    assert!(pixels.iter().all(|&count| count > WIDTH * HEIGHT / 100));
    let mut output = BufWriter::new(File::create(path)?);
    writeln!(output, "P6\n{} {}\n255", WIDTH / SS, HEIGHT / SS)?;
    for y in (0..HEIGHT).step_by(SS) {
        for x in (0..WIDTH).step_by(SS) {
            let mut color = Vec3::ZERO;
            for dy in 0..SS {
                for dx in 0..SS {
                    color += rgb[(y + dy) * WIDTH + x + dx];
                }
            }
            let linear = color / (SS * SS) as f32;
            output.write_all(&linear.to_array().map(srgb))?;
        }
    }
    output.flush()
}
