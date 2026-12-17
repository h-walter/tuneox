// The DUAL PLAYER's mixer column (research §1.3): per deck A-GAIN with its dB
// readout and HIGH/MID/LOW kills, and the vertical crossfader (A on top).
// TuneOx's extras (EQ knobs, channel faders, master volume) live behind the
// "Mixer" toggle.

import { useEffect, useRef, useState } from "react";
import { applyEngineMixer, mixerSet } from "../../decks/actions";
import { meterFill } from "../../decks/meter";
import { commands, type BeatFxInput, type LinkStatus, type Recording } from "../../decks/commands";
import { api, run } from "../../api";
import { askName, ContextMenu } from "./Overlays";
import { toast, toastError } from "../../decks/toast";
import { useLevels, useMixer, useTrackData, useDeck } from "../../decks/hooks";
import type { BeatFx, ColorFx, DeckId, FxChannel } from "../../decks/types";
import { DeckButton, Fader, Knob } from "./controls";
import { MergeFxPanel } from "./MergeFxPanel";

/** A-GAIN range: what the spec lets a track's gain apply. */
const GAIN_DB = 12;

/** rekordbox's readout: `+%2.1fdB` / `%2.1fdB`. */
export function formatGain(db: number): string {
  const rounded = Math.round(db * 10) / 10;
  return `${rounded >= 0 ? "+" : ""}${(rounded === 0 ? 0 : rounded).toFixed(1)}dB`;
}

export function ChannelStrip({ deck }: { deck: DeckId }) {
  const mixer = useMixer();
  const { state } = useDeck(deck);
  const data = useTrackData(state.track_id);
  const channel = mixer.channels[deck - 1];
  const trackGain = Math.max(-GAIN_DB, Math.min(GAIN_DB, data?.details?.track.auto_gain_db ?? 0));
  const kill = (band: "kill_high" | "kill_mid" | "kill_low", label: string) => (
    <DeckButton className="kill" active={channel[band]} title={`Kill the ${label.toLowerCase()} band`} onClick={() => mixerSet({ deck, [band]: !channel[band] })}>
      {label}
    </DeckButton>
  );
  return (
    <div className={`strip deck-${deck}`} data-deck={deck}>
      <Knob
        className="gain"
        value={channel.auto_gain_db}
        min={-GAIN_DB}
        max={GAIN_DB}
        bipolar
        size={34}
        title={`A-GAIN ${channel.auto_gain_db >= 0 ? "+" : "−"}${Math.abs(channel.auto_gain_db).toFixed(1)} dB · double-click for the track's own gain`}
        onChange={(db) => mixerSet({ deck, auto_gain_db: Math.round(db * 10) / 10 })}
        onReset={() => mixerSet({ deck, auto_gain_db: Math.round(trackGain * 10) / 10 })}
      />
      <span className="gain-readout">{formatGain(channel.auto_gain_db)}</span>
      <span className="strip-label">A-GAIN</span>
      <div className="kills">
        {kill("kill_high", "HIGH")}
        {kill("kill_mid", "MID")}
        {kill("kill_low", "LOW")}
      </div>
    </div>
  );
}

export function Crossfader() {
  const mixer = useMixer();
  return (
    <div className="xfader">
      <span className="xfader-label">A</span>
      <Fader
        className="xfader-fader"
        value={mixer.crossfader}
        min={-1}
        max={1}
        inverted
        title={`Crossfader ${mixer.crossfader === 0 ? "centred" : `${Math.round(Math.abs(mixer.crossfader) * 100)} % towards ${mixer.crossfader < 0 ? "A" : "B"}`} · double-click to centre`}
        onChange={(v) => mixerSet({ crossfader: Math.abs(v) < 0.03 ? 0 : Math.round(v * 1000) / 1000 })}
        onReset={() => mixerSet({ crossfader: 0 })}
      >
        <div className="xfader-center" />
      </Fader>
      <span className="xfader-label">B</span>
    </div>
  );
}

