# Ableton Link

rekordbox's LINK (`rbxfrm::AbletonLinkUnit`) joins an Ableton Link session: the
session tempo and the master deck's tempo are one, and beats/bars line up.

TuneOx uses Ableton's Link SDK (GPL-2.0-or-later, so compatible with GPL-3.0)
through the `rusty_link` crate, which builds the SDK's C wrapper (`abl_link`)
with **cmake** (`brew install cmake` locally; GitHub's macOS runners have it).

How TuneOx uses it (`crates/tuneox-audio/src/link.rs`):

- The Link instance is created and enabled off the audio thread. The audio
  thread only captures/commits the *audio* session state (realtime safe), once
  per block, on a session state allocated up front.
- Time: Link's clock in microseconds. The engine clock is mapped onto it by an
  offset taken when Link is turned on; a block's time is when it will be heard
  (output latency included).
- Tempo: a change in the session tempo (a peer's, or the one found on joining)
  sets the sync master deck's tempo (past its fader range if need be, like a
  synced deck); otherwise a change in the master deck's tempo is committed to
  the session. Decks synced to the master follow as usual.
- Phase, quantum 4: alone in a session, TuneOx maps the session's beat to the
  master deck's place in its bar (so nothing jumps); with peers, the playing
  master deck is pulled into the session's phase (a jump for errors over 10 ms,
  else up to ±1 % tempo), so its downbeats land on the session's bar.
- Start/stop sync isn't used.

Two Link instances in one process find each other over loopback, which is how
`link_tempo_follows_the_session_both_ways` tests it.
