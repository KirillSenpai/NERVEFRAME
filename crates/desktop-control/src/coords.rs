// SPDX-License-Identifier: MIT OR Apache-2.0
use std::io;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
}
impl Rect {
    fn right(self) -> i64 {
        i64::from(self.left) + i64::from(self.width) - 1
    }
    fn bottom(self) -> i64 {
        i64::from(self.top) + i64::from(self.height) - 1
    }
    pub fn validate(self) -> io::Result<()> {
        if self.width == 0
            || self.height == 0
            || self.width > 1_000_000
            || self.height > 1_000_000
            || self.right() > i64::from(i32::MAX)
            || self.bottom() > i64::from(i32::MAX)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid desktop rectangle",
            ));
        }
        Ok(())
    }
}

/// Target UV is top-left and refers to physical pixels. Output is 0..65535 for
/// MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK, including negative origins.
pub fn normalize_uv(target: Rect, desktop: Rect, u: f32, v: f32) -> io::Result<[i32; 2]> {
    target.validate()?;
    desktop.validate()?;
    if !u.is_finite()
        || !v.is_finite()
        || !(0.0..=1.0).contains(&u)
        || !(0.0..=1.0).contains(&v)
        || target.left < desktop.left
        || target.top < desktop.top
        || target.right() > desktop.right()
        || target.bottom() > desktop.bottom()
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "UV or capture rectangle is outside virtual desktop",
        ));
    }
    let x = i64::from(target.left) + (f64::from(u) * f64::from(target.width - 1)).round() as i64;
    let y = i64::from(target.top) + (f64::from(v) * f64::from(target.height - 1)).round() as i64;
    Ok([
        ((x - i64::from(desktop.left)) as f64 * 65535.0 / f64::from((desktop.width - 1).max(1)))
            .round() as i32,
        ((y - i64::from(desktop.top)) as f64 * 65535.0 / f64::from((desktop.height - 1).max(1)))
            .round() as i32,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn negative_origin_virtual_desktop_and_primary_edges_are_correct() {
        let desktop = Rect {
            left: -1920,
            top: -200,
            width: 5360,
            height: 1640,
        };
        assert_eq!(normalize_uv(desktop, desktop, 0.0, 0.0).unwrap(), [0, 0]);
        assert_eq!(
            normalize_uv(desktop, desktop, 1.0, 1.0).unwrap(),
            [65535, 65535]
        );
        let primary = Rect {
            left: 0,
            top: 0,
            width: 3440,
            height: 1440,
        };
        let first = normalize_uv(primary, desktop, 0.0, 0.0).unwrap();
        let last = normalize_uv(primary, desktop, 1.0, 1.0).unwrap();
        assert!(first[0] > 0 && first[1] > 0);
        assert_eq!(last, [65535, 65535]);
        assert!(normalize_uv(primary, desktop, f32::NAN, 0.0).is_err());
        assert!(normalize_uv(
            Rect {
                left: -1921,
                ..primary
            },
            desktop,
            0.0,
            0.0
        )
        .is_err());
    }
    #[test]
    fn degenerate_and_overflowing_rectangles_are_rejected() {
        let rect = Rect {
            left: 0,
            top: 0,
            width: 1,
            height: 1,
        };
        assert_eq!(normalize_uv(rect, rect, 1.0, 1.0).unwrap(), [0, 0]);
        assert!(Rect { width: 0, ..rect }.validate().is_err());
        assert!(Rect {
            left: i32::MAX,
            width: 2,
            ..rect
        }
        .validate()
        .is_err());
    }
}
