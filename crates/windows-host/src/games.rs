// SPDX-License-Identifier: MIT OR Apache-2.0
//! Local SteamVR catalog and explicit launch requests from the OpenStreamXR host.

use crate::Result;
use openstreamxr_protocol::games::Reply;
use serde_json::{Value, json};
use std::{
    ffi::{OsString, c_void},
    fs::File,
    io::{self, Read},
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    str::Chars,
};

const STEAM_VR: App = App {
    id: 250820,
    name: "SteamVR",
};
// Steam app manifests describe installation, not whether an app supports VR.
const THE_LAB: App = App {
    id: 450390,
    name: "The Lab",
};
const VERIFIED_GAMES: &[App] = &[THE_LAB];

#[derive(Clone, Copy)]
struct App {
    id: u32,
    name: &'static str,
}

#[derive(Debug, PartialEq, Eq)]
enum Action {
    List,
    Launch(u32),
}

impl Action {
    fn parse(mut args: impl Iterator<Item = OsString>) -> io::Result<Self> {
        let command = args.next();
        let argument = args.next();
        let command = command.as_deref().and_then(|value| value.to_str());
        let argument = argument.as_deref().and_then(|value| value.to_str());
        if args.next().is_none() {
            match (command, argument) {
                (Some("list"), Some("--json")) => return Ok(Self::List),
                (Some("launch"), Some(id)) if id.bytes().all(|byte| byte.is_ascii_digit()) => {
                    if let Ok(id) = id.parse() {
                        return Ok(Self::Launch(id));
                    }
                }
                _ => {}
            }
        }
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "usage: openstreamxr-host games list --json | games launch <numeric-app-id>",
        ))
    }
}

pub fn run(args: impl Iterator<Item = OsString>) -> Result<()> {
    let action = Action::parse(args)?;
    let steam = Steam::discover();
    match action {
        Action::List => println!("{}", catalog(steam.as_ref())),
        Action::Launch(id) => {
            // Each argument is separate. Steam owns authentication, updates, and game launch.
            launch_command(steam.as_ref(), id)?.spawn()?;
        }
    }
    Ok(())
}

fn catalog(steam: Option<&Steam>) -> Value {
    let entry = |app: App| {
        json!({
            "appId": app.id,
            "name": app.name,
            "installed": steam.is_some_and(|steam| steam.installed(app.id)),
        })
    };
    json!({ "runtime": entry(STEAM_VR), "games": VERIFIED_GAMES.iter().copied().map(entry).collect::<Vec<_>>() })
}

fn launch_command(steam: Option<&Steam>, id: u32) -> io::Result<Command> {
    let app = std::iter::once(STEAM_VR)
        .chain(VERIFIED_GAMES.iter().copied())
        .find(|app| app.id == id)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "app is outside the verified SteamVR catalog",
            )
        })?;
    let steam = check_installation(steam, app).map_err(|missing| {
        let message = match missing {
            Missing::Steam => "Steam installation not found".into(),
            Missing::SteamVr => "SteamVR is not installed".into(),
            Missing::Game => format!("{} is not installed", app.name),
        };
        io::Error::new(io::ErrorKind::NotFound, message)
    })?;
    Ok(steam_launch(steam, app))
}

enum Missing {
    Steam,
    SteamVr,
    Game,
}

fn check_installation(steam: Option<&Steam>, app: App) -> std::result::Result<&Steam, Missing> {
    let steam = steam.ok_or(Missing::Steam)?;
    if !steam.installed(STEAM_VR.id) {
        return Err(Missing::SteamVr);
    }
    if app.id != STEAM_VR.id && !steam.installed(app.id) {
        return Err(Missing::Game);
    }
    Ok(steam)
}

