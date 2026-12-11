//! Ableton Link tempo sync, like rekordbox's LINK: the sync master deck and
//! the Link session share one tempo, and the master deck's bars line up
//! with the session's phase at a quantum of 4 beats.
//!
//! The Link instance itself ([`rusty_link::AblLink`], GPL-2.0-or-later) is
//! created and enabled off the audio thread by the engine handle. The audio
//! thread only uses Link's realtime-safe audio session state API
//! (`capture_audio_session_state` / `commit_audio_session_state`, on a
//! session state allocated up front), once per block.

use std::sync::Arc;

use rusty_link::{AblLink, SessionState};

use crate::deck::{DECKS, Deck, MAX_BPM, MIN_BPM};
use crate::grid::{BEATS_PER_BAR, wrap_to};

/// Link's quantum: phase is shared per bar of four beats.
pub const LINK_QUANTUM: f64 = BEATS_PER_BAR;
/// Tempo differences smaller than this are rounding, not a change.
const TEMPO_EPSILON: f64 = 0.005;
/// Phase errors larger than this jump the master deck into phase.
const SNAP_SECONDS: f64 = 0.010;
/// Errors below this are left alone.
const DEADBAND_SECONDS: f64 = 0.0005;
const CORRECTION_SECONDS: f64 = 0.5;
const MAX_CORRECTION: f64 = 0.01;

/// What the engine hands the audio thread when Link is turned on.
pub(crate) struct LinkHandle {
    pub link: Arc<AblLink>,
    /// Link clock minus the engine clock, in microseconds.
    pub offset_us: i64,
}

/// The audio thread's side of Link.
pub(crate) struct LinkSync {
    handle: Option<LinkHandle>,
    /// Allocated here, off the audio thread; reused every block.
    state: SessionState,
    /// The session tempo as last seen, to tell a peer's change from ours.
    last_bpm: f64,
    /// Tempo correction for the master deck during this block.
    pub correction: f64,
    /// Master deck's bar phase minus the session's, in beats, when locked.
    pub phase_error: Option<f64>,
}

impl Default for LinkSync {
    fn default() -> Self {
        Self {
            handle: None,
            state: SessionState::new(),
            last_bpm: f64::NAN,
            correction: 0.0,
            phase_error: None,
        }
    }
}

impl LinkSync {
    /// Takes a new handle (or none) and returns the old one, which the
    /// caller must not drop on the audio thread if it could be the last
    /// reference (the engine keeps one, so it never is).
    pub(crate) fn set(&mut self, handle: Option<LinkHandle>) -> Option<LinkHandle> {
        // Joining: the session's tempo wins at first.
        self.last_bpm = f64::NAN;
        self.phase_error = None;
        self.correction = 0.0;
        std::mem::replace(&mut self.handle, handle)
    }

    /// Once per block, for audio heard at `at_ms`: a session tempo change
    /// moves the master deck's tempo; a master tempo change (fader, a new
    /// master, a tempo change in the grid) is committed to the session; and
    /// a playing master deck is pulled into the session's phase.
    pub(crate) fn step(&mut self, decks: &mut [Deck; DECKS], master: Option<usize>, at_ms: f64) {
        self.correction = 0.0;
        self.phase_error = None;
        let Some(handle) = &self.handle else {
            return;
        };
        let link = &handle.link;
        link.capture_audio_session_state(&mut self.state);
        let time = (at_ms * 1000.0) as i64 + handle.offset_us;
        let session_bpm = self.state.tempo();
        let Some(d) = master.map(|m| &mut decks[m]).filter(|d| d.loaded()) else {
            self.last_bpm = session_bpm;
            return;
        };
        let Some(track_bpm) = d.grid.as_ref().map(|g| g.bpm_at(d.pos)) else {
            self.last_bpm = session_bpm;
            return;
        };
        if track_bpm.is_nan() || track_bpm <= 0.0 {
            return;
        }
        // (A NaN last_bpm, just after joining, counts as a change.)
        if (session_bpm - self.last_bpm).abs() <= TEMPO_EPSILON {
            let deck_bpm = track_bpm * d.fader_rate();
            if (deck_bpm - session_bpm).abs() > TEMPO_EPSILON {
                // TuneOx's master tempo changed: the session follows.
                self.state.set_tempo(deck_bpm, time);
                link.commit_audio_session_state(&self.state);
                self.last_bpm = self.state.tempo();
            }
        } else {
            // A peer changed the tempo, or we just joined: the master
            // follows, past its fader range if need be (as a synced deck).
            let rate = (session_bpm / track_bpm).clamp(MIN_BPM / track_bpm, MAX_BPM / track_bpm);
            d.tempo_percent = ((rate - 1.0) * 100.0).clamp(-100.0, 100.0);
            self.last_bpm = session_bpm;
        }

        let steady = d.play_latched
            && !d.stalled
            && !d.scrubbing()
            && d.bend == 0
            && d.active_loop.is_none()
            && !d.reverse
            && !d.braking();
        let Some(grid) = d.grid.as_ref().filter(|_| steady) else {
            return;
        };
        let deck_phase = grid.bar_beat_at(d.pos);
        let session_phase = self.state.phase_at_time(time, LINK_QUANTUM);
        let error_beats = wrap_to(session_phase - deck_phase, LINK_QUANTUM);
        let beat_seconds = 60.0 / (track_bpm * d.fader_rate());
        let error = error_beats * beat_seconds;
        if link.num_peers() == 0 {
            // Alone in the session: the session follows the deck, so it
            // never jumps; peers that join find TuneOx's bar.
            if error.abs() > DEADBAND_SECONDS {
                self.state
                    .request_beat_at_time(deck_phase, time, LINK_QUANTUM);
                link.commit_audio_session_state(&self.state);
            }
            self.phase_error = Some(0.0);
            return;
        }
        self.phase_error = Some(error_beats);
        if error.abs() > SNAP_SECONDS {
            let to = grid.shift(d.pos, error_beats);
            d.jump_to(to);
        } else if error.abs() > DEADBAND_SECONDS {
            let excess = error.abs() - DEADBAND_SECONDS;
            self.correction = (excess.copysign(error) / CORRECTION_SECONDS)
                .clamp(-MAX_CORRECTION, MAX_CORRECTION);
        }
    }
}

