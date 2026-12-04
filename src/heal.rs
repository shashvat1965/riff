//! Shape healing for Spotify's private API (pathfinder).
//!
//! Each query hash fixes a response shape. Riff's parsers are written
//! against the shape of the hashes it ships with (`DEFAULT_HASHES`). When
//! Spotify moves to a new hash (found by `pathfinder::refresh_hashes`), fields
//! can move: `goods.events.concerts[].venue.name` became
//! `goods.concerts.items[].data.location.name`.
//!
//! Instead of guessing from names, Riff compares values. It ships one known
//! response per query (`assets/pathfinder/<op>.json`: the variables and the
//! data, in the shape the parsers know). On a new hash it fetches that same
//! entity again with the new hash, and for every path the new response no
//! longer has, it looks for the new path holding the same values. "Brisbane
//! Entertainment Centre" was at the old path and is now at the new one, so
//! that's where the field went. Values that change between the two fetches
//! (counts) and flags fall back to the key name (`verified` ->
//! `isVerified`), and a rule is only kept when exactly one candidate wins.
//!
//! The rules are saved per hash, and every response from that hash is
//! rewritten so the old paths exist again. The parsers don't change.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// "This old path now lives at this new path." Array indices are `*`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    pub from: String,
    pub to: String,
}

/// A known response for a query, in the shape the parsers expect.
pub struct Baseline {
    pub vars: Value,
    pub data: Value,
}

pub fn baseline(op: &str) -> Option<Baseline> {
    let raw: &str = match op {
        "queryArtistOverview" => include_str!("../assets/pathfinder/queryArtistOverview.json"),
        "searchDesktop" => include_str!("../assets/pathfinder/searchDesktop.json"),
        "browseAll" => include_str!("../assets/pathfinder/browseAll.json"),
        "browsePage" => include_str!("../assets/pathfinder/browsePage.json"),
        "fetchPlaylist" => include_str!("../assets/pathfinder/fetchPlaylist.json"),
        _ => return None,
    };
    let mut v: Value = serde_json::from_str(raw).ok()?;
    Some(Baseline { vars: v.get_mut("vars")?.take(), data: v.get_mut("data")?.take() })
}

// ------------------------------------------------------------------ store

/// op -> hash -> rules. Saved next to the hashes.
type Store = HashMap<String, HashMap<String, Vec<Rule>>>;
static STORE: Mutex<Option<Store>> = Mutex::new(None);

fn store_path() -> std::path::PathBuf {
    crate::auth::data_dir().join("pathfinder_shapes.json")
}

pub fn rules_for(op: &str, hash: &str) -> Option<Vec<Rule>> {
    let mut g = STORE.lock().unwrap();
    let s = g.get_or_insert_with(|| {
        std::fs::read(store_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    });
    s.get(op)?.get(hash).cloned()
}

pub fn save_rules(op: &str, hash: &str, rules: Vec<Rule>) {
    let mut g = STORE.lock().unwrap();
    let s = g.get_or_insert_with(Store::new);
    s.entry(op.to_string()).or_default().insert(hash.to_string(), rules);
    if let Ok(b) = serde_json::to_vec_pretty(&*s) {
        let _ = std::fs::write(store_path(), b);
    }
}

// ------------------------------------------------------------------ leaves

struct Leaf {
    pat: String,
    idx: Vec<usize>,
    val: Value,
}

fn leaves(v: &Value) -> Vec<Leaf> {
    fn walk(v: &Value, pat: &mut Vec<String>, idx: &mut Vec<usize>, out: &mut Vec<Leaf>) {
        match v {
            Value::Object(m) => {
                for (k, x) in m {
                    pat.push(k.clone());
                    walk(x, pat, idx, out);
                    pat.pop();
                }
            }
            Value::Array(a) => {
                for (i, x) in a.iter().enumerate() {
                    pat.push("*".into());
                    idx.push(i);
                    walk(x, pat, idx, out);
                    idx.pop();
                    pat.pop();
                }
            }
            Value::Null => {}
            _ => out.push(Leaf { pat: pat.join("/"), idx: idx.clone(), val: v.clone() }),
        }
    }
    let mut out = Vec::new();
    walk(v, &mut Vec::new(), &mut Vec::new(), &mut out);
    out
}

fn group(v: &Value) -> BTreeMap<String, Vec<Value>> {
    let mut m: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for l in leaves(v) {
        m.entry(l.pat).or_default().push(l.val);
    }
    m
}

fn stars(p: &str) -> usize {
    p.split('/').filter(|s| *s == "*").count()
}

fn kind(v: &Value) -> u8 {
    match v {
        Value::String(_) => 0,
        Value::Number(_) => 1,
        Value::Bool(_) => 2,
        _ => 3,
    }
}

/// A value specific enough to identify a field: not a flag, not a tiny
/// number, not a type name.
fn distinctive(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if s.chars().count() >= 3 => Some(s.clone()),
        Value::Number(n) if n.as_f64().is_some_and(|f| f.abs() >= 1000. || f.fract() != 0.) => Some(n.to_string()),
        _ => None,
    }
}

