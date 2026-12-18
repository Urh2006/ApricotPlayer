//! Compare each portable record with the last acknowledged state. A missing
//! category is never interpreted as an empty collection. A deleted record
//! remains a tombstone until all peers have observed it.
use crate::policy::{Category, Initial, Strategy};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Record {
    pub changed_ms: i64,
    pub device: String,
    pub value: Option<Value>,
}
pub type Collection = BTreeMap<String, Record>;
pub type Snapshot = BTreeMap<Category, Collection>;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Conflict {
    pub category: Category,
    pub key: String,
    pub local: Record,
    pub remote: Record,
}

#[derive(Default)]
pub struct Merge {
    pub local: Snapshot,
    pub remote: Snapshot,
    pub conflicts: Vec<Conflict>,
}

/// Stamp only changes made on this device. Use the actual listening event
/// time for positions, including a deliberate seek back to a smaller value.
pub fn observe(
    previous: &Collection,
    current: BTreeMap<String, Value>,
    device: &str,
    at: i64,
) -> Collection {
    let mut next = previous.clone();
    for (id, record) in &mut next {
        if record.value.is_some() && !current.contains_key(id) {
            *record = Record {
                changed_ms: at,
                device: device.into(),
                value: None,
            };
        }
    }
    for (id, value) in current {
        if previous.get(&id).and_then(|r| r.value.as_ref()) != Some(&value) {
            next.insert(
                id,
                Record {
                    changed_ms: at,
                    device: device.into(),
                    value: Some(value),
                },
            );
        }
    }
    next
}

fn latest<'a>(a: &'a Record, b: &'a Record) -> Option<&'a Record> {
    use std::cmp::Ordering;
    match (a.changed_ms, &a.device).cmp(&(b.changed_ms, &b.device)) {
        Ordering::Less => Some(b),
        Ordering::Greater => Some(a),
        Ordering::Equal if a.value == b.value => Some(a),
        Ordering::Equal => None,
    }
}

// History keeps one event per media item. File modification times can date
// a whole import, so compare the actual plays. A deletion, missing time or
// ambiguous tie still needs a decision.
fn latest_event<'a>(a: &'a Record, b: &'a Record) -> Option<&'a Record> {
    let time = |r: &Record| r.value.as_ref()?["timestamp"].as_f64().filter(|t| *t > 0.0);
    match time(a)?.partial_cmp(&time(b)?)? {
        std::cmp::Ordering::Less => Some(b),
        std::cmp::Ordering::Greater => Some(a),
        std::cmp::Ordering::Equal => None,
    }
}

