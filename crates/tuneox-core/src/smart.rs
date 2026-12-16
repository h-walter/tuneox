//! Smart playlist rules: which collection tracks a smart playlist holds.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{MusicalKey, Track};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SmartField {
    Title,
    Artist,
    Album,
    Genre,
    Label,
    Remixer,
    Comment,
    /// Classic (`Am`) or Camelot (`8A`) notation.
    Key,
    Bpm,
    /// Stars, 0–5.
    Rating,
    /// pink, red, orange, yellow, green, aqua, blue or purple.
    Color,
    Year,
    Plays,
    /// Date added, `YYYY-MM-DD`.
    Added,
    /// mp3, m4a, flac, wav or aiff.
    Format,
    /// A My Tag's ID.
    MyTag,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SmartOp {
    Is,
    IsNot,
    Contains,
    NotContains,
    AtLeast,
    AtMost,
    /// Numbers only.
    LessThan,
    /// `value` to `value2`, both included.
    Between,
    /// Added in the last `value` days.
    InLastDays,
    /// Nothing filled in (or 0, for a number); `value` is ignored.
    Empty,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SmartRule {
    pub field: SmartField,
    pub op: SmartOp,
    #[serde(default)]
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value2: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SmartRules {
    pub rules: Vec<SmartRule>,
    /// Tracks matching any rule rather than all of them.
    #[serde(default)]
    pub any: bool,
    /// At most this many tracks, most recently added first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    /// Made by a smart folder, which takes it away again once no track
    /// matches. Not for callers to set.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[schemars(skip)]
    pub auto: bool,
}

/// What a smart folder keeps one playlist per value of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GroupField {
    Genre,
    Artist,
    Label,
    Key,
    Bpm,
    Year,
}

/// What a track offers to group on.
#[derive(Debug, Clone, Copy, Default)]
pub struct GroupValues<'a> {
    pub genre: Option<&'a str>,
    pub artist: Option<&'a str>,
    pub label: Option<&'a str>,
    pub key: Option<MusicalKey>,
    pub bpm: Option<f64>,
    pub year: Option<i64>,
}

impl GroupField {
    pub fn label(self) -> &'static str {
        match self {
            Self::Genre => "Genre",
            Self::Artist => "Artist",
            Self::Label => "Label",
            Self::Key => "Key",
            Self::Bpm => "BPM",
            Self::Year => "Year",
        }
    }

    /// The group a track belongs in: its name, and the rules that pick
    /// exactly the tracks in it. BPM goes in bands `bpm_step` wide.
    pub fn group(self, v: &GroupValues, bpm_step: u32) -> (String, SmartRules) {
        let field = match self {
            Self::Genre => SmartField::Genre,
            Self::Artist => SmartField::Artist,
            Self::Label => SmartField::Label,
            Self::Key => SmartField::Key,
            Self::Bpm => SmartField::Bpm,
            Self::Year => SmartField::Year,
        };
        let is = |value: String| vec![(SmartOp::Is, value)];
        let text = |s: Option<&str>| {
            let s = s.map(str::trim).filter(|s| !s.is_empty())?;
            // Spellings that differ only in case are one group.
            Some((s.to_string(), is(s.to_lowercase())))
        };
        let found = match self {
            Self::Genre => text(v.genre),
            Self::Artist => text(v.artist),
            Self::Label => text(v.label),
            Self::Key => v.key.map(|k| (k.camelot(), is(k.camelot()))),
            Self::Year => v
                .year
                .filter(|y| *y > 0)
                .map(|y| (y.to_string(), is(y.to_string()))),
            Self::Bpm => v.bpm.filter(|b| *b > 0.0).map(|b| {
                let step = bpm_step.max(1);
                let lo = (b as u32 / step) * step;
                let hi = lo + step;
                (
                    format!("{lo}–{hi}"),
                    vec![
                        // A tempo of 0 is none at all.
                        match lo {
                            0 => (SmartOp::AtLeast, "0.01".into()),
                            _ => (SmartOp::AtLeast, lo.to_string()),
                        },
                        (SmartOp::LessThan, hi.to_string()),
                    ],
                )
            }),
        };
        let (name, rules) = found.unwrap_or_else(|| {
            let name = match self {
                Self::Bpm => "No BPM".into(),
                _ => format!("No {}", self.label().to_lowercase()),
            };
            (name, vec![(SmartOp::Empty, String::new())])
        });
        let rules = SmartRules {
            rules: rules
                .into_iter()
                .map(|(op, value)| SmartRule {
                    field,
                    op,
                    value,
                    value2: None,
                })
                .collect(),
            auto: true,
            ..Default::default()
        };
        (name, rules)
    }
}

/// A smart folder: it holds a smart playlist for every value of a field, and
/// gets a new one when a track brings a new value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SmartFolder {
    pub group_by: GroupField,
    pub bpm_step: u32,
    /// Groups the user deleted, moved out or gave other rules: not made again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hidden: Vec<Vec<SmartRule>>,
}