// EQ knob position −1…1 ↔ dB: the left half is linear gain down to a kill
// (−80 dB = −∞), the right half up to +6 dB.
export function eqToKnob(db: number): number {
  return db >= 0 ? db / 6 : Math.pow(10, db / 20) - 1;
}

export function knobToEq(v: number): number {
  if (v >= 0) return Math.round(v * 6 * 10) / 10;
  const gain = 1 + v;
  return gain <= 0.0001 ? -80 : Math.max(-80, Math.round(20 * Math.log10(gain) * 10) / 10);
}

function formatEq(db: number): string {
  return db <= -80 ? "−∞ dB" : `${db > 0 ? "+" : ""}${db.toFixed(1)} dB`;
}

/** Colour FX names as the DJM shows them. */
const COLOR_FX: Record<ColorFx, string> = {
  filter: "FILTER",
  space: "SPACE",
  dub_echo: "DUB ECHO",
  noise: "NOISE",
  crush: "CRUSH",
};

function Meter({ level, title }: { level: number; title: string }) {
  const fill = meterFill(level);
  return (
    <div className={`meter${level >= 0.966 ? " hot" : ""}`} title={title}>
      <div className="meter-mask" style={{ height: `${(1 - fill) * 100}%` }} />
    </div>
  );
}

function ExtrasChannel({ deck }: { deck: DeckId }) {
  const mixer = useMixer();
  const levels = useLevels();
  const channel = mixer.channels[deck - 1];
  const eq = (band: "eq_high" | "eq_mid" | "eq_low", label: string) => (
    <Knob
      className="eq"
      size={26}
      bipolar
      label={label}
      value={eqToKnob(channel[band])}
      min={-1}
      max={1}
      title={`${label} ${formatEq(channel[band])} · double-click for 0 dB`}
      onChange={(v) => mixerSet({ deck, [band]: knobToEq(v) })}
      onReset={() => mixerSet({ deck, [band]: 0 })}
    />
  );
  return (
    <div className={`extras-channel deck-${deck}`}>
      <div className="eqs">
        {eq("eq_high", "HI")}
        {eq("eq_mid", "MID")}
        {eq("eq_low", "LOW")}
        <Knob
          className="color"
          size={26}
          bipolar
          label="COLOR"
          value={channel.color}
          min={-1}
          max={1}
          title={`Colour FX: ${COLOR_FX[channel.color_fx]}${channel.color === 0 ? " (off)" : ""} · double-click for off`}
          onChange={(v) => mixerSet({ deck, color: Math.abs(v) < 0.02 ? 0 : Math.round(v * 100) / 100 })}
          onReset={() => mixerSet({ deck, color: 0 })}
        />
        <select
          className="color-fx"
          value={channel.color_fx}
          title="Colour FX for this channel"
          onChange={(e) => mixerSet({ deck, color_fx: e.target.value as ColorFx })}
        >
          {(Object.keys(COLOR_FX) as ColorFx[]).map((fx) => (
            <option key={fx} value={fx}>
              {COLOR_FX[fx]}
            </option>
          ))}
        </select>
      </div>
      <Fader
        className="channel-fader"
        value={channel.volume}
        min={0}
        max={1}
        title={`Channel fader ${Math.round(channel.volume * 100)} % · double-click for full`}
        onChange={(v) => mixerSet({ deck, volume: Math.round(v * 1000) / 1000 })}
        onReset={() => mixerSet({ deck, volume: 1 })}
      />
      <Meter level={levels.channels[deck - 1]} title={`Channel ${deck} level`} />
      <DeckButton
        className="cue-phones"
        active={channel.cue}
        title="Headphone cue for this channel"
        onClick={() => mixerSet({ deck, cue: !channel.cue })}
      >
        🎧
      </DeckButton>
    </div>
  );
}

const BEAT_FX: Record<BeatFx, string> = {
  delay: "DELAY",
  echo: "ECHO",
  reverb: "REVERB",
  flanger: "FLANGER",
  phaser: "PHASER",
  filter: "FILTER",
  roll: "ROLL",
  trans: "TRANS",
};
const FX_BEATS = [1 / 16, 1 / 8, 1 / 4, 1 / 2, 3 / 4, 1, 2, 4, 8, 16];
const beatLabel = (b: number) => (b >= 1 ? String(b) : b === 0.75 ? "3/4" : `1/${Math.round(1 / b)}`);

