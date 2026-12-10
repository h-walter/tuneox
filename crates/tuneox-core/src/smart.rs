//! Smart playlist rules: which collection tracks a smart playlist holds.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::Track;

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
    /// `value` to `value2`, both included.
    Between,
    /// Added in the last `value` days.
    InLastDays,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SmartRule {
    pub field: SmartField,
    pub op: SmartOp,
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
            let (Some(n), Some(v)) = (num, number(&value)) else {
                return self.op == SmartOp::IsNot;
            };
            return match self.op {
                SmartOp::Is => (n - v).abs() < 0.005,
                SmartOp::IsNot => (n - v).abs() >= 0.005,
                SmartOp::AtLeast => n >= v,
                SmartOp::AtMost => n <= v,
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
            return matches!(self.op, SmartOp::IsNot | SmartOp::NotContains);
        };
        match self.op {
            SmartOp::Is => have == value,
            SmartOp::IsNot => have != value,
            SmartOp::Contains => have.contains(&value),
            SmartOp::NotContains => !have.contains(&value),
            // Text compares in order: dates as YYYY-MM-DD do.
            SmartOp::AtLeast => have >= value,
            SmartOp::AtMost => have <= value,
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
                limit: None
            }
            .matches(&t, &ctx)
        );
        assert!(SmartRules::parse("<NODE/>").is_none());
    }
}
