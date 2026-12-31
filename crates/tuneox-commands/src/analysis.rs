//! TuneOx's own analysis (waveforms, auto gain, BPM, beat grid and key) for tracks rekordbox
//! never analysed. The desktop app runs it on background threads
//! ([`Analyzer`]); without one, `analyze_tracks` analyses before returning.

use std::collections::{HashSet, VecDeque};
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_audio::{AUTO_GAIN_MAX_DB, AUTO_GAIN_MIN_DB, analyze_file};
use tuneox_core::TrackId;
use tuneox_library::Library;

use crate::{Command, Context, CountOutput, Effect, NoInput, Result};

/// Loudness the auto gain brings tracks to: rekordbox's. Fitted on 395
/// rekordbox-analysed tracks, it matches rekordbox's gain within 0.11 dB
/// (median), and within 1 dB for 99 % of them.
const TARGET_LUFS: f64 = -10.0;
/// Finished tracks `analysis_status` remembers.
const RECENT: usize = 1000;

/// What analysis does: rekordbox's Track Analysis Setting, plus Generate
/// cues. Saved as the `analysis` app setting.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase")]
pub struct AnalysisParts {
    /// BPM and beat grid.
    pub bpm_grid: bool,
    pub key: bool,
    /// Phrases (TuneOx's own; rekordbox's are kept where it has them).
    pub phrases: bool,
    /// Vocal positions (TuneOx's own; rekordbox's are kept where it has them).
    pub vocals: bool,
    /// Generate cues (generate_cues with apply) after the rest.
    pub cues: bool,
}

impl Default for AnalysisParts {
    fn default() -> Self {
        Self {
            bpm_grid: true,
            key: true,
            phrases: true,
            vocals: true,
            cues: false,
        }
    }
}

/// The parts the `analysis` setting asks for.
pub(crate) fn parts_setting(ctx: &Context) -> AnalysisParts {
    crate::app_settings::read(ctx)
        .ok()
        .and_then(|s| serde_json::from_value(s.get("analysis")?.clone()).ok())
        .unwrap_or_default()
}

/// A queued track: `redo` (asked for by name) replaces its grid, key,
/// phrases and vocals too, and analyses tracks rekordbox analysed.
#[derive(Debug, Clone, Copy)]
struct Job {
    redo: bool,
    parts: AnalysisParts,
}

/// Analyses one track and saves the result; returns whether it worked.
fn analyze_one(library: &Library, id: TrackId, job: Job) -> bool {
    let Job { redo, parts } = job;
    let Ok(Some(track)) = library.track(id) else {
        return false;
    };
    let analysis = analyze_file(Path::new(&track.info.path));
    // rekordbox's analysis (unless asked to redo it) or a locked one stays;
    // only the embedding is added.
    let keep =
        track.info.analysis_locked || (!redo && library.analysis_dir(id).ok().flatten().is_some());
    if keep {
        return match &analysis {
            Ok(a) => {
                // Its own scrolling waveform, as rekordbox's deck draws from
                // the audio: the ANLZ detail can all but drop a quiet intro.
                // Nothing else of rekordbox's analysis changes.
                if !has_own_detail(library, id) {
                    let _ = library.save_analysis(
                        id,
                        a.loudness_lufs,
                        None,
                        &a.waveforms,
                        None,
                        None,
                        None,
                        false,
                    );
                }
                let _ = crate::vocals::detect_missing(library, id, &a.vocal, false);
                a.embedding
                    .as_ref()
                    .is_some_and(|e| library.save_embedding(id, e).is_ok())
            }
            Err(_) => false,
        };
    }
    let result = match &analysis {
        Ok(a) => {
            let gain = a.loudness_lufs.map(|l| {
                let db = (TARGET_LUFS - l).clamp(AUTO_GAIN_MIN_DB as f64, AUTO_GAIN_MAX_DB as f64);
                (db * 10.0).round() / 10.0
            });
            let tempo = a
                .tempo
                .as_ref()
                .map(|t| (t.bpm, &t.grid))
                .filter(|_| parts.bpm_grid);
            let key = a.key.map(|k| (k.key, k.confidence)).filter(|_| parts.key);
            library
                .save_analysis(
                    id,
                    a.loudness_lufs,
                    gain,
                    &a.waveforms,
                    tempo,
                    key,
                    None,
                    redo,
                )
                .and_then(|()| {
                    a.embedding
                        .as_ref()
                        .map_or(Ok(()), |e| library.save_embedding(id, e))
                })
        }
        Err(e) => library.save_analysis(id, None, None, &[], None, None, Some(e), false),
    };
    // Phrases and vocals from the new grid and waveform, unless it has some
    // (or redoing them); then cues from all that.
    if result.is_ok()
        && let Ok(a) = &analysis
    {
        if parts.phrases {
            let _ = crate::phrase_detect::detect_missing(library, id, redo);
        }
        if parts.vocals {
            let _ = crate::vocals::detect_missing(library, id, &a.vocal, redo);
        }
        if parts.cues {
            let _ = crate::suggest::generate_cues(
                library,
                crate::suggest::GenerateCuesInput {
                    track_id: id,
                    apply: true,
                },
            );
        }
    }
    result.is_ok() && analysis.is_ok()
}

#[derive(Default)]
struct State {
    /// Tracks to analyse, and whether to redo their grids.
    queue: VecDeque<(TrackId, Job)>,
    /// Tracks being analysed now.
    running: Vec<TrackId>,
    done: u64,
    failed: u64,
    /// Finished tracks with their sequence numbers, oldest first.
    finished: VecDeque<(u64, TrackId)>,
    seq: u64,
}

type Shared = Arc<(Mutex<State>, Condvar)>;

/// Background analysis on its own library connections, one per worker.
/// Clones share the same queue and workers.
#[derive(Clone)]
pub struct Analyzer {
    shared: Shared,
}

