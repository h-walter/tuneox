//! The mixer: per-channel 3-band EQ and fader, crossfader, master volume.
//!
//! The EQ is an isolator: Linkwitz-Riley crossovers split each channel into
//! low, mid and high bands that sum back to a flat response, so a band at
//! −∞ dB is a true kill. With every band at 0 dB the channel bypasses the
//! filters (they keep running, so engaging them doesn't click).

use std::f64::consts::PI;

use crate::deck::DECKS;
use crate::fx::{BeatFxSettings, BeatUnit, ColorFx, ColorUnit, FxChannel};

/// Low/mid crossover. A DJM-style isolator split; to be confirmed against
/// rekordbox (research part A).
const LOW_MID_HZ: f64 = 250.0;
/// Mid/high crossover.
const MID_HIGH_HZ: f64 = 2_500.0;

/// EQ gains at or below this many dB kill the band (−∞ dB).
pub const EQ_KILL_DB: f32 = -80.0;
/// The most an EQ band can boost.
pub const EQ_MAX_DB: f32 = 6.0;
/// Auto gain range in dB. rekordbox's knob looks like ±10 dB, but stored
/// track gains reach +14.4 dB.
pub const AUTO_GAIN_MIN_DB: f32 = -24.0;
pub const AUTO_GAIN_MAX_DB: f32 = 24.0;

/// The master limiter's ceiling: −0.3 dBFS.
pub(crate) const LIMIT: f32 = 0.966;
/// How fast the limiter lets go, in seconds to recover most of the way.
const LIMITER_RELEASE_S: f32 = 0.15;
/// Meter fall-back, in dB per second.
const METER_FALL_DB_S: f32 = 20.0;

/// Peak levels (linear, 1 = full scale), falling back at 20 dB/s, and how
/// much the master limiter is turning the mix down.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Default,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
pub struct Levels {
    /// Each deck's channel after its fader and the crossfader (may pass 1:
    /// the limiter catches it).
    pub channels: [f32; DECKS],
    /// Master left and right, after the limiter.
    pub master: [f32; 2],
    /// The limiter's gain reduction in dB (0 when it isn't working).
    pub limiter_db: f32,
}

/// Samples over which gain changes are ramped, to avoid zipper noise.
pub(crate) const RAMP: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ChannelSettings {
    pub volume: f32,
    /// low, mid, high in dB.
    pub eq_db: [f32; 3],
    /// low, mid, high kill switches (rekordbox DUAL PLAYER's HIGH/MID/LOW),
    /// independent of the EQ gains.
    pub kill: [bool; 3],
    /// Per-track loudness trim.
    pub auto_gain_db: f32,
    /// The channel's Sound Colour FX and its knob (−1…1, 0 = off).
    pub color_fx: ColorFx,
    pub color: f32,
    /// Heard in the headphones (pre-fader).
    pub cue: bool,
    /// The channel's own Beat FX (its `channel` is unused).
    pub deck_fx: BeatFxSettings,
}

impl Default for ChannelSettings {
    fn default() -> Self {
        Self {
            volume: 1.0,
            eq_db: [0.0; 3],
            kill: [false; 3],
            auto_gain_db: 0.0,
            color_fx: ColorFx::default(),
            color: 0.0,
            cue: false,
            deck_fx: BeatFxSettings::default(),
        }
    }
}

