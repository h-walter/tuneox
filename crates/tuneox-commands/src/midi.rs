//! MIDI controllers. A mapping binds a control (a MIDI status byte and
//! note/CC number) to a rekordbox-style function name; rekordbox's own
//! `.midi.csv` mappings are read from an installed rekordbox at runtime (or
//! any path), and MIDI Learn adds bindings of its own, kept in `midi.json`
//! next to the library. A moved control becomes a TuneOx command run
//! through `dispatch` (the app's player context), so e.g. a hot cue set
//! from a pad is saved like one set in the window. A ticker keeps the
//! controller's LEDs in step and ends jog pitch bends.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

use midir::{MidiInput, MidiInputConnection, MidiOutput, MidiOutputConnection};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{Command, Context, Effect, NoInput};

/// How a control sends its value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Note on/off: pressed while > 0.
    Button,
    /// A 7-bit CC, 0–127.
    Knob,
    /// A 14-bit CC: MSB on the number, LSB on the number + 32.
    KnobHiRes,
    /// Relative: 64 + steps.
    Jog,
}

/// One control bound to a function.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Binding {
    /// MIDI status byte, channel included (0x90 = note on, channel 1).
    pub status: u8,
    /// Note or CC number.
    pub data1: u8,
    pub kind: Kind,
    /// rekordbox's name for what it does: PlayPause, Cue, Sync, TempoSlider,
    /// ChannelFader, CrossFader, EQHigh, PAD1_HotCue, PAD1_Sampler, …
    pub function: String,
    /// 1–4; 0 for the mixer as a whole.
    pub deck: u8,
    /// The control's SHIFT layer (it sends its own message).
    #[serde(default)]
    pub shift: bool,
    /// Its LED: status and number to light.
    #[serde(default)]
    pub led: Option<[u8; 2]>,
}

fn hex_pair(s: &str) -> Option<(u8, u8)> {
    let v = u16::from_str_radix(s.trim(), 16).ok()?;
    Some(((v >> 8) as u8, v as u8))
}

/// Reads a rekordbox `.midi.csv` mapping: one binding per deck a row
/// covers. Rows for functions TuneOx doesn't play are kept (they're
/// ignored when used).
pub fn parse_rekordbox_csv(text: &str) -> Vec<Binding> {
    let mut out = Vec::new();
    for line in text.lines() {
        let cols: Vec<&str> = line.split(',').collect();
        if cols.len() < 13
            || cols[0].is_empty()
            || cols[0].starts_with('#')
            || cols[0].starts_with('@')
        {
            continue;
        }
        let kind = match cols[2] {
            "Button" | "Pad" | "JogTouch" => Kind::Button,
            "KnobSliderHiRes" => Kind::KnobHiRes,
            "KnobSlider" | "Knob" => Kind::Knob,
            "JogRotate" | "Difference" | "Rotary" => Kind::Jog,
            _ => continue,
        };
        let Some((status, data1)) = hex_pair(cols[3]) else {
            continue;
        };
        let led = hex_pair(cols[8]);
        let function = cols[0].to_string();
        let shift = cols[1].contains("+Shift");
        let channels: Vec<(u8, u8, Option<u8>)> = (0..4)
            .filter_map(|d| {
                let ch = cols[4 + d].trim().parse::<u8>().ok()?;
                Some((d as u8 + 1, ch, cols[9 + d].trim().parse::<u8>().ok()))
            })
            .collect();
        if channels.is_empty() {
            out.push(Binding {
                status,
                data1,
                kind,
                function,
                deck: 0,
                shift,
                led: led.map(|(s, n)| [s, n]),
            });
        } else {
            for (deck, ch, led_ch) in channels {
                out.push(Binding {
                    status: (status & 0xF0) | (ch & 0x0F),
                    data1,
                    kind,
                    function: function.clone(),
                    deck,
                    shift,
                    led: led.map(|(s, n)| [(s & 0xF0) | (led_ch.unwrap_or(ch) & 0x0F), n]),
                });
            }
        }
    }
    out
}

/// Folders an installed rekordbox keeps its mappings in, newest first.
pub fn rekordbox_mapping_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir("/Applications")
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("rekordbox"))
        .map(|e| {
            e.path()
                .join("rekordbox.app/Contents/Resources/MidiMappings")
        })
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    dirs.reverse();
    dirs
}

/// The mappings an installed rekordbox has, by controller name.
pub fn rekordbox_mappings() -> Vec<(String, PathBuf)> {
    let mut seen = std::collections::BTreeMap::new();
    for dir in rekordbox_mapping_dirs() {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if let Some(device) = name.strip_suffix(".midi.csv") {
                seen.entry(device.to_string()).or_insert(entry.path());
            }
        }
    }
    seen.into_iter().collect()
}

