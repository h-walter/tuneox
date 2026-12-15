//! Related Tracks: tracks in the collection that go with the selected one,
//! by rule sets like rekordbox's (same or compatible key, BPM within a
//! range, same artist, genre, label...). Saved sets live in
//! `related-tracks.json` next to the library.

use std::collections::HashSet;
use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_core::{Track, TrackId};

use crate::export_usb::write_atomic;
use crate::{Command, Context, Effect, Error, Result};

const FILE: &str = "related-tracks.json";

/// One condition a related track meets.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", tag = "field")]
pub enum Rule {
    /// The same key, or with `compatible` one a mix away on the Camelot
    /// wheel (±1, or the relative major/minor).
    Key {
        #[serde(default)]
        compatible: bool,
    },
    /// BPM within `percent` of this track's.
    Bpm {
        percent: f64,
    },
    Artist,
    Genre,
    Label,
    Color,
    Comment,
    Composer,
    Remixer,
    Year,
    /// Added to the library within `days` of this track (0: the same day).
    DateAdded {
        #[serde(default)]
        days: u32,
    },
    Format,
    Rating,
    /// Played in the same set (a history) as this track.
    History,
    /// Shares a My Tag with this track.
    MyTag,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct RuleSet {
    pub name: String,
    pub rules: Vec<Rule>,
    /// Tracks meeting any rule rather than all of them.
    #[serde(default)]
    pub any: bool,
}

fn defaults() -> Vec<RuleSet> {
    let set = |name: &str, rules: Vec<Rule>| RuleSet {
        name: name.into(),
        rules,
        any: false,
    };
    vec![
        set(
            "Mixable",
            vec![Rule::Key { compatible: true }, Rule::Bpm { percent: 6.0 }],
        ),
        set("Same artist", vec![Rule::Artist]),
        set("Same label", vec![Rule::Label]),
        set("Played together", vec![Rule::History]),
    ]
}

fn file(ctx: &Context) -> Option<PathBuf> {
    Some(ctx.library_path.as_ref()?.parent()?.join(FILE))
}

fn rule_sets(ctx: &Context) -> Result<Vec<RuleSet>> {
    let Some(path) = file(ctx).filter(|p| p.is_file()) else {
        return Ok(defaults());
    };
    serde_json::from_str(&std::fs::read_to_string(&path)?)
        .map_err(|e| Error::InvalidInput(format!("{}: {e}", path.display())))
}

/// Days since 1970-01-01 of a `YYYY-MM-DD` date (Howard Hinnant's days_from_civil).
fn day_number(date: &Option<String>) -> Option<i64> {
    let mut parts = date
        .as_deref()?
        .get(..10)?
        .split('-')
        .map(|p| p.parse::<i64>().ok());
    let (y, m, d) = (parts.next()??, parts.next()??, parts.next()??);
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

fn same<T: PartialEq>(a: &Option<T>, b: &Option<T>) -> bool {
    a.is_some() && a == b
}

fn same_text(a: &Option<String>, b: &Option<String>) -> bool {
    let clean = |s: &Option<String>| {
        s.as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_lowercase)
    };
    same(&clean(a), &clean(b))
}

/// Whether `t` meets `rule` against `of`. `history` and `tagged` are the
/// tracks played with, and sharing a My Tag with, `of`.
fn meets(
    rule: &Rule,
    of: &Track,
    t: &Track,
    history: &HashSet<TrackId>,
    tagged: &HashSet<TrackId>,
) -> bool {
    let (a, b) = (&of.info, &t.info);
    match rule {
        Rule::Key { compatible: false } => same(&a.key, &b.key),
        Rule::Key { compatible: true } => match (a.key, b.key) {
            (Some(k), Some(other)) => k.compatible_keys().contains(&other),
            _ => false,
        },
        Rule::Bpm { percent } => match (a.bpm, b.bpm) {
            (Some(x), Some(y)) if x > 0.0 => (y - x).abs() <= x * percent / 100.0,
            _ => false,
        },
        Rule::Artist => same_text(&a.artist, &b.artist),
        Rule::Genre => same_text(&a.genre, &b.genre),
        Rule::Label => same_text(&a.label, &b.label),
        Rule::Comment => same_text(&a.comment, &b.comment),
        Rule::Color => same(&a.color, &b.color),
        Rule::Year => same(&a.year, &b.year),
        Rule::Composer => same_text(&a.composer, &b.composer),
        Rule::Remixer => same_text(&a.remixer, &b.remixer),
        Rule::DateAdded { days } => match (day_number(&a.date_added), day_number(&b.date_added)) {
            (Some(x), Some(y)) => (x - y).unsigned_abs() <= u64::from(*days),
            _ => false,
        },
        Rule::Format => same(&a.file_type, &b.file_type),
        Rule::Rating => a.rating > 0 && a.rating == b.rating,
        Rule::History => history.contains(&t.id),
        Rule::MyTag => tagged.contains(&t.id),
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RelatedTracksInput {
    pub track_id: TrackId,
    /// A saved rule set's name; omit for the first one. Ignored with `rules`.
    #[serde(default)]
    pub rule_set: Option<String>,
    /// Rules to use instead of a saved set.
    #[serde(default)]
    pub rules: Option<RuleSet>,
    /// At most this many (default 200).
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct RelatedTrack {
    pub track_id: TrackId,
    /// How many of the set's rules it meets.
    pub matched: usize,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct RelatedTracksOutput {
    /// The set used.
    pub rule_set: RuleSet,
    /// Every saved set, for picking another.
    pub rule_sets: Vec<RuleSet>,
    /// Best first: most rules met, then nearest BPM.
    pub tracks: Vec<RelatedTrack>,
}

pub struct RelatedTracks;

impl Command for RelatedTracks {
    const NAME: &'static str = "related_tracks";
    const DESCRIPTION: &'static str = "Tracks in the collection related to one by a rule set (rekordbox's Related Tracks): same or compatible key, BPM within a percentage, same artist, genre, label, colour, comment, year, format or rating, played in the same history, or sharing a My Tag. Rules all apply, or any with `any`. Uses a saved set (save_related_tracks_rule) or inline rules.";
    const EFFECT: Effect = Effect::Read;
    type Input = RelatedTracksInput;
    type Output = RelatedTracksOutput;

    fn run(ctx: &mut Context, i: Self::Input) -> Result<RelatedTracksOutput> {
        let rule_sets = rule_sets(ctx)?;
        let set = match (i.rules, &i.rule_set) {
            (Some(rules), _) => rules,
            (None, Some(name)) => rule_sets
                .iter()
                .find(|s| &s.name == name)
                .cloned()
                .ok_or_else(|| Error::NotFound(format!("related tracks rule set {name}")))?,
            (None, None) => rule_sets
                .first()
                .cloned()
                .unwrap_or_else(|| defaults().remove(0)),
        };
        let of = ctx
            .library
            .track(i.track_id)?
            .ok_or_else(|| Error::NotFound(format!("track {}", i.track_id)))?;
        let history: HashSet<_> = if set.rules.contains(&Rule::History) {
            ctx.library.played_alongside(of.id)?.into_iter().collect()
        } else {
            HashSet::new()
        };
        let tagged: HashSet<_> = if set.rules.contains(&Rule::MyTag) {
            ctx.library.sharing_my_tag(of.id)?.into_iter().collect()
        } else {
            HashSet::new()
        };
        let need = if set.any { 1 } else { set.rules.len() };
        let mut found: Vec<(usize, f64, TrackId)> = Vec::new();
        if !set.rules.is_empty() {
            for t in ctx.library.tracks(0, u32::MAX)? {
                if t.id == of.id {
                    continue;
                }
                let matched = set
                    .rules
                    .iter()
                    .filter(|r| meets(r, &of, &t, &history, &tagged))
                    .count();
                if matched >= need {
                    let gap = match (of.info.bpm, t.info.bpm) {
                        (Some(x), Some(y)) => (x - y).abs(),
                        _ => f64::MAX,
                    };
                    found.push((matched, gap, t.id));
                }
            }
        }
        found.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.total_cmp(&b.1)));
        found.truncate(i.limit.unwrap_or(200));
        Ok(RelatedTracksOutput {
            rule_set: set,
            rule_sets,
            tracks: found
                .into_iter()
                .map(|(matched, _, track_id)| RelatedTrack { track_id, matched })
                .collect(),
        })
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SaveRelatedTracksRuleInput {
    /// Replaces the set of the same name, or is added at the end.
    pub rule_set: RuleSet,
    /// Delete the set of that name instead.
    #[serde(default)]
    pub delete: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct RuleSets {
    pub rule_sets: Vec<RuleSet>,
}

/// A rekordbox rule set (`djmdRelatedTracks.Criteria`) as a TuneOx one, with
/// the conditions TuneOx can't apply, by name. A condition counts when its
/// `"True": 1` is set.
pub(crate) fn from_rekordbox(name: &str, criteria: &str) -> Option<(RuleSet, Vec<&'static str>)> {
    let c: serde_json::Value = serde_json::from_str(criteria).ok()?;
    let on = |k: &str| c[k]["True"].as_i64() == Some(1);
    let mut rules = Vec::new();
    let mut dropped = Vec::new();
    if on("BPM") {
        // Type 1: within ±Diff %; 2: an absolute range, which TuneOx has no rule for.
        match (c["BPM"]["Type"].as_i64(), c["BPM"]["Diff"]["Diff"].as_f64()) {
            (Some(1), Some(percent)) => rules.push(Rule::Bpm { percent }),
            _ => dropped.push("BPM range"),
        }
    }
    // ponytail: rekordbox's key modes (Typ1/Typ2) aren't decoded; compatible keys is the DJ default.
    if on("Key") {
        rules.push(Rule::Key { compatible: true });
    }
    for (key, rule) in [
        ("Genr", Rule::Genre),
        ("Arti", Rule::Artist),
        ("Labe", Rule::Label),
        ("Colo", Rule::Color),
        ("Rate", Rule::Rating),
        ("MTag", Rule::MyTag),
        ("Comm", Rule::Comment),
        ("Year", Rule::Year),
        ("Form", Rule::Format),
        ("Hist", Rule::History),
        ("Comp", Rule::Composer),
        ("Remi", Rule::Remixer),
    ] {
        if on(key) {
            rules.push(rule);
        }
    }
    if on("DAdd") {
        let days = c["DAdd"]["Days"].as_u64().unwrap_or(0) as u32;
        rules.push(Rule::DateAdded { days });
    }
    let name = name.trim();
    (!name.is_empty() && !rules.is_empty()).then(|| {
        (
            RuleSet {
                name: name.to_string(),
                rules,
                any: false,
            },
            dropped,
        )
    })
}

/// Adds imported rule sets, keeping any already saved under the same name.
/// Returns how many were added.
pub(crate) fn add_imported(ctx: &Context, imported: Vec<RuleSet>) -> Result<u64> {
    let Some(path) = file(ctx) else { return Ok(0) };
    let mut sets = rule_sets(ctx)?;
    let mut added = 0;
    for set in imported {
        if !sets.iter().any(|s| s.name.eq_ignore_ascii_case(&set.name)) {
            sets.push(set);
            added += 1;
        }
    }
    if added > 0 {
        let text =
            serde_json::to_string_pretty(&sets).map_err(|e| Error::InvalidInput(e.to_string()))?;
        write_atomic(&path, text.as_bytes())?;
    }
    Ok(added)
}

pub struct SaveRelatedTracksRule;

impl Command for SaveRelatedTracksRule {
    const NAME: &'static str = "save_related_tracks_rule";
    const DESCRIPTION: &'static str = "Saves a Related Tracks rule set (see related_tracks), replacing the one of the same name, or deletes it with delete.";
    const EFFECT: Effect = Effect::Edit;
    type Input = SaveRelatedTracksRuleInput;
    type Output = RuleSets;

    fn run(ctx: &mut Context, i: Self::Input) -> Result<RuleSets> {
        let path = file(ctx).ok_or_else(|| {
            Error::InvalidInput(
                "this library isn't saved in a folder, so it can't keep rule sets".into(),
            )
        })?;
        let name = i.rule_set.name.trim().to_string();
        if name.is_empty() {
            return Err(Error::InvalidInput("a rule set needs a name".into()));
        }
        let mut sets = rule_sets(ctx)?;
        let at = sets.iter().position(|s| s.name == name);
        match (at, i.delete) {
            (Some(n), true) => {
                sets.remove(n);
            }
            (None, true) => return Err(Error::NotFound(format!("related tracks rule set {name}"))),
            (Some(n), false) => sets[n] = RuleSet { name, ..i.rule_set },
            (None, false) => sets.push(RuleSet { name, ..i.rule_set }),
        }
        let text =
            serde_json::to_string_pretty(&sets).map_err(|e| Error::InvalidInput(e.to_string()))?;
        write_atomic(&path, text.as_bytes())?;
        Ok(RuleSets { rule_sets: sets })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tuneox_core::{MusicalKey, TrackInfo};

    #[test]
    fn related_tracks_follow_the_rules() {
        let tmp = tempfile::tempdir().unwrap();
        let lib_path = tmp.path().join("library.db");
        let mut ctx = Context::new(
            tuneox_library::Library::open(&lib_path).unwrap(),
            Some(lib_path),
        );
        let import = ctx.library.import("files", "local").unwrap();
        let add = |n: &str, artist: &str, key: &str, bpm: f64| {
            let info = TrackInfo {
                path: format!("/music/{n}.mp3"),
                title: n.into(),
                artist: Some(artist.into()),
                key: MusicalKey::parse(key),
                bpm: Some(bpm),
                ..Default::default()
            };
            import.upsert_track(n, &info, None).unwrap().id
        };
        let a = add("A", "Roll Dann", "8A", 128.0);
        let near = add("Near", "Other", "9A", 130.0); // compatible key, +1.6%
        let same_key = add("Same", "roll dann ", "8A", 140.0); // same artist, BPM too far
        let far = add("Far", "Other", "3B", 128.0); // clashing key
        import.commit().unwrap();
        let ids = |out: serde_json::Value| -> Vec<i64> {
            out["tracks"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t["track_id"].as_i64().unwrap())
                .collect()
        };
        let run = |ctx: &mut Context, name: &str, input: serde_json::Value| {
            crate::run_json(ctx, name, input).unwrap()
        };

        // Default "Mixable": compatible key and BPM within 6%.
        assert_eq!(
            ids(run(&mut ctx, "related_tracks", json!({ "track_id": a }))),
            [near]
        );
        let artist = run(
            &mut ctx,
            "related_tracks",
            json!({ "track_id": a, "rule_set": "Same artist" }),
        );
        assert_eq!(ids(artist), [same_key]);
        // Any rule: compatible key or same artist; most rules met first.
        let any = json!({ "name": "Either", "any": true, "rules": [
            { "field": "key", "compatible": true }, { "field": "artist" } ] });
        let out = run(
            &mut ctx,
            "related_tracks",
            json!({ "track_id": a, "rules": any }),
        );
        assert_eq!(ids(out), [same_key, near]);

        // Saved sets come back by name.
        run(
            &mut ctx,
            "save_related_tracks_rule",
            json!({ "rule_set": any }),
        );
        let out = run(
            &mut ctx,
            "related_tracks",
            json!({ "track_id": a, "rule_set": "Either" }),
        );
        assert_eq!(out["rule_sets"].as_array().unwrap().len(), 5);
        assert!(!ids(out).contains(&far));
    }

    #[test]
    fn composer_and_date_added_rules_match_what_the_library_stores() {
        let tmp = tempfile::tempdir().unwrap();
        let lib_path = tmp.path().join("library.db");
        let mut ctx = Context::new(
            tuneox_library::Library::open(&lib_path).unwrap(),
            Some(lib_path),
        );
        let import = ctx.library.import("files", "local").unwrap();
        let add = |n: &str, composer: &str, added: &str| {
            let info = TrackInfo {
                path: format!("/music/{n}.mp3"),
                title: n.into(),
                composer: Some(composer.into()),
                date_added: Some(added.into()),
                ..Default::default()
            };
            import.upsert_track(n, &info, None).unwrap().id
        };
        let a = add("A", "J. Mills", "2026-02-27");
        let same = add("B", "j. mills", "2025-06-01"); // same composer, long before
        let month = add("C", "Someone", "2026-03-20"); // 21 days later, across a month end
        let later = add("D", "Someone", "2026-04-30");
        import.commit().unwrap();
        assert_eq!(
            ctx.library
                .track(same)
                .unwrap()
                .unwrap()
                .info
                .composer
                .as_deref(),
            Some("j. mills"),
            "stored and read back"
        );
        let mut ids = |rules: serde_json::Value| -> Vec<i64> {
            let out = crate::run_json(
                &mut ctx,
                "related_tracks",
                json!({ "track_id": a, "rules": { "name": "t", "rules": rules } }),
            )
            .unwrap();
            out["tracks"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t["track_id"].as_i64().unwrap())
                .collect()
        };
        assert_eq!(ids(json!([{ "field": "composer" }])), [same]);
        assert_eq!(ids(json!([{ "field": "date_added", "days": 30 }])), [month]);
        assert!(ids(json!([{ "field": "date_added" }])).is_empty());
        let _ = later;
    }
}
