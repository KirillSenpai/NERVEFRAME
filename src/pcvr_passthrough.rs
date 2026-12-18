// SPDX-License-Identifier: MIT OR Apache-2.0
use crate::renderer::ChromaKey;
use serde_json::Value;
use std::{fs::File, io::{self, Read}, path::Path};

const MAX_FILE_BYTES: u64 = 4096;

/// Threshold and softness use RGB Euclidean distance divided by sqrt(3).
pub(crate) fn load(path: Option<&Path>) -> ChromaKey {
    if let Some(path) = path {
        match read(path) {
            Ok(key) => return key,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => crate::log_message(
                5,
                &format!("pcvr_passthrough=config_default reason={:?}", error.kind()),
            ),
        }
    }
    default_key()
}

fn default_key() -> ChromaKey {
    ChromaKey {
        color: [0.0, 0.0, 1.0],
        threshold: 0.08,
        softness: 0.03,
    }
}

fn invalid_config() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid PCVR chroma key configuration")
}

fn read(path: &Path) -> io::Result<ChromaKey> {
    let mut bytes = Vec::new();
    File::open(path)?.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(invalid_config());
    }
    let value: Value = serde_json::from_slice(&bytes)?;
    parse(&value).ok_or_else(invalid_config)
}

fn parse(value: &Value) -> Option<ChromaKey> {
    if value["version"].as_u64()? != 1 {
        return None;
    }
    let rgb = value["keyRgb"].as_array()?;
    if rgb.len() != 3 {
        return None;
    }
    let mut color = [0.0; 3];
    for (component, value) in color.iter_mut().zip(rgb) {
        *component = u8::try_from(value.as_u64()?).ok()? as f32 / 255.0;
    }
    let threshold = value["threshold"].as_f64()?;
    let softness = value["softness"].as_f64()?;
    if !threshold.is_finite() || !(0.0..=0.8).contains(&threshold)
        || !softness.is_finite() || softness <= 0.0 || softness > 0.2
        || threshold + softness > 1.0 || (softness as f32) == 0.0
    {
        return None;
    }
    Some(ChromaKey { color, threshold: threshold as f32, softness: softness as f32 })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn valid() -> Value {
        json!({ "version": 1, "keyRgb": [0, 0, 255], "threshold": 0.08, "softness": 0.03 })
    }

    #[test]
    fn rgb_and_distance_configuration_preserve_display_units() {
        let key = parse(&valid()).unwrap();
        assert_eq!(key.color, default_key().color);
        assert_eq!(key.threshold, 0.08);
        assert_eq!(key.softness, 0.03);
        let mut limits = valid();
        limits["keyRgb"] = json!([255, 0, 255]);
        limits["threshold"] = json!(0.8);
        limits["softness"] = json!(0.2);
        let key = parse(&limits).unwrap();
        assert_eq!(key.color, [1.0, 0.0, 1.0]);
    }

    #[test]
    fn malformed_colors_and_degenerate_key_ranges_are_rejected() {
        for (field, bad) in [
            ("version", json!(2)),
            ("version", json!(1.0)),
            ("keyRgb", json!([0, 71])),
            ("keyRgb", json!([0, 71, 256])),
            ("keyRgb", json!([-1, 71, 187])),
            ("keyRgb", json!([0, 71.5, 187])),
            ("threshold", json!(-0.01)),
            ("threshold", json!(-1e-100)),
            ("threshold", json!(0.81)),
            ("threshold", json!(0.80000001)),
            ("threshold", json!(1e100)),
            ("softness", json!(0.0)),
            ("softness", json!(1e-100)),
            ("softness", json!(0.21)),
        ] {
            let mut value = valid();
            value[field] = bad;
            assert!(parse(&value).is_none(), "accepted invalid {field}");
        }
        let mut missing = valid();
        missing.as_object_mut().unwrap().remove("keyRgb");
        assert!(parse(&missing).is_none());
    }

    #[test]
    fn oversized_files_and_missing_files_use_default_key() {
        let path = std::env::temp_dir().join(format!(
            "nerveframe-chroma-settings-test-{}.json", std::process::id(),
        ));
        std::fs::write(&path, vec![b' '; MAX_FILE_BYTES as usize + 1]).unwrap();
        assert_eq!(read(&path).err().unwrap().kind(), io::ErrorKind::InvalidData);
        assert_eq!(load(Some(&path)).color, default_key().color);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(load(Some(&path)).color, default_key().color);
        assert_eq!(load(None).color, default_key().color);
    }
}