impl Analyzer {
    /// Starts workers (all cores but two; half of them while a deck or the
    /// preview is playing) on the library at `path`. With
    /// `engine`, a deck holding a track shows its new analysis at once.
    pub fn start(path: &Path, engine: Option<tuneox_audio::Engine>) -> Result<Self> {
        let shared: Shared = Arc::default();
        // Half the cores always; all but two while nothing is playing, so
        // playback keeps its headroom.
        let cores = std::thread::available_parallelism().map_or(2, |n| n.get());
        let always = (cores / 2).max(1);
        let workers = cores.saturating_sub(2).max(always);
        for i in 0..workers {
            let idle_only = i >= always;
            let mut library = Library::open(path)?;
            library.set_lock_wait(std::time::Duration::from_secs(10))?;
            let shared = shared.clone();
            let engine = engine.clone();
            std::thread::Builder::new()
                .name("tuneox-analyze".into())
                .spawn(move || work(&library, &shared, engine.as_ref(), idle_only))?;
        }
        Ok(Self { shared })
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.shared.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Whether a deck or the preview player is playing.
fn playing(engine: Option<&tuneox_audio::Engine>) -> bool {
    engine
        .is_some_and(|e| (1..=4).any(|d| e.deck(d).is_ok_and(|s| s.playing)) || e.preview().playing)
}

/// `idle_only` workers take no job while something is playing.
fn work(
    library: &Library,
    shared: &Shared,
    engine: Option<&tuneox_audio::Engine>,
    idle_only: bool,
) {
    let (state, wake) = &**shared;
    loop {
        let (id, job) = {
            let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if idle_only && !s.queue.is_empty() && playing(engine) {
                    s = wake
                        .wait_timeout(s, std::time::Duration::from_secs(1))
                        .unwrap_or_else(|e| e.into_inner())
                        .0;
                    continue;
                }
                if let Some(job) = s.queue.pop_front() {
                    s.running.push(job.0);
                    break job;
                }
                s = wake.wait(s).unwrap_or_else(|e| e.into_inner());
            }
        };
        let loaded = engine.filter(|e| !e.decks_with(id).is_empty());
        let before = loaded.and_then(|_| crate::decks::deck_view(library, id).ok());
        let ok = analyze_one(library, id, job);
        // A first BPM or key. Only adding: this isn't part of an edit, and
        // taking a playlist away here could stop an older one being undone.
        if ok && let Err(e) = library.refresh_smart_folders(false) {
            eprintln!("smart folders after analysing {id}: {e}");
        }
        if let (Some(engine), Some(before)) = (loaded, before) {
            crate::decks::push_deck_views(engine, library, &[(id, before)]);
        }
        let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(at) = s.running.iter().position(|&r| r == id) {
            s.running.swap_remove(at);
        }
        if ok {
            s.done += 1
        } else {
            s.failed += 1
        }
        s.seq += 1;
        let seq = s.seq;
        s.finished.push_back((seq, id));
        if s.finished.len() > RECENT {
            s.finished.pop_front();
        }
    }
}

fn has_own_detail(library: &Library, id: TrackId) -> bool {
    use tuneox_core::{WaveformResolution, WaveformStyle};
    library
        .generated_waveform(id, WaveformStyle::Rgb, WaveformResolution::Detail)
        .is_ok_and(|w| w.is_some())
}

/// A track loaded on a deck with only rekordbox's analysis (one played from
/// a stick, say) gets TuneOx's own waveforms in the background. In the app
/// only: elsewhere loading mustn't wait for a decode.
pub(crate) fn queue_own_waveforms(ctx: &Context, id: TrackId) {
    let Some(analyzer) = &ctx.analyzer else {
        return;
    };
    if ctx.library.analysis_dir(id).ok().flatten().is_none() || has_own_detail(&ctx.library, id) {
        return;
    }
    let mut s = analyzer.state();
    if !s.queue.iter().any(|(q, _)| *q == id) {
        let parts = parts_setting(ctx);
        s.queue.push_back((id, Job { redo: false, parts }));
    }
    drop(s);
    analyzer.shared.1.notify_all();
}

/// Analyses those of `ids` that have no analysis yet and waits for them: a
/// track copied to a stick just after it was added would go there without a
/// waveform, beat grid, BPM or key. Stops waiting once `stop` says so.
pub(crate) fn finish_first(
    ctx: &mut Context,
    ids: &HashSet<TrackId>,
    stop: impl Fn() -> bool,
) -> Result<()> {
    let mut wanted = ctx.library.tracks_to_analyze()?;
    wanted.retain(|id| ids.contains(id));
    let total = wanted.len() as u64;
    if total == 0 {
        return Ok(());
    }
    let job = Job {
        redo: false,
        parts: parts_setting(ctx),
    };
    let Some(analyzer) = ctx.analyzer.clone() else {
        // On its own connection, as the analyzer's are, so undoing the edit
        // this is part of leaves the analysis.
        let own = ctx.library_path.as_deref().map(Library::open).transpose()?;
        for (i, id) in wanted.into_iter().enumerate() {
            if stop() {
                break;
            }
            ctx.progress("analyzing", i as u64, total);
            analyze_one(own.as_ref().unwrap_or(&ctx.library), id, job);
        }
        return Ok(());
    };
    {
        // Ahead of the rest of the queue, each track once.
        let mut s = analyzer.state();
        let (mut first, rest): (VecDeque<_>, VecDeque<_>) =
            s.queue.drain(..).partition(|(id, _)| wanted.contains(id));
        for &id in &wanted {
            if !s.running.contains(&id) && !first.iter().any(|(q, _)| *q == id) {
                first.push_back((id, job));
            }
        }
        first.extend(rest);
        s.queue = first;
    }
    analyzer.shared.1.notify_all();
    loop {
        let left = {
            let s = analyzer.state();
            let busy =
                |id: &&TrackId| s.running.contains(id) || s.queue.iter().any(|q| q.0 == **id);
            wanted.iter().filter(busy).count() as u64
        };
        if left == 0 || stop() {
            return Ok(());
        }
        ctx.progress("analyzing", total - left, total);
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

pub struct AnalyzeTracks;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnalyzeTracksInput {
    /// Tracks to (re)analyse, as rekordbox's Analyze Track does: their beat
    /// grid (unless edited by hand), key, phrases and vocals are redone, and
    /// tracks rekordbox analysed are analysed too (keeping its phrases and
    /// vocals); locked tracks are left alone. Leave out for every
    /// collection track that has no analysis yet.
    #[serde(default)]
    pub ids: Option<Vec<TrackId>>,
    /// Also compute audio embeddings (for suggest_tracks) for every
    /// collection track without one, including tracks with rekordbox
    /// analysis, whose analysis is left as it is. Decodes each track once.
    #[serde(default)]
    pub embeddings: bool,
    /// What to analyse; default: the `analysis` setting (BPM and grid, key,
    /// phrases and vocals; not cues unless set).
    #[serde(default)]
    pub parts: Option<AnalysisParts>,
}

impl Command for AnalyzeTracks {
    const NAME: &'static str = "analyze_tracks";
    const DESCRIPTION: &'static str = "Analyses tracks: waveforms (3-band, rgb, blue), loudness \
        (sets the auto gain unless the track has one), then what `parts` (default: the `analysis` app setting) \
        asks for: a constant-tempo BPM and beat grid, key, phrases, vocal positions and Generate cues (off \
        unless set). Without ids, every collection track without analysis, filling in only what's missing. \
        With ids, as rekordbox's Analyze Track: grid (unless edited by hand), key, phrases and vocals are \
        redone, tracks rekordbox analysed included (its phrases and vocals are kept); locked tracks are \
        skipped. In the desktop app it runs in the background (see analysis_status); elsewhere it finishes \
        before returning. count = tracks queued.";
    const EFFECT: Effect = Effect::Edit;
    type Input = AnalyzeTracksInput;
    type Output = CountOutput;

    fn run(ctx: &mut Context, input: AnalyzeTracksInput) -> Result<CountOutput> {
        // Asked for by name (the track menu's Analyze): redo it all.
        let job = Job {
            redo: input.ids.is_some(),
            parts: input.parts.unwrap_or_else(|| parts_setting(ctx)),
        };
        let asked = input.ids.clone();
        let mut ids = match input.ids {
            None => ctx.library.tracks_to_analyze()?,
            Some(ids) => {
                let mut keep = Vec::new();
                for id in ids {
                    if ctx
                        .library
                        .track(id)?
                        .is_some_and(|t| !t.info.analysis_locked)
                    {
                        keep.push(id);
                    }
                }
                keep
            }
        };
        if input.embeddings {
            let have: std::collections::HashSet<TrackId> = ctx
                .library
                .embeddings()?
                .into_iter()
                .map(|(id, _)| id)
                .collect();
            let candidates = match asked {
                Some(asked) => asked,
                None => {
                    let mut all = Vec::new();
                    let mut offset = 0;
                    loop {
                        let page = ctx.library.tracks(offset, 1000)?;
                        if page.is_empty() {
                            break;
                        }
                        offset += page.len() as u32;
                        all.extend(page.into_iter().map(|t| t.id));
                    }
                    all
                }
            };
            ids.extend(candidates.into_iter().filter(|id| !have.contains(id)));
            ids.sort_unstable();
            ids.dedup();
        }
        let count = ids.len() as u64;
        match &ctx.analyzer {
            Some(analyzer) => {
                let mut s = analyzer.state();
                let running = s.running.clone();
                for id in ids {
                    match s.queue.iter_mut().find(|(q, _)| *q == id) {
                        Some(queued) => {
                            queued.1.redo |= job.redo;
                            queued.1.parts = job.parts;
                        }
                        // Being analysed for the first time already.
                        None if !job.redo && running.contains(&id) => {}
                        None => s.queue.push_back((id, job)),
                    }
                }
                drop(s);
                analyzer.shared.1.notify_all();
            }
            None => {
                for (i, id) in ids.into_iter().enumerate() {
                    ctx.progress("analyzing", i as u64, count);
                    analyze_one(&ctx.library, id, job);
                }
            }
        }
        Ok(CountOutput { count })
    }
}

pub struct SetAnalysisLock;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetAnalysisLockInput {
    pub ids: Vec<TrackId>,
    pub locked: bool,
}

impl Command for SetAnalysisLock {
    const NAME: &'static str = "set_analysis_lock";
    const DESCRIPTION: &'static str = "Locks or unlocks tracks' analysis (rekordbox's analysis lock): analysis then \
        leaves their BPM, key and beat grid alone and the beat grid can't be edited. Set BPM and key by hand with \
        update_tracks, then lock. count = tracks changed.";
    const EFFECT: Effect = Effect::Edit;
    type Input = SetAnalysisLockInput;
    type Output = CountOutput;

    fn run(ctx: &mut Context, input: SetAnalysisLockInput) -> Result<CountOutput> {
        let count = ctx.library.set_analysis_lock(&input.ids, input.locked)? as u64;
        Ok(CountOutput { count })
    }
}

pub struct AnalysisStatus;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnalysisStatusInput {
    /// `seq` from the last call: `finished` then lists tracks finished since.
    #[serde(default)]
    pub since: u64,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct AnalysisStatusOutput {
    pub queued: u64,
    pub running: u64,
    /// Finished since the app started.
    pub done: u64,
    pub failed: u64,
    pub seq: u64,
    /// Tracks finished after `since` (the most recent 1000).
    pub finished: Vec<TrackId>,
}

impl Command for AnalysisStatus {
    const NAME: &'static str = "analysis_status";
    const DESCRIPTION: &'static str = "Progress of background analysis: tracks queued, running, done and failed, \
        and which finished since the `seq` of an earlier call.";
    const EFFECT: Effect = Effect::Read;
    type Input = AnalysisStatusInput;
    type Output = AnalysisStatusOutput;

    fn run(ctx: &mut Context, input: AnalysisStatusInput) -> Result<AnalysisStatusOutput> {
        let Some(analyzer) = &ctx.analyzer else {
            return Ok(AnalysisStatusOutput {
                queued: 0,
                running: 0,
                done: 0,
                failed: 0,
                seq: 0,
                finished: vec![],
            });
        };
        let s = analyzer.state();
        Ok(AnalysisStatusOutput {
            queued: s.queue.len() as u64,
            running: s.running.len() as u64,
            done: s.done,
            failed: s.failed,
            seq: s.seq,
            finished: s
                .finished
                .iter()
                .filter(|(n, _)| *n > input.since)
                .map(|(_, id)| *id)
                .collect(),
        })
    }
}

pub struct CancelAnalysis;

impl Command for CancelAnalysis {
    const NAME: &'static str = "cancel_analysis";
    const DESCRIPTION: &'static str = "Drops the tracks waiting for analysis; tracks already being analysed finish. count = tracks dropped.";
    const EFFECT: Effect = Effect::Edit;
    type Input = NoInput;
    type Output = CountOutput;

    fn run(ctx: &mut Context, _: NoInput) -> Result<CountOutput> {
        let count = ctx.analyzer.as_ref().map_or(0, |a| {
            let mut s = a.state();
            let n = s.queue.len() as u64;
            s.queue.clear();
            n
        });
        Ok(CountOutput { count })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::Path;

    use serde_json::{Value, json};
    use tuneox_library::Library;

    use super::Analyzer;
    use crate::{Context, run_json};

    /// Two seconds of a 100 Hz mono sine at half scale.
    fn write_wav(path: &Path) {
        let rate = 44_100u32;
        let data: Vec<u8> = (0..rate * 2)
            .flat_map(|i| {
                let v = (16384.0
                    * (2.0 * std::f64::consts::PI * 100.0 * i as f64 / rate as f64).sin())
                    as i16;
                v.to_le_bytes()
            })
            .collect();
        let mut body = b"WAVEfmt ".to_vec();
        body.extend(16u32.to_le_bytes());
        body.extend([1u16, 1].map(u16::to_le_bytes).concat()); // PCM, mono
        body.extend(rate.to_le_bytes());
        body.extend((rate * 2).to_le_bytes());
        body.extend([2u16, 16].map(u16::to_le_bytes).concat());
        body.extend(b"data");
        body.extend((data.len() as u32).to_le_bytes());
        body.extend(data);
        let mut file = b"RIFF".to_vec();
        file.extend((body.len() as u32).to_le_bytes());
        file.extend(body);
        std::fs::write(path, file).unwrap();
    }

    fn run(ctx: &mut Context, name: &str, input: Value) -> Value {
        run_json(ctx, name, input).unwrap()
    }

    /// A mono 16-bit WAV of `secs` seconds from `f(t)`.
    pub(crate) fn write_signal(path: &Path, secs: f64, f: impl Fn(f64, u32) -> f64) {
        let rate = 44_100u32;
        let data: Vec<u8> = (0..(secs * rate as f64) as u32)
            .flat_map(|i| {
                ((f(i as f64 / rate as f64, i) * 16384.0).clamp(-32768.0, 32767.0) as i16)
                    .to_le_bytes()
            })
            .collect();
        let mut body = b"WAVEfmt ".to_vec();
        body.extend(16u32.to_le_bytes());
        body.extend([1u16, 1].map(u16::to_le_bytes).concat());
        body.extend(rate.to_le_bytes());
        body.extend((rate * 2).to_le_bytes());
        body.extend([2u16, 16].map(u16::to_le_bytes).concat());
        body.extend(b"data");
        body.extend((data.len() as u32).to_le_bytes());
        body.extend(data);
        let mut file = b"RIFF".to_vec();
        file.extend((body.len() as u32).to_le_bytes());
        file.extend(body);
        std::fs::write(path, file).unwrap();
    }

    /// Kick on the beat, noisy hat on the off-beat.
    pub(crate) fn groove(bpm: f64) -> impl Fn(f64, u32) -> f64 {
        move |t, i| {
            let period = 60.0 / bpm;
            let since = t % period;
            let noise = ((i.wrapping_mul(1_103_515_245).wrapping_add(12_345) >> 16) as f64
                / 32_768.0)
                - 1.0;
            let hat = (t + period / 2.0) % period;
            0.8 * (-since * 25.0).exp() * (2.0 * std::f64::consts::PI * 55.0 * since).sin()
                + 0.2 * noise * (-hat * 60.0).exp()
        }
    }

    #[test]
    fn finds_vocals_during_analysis_and_prefers_rekordbox_s() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("track.wav");
        // 120 BPM groove with a pitched line (vibrato, swells, glides) at 16–32 s.
        let beat = groove(120.0);
        write_signal(&path, 48.0, move |t, i| {
            let tau = std::f64::consts::TAU;
            let voice = if (16.0..32.0).contains(&t) {
                let note = [220.0, 247.0, 262.0, 247.0][(t / 2.0) as usize % 4];
                // Phase of a tone gliding by vibrato: integrate the frequency.
                let phase = tau * note * t - note * 0.02 / 5.5 * (tau * 5.5 * t).cos();
                let swell = 0.6 + 0.4 * (tau * 4.0 * t).sin();
                0.3 * swell
                    * (1..=6)
                        .map(|h| (h as f64 * phase).sin() / h as f64)
                        .sum::<f64>()
            } else {
                0.0
            };
            0.6 * beat(t, i) + voice
        });
        let db = dir.path().join("library.db");
        let mut ctx = Context::new(Library::open(&db).unwrap(), Some(db.clone()));
        ctx.music_folder = Some(dir.path().join("Music"));
        run(&mut ctx, "add_files", json!({ "paths": [path] }));
        let none = run(&mut ctx, "get_vocal_regions", json!({ "track_id": 1 }));
        assert_eq!(none["source"], Value::Null);
        run(&mut ctx, "analyze_tracks", json!({}));
        let found = run(&mut ctx, "get_vocal_regions", json!({ "track_id": 1 }));
        assert_eq!(found["source"], "tuneox");
        // Where it finds them is measured against rekordbox's analysis of
        // real tracks (A09); a synthetic tone doesn't sound like a voice.
        assert!(found["regions"].is_array(), "{found}");
        let again = run(&mut ctx, "detect_vocals", json!({ "track_id": 1 }));
        assert_eq!(again["regions"], found["regions"]);

        // rekordbox's PVDI wins: 1024-sample frames at 22 050 Hz, level 0–4.
        let anlz = dir.path().join("anlz");
        std::fs::create_dir(&anlz).unwrap();
        let mut levels = vec![0u8; 100];
        levels[10..20].fill(3);
        let header = [
            &b"PVDI"[..],
            &24u32.to_be_bytes(),
            &(24 + levels.len() as u32).to_be_bytes(),
            &1024u32.to_be_bytes(),
            &22050u16.to_be_bytes(),
            &[0, 1],
            &(levels.len() as u32).to_be_bytes(),
        ]
        .concat();
        let section = [header, levels].concat();
        let file = [
            &b"PMAI"[..],
            &28u32.to_be_bytes(),
            &(28 + section.len() as u32).to_be_bytes(),
            &[0; 16],
            &section,
        ]
        .concat();
        std::fs::write(anlz.join("ANLZ0000.2EX"), file).unwrap();
        ctx.library
            .set_analysis_dir(1, &anlz.display().to_string())
            .unwrap();
        let theirs = run(&mut ctx, "get_vocal_regions", json!({ "track_id": 1 }));
        assert_eq!(theirs["source"], "rekordbox");
        assert_eq!(
            theirs["regions"],
            json!([{ "start_us": 464_399, "end_us": 928_798 }])
        );
    }

    #[test]
    fn generates_cues_on_bar_lines_where_the_bass_comes_and_goes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("track.wav");
        // 120 BPM: hats on every beat, the kick only in bars 9–16 and 25–32.
        write_signal(&path, 64.0, |t, i| {
            let since = t % 0.5;
            let noise = ((i.wrapping_mul(1_103_515_245).wrapping_add(12_345) >> 16) as f64
                / 32_768.0)
                - 1.0;
            let kick = ((t / 16.0) as u32 % 2 == 1) as u8 as f64;
            0.3 * noise * (-since * 60.0).exp()
                + kick
                    * 0.8
                    * (-since * 25.0).exp()
                    * (2.0 * std::f64::consts::PI * 55.0 * since).sin()
        });
        let db = dir.path().join("library.db");
        let mut ctx = Context::new(Library::open(&db).unwrap(), Some(db.clone()));
        ctx.music_folder = Some(dir.path().join("Music"));
        run(&mut ctx, "add_files", json!({ "paths": [path] }));
        run(&mut ctx, "analyze_tracks", json!({}));
        // Analysis found phrases: the drop (bar 9) is a Chorus.
        let found = run(&mut ctx, "get_phrases", json!({ "track_id": 1 }));
        let at: Vec<_> = found["phrases"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| {
                (
                    p["beat"].as_u64().unwrap(),
                    p["label"].as_str().unwrap().to_string(),
                )
            })
            .collect();
        assert_eq!(at[0], (1, "Intro".to_string()), "{found}");
        assert!(at.contains(&(33, "Chorus".to_string())), "{found}");
        // Without phrases, cues come from the bass.
        run(
            &mut ctx,
            "set_phrases",
            json!({ "track_id": 1, "reset": true }),
        );
        let engine = tuneox_audio::Engine::offline(48_000);
        let mut ctx = ctx.with_engine(engine.clone());
        // Vocals from 8.9 s (nearest 2-bar line: 8 s; split at a breath, its
        // first piece under 2 bars), back after a short gap
        // (not a new entrance), a blip (too short), and from 47.5 s (on the
        // drop at 48 s).
        let vocals = r#"[{"start_us":8900000,"end_us":10000000},
            {"start_us":10500000,"end_us":14000000},
            {"start_us":15000000,"end_us":20000000},
            {"start_us":40000000,"end_us":41000000},
            {"start_us":47500000,"end_us":60000000}]"#;
        ctx.library.set_vocals(1, Some(vocals)).unwrap();
        // Six pads already set, more than 2 bars from the suggestions: the
        // intro and the first drop go on the last free pads (G, H); the
        // rest become memory cues, the vocal on its own always.
        for pad in 0..6u8 {
            let cue = tuneox_core::Cue {
                hot_cue: Some(pad),
                start_us: 22_000_000 + 1_000_000 * pad as i64,
                end_us: None,
                color: None,
                comment: None,
                active_loop: false,
            };
            ctx.library.add_cue(1, &cue).unwrap();
        }
        run(&mut ctx, "deck_load", json!({ "deck": 1, "track_id": 1 }));
        let out = run(
            &mut ctx,
            "generate_cues",
            json!({ "track_id": 1, "apply": true }),
        );
        assert_eq!(out["from"], "bass", "{out}");
        // The deck holding the track shows them at once.
        assert_eq!(engine.deck(1).unwrap().hot_cues.len(), 8);
        assert_eq!(engine.deck(1).unwrap().memory_cues.len(), 3);
        let got: Vec<(String, f64)> = out["suggestions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| {
                (
                    s["label"].as_str().unwrap().to_string(),
                    s["start_us"].as_f64().unwrap() / 1e6,
                )
            })
            .collect();
        let want = [
            ("Intro", 0.0),
            ("Vocal", 8.0),
            ("Drop", 16.0),
            ("Break", 32.0),
            ("Drop + Vocal", 48.0),
        ];
        assert_eq!(got.len(), want.len(), "{out}");
        for ((label, at), (want_label, want_at)) in got.iter().zip(want) {
            assert!(label == want_label && (at - want_at).abs() < 0.6, "{out}");
        }
        assert_eq!(out["added"], 5);
        let cues = ctx.library.cues(1).unwrap();
        let pad = |label: &str| {
            cues.iter()
                .filter(|c| c.comment.as_deref() == Some(label))
                .map(|c| c.hot_cue)
                .collect::<Vec<_>>()
        };
        assert_eq!(pad("Intro"), [Some(6)]);
        assert_eq!(pad("Drop"), [Some(7)]);
        assert_eq!(pad("Vocal"), [None]);
        assert_eq!(pad("Break"), [None]);
        assert_eq!(pad("Drop + Vocal"), [None]);
        // Undo takes them off the deck too; redo puts them back.
        run(&mut ctx, "undo", json!({}));
        assert_eq!(engine.deck(1).unwrap().hot_cues.len(), 6);
        assert_eq!(engine.deck(1).unwrap().memory_cues.len(), 0);
        run(&mut ctx, "redo", json!({}));
        assert_eq!(engine.deck(1).unwrap().hot_cues.len(), 8);
        assert_eq!(engine.deck(1).unwrap().memory_cues.len(), 3);
        // Again: the generated cues are made afresh; the hand-set ones
        // (and one renamed by hand) stay.
        let cues = ctx.library.cues(1).unwrap();
        let vocal = cues
            .iter()
            .find(|c| c.comment.as_deref() == Some("Vocal"))
            .unwrap();
        let mut mine = vocal.clone();
        mine.comment = Some("Vocal chop".into());
        let others: Vec<_> = cues
            .iter()
            .filter(|c| *c != vocal)
            .cloned()
            .chain([mine])
            .collect();
        ctx.library.set_cues(1, &others).unwrap();
        let again = run(
            &mut ctx,
            "generate_cues",
            json!({ "track_id": 1, "apply": true }),
        );
        assert_eq!(
            (again["removed"].clone(), again["added"].clone()),
            (json!(4), json!(4)),
            "{again}"
        );
        let cues = ctx.library.cues(1).unwrap();
        assert_eq!(cues.iter().filter(|c| c.comment.is_none()).count(), 6);
        assert!(
            cues.iter()
                .any(|c| c.comment.as_deref() == Some("Vocal chop"))
        );
        assert_eq!(cues.len(), 6 + 1 + 4);
        // Phrases don't move cues off the bass changes: the one at 32 s is
        // a Break whatever it's called.
        run(
            &mut ctx,
            "set_phrases",
            json!({ "track_id": 1, "phrases": [
            { "beat": 1, "label": "Intro" }, { "beat": 33, "label": "Up" },
            { "beat": 49, "label": "Up" }, { "beat": 65, "label": "Chorus" },
        ] }),
        );
        let out = run(&mut ctx, "generate_cues", json!({ "track_id": 1 }));
        assert_eq!(out["from"], "bass and phrases");
        let labels: Vec<_> = out["suggestions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["label"].clone())
            .collect();
        assert_eq!(
            labels,
            ["Intro", "Vocal", "Drop", "Break", "Drop + Vocal"].map(|l| json!(l))
        );
    }

    #[test]
    fn a_stop_before_a_drop_and_the_ending_get_no_cue() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("track.wav");
        // 120 BPM, 32 bars: the kick in bars 5–12, a 2-bar stop, back in
        // bars 15–28, gone for the last 4.
        write_signal(&path, 64.0, |t, i| {
            let since = t % 0.5;
            let noise = ((i.wrapping_mul(1_103_515_245).wrapping_add(12_345) >> 16) as f64
                / 32_768.0)
                - 1.0;
            let bar = (t / 2.0) as u32 + 1;
            let kick = ((5..=12).contains(&bar) || (15..=28).contains(&bar)) as u8 as f64;
            0.3 * noise * (-since * 60.0).exp()
                + kick
                    * 0.8
                    * (-since * 25.0).exp()
                    * (2.0 * std::f64::consts::PI * 55.0 * since).sin()
        });
        let db = dir.path().join("library.db");
        let mut ctx = Context::new(Library::open(&db).unwrap(), Some(db.clone()));
        ctx.music_folder = Some(dir.path().join("Music"));
        run(&mut ctx, "add_files", json!({ "paths": [path] }));
        run(&mut ctx, "analyze_tracks", json!({}));
        run(
            &mut ctx,
            "set_phrases",
            json!({ "track_id": 1, "reset": true }),
        );
        ctx.library.set_vocals(1, Some("[]")).unwrap();
        let out = run(&mut ctx, "generate_cues", json!({ "track_id": 1 }));
        let got: Vec<(String, f64)> = out["suggestions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| {
                (
                    s["label"].as_str().unwrap().to_string(),
                    (s["start_us"].as_f64().unwrap() / 1e6).round(),
                )
            })
            .collect();
        // No Break at the stop (bar 13) or the ending (bar 29).
        assert_eq!(
            got,
            [("Intro".to_string(), 0.0), ("Drop".to_string(), 8.0)],
            "{out}"
        );
    }

    #[test]
    fn a_step_between_quiet_parts_is_no_drop() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("track.wav");
        // 120 BPM, 32 bars: a quiet kick from bar 9, the full one in bars
        // 17–28.
        write_signal(&path, 64.0, |t, i| {
            let since = t % 0.5;
            let noise = ((i.wrapping_mul(1_103_515_245).wrapping_add(12_345) >> 16) as f64
                / 32_768.0)
                - 1.0;
            let kick = match (t / 2.0) as u32 + 1 {
                17..=28 => 0.8,
                9..=16 => 0.15,
                _ => 0.0,
            };
            0.3 * noise * (-since * 60.0).exp()
                + kick * (-since * 25.0).exp() * (2.0 * std::f64::consts::PI * 55.0 * since).sin()
        });
        let mut ctx = Context::new(Library::open_in_memory().unwrap(), None);
        run(&mut ctx, "add_files", json!({ "paths": [path] }));
        run(&mut ctx, "analyze_tracks", json!({}));
        let reset = json!({ "track_id": 1, "reset": true });
        run(&mut ctx, "set_phrases", reset);
        ctx.library.set_vocals(1, Some("[]")).unwrap();
        let out = run(&mut ctx, "generate_cues", json!({ "track_id": 1 }));
        let drops: Vec<f64> = out["suggestions"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["label"] == "Drop")
            .map(|s| (s["start_us"].as_f64().unwrap() / 1e6).round())
            .collect();
        assert_eq!(drops, [32.0], "{out}");
    }

