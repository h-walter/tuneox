//! App preferences (waveform style, quantize, sync, key notation and so on),
//! kept next to the library in `settings.json` so they survive reinstalls and
//! are shared by the desktop app, the CLI and MCP clients.

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::export_usb::write_atomic;
use crate::{Command, Context, Effect, Error, Result};

const FILE: &str = "settings.json";

fn file(ctx: &Context) -> Option<PathBuf> {
    Some(ctx.library_path.as_ref()?.parent()?.join(FILE))
}

fn read(ctx: &Context) -> Result<Map<String, Value>> {
    let Some(path) = file(ctx).filter(|p| p.is_file()) else {
        return Ok(Map::new());
    };
    match serde_json::from_str(&std::fs::read_to_string(&path)?) {
        Ok(Value::Object(map)) => Ok(map),
        // A broken file isn't worth refusing to start over: defaults.
        _ => Ok(Map::new()),
    }
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct SettingsOutput {
    /// Only preferences that were set; the app uses its defaults for the rest.
    pub settings: Map<String, Value>,
}

pub struct GetSettings;

impl Command for GetSettings {
    const NAME: &'static str = "get_settings";
    const DESCRIPTION: &'static str = "The app's preferences, as set: style (waveform: three_band, rgb or blue), zoom, \
        quantizeBeats, syncPhase (beat or bar), keyFormat (camelot or classic), masterTempo, smartCue and the rest. \
        Ones never set are left out. Player (CDJ) settings are get_player_settings.";
    const EFFECT: Effect = Effect::Read;
    type Input = crate::NoInput;
    type Output = SettingsOutput;

    fn run(ctx: &mut Context, _: crate::NoInput) -> Result<SettingsOutput> {
        Ok(SettingsOutput {
            settings: read(ctx)?,
        })
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetSettingsInput {
    /// Preferences to change; others are kept. null resets one to its default.
    pub settings: Map<String, Value>,
}

pub struct SetSettings;

impl Command for SetSettings {
    const NAME: &'static str = "set_settings";
    const DESCRIPTION: &'static str = "Changes app preferences (see get_settings); others are kept, and null resets one. \
        The desktop app applies them at launch. Returns them all.";
    const EFFECT: Effect = Effect::Edit;
    type Input = SetSettingsInput;
    type Output = SettingsOutput;

    fn run(ctx: &mut Context, input: SetSettingsInput) -> Result<SettingsOutput> {
        let path = file(ctx).ok_or_else(|| {
            Error::InvalidInput("no library file to keep settings next to".into())
        })?;
        let mut settings = read(ctx)?;
        for (name, value) in input.settings {
            if value.is_null() {
                settings.remove(&name);
            } else {
                settings.insert(name, value);
            }
        }
        write_atomic(&path, &serde_json::to_vec_pretty(&settings).expect("JSON"))?;
        Ok(SettingsOutput { settings })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tuneox_library::Library;

    use crate::{Context, run_json};

    #[test]
    fn settings_persist_next_to_the_library() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("library.db");
        let mut ctx = Context::new(Library::open(&db).unwrap(), Some(db.clone()));
        assert_eq!(
            run_json(&mut ctx, "get_settings", json!({})).unwrap()["settings"],
            json!({})
        );
        run_json(
            &mut ctx,
            "set_settings",
            json!({ "settings": { "keyFormat": "classic", "quantizeBeats": 0.5 } }),
        )
        .unwrap();
        let out = run_json(
            &mut ctx,
            "set_settings",
            json!({ "settings": { "quantizeBeats": null, "zoom": 4 } }),
        )
        .unwrap();
        assert_eq!(
            out["settings"],
            json!({ "keyFormat": "classic", "zoom": 4 })
        );

        // A new process (the next launch) reads them back.
        let mut ctx = Context::new(Library::open(&db).unwrap(), Some(db));
        assert_eq!(
            run_json(&mut ctx, "get_settings", json!({})).unwrap()["settings"],
            json!({ "keyFormat": "classic", "zoom": 4 })
        );
    }
}