/// The knob's position (0–1) as an EQ gain in dB: centre 0, −26 dB to
/// the left with a kill at the end, +6 dB to the right.
fn eq_db(x: f64) -> f64 {
    if x <= 0.01 {
        -80.0
    } else if x < 0.5 {
        -26.0 * (1.0 - x / 0.5)
    } else {
        6.0 * (x - 0.5) / 0.5
    }
}

const BEAT_LOOPS: [f64; 8] = [0.25, 0.5, 1.0, 2.0, 4.0, 8.0, 16.0, 32.0];
const BEAT_JUMPS: [f64; 8] = [-1.0, 1.0, -2.0, 2.0, -4.0, 4.0, -8.0, 8.0];

/// One control's message as a command: `pressed`/`value` (0–1) for buttons
/// and knobs, `steps` for jogs. `status` is the last player status, for
/// toggles.
pub(crate) fn translate(
    b: &Binding,
    pressed: bool,
    value: f64,
    steps: i32,
    status: &Value,
) -> Option<(&'static str, Value)> {
    let deck = b.deck.clamp(1, 4);
    let d = &status["decks"][deck as usize - 1];
    let ch = &status["mixer"]["channels"][deck as usize - 1];
    let action = if pressed { "press" } else { "release" };
    let f = b.function.as_str();
    if let Some((pad, what)) = f.strip_prefix("PAD").and_then(|r| r.split_once('_')) {
        let n: usize = pad.parse().ok().filter(|n| (1..=8).contains(n))?;
        return match what {
            "HotCue" if b.shift => pressed.then(|| {
                (
                    "deck_hot_cue_delete",
                    json!({ "deck": deck, "slot": n - 1 }),
                )
            }),
            "HotCue" => Some((
                "deck_hot_cue",
                json!({ "deck": deck, "slot": n - 1, "action": action }),
            )),
            "Sampler" => {
                let slot = (deck as usize - 1) % 2 * 8 + n;
                pressed.then(|| {
                    (
                        "sampler_play",
                        json!({ "slot": slot, "action": if b.shift { "stop" } else { "play" } }),
                    )
                })
            }
            "BeatLoop" => pressed.then(|| {
                (
                    "deck_loop",
                    json!({ "deck": deck, "beats": BEAT_LOOPS[n - 1] }),
                )
            }),
            "BeatJump" => pressed.then(|| {
                (
                    "deck_beat_jump",
                    json!({ "deck": deck, "beats": BEAT_JUMPS[n - 1] }),
                )
            }),
            _ => None,
        };
    }
    match (b.kind, f) {
        (Kind::Button, "PlayPause") => pressed.then(|| {
            let name = if d["playing"] == true {
                "deck_pause"
            } else {
                "deck_play"
            };
            (name, json!({ "deck": deck }))
        }),
        (Kind::Button, "Cue") => Some(("deck_cue", json!({ "deck": deck, "action": action }))),
        (Kind::Button, "Sync") => pressed.then(|| {
            (
                "deck_sync",
                json!({ "deck": deck, "on": d["sync_mode"] == "off" }),
            )
        }),
        (Kind::Button, "Master") => pressed.then(|| ("deck_set_master", json!({ "deck": deck }))),
        (Kind::Button, "LoopIn") => pressed.then(|| ("deck_loop_in", json!({ "deck": deck }))),
        (Kind::Button, "LoopOut") => pressed.then(|| ("deck_loop_out", json!({ "deck": deck }))),
        (Kind::Button, "ReloopExit") => pressed.then(|| {
            let name = if d["loop"].is_null() {
                "deck_reloop"
            } else {
                "deck_loop_exit"
            };
            (name, json!({ "deck": deck }))
        }),
        (Kind::Button, "LoopHalf") => pressed.then(|| {
            (
                "deck_loop_resize",
                json!({ "deck": deck, "factor": "half" }),
            )
        }),
        (Kind::Button, "LoopDouble") => pressed.then(|| {
            (
                "deck_loop_resize",
                json!({ "deck": deck, "factor": "double" }),
            )
        }),
        (Kind::Button, "4BeatLoop") => {
            pressed.then(|| ("deck_loop", json!({ "deck": deck, "beats": 4.0 })))
        }
        (Kind::Button, "JumpToTrackStart") => {
            pressed.then(|| ("deck_seek", json!({ "deck": deck, "position_us": 0 })))
        }
        (Kind::Button, "HeadphoneCue") => pressed.then(|| {
            (
                "mixer_set_cue",
                json!({ "deck": deck, "on": ch["cue"] != true }),
            )
        }),
        (Kind::Button, "FX1-1On") => pressed.then(|| {
            (
                "fx_enable",
                json!({ "on": status["mixer"]["beat_fx"]["on"] != true }),
            )
        }),
        (Kind::Button, "FX1ReleaseFXOn") => {
            pressed.then(|| ("fx_release", json!({ "deck": deck, "fx": "echo_out" })))
        }
        (Kind::Knob | Kind::KnobHiRes, _) => {
            let v = value.clamp(0.0, 1.0);
            match f {
                "TempoSlider" => {
                    let range = d["tempo_range"].as_f64().unwrap_or(10.0);
                    Some((
                        "deck_set_tempo",
                        json!({ "deck": deck, "percent": (v * 2.0 - 1.0) * range }),
                    ))
                }
                "ChannelFader" => Some(("mixer_set", json!({ "deck": deck, "volume": v }))),
                "CrossFader" => Some(("mixer_set", json!({ "crossfader": v * 2.0 - 1.0 }))),
                "EQHigh" => Some(("mixer_set", json!({ "deck": deck, "eq_high": eq_db(v) }))),
                "EQMid" => Some(("mixer_set", json!({ "deck": deck, "eq_mid": eq_db(v) }))),
                "EQLow" => Some(("mixer_set", json!({ "deck": deck, "eq_low": eq_db(v) }))),
                "CFXParameterCHN" => {
                    Some(("mixer_set", json!({ "deck": deck, "color": v * 2.0 - 1.0 })))
                }
                "HeadphonesMix" => Some(("mixer_set", json!({ "cue_mix": v }))),
                "HeadphonesVolume" => Some(("mixer_set", json!({ "phones_level": v }))),
                "MasterLevel" => Some(("mixer_set", json!({ "master_volume": v }))),
                _ if f.starts_with("FX1-") => Some(("fx_set", json!({ "level": v }))),
                _ => None,
            }
        }
        (Kind::Jog, "JogPitchBend" | "WheelPitchBend" | "JogScratch") if steps != 0 => {
            let direction = if steps > 0 { "forward" } else { "back" };
            Some((
                "deck_pitch_bend",
                json!({ "deck": deck, "direction": direction, "action": "press" }),
            ))
        }
        (Kind::Jog, "JogSearch") if steps != 0 => {
            let at = d["position_us"].as_i64().unwrap_or(0);
            Some((
                "deck_seek",
                json!({ "deck": deck, "position_us": (at + steps as i64 * 50_000).max(0) }),
            ))
        }
        _ => None,
    }
}

