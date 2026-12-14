//! Preferences local to a single installation. Credentials and remote content
//! never control the device's choice of folders, accounts or trusted peers.
use chrono::{DateTime, Datelike, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    Settings,
    Favorites,
    Playlists,
    Bookmarks,
    Positions,
    History,
    Subscriptions,
    Podcasts,
    Stations,
    Equalizer,
    Shortcuts,
    MainMenu,
    Queue,
    Notifications,
}

impl Category {
    pub const ALL: [Self; 14] = [
        Self::Settings,
        Self::Favorites,
        Self::Playlists,
        Self::Bookmarks,
        Self::Positions,
        Self::History,
        Self::Subscriptions,
        Self::Podcasts,
        Self::Stations,
        Self::Equalizer,
        Self::Shortcuts,
        Self::MainMenu,
        Self::Queue,
        Self::Notifications,
    ];
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Mode {
    Manual,
    StartupAndExit,
    #[default]
    Background,
}
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Strategy {
    Latest,
    #[default]
    Smart,
    Ask,
}
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Initial {
    #[default]
    Merge,
    ReplaceRemote,
    ReplaceLocal,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub enabled: BTreeSet<Category>,
    pub mode: Mode,
    pub strategy: Strategy,
    pub paused: bool,
    pub encrypt: bool,
    pub settle_seconds: u32,
    pub poll_seconds: u32,
    pub position_seconds: u32,
    pub retention: Retention,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            enabled: Category::ALL
                .into_iter()
                .filter(|c| !matches!(c, Category::Queue | Category::Notifications))
                .collect(),
            mode: Mode::Background,
            strategy: Strategy::Smart,
            paused: false,
            encrypt: true,
            settle_seconds: 5,
            poll_seconds: 120,
            position_seconds: 30,
            retention: Retention::default(),
        }
    }
}

#[derive(Clone, Copy, Serialize, Deserialize)]
pub struct Retention {
    pub daily: u16,
    pub weekly: u16,
    pub monthly: u16,
}
impl Default for Retention {
    fn default() -> Self {
        Self {
            daily: 7,
            weekly: 4,
            monthly: 3,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Backup {
    pub id: String,
    pub created: DateTime<Utc>,
    pub device: String,
    pub version: String,
    pub bytes: u64,
    pub manual: bool,
}

impl Retention {
    /// Called only after committing a new automatic copy. Keep the latest
    /// representative for each calendar bucket, including across year changes.
    pub fn keep(&self, now: DateTime<Utc>, copies: &[Backup]) -> BTreeSet<String> {
        let mut keep = BTreeSet::new();
        let mut buckets = BTreeMap::new();
        for copy in copies {
            if copy.manual || copy.created > now {
                keep.insert(copy.id.clone());
                continue;
            }
            let day = copy.created.date_naive();
            let today = now.date_naive();
            let days = (today - day).num_days();
            let weeks = (days + i64::from(day.weekday().num_days_from_monday())
                - i64::from(today.weekday().num_days_from_monday()))
                / 7;
            let months = i64::from(today.year() - day.year()) * 12 + i64::from(today.month())
                - i64::from(day.month());
            for (bucket, age, limit) in [
                ('d', days, self.daily),
                ('w', weeks, self.weekly),
                ('m', months, self.monthly),
            ] {
                if age < i64::from(limit) {
                    let entry = buckets.entry((bucket, age)).or_insert(copy);
                    if (copy.created, &copy.id) > (entry.created, &entry.id) {
                        *entry = copy;
                    }
                }
            }
        }
        keep.extend(buckets.values().map(|copy| copy.id.clone()));
        if let Some(newest) = copies
            .iter()
            .filter(|c| !c.manual && c.created <= now)
            .max_by_key(|c| c.created)
        {
            keep.insert(newest.id.clone());
        }
        keep
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retention_is_order_independent_and_preserves_manual_copies() {
        let now = DateTime::parse_from_rfc3339("2026-01-03T09:00:00Z")
            .unwrap()
            .to_utc();
        let mut copies: Vec<_> = [0, 1, 6, 7, 8, 31, 40, 58, 150, 500]
            .into_iter()
            .map(|days| Backup {
                id: days.to_string(),
                created: now - chrono::Duration::days(days),
                device: "Mac".into(),
                version: "2".into(),
                bytes: 4,
                manual: days == 500,
            })
            .collect();
        let policy = Retention::default();
        let keep = policy.keep(now, &copies);
        assert!(keep.contains("500") && keep.contains("40") && keep.contains("6"));
        assert!(!keep.contains("150") && !keep.contains("58") && !keep.contains("8"));
        copies.reverse();
        assert_eq!(keep, policy.keep(now, &copies));
    }
}