/// Link as the command layer sees it.
#[derive(Debug, Clone, PartialEq, serde::Serialize, schemars::JsonSchema)]
pub struct LinkStatus {
    pub enabled: bool,
    /// Other apps and devices in the session.
    pub peers: u64,
    /// The session tempo, while enabled.
    pub tempo_bpm: Option<f64>,
    /// The session's beat now, while enabled.
    pub beat: Option<f64>,
    /// Where the session is in its bar now: 0 … `quantum`.
    pub phase: Option<f64>,
    /// Beats per bar Link aligns (4, like rekordbox).
    pub quantum: f64,
    /// How far the master deck's bar is from the session's, in beats,
    /// while it plays (≈ 0 once locked).
    pub phase_error_beats: Option<f64>,
}

impl crate::Engine {
    /// Joins (true) or leaves (false) the Ableton Link session on the local
    /// network. While joined, the sync master deck's tempo and the
    /// session's tempo are one: a change on either side moves the other,
    /// and the master deck's bars line up with the session's.
    pub fn link_enable(&self, on: bool) -> crate::Result<LinkStatus> {
        {
            let mut slot = crate::engine::lock(&self.inner.link);
            if on {
                let bpm = self.master_bpm().unwrap_or(120.0);
                let link = slot.get_or_insert_with(|| Arc::new(AblLink::new(bpm)));
                if !link.is_enabled() {
                    // Start the session at the master deck's tempo (a
                    // session that's already running wins once it's found).
                    let mut state = SessionState::new();
                    link.capture_app_session_state(&mut state);
                    state.set_tempo(bpm, link.clock_micros());
                    link.commit_app_session_state(&state);
                    link.enable(true);
                    let offset_us =
                        link.clock_micros() - (self.inner.shared.now_ms() * 1000.0) as i64;
                    let handle = LinkHandle {
                        link: link.clone(),
                        offset_us,
                    };
                    self.send(crate::core::Control::Link(Some(handle)))?;
                }
            } else if let Some(link) = slot.as_ref()
                && link.is_enabled()
            {
                self.send(crate::core::Control::Link(None))?;
                link.enable(false);
            }
        }
        Ok(self.link_status())
    }

    /// Whether Link is on, the peers, and the session's tempo and phase.
    pub fn link_status(&self) -> LinkStatus {
        let slot = crate::engine::lock(&self.inner.link);
        let mut status = LinkStatus {
            enabled: false,
            peers: 0,
            tempo_bpm: None,
            beat: None,
            phase: None,
            quantum: LINK_QUANTUM,
            phase_error_beats: None,
        };
        let Some(link) = slot.as_ref().filter(|l| l.is_enabled()) else {
            return status;
        };
        let mut state = SessionState::new();
        link.capture_app_session_state(&mut state);
        let now = link.clock_micros();
        status.enabled = true;
        status.peers = link.num_peers();
        status.tempo_bpm = Some(state.tempo());
        status.beat = Some(state.beat_at_time(now, LINK_QUANTUM));
        status.phase = Some(state.phase_at_time(now, LINK_QUANTUM));
        status.phase_error_beats = self.inner.shared.snapshot().link_phase_error;
        status
    }

