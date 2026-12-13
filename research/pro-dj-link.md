# PRO DJ LINK: LINK EXPORT

How Pioneer/AlphaTheta players browse and load a computer's library over
Ethernet, as TuneOx implements it (`crates/tuneox-commands/src/link_export/`).
Everything here comes from public protocol documentation and open
implementations, read for understanding and restated in our own words; no
Pioneer code or binaries were used.

Sources:

- Deep Symmetry, *DJ Link Ecosystem Analysis* (dysentery),
  <https://djl-analysis.deepsymmetry.org/>: pages "Startup" (keep-alives,
  device numbers), "Media" (media queries), "Track Metadata" (dbserver).
- beat-link (Deep Symmetry, EPL): `CueList` parsing of the dbserver cue
  responses.
- prolink-connect (Evan Purkhiser, MIT): request/response/item type
  constants, menu render paging, device types.
- RFC 1057 (ONC RPC v2, portmapper) and RFC 1094 (NFS v2, mount v1).
- AlphaTheta, "Important Notice: Security Vulnerability in PRO DJ LINK"
  (Aug 2026) and its update (Nov 2026); rekordbox 7.2.20 release notes;
  press coverage of Triode's report (CDM, Aug 2026).

## Parts

| Port | Proto | What |
| --- | --- | --- |
| 50000 | UDP broadcast | Keep-alives: who is on the network |
| 50002 | UDP | Status and media queries |
| 12523 | TCP | "Where is your database server?" |
| (any) | TCP | dbserver: menus, metadata, artwork, analysis |
| 111 | UDP | Portmapper, pointing at mount and NFS |
| (any) | UDP | mount v1 + NFS v2: the audio files |

TuneOx binds TCP and NFS to the chosen interface's address only (so the
library isn't offered on Wi-Fi when the players are on Ethernet); the two
broadcast ports have to be on the wildcard address to receive broadcasts.

## Keep-alive (UDP 50000, every ~1.5 s, 0x36 bytes)

All PRO DJ LINK packets start with the 10 bytes `Qspt1WmJOL`.

| Offset | Value |
| --- | --- |
| 0x0a | `06` (keep-alive), 0x0b `00` |
| 0x0c–0x1f | device name, ASCII, NUL-padded |
| 0x20–0x21 | `01 02` |
| 0x22–0x23 | length `00 36` |
| 0x24 | device number |
| 0x25 | device type: 1 player, 3 mixer, 4 computer (rekordbox) |
| 0x26–0x2b | MAC |
| 0x2c–0x2f | IPv4 |
| 0x30 | devices seen, self included |
| 0x31–0x33 | `00 00 00` |
| 0x34 | device type again |
| 0x35 | `00` |

Players are 1–6, mixers 0x21+, computers 0x11 and up. TuneOx listens 2 s,
takes the lowest number in 0x11–0x1f nobody uses, announces as "TuneOx"
with type 4, and moves if another device claims its number. It sends only
keep-alives, not the player number-claim sequence (types 0x00/0x02/0x04),
which is for players picking 1–6.

## Media query (UDP 50002)

Query (0x30 bytes): type `05` at 0x0a, name at 0x0b, `01` at 0x1f, sender
number at 0x21, length `00 0c` at 0x22, sender IP at 0x24, owning device at
0x28 (u32), slot at 0x2c (u32). Answer (0xc0 bytes) to the sender's IP, port
50002: type `06`, length `00 9c`, device and slot as u32 at 0x24/0x28, media
name UTF-16BE at 0x2c, track count at 0xa6, colour 0xa8, track type 0xaa
(`01` = rekordbox database), playlist count 0xae, sizes at 0xb0/0xb8.
Not documented for computers; TuneOx answers queries addressed to its number
in case players ask before browsing.

## dbserver

**Port discovery.** Connect to TCP 12523, send `00 00 00 0f` +
`RemoteDBServer\0`; the answer is two bytes, the database port.

**Fields.** Tag byte then value: `0f` u8, `10` u16, `11` u32 (all
big-endian), `14` blob (u32 length + bytes), `26` string (u32 length in
UTF-16 units including the terminator, then UTF-16BE, ending `00 00`).

**Session.** The client sends the number 1 (`11 00 00 00 01`), echoed back.
Then messages: `11 87 23 49 ae` (magic), transaction id (u32; `fffffffe` for
setup/teardown), type (u16), argument count (u8), a 12-byte blob of argument
tags (`06` number, `02` string, `03` blob), the arguments. A blob whose
length argument just before it is 0 is left off the wire, though counted.

Setup `0000` carries the asker's number; the reply `4000` echoes `0` and
gives ours. Teardown is `0100`.

**Menus.** The first argument of a request packs four bytes: asking
device, menu (1 main, 2 sub, 8 data), slot (4 = rekordbox collection),
track type (1 = rekordbox). A menu request is answered `4000` (request
type, row count, `ffffffff` for an unknown track); the player then sends
render `3000` (offset, limit, 0, total, 0) and gets `4001` header, `4101`
rows, `4201` footer.

A row has 12 numbers/strings: parent id, id, label 1 byte length, label 1,
label 2 byte length, label 2, item type, flags, artwork id, position, 0, 0.
Item types used: 0x00 path, 0x01 folder, 0x02 album, 0x04 title, 0x06
genre, 0x07 artist, 0x08 playlist, 0x0a rating, 0x0b duration (s), 0x0d
tempo (BPM×100 in the id), 0x0e label, 0x0f key, 0x10 bit rate, 0x11 year,
0x13–0x1b colours, 0x23 comment, 0x29 remixer, 0x2e date added, 0x0704 title
with the artist as label 2, 0x80–0x95 root menu entries, 0xa0 "ALL".
Root menu labels are wrapped in U+FFFA/U+FFFB, which players translate.