impl SmartFolder {
    pub fn parse(stored: &str) -> Option<Self> {
        serde_json::from_str(stored).ok()
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("folders serialize")
    }
}

/// What a rule needs beyond the track: its My Tags, and the date `n` days
/// ago (`YYYY-MM-DD`).
pub struct SmartContext<'a> {
    pub my_tags: &'a [i64],
    pub days_ago: &'a dyn Fn(u32) -> String,
}

impl SmartRules {
    /// The stored form: JSON. rekordbox's own rules (imported, XML) don't
    /// parse, and such a playlist holds nothing until its rules are set here.
    pub fn parse(stored: &str) -> Option<Self> {
        serde_json::from_str(stored).ok()
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("rules serialize")
    }

    /// Where a group goes among its folder's: names A–Z, keys round the
    /// Camelot wheel, numbers upwards, tracks without a value last.
    pub fn group_order(&self) -> (u32, String) {
        let Some(first) = self.rules.first() else {
            return (u32::MAX, String::new());
        };
        if first.op == SmartOp::Empty {
            return (u32::MAX, String::new());
        }
        match first.field {
            SmartField::Key => {
                let c = MusicalKey::parse(&first.value).map_or(String::new(), |k| k.camelot());
                let n: u32 = c.trim_end_matches(['A', 'B']).parse().unwrap_or(0);
                (n * 2 + u32::from(c.ends_with('B')), String::new())
            }
            SmartField::Bpm | SmartField::Year => {
                (number(&first.value).unwrap_or(0.0) as u32, String::new())
            }
            _ => (0, first.value.to_lowercase()),
        }
    }

    pub fn matches(&self, t: &Track, ctx: &SmartContext) -> bool {
        if self.rules.is_empty() {
            return true;
        }
        let mut each = self.rules.iter().map(|r| r.matches(t, ctx));
        if self.any {
            each.any(|m| m)
        } else {
            each.all(|m| m)
        }
    }
}

fn number(s: &str) -> Option<f64> {
    s.trim().parse().ok()
}

