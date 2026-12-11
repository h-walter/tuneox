# Vocal position detection (`PVDI`)

rekordbox 7 can mark where a track has vocals ("Vocal (Full Waveform)" /
"Vocal (Enlarged Waveform)" in its view settings, `djplay::VocalDetectView`,
`VocalPositionFullBuilder`, `VocalPositionEnlargedBuilder`; analysis states
"Vocal and Embedding analyzed", "Phrase and Vocal and Embedding analyzed").
It stores the result in the `.2EX` analysis file as a `PVDI` section
(`get_pmai_ex2_vocal_detect_point_num`). Parameters ship as
`Resources/vd_param*.pb` (a model; not read).

## Layout (decoded 2026-12-11 from the files themselves)

Big-endian, like every ANLZ section:

| Offset | Size | Value | Meaning |
| --- | --- | --- | --- |
| 0 | 4 | `PVDI` | fourcc |
| 4 | 4 | 0x18 | header length |
| 8 | 4 | | section length |
| 12 | 4 | 1024 | hop: samples per level |
| 16 | 2 | 22050 | sample rate of the hop |
| 18 | 2 | 1 | unknown (version?) |
| 20 | 4 | n | number of levels |
| 24 | n | 0–4 | one level per frame |

So one level per 1024 / 22050 s ≈ 46.4 ms. Evidence: on both files found,
n × 46.4 ms equals the track length from the `PWV5` detail waveform
(3477 levels = 161.47 s vs 161.44 s; 6775 levels = 314.63 s vs 314.60 s).
Levels seen: 0, 1, 2, 3, 4 (one track: 1320 / 439 / 361 / 447 / 910 frames).
Runs are long and smooth (e.g. 60 frames of 4, then 3s), so it reads as a
vocal strength or confidence, 0 = none. Which level rekordbox draws as
"vocal" isn't known (a string `including_vocals_threshold` exists);
TuneOx draws level ≥ 1. Parsed by `AnlzFile::vocal_detect`.

## Data available on the dev Mac

Only 2 of 2,058 `.2EX` files in rekordbox's local analysis
(`~/Library/Pioneer/rekordbox/share/PIONEER/USBANLZ`) have a `PVDI`
section: vocal detection was run on two tracks. None of the 147 analysis
folders the TuneOx library points at, and nothing on the TUNEOXTEST stick,
has one. The two tracks' audio files are no longer on disk (rekordbox's
path is stale), so TuneOx's detector **couldn't be measured against
rekordbox**.

What the two PVDI files do give is the baselines a detector has to beat,
per beat on rekordbox's own grid (a beat is vocal when most of its frames
are at the level or above):

| Track | Beats | Vocal beats (≥1 / ≥2 / ≥3) | All-vocal: agreement, P, R, F1 (≥1) | No-vocal agreement (≥1) |
| --- | --- | --- | --- | --- |
| Lily Allen – Not Fair (remix), 145 BPM | 390 | 62 % / 49 % / 39 % | 62 %, 0.62, 1.0, 0.76 | 38 % |
| MLZ – Still Tippin (AJ master), 150 BPM | 787 | 46 % / 39 % / 32 % | 46 %, 0.46, 1.0, 0.63 | 54 % |

So "say vocal everywhere" scores F1 0.63–0.76 per beat and about 50 %
agreement; a useful detector needs well over that.

## TuneOx's detector (`crates/tuneox-audio/src/vocal.rs`)

No model. On the decimated mono signal key detection already keeps
(~5.5 kHz, low-passed at ~2.2 kHz), high-passed at 200 Hz, per 46 ms frame:
the normalised autocorrelation peak over pitch lags 90–450 Hz. A frame
scores its peak when it's clearly pitched (peak ≥ 0.6) and its pitch moved
0.4–9 % since the last frame (vibrato, glides, syllables); held synth notes
don't move and drums aren't pitched. A beat is vocal when its frames
average over 0.1; then a 5-beat majority filter, gaps up to 4 beats
bridged, regions under 4 beats dropped. Scoring costs ~85 ms per 408 s
track (~4,800× real time) on top of the analysis, which already decodes and
decimates.

Measured:
- Synthetic (kick, snare, held A-major synth, a voice with vibrato and
  swells in bars 5–12): 56 / 64 beats right, no false positives; it misses
  the bar where the voice sings G over the held A chord (pitch is
  ambiguous).
- 12 real tracks from the TuneOx library (no ground truth): 0–118 s of
  vocals found per track; the rap/vocal edit (Soulja Boy) scores highest,
  instrumental-sounding tracks lowest. Recall on sung vocals looks low
  (OTON "Say My Name": 8 s found).

Known limits: rap and spoken vocals aren't pitched; synth leads with
vibrato read as vocals. To measure it properly, run rekordbox's vocal
analysis on tracks whose audio is in the TuneOx library, then compare
`get_vocal_regions` (source rekordbox) with `detect_vocals` per beat.