/// A missing baseline marks first connection of a category, including when
/// a user enables it after initial setup. Both input snapshots are complete
/// only for the categories present in them.
pub fn reconcile(
    base: &Snapshot,
    local: &Snapshot,
    remote: &Snapshot,
    enabled: &BTreeSet<Category>,
    first: Initial,
    strategy: Strategy,
) -> Merge {
    let mut result = Merge {
        local: local.clone(),
        remote: remote.clone(),
        conflicts: vec![],
    };
    for &category in enabled {
        let Some(here) = local.get(&category) else {
            continue;
        };
        let prior = base.get(&category);
        let Some(there) = remote.get(&category) else {
            if prior.is_none() {
                result.remote.insert(category, here.clone());
            }
            continue;
        };
        if prior.is_none() && first != Initial::Merge {
            match first {
                Initial::ReplaceLocal => {
                    result.local.insert(category, there.clone());
                }
                Initial::ReplaceRemote => {
                    // Entries only Google Drive has become deletions, so
                    // other devices drop them instead of adding them back.
                    let mut replaced = here.clone();
                    for (id, record) in there {
                        // Newer than what it deletes, so no earlier edit
                        // elsewhere outranks it.
                        replaced.entry(id.clone()).or_insert_with(|| Record {
                            changed_ms: record.changed_ms.saturating_add(1),
                            device: record.device.clone(),
                            value: None,
                        });
                    }
                    result.remote.insert(category, replaced);
                }
                Initial::Merge => {}
            }
            continue;
        }
        let keys = here.keys().chain(there.keys()).collect::<BTreeSet<_>>();
        for id in keys {
            let before = prior.and_then(|items| items.get(id));
            let winner = match (here.get(id), there.get(id)) {
                (Some(a), Some(b)) if a.value == b.value => latest(a, b),
                (Some(a), Some(b)) if Some(a) == before => Some(b),
                (Some(a), Some(b)) if Some(b) == before => Some(a),
                (Some(a), Some(b)) => match (strategy, category) {
                    (Strategy::Smart, Category::History) => latest_event(a, b),
                    (Strategy::Latest, _) | (Strategy::Smart, Category::Positions) => latest(a, b),
                    _ => None,
                },
                (Some(a), None) | (None, Some(a)) => Some(a),
                (None, None) => continue,
            };
            if let Some(record) = winner {
                for target in [&mut result.local, &mut result.remote] {
                    target
                        .entry(category)
                        .or_default()
                        .insert(id.clone(), record.clone());
                }
            } else if let (Some(a), Some(b)) = (here.get(id), there.get(id)) {
                result.conflicts.push(Conflict {
                    category,
                    key: id.clone(),
                    local: a.clone(),
                    remote: b.clone(),
                });
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn smart_history_uses_play_time_and_leaves_uncertain_edits_for_review() {
        let history = Category::History;
        let enabled = BTreeSet::from([history]);
        let snapshot = |changed_ms, value| {
            Snapshot::from([(
                history,
                Collection::from([(
                    "track".into(),
                    Record {
                        changed_ms,
                        device: "test".into(),
                        value,
                    },
                )]),
            )])
        };
        let old = snapshot(200, Some(json!({"timestamp": 10, "action":"played"})));
        let new = snapshot(100, Some(json!({"timestamp": 10.5, "action":"played"})));
        let merge = |a: &Snapshot, b: &Snapshot, strategy| {
            reconcile(&Snapshot::new(), a, b, &enabled, Initial::Merge, strategy)
        };
        for (a, b) in [(&old, &new), (&new, &old)] {
            let result = merge(a, b, Strategy::Smart);
            assert!(result.conflicts.is_empty());
            assert_eq!(result.local, new);
            assert_eq!(result.remote, new);
        }
        assert_eq!(merge(&old, &new, Strategy::Ask).conflicts.len(), 1);
        assert_eq!(merge(&old, &new, Strategy::Latest).local, old);
        for value in [
            None,
            Some(json!({})),
            Some(json!({"timestamp": 10.5, "action":"downloaded"})),
        ] {
            assert_eq!(
                merge(&snapshot(300, value), &new, Strategy::Smart)
                    .conflicts
                    .len(),
                1
            );
        }
    }

    #[test]
    fn first_merge_deduplicates_and_preserves_disabled_data() {
        let favorites = |range: std::ops::Range<i32>, device| {
            observe(
                &Collection::new(),
                range.map(|n| (n.to_string(), json!(n))).collect(),
                device,
                1,
            )
        };
        let a = Snapshot::from([
            (Category::Favorites, favorites(0..100, "a")),
            (Category::Queue, favorites(1..3, "a")),
        ]);
        let b = Snapshot::from([(Category::Favorites, favorites(70..140, "b"))]);
        let m = reconcile(
            &Snapshot::new(),
            &a,
            &b,
            &BTreeSet::from([Category::Favorites]),
            Initial::Merge,
            Strategy::Smart,
        );
        assert!(m.conflicts.is_empty());
        assert_eq!(m.local[&Category::Favorites].len(), 140);
        assert_eq!(
            m.local[&Category::Favorites],
            m.remote[&Category::Favorites]
        );
        assert!(!m.remote.contains_key(&Category::Queue));
        assert_eq!(a[&Category::Queue], m.local[&Category::Queue]);
    }
    #[test]
    fn deletion_edit_conflict_is_non_destructive_and_rewind_wins() {
        let one = |n| BTreeMap::from([("track".into(), json!(n))]);
        let original = observe(&Collection::new(), one(120), "a", 1);
        let deleted = observe(&original, BTreeMap::new(), "a", 2);
        let edited = observe(&original, one(240), "b", 2);
        let rewind = observe(&original, one(42), "a", 3);
        let enabled = BTreeSet::from([
            Category::Positions,
            Category::Bookmarks,
            Category::Favorites,
        ]);
        let base = enabled.iter().map(|&c| (c, original.clone())).collect();
        let here = Snapshot::from([
            (Category::Favorites, deleted.clone()),
            (Category::Bookmarks, deleted),
            (Category::Positions, rewind),
        ]);
        let there = Snapshot::from([
            (Category::Favorites, original),
            (Category::Bookmarks, edited.clone()),
            (Category::Positions, edited),
        ]);
        let m = reconcile(
            &base,
            &here,
            &there,
            &enabled,
            Initial::Merge,
            Strategy::Smart,
        );
        assert_eq!(m.conflicts.len(), 1);
        assert_eq!(m.local[&Category::Bookmarks], here[&Category::Bookmarks]);
        assert_eq!(m.remote[&Category::Bookmarks], there[&Category::Bookmarks]);
        assert!(m.remote[&Category::Favorites]["track"].value.is_none());
        assert_eq!(
            m.remote[&Category::Positions]["track"].value,
            Some(json!(42))
        );
    }

    #[test]
    fn replacing_google_drive_deletes_what_only_it_had() {
        let collection = |ids: &[&str], device| {
            observe(
                &Collection::new(),
                ids.iter().map(|id| ((*id).to_owned(), json!(id))).collect(),
                device,
                1,
            )
        };
        let here = Snapshot::from([(Category::Favorites, collection(&["a"], "a"))]);
        let there = Snapshot::from([(Category::Favorites, collection(&["a", "b"], "b"))]);
        let m = reconcile(
            &Snapshot::new(),
            &here,
            &there,
            &BTreeSet::from([Category::Favorites]),
            Initial::ReplaceRemote,
            Strategy::Smart,
        );
        let remote = &m.remote[&Category::Favorites];
        assert!(remote["a"].value.is_some());
        assert!(remote["b"].value.is_none());
    }
}
