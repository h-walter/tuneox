//! rekordbox's sampler pads: `SamplerSettings1.xml` in its settings folder
//! (`~/Library/Application Support/Pioneer/rekordbox6` on macOS). Each loaded
//! pad is a `<Track idx url loop mt sync gain …/>`; `idx` 0–63 are the four
//! banks of 16 pads, 64 and up the OSC Sampler's slots.

use quick_xml::Reader;
use quick_xml::events::Event;

#[derive(Debug, Clone, PartialEq)]
pub struct RbSamplerPad {
    /// 0–63: bank × 16 + pad.
    pub idx: u32,
    /// The sample's file path.
    pub path: String,
    pub looped: bool,
    /// Master tempo (key lock).
    pub key_lock: bool,
    pub sync: bool,
    /// As rekordbox stores it (50 by default).
    pub gain: f32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct RbSampler {
    pub pads: Vec<RbSamplerPad>,
    /// The sampler's QUANTIZE switch.
    pub quantize: bool,
}

/// Reads the settings file's pads (not the OSC Sampler's slots).
pub fn read(xml: &str) -> Result<RbSampler, String> {
    let mut reader = Reader::from_str(xml);
    let mut out = RbSampler::default();
    let mut quantize = None;
    loop {
        match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(e) | Event::Empty(e) => {
                let get = |name: &str| {
                    e.attributes()
                        .flatten()
                        .find(|a| a.key.0 == name)
                        .and_then(|a| {
                            a.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                                .ok()
                                .map(|v| v.into_owned())
                        })
                };
                match e.name().0 {
                    "VALUE" if quantize.is_none() && get("name").as_deref() == Some("quantize") => {
                        quantize = get("val").map(|v| v == "1");
                    }
                    "Track" => {
                        let flag = |name: &str| get(name).as_deref() == Some("1");
                        let (Some(idx), Some(path)) =
                            (get("idx").and_then(|i| i.parse().ok()), get("url"))
                        else {
                            continue;
                        };
                        if idx < 64 {
                            out.pads.push(RbSamplerPad {
                                idx,
                                path,
                                looped: flag("loop"),
                                key_lock: flag("mt"),
                                sync: flag("sync"),
                                gain: get("gain").and_then(|g| g.parse().ok()).unwrap_or(50.0),
                            });
                        }
                    }
                    _ => {}
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    out.quantize = quantize.unwrap_or(false);
    out.pads.sort_by_key(|p| p.idx);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_pads_and_skips_the_osc_sampler() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<PROPERTIES>
  <VALUE name="quantize" val="1"/>
  <VALUE name="SamplerSet">
    <SamplerSet>
      <VALUE name="quantize" val="0"/>
      <Track idx="17" id="2" name="b" url="/s/b &amp; c.wav" loop="1" gate="0" mt="0" sync="0" gain="25" offsetms="0"/>
      <Track idx="0" id="1" name="a" url="/s/a.wav" loop="0" gate="0" mt="1" sync="1" gain="50" offsetms="0"/>
      <Track idx="64" id="3" name="NOISE" url="/osc/NOISE.wav" loop="0" mt="1" sync="1" gain="50"/>
    </SamplerSet>
  </VALUE>
</PROPERTIES>"#;
        let s = read(xml).unwrap();
        assert!(s.quantize, "the top-level switch");
        assert_eq!(s.pads.len(), 2);
        assert_eq!(
            s.pads[0],
            RbSamplerPad {
                idx: 0,
                path: "/s/a.wav".into(),
                looped: false,
                key_lock: true,
                sync: true,
                gain: 50.0
            }
        );
        assert_eq!(
            (s.pads[1].idx, s.pads[1].path.as_str(), s.pads[1].looped),
            (17, "/s/b & c.wav", true)
        );
    }
}
