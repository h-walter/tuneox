//! Master tempo (key lock): the deck's tempo changes without its pitch.
//!
//! The track is read at its own speed (resampled to the device rate) into
//! Signalsmith Stretch, which time-stretches it by the deck's rate. The
//! stretcher's output lags its input by [`KeyLock::lead`], so the input is
//! read that far ahead of the read head: what you hear stays at the deck's
//! position, which beat sync, quantize and the waveforms follow.

use signalsmith_stretch::Stretch;

use crate::deck::{Loop, read};

/// Rates outside this range play without key lock (pitch follows tempo).
pub(crate) const MIN_RATE: f64 = 0.25;
pub(crate) const MAX_RATE: f64 = 4.0;
/// Output frames per `process` call; the deck renders 64 at a time.
const CHUNK: usize = 64;
/// The input is re-primed when it drifts this far from where it should be
/// (a jump, a loop ending, a big tempo change).
const DRIFT_SECONDS: f64 = 0.010;

pub(crate) struct KeyLock {
    stretch: Stretch,
    /// Interleaved stereo scratch buffers, allocated once.
    input: Vec<f32>,
    output: Vec<f32>,
    preroll: Vec<f32>,
    input_latency: f64,
    output_latency: f64,
    /// Where the next input sample is read, in seconds of the track.
    feed: f64,
    /// Fractional input frames owed to the next chunk.
    carry: f64,
    primed: bool,
    /// Pitch factor the stretcher transposes by (1 = none).
    transpose: f64,
}

impl KeyLock {
    pub(crate) fn new(device_rate: u32) -> Self {
        let mut stretch = Stretch::preset_default(2, device_rate);
        // The preset's block (0.12 s) plus one interval (0.03 s), the
        // pre-roll Stretch wants on a seek.
        let preroll_frames = (device_rate as f64 * 0.15).ceil() as usize + 1;
        let preroll = vec![0.0; preroll_frames * 2];
        let input = vec![0.0; (CHUNK as f64 * MAX_RATE) as usize * 2 + 4];
        let mut output = vec![0.0; CHUNK * 2];
        // Grows Stretch's own scratch buffers here rather than on the audio
        // thread.
        stretch.seek(&preroll, 1.0);
        stretch.process(&input[..CHUNK * 2], &mut output);
        stretch.reset();
        Self {
            input_latency: stretch.input_latency() as f64,
            output_latency: stretch.output_latency() as f64,
            stretch,
            input,
            output,
            preroll,
            feed: 0.0,
            carry: 0.0,
            primed: false,
            transpose: 1.0,
        }
    }

    /// Transposes the output by `factor` (2 = an octave up).
    pub(crate) fn set_transpose(&mut self, factor: f64) {
        if (factor - self.transpose).abs() > 1e-6 {
            self.transpose = factor;
            self.stretch.set_transpose_factor(factor as f32, None);
        }
    }

    /// How far ahead of what is heard the input is read, in seconds of the
    /// track at `rate`.
    fn lead(&self, rate: f64, device_rate: f64) -> f64 {
        (self.input_latency + self.output_latency * rate) / device_rate
    }

    /// Forgets the stream: the next block starts afresh from the read head.
    pub(crate) fn unprime(&mut self) {
        self.primed = false;
    }

    /// Renders `left.len()` stretched samples heard from `pos` on. False
    /// when the decoder hasn't reached the input yet.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render(
        &mut self,
        pcm: &impl crate::deck::Frames,
        readable: usize,
        done: bool,
        pos: f64,
        rate: f64,
        active_loop: Option<Loop>,
        device_rate: f64,
        left: &mut [f32],
        right: &mut [f32],
    ) -> bool {
        let sample_rate = pcm.sample_rate() as f64;
        let expected = wrap(pos + self.lead(rate, device_rate), active_loop);
        let ahead = (left.len() as f64 * rate + 1.0) / device_rate;
        if !done
            && ((expected.max(self.feed) + ahead) * sample_rate).floor() + 3.0 > readable as f64
        {
            self.primed = false;
            return false;
        }
        if !self.primed || distance(self.feed, expected, active_loop) > DRIFT_SECONDS {
            self.prime(pcm, readable, expected, rate, device_rate);
        }
        let mut start = 0;
        while start < left.len() {
            let n = (left.len() - start).min(CHUNK);
            let frames = self.carry + n as f64 * rate;
            let m = frames.floor() as usize;
            self.carry = frames - m as f64;
            for k in 0..m {
                let (l, r) = read(pcm, sample_rate, readable, self.feed);
                self.input[2 * k] = l;
                self.input[2 * k + 1] = r;
                self.feed = wrap(self.feed + 1.0 / device_rate, active_loop);
            }
            self.stretch
                .process(&self.input[..m * 2], &mut self.output[..n * 2]);
            for i in 0..n {
                left[start + i] = self.output[2 * i];
                right[start + i] = self.output[2 * i + 1];
            }
            start += n;
        }
        true
    }

    fn prime(
        &mut self,
        pcm: &impl crate::deck::Frames,
        readable: usize,
        feed: f64,
        rate: f64,
        device_rate: f64,
    ) {
        let sample_rate = pcm.sample_rate() as f64;
        let frames = self.preroll.len() / 2;
        for k in 0..frames {
            let t = feed - (frames - k) as f64 / device_rate;
            let (l, r) = read(pcm, sample_rate, readable, t);
            self.preroll[2 * k] = l;
            self.preroll[2 * k + 1] = r;
        }
        self.stretch.reset();
        self.stretch.seek(&self.preroll, rate);
        self.feed = feed;
        self.carry = 0.0;
        self.primed = true;
    }
}

/// How far apart two positions are, the short way round a loop.
fn distance(a: f64, b: f64, active_loop: Option<Loop>) -> f64 {
    let d = (a - b).abs();
    match active_loop {
        Some(lp) if lp.len() > 0.0 && lp.contains(a) && lp.contains(b) => d.min(lp.len() - d),
        _ => d,
    }
}

/// `t` brought back into the loop once past its end.
fn wrap(t: f64, active_loop: Option<Loop>) -> f64 {
    match active_loop {
        Some(lp) if t >= lp.end && lp.len() > 0.0 => lp.start + (t - lp.end) % lp.len(),
        _ => t,
    }
}
