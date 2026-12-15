//! Automix: plays a queue of tracks back to back on the two decks. The next
//! track waits on the idle deck; when the playing one has `fade_secs` left
//! it starts (beat-synced if both have grids) and the crossfader moves over
//! to it, then the old deck pauses and takes the track after. It runs off
//! the audio thread through the engine's own commands, ticked every few ms
//! (by its own thread, or by `render` offline).

use std::collections::VecDeque;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_core::TrackId;

use crate::engine::{Engine, LoadRequest, MixerSettingsUpdate, lock};
use crate::state::SyncMode;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct AutomixSettings {
    /// Crossfade length in seconds; 0 cuts.
    pub fade_secs: f64,
    /// Beat-sync the incoming track to the outgoing one.
    pub sync: bool,
    /// Where each transition starts.
    pub transition: Transition,
    /// Leave out the silence at the start and end of each track.
    pub skip_silence: bool,
    /// After a beat-synced transition, ease the new track back to its own
    /// tempo over [`TEMPO_RETURN_SECS`].
    pub tempo_return: bool,
}

impl Default for AutomixSettings {
    fn default() -> Self {
        Self {
            fade_secs: 8.0,
            sync: true,
            transition: Transition::End,
            skip_silence: true,
            tempo_return: true,
        }
    }
}

/// Where automix starts a transition, as rekordbox's automix offers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Transition {
    /// `fade_secs` before the track (or its last sound) ends.
    #[default]
    End,
    /// At the start of the track's Outro phrase.
    Outro,
    /// At the track's last memory cue.
    CueOut,
}

/// Where in a track automix can mix, in microseconds; any may be unknown,
/// and a transition without its mark falls back to the track's end.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, JsonSchema)]
pub struct MixMarks {
    /// The first sound.
    pub start_us: Option<i64>,
    /// The last sound.
    pub end_us: Option<i64>,
    /// The start of the Outro phrase.
    pub outro_us: Option<i64>,
    /// The last memory cue.
    pub cue_out_us: Option<i64>,
}

/// How long the tempo takes to return to the track's own after a transition.
pub const TEMPO_RETURN_SECS: f64 = 16.0;

/// MIX POINT LINK: when `from_deck` reaches `out_us`, `to_deck` plays from
/// `in_us`, so the two mix points meet.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, JsonSchema)]
pub struct MixLink {
    pub from_deck: u8,
    pub out_us: i64,
    pub to_deck: u8,
    pub in_us: i64,
    /// Beat-sync `to_deck` to `from_deck` when it starts.
    pub sync: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct AutomixState {
    pub on: bool,
    #[serde(flatten)]
    pub settings: AutomixSettings,
    /// The deck playing out (1 or 2).
    pub deck: u8,
    /// Crossfading to the other deck now.
    pub fading: bool,
    /// Tracks still to come, after the one waiting on the other deck.
    pub queued: Vec<Option<TrackId>>,
    /// The armed MIX POINT LINK, if any.
    pub link: Option<MixLink>,
}

#[derive(Default)]
pub(crate) struct Automix {
    on: bool,
    settings: AutomixSettings,
    queue: VecDeque<(LoadRequest, MixMarks)>,
    /// The playing track's marks, and the waiting one's.
    marks: MixMarks,
    next_marks: MixMarks,
    /// Easing a deck back to its own tempo: (deck, started at ms, from %).
    tempo_return: Option<(usize, f64, f64)>,
    /// The deck playing out.
    active: usize,
    /// The first track is loading on `active`: play it when it's ready.
    starting: bool,
    /// The other deck holds the next track.
    next_ready: bool,
    /// When the crossfade began (engine clock, ms).
    fade_from: Option<f64>,
    link: Option<MixLink>,
}

/// The crossfader's end for a deck.
fn side(deck: usize) -> f32 {
    if deck == 0 { -1.0 } else { 1.0 }
}

impl Engine {
    /// Starts automixing `queue`. A deck already playing plays out first;
    /// otherwise the first track loads on deck 1 and starts.
    pub fn automix_start(
        &self,
        queue: Vec<(LoadRequest, MixMarks)>,
        settings: AutomixSettings,
    ) -> crate::Result<AutomixState> {
        if queue.is_empty() {
            return Err(crate::Error::InvalidInput("nothing to automix".into()));
        }
        let playing = (0..2).find(|&d| self.deck(d as u8 + 1).is_ok_and(|s| s.playing));
        {
            let mut a = lock(&self.inner.automix);
            *a = Automix {
                on: true,
                settings,
                queue: queue.into(),
                link: a.link,
                ..Default::default()
            };
            match playing {
                Some(deck) => a.active = deck,
                None => {
                    let (first, marks) = a.queue.pop_front().expect("not empty");
                    self.load(1, first)?;
                    a.marks = marks;
                    a.starting = true;
                }
            }
        }
        self.automix_tick();
        Ok(self.automix())
    }