    #[test]
    fn redoing_updates_the_bpm_of_a_track_with_edited_tags() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("track.wav");
        write_signal(&path, 20.0, groove(124.0));
        let mut ctx = Context::new(Library::open_in_memory().unwrap(), None);
        run(&mut ctx, "add_files", json!({ "paths": [path] }));
        run(&mut ctx, "analyze_tracks", json!({}));
        let bpm = |ctx: &Context| ctx.library.track(1).unwrap().unwrap().info.bpm.unwrap();
        let before = bpm(&ctx);
        let edit = tuneox_library::TrackEdit {
            genre: Some(Some("House".into())),
            ..Default::default()
        };
        ctx.library.update_tracks(&[1], &edit).unwrap();
        write_signal(&path, 20.0, groove(137.0));
        run(&mut ctx, "analyze_tracks", json!({ "ids": [1] }));
        let grid = ctx.library.beat_grid(1).unwrap().unwrap();
        assert_eq!(Some(bpm(&ctx)), grid.constant_bpm());
        assert_ne!(bpm(&ctx), before);
    }

    #[test]
    fn computes_track_embeddings() {
        let dir = tempfile::tempdir().unwrap();
        let paths = ["a.wav", "b.wav", "pad.wav"].map(|n| dir.path().join(n));
        write_signal(&paths[0], 16.0, groove(124.0));
        write_signal(&paths[1], 16.0, groove(126.0));
        // A slow chord pad: no beat, all mid-range.
        write_signal(&paths[2], 16.0, |t, _| {
            [220.0, 277.0, 330.0]
                .iter()
                .map(|f| 0.25 * (2.0 * std::f64::consts::PI * f * t).sin())
                .sum::<f64>()
                * (0.7 + 0.3 * (t * 0.5).sin())
        });
        let db = dir.path().join("library.db");
        let mut ctx = Context::new(Library::open(&db).unwrap(), Some(db.clone()));
        ctx.music_folder = Some(dir.path().join("Music"));
        run(&mut ctx, "add_files", json!({ "paths": paths }));
        run(&mut ctx, "analyze_tracks", json!({}));
        let embeddings = ctx.library.embeddings().unwrap();
        assert_eq!(embeddings.len(), 3);
        assert!(
            embeddings
                .iter()
                .all(|(_, e)| e.len() == 24 && e.iter().all(|v| v.is_finite()))
        );
        // The other groove sounds most like the first, the pad least.
        let out = run(&mut ctx, "suggest_tracks", json!({ "track_id": 1 }));
        assert_eq!(out[0]["track_id"], 2, "{out}");
        assert!(out[0]["sound"].as_f64() > out[1]["sound"].as_f64(), "{out}");
        assert!(
            out[0]["tempo"].as_f64().unwrap() > 0.5,
            "124 vs 126 BPM: {out}"
        );
    }

    #[test]
    fn analyses_added_tracks_inline_and_in_the_background() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a.wav"), dir.path().join("b.wav"));
        write_wav(&a);
        write_wav(&b);
        let db = dir.path().join("library.db");
        let mut ctx = Context::new(Library::open(&db).unwrap(), Some(db.clone()));
        ctx.music_folder = Some(dir.path().join("Music"));
        run(&mut ctx, "add_files", json!({ "paths": [a] }));
        let waveform = json!({ "track_id": 1, "style": "three_band", "resolution": "detail" });
        assert!(run_json(&mut ctx, "get_waveform", waveform.clone()).is_err());

        // No analyzer: done before returning, and only once.
        assert_eq!(run(&mut ctx, "analyze_tracks", json!({}))["count"], 1);
        assert_eq!(run(&mut ctx, "analyze_tracks", json!({}))["count"], 0);
        let out = run(&mut ctx, "get_waveform", waveform);
        assert_eq!(out["columns"], 300, "2 s at 150 per second");
        let track = ctx.library.track(1).unwrap().unwrap();
        let gain = track.info.auto_gain_db.unwrap();
        assert!(
            gain < 0.0 && gain > -3.0,
            "a loud sine gets turned down a little: {gain}"
        );

        // With an analyzer: queued, then finished in the background, and a
        // deck already holding the track takes its new auto gain.
        let engine = tuneox_audio::Engine::offline(48_000);
        let mut ctx = Context::new(Library::open(&db).unwrap(), Some(db.clone()))
            .with_engine(engine.clone())
            .with_analyzer(Analyzer::start(&db, Some(engine.clone())).unwrap());
        ctx.music_folder = Some(dir.path().join("Music"));
        run(&mut ctx, "add_files", json!({ "paths": [b] }));
        run(&mut ctx, "deck_load", json!({ "deck": 1, "track_id": 2 }));
        assert_eq!(engine.mixer().channels[0].auto_gain_db, 0.0);
        assert_eq!(run(&mut ctx, "analyze_tracks", json!({}))["count"], 1);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let status = loop {
            let status = run(&mut ctx, "analysis_status", json!({}));
            if status["done"] == 1 || std::time::Instant::now() > deadline {
                break status;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        assert_eq!(status["finished"], json!([2]), "{status}");
        assert!(engine.mixer().channels[0].auto_gain_db < 0.0);
        // The extra workers stand down while a deck plays.
        assert!(!super::playing(Some(&engine)));
        engine
            .wait_until_loaded(1, std::time::Duration::from_secs(5))
            .unwrap();
        engine.play(1).unwrap();
        assert!(super::playing(Some(&engine)));
        engine.pause(1).unwrap();
        assert!(!super::playing(Some(&engine)));
        assert_eq!(
            run(
                &mut ctx,
                "analysis_status",
                json!({ "since": status["seq"] })
            )["finished"],
            json!([])
        );
        let preview = json!({ "track_id": 2, "style": "three_band", "resolution": "preview" });
        assert_eq!(run(&mut ctx, "get_waveform", preview)["columns"], 1200);
        assert_eq!(run(&mut ctx, "cancel_analysis", json!({}))["count"], 0);
    }

    #[test]
    fn analysis_does_what_the_setting_asks_and_redoes_rekordbox_s() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.wav");
        write_signal(&path, 32.0, groove(124.0));
        let db = dir.path().join("library.db");
        let mut ctx = Context::new(Library::open(&db).unwrap(), Some(db.clone()));
        ctx.music_folder = Some(dir.path().join("Music"));
        // No key; Generate cues on; the rest as default.
        run(
            &mut ctx,
            "set_settings",
            json!({ "settings": { "analysis": { "key": false, "cues": true } } }),
        );
        run(&mut ctx, "add_files", json!({ "paths": [path] }));
        run(&mut ctx, "analyze_tracks", json!({}));
        let t = ctx.library.track(1).unwrap().unwrap().info;
        assert!((t.bpm.unwrap() - 124.0).abs() < 0.1, "{:?}", t.bpm);
        assert_eq!(t.key, None);
        let cues = ctx.library.cues(1).unwrap();
        assert_eq!(cues[0].hot_cue, Some(0), "{cues:?}");
        // Analysed by rekordbox: Analyze still redoes it, with these parts.
        ctx.library.set_analysis_dir(1, "/nowhere").unwrap();
        let parts = json!({ "bpmGrid": false, "key": true, "phrases": false, "vocals": false, "cues": false });
        assert_eq!(
            run(
                &mut ctx,
                "analyze_tracks",
                json!({ "ids": [1], "parts": parts })
            )["count"],
            1
        );
        assert!(ctx.library.track(1).unwrap().unwrap().info.key.is_some());
        // Analysing what's missing leaves it alone.
        assert_eq!(run(&mut ctx, "analyze_tracks", json!({}))["count"], 0);
    }

    #[test]
    fn a_stick_track_on_a_deck_gets_tuneox_s_own_waveforms_only() {
        // A stick track has rekordbox's analysis, whose detail waveform can
        // drop a quiet intro: loading it queues TuneOx's own, and the grid
        // stays rekordbox's.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.wav");
        write_signal(&path, 8.0, groove(124.0));
        let db = dir.path().join("library.db");
        let engine = tuneox_audio::Engine::offline(48_000);
        let mut ctx = Context::new(Library::open(&db).unwrap(), Some(db.clone()))
            .with_engine(engine.clone())
            .with_analyzer(Analyzer::start(&db, Some(engine.clone())).unwrap());
        ctx.music_folder = Some(dir.path().join("Music"));
        run(&mut ctx, "add_files", json!({ "paths": [path] }));
        run(&mut ctx, "cancel_analysis", json!({}));
        ctx.library.set_analysis_dir(1, "/nowhere").unwrap();
        let beats = json!([{ "time_us": 250_000, "bar_position": 1, "bpm_centi": 13_000 }]);
        run(
            &mut ctx,
            "set_beat_grid",
            json!({ "track_id": 1, "beats": beats }),
        );
        let grid = ctx.library.beat_grid(1).unwrap();
        assert!(!super::has_own_detail(&ctx.library, 1));

        run(&mut ctx, "deck_load", json!({ "deck": 1, "track_id": 1 }));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !super::has_own_detail(&ctx.library, 1) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(super::has_own_detail(&ctx.library, 1));
        assert_eq!(ctx.library.beat_grid(1).unwrap(), grid);
        let detail = json!({ "track_id": 1, "style": "rgb", "resolution": "detail" });
        assert_eq!(
            run(&mut ctx, "get_waveform", detail)["columns"],
            1200,
            "8 s at 150 per second"
        );
    }

    #[test]
    fn locked_analysis_keeps_hand_set_key_and_bpm() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.wav");
        write_wav(&a);
        let mut ctx = Context::new(Library::open_in_memory().unwrap(), None);
        ctx.music_folder = Some(dir.path().join("Music"));
        run(&mut ctx, "add_files", json!({ "paths": [a] }));
        run(
            &mut ctx,
            "update_tracks",
            json!({ "ids": [1], "bpm": 87.5, "key": "5A" }),
        );
        assert_eq!(
            run(
                &mut ctx,
                "set_analysis_lock",
                json!({ "ids": [1], "locked": true })
            )["count"],
            1
        );
        assert!(ctx.library.track(1).unwrap().unwrap().info.analysis_locked);

        // Analysis skips it, asked for or not; its grid can't be edited.
        assert_eq!(run(&mut ctx, "analyze_tracks", json!({}))["count"], 0);
        assert_eq!(
            run(&mut ctx, "analyze_tracks", json!({ "ids": [1] }))["count"],
            0
        );
        assert!(ctx.library.edit_beat_grid(1, None).is_err());
        assert!(
            run_json(
                &mut ctx,
                "set_beat_grid",
                json!({ "track_id": 1, "beats": [] })
            )
            .is_err()
        );
        // Even an analysis already running saves nothing over it.
        let grid = tuneox_core::BeatGrid::steady(120.0, 0, 1, 2_000_000);
        ctx.library
            .save_analysis(1, None, None, &[], Some((120.0, &grid)), None, None, true)
            .unwrap();
        let t = ctx.library.track(1).unwrap().unwrap().info;
        assert_eq!(
            (t.bpm, t.key.map(|k| k.to_string())),
            (Some(87.5), Some("Cm".into()))
        );
        assert!(ctx.library.beat_grid(1).unwrap().is_none());

        // Unlocked (and undone): analysed again.
        run(&mut ctx, "undo", json!({}));
        assert!(!ctx.library.track(1).unwrap().unwrap().info.analysis_locked);
        assert_eq!(
            run(&mut ctx, "analyze_tracks", json!({ "ids": [1] }))["count"],
            1
        );
    }
}
