# rekordbox 7.3 cue conversion: bounded static audit

Inspected on 8 December 2026 (Melbourne), for TuneOx baseline
`3385561249130e116ff42fb6e8fd92e7416fb9bd`.

## Identity and method

Reference: installed `/Applications/rekordbox 7/rekordbox.app`, version/build
7.3.0.0379. Universal executable SHA-256:
`a77ce8a75d6373808e21198126a171e751e68e90fc636c0262aa37ad58e5cf55`.
ARM64 slice SHA-256:
`c5e06a0b2b253263b4be9b0ef8f974db062996ffb659a31d79ef93dfa0bf5777`.

These are observations from macOS `nm`, Xcode `llvm-objdump`, and direct
file-backed Mach-O segment mapping. They are not REA decompiler Evidence or a
runtime observation. Only selected functions were disassembled. No reference
code was executed, no library was read or edited, and no export was created.
Raw symbol/disassembly output stays in gitignored `.re/audit-2026-12-08/`.

## Observed conversions

`djplay::DjplayDB::setHotCueData`, entry `0x1001fc31c`, receives an
`eHotCueNameID` argument. Its branch sequence at `0x1001fc3a4`–`0x1001fc3c4`
converts indices as follows before passing the constructed `analyzer::Cue`
to `db::DatabaseIF::setCue` (direct call at `0x1001fc668`):

| Hot-cue index | Internal cue kind | Evidence level |
| --- | --- | --- |
| 0–2 | index + 1 = 1–3 | Direct static instructions |
| 3–15 | index + 2 = 5–17 | Direct static instructions |
| 16–25 | Separate point/loop path producing 0 or -1 | Direct static instructions; UI meaning unresolved |

Associating ordered indices 0–15 with A–P is an inference consistent with the
observed 16-slot Performance UI and the older A–H database/export research.
In particular, I–P are **candidate kinds 10–17**, pending a controlled
database/export comparison. This audit does not establish that 16-slot support
first appeared in 7.3; the older research already refers to A–P.

`db::dsql_conv_cue_kind(analyzer::CueKind)`, entry `0x101a1d9c4`, has a
101-byte jump table at virtual address `0x10390ccd0`. Reading the table through
the ARM64 slice's segment file mapping establishes:

| Input | Output |
| --- | --- |
| 1–17 | Unchanged |
| 101 | 101 |
| Other 32-bit values | 0 |

Its `(char, bool)` overload at `0x101a1da80` also accepts 1–17 and 101.
This establishes accepted conversion values, not the meaning of kind 101 or
the complete database write path. The reference controller's `setCue` entry
at `0x10183e724` also contains a range check admitting 1–3 and 5–17;
subsequent persistence uses indirect calls that were not resolved here.

## Preparation preference defaults checked against 7.3

Four selected getters load these 32-bit constants and supply them to
`common::SettingFile::getIntValue` as fallback values. The values agree with
the earlier research's 7.2.19 setting IDs:

| Getter | Entry address | Default constant address | Value |
| --- | --- | --- | --- |
| `getCurrentDeckQuantize` | `0x1016397e4` | `0x1038d9f60` | 5 |
| `getDeckQuantizeMode` | `0x101639554` | `0x1038d9f48` | 2 |
| `getExportBeatJump` | `0x10163b0fc` | `0x1038da0a4` | 2 |
| `getCurrentHotCueColorType` | `0x1016235bc` | `0x1038d9f6c` | 4 |

These observations verify fallback setting IDs only. They do not measure
quantized playback, establish the current user's preferences, or independently
verify the ID-to-UI-label mappings. Selected getter disassemblies and
`cue-kind-table.json` retain the raw evidence locally.

## TuneOx behavior and consequence

Compiled the **unmodified extracted pure functions** `hot_cue_slot` and
`is_known_cue_kind` from `crates/tuneox-pioneer/src/masterdb.rs` with standalone
`rustc`, without workspace dependencies. Kinds 10–17 and 101 all produce
`None` and `false`. This succeeds independently of the blocked workspace tests.

The importer counts unknown kinds in `cues_with_unmapped_kind`, then stores the
cue with `hot_cue = None` and its raw `source_kind`. The ordinary cue reader
returns `hot_cue` without `source_kind`, so these records participate as memory
cues rather than being exposed as unsupported hot cues. Raw-kind retention
permits later repair, but it does not preserve current playback semantics.

**Finding:** unknown reference cue types must not be silently exposed as
ordinary memory cues. Keep unsupported types explicit and preserve all raw
information until their semantics are verified. Expand the appropriate engine,
UI, command and persistence limits together; USB limits need separate contracts.

## Reproduction assets and remaining gates

| Asset under `.re/audit-2026-12-08/` | Purpose |
| --- | --- |
| `symbol-probe.json`, `rekordbox-7.3-arm64-symbols.txt` | Symbol inventory provenance and addresses |
| `set-hot-cue-disassembly.txt` | Index-to-kind conversion and direct DatabaseIF call |
| `cue-kind-enum-disassembly.txt`, `cue-kind-char-disassembly.txt` | Conversion functions |
| `read-cue-kind-table.py`, `cue-kind-table.json` | Digest-checked file-backed jump-table decoder and output |
| `db-set-cue-disassembly.txt` | Controller range check; unresolved indirect persistence |
| `cue-mapping-probe.rs`, `cue-mapping-probe.json` | Compiled TuneOx pure-function behavior |

Still required: create A–P point cues and hot loops on disposable audio in an
isolated reference library; capture a consistent SQLCipher snapshot; compare
kind, slot, times, colour and comment; exercise public TuneOx import; verify
both USB formats independently. Kind 101 remains unresolved. No physical
player compatibility follows from these static observations.