    /// The sync master deck's tempo, if it has one.
    fn master_bpm(&self) -> Option<f64> {
        let snapshot = self.inner.shared.snapshot();
        snapshot.decks.iter().find(|d| d.master).and_then(|d| d.bpm)
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use tuneox_core::{Beat, BeatGrid};

    use super::*;
    use crate::{Engine, LoadRequest, Source};

    const RATE: u32 = 48_000;

    /// A silent 120 BPM track with a grid.
    fn load(engine: &Engine) {
        let seconds = 120.0;
        let beats = (0..(seconds * 2.0) as usize)
            .map(|i| Beat {
                time_us: i as i64 * 500_000,
                bar_position: (i % 4) as u8 + 1,
                bpm_centi: 12_000,
            })
            .collect();
        engine
            .load(
                1,
                LoadRequest {
                    track_id: None,
                    source: Source::Samples {
                        sample_rate: RATE,
                        channels: 2,
                        samples: vec![0.0; (seconds * RATE as f64) as usize * 2],
                    },
                    beat_grid: Some(BeatGrid { beats }),
                    cues: vec![],
                    bpm: None,
                    duration_secs: None,
                    auto_gain_db: None,
                },
            )
            .unwrap();
    }

    /// Renders in real time (10 ms at a time) until `done`, up to `limit`.
    fn render_until(engine: &Engine, limit: Duration, mut done: impl FnMut() -> bool) -> bool {
        let started = Instant::now();
        let mut out = vec![0.0; RATE as usize / 100 * 2];
        while started.elapsed() < limit {
            engine.render(&mut out);
            if done() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    fn session_tempo(peer: &AblLink) -> f64 {
        let mut state = SessionState::new();
        peer.capture_app_session_state(&mut state);
        state.tempo()
    }

    /// Two Link instances in one process find each other on loopback.
    #[test]
    fn link_tempo_follows_the_session_both_ways() {
        let engine = Engine::offline(RATE);
        load(&engine);
        engine.play(1).unwrap();
        let status = engine.link_enable(true).unwrap();
        assert!(status.enabled);
        assert_eq!(status.quantum, 4.0);
        // Alone, the session starts at the master deck's tempo.
        assert!((status.tempo_bpm.unwrap() - 120.0).abs() < 1e-6);

        let peer = AblLink::new(120.0);
        peer.enable(true);
        assert!(
            render_until(&engine, Duration::from_secs(15), || {
                engine.link_status().peers >= 1 && peer.num_peers() >= 1
            }),
            "the peer never joined"
        );

        // The peer changes the tempo: TuneOx's master deck follows.
        let mut state = SessionState::new();
        peer.capture_app_session_state(&mut state);
        state.set_tempo(128.0, peer.clock_micros());
        peer.commit_app_session_state(&state);
        assert!(
            render_until(&engine, Duration::from_secs(5), || {
                (engine.deck(1).unwrap().bpm.unwrap() - 128.0).abs() < 0.01
            }),
            "deck at {:?} BPM",
            engine.deck(1).unwrap().bpm
        );

        // TuneOx's master tempo changes: the session (and the peer) follow.
        engine.set_tempo(1, 5.0).unwrap();
        assert!(
            render_until(&engine, Duration::from_secs(5), || {
                (session_tempo(&peer) - 126.0).abs() < 0.01
            }),
            "peer at {} BPM",
            session_tempo(&peer)
        );
        assert!((engine.link_status().tempo_bpm.unwrap() - 126.0).abs() < 0.01);

        // The master deck's bar is locked to the session's phase.
        render_until(&engine, Duration::from_secs(2), || false);
        let error = engine.link_status().phase_error_beats.unwrap();
        assert!(error.abs() < 0.01, "phase error {error} beats");

        let status = engine.link_enable(false).unwrap();
        assert!(!status.enabled);
        assert_eq!(status.tempo_bpm, None);
        // Off: TuneOx's tempo is its own again.
        engine.set_tempo(1, 0.0).unwrap();
        render_until(&engine, Duration::from_millis(300), || false);
        assert!((session_tempo(&peer) - 126.0).abs() < 0.01);
        assert_eq!(engine.deck(1).unwrap().bpm, Some(120.0));
    }
}