const fxSet = (input: BeatFxInput) => commands.fxSet(input).then(applyEngineMixer, toastError);

/** Beat FX: effect, time in beats, channel, level and ON, as a DJM's Beat FX section. */
function BeatFxPanel() {
  const { beat_fx: fx } = useMixer();
  return (
    <div className="beat-fx">
      <span className="strip-label">BEAT FX</span>
      <select value={fx.fx} title="Beat FX" onChange={(e) => fxSet({ fx: e.target.value as BeatFx })}>
        {(Object.keys(BEAT_FX) as BeatFx[]).map((k) => (
          <option key={k} value={k}>
            {BEAT_FX[k]}
          </option>
        ))}
      </select>
      <select
        value={fx.beats}
        title="Beat FX time, in beats"
        disabled={fx.fx === "reverb"}
        onChange={(e) => fxSet({ beats: Number(e.target.value) })}
      >
        {FX_BEATS.map((b) => (
          <option key={b} value={b}>
            {beatLabel(b)}
          </option>
        ))}
      </select>
      <select value={fx.channel} title="Beat FX channel" onChange={(e) => fxSet({ channel: e.target.value as FxChannel })}>
        <option value="1">CH 1</option>
        <option value="2">CH 2</option>
        <option value="master">MST</option>
      </select>
      <Knob
        className="fx-level"
        size={24}
        label="LEVEL"
        value={fx.level}
        min={0}
        max={1}
        title={`Beat FX level/depth ${Math.round(fx.level * 100)} %`}
        onChange={(v) => fxSet({ level: Math.round(v * 100) / 100 })}
        onReset={() => fxSet({ level: 0.5 })}
      />
      <DeckButton
        className="fx-on"
        active={fx.on}
        title="Beat FX on/off"
        onClick={() => commands.fxEnable(!fx.on).then(applyEngineMixer, toastError)}
      >
        ON
      </DeckButton>
      {([1, 2] as DeckId[]).map((deck) => (
        <span key={deck} className="release-fx" title="Release FX: vinyl brake, backspin, echo out">
          {deck}
          <DeckButton title={`Vinyl brake deck ${deck}`} onClick={() => commands.fxRelease(deck, "vinyl_brake").catch(toastError)}>
            BRK
          </DeckButton>
          <DeckButton title={`Backspin deck ${deck}`} onClick={() => commands.fxRelease(deck, "backspin").catch(toastError)}>
            SPIN
          </DeckButton>
          <DeckButton title={`Echo out deck ${deck}`} onClick={() => commands.fxRelease(deck, "echo_out").catch(toastError)}>
            ECHO
          </DeckButton>
        </span>
      ))}
    </div>
  );
}

const STEM_NAMES = ["vocals", "drums", "bass", "other"] as const;

async function saveStemCue(trackId: number | null, levels: number[]) {
  if (trackId == null) return;
  const pad = await askName({
    title: "Save these stem levels to a hot cue",
    message: "Which one? A letter from A to P.",
    initial: "A",
    confirmLabel: "Save",
  });
  if (pad == null) return;
  const slot = /^[a-p]$/i.test(pad) ? pad.toUpperCase().charCodeAt(0) - 65 : -1;
  if (slot < 0) return toastError(new Error("A hot cue is a letter from A to P"));
  const [vocals, drums, bass, other] = levels;
  run("set_stem_cue", { track_id: trackId, slot, vocals, drums, bass, other }).catch(toastError);
}

