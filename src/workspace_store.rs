// SPDX-License-Identifier: MIT OR Apache-2.0

use openstreamxr_desktop_interaction::{PlacementMode, Quat, RigidPose, Vec3};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex},
    thread::{self, JoinHandle},
};

const VERSION: u64 = 1;
const MAX_FILE_BYTES: u64 = 4096;
const MAX_COORDINATE_M: f32 = 100.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Workspace {
    pub room_requested: bool,
    pub reduce_motion: bool,
    pub muted: bool,
    pub hud: bool,
    pub anchor_id: Option<[u8; 16]>,
    pub screen: Option<SavedScreen>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SavedScreen {
    pub relative: RigidPose,
    pub mode: PlacementMode,
    pub scale: f32,
    pub in_room: Option<RigidPose>,
}

pub(crate) struct WorkspaceStore {
    state: Workspace,
    writer: Option<Writer>,
}

impl WorkspaceStore {
    pub(crate) fn new(path: Option<PathBuf>) -> Self {
        let Some(path) = path else {
            return Self {
                state: Workspace::default(),
                writer: None,
            };
        };
        let state = match load(&path) {
            Ok(state) => state,
            Err(error) => {
                if error.kind() != io::ErrorKind::NotFound {
                    crate::log_message(5, &format!("desktop_workspace=load_failed error={error}"));
                }
                Workspace::default()
            }
        };
        let writer = Writer::start(path)
            .map_err(|error| {
                crate::log_message(5, &format!("desktop_workspace=writer_failed error={error}"));
            })
            .ok();
        Self { state, writer }
    }

    pub(crate) fn state(&self) -> Workspace {
        self.state
    }

    pub(crate) fn update(&mut self, state: Workspace) {
        if state == self.state {
            return;
        }
        if !state.valid() {
            crate::log_message(5, "desktop_workspace=invalid_update");
            return;
        }
        self.state = state;
        if let Some(writer) = &self.writer {
            writer.submit(state);
        }
    }
}

impl Workspace {
    fn valid(self) -> bool {
        self.screen.is_none_or(|screen| {
            valid_pose(screen.relative)
                && screen.scale.is_finite()
                && screen.scale > 0.0
                && screen.in_room.is_none_or(|pose| {
                    self.anchor_id.is_some()
                        && screen.mode == PlacementMode::WorldAnchored
                        && valid_pose(pose)
                })
        })
    }

    fn from_json(value: &Value) -> Option<Self> {
        if value["version"].as_u64()? != VERSION {
            return None;
        }
        let anchor_id = optional(&value["anchor_id"], |id| {
            array(id, |item| u8::try_from(item.as_u64()?).ok())
        })?;
        let screen = optional(&value["screen"], |screen| {
            Some(SavedScreen {
                relative: parse_pose(&screen["relative"])?,
                mode: match screen["mode"].as_str()? {
                    "world" => PlacementMode::WorldAnchored,
                    "head_follow" => PlacementMode::HeadFollow,
                    _ => return None,
                },
                scale: screen["scale"].as_f64()? as f32,
                in_room: optional(&screen["in_room"], parse_pose)?,
            })
        })?;
        let workspace = Self {
            room_requested: value["room_requested"].as_bool()?,
            reduce_motion: value["reduce_motion"].as_bool().unwrap_or(false),
            muted: value["muted"].as_bool().unwrap_or(false),
            hud: value["hud"].as_bool().unwrap_or(false),
            anchor_id,
            screen,
        };
        workspace.valid().then_some(workspace)
    }

    fn to_json(self) -> Value {
        let screen = self.screen.map(|screen| {
            json!({
                "relative": pose_json(screen.relative),
                "mode": match screen.mode {
                    PlacementMode::WorldAnchored => "world",
                    PlacementMode::HeadFollow => "head_follow",
                },
                "scale": screen.scale,
                "in_room": screen.in_room.map(pose_json),
            })
        });
        json!({
            "version": VERSION,
            "room_requested": self.room_requested,
            "reduce_motion": self.reduce_motion,
            "muted": self.muted,
            "hud": self.hud,
            "anchor_id": self.anchor_id,
            "screen": screen,
        })
    }
}

fn valid_pose(pose: RigidPose) -> bool {
    pose.validate().is_ok() && pose.position_m.abs().max_element() <= MAX_COORDINATE_M
}

fn optional<T>(value: &Value, parse: impl FnOnce(&Value) -> Option<T>) -> Option<Option<T>> {
    if value.is_null() {
        Some(None)
    } else {
        parse(value).map(Some)
    }
}

fn array<T: Copy + Default, const N: usize>(
    value: &Value,
    parse: impl Fn(&Value) -> Option<T>,
) -> Option<[T; N]> {
    let items = value.as_array()?;
    if items.len() != N {
        return None;
    }
    let mut result = [T::default(); N];
    for (out, item) in result.iter_mut().zip(items) {
        *out = parse(item)?;
    }
    Some(result)
}

fn parse_pose(value: &Value) -> Option<RigidPose> {
    let number = |item: &Value| Some(item.as_f64()? as f32);
    let position = Vec3::from_array(array(&value["position_m"], number)?);
    let orientation = Quat::from_array(array(&value["orientation_xyzw"], number)?);
    RigidPose::new(position, orientation).ok()
}

fn pose_json(pose: RigidPose) -> Value {
    json!({
        "position_m": pose.position_m.to_array(),
        "orientation_xyzw": pose.orientation.to_array(),
    })
}

fn load(path: &Path) -> io::Result<Workspace> {
    let mut contents = Vec::new();
    File::open(path)?
        .take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut contents)?;
    if contents.len() as u64 > MAX_FILE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "workspace file exceeds size limit",
        ));
    }
    let value = serde_json::from_slice(&contents)?;
    Workspace::from_json(&value).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "unsupported or invalid workspace",
        )
    })
}