    /// Stops automixing; the decks keep playing as they are.
    pub fn automix_stop(&self) -> AutomixState {
        lock(&self.inner.automix).on = false;
        self.automix()
    }

    pub fn automix_set(&self, settings: AutomixSettings) -> AutomixState {
        lock(&self.inner.automix).settings = settings;
        self.automix()
    }

    pub fn automix(&self) -> AutomixState {
        let a = lock(&self.inner.automix);
        AutomixState {
            on: a.on,
            settings: a.settings,
            deck: a.active as u8 + 1,
            fading: a.fade_from.is_some(),
            queued: a.queue.iter().map(|(r, _)| r.track_id).collect(),
            link: a.link,
        }
    }

    /// Arms a MIX POINT LINK (cueing `to_deck` at its mix-in point), or with
    /// `None` disarms it.
    pub fn mix_point_link(&self, link: Option<MixLink>) -> crate::Result<AutomixState> {
        if let Some(l) = link {
            if l.from_deck == l.to_deck {
                return Err(crate::Error::InvalidInput(
                    "link two different decks".into(),
                ));
            }
            self.deck(l.from_deck)?;
            if self.deck(l.to_deck)?.playing {
                self.pause(l.to_deck)?;
            }
            self.seek(l.to_deck, l.in_us)?;
        }
        lock(&self.inner.automix).link = link;
        Ok(self.automix())
    }

    /// Fires the MIX POINT LINK once its deck reaches the mix-out point.
    fn mix_link_tick(&self, a: &mut Automix) {
        let Some(l) = a.link else { return };
        let Ok(from) = self.deck(l.from_deck) else {
            return;
        };
        if !from.playing || from.position_us < l.out_us {
            return;
        }
        a.link = None;
        if l.sync && from.bpm.is_some() {
            let _ = self.set_master(l.from_deck);
            let _ = self.sync(l.to_deck, SyncMode::Beat);
        }
        // The tick comes a little after the point: start as far in, at the
        // speed `to_deck` will play (its rate is 0 while paused).
        let speed = self
            .deck(l.to_deck)
            .map_or(1.0, |to| 1.0 + to.tempo_percent / 100.0);
        let late_s = (from.position_us - l.out_us) as f64 / from.rate.max(0.01);
        let _ = self.seek(l.to_deck, l.in_us + (late_s * speed) as i64);
        let _ = self.play(l.to_deck);
    }

