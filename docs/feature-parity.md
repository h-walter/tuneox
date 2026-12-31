# Feature parity: rekordbox paid features, free in TuneOx

What rekordbox charges for, and where each feature stands in TuneOx. The rekordbox side is a snapshot from 2026-10-12: recheck prices, hardware unlocks and service terms before relying on them. TuneOx's side was updated on 2026-12-31; the [parity checklist](parity/README.md) is the detailed, checked version (IDs in brackets).

rekordbox 7 has four plans (Free, Core $12/mo, Creative $18/mo, Professional $36/mo) plus a Cloud Option add-on. Some features also unlock while specific Pioneer DJ / AlphaTheta hardware is connected ("Hardware Unlock") or after registering a device ("owner registration"). Checked against rekordbox.com and rekordbox 7.2.19 on 2026-10-12.

**TuneOx has no plans and no license checks. Every feature below is, or will be, free.** The only limits are things TuneOx can't give away: other companies' subscriptions (streaming services, cloud storage, SoundSwitch) and features that only work through AlphaTheta's own servers.

**Built** means it's in the app and tested by our own tests; many built features still need checking by hand or on hardware. **Later** means not started.

## Already free in rekordbox (TuneOx baseline)

Library management and analysis (BPM, key, beatgrid, phrase, vocal detection), USB export in both formats, performance mode by mouse and keyboard, basic STEMS, EDIT mode without saving, vinyl recording, Wi-Fi mobile sync. TuneOx has these except mobile sync, which isn't started.

## Library and analysis

| Feature | rekordbox | TuneOx |
| --- | --- | --- |
| Collection Filter, Column View, Playlist Search | Core+, or owner registration / Hardware Unlock | Collection filter [B02] and columns [B06]: built. Playlist Search: not tracked in the checklist |
| Five screen layouts | Core+ | Partly: the Tag List is built; split browser and Playlist Palette aren't [B07] |
| DUAL PLAYER (two preview players in prep) | Core+, or owner registration / Hardware Unlock | Built, with four decks [D01, D08] |
| Cloud Analysis (download BPM, grid, waveforms from AlphaTheta's server) | Core+ | Not needed: local analysis on every CPU core should be fast enough. Revisit only if it isn't. |
| Intelligent Cue Creation (learns your cue habits) | Core+ | Built as rules: cues at phrase, bass and vocal changes [C08]. It doesn't learn your habits. Any LLM can also apply cue logic through the MCP server. |
| Collaborative Playlists (up to 5 people) | Professional; needs AlphaTheta cloud | Later, on the sync system below [Z07] |

## Performance

| Feature | rekordbox | TuneOx |
| --- | --- | --- |
| Control from DJ hardware (controllers, CDJs, mixers in HID/MIDI) | Core+, or Hardware Unlock on ~38 Pioneer/AlphaTheta devices | MIDI controllers: built, including non-Pioneer ones [H01]. HID and CDJ control: later [H03] |
| MIDI Learn | Core+, or Hardware Unlock | Built [H02] |
| DVS (timecode vinyl / CDJs) | Core+, or Hardware Unlock on supported mixers and interfaces | Built, not yet checked with real gear [H04] |
| MIX POINT LINK | Core+, or Hardware Unlock (DDJ-FLX10) | Built [Y02] |
| Sample Scratch, Merge FX, DJM FX, RMX FX | Core+ (RMX FX: Creative+) | Merge FX [F04], Beat, Color and Release FX [F01–F03]: built, with TuneOx's own effects. Sample Scratch: later |
| Sampler Sequencer save | Creative+ | Built [S02] |
| Record mixes in performance mode | Core+, or Hardware Unlock | Built [Q01] |
| STEMS, all modes and hardware control | Partly free; full control needs a plan or Hardware Unlock | Mute, levels and Stem Cues: built on Demucs, which you install [S03, S04]. Per-stem effects: later |
| GROOVE CIRCUIT (drum swap/capture on the drum stem) | Core+, or Hardware Unlock (DDJ-GRV6) | Built; loops change pitch with tempo for now [S05] |

## Editing, video, lighting

| Feature | rekordbox | TuneOx |
| --- | --- | --- |
| Render and save edited tracks (EDIT mode) | Creative+ | Built [Z01] |
| Video performance (mix video files) | Creative+ | Later |
| Lighting scene editing | Core+ | Later |
| DMX via ENTTEC interfaces | Creative+ | Later. ENTTEC hardware is the user's own; we'd also support Art-Net/sACN. |
| SoundSwitch integration | Creative+, plus a SoundSwitch license | Depends on SoundSwitch allowing it; the license is theirs to sell |

## Cloud and sync

| Feature | rekordbox | TuneOx |
| --- | --- | --- |
| Cloud Library Sync (library + files across computers and mobile) | 20 tracks free; full with Creative+ or Cloud Option | Later. Syncs through storage you already have (any Dropbox/iCloud/Google Drive folder, or S3-compatible), with no TuneOx server or plan. |
| Collection / Playlist Auto Upload | Cloud Option or Creative+ | Later, part of sync |
| Device Library Backup (USB/SD to cloud) | Professional | Built: back up a stick to a folder you choose, and restore it [U11] |
| CloudDirectPlay, Cloud Export, CDP filter / MY TAG sync on players | Plan-limited; runs through AlphaTheta's servers and player firmware | Research only. Players talk to AlphaTheta's cloud, so this works only if that path can be reproduced. |
| Request Catalog + CoBeat audience requests | Plan-dependent; AlphaTheta web app | Later, as a TuneOx-hosted or self-hosted request page |
| Bundled Dropbox storage | Cloud Option / Professional | Not applicable; bring your own storage |

## Things TuneOx can't make free

- **Streaming services** (Apple Music, Spotify, Beatport, SoundCloud, TIDAL): each needs your own subscription and a partner agreement for DJ use. Integrations depend on what those services allow.
- **Cloud storage** (Dropbox, Google Drive, iCloud): your own account.
- **SoundSwitch**: inMusic's license.
- **The rekordbox mobile app's in-app purchases**: separate product, out of scope.

Sources: [rekordbox plans](https://rekordbox.com/en/plan/), [Hardware Unlock](https://rekordbox.com/en/support/hardware-unlock/), [plans FAQ](https://rekordbox.com/en/support/faq/plans-7/), [rekordbox 7 FAQ](https://rekordbox.com/en/support/faq/v7/), [release notes](https://rekordbox.com/en/support/releasenote/).