/// Whether a binding's LED should be lit.
fn lit(b: &Binding, status: &Value) -> Option<bool> {
    let deck = b.deck.clamp(1, 4) as usize - 1;
    let d = &status["decks"][deck];
    let f = b.function.as_str();
    if let Some((pad, "HotCue")) = f.strip_prefix("PAD").and_then(|r| r.split_once('_')) {
        let slot: u64 = pad.parse::<u64>().ok()? - 1;
        let cues = d["hot_cues"].as_array()?;
        return Some(cues.iter().any(|c| c["slot"].as_u64() == Some(slot)));
    }
    Some(match f {
        "PlayPause" => d["playing"] == true,
        "Cue" => d["track_id"].is_number() && d["playing"] != true,
        "Sync" => d["sync_mode"] != "off" && !d["sync_mode"].is_null(),
        "HeadphoneCue" => status["mixer"]["channels"][deck]["cue"] == true,
        _ => return None,
    })
}

/// What to learn: the next control moved is bound to this.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LearnTarget {
    pub function: String,
    #[serde(default)]
    pub deck: u8,
}

/// What `midi.json` keeps.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Store {
    /// The rekordbox mapping in use (its name, or a path).
    mapping: Option<String>,
    learned: Vec<Binding>,
}

/// The MIDI host's state, for `list_midi_devices`.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct MidiStatus {
    /// Inputs TuneOx is listening to.
    pub connected: Vec<String>,
    /// The mapping in use, and how many bindings it has.
    pub mapping: Option<String>,
    pub bindings: usize,
    /// Bindings made with MIDI Learn (they win over the mapping's).
    pub learned: Vec<Binding>,
    /// Waiting for a control to learn.
    pub learning: Option<LearnTarget>,
}

type Dispatch = dyn Fn(&str, Value) -> Option<Value> + Send + Sync;