impl ChannelSettings {
    /// Linear gain of each band: the EQ, or 0 when killed.
    fn band_gains(&self) -> [f32; 3] {
        let mut gains = self.eq_db.map(eq_gain);
        for (gain, kill) in gains.iter_mut().zip(self.kill) {
            if kill {
                *gain = 0.0;
            }
        }
        gains
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct MixerSettings {
    pub channels: [ChannelSettings; DECKS],
    /// −1 = only deck 1, 0 = both, 1 = only deck 2.
    pub crossfader: f32,
    pub master_volume: f32,
    pub beat_fx: BeatFxSettings,
    /// Headphones: 0 = cue only, 1 = master only.
    pub cue_mix: f32,
    /// Headphone and booth levels, 0–1.
    pub phones_level: f32,
    pub booth_level: f32,
}

impl Default for MixerSettings {
    fn default() -> Self {
        Self {
            channels: [ChannelSettings::default(); DECKS],
            crossfader: 0.0,
            master_volume: 1.0,
            beat_fx: BeatFxSettings::default(),
            cue_mix: 0.0,
            phones_level: 0.8,
            booth_level: 0.8,
        }
    }
}

/// Linear gain of an EQ band.
pub(crate) fn eq_gain(db: f32) -> f32 {
    if db <= EQ_KILL_DB {
        0.0
    } else {
        10f32.powf(db.min(EQ_MAX_DB) / 20.0)
    }
}

/// The crossfader side a deck (0-based) is on: decks 1 and 3 on A (0),
/// 2 and 4 on B (1), as rekordbox's 4-deck mixer assigns them by default.
pub(crate) fn side(deck: usize) -> usize {
    deck % 2
}

/// Gains for the A and B sides at crossfader position `x`: a constant-power
/// curve, both at −3 dB in the middle.
pub(crate) fn crossfader_gains(x: f32) -> [f32; 2] {
    let angle = (x.clamp(-1.0, 1.0) + 1.0) * std::f32::consts::FRAC_PI_4;
    let (sin, cos) = angle.sin_cos();
    // Exact at the ends, so a hard cut is silent.
    let fix = |g: f32| if g.abs() < 1e-6 { 0.0 } else { g };
    [fix(cos), fix(sin)]
}

/// A second-order filter section (RBJ cookbook), transposed direct form II.
#[derive(Debug, Clone, Copy, Default)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

enum Kind {
    Low,
    High,
    All,
}

impl Biquad {
    fn new(kind: Kind, freq: f64, sample_rate: f64) -> Self {
        let q = std::f64::consts::FRAC_1_SQRT_2;
        let w0 = 2.0 * PI * (freq / sample_rate).min(0.49);
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * q);
        let (b0, b1, b2) = match kind {
            Kind::Low => ((1.0 - cos) / 2.0, 1.0 - cos, (1.0 - cos) / 2.0),
            Kind::High => ((1.0 + cos) / 2.0, -(1.0 + cos), (1.0 + cos) / 2.0),
            Kind::All => (1.0 - alpha, -2.0 * cos, 1.0 + alpha),
        };
        let a0 = 1.0 + alpha;
        Self {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: -2.0 * cos / a0,
            a2: (1.0 - alpha) / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    #[inline]
    fn process(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

/// Three-band split of one audio channel.
#[derive(Debug, Clone, Copy, Default)]
struct Isolator {
    low: [Biquad; 2],
    rest: [Biquad; 2],
    /// Puts the low band through the same phase shift as mid + high.
    low_align: Biquad,
    mid: [Biquad; 2],
    high: [Biquad; 2],
}

impl Isolator {
    fn new(sample_rate: f64) -> Self {
        let lp1 = Biquad::new(Kind::Low, LOW_MID_HZ, sample_rate);
        let hp1 = Biquad::new(Kind::High, LOW_MID_HZ, sample_rate);
        let lp2 = Biquad::new(Kind::Low, MID_HIGH_HZ, sample_rate);
        let hp2 = Biquad::new(Kind::High, MID_HIGH_HZ, sample_rate);
        Self {
            low: [lp1; 2],
            rest: [hp1; 2],
            low_align: Biquad::new(Kind::All, MID_HIGH_HZ, sample_rate),
            mid: [lp2; 2],
            high: [hp2; 2],
        }
    }

    #[inline]
    fn split(&mut self, x: f64) -> [f64; 3] {
        let low = self.low_align.process(cascade(&mut self.low, x));
        let rest = cascade(&mut self.rest, x);
        let mid = cascade(&mut self.mid, rest);
        let high = cascade(&mut self.high, rest);
        [low, mid, high]
    }
}

/// Two identical Butterworth sections in a row: a Linkwitz-Riley filter.
#[inline]
fn cascade([a, b]: &mut [Biquad; 2], x: f64) -> f64 {
    let y = a.process(x);
    b.process(y)
}

impl Isolator {}

pub(crate) struct Channel {
    filters: [Isolator; 2],
    /// Band gains as applied at the end of the last block.
    bands: [f32; 3],
    /// 1 when the filters are in use, 0 when bypassed; ramps between.
    wet: f32,
    gain: f32,
    color: ColorUnit,
    /// The channel's own Beat FX.
    beat: BeatUnit,
    /// Echo out's echo.
    pub(crate) release: BeatUnit,
}

impl Channel {
    fn new(sample_rate: f64) -> Self {
        Self {
            color: ColorUnit::new(sample_rate as f32),
            beat: BeatUnit::new(sample_rate as f32),
            release: BeatUnit::new(sample_rate as f32),
            filters: [Isolator::new(sample_rate); 2],
            bands: [1.0; 3],
            wet: 0.0,
            gain: 0.0,
        }
    }
}

pub(crate) struct Mixer {
    pub settings: MixerSettings,
    pub(crate) channels: [Channel; DECKS],
    master: f32,
    sample_rate: f32,
    /// The limiter's current gain (1 = not limiting).
    limiter: f32,
    pub levels: Levels,
    /// A channel's signal between the EQ and the fader (sized for the
    /// largest block, so the audio thread doesn't allocate).
    scratch: [Vec<f32>; 2],
    beat: BeatUnit,
    /// The cued channels, pre-fader, for the last block (interleaved stereo).
    pub cue: Vec<f32>,
}

impl Mixer {
    pub(crate) fn new(sample_rate: f64) -> Self {
        let settings = MixerSettings::default();
        let mut mixer = Self {
            settings,
            channels: std::array::from_fn(|_| Channel::new(sample_rate)),
            master: settings.master_volume,
            sample_rate: sample_rate as f32,
            limiter: 1.0,
            levels: Levels::default(),
            scratch: [
                vec![0.0; crate::core::MAX_BLOCK],
                vec![0.0; crate::core::MAX_BLOCK],
            ],
            beat: BeatUnit::new(sample_rate as f32),
            cue: vec![0.0; 2 * crate::core::MAX_BLOCK],
        };
        let xf = crossfader_gains(settings.crossfader);
        for (d, channel) in mixer.channels.iter_mut().enumerate() {
            channel.gain = xf[side(d)];
        }
        mixer
    }

    pub(crate) fn set_sample_rate(&mut self, sample_rate: f64) {
        self.sample_rate = sample_rate as f32;
        for channel in &mut self.channels {
            channel.filters = [Isolator::new(sample_rate); 2];
            channel.color = ColorUnit::new(sample_rate as f32);
            channel.beat = BeatUnit::new(sample_rate as f32);
            channel.release = BeatUnit::new(sample_rate as f32);
        }
        self.beat = BeatUnit::new(sample_rate as f32);
    }

    /// Mixes the decks' stereo signals into `out` (interleaved stereo).
    /// `decks[d]` is `(left, right)` for deck `d`, each `out.len() / 2` long.
    /// `bus` (the preview player, already at its own gain) joins after the
    /// channels, before the master volume. `bpms` are each deck's
    /// tempo and then the master tempo, for effects that follow the beat.
    pub(crate) fn process(
        &mut self,
        decks: &[(&[f32], &[f32]); DECKS],
        bpms: [Option<f64>; DECKS + 1],
        bus: (&[f32], &[f32]),
        out: &mut [f32],
    ) {
        let frames = out.len() / 2;
        out.fill(0.0);
        let fall = 10f32.powf(-METER_FALL_DB_S * frames as f32 / self.sample_rate / 20.0);
        let floor = |x: f32| if x < 1e-4 { 0.0 } else { x };
        let mut peaks = [0f32; DECKS];
        self.beat.settings = self.settings.beat_fx;
        let beat_on = match self.settings.beat_fx.channel {
            FxChannel::Deck1 => 0,
            FxChannel::Deck2 => 1,
            FxChannel::Deck3 => 2,
            FxChannel::Deck4 => 3,
            FxChannel::Master => DECKS,
        };
        if self.scratch[0].len() < frames {
            self.scratch = [vec![0.0; frames], vec![0.0; frames]];
            self.cue = vec![0.0; 2 * frames];
        }
        self.cue[..2 * frames].fill(0.0);
        let xf = crossfader_gains(self.settings.crossfader);
        for (d, &(left, right)) in decks.iter().enumerate() {
            let settings = self.settings.channels[d];
            let channel = &mut self.channels[d];
            let target_bands = settings.band_gains();
            let auto_gain = 10f32.powf(settings.auto_gain_db / 20.0);
            let target_gain = settings.volume.clamp(0.0, 1.0) * xf[side(d)] * auto_gain;
            let target_wet = if target_bands == [1.0; 3] { 0.0 } else { 1.0 };
            let start_bands = channel.bands;
            let start_gain = channel.gain;
            let start_wet = channel.wet;
            // A cued channel is heard in the headphones with its fader down.
            let silent = start_gain == 0.0 && target_gain == 0.0 && !settings.cue;
            let [sl, sr] = &mut self.scratch;
            for i in 0..frames {
                let t = ((i + 1) as f32 / RAMP as f32).min(1.0);
                let lerp = |a: f32, b: f32| a + (b - a) * t;
                let (l, r) = (left[i], right[i]);
                // The filters always run so their state stays warm.
                let bl = channel.filters[0].split(l as f64);
                let br = channel.filters[1].split(r as f64);
                if silent {
                    continue;
                }
                let wet = lerp(start_wet, target_wet);
                let (mut yl, mut yr) = (l, r);
                if wet > 0.0 {
                    let mut el = 0.0;
                    let mut er = 0.0;
                    for band in 0..3 {
                        let g = lerp(start_bands[band], target_bands[band]) as f64;
                        el += g * bl[band];
                        er += g * br[band];
                    }
                    yl = l + (el as f32 - l) * wet;
                    yr = r + (er as f32 - r) * wet;
                }
                sl[i] = yl;
                sr[i] = yr;
            }
            channel.color.set_kind(settings.color_fx);
            channel.color.knob = settings.color;
            if !silent {
                channel
                    .color
                    .process(&mut sl[..frames], &mut sr[..frames], bpms[d]);
                channel.beat.settings = settings.deck_fx;
                if !channel.beat.idle() {
                    channel
                        .beat
                        .process(&mut sl[..frames], &mut sr[..frames], bpms[d]);
                }
                if !channel.release.idle() {
                    channel
                        .release
                        .process(&mut sl[..frames], &mut sr[..frames], bpms[d]);
                    channel.release.tick(frames as u32);
                }
                if beat_on == d {
                    self.beat
                        .process(&mut sl[..frames], &mut sr[..frames], bpms[d]);
                }
                if settings.cue {
                    for i in 0..frames {
                        self.cue[2 * i] += sl[i] * auto_gain;
                        self.cue[2 * i + 1] += sr[i] * auto_gain;
                    }
                }
                for i in 0..frames {
                    let t = ((i + 1) as f32 / RAMP as f32).min(1.0);
                    let gain = start_gain + (target_gain - start_gain) * t;
                    let (yl, yr) = (sl[i] * gain, sr[i] * gain);
                    out[2 * i] += yl;
                    out[2 * i + 1] += yr;
                    peaks[d] = peaks[d].max(yl.abs()).max(yr.abs());
                }
            }
            let done = frames >= RAMP;
            let reach = |a: f32, b: f32| {
                if done {
                    b
                } else {
                    a + (b - a) * (frames as f32 / RAMP as f32)
                }
            };
            for band in 0..3 {
                channel.bands[band] = reach(start_bands[band], target_bands[band]);
            }
            channel.gain = reach(start_gain, target_gain);
            channel.wet = reach(start_wet, target_wet);
        }
        for (level, peak) in self.levels.channels.iter_mut().zip(peaks) {
            *level = floor(peak.max(*level * fall));
        }
        if beat_on == DECKS && !self.beat.idle() {
            let [sl, sr] = &mut self.scratch;
            for (i, frame) in out.as_chunks::<2>().0.iter().enumerate() {
                (sl[i], sr[i]) = (frame[0], frame[1]);
            }
            self.beat
                .process(&mut sl[..frames], &mut sr[..frames], bpms[DECKS]);
            for (i, frame) in out.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                (frame[0], frame[1]) = (sl[i], sr[i]);
            }
        }
        let target_master = self.settings.master_volume.clamp(0.0, 1.0);
        let start_master = self.master;
        let (bus_left, bus_right) = bus;
        let release = (-1.0 / (LIMITER_RELEASE_S * self.sample_rate)).exp();
        let (mut master_peak, mut least_gain) = ([0f32; 2], 1f32);
        for (i, frame) in out.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let t = ((i + 1) as f32 / RAMP as f32).min(1.0);
            let g = start_master + (target_master - start_master) * t;
            let (bl, br) = (bus_left[i], bus_right[i]);
            let (l, r) = ((frame[0] + bl) * g, (frame[1] + br) * g);
            // Stereo-linked peak limiter: down at once to keep the louder
            // side at the ceiling, back up smoothly.
            let peak = l.abs().max(r.abs());
            let needed = if peak > LIMIT { LIMIT / peak } else { 1.0 };
            self.limiter = needed.min(1.0 - (1.0 - self.limiter) * release);
            least_gain = least_gain.min(self.limiter);
            frame[0] = (l * self.limiter).clamp(-1.0, 1.0);
            frame[1] = (r * self.limiter).clamp(-1.0, 1.0);
            master_peak[0] = master_peak[0].max(frame[0].abs());
            master_peak[1] = master_peak[1].max(frame[1].abs());
        }
        for (level, peak) in self.levels.master.iter_mut().zip(master_peak) {
            *level = floor(peak.max(*level * fall));
        }
        let reduction = 20.0 * least_gain.log10();
        self.levels.limiter_db = if reduction > -0.01 { 0.0 } else { reduction };
        self.master = if frames >= RAMP {
            target_master
        } else {
            start_master + (target_master - start_master) * (frames as f32 / RAMP as f32)
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Decks 1 and 2 as given, 3 and 4 silent.
    fn two<'a>(
        a: (&'a [f32], &'a [f32]),
        b: (&'a [f32], &'a [f32]),
    ) -> [(&'a [f32], &'a [f32]); DECKS] {
        let silent: &'a [f32] = Vec::leak(vec![0.0; a.0.len()]);
        [a, b, (silent, silent), (silent, silent)]
    }

    #[test]
    fn the_limiter_keeps_the_master_under_full_scale_and_meters_show_it() {
        let mut mixer = Mixer::new(48_000.0);
        // Both decks at full scale, in phase: +6 dB over before the limiter.
        let n = 2048;
        let tone: Vec<f32> = (0..n).map(|i| (i as f32 * 0.05).sin()).collect();
        let silence = vec![0.0; n];
        let mut out = vec![0.0; 2 * n];
        mixer.settings.crossfader = 0.0;
        mixer.process(
            &two((&tone, &tone), (&tone, &tone)),
            [None; DECKS + 1],
            (&silence, &silence),
            &mut out,
        );
        let peak = out.iter().fold(0f32, |m: f32, x: &f32| m.max(x.abs()));
        assert!(peak <= LIMIT + 1e-6, "{peak}");
        assert!(peak > 0.9, "{peak}");
        let levels = mixer.levels;
        assert!(
            levels.channels[0] > 0.6 && levels.channels[1] > 0.6,
            "{levels:?}"
        );
        assert!(levels.limiter_db < -2.0, "{levels:?}");
        assert!((levels.master[0] - peak).abs() < 1e-6);
        // Quiet again: no limiting, meters fall back.
        for _ in 0..50 {
            mixer.process(
                &two((&silence, &silence), (&silence, &silence)),
                [None; DECKS + 1],
                (&silence, &silence),
                &mut out,
            );
        }
        assert_eq!(mixer.levels.limiter_db, 0.0);
        assert!(mixer.levels.master[0] < 0.1, "{:?}", mixer.levels);
    }

    #[test]
    fn a_channels_colour_fx_plays_between_eq_and_fader() {
        let mut mixer = Mixer::new(48_000.0);
        let n = 1024;
        let low: Vec<f32> = (0..n)
            .map(|i| (2.0 * std::f32::consts::PI * 60.0 * i as f32 / 48_000.0).sin() * 0.5)
            .collect();
        let silence = vec![0.0; n];
        let mut out = vec![0.0; 2 * n];
        let mut run = |mixer: &mut Mixer| {
            let mut total = 0.0;
            for _ in 0..20 {
                mixer.process(
                    &two((&low, &low), (&silence, &silence)),
                    [None; DECKS + 1],
                    (&silence, &silence),
                    &mut out,
                );
                total = out.iter().map(|x| x * x).sum::<f32>();
            }
            total
        };
        let dry = run(&mut mixer);
        mixer.settings.channels[0].color = 0.9; // the filter, high-pass
        let filtered = run(&mut mixer);
        assert!(filtered < dry * 0.01, "{filtered} vs {dry}");
        mixer.settings.channels[0].color = 0.0;
        assert!((run(&mut mixer) - dry).abs() < dry * 0.01, "back to dry");
    }

    #[test]
    fn beat_fx_plays_on_the_channel_or_master_it_is_assigned_to() {
        use crate::fx::{BeatFx, FxChannel};
        // A steady signal on deck 1 only; Trans at 120 BPM shuts the second half of each beat.
        let n = 1024;
        let steady = vec![0.5f32; n];
        let silence = vec![0.0; n];
        let mut out = vec![0.0; 2 * n];
        let quiet_blocks = |mixer: &mut Mixer, out: &mut Vec<f32>, deck: usize| {
            let mut quiet = 0;
            for _ in 0..47 {
                // ~1 s at 48 kHz.
                let decks = if deck == 0 {
                    &two((&steady[..], &steady[..]), (&silence[..], &silence[..]))
                } else {
                    &two((&silence[..], &silence[..]), (&steady[..], &steady[..]))
                };
                mixer.process(decks, [Some(120.0); DECKS + 1], (&silence, &silence), out);
                quiet += (out[2 * n - 2].abs() < 0.01) as usize;
            }
            quiet
        };
        for (channel, deck, cut) in [
            (FxChannel::Master, 0, true),
            (FxChannel::Deck1, 0, true),
            (FxChannel::Deck2, 0, false),
        ] {
            let mut mixer = Mixer::new(48_000.0);
            mixer.settings.beat_fx = BeatFxSettings {
                fx: BeatFx::Trans,
                beats: 1.0,
                level: 1.0,
                on: true,
                channel,
            };
            let quiet = quiet_blocks(&mut mixer, &mut out, deck);
            assert_eq!(quiet > 15, cut, "{channel:?}: {quiet} quiet blocks");
        }
        // A deck's own Beat FX cuts that deck only, whatever the global unit does.
        for (deck, cut) in [(0, true), (1, false)] {
            let mut mixer = Mixer::new(48_000.0);
            mixer.settings.channels[0].deck_fx = BeatFxSettings {
                fx: BeatFx::Trans,
                beats: 1.0,
                level: 1.0,
                on: true,
                channel: FxChannel::Master,
            };
            let quiet = quiet_blocks(&mut mixer, &mut out, deck);
            assert_eq!(quiet > 15, cut, "deck {deck}: {quiet} quiet blocks");
        }
    }

    #[test]
    fn a_cued_channel_is_heard_pre_fader_on_the_cue_bus() {
        let n = 256;
        let tone: Vec<f32> = (0..n).map(|i| (i as f32 * 0.1).sin() * 0.5).collect();
        let silence = vec![0.0; n];
        let mut out = vec![0.0; 2 * n];
        let mut mixer = Mixer::new(48_000.0);
        mixer.settings.channels[0].volume = 0.0;
        mixer.settings.channels[0].cue = true;
        for _ in 0..4 {
            out.fill(0.0);
            mixer.process(
                &two((&tone, &tone), (&silence, &silence)),
                [None; DECKS + 1],
                (&silence, &silence),
                &mut out,
            );
        }
        assert!(
            out.iter().all(|x| *x == 0.0),
            "fader down: nothing on master"
        );
        assert!(
            (mixer.cue[2 * 100] - tone[100]).abs() < 1e-3,
            "the cue bus has the channel"
        );
        mixer.settings.channels[0].cue = false;
        mixer.process(
            &two((&tone, &tone), (&silence, &silence)),
            [None; DECKS + 1],
            (&silence, &silence),
            &mut out,
        );
        assert!(
            mixer.cue[..2 * n].iter().all(|x| *x == 0.0),
            "uncued: empty"
        );
    }

    #[test]
    fn crossfader_curve() {
        assert_eq!(crossfader_gains(-1.0), [1.0, 0.0]);
        assert_eq!(crossfader_gains(1.0), [0.0, 1.0]);
        let [a, b] = crossfader_gains(0.0);
        assert!((a - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6);
        assert!((b - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6);
    }

    #[test]
    fn eq_gains() {
        assert_eq!(eq_gain(0.0), 1.0);
        assert_eq!(eq_gain(EQ_KILL_DB), 0.0);
        assert_eq!(eq_gain(-200.0), 0.0);
        assert!((eq_gain(6.0) - 1.9953).abs() < 1e-3);
        assert!((eq_gain(12.0) - 1.9953).abs() < 1e-3);
    }

    #[test]
    fn isolator_bands_sum_flat() {
        // An impulse through the split, summed, has a flat magnitude response.
        let mut iso = Isolator::new(48_000.0);
        let n = 4096;
        let response: Vec<f64> = (0..n)
            .map(|i| iso.split(if i == 0 { 1.0 } else { 0.0 }).iter().sum())
            .collect();
        for freq in [40.0, 250.0, 1000.0, 2500.0, 12_000.0] {
            let w = 2.0 * PI * freq / 48_000.0;
            let (mut re, mut im) = (0.0, 0.0);
            for (k, h) in response.iter().enumerate() {
                re += h * (w * k as f64).cos();
                im -= h * (w * k as f64).sin();
            }
            let mag = (re * re + im * im).sqrt();
            assert!((mag - 1.0).abs() < 1e-3, "{freq} Hz: {mag}");
        }
    }
}