/** Stem mutes for one deck: click a stem to mute or bring it back. */
function StemButtons({ deck }: { deck: DeckId }) {
  const { state } = useDeck(deck);
  const levels = state.stems ?? [1, 1, 1, 1];
  return (
    <span className="stems" title="Stems: mute vocals, drums, bass or other">
      {STEM_NAMES.map((name, i) => (
        <DeckButton
          key={name}
          active={levels[i] > 0}
          disabled={state.track_id == null}
          title={`${levels[i] > 0 ? "Mute" : "Bring back"} the ${name} on deck ${deck}`}
          onClick={() => run("deck_stem_set", { deck, [name]: levels[i] > 0 ? 0 : 1 }).catch(toastError)}
        >
          {name.slice(0, 3).toUpperCase()}
        </DeckButton>
      ))}
      <DeckButton
        disabled={state.track_id == null || state.stems == null}
        title="Stem Cue: save these stem levels to a hot cue, which then sets them when pressed"
        onClick={() => saveStemCue(state.track_id, levels)}
      >
        →CUE
      </DeckButton>
    </span>
  );
}

/** TuneOx extras beyond the DUAL PLAYER. */
const clock = (s: number) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, "0")}`;

/** What happens to a finished recording (settings.json keys, `process_recording`). */
const RECORDING_OPTIONS: [string, string][] = [
  ["recordingAutoSplit", "Auto split on silence (2 s below −50 dB)"],
  ["recordingAutoNormalize", "Auto normalize (peak −0.3 dB)"],
  ["recordingAutoImport", "Auto import into the collection"],
];

/** REC: records the master; shows how long while it goes. Right-click sets
 * what happens to the file afterwards. */
function RecordButton() {
  const [recording, setRecording] = useState<Recording | null>(null);
  const [options, setOptions] = useState<{ x: number; y: number; settings: Record<string, unknown> } | null>(null);
  const [last, setLast] = useState<Recording | null>(null);
  useEffect(() => {
    commands.recordStatus().then(setRecording, () => {});
  }, []);
  const going = recording !== null;
  // ponytail: minutes left at 48 kHz 24-bit stereo; a higher device rate fills a little sooner.
  const minutesLeft = recording?.free_bytes != null ? recording.free_bytes / (48000 * 6 * 60) : null;
  const low = minutesLeft !== null && minutesLeft < 10;
  const warned = useRef(false);
  useEffect(() => {
    if (!going) warned.current = false;
    else if (low && !warned.current) {
      warned.current = true;
      toastError(`Disk almost full: about ${Math.max(0, Math.floor(minutesLeft!))} min of recording left`);
    }
  }, [going, low, minutesLeft]);
  useEffect(() => {
    if (!going) return;
    const timer = setInterval(() => commands.recordStatus().then(setRecording, () => {}), 500);
    return () => clearInterval(timer);
  }, [going]);
  const toggle = async () => {
    try {
      if (recording) {
        const done = await commands.recordStop();
        setRecording(null);
        setLast(done);
        if (done.error) toastError(`Recording stopped early: ${done.error}`);
        // Auto split / normalize / import, as the recording options say.
        api.processRecording(done.path).then((r) => {
          if (r.files.length) toast(`Recording: wrote ${r.files.length} file${r.files.length > 1 ? "s" : ""} beside it`);
          if (!r.track_ids.length) return;
          toast(`Recording: added ${r.track_ids.length} to the collection`);
          window.dispatchEvent(new CustomEvent("tuneox-recorded", { detail: r.track_ids })); // App lists and analyses them
        }, toastError);
      } else {
        setRecording(await commands.recordStart());
      }
    } catch (e) {
      toastError(e);
    }
  };
  return (
    <span
      onContextMenu={(e) => {
        e.preventDefault();
        run<{ settings: Record<string, unknown> }>("get_settings").then(
          (r) => setOptions({ x: e.clientX, y: e.clientY, settings: r.settings }),
          toastError,
        );
      }}
    >
    {options && (
      <ContextMenu
        x={options.x}
        y={options.y}
        onClose={() => setOptions(null)}
        items={RECORDING_OPTIONS.map(([key, label]) => ({
          label: `${options.settings[key] === true ? "✓ " : "   "}${label}`,
          onSelect: () => run("set_settings", { settings: { [key]: options.settings[key] !== true } }).catch(toastError),
        }))}
      />
    )}
    <DeckButton
      className={`rec${low ? " low-disk" : ""}`}
      active={recording !== null}
      title={
        recording
          ? `Recording the master to ${recording.path}${minutesLeft !== null ? ` · about ${Math.floor(minutesLeft)} min of disk left` : ""} · click to stop`
          : last
            ? `Record the master (last: ${last.path}, ${clock(last.seconds)})`
            : "Record the master · right-click for auto split, normalize and import"
      }
      onClick={toggle}
    >
      {recording ? `● ${clock(recording.seconds)}${low ? ` · ${Math.max(0, Math.floor(minutesLeft!))} min left` : ""}` : "REC"}
    </DeckButton>
    </span>
  );
}

/** LINK: Ableton Link tempo sync for the master deck; shows the peers. */
function LinkButton() {
  const [link, setLink] = useState<LinkStatus | null>(null);
  useEffect(() => {
    commands.linkStatus().then(setLink, () => {});
  }, []);
  const on = link?.enabled ?? false;
  useEffect(() => {
    if (!on) return;
    const timer = setInterval(() => commands.linkStatus().then(setLink, () => {}), 1000);
    return () => clearInterval(timer);
  }, [on]);
  const toggle = () => commands.linkEnable(!on).then(setLink, toastError);
  return (
    <DeckButton
      className="link-btn"
      active={on}
      title={
        on
          ? `Ableton Link: ${link?.peers ?? 0} peer${link?.peers === 1 ? "" : "s"}, ${link?.tempo_bpm?.toFixed(2) ?? "–"} BPM. The master deck's tempo and bars follow the session · click to leave`
          : "Ableton Link: share the master tempo and bars with apps on this network"
      }
      onClick={toggle}
    >
      {on ? `LINK ${link?.peers ?? 0}` : "LINK"}
    </DeckButton>
  );
}