struct State {
    mapping: Vec<Binding>,
    mapping_name: Option<String>,
    learned: Vec<Binding>,
    learning: Option<LearnTarget>,
    status: Value,
    /// 14-bit controls' last MSB, by (status, number).
    msb: HashMap<(u8, u8), u8>,
    /// When each deck's jog last turned (its pitch bend ends after a pause).
    bends: [Option<Instant>; 4],
    leds: HashMap<[u8; 2], bool>,
    inputs: Vec<(String, MidiInputConnection<()>)>,
    output: Option<(String, MidiOutputConnection)>,
}

struct HostInner {
    dispatch: Box<Dispatch>,
    store: Option<PathBuf>,
    state: Mutex<State>,
}

/// Listens to every connected MIDI controller.
#[derive(Clone)]
pub struct MidiHost {
    inner: Arc<HostInner>,
}

const TICK: Duration = Duration::from_millis(50);
const BEND_HOLD: Duration = Duration::from_millis(80);
const RESCAN_TICKS: u32 = 40;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl MidiHost {
    /// Starts listening. `dispatch` runs a command and returns its output;
    /// `store` is where learned bindings and the chosen mapping are kept.
    pub fn start(
        dispatch: impl Fn(&str, Value) -> Option<Value> + Send + Sync + 'static,
        store: Option<PathBuf>,
    ) -> MidiHost {
        let saved: Store = store
            .as_ref()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let host = MidiHost {
            inner: Arc::new(HostInner {
                dispatch: Box::new(dispatch),
                store,
                state: Mutex::new(State {
                    mapping: Vec::new(),
                    mapping_name: None,
                    learned: saved.learned,
                    learning: None,
                    status: Value::Null,
                    msb: HashMap::new(),
                    bends: [None; 4],
                    leds: HashMap::new(),
                    inputs: Vec::new(),
                    output: None,
                }),
            }),
        };
        if let Some(name) = saved.mapping {
            let _ = host.load_mapping(&name);
        }
        let weak = Arc::downgrade(&host.inner);
        let _ = std::thread::Builder::new()
            .name("tuneox-midi".into())
            .spawn(move || ticker(weak));
        host
    }

    /// A host that doesn't touch MIDI devices, for tests.
    #[cfg(test)]
    pub(crate) fn offline(
        dispatch: impl Fn(&str, Value) -> Option<Value> + Send + Sync + 'static,
    ) -> MidiHost {
        MidiHost {
            inner: Arc::new(HostInner {
                dispatch: Box::new(dispatch),
                store: None,
                state: Mutex::new(State {
                    mapping: Vec::new(),
                    mapping_name: None,
                    learned: Vec::new(),
                    learning: None,
                    status: json!({}),
                    msb: HashMap::new(),
                    bends: [None; 4],
                    leds: HashMap::new(),
                    inputs: Vec::new(),
                    output: None,
                }),
            }),
        }
    }

    #[cfg(test)]
    pub(crate) fn set_mapping(&self, mapping: Vec<Binding>, status: Value) {
        let mut s = lock(&self.inner.state);
        s.mapping = mapping;
        s.status = status;
    }

    fn save(&self, s: &State) {
        if let Some(path) = &self.inner.store {
            let store = Store {
                mapping: s.mapping_name.clone(),
                learned: s.learned.clone(),
            };
            let _ = std::fs::write(path, serde_json::to_vec_pretty(&store).expect("JSON"));
        }
    }

    /// Uses a rekordbox mapping: a controller name from an installed
    /// rekordbox (e.g. "DDJ-FLX4") or a path to a `.midi.csv`.
    pub fn load_mapping(&self, name_or_path: &str) -> std::result::Result<usize, String> {
        let path = if name_or_path.ends_with(".csv") {
            PathBuf::from(name_or_path)
        } else {
            rekordbox_mappings()
                .into_iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(name_or_path))
                .map(|(_, p)| p)
                .ok_or_else(|| {
                    format!("no rekordbox mapping called {name_or_path} (is rekordbox installed?)")
                })?
        };
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let bindings = parse_rekordbox_csv(&text);
        if bindings.is_empty() {
            return Err(format!(
                "{} has no mappings TuneOx can read",
                path.display()
            ));
        }
        let mut s = lock(&self.inner.state);
        let n = bindings.len();
        s.mapping = bindings;
        s.mapping_name = Some(name_or_path.to_string());
        s.leds.clear();
        self.save(&s);
        Ok(n)
    }

    /// Arms MIDI Learn (or cancels it with `None`).
    pub fn learn(&self, target: Option<LearnTarget>) {
        lock(&self.inner.state).learning = target;
    }

    /// Forgets the learned bindings.
    pub fn clear_learned(&self) {
        let mut s = lock(&self.inner.state);
        s.learned.clear();
        self.save(&s);
    }

    pub fn status(&self) -> MidiStatus {
        let s = lock(&self.inner.state);
        MidiStatus {
            connected: s.inputs.iter().map(|(n, _)| n.clone()).collect(),
            mapping: s.mapping_name.clone(),
            bindings: s.mapping.len(),
            learned: s.learned.clone(),
            learning: s.learning.clone(),
        }
    }

    /// Handles one MIDI message.
    pub(crate) fn handle(&self, message: &[u8]) {
        let [status, data1, data2] = match message {
            [a, b, c, ..] => [*a, *b, *c],
            _ => return,
        };
        let command = {
            let mut s = lock(&self.inner.state);
            let kind_of = status & 0xF0;
            if !matches!(kind_of, 0x80 | 0x90 | 0xB0) {
                return;
            }
            // Note off is note on at 0.
            let (status, data2) = if kind_of == 0x80 {
                ((status & 0x0F) | 0x90, 0)
            } else {
                (status, data2)
            };
            if let Some(target) = s.learning.clone() {
                if kind_of == 0xB0 || data2 > 0 {
                    let kind = if kind_of == 0x90 {
                        Kind::Button
                    } else {
                        Kind::Knob
                    };
                    s.learned.retain(|b| (b.status, b.data1) != (status, data1));
                    s.learned.push(Binding {
                        status,
                        data1,
                        kind,
                        function: target.function,
                        deck: target.deck,
                        shift: false,
                        led: None,
                    });
                    s.learning = None;
                    self.save(&s);
                }
                return;
            }
            // A 14-bit control's LSB comes on the number + 32.
            let lsb_of = (kind_of == 0xB0 && data1 >= 32)
                .then(|| {
                    s.learned.iter().chain(&s.mapping).find(|b| {
                        b.kind == Kind::KnobHiRes && (b.status, b.data1 + 32) == (status, data1)
                    })
                })
                .flatten()
                .cloned();
            let (binding, value) = match lsb_of {
                Some(b) => {
                    let msb = *s.msb.get(&(status, b.data1)).unwrap_or(&0) as f64;
                    (b, (msb * 128.0 + data2 as f64) / 16383.0)
                }
                None => {
                    let Some(b) = s
                        .learned
                        .iter()
                        .chain(&s.mapping)
                        .find(|b| (b.status, b.data1) == (status, data1))
                        .cloned()
                    else {
                        return;
                    };
                    if b.kind == Kind::KnobHiRes {
                        s.msb.insert((status, data1), data2);
                    }
                    (b, data2 as f64 / 127.0)
                }
            };
            let steps = data2 as i32 - 64;
            if binding.kind == Kind::Jog && (1..=4).contains(&binding.deck) {
                s.bends[binding.deck as usize - 1] = Some(Instant::now());
            }
            translate(&binding, data2 > 0, value, steps, &s.status)
        };
        // Run without holding the state: the command may take a moment.
        if let Some((name, input)) = command {
            (self.inner.dispatch)(name, input);
        }
    }
}

