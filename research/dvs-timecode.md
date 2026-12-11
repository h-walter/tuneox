# DVS timecode (control vinyl and CDs)

What TuneOx's DVS decoder (`crates/tuneox-audio/src/dvs.rs`) is built on.

## Source

The decoder is a port of **xwax**'s timecoder by Mark Hills (GPL-2.0-or-later,
<https://xwax.org>; the copy maintained in Mixxx is `lib/xwax/timecoder.c`).
TuneOx is GPL-3.0-or-later, so porting it is fine; the file header credits it.
We took xwax's timecode definitions and its decoding approach, and wrote the
Rust ourselves. Nothing here comes from rekordbox, Serato or Native
Instruments software.

## The signal

- Stereo sine carrier at the timecode's **resolution** (1000 Hz for Serato and
  rekordbox's control vinyl, 2000 Hz for Traktor MK1) at normal speed.
- The two channels are 90° apart (270° for codes flagged *switch phase*), so the
  order of zero crossings gives the **direction** and their rate the **speed**:
  four crossings per carrier cycle, each worth `1 / resolution / 4` seconds.
- One channel (the *primary*: right by default, left for *switch primary*
  codes) carries **one bit per cycle** in its amplitude: a loud peak is 1, a
  quieter one 0. The bit is read when the other channel crosses zero while the
  primary is positive (negative for *switch polarity* codes), which is the
  primary's peak.
- The bits are a **maximal-length LFSR** sequence. With `bits`-bit register
  `r`, one step forward is `r >> 1 | parity(r & (taps | 1)) << (bits − 1)`; one
  step back is `(r << 1 & mask) | parity(r & (taps >> 1 | 1 << (bits − 1)))`.
  The bit recorded at cycle *n* is the top bit of the register after *n* steps
  from the seed, so the last `bits` bits read name the cycle: a lookup table
  (register → cycle, `length` entries) gives the **absolute position**.

| Timecode | Resolution | Bits | Seed | Taps | Cycles | Flags |
| --- | --- | --- | --- | --- | --- | --- |
| serato_2a | 1000 | 20 | 0x59017 | 0x361e4 | 712000 | |
| serato_2b | 1000 | 20 | 0x8f3c6 | 0x4f0d8 | 922000 | |
| serato_cd | 1000 | 20 | 0xd8b40 | 0x34d54 | 950000 | |
| traktor_a | 2000 | 23 | 0x134503 | 0x041040 | 1500000 | primary, polarity, phase |
| traktor_b | 2000 | 23 | 0x32066c | 0x041040 | 2110000 | primary, polarity, phase |
| pioneer_a | 1000 | 20 | 0x78370 | 0x7933a | 635000 | polarity |
| pioneer_b | 1000 | 20 | 0xf7012 | 0x2ef1c | 918500 | polarity |

pioneer_a/b are xwax's definitions for the rekordbox DVS Control Vinyl.
Serato's current CV02.5 records are understood to carry the second-edition
signal (serato_2a/2b); that needs confirming with a real record.

## Decoding (as xwax)

- Zero crossings with hysteresis (128/32768 of full scale) around a running
  zero level (RC 1 ms), per channel.
- Direction from which channel crossed and the two signs; a direction change
  resets the bit validity count.
- Speed from an alpha-beta filter (α = 1/512, β = α/1024) fed the ±¼-cycle
  steps at each crossing and 0 otherwise.
- Bits compared to a reference level that averages the last 48 peaks. Each bit
  is checked against the LFSR's prediction; a position is reported only after
  more than 24 bits in a row match.
- Our addition: reading backwards, the register's newest bit is its oldest
  cycle, so the position is moved back by `bits − 1` cycles.

## Calibration figures (TuneOx's own)

`dvs_calibrate` reports, per deck: level (RMS of both channels, dBFS), phase
between the channels (arccos of their normalised correlation; 90° is right),
and quality (share of the last ~48 bits that matched the prediction). xwax
adapts its reference level by itself, so there's nothing to set; the figures
are for checking wiring, cartridges and gain.

## Not covered

- **Traktor Scratch MK2** uses a different, 110-bit scheme (Mixxx decodes it
  with extra code beyond xwax's); not implemented.
- Not checked against real records or a real interface yet: the conventions
  (which channel is primary, which way is forwards, the backwards offset) are
  xwax's and are consistent with our synthesized test signal, but a real
  turntable may show a reversed direction or a constant position offset.
