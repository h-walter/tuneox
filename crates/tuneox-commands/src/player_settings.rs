//! Player settings ("My Settings"): quantize, auto cue, jog mode, tempo
//! range and the rest, and how players show the stick (waveform colour, key
//! display). TuneOx's own are kept next to the library in
//! `player-settings.json` and written to every stick TuneOx exports to; one
//! stick's can be set by themselves, and exports then leave those alone.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_pioneer::settings::{self, FIELDS};

use crate::export_usb::{remove_apple_double, write_atomic};
use crate::{Command, Context, Effect, Error, Result};

const FILE: &str = "player-settings.json";
/// On a stick: the names of the settings chosen for that stick.
const STICK_FILE: &str = "PIONEER/TuneOx/settings.json";

fn file(ctx: &Context) -> Option<PathBuf> {
    Some(ctx.library_path.as_ref()?.parent()?.join(FILE))
}

/// The settings set in TuneOx (only the ones changed), if any were.
pub(crate) fn saved(ctx: &Context) -> Result<Option<BTreeMap<String, String>>> {
    let Some(path) = file(ctx).filter(|p| p.is_file()) else {
        return Ok(None);
    };
    let text = std::fs::read_to_string(&path)?;
    serde_json::from_str(&text)
        .map(Some)
        .map_err(|e| Error::InvalidInput(format!("{}: {e}", path.display())))
}

/// Sets `values` in the settings files in a stick's `PIONEER` folder. The
/// stick's other settings stay as they are.
fn write_to_stick(root: &Path, values: &BTreeMap<String, String>) -> Result<()> {
    let dir = root.join("PIONEER");
    let files = settings::files(values, |f| std::fs::read(dir.join(f.name())).ok())
        .map_err(Error::InvalidInput)?;
    std::fs::create_dir_all(&dir)?;
    for (name, bytes) in files {
        if std::fs::read(dir.join(name)).is_ok_and(|now| now == bytes) {
            continue;
        }
        write_atomic(&dir.join(name), &bytes)?;
        remove_apple_double(root, &format!("/PIONEER/{name}"));
    }
    Ok(())
}

/// The settings chosen for this stick alone.
fn own(root: &Path) -> BTreeSet<String> {
    std::fs::read(root.join(STICK_FILE))
        .ok()
        .and_then(|d| serde_json::from_slice(&d).ok())
        .unwrap_or_default()
}

/// Writes TuneOx's settings to a stick being exported to, if any are set,
/// except the ones chosen for the stick itself.
pub(crate) fn export_to_stick(ctx: &Context, root: &Path) -> Result<()> {
    let Some(mut values) = saved(ctx)? else {
        return Ok(());
    };
    let own = own(root);
    values.retain(|name, _| !own.contains(name));
    write_to_stick(root, &values)
}