/// The last named segment and the one before it (skipping `*`).
fn tail(p: &str) -> (String, String) {
    let mut it = p.rsplit('/').filter(|s| *s != "*").map(|s| s.to_lowercase());
    (it.next().unwrap_or_default(), it.next().unwrap_or_default())
}

fn name_score(old: &str, new: &str) -> u32 {
    let ((ok, op), (nk, np)) = (tail(old), tail(new));
    let key = if ok == nk {
        4
    } else if ok.len() >= 4 && nk.len() >= 4 && (nk.contains(&ok) || ok.contains(&nk)) {
        2
    } else {
        0
    };
    key + u32::from(key > 0 && !op.is_empty() && op == np)
}

// ------------------------------------------------------------------ learn

/// Rules mapping every path of `base` that `fresh` lacks to the one path of
/// `fresh` that holds its values. `base` and `fresh` are the same entity
/// fetched with the old and the new hash.
pub fn learn(base: &Value, fresh: &Value) -> Vec<Rule> {
    learn_with(base, fresh, None).0
}

/// `learn`, plus how many paths had a tie it couldn't break. With `reads`
/// (the property names the web player's code reads, see `read_keys`), a tie
/// is broken when exactly one of the tied paths ends in a key the web player
/// actually reads: a field nobody renders is not where a rendered one went.
pub fn learn_with(base: &Value, fresh: &Value, reads: Option<&HashSet<String>>) -> (Vec<Rule>, usize) {
    let (b, f) = (group(base), group(fresh));
    let mut rules = Vec::new();
    let mut ambiguous = 0;
    for (p, vals) in &b {
        if f.contains_key(p) || p.ends_with("__typename") {
            continue;
        }
        let k = kind(&vals[0]);
        let want: HashSet<String> = vals.iter().filter_map(distinctive).collect();
        let first_num = vals[0].as_f64();
        let mut scored: Vec<(&String, (usize, u32))> = f
            .iter()
            .filter(|(q, qv)| !b.contains_key(*q) && stars(q) == stars(p) && qv.iter().any(|v| kind(v) == k))
            .map(|(q, qv)| {
                let hits = qv.iter().filter_map(distinctive).filter(|v| want.contains(v)).collect::<HashSet<_>>().len();
                (q, (hits, name_score(p, q)))
            })
            .filter(|(q, (hits, name))| {
                if *hits > 0 {
                    return true;
                }
                // No shared value: the key name has to match, and a number
                // has to be in the same range (monthly listeners drift).
                *name >= 2
                    && match (first_num, f[*q].iter().find_map(Value::as_f64)) {
                        (Some(a), Some(b)) => a == b || (a > 0. && b / a > 0.5 && b / a < 2.),
                        _ => true,
                    }
            })
            .collect();
        scored.sort_by(|a, b| b.1.cmp(&a.1));
        match scored.as_slice() {
            [] => {}
            [(q, _)] => rules.push(Rule { from: p.clone(), to: (*q).clone() }),
            [(q, s1), (_, s2), ..] if s1 > s2 => rules.push(Rule { from: p.clone(), to: (*q).clone() }),
            [(_, best), ..] => {
                let best = *best;
                let read: Vec<&String> = scored
                    .iter()
                    .filter(|(_, sc)| *sc == best)
                    .map(|(q, _)| *q)
                    .filter(|q| reads.is_some_and(|r| q.rsplit('/').find(|s| *s != "*").is_some_and(|k| r.contains(k))))
                    .collect();
                match read.as_slice() {
                    [q] => rules.push(Rule { from: p.clone(), to: (*q).clone() }),
                    _ => ambiguous += 1,
                }
            }
        }
    }
    (rules, ambiguous)
}

/// Every property name the code reads as `x.name` or `x?.name`.
pub fn read_keys(js: &str) -> HashSet<String> {
    let b = js.as_bytes();
    let mut out = HashSet::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'.' && i + 1 < b.len() && (b[i + 1].is_ascii_alphabetic() || b[i + 1] == b'_') {
            let start = i + 1;
            let mut j = start;
            while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_' || b[j] == b'$') {
                j += 1;
            }
            if j - start >= 2 {
                out.insert(js[start..j].to_string());
            }
            i = j;
        } else {
            i += 1;
        }
    }
    out
}