Requests TuneOx answers: `1000` root, `1001` genres, `1002` artists, `1003`
albums, `1004` all tracks, `1006` BPMs, `1014` keys, `1101` artists of a
genre, `1201` albums of genre+artist, `1301` tracks of genre+artist+album,
`1102` albums of an artist, `1202` tracks of artist+album, `1103` tracks of
an album, `1114`/`1214` tracks of a key (no key-distance step), `1206`
tracks within ± a BPM percentage, `1105` playlist tree (folder flag; folder
0 = root) or playlist tracks, `1300` search (title/artist/album/... via the
library's FTS), `2002` metadata, `2102` track info (the file path).

**Data.** Replies carry (request type, 0, length, blob, ...):

| Request | Reply | Blob |
| --- | --- | --- |
| `2003` artwork (id, 1 = 240 px) | `4002` | JPEG, 80 or 240 px square |
| `2004` waveform preview | `4402` | 900 bytes: 400 × (height 0–31, whiteness 0–7) from `PWAV`, then `PWV2`'s 100 bytes |
| `2904` waveform detail | `4a02` | `PWV3` entries, 150 per second |
| `2204` beat grid | `4602` | 0x14-byte header, 16 bytes a beat: beat in bar u16, BPM×100 u16, ms u32 (little-endian), 8 bytes 0 |
| `2104` cues | `4702` | 36-byte entries: [0] loop, [1] cue, [2] hot cue, [12] position and [16] loop end in 1/150 s LE; then 0x24, hot count, memory count, 0, empty blob |
| `2b04` extended cues | `4e02` | entries: [0] size u32 LE, [4] hot cue (1 = A), [6] 1 cue / 2 loop, [12] ms, [16] loop end ms, [0x22] memory colour, [0x48] comment byte length u16 LE, [0x4a] UTF-16LE comment with NUL, colour code at 0x4e + comment length; then the entry count |
| `2c04` ANLZ tag (tag, file ext) | `4f02` | the whole section from the analysis file |

The `2c04` tag and extension numbers arrive with their bytes reversed
("PWV4" as 0x34565750); TuneOx accepts either order. It returns the section
header and body as stored; whether players expect exactly that framing is
one of the things the hardware check will settle.

Analysis comes from the same place the USB export takes it: rekordbox's
ANLZ files for tracks rekordbox analysed, otherwise files built by
`tuneox_pioneer::anlz::build` from TuneOx's own waveforms. Cues and grids
come from the library (what the DJ edited in TuneOx).

## Audio over NFS

The track info's path item says where the audio is: TuneOx uses virtual
paths `/TuneOx/<track id>.<ext>`. Players look up the mount and NFS ports
with the portmapper (`GETPORT`, program 100005/100003, UDP), mount
(`MNT`, v1), then walk the path with NFSv2 `LOOKUP` one name at a time and
read with `READ` (8 KiB at most per call). Pioneer devices send names as
UTF-16LE; TuneOx accepts that or UTF-8.

TuneOx's server answers `NULL`, `GETATTR`, `LOOKUP` and `READ` (plus
mount's `MNT`/`UMNT` and the portmapper's `GETPORT`), and nothing that
writes. Handles name either the root, the `TuneOx` folder or a track; a
lookup only succeeds for a library track's exact virtual name, so no
other file on the computer can be reached.

Port 111 is a privileged port on Linux; macOS lets apps bind it. If it's
taken (the system portmapper is running), `link_export_status` says so:
players can still browse, but not load.

## rekordbox 7.2.20 "security changes"

What's public (as of December 2026):

- In August 2026 AlphaTheta disclosed a PRO DJ LINK vulnerability reported
  by Triode. Per the press coverage of his report, the file transfer uses an
  NFS server that rekordbox starts with LINK EXPORT (and players at boot);
  its "authentication" is a fixed value in the RPC credentials, and the
  server accepted any path, so anyone on the network could read any file on
  the computer, or a player's USB/SD media.
- rekordbox 7.2.17 and 6.8.7 had partial fixes; 7.2.20 and 6.8.8 (19
  November 2026) list "improved security for PRO DJ LINK connections".
  Since then rekordbox, on seeing a device on the network without the fix,
  asks the DJ to confirm its model and number: OK keeps PRO DJ LINK working
  unprotected, Cancel turns file sharing off for that connection.
- AlphaTheta's notices describe no new authentication handshake and say
  nothing about updated players refusing computers. Fixed player firmware
  was still listed as pending for several models.

What this means for TuneOx:

- TuneOx's server can't have the path problem: it only serves virtual
  names for collection tracks, read-only, on the chosen interface only.
- TuneOx accepts any RPC credentials, as rekordbox did before the fix; it
  does not imitate or need any fixed credential value.
- Whether players with the newest firmware refuse a computer that doesn't
  do whatever 7.2.20 added is **not known from public sources**. If they
  do, and it needs a key or cryptographic exchange that isn't published,
  TuneOx won't try to work around it; that would be recorded here and in
  the checklist. The hardware check below answers it.

## Not done / unknown

- Checked only against TuneOx's own test client on loopback. Real players
  may expect details we can't see without a capture: the exact `4001`
  header arguments, flags in menu rows, the `4f02` framing, how CDJs pick
  the mount path, whether players query media on 50002 before browsing.
- No history, hot cue bank, colour, rating, year or filename menus; no
  sort orders (rows come in library order); key menus skip the "distance"
  step.
- Artwork IDs equal track IDs; a track without embedded art answers with
  an empty image.
- Manual check left: a CDJ-3000 / XDJ on Ethernet sees TuneOx, browses,
  loads and plays a track with its cues, grid and colour waveform.
