//! Player settings ("My Settings"): quantize, auto cue, jog mode, tempo
//! range and the rest, kept next to the library in `player-settings.json`
//! and written to every stick TuneOx exports to, where players load them.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_pioneer::settings::{self, FIELDS};

use crate::export_usb::write_atomic;
use crate::{Command, Context, Effect, Error, Result};

const FILE: &str = "player-settings.json";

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

/// Writes the settings files into a stick's `PIONEER` folder.
pub(crate) fn write_to_stick(root: &Path, values: &BTreeMap<String, String>) -> Result<()> {
    let dir = root.join("PIONEER");
    std::fs::create_dir_all(&dir)?;
    for (name, bytes) in settings::files(values).map_err(Error::InvalidInput)? {
        write_atomic(&dir.join(name), &bytes)?;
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
    /// "player" (MYSETTING, MYSETTING2) or "mixer" (DJMMYSETTING).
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
    const DESCRIPTION: &'static str = "Lists the player and mixer settings (My Settings: quantize, auto cue, jog mode, tempo range, fader curves...) with each one's value and options: TuneOx's, which exports write to sticks, or with path, the ones on a stick.";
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
                    group: if f.file == settings::File::Djm {
                        "mixer"
                    } else {
                        "player"
                    }
                    .into(),
                    value: values[f.name].clone(),
                    options: f.options.iter().map(|o| o.to_string()).collect(),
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
}

pub struct SetPlayerSettings;

impl Command for SetPlayerSettings {
    const NAME: &'static str = "set_player_settings";
    const DESCRIPTION: &'static str = "Changes player and mixer settings (names and options from get_player_settings). Every export writes them to the stick, where players load them.";
    const EFFECT: Effect = Effect::Edit;
    type Input = SetPlayerSettingsInput;
    type Output = PlayerSettings;

    fn run(ctx: &mut Context, i: Self::Input) -> Result<PlayerSettings> {
        let path = file(ctx).ok_or_else(|| {
            Error::InvalidInput(
                "this library isn't saved in a folder, so it can't keep player settings".into(),
            )
        })?;
        let mut values = saved(ctx)?.unwrap_or_default();
        values.extend(i.settings);
        settings::files(&values).map_err(Error::InvalidInput)?;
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
        };
        assert!(SetPlayerSettings::run(&mut ctx, set("spin")).is_err());
        let got = SetPlayerSettings::run(&mut ctx, set("cdj")).unwrap();
        assert_eq!(value(&got, "jog_mode"), "cdj");

        let stick = tmp.path().join("STICK");
        write_to_stick(&stick, &saved(&ctx).unwrap().unwrap()).unwrap();
        let on_stick = GetPlayerSettings::run(
            &mut ctx,
            GetPlayerSettingsInput {
                path: Some(stick.display().to_string()),
            },
        )
        .unwrap();
        assert_eq!(value(&on_stick, "jog_mode"), "cdj");
        assert_eq!(value(&on_stick, "quantize"), "on");
    }
}