// ------------------------------------------------------------------ adapt

/// `fresh` with every rule's old path filled in from its new path.
pub fn adapt(fresh: Value, rules: &[Rule]) -> Value {
    if rules.is_empty() {
        return fresh;
    }
    let ls = leaves(&fresh);
    let mut out = fresh;
    for r in rules {
        for l in ls.iter().filter(|l| l.pat == r.to) {
            set(&mut out, &r.from, &l.idx, l.val.clone());
        }
    }
    out
}

/// Write `val` at `pat`, taking array indices from `idx`, creating objects
/// and arrays on the way. Leaves existing values alone.
fn set(root: &mut Value, pat: &str, idx: &[usize], val: Value) {
    let mut cur = root;
    let mut ix = idx.iter();
    let segs: Vec<&str> = pat.split('/').collect();
    for (n, seg) in segs.iter().enumerate() {
        let last = n + 1 == segs.len();
        if *seg == "*" {
            let Some(&i) = ix.next() else { return };
            if cur.is_null() {
                *cur = Value::Array(Vec::new());
            }
            let Value::Array(a) = cur else { return };
            while a.len() <= i {
                a.push(Value::Null);
            }
            cur = &mut a[i];
        } else {
            if cur.is_null() {
                *cur = Value::Object(Map::new());
            }
            let Value::Object(m) = cur else { return };
            cur = m.entry(seg.to_string()).or_insert(Value::Null);
        }
        if last && cur.is_null() {
            *cur = val;
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn learns_the_real_artist_reshape() {
        // Same artist, old query hash vs the one Riff ships with.
        let old: Value = serde_json::from_str(include_str!("../assets/pathfinder/test-artist-old-shape.json")).unwrap();
        let new = baseline("queryArtistOverview").unwrap().data;
        let rules = learn(&old, &new);
        let has = |from: &str, to: &str| rules.iter().any(|r| r.from.ends_with(from) && r.to.ends_with(to));
        assert!(has("concerts/items/*/venue/name", "concerts/items/*/data/location/name"), "{rules:#?}");
        assert!(has("concerts/items/*/venue/location/name", "concerts/items/*/data/location/city"), "{rules:#?}");
        assert!(has("concerts/items/*/date/isoString", "concerts/items/*/data/startDateIsoString"), "{rules:#?}");
        assert!(has("profile/verified", "verification/isVerified"), "{rules:#?}");

        // Rewritten, the new response reads like the old one.
        let healed = adapt(new, &rules);
        let a = &healed["artistUnion"];
        assert_eq!(a.pointer("/goods/events/concerts/items/0/venue/name").and_then(Value::as_str), Some("Brisbane Entertainment Centre"));
        assert_eq!(a.pointer("/profile/verified"), Some(&json!(true)));
    }

    #[test]
    fn ambiguous_values_make_no_rule() {
        let old = json!({ "a": { "name": "X Y Z" } });
        let new = json!({ "b": { "title": "X Y Z" }, "c": { "label": "X Y Z" } });
        assert!(learn(&old, &new).is_empty());
    }

    #[test]
    fn drifting_numbers_follow_the_key_name() {
        let old = json!({ "stats": { "monthlyListeners": 17_000_000 } });
        let new = json!({ "artistStats": { "monthlyListeners": 17_200_000, "followers": 4_000_000 } });
        assert_eq!(learn(&old, &new), vec![Rule { from: "stats/monthlyListeners".into(), to: "artistStats/monthlyListeners".into() }]);
    }

    #[test]
    fn web_player_reads_break_ties() {
        let old = json!({ "a": { "name": "X Y Z" } });
        let new = json!({ "b": { "title": "X Y Z" }, "c": { "label": "X Y Z" } });
        let reads = read_keys("function f(e){return e.data?.title??e.uri}");
        assert!(reads.contains("title") && reads.contains("data") && !reads.contains("label"));
        let (rules, amb) = learn_with(&old, &new, Some(&reads));
        assert_eq!((rules, amb), (vec![Rule { from: "a/name".into(), to: "b/title".into() }], 0));
        assert_eq!(learn_with(&old, &new, None).1, 1);
    }

    #[test]
    fn every_baseline_loads() {
        for op in ["queryArtistOverview", "searchDesktop", "browseAll", "browsePage"] {
            let b = baseline(op).unwrap();
            assert!(b.vars.is_object() && b.data.is_object(), "{op}");
        }
    }
}