/// Keeps the player status, LEDs and devices up to date.
fn ticker(host: Weak<HostInner>) {
    let mut n = 0u32;
    while let Some(inner) = host.upgrade() {
        let host = MidiHost { inner };
        if n.is_multiple_of(RESCAN_TICKS) {
            connect_new(&host);
        }
        n = n.wrapping_add(1);
        if lock(&host.inner.state).inputs.is_empty() {
            drop(host);
            std::thread::sleep(TICK);
            continue;
        }
        let status = (host.inner.dispatch)("player_status", json!({})).unwrap_or(Value::Null);
        let mut ended = Vec::new();
        let mut leds = Vec::new();
        {
            let mut s = lock(&host.inner.state);
            s.status = status;
            for (deck, bend) in s.bends.iter_mut().enumerate() {
                if bend.is_some_and(|t| t.elapsed() > BEND_HOLD) {
                    *bend = None;
                    ended.push(deck + 1);
                }
            }
            let wanted: Vec<([u8; 2], bool)> = s
                .mapping
                .iter()
                .filter_map(|b| Some((b.led?, lit(b, &s.status)?)))
                .collect();
            for (led, on) in wanted {
                if s.leds.insert(led, on) != Some(on) {
                    leds.push([led[0], led[1], if on { 0x7F } else { 0x00 }]);
                }
            }
            if let Some((_, out)) = &mut s.output {
                for message in &leds {
                    let _ = out.send(message);
                }
            }
        }
        for deck in ended {
            for direction in ["forward", "back"] {
                (host.inner.dispatch)(
                    "deck_pitch_bend",
                    json!({ "deck": deck, "direction": direction, "action": "release" }),
                );
            }
        }
        drop(host);
        std::thread::sleep(TICK);
    }
}