fn save(path: &Path, state: Workspace) -> io::Result<()> {
    let temporary = path.with_extension("json.tmp");
    let mut file = File::create(&temporary)?;
    serde_json::to_writer(&mut file, &state.to_json())?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    drop(file);
    fs::rename(temporary, path)?;
    #[cfg(unix)]
    if let Some(parent) = path.parent() {
        File::open(parent)?.sync_all()?;
    }
    Ok(())
}

#[derive(Default)]
struct Pending {
    latest: Option<Workspace>,
    stopping: bool,
}

struct Writer {
    pending: Arc<(Mutex<Pending>, Condvar)>,
    worker: Option<JoinHandle<()>>,
}

impl Writer {
    fn start(path: PathBuf) -> io::Result<Self> {
        let pending = Arc::new((Mutex::new(Pending::default()), Condvar::new()));
        let queue = Arc::clone(&pending);
        let worker = thread::Builder::new()
            .name("desktop-workspace".into())
            .spawn(move || {
                let (lock, wake) = &*queue;
                loop {
                    let next = {
                        let pending = lock.lock().unwrap();
                        let mut pending = wake
                            .wait_while(pending, |p| p.latest.is_none() && !p.stopping)
                            .unwrap();
                        pending.latest.take()
                    };
                    let Some(state) = next else {
                        break;
                    };
                    if let Err(error) = save(&path, state) {
                        crate::log_message(
                            5,
                            &format!("desktop_workspace=save_failed error={error}"),
                        );
                    }
                }
            })?;
        Ok(Self {
            pending,
            worker: Some(worker),
        })
    }

    fn submit(&self, state: Workspace) {
        let (lock, wake) = &*self.pending;
        lock.lock().unwrap().latest = Some(state);
        wake.notify_one();
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        let (lock, wake) = &*self.pending;
        lock.lock().unwrap().stopping = true;
        wake.notify_one();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn workspace(scale: f32) -> Workspace {
        Workspace {
            room_requested: true,
            reduce_motion: true,
            muted: true,
            hud: true,
            anchor_id: Some([42; 16]),
            screen: Some(SavedScreen {
                relative: RigidPose::new(Vec3::new(0.25, 0.75, -2.0), Quat::IDENTITY).unwrap(),
                mode: PlacementMode::WorldAnchored,
                scale,
                in_room: Some(RigidPose::IDENTITY),
            }),
        }
    }

    #[test]
    fn older_workspaces_keep_screen_placement_with_default_interface_preferences() {
        let mut old = workspace(1.0).to_json();
        for key in ["reduce_motion", "muted", "hud"] {
            old.as_object_mut().unwrap().remove(key);
        }
        let loaded = Workspace::from_json(&old).unwrap();
        assert_eq!(loaded.screen, workspace(1.0).screen);
        assert!(loaded.room_requested);
        assert!(!loaded.reduce_motion && !loaded.muted && !loaded.hud);
    }

    #[test]
    fn round_trip_rejects_invalid_pose_and_anchor_combinations() {
        let original = workspace(1.25);
        assert_eq!(Workspace::from_json(&original.to_json()), Some(original));
        let mut malformed = original.to_json();
        malformed["anchor_id"] = Value::Null;
        assert_eq!(Workspace::from_json(&malformed), None);
        let mut malformed = original.to_json();
        malformed["screen"]["mode"] = json!("head_follow");
        assert_eq!(Workspace::from_json(&malformed), None);
        let mut malformed = original.to_json();
        malformed["screen"]["relative"]["orientation_xyzw"] = json!([0, 0, 0, 0]);
        assert_eq!(Workspace::from_json(&malformed), None);
        let mut malformed = original.to_json();
        malformed["screen"]["scale"] = json!(-1);
        assert_eq!(Workspace::from_json(&malformed), None);
    }

    #[test]
    fn writer_flushes_latest_state_and_corrupt_file_defaults() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "nerveframe-workspace-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("desktop-workspace.json");
        fs::write(&path, vec![b' '; MAX_FILE_BYTES as usize + 1]).unwrap();
        {
            let mut store = WorkspaceStore::new(Some(path.clone()));
            assert_eq!(store.state(), Workspace::default());
            for value in 1..=20 {
                store.update(workspace(value as f32 / 10.0));
            }
            assert_eq!(store.state(), workspace(2.0));
        }
        assert_eq!(load(&path).unwrap(), workspace(2.0));
        assert!(!path.with_extension("json.tmp").exists());
        fs::remove_file(path).unwrap();
        fs::remove_dir(directory).unwrap();
    }
}