export function MixerExtras() {
  const mixer = useMixer();
  const levels = useLevels();
  const limiting = levels.limiter_db < -0.5;
  return (
    <div className="mix-extras">
      <ExtrasChannel deck={1} />
      <StemButtons deck={1} />
      <StemButtons deck={2} />
      <div className="master">
        <span className="strip-label">MASTER {Math.round(mixer.master_volume * 100)}%</span>
        <Fader
          className="master-fader"
          orientation="horizontal"
          value={mixer.master_volume}
          min={0}
          max={1}
          title={`Master volume ${Math.round(mixer.master_volume * 100)} %`}
          onChange={(v) => mixerSet({ master_volume: Math.round(v * 1000) / 1000 })}
        />
        <div className="master-meters">
          <Meter level={levels.master[0]} title="Master left" />
          <Meter level={levels.master[1]} title="Master right" />
          <span
            className={`limit${limiting ? " on" : ""}`}
            title={`Master limiter: keeps the mix under −0.3 dBFS${limiting ? ` (now ${levels.limiter_db.toFixed(1)} dB)` : ""}`}
          >
            LIMIT
          </span>
          <RecordButton />
          <LinkButton />
        </div>
        <div className="phones">
          <Knob
            size={22}
            label="MIX"
            value={mixer.cue_mix}
            min={0}
            max={1}
            title={`Headphone mix: ${Math.round((1 - mixer.cue_mix) * 100)} % cue, ${Math.round(mixer.cue_mix * 100)} % master`}
            onChange={(v) => mixerSet({ cue_mix: Math.round(v * 100) / 100 })}
            onReset={() => mixerSet({ cue_mix: 0.5 })}
          />
          <Knob
            size={22}
            label="PHONES"
            value={mixer.phones_level}
            min={0}
            max={1}
            title={`Headphone level ${Math.round(mixer.phones_level * 100)} %`}
            onChange={(v) => mixerSet({ phones_level: Math.round(v * 100) / 100 })}
          />
          <Knob
            size={22}
            label="BOOTH"
            value={mixer.booth_level}
            min={0}
            max={1}
            title={`Booth level ${Math.round(mixer.booth_level * 100)} %`}
            onChange={(v) => mixerSet({ booth_level: Math.round(v * 100) / 100 })}
          />
        </div>
      </div>
      <BeatFxPanel />
      <MergeFxPanel />
      <ExtrasChannel deck={2} />
    </div>
  );
}