/// Input and output port names.
pub fn ports() -> (Vec<String>, Vec<String>) {
    let inputs = MidiInput::new("TuneOx")
        .map(|m| {
            m.ports()
                .iter()
                .filter_map(|p| m.port_name(p).ok())
                .collect()
        })
        .unwrap_or_default();
    let outputs = MidiOutput::new("TuneOx")
        .map(|m| {
            m.ports()
                .iter()
                .filter_map(|p| m.port_name(p).ok())
                .collect()
        })
        .unwrap_or_default();
    (inputs, outputs)
}

/// Connects to inputs that have appeared (and an output for LEDs); picks a
/// rekordbox mapping for a known controller if none is chosen.
fn connect_new(host: &MidiHost) {
    let Ok(probe) = MidiInput::new("TuneOx") else {
        return;
    };
    let mut s = lock(&host.inner.state);
    // Dropped devices go.
    let present: Vec<String> = probe
        .ports()
        .iter()
        .filter_map(|p| probe.port_name(p).ok())
        .collect();
    s.inputs.retain(|(n, _)| present.contains(n));
    for port in probe.ports() {
        let Ok(name) = probe.port_name(&port) else {
            continue;
        };
        if s.inputs.iter().any(|(n, _)| *n == name) {
            continue;
        }
        let Ok(input) = MidiInput::new("TuneOx") else {
            continue;
        };
        let weak = Arc::downgrade(&host.inner);
        let connection = input.connect(
            &port,
            "tuneox-in",
            move |_, message, _| {
                if let Some(inner) = weak.upgrade() {
                    MidiHost { inner }.handle(message);
                }
            },
            (),
        );
        if let Ok(connection) = connection {
            s.inputs.push((name.clone(), connection));
            if s.output.is_none() {
                s.output = MidiOutput::new("TuneOx").ok().and_then(|out| {
                    let port = out
                        .ports()
                        .into_iter()
                        .find(|p| out.port_name(p).is_ok_and(|n| n == name))?;
                    Some((name.clone(), out.connect(&port, "tuneox-out").ok()?))
                });
            }
            if s.mapping_name.is_none()
                && let Some((device, _)) = rekordbox_mappings()
                    .into_iter()
                    .find(|(d, _)| name.contains(d.as_str()))
            {
                drop(s);
                let _ = host.load_mapping(&device);
                s = lock(&host.inner.state);
            }
        }
    }
}