fn steam_launch(steam: &Steam, app: App) -> Command {
    let mut command = Command::new(&steam.executable);
    command
        .arg("-applaunch")
        .arg(app.id.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

pub(super) struct TheLabCommands {
    pub(super) start_steamvr: Command,
    pub(super) start_game: Command,
}

/// Revalidate the locally installed runtime and game before each remote operation.
pub(super) fn prepare_the_lab() -> std::result::Result<TheLabCommands, Reply> {
    let steam = Steam::discover();
    let steam = check_installation(steam.as_ref(), THE_LAB).map_err(|missing| match missing {
        Missing::Steam => Reply::SteamMissing,
        Missing::SteamVr => Reply::SteamVrMissing,
        Missing::Game => Reply::TheLabMissing,
    })?;
    Ok(TheLabCommands {
        start_steamvr: steam_launch(steam, STEAM_VR),
        start_game: steam_launch(steam, THE_LAB),
    })
}

struct Steam {
    executable: PathBuf,
    libraries: Vec<PathBuf>,
}

impl Steam {
    fn discover() -> Option<Self> {
        const HKCU: isize = 0x8000_0001_u32 as i32 as isize;
        const HKLM: isize = 0x8000_0002_u32 as i32 as isize;
        const WOW64_32: u32 = 0x0002_0000;
        [
            (HKCU, "SteamPath", 0),
            (HKLM, "InstallPath", WOW64_32),
            (HKLM, "InstallPath", 0),
        ]
        .into_iter()
        .filter_map(|(key, name, flags)| steam_registry_path(key, name, flags))
        .find_map(|root| Self::from_root(&root))
    }

    fn from_root(root: &Path) -> Option<Self> {
        if !root.is_absolute() {
            return None;
        }
        let executable = root.join("steam.exe").canonicalize().ok()?;
        if !executable.is_file() || executable.parent()? != root.canonicalize().ok()? {
            return None;
        }

        let mut libraries = vec![root.to_path_buf()];
        if let Some(config) = read_key_values(&root.join("steamapps/libraryfolders.vdf"))
            && let Some(ValueNode::Object(folders)) = lookup(&config, "libraryfolders")
        {
            for (key, folder) in folders {
                if key.parse::<u32>().is_err() {
                    continue;
                }
                let path = match folder {
                    ValueNode::Object(fields) => lookup(fields, "path").and_then(ValueNode::text),
                    ValueNode::Text(path) => Some(path.as_str()),
                };
                if let Some(path) = path.map(Path::new)
                    && path.is_absolute()
                    && !libraries.iter().any(|known| known == path)
                {
                    libraries.push(path.to_path_buf());
                }
            }
        }
        Some(Self {
            executable,
            libraries,
        })
    }

    fn installed(&self, id: u32) -> bool {
        self.libraries
            .iter()
            .any(|library| installed_in(library, id))
    }
}

fn installed_in(library: &Path, id: u32) -> bool {
    let steamapps = library.join("steamapps");
    let Some(manifest) = read_key_values(&steamapps.join(format!("appmanifest_{id}.acf"))) else {
        return false;
    };
    let Some(ValueNode::Object(state)) = lookup(&manifest, "AppState") else {
        return false;
    };
    let field = |key| lookup(state, key).and_then(ValueNode::text);
    let matching_id = field("appid").and_then(|id| id.parse().ok()) == Some(id);
    let fully_installed = field("StateFlags")
        .and_then(|flags| flags.parse::<u32>().ok())
        .is_some_and(|flags| flags & 4 != 0);
    matching_id
        && fully_installed
        && field("installdir").is_some_and(|directory| {
            let path = Path::new(directory);
            // Steam app installation names are one directory component, relative to common.
            path.file_name() == Some(path.as_os_str())
                && !directory.ends_with(['.', ' '])
                && steamapps.join("common").join(path).is_dir()
        })
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegGetValueW(
        key: isize,
        subkey: *const u16,
        name: *const u16,
        flags: u32,
        value_type: *mut u32,
        data: *mut c_void,
        size: *mut u32,
    ) -> i32;
}

fn steam_registry_path(key: isize, name: &str, flags: u32) -> Option<PathBuf> {
    const STRING_TYPES: u32 = 0x0000_0002 | 0x0000_0004;
    let subkey: Vec<_> = r"Software\Valve\Steam".encode_utf16().chain([0]).collect();
    let name: Vec<_> = name.encode_utf16().chain([0]).collect();
    let mut value = vec![0_u16; 32_768];
    let mut size = (value.len() * size_of::<u16>()) as u32;
    // The UTF-16 names are NUL terminated; size describes the writable value buffer in bytes.
    let result = unsafe {
        RegGetValueW(
            key,
            subkey.as_ptr(),
            name.as_ptr(),
            flags | STRING_TYPES,
            std::ptr::null_mut(),
            value.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if result != 0 {
        return None;
    }
    let end = value.iter().position(|&unit| unit == 0)?;
    Some(OsString::from_wide(&value[..end]).into())
}

enum ValueNode {
    Object(Vec<(String, ValueNode)>),
    Text(String),
}

impl ValueNode {
    fn text(&self) -> Option<&str> {
        match self {
            Self::Text(value) => Some(value),
            Self::Object(_) => None,
        }
    }
}

fn lookup<'a>(fields: &'a [(String, ValueNode)], key: &str) -> Option<&'a ValueNode> {
    fields
        .iter()
        .find(|(field, _)| field.eq_ignore_ascii_case(key))
        .map(|(_, value)| value)
}

fn read_key_values(path: &Path) -> Option<Vec<(String, ValueNode)>> {
    const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
    let mut input = String::new();
    File::open(path)
        .ok()?
        .take(MAX_FILE_BYTES + 1)
        .read_to_string(&mut input)
        .ok()?;
    if input.len() as u64 > MAX_FILE_BYTES {
        return None;
    }
    let input = input.strip_prefix('\u{feff}').unwrap_or(&input);
    parse_object(&mut input.chars().peekable(), 0)
}

enum Token {
    Text(String),
    Open,
    Close,
    End,
}

fn parse_object(
    chars: &mut std::iter::Peekable<Chars<'_>>,
    depth: usize,
) -> Option<Vec<(String, ValueNode)>> {
    if depth > 16 {
        return None;
    }
    let mut fields = Vec::new();
    loop {
        let key = match next_token(chars)? {
            Token::Text(key) => key,
            Token::End if depth == 0 => return Some(fields),
            Token::Close if depth != 0 => return Some(fields),
            _ => return None,
        };
        let value = match next_token(chars)? {
            Token::Text(value) => ValueNode::Text(value),
            Token::Open => ValueNode::Object(parse_object(chars, depth + 1)?),
            _ => return None,
        };
        fields.push((key, value));
    }
}

fn next_token(chars: &mut std::iter::Peekable<Chars<'_>>) -> Option<Token> {
    loop {
        match chars.next() {
            None => return Some(Token::End),
            Some(c) if c.is_whitespace() => {}
            Some('/') if chars.next_if_eq(&'/').is_some() => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }
            }
            Some('{') => return Some(Token::Open),
            Some('}') => return Some(Token::Close),
            Some('"') => {
                let mut text = String::new();
                loop {
                    match chars.next()? {
                        '"' => return Some(Token::Text(text)),
                        '\\' if matches!(chars.peek(), Some('\\' | '"')) => {
                            text.push(chars.next()?)
                        }
                        c => text.push(c),
                    }
                }
            }
            Some(c) => {
                let mut text = String::from(c);
                while let Some(c) =
                    chars.next_if(|c| !c.is_whitespace() && !matches!(c, '{' | '}' | '"'))
                {
                    text.push(c);
                }
                return Some(Token::Text(text));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        sync::atomic::{AtomicU64, Ordering},
        time::{SystemTime, UNIX_EPOCH},
    };

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            static SEQUENCE: AtomicU64 = AtomicU64::new(0);
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!(
                "openstreamxr-steam-{}-{now}-{sequence}",
                std::process::id()
            ));
            fs::create_dir(&root).unwrap();
            let fixture = Self(root);
            fs::create_dir_all(fixture.primary().join("steamapps/common")).unwrap();
            fs::create_dir_all(fixture.secondary().join("steamapps/common")).unwrap();
            fs::write(fixture.primary().join("steam.exe"), []).unwrap();
            let escaped_secondary = fixture.secondary().to_str().unwrap().replace('\\', "\\\\");
            fs::write(fixture.primary().join("steamapps/libraryfolders.vdf"), format!(
                "\u{feff}\"libraryfolders\" {{\n// app IDs under apps are only a cache\n\"1\" {{\"path\" \"{escaped_secondary}\" \"apps\" {{\"450390\" \"1\"}}}}\n}}"
            )).unwrap();
            fixture
        }

        fn primary(&self) -> PathBuf {
            self.0.join("Steam")
        }

        fn secondary(&self) -> PathBuf {
            self.0.join("Second Library")
        }

        fn steam(&self) -> Steam {
            Steam::from_root(&self.primary()).unwrap()
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn manifest(library: &Path, id: u32, contents: impl AsRef<[u8]>) {
        fs::write(
            library.join(format!("steamapps/appmanifest_{id}.acf")),
            contents,
        )
        .unwrap();
    }

    fn installed(library: &Path, id: u32, directory: &str) {
        fs::create_dir(library.join("steamapps/common").join(directory)).unwrap();
        manifest(
            library,
            id,
            format!(
                r#""AppState" {{ "appid" "{id}" "StateFlags" "4" "installdir" "{directory}" }}"#
            ),
        );
    }

    #[test]
    fn lists_verified_installs_across_steam_libraries() {
        let fixture = Fixture::new();
        installed(&fixture.primary(), STEAM_VR.id, "SteamVR");
        installed(&fixture.secondary(), 450390, "The Lab");
        installed(&fixture.secondary(), 1234, "Flat game");
        assert_eq!(
            catalog(Some(&fixture.steam())),
            json!({
                "runtime": {"appId": 250820, "name": "SteamVR", "installed": true},
                "games": [{"appId": 450390, "name": "The Lab", "installed": true}],
            })
        );
    }

    #[test]
    fn ignores_missing_invalid_and_incomplete_manifests() {
        let fixture = Fixture::new();
        let steam = fixture.steam();
        assert_eq!(catalog(None)["runtime"]["installed"], false);
        assert_eq!(catalog(Some(&steam))["games"][0]["installed"], false);

        fs::create_dir(fixture.secondary().join("steamapps/common/The Lab")).unwrap();
        for contents in [
            r#""AppState" { "appid" "450390" "StateFlags" "4" "installdir" "The Lab""#,
            r#""AppState" { "appid" "999" "StateFlags" "4" "installdir" "The Lab" }"#,
            r#""AppState" { "appid" "450390" "StateFlags" "2" "installdir" "The Lab" }"#,
            r#""AppState" { "appid" "450390" "StateFlags" "4" "installdir" "Missing" }"#,
            r#""AppState" { "appid" "450390" "StateFlags" "4" "installdir" "../common" }"#,
        ] {
            manifest(&fixture.secondary(), 450390, contents);
            assert!(!steam.installed(450390), "{contents}");
        }
    }

    #[test]
    fn launch_uses_only_verified_installed_ids_and_a_fixed_command() {
        for args in [
            vec!["launch", "-450390"],
            vec!["launch", "4294967296"],
            vec!["launch", "450390", "-other"],
            vec!["launch", "steam://run/450390"],
        ] {
            assert!(Action::parse(args.into_iter().map(OsString::from)).is_err());
        }
        assert_eq!(
            Action::parse(["launch", "450390"].into_iter().map(OsString::from)).unwrap(),
            Action::Launch(450390)
        );
        let fixture = Fixture::new();
        let steam = fixture.steam();
        assert!(launch_command(Some(&steam), 1234).is_err());
        assert!(
            launch_command(Some(&steam), 450390)
                .unwrap_err()
                .to_string()
                .contains("SteamVR")
        );
        installed(&fixture.primary(), STEAM_VR.id, "SteamVR");
        assert!(
            launch_command(Some(&steam), 450390)
                .unwrap_err()
                .to_string()
                .contains("The Lab")
        );
        installed(&fixture.secondary(), 450390, "The Lab");

        let command = launch_command(Some(&steam), 450390).unwrap();
        assert_eq!(command.get_program(), steam.executable.as_os_str());
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            ["-applaunch", "450390"]
        );
    }
}