impl SmartRule {
    pub fn matches(&self, t: &Track, ctx: &SmartContext) -> bool {
        let i = &t.info;
        let text = |v: Option<&str>| -> Option<String> {
            v.map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty())
        };
        let num: Option<f64> = match self.field {
            SmartField::Bpm => i.bpm,
            SmartField::Rating => Some(i.rating as f64),
            SmartField::Year => i.year.map(f64::from),
            SmartField::Plays => Some(i.play_count as f64),
            _ => None,
        };
        let value = self.value.trim().to_lowercase();
        if self.field == SmartField::MyTag {
            let has = number(&value).is_some_and(|id| ctx.my_tags.contains(&(id as i64)));
            return if self.op == SmartOp::IsNot { !has } else { has };
        }
        if self.field == SmartField::Key {
            let want = crate::MusicalKey::parse(&self.value);
            if self.op == SmartOp::Empty {
                return i.key.is_none();
            }
            let same = want.is_some() && want == i.key;
            return if self.op == SmartOp::IsNot {
                !same
            } else {
                same
            };
        }
        if matches!(
            self.field,
            SmartField::Bpm | SmartField::Rating | SmartField::Year | SmartField::Plays
        ) {
            if self.op == SmartOp::Empty {
                return num.is_none_or(|n| n == 0.0);
            }
            let (Some(n), Some(v)) = (num, number(&value)) else {
                return self.op == SmartOp::IsNot;
            };
            return match self.op {
                SmartOp::Is => (n - v).abs() < 0.005,
                SmartOp::IsNot => (n - v).abs() >= 0.005,
                SmartOp::AtLeast => n >= v,
                SmartOp::AtMost => n <= v,
                SmartOp::LessThan => n < v,
                SmartOp::Between => self
                    .value2
                    .as_deref()
                    .and_then(number)
                    .is_some_and(|hi| n >= v && n <= hi),
                _ => false,
            };
        }
        let have: Option<String> = match self.field {
            SmartField::Title => text(Some(&i.title)),
            SmartField::Artist => text(i.artist.as_deref()),
            SmartField::Album => text(i.album.as_deref()),
            SmartField::Genre => text(i.genre.as_deref()),
            SmartField::Label => text(i.label.as_deref()),
            SmartField::Remixer => text(i.remixer.as_deref()),
            SmartField::Comment => text(i.comment.as_deref()),
            SmartField::Color => i.color.map(|c| c.as_str().to_string()),
            SmartField::Format => i.file_type.map(|f| f.as_str().to_string()),
            SmartField::Added => i
                .date_added
                .as_deref()
                .map(|d| d.get(..10).unwrap_or(d).to_string()),
            _ => None,
        };
        let Some(have) = have else {
            return matches!(
                self.op,
                SmartOp::IsNot | SmartOp::NotContains | SmartOp::Empty
            );
        };
        match self.op {
            SmartOp::Is => have == value,
            SmartOp::IsNot => have != value,
            SmartOp::Contains => have.contains(&value),
            SmartOp::NotContains => !have.contains(&value),
            // Text compares in order: dates as YYYY-MM-DD do.
            SmartOp::AtLeast => have >= value,
            SmartOp::AtMost => have <= value,
            SmartOp::LessThan => have < value,
            SmartOp::Empty => false,
            SmartOp::Between => self
                .value2
                .as_deref()
                .is_some_and(|hi| have >= value && have <= hi.trim().to_lowercase()),
            SmartOp::InLastDays => number(&value).is_some_and(|d| have >= (ctx.days_ago)(d as u32)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MusicalKey, TrackColor, TrackInfo};

    fn rule(field: SmartField, op: SmartOp, value: &str) -> SmartRule {
        SmartRule {
            field,
            op,
            value: value.into(),
            value2: None,
        }
    }

    #[test]
    fn rules_match_tracks() {
        let t = Track {
            id: 1,
            info: TrackInfo {
                title: "Ceathair".into(),
                genre: Some("Techno ".into()),
                bpm: Some(128.0),
                key: MusicalKey::parse("Am"),
                color: Some(TrackColor::Aqua),
                date_added: Some("2026-12-01".into()),
                ..Default::default()
            },
        };
        let ctx = SmartContext {
            my_tags: &[7],
            days_ago: &|d| {
                if d == 30 {
                    "2026-11-10".into()
                } else {
                    "2026-12-05".into()
                }
            },
        };
        let yes = |r: SmartRule| {
            SmartRules {
                rules: vec![r],
                ..Default::default()
            }
            .matches(&t, &ctx)
        };
        use SmartField::*;
        use SmartOp::*;
        assert!(yes(rule(Genre, Is, "techno")));
        assert!(yes(rule(Title, Contains, "eath")));
        assert!(!yes(rule(Artist, Is, "x")) && yes(rule(Artist, IsNot, "x")));
        assert!(yes(SmartRule {
            value2: Some("130".into()),
            ..rule(Bpm, Between, "125")
        }));
        assert!(!yes(rule(Bpm, AtLeast, "130")));
        assert!(yes(rule(Key, Is, "8A")));
        assert!(yes(rule(Color, Is, "aqua")));
        assert!(yes(rule(Added, InLastDays, "30")) && !yes(rule(Added, InLastDays, "3")));
        assert!(yes(rule(MyTag, Is, "7")) && !yes(rule(MyTag, Is, "8")));
        // All rules, or any.
        let two = vec![rule(Genre, Is, "techno"), rule(Genre, Is, "house")];
        assert!(
            !SmartRules {
                rules: two.clone(),
                ..Default::default()
            }
            .matches(&t, &ctx)
        );
        assert!(
            SmartRules {
                rules: two,
                any: true,
                ..Default::default()
            }
            .matches(&t, &ctx)
        );
        assert!(SmartRules::parse("<NODE/>").is_none());
        assert!(yes(rule(Artist, Empty, "")) && !yes(rule(Genre, Empty, "")));
        assert!(yes(rule(Year, Empty, "")) && !yes(rule(Bpm, Empty, "")));
        assert!(yes(rule(Bpm, LessThan, "128.1")) && !yes(rule(Bpm, LessThan, "128")));
    }

    /// Every track lands in exactly one group of a field, and the group's
    /// rules pick it.
    #[test]
    fn each_track_matches_only_its_own_group() {
        let track = |genre: &str, key: &str, bpm: f64, year| Track {
            id: 1,
            info: TrackInfo {
                genre: Some(genre.into()),
                key: MusicalKey::parse(key),
                bpm: Some(bpm),
                year,
                ..Default::default()
            },
        };
        let tracks = [
            track("Techno", "8A", 123.99, Some(1999)),
            track(" techno ", "12B", 124.0, Some(0)),
            track("Élan", "", 0.0, None),
            track(" ", "1A", 3.5, Some(2024)),
        ];
        let ctx = SmartContext {
            my_tags: &[],
            days_ago: &|_| String::new(),
        };
        for (field, names) in [
            (GroupField::Genre, ["Techno", "techno", "Élan", "No genre"]),
            (GroupField::Key, ["8A", "12B", "No key", "1A"]),
            (GroupField::Bpm, ["120–124", "124–128", "No BPM", "0–4"]),
            (GroupField::Year, ["1999", "No year", "No year", "2024"]),
        ] {
            let groups: Vec<_> = tracks
                .iter()
                .map(|t| {
                    let i = &t.info;
                    field.group(
                        &GroupValues {
                            genre: i.genre.as_deref(),
                            key: i.key,
                            bpm: i.bpm,
                            year: i.year.map(i64::from),
                            ..Default::default()
                        },
                        4,
                    )
                })
                .collect();
            assert_eq!(groups.iter().map(|g| &g.0[..]).collect::<Vec<_>>(), names);
            for (t, own) in tracks.iter().zip(&groups) {
                for g in &groups {
                    assert_eq!(g.1.matches(t, &ctx), g.1 == own.1, "{field:?} {}", g.0);
                }
            }
        }
    }
}