/// Where the learned bindings live: next to the library.
pub fn store_path(library: &Path) -> PathBuf {
    library.with_file_name("midi.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Rows in rekordbox's format (made up for the test).
    const CSV: &str = "@file,1,Test,,,,,,,,,,,,\n\
#name,function,type,input,deck1,deck2,deck3,deck4,output,deck1,deck2,deck3,deck4,option,comment\n\
,,,,,,,,,,,,,,\n\
PlayPause,PlayPause,Button,900B,0,1,,,900B,0,1,,,Fast,\n\
TempoSlider,TempoSlider,KnobSliderHiRes,B000,0,1,,,,,,,,Fast,\n\
CrossFader,CrossFader,KnobSliderHiRes,B61F,,,,,,,,,,Fast,\n\
JogPitchBend,JogPitchBend,JogRotate,B021,0,1,,,,,,,,RO,\n\
PAD2_HotCue,PAD2_PadMode1,Pad,9001,7,9,,,9001,7,9,,,Fast,\n\
PAD2_HotCue,PAD2_PadMode1+Shift,Pad,9009,7,9,,,9009,7,9,,,Fast,\n\
#,Unused,Button,9050,0,1,,,,,,,,,\n";

    #[test]
    fn reads_rekordbox_mappings_one_binding_per_deck() {
        let b = parse_rekordbox_csv(CSV);
        let play: Vec<_> = b.iter().filter(|b| b.function == "PlayPause").collect();
        assert_eq!(play.len(), 2);
        assert_eq!(
            (play[1].status, play[1].data1, play[1].deck, play[1].led),
            (0x91, 0x0B, 2, Some([0x91, 0x0B]))
        );
        let xf = b.iter().find(|b| b.function == "CrossFader").unwrap();
        assert_eq!(
            (xf.status, xf.data1, xf.deck, xf.kind),
            (0xB6, 0x1F, 0, Kind::KnobHiRes)
        );
        let pad = b
            .iter()
            .find(|b| b.function == "PAD2_HotCue" && b.deck == 2 && b.shift)
            .unwrap();
        assert_eq!((pad.status, pad.data1), (0x99, 0x09));
        assert!(!b.iter().any(|b| b.function.starts_with('#')));
    }

    type Sent = Arc<Mutex<Vec<(String, Value)>>>;

    fn host() -> (MidiHost, Sent) {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let log = sent.clone();
        let host = MidiHost::offline(move |name, input| {
            lock(&log).push((name.to_string(), input));
            None
        });
        lock(&host.inner.state).mapping = parse_rekordbox_csv(CSV);
        (host, sent)
    }

    #[test]
    fn controls_run_commands() {
        let (host, sent) = host();
        lock(&host.inner.state).status = json!({
            "decks": [{ "playing": true, "tempo_range": 8.0 }, { "playing": false, "tempo_range": 16.0 }],
            "mixer": { "channels": [{}, {}] }
        });
        host.handle(&[0x90, 0x0B, 0x7F]); // deck 1 PLAY while playing: pause
        host.handle(&[0x91, 0x0B, 0x7F]); // deck 2: play
        host.handle(&[0x90, 0x0B, 0x00]); // release: nothing
        // Tempo, 14-bit: MSB 0x7F then LSB 0x7F is the top, +range.
        host.handle(&[0xB1, 0x00, 0x7F]);
        host.handle(&[0xB1, 0x20, 0x7F]);
        host.handle(&[0xB6, 0x1F, 0x00]); // crossfader hard left (MSB only)
        host.handle(&[0x97, 0x01, 0x7F]); // deck 1 pad 2 press
        host.handle(&[0x97, 0x01, 0x00]); // and release
        host.handle(&[0x99, 0x09, 0x7F]); // deck 2 SHIFT + pad 2: delete
        host.handle(&[0xB0, 0x21, 0x41]); // jog forward
        let sent = lock(&sent).clone();
        let names: Vec<&str> = sent.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            names,
            [
                "deck_pause",
                "deck_play",
                "deck_set_tempo",
                "deck_set_tempo",
                "mixer_set",
                "deck_hot_cue",
                "deck_hot_cue",
                "deck_hot_cue_delete",
                "deck_pitch_bend"
            ]
        );
        assert_eq!(sent[3].1, json!({ "deck": 2, "percent": 16.0 }));
        assert_eq!(sent[4].1, json!({ "crossfader": -1.0 }));
        assert_eq!(
            sent[5].1,
            json!({ "deck": 1, "slot": 1, "action": "press" })
        );
        assert_eq!(sent[7].1, json!({ "deck": 2, "slot": 1 }));
        assert_eq!(sent[8].1["direction"], "forward");
    }

    /// rekordbox's own mapping for a DDJ-FLX4, when rekordbox is installed.
    #[test]
    fn reads_an_installed_rekordbox_mapping() {
        let Some((_, path)) = rekordbox_mappings()
            .into_iter()
            .find(|(n, _)| n == "DDJ-FLX4")
        else {
            return;
        };
        let b = parse_rekordbox_csv(&std::fs::read_to_string(path).unwrap());
        let find = |f: &str, deck: u8, shift: bool| {
            b.iter()
                .find(|b| b.function == f && b.deck == deck && b.shift == shift)
                .map(|b| (b.status, b.data1, b.kind))
        };
        assert_eq!(
            find("PlayPause", 1, false),
            Some((0x90, 0x0B, Kind::Button))
        );
        assert_eq!(
            find("PlayPause", 2, false),
            Some((0x91, 0x0B, Kind::Button))
        );
        assert_eq!(
            find("TempoSlider", 2, false),
            Some((0xB1, 0x00, Kind::KnobHiRes))
        );
        assert_eq!(
            find("CrossFader", 0, false),
            Some((0xB6, 0x1F, Kind::KnobHiRes))
        );
        assert_eq!(
            find("PAD1_HotCue", 1, false),
            Some((0x97, 0x00, Kind::Button))
        );
        assert!(b.len() > 200, "{}", b.len());
    }

    #[test]
    fn midi_learn_binds_the_next_control_moved() {
        let (host, sent) = host();
        lock(&host.inner.state).status =
            json!({ "decks": [{}, {}], "mixer": { "channels": [{ "cue": false }, {}] } });
        host.learn(Some(LearnTarget {
            function: "HeadphoneCue".into(),
            deck: 1,
        }));
        assert!(host.status().learning.is_some());
        host.handle(&[0x92, 0x40, 0x7F]); // learnt, not run
        assert!(lock(&sent).is_empty());
        let status = host.status();
        assert_eq!(status.learning, None);
        assert_eq!(
            (status.learned[0].status, status.learned[0].data1),
            (0x92, 0x40)
        );
        host.handle(&[0x92, 0x40, 0x7F]);
        assert_eq!(
            lock(&sent)[0],
            (
                "mixer_set_cue".to_string(),
                json!({ "deck": 1, "on": true })
            )
        );
        host.clear_learned();
        assert!(host.status().learned.is_empty());
    }
}