/// Sets `values` on this stick only.
fn set_on_stick(root: &Path, values: &BTreeMap<String, String>) -> Result<()> {
    if !root.is_dir() {
        return Err(Error::NotFound(format!(
            "{} (is the stick still plugged in?)",
            root.display()
        )));
    }
    write_to_stick(root, values)?;
    let mut names = own(root);
    let before = names.len();
    names.extend(values.keys().cloned());
    if names.len() > before {
        let file = root.join(STICK_FILE);
        std::fs::create_dir_all(file.parent().expect("in a folder"))?;
        let text = serde_json::to_vec(&names).map_err(|e| Error::InvalidInput(e.to_string()))?;
        write_atomic(&file, &text)?;
        remove_apple_double(root, &format!("/{STICK_FILE}"));
    }
    Ok(())
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetPlayerSettingsInput {
    /// A stick's mount path, to read the settings on it instead of TuneOx's.
    #[serde(default)]
    pub path: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct PlayerSetting {
    pub name: String,
    /// "display" (DEVSETTING: how players show the stick), "player"
    /// (MYSETTING, MYSETTING2) or "mixer" (DJMMYSETTING).
    pub group: String,
    pub value: String,
    pub options: Vec<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct PlayerSettings {
    pub settings: Vec<PlayerSetting>,
}

pub struct GetPlayerSettings;

impl Command for GetPlayerSettings {
    const NAME: &'static str = "get_player_settings";
    const DESCRIPTION: &'static str = "Lists the display settings (waveform color, playhead position and divisions, overview type, key display), player and mixer settings (My Settings: quantize, auto cue, jog mode, tempo range, fader curves...) with each one's value and options: TuneOx's, which exports write to sticks, or with path, the ones on a stick.";
    const EFFECT: Effect = Effect::Read;
    type Input = GetPlayerSettingsInput;
    type Output = PlayerSettings;

    fn run(ctx: &mut Context, i: Self::Input) -> Result<PlayerSettings> {
        let mut values = settings::defaults();
        match i.path {
            Some(path) => {
                for f in FIELDS {
                    let data = std::fs::read(Path::new(&path).join("PIONEER").join(f.file.name()));
                    if let Some(v) = data
                        .ok()
                        .as_deref()
                        .and_then(settings::body)
                        .and_then(|b| f.get(b))
                    {
                        values.insert(f.name.into(), v.into());
                    }
                }
            }
            None => values.extend(saved(ctx)?.unwrap_or_default()),
        }
        Ok(PlayerSettings {
            settings: FIELDS
                .iter()
                .map(|f| PlayerSetting {
                    name: f.name.into(),
                    group: match f.file {
                        settings::File::Dev => "display",
                        settings::File::Djm => "mixer",
                        settings::File::My | settings::File::My2 => "player",
                    }
                    .into(),
                    value: values[f.name].clone(),
                    options: f.choices().map(String::from).collect(),
                })
                .collect(),
        })
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetPlayerSettingsInput {
    /// Settings to change, by name, e.g. {"quantize": "off", "tempo_range": "16%"}.
    pub settings: BTreeMap<String, String>,
    /// A stick's mount path (from `list_devices`), to change them on that
    /// stick only, right away. Later exports leave them as set there.
    #[serde(default)]
    pub path: Option<String>,
}

pub struct SetPlayerSettings;

impl Command for SetPlayerSettings {
    const NAME: &'static str = "set_player_settings";
    const DESCRIPTION: &'static str = "Changes display, player and mixer settings (names and options from get_player_settings). With path, writes them to that USB stick right away, for that stick only; without, they're TuneOx's own, which every export writes to the stick except where the stick has its own. Players load them when the stick goes in.";
    const EFFECT: Effect = Effect::Edit;
    type Input = SetPlayerSettingsInput;
    type Output = PlayerSettings;

    fn run(ctx: &mut Context, i: Self::Input) -> Result<PlayerSettings> {
        if let Some(path) = i.path {
            set_on_stick(Path::new(&path), &i.settings)?;
            return GetPlayerSettings::run(ctx, GetPlayerSettingsInput { path: Some(path) });
        }
        let path = file(ctx).ok_or_else(|| {
            Error::InvalidInput(
                "this library isn't saved in a folder, so it can't keep player settings".into(),
            )
        })?;
        let mut values = saved(ctx)?.unwrap_or_default();
        values.extend(i.settings);
        settings::files(&values, |_| None).map_err(Error::InvalidInput)?;
        let text = serde_json::to_string_pretty(&values)
            .map_err(|e| Error::InvalidInput(e.to_string()))?;
        write_atomic(&path, text.as_bytes())?;
        GetPlayerSettings::run(ctx, GetPlayerSettingsInput { path: None })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_are_kept_and_reach_the_stick() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("library.db");
        let mut ctx = Context::new(tuneox_library::Library::open(&lib).unwrap(), Some(lib));
        let value = |s: &PlayerSettings, n: &str| {
            s.settings
                .iter()
                .find(|x| x.name == n)
                .unwrap()
                .value
                .clone()
        };
        let got = GetPlayerSettings::run(&mut ctx, GetPlayerSettingsInput { path: None }).unwrap();
        assert_eq!(value(&got, "jog_mode"), "vinyl");
        let set = |v: &str| SetPlayerSettingsInput {
            settings: BTreeMap::from([("jog_mode".into(), v.into())]),
            path: None,
        };
        assert!(SetPlayerSettings::run(&mut ctx, set("spin")).is_err());
        let got = SetPlayerSettings::run(&mut ctx, set("cdj")).unwrap();
        assert_eq!(value(&got, "jog_mode"), "cdj");

        let stick = tmp.path().join("STICK");
        export_to_stick(&ctx, &stick).unwrap();
        let on_stick = GetPlayerSettings::run(
            &mut ctx,
            GetPlayerSettingsInput {
                path: Some(stick.display().to_string()),
            },
        )
        .unwrap();
        assert_eq!(value(&on_stick, "jog_mode"), "cdj");
        assert_eq!(value(&on_stick, "quantize"), "on");
        assert!(!stick.join("PIONEER/DEVSETTING.DAT").exists());

        // Set on the stick itself: there at once, and exports leave it be.
        let on = |stick: &Path, name: &str, v: &str| SetPlayerSettingsInput {
            settings: BTreeMap::from([(name.into(), v.into())]),
            path: Some(stick.display().to_string()),
        };
        SetPlayerSettings::run(&mut ctx, on(&stick, "waveform_color", "rgb")).unwrap();
        SetPlayerSettings::run(&mut ctx, on(&stick, "key_display", "alphanumeric")).unwrap();
        let got = SetPlayerSettings::run(&mut ctx, on(&stick, "jog_mode", "vinyl")).unwrap();
        assert_eq!(value(&got, "waveform_color"), "rgb");
        SetPlayerSettings::run(
            &mut ctx,
            SetPlayerSettingsInput {
                settings: BTreeMap::from([
                    ("quantize".into(), "off".into()),
                    ("waveform_color".into(), "3band".into()),
                    ("waveform_position".into(), "left".into()),
                ]),
                path: None,
            },
        )
        .unwrap();
        export_to_stick(&ctx, &stick).unwrap();
        let path = Some(stick.display().to_string());
        let got = GetPlayerSettings::run(&mut ctx, GetPlayerSettingsInput { path }).unwrap();
        assert_eq!(value(&got, "jog_mode"), "vinyl");
        assert_eq!(value(&got, "waveform_color"), "rgb");
        assert_eq!(value(&got, "key_display"), "alphanumeric");
        assert_eq!(value(&got, "quantize"), "off", "not chosen for the stick");
        assert_eq!(value(&got, "waveform_position"), "left");

        let gone = tmp.path().join("GONE");
        assert!(SetPlayerSettings::run(&mut ctx, on(&gone, "jog_mode", "cdj")).is_err());
        assert!(!gone.exists());
    }
}