    /// One step of the automix.
    pub(crate) fn automix_tick(&self) {
        let mut a = lock(&self.inner.automix);
        self.mix_link_tick(&mut a);
        if !a.on {
            return;
        }
        self.tempo_return_tick(&mut a);
        let (cur, other) = (a.active, 1 - a.active);
        let (Ok(c), Ok(o)) = (self.deck(cur as u8 + 1), self.deck(other as u8 + 1)) else {
            return;
        };
        let crossfade = |x: f32| {
            let _ = self.set_mixer(MixerSettingsUpdate {
                crossfader: Some(x),
                ..Default::default()
            });
        };
        let starting = a.starting;
        if starting {
            if c.loading || c.error.is_some() {
                return;
            }
            if let Some(start) = a.marks.start_us.filter(|_| a.settings.skip_silence) {
                let _ = self.seek(cur as u8 + 1, start);
            }
            if self.play(cur as u8 + 1).is_err() {
                return;
            }
            crossfade(side(cur));
            a.starting = false;
        }
        // The next track waits on the other deck.
        if !a.next_ready
            && a.fade_from.is_none()
            && let Some((next, marks)) = a.queue.pop_front()
        {
            let _ = self.load(other as u8 + 1, next);
            a.next_marks = marks;
            a.next_ready = true;
        }
        if starting {
            // `c` is from before it started playing.
            return;
        }
        let ready = a.next_ready && !o.loading && o.error.is_none();
        let now = self.now_ms();
        match a.fade_from {
            None => {
                let due =
                    c.playing && c.duration_us > 0 && due(&a, c.position_us, c.duration_us, c.rate);
                let ended = !c.playing;
                if ready && (due || ended) {
                    // The incoming track starts at its first sound.
                    if let Some(start) = a.next_marks.start_us.filter(|_| a.settings.skip_silence)
                        && o.position_us < start
                    {
                        let _ = self.seek(other as u8 + 1, start);
                    }
                    let synced =
                        a.settings.sync && c.playing && c.bpm.is_some() && o.original_bpm.is_some();
                    if synced {
                        let _ = self.set_master(cur as u8 + 1);
                        let _ = self.sync(other as u8 + 1, SyncMode::Beat);
                    }
                    let _ = self.play(other as u8 + 1);
                    a.fade_from = Some(now);
                    a.tempo_return = None;
                } else if ended && !a.next_ready {
                    // Nothing left to play.
                    a.on = false;
                }
            }
            Some(from) => {
                let t = if a.settings.fade_secs <= 0.0 || !c.playing {
                    1.0
                } else {
                    (((now - from) / 1000.0) / a.settings.fade_secs).min(1.0) as f32
                };
                crossfade(side(cur) + (side(other) - side(cur)) * t);
                if t >= 1.0 {
                    let _ = self.pause(cur as u8 + 1);
                    // Its tempo leads from now on.
                    let _ = self.set_master(other as u8 + 1);
                    if a.settings.tempo_return
                        && let Ok(o) = self.deck(other as u8 + 1)
                        && o.tempo_percent != 0.0
                    {
                        a.tempo_return = Some((other, now, o.tempo_percent));
                    }
                    a.active = other;
                    a.marks = a.next_marks;
                    a.next_ready = false;
                    a.fade_from = None;
                }
            }
        }
    }
}

impl Engine {
    /// Eases the deck that came in back to its own tempo, step by step.
    fn tempo_return_tick(&self, a: &mut Automix) {
        let Some((deck, from, percent)) = a.tempo_return else {
            return;
        };
        let t = ((self.now_ms() - from) / 1000.0 / TEMPO_RETURN_SECS).clamp(0.0, 1.0);
        // A deck that stopped, or was taken over by hand, is left alone.
        let still = self.deck(deck as u8 + 1).is_ok_and(|d| d.playing);
        if !still || self.set_tempo(deck as u8 + 1, percent * (1.0 - t)).is_err() || t >= 1.0 {
            a.tempo_return = None;
        }
    }
}

/// Whether the playing track has reached the point its transition starts.
fn due(a: &Automix, position_us: i64, duration_us: i64, rate: f64) -> bool {
    let mark = match a.settings.transition {
        Transition::End => None,
        Transition::Outro => a.marks.outro_us,
        Transition::CueOut => a.marks.cue_out_us,
    };
    if let Some(mark) = mark {
        return position_us >= mark;
    }
    let end = match a.marks.end_us.filter(|_| a.settings.skip_silence) {
        Some(end) => end.min(duration_us),
        None => duration_us,
    };
    (end - position_us) as f64 / 1e6 / rate.max(0.01) <= a.settings.fade_secs
}