static HOST: std::sync::OnceLock<MidiHost> = std::sync::OnceLock::new();

/// Makes `host` the one the MIDI commands use (the app starts it at launch).
pub fn install(host: MidiHost) {
    let _ = HOST.set(host);
}

fn host() -> crate::Result<&'static MidiHost> {
    HOST.get().ok_or_else(|| {
        crate::Error::InvalidInput("MIDI isn't running here (it runs in the TuneOx app)".into())
    })
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct MidiDevices {
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    /// Controllers an installed rekordbox has mappings for.
    pub rekordbox_mappings: Vec<String>,
    /// The app's MIDI host, when it runs.
    pub host: Option<MidiStatus>,
}

pub struct ListMidiDevices;

impl Command for ListMidiDevices {
    const NAME: &'static str = "list_midi_devices";
    const DESCRIPTION: &'static str = "Lists MIDI inputs and outputs, the controllers an installed rekordbox has mappings for, and (in the app) which inputs TuneOx listens to, the mapping in use and the MIDI Learn bindings.";
    const EFFECT: crate::Effect = Effect::Read;
    type Input = NoInput;
    type Output = MidiDevices;

    fn run(_: &mut Context, _: NoInput) -> crate::Result<MidiDevices> {
        let (inputs, outputs) = ports();
        Ok(MidiDevices {
            inputs,
            outputs,
            rekordbox_mappings: rekordbox_mappings().into_iter().map(|(n, _)| n).collect(),
            host: HOST.get().map(MidiHost::status),
        })
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LoadControllerMappingInput {
    /// A controller name from list_midi_devices' rekordbox_mappings (e.g.
    /// "DDJ-FLX4"), or a path to a rekordbox `.midi.csv`.
    pub mapping: String,
}

pub struct LoadControllerMapping;

impl Command for LoadControllerMapping {
    const NAME: &'static str = "load_controller_mapping";
    const DESCRIPTION: &'static str = "Uses a rekordbox MIDI mapping for the connected controller: a controller name an installed rekordbox has a mapping for, or a path to a .midi.csv. Play/cue/sync, pads (hot cue, beat loop, beat jump, sampler), jogs, tempo, EQ, faders, crossfader and headphone cue drive the decks and mixer; the controller's LEDs follow. A known controller gets its mapping when plugged in. Kept across launches.";
    const EFFECT: crate::Effect = Effect::Playback;
    type Input = LoadControllerMappingInput;
    type Output = MidiStatus;

    fn run(_: &mut Context, input: LoadControllerMappingInput) -> crate::Result<MidiStatus> {
        let host = host()?;
        host.load_mapping(&input.mapping)
            .map_err(crate::Error::InvalidInput)?;
        Ok(host.status())
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MidiLearnInput {
    /// What the next control moved should do (a rekordbox function name:
    /// PlayPause, Cue, Sync, HeadphoneCue, ChannelFader, CrossFader, EQLow,
    /// PAD1_HotCue, …). Leave out to cancel learning.
    #[serde(default)]
    pub function: Option<String>,
    /// For deck functions, 1 or 2.
    #[serde(default)]
    pub deck: u8,
    /// Forget every learned binding.
    #[serde(default)]
    pub clear: bool,
}

pub struct MidiLearn;

impl Command for MidiLearn {
    const NAME: &'static str = "midi_learn";
    const DESCRIPTION: &'static str = "MIDI Learn: the next control moved on any connected controller is bound to `function` (on `deck`), winning over the mapping's binding for it. Learned bindings are kept across launches; `clear` forgets them. Without a function, cancels learning.";
    const EFFECT: crate::Effect = Effect::Playback;
    type Input = MidiLearnInput;
    type Output = MidiStatus;

    fn run(_: &mut Context, input: MidiLearnInput) -> crate::Result<MidiStatus> {
        let host = host()?;
        if input.clear {
            host.clear_learned();
        }
        host.learn(input.function.map(|function| LearnTarget {
            function,
            deck: input.deck,
        }));
        Ok(host.status())
    }
}
