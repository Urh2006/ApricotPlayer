//! Project portable fields only. Profile filenames and accepted fields are
//! local constants. A remote record can never choose a target path.
use crate::{
    Error,
    merge::{Snapshot, observe},
    policy::Category,
};
use apricot_storage::{self as storage, write_bytes_atomic};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};
use url::Url;

const SETTINGS: &str = "language results_limit audio_format video_format max_video_height autoplay_next autoplay_related player_fullscreen player_start_paused announce_play_pause announce_playback_finished enable_background_playback player_speed player_pitch speed_audio_mode show_video_details_by_default direct_link_enter_action stream_format_preference gapless_playback replaygain_mode enable_online_lyrics resume_playback show_resume_in_menu speed_step pitch_step speed_pitch_hold_delay_ms speed_pitch_hold_interval_ms pitch_mode ask_download_location_each_time quiet_downloads keep_playlist_order audio_quality seek_seconds custom_seek_seconds open_file_mode sponsorblock_remove embed_chapters video_playlist_link_choice announcement_verbosity volume_step default_volume volume_boost_by_default write_thumbnail write_description write_info_json write_subtitles auto_subtitles subtitle_languages embed_metadata embed_thumbnail restrict_filenames open_folder_after_download popup_when_download_complete popup_when_conversion_complete confirm_before_download subscription_check_enabled subscription_check_interval_hours subscription_notifications spotify_subscription_check_enabled spotify_follow_playlists spotify_subscription_notifications enable_trending enable_history enable_podcasts_rss show_shortcuts_in_labels podcast_search_provider podcast_search_country podcast_search_limit rss_max_items rss_refresh_on_startup rss_auto_refresh_enabled rss_refresh_interval_hours history_limit";
const EQ: &str = "global_equalizer_enabled global_equalizer_preset global_equalizer_gains equalizer_preset_gains equalizer_custom_names equalizer_db_range equalizer_clipping_protection bass_boost_intensity equalizer_advanced_v1 audio_processing_v1";
const MEDIA: &str = "kind title channel duration duration_seconds url webpage_url video_id spotify_uri episode_id channel_id";
const MAX: u64 = 64 * 1024 * 1024;

#[derive(Clone, Copy)]
struct Part {
    category: Category,
    file: &'static str,
    section: &'static str,
}
fn parts() -> Vec<Part> {
    use Category as C;
    [
        (C::Settings, "settings.json", ""),
        (C::Equalizer, "settings.json", ""),
        (C::Shortcuts, "settings.json", ""),
        (C::MainMenu, "settings.json", ""),
        (C::Positions, "playback_positions.json", ""),
        (C::Favorites, "favorites.json", ""),
        (C::Bookmarks, "bookmarks.json", ""),
        (C::History, "history.json", ""),
        (C::Playlists, "playlists.json", ""),
        (C::Subscriptions, "subscriptions.json", ""),
        (C::Podcasts, "rss_feeds.json", ""),
        (C::Queue, "playback_queue.json", ""),
        (C::Notifications, "notifications.json", ""),
        (C::Stations, "radio.json", "favorites"),
        (C::Stations, "radio.json", "my_stations"),
        (C::Stations, "iptv-sources.json", ""),
    ]
    .into_iter()
    .map(|(category, file, section)| Part {
        category,
        file,
        section,
    })
    .collect()
}
fn fields(category: Category) -> &'static str {
    match category {
        Category::Settings => SETTINGS,
        Category::Shortcuts => "keyboard_shortcuts",
        Category::MainMenu => "main_menu_hidden_actions",
        Category::Equalizer => EQ,
        _ => "",
    }
}
fn digest(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}
fn public_url(text: &str) -> bool {
    if text.starts_with("spotify:") {
        return text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b':');
    }
    let Ok(url) = Url::parse(text) else {
        return false;
    };
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return false;
    }
    if url.host_str().is_none_or(|s| {
        s == "localhost" || s.rsplit_once('.').is_some_and(|(_, tld)| tld == "local")
    }) {
        return false;
    }
    if matches!(url.host(), Some(url::Host::Ipv4(_) | url::Host::Ipv6(_))) {
        return false;
    }
    if url.query().is_some()
        && !(matches!(
            url.host_str(),
            Some(
                "youtube.com"
                    | "www.youtube.com"
                    | "m.youtube.com"
                    | "youtu.be"
                    | "music.youtube.com"
                    | "open.spotify.com"
            )
        ) && url.query_pairs().all(|(k, _)| {
            matches!(
                k.as_ref(),
                "v" | "list" | "t" | "index" | "si" | "start" | "feature"
            )
        }))
    {
        return false;
    }
    if matches!(
        url.path().split('/').nth(1),
        Some("live" | "series" | "movie" | "get.php" | "player_api.php" | "xmltv.php")
    ) {
        return false;
    }
    // The Xtream form `/live/USER/PASS/123.ts` at any depth, as
    // `apricot_core::media::url_carries_login` treats it.
    let segments: Vec<_> = url.path().split('/').skip(1).collect();
    !segments.iter().enumerate().any(|(index, segment)| {
        matches!(*segment, "live" | "movie" | "series" | "timeshift") && segments.len() >= index + 4
    })
}
fn pick(value: &Value, keys: &str) -> Option<Value> {
    let obj = value.as_object()?;
    let mut result = json!({});
    for key in keys.split_ascii_whitespace() {
        let Some(v) = obj.get(key) else { continue };
        if v.is_object() || v.is_array() {
            return None;
        }
        if let Some(s) = v.as_str() {
            if s.starts_with('/')
                || s.starts_with('\\')
                || s.as_bytes().get(1) == Some(&b':')
                || s.contains("file://")
                || (s.contains("://") && !public_url(s))
            {
                return None;
            }
            if matches!(
                key,
                "url" | "webpage_url" | "address" | "epg_address" | "url_resolved"
            ) && !s.is_empty()
                && !public_url(s)
            {
                return None;
            }
        }
        result[key] = v.clone();
    }
    Some(result)
}

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Mappings {
    pub folders: BTreeMap<String, PathBuf>,
    pub files: BTreeMap<String, PathBuf>,
}
impl Mappings {
    fn reference(&self, path: &Path) -> Option<String> {
        if let Some((id, _)) = self.files.iter().find(|(_, p)| p.as_path() == path) {
            return Some(id.clone());
        }
        let (alias, relative) = self
            .folders
            .iter()
            .find_map(|(alias, root)| Some((alias, path.strip_prefix(root).ok()?)))?;
        let relative = relative.to_str()?.replace('\\', "/");
        Some(format!("{alias}/{relative}"))
    }
    fn resolve(&self, id: &str) -> Option<PathBuf> {
        if let Some(path) = self.files.get(id) {
            return Some(path.clone());
        }
        let (alias, relative) = id.split_once('/')?;
        if relative
            .split('/')
            .any(|p| p.is_empty() || p == "." || p == ".." || p.contains(['\\', ':', '\0']))
        {
            return None;
        }
        let root = self.folders.get(alias)?.canonicalize().ok()?;
        let file = root.join(relative).canonicalize().ok()?;
        (file.starts_with(root) && file.is_file()).then_some(file)
    }
    fn media(&self, value: &Value) -> Option<Value> {
        // The title comes from the reference alone, so a row this device
        // shows as unavailable projects exactly as the device with the file
        // sent it and is never taken for an edit.
        if let Some(reference) = value.get("apricot_sync_file").and_then(Value::as_str) {
            return Some(json!({"apricot_sync_file":reference,"title":file_title(reference)}));
        }
        if let Some(path) = value["local_path"]
            .as_str()
            .or_else(|| value["url"].as_str().filter(|s| Path::new(s).is_absolute()))
        {
            let file = Path::new(path);
            let name = file.file_name()?.to_str()?;
            let reference = self
                .reference(file)
                .unwrap_or_else(|| format!("unmapped/{}/{}", digest(path.as_bytes()), name));
            return Some(json!({"apricot_sync_file":reference,"title":file_title(&reference)}));
        }
        let item = pick(value, MEDIA)?;
        if !public_url(item["url"].as_str().or(item["webpage_url"].as_str())?) {
            return None;
        }
        Some(item)
    }
    fn materialize(&self, value: &mut Value) {
        if let Some(id) = value["apricot_sync_file"].as_str() {
            let name = file_title(id);
            let (title, path, url) = if let Some(file) = self.resolve(id) {
                (name.to_owned(), json!(file), Some(json!(file)))
            } else {
                (
                    format!("[Unavailable] {name}"),
                    json!(format!("apricot-unavailable-{}", digest(id.as_bytes()))),
                    None,
                )
            };
            // Keep event metadata and other local fields when a mapping changes.
            value["kind"] = json!("local_file");
            value["title"] = title.into();
            value["local_path"] = path;
            if let Some(url) = url {
                value["url"] = url;
            } else if let Some(row) = value.as_object_mut() {
                row.remove("url");
            }
        }
        for key in ["media", "item"] {
            if let Some(inner) = value.get_mut(key) {
                self.materialize(inner);
            }
        }
        if let Some(items) = value.get_mut("items").and_then(Value::as_array_mut) {
            for item in items {
                self.materialize(item);
            }
        }
    }
    fn project(&self, part: Part, value: &Value) -> Option<Value> {
        use Category as C;
        match part.category {
            C::Favorites | C::Queue => self.media(value),
            C::History => {
                let mut event = self.media(value)?;
                let fields = pick(value, "timestamp action")?;
                event.as_object_mut()?.extend(fields.as_object()?.clone());
                Some(event)
            }
            C::Playlists => {
                let mut v = pick(value, "title created_at updated_at")?;
                v["items"] = Value::Array(
                    value["items"]
                        .as_array()?
                        .iter()
                        .map(|i| self.media(i))
                        .collect::<Option<Vec<_>>>()?,
                );
                Some(v)
            }
            C::Bookmarks => {
                let mut v = pick(value, "id name position end_position created_at updated_at")?;
                v["media"] = self.media(value.get("media").unwrap_or(value))?;
                Some(v)
            }
            C::Subscriptions | C::Podcasts => {
                pick(value, "url title category speed_preset created_at")
            }
            C::Notifications => {
                if value["kind"] == "drive_sync" {
                    return None;
                }
                let mut v = pick(value, "kind title message timestamp read is_read")?;
                let item = &value["item"];
                if !item.is_null() && item.as_object().is_none_or(|o| !o.is_empty()) {
                    v["item"] = self.media(item)?;
                }
                Some(v)
            }
            C::Stations if part.section.is_empty() => {
                if value["kind"] != "Playlist"
                    || ["protected_credentials", "protected_epg"]
                        .iter()
                        .any(|k| value[k].as_str().is_some_and(|s| !s.is_empty()))
                {
                    return None;
                }
                pick(value, "id name kind address epg_address prefer_hls")
            }
            C::Stations => pick(
                value,
                "stationuuid name url url_resolved country countrycode language codec bitrate",
            ),
            _ => None,
        }
    }
}

fn file_title(reference: &str) -> &str {
    reference.rsplit('/').next().unwrap_or_default()
}
pub(crate) fn playlist_id(title: &str) -> String {
    format!(":{}", digest(title.as_bytes()))
}
fn identity(part: Part, v: &Value) -> Option<String> {
    use Category as C;
    let key = match part.category {
        C::Playlists => "title",
        C::Bookmarks => "id",
        C::Stations if part.section.is_empty() => "id",
        C::Notifications => {
            let id = serde_json::to_string(&json!([v["kind"], v["timestamp"], v["title"]])).ok()?;
            return Some(format!("{}:{}", part.section, digest(id.as_bytes())));
        }
        _ => "url",
    };
    let id = v[key]
        .as_str()
        .or(v["webpage_url"].as_str())
        .or(v["apricot_sync_file"].as_str())?;
    if id.is_empty() {
        return None;
    }
    Some(format!("{}:{}", part.section, digest(id.as_bytes())))
}

type Data = BTreeMap<String, Value>;
#[derive(Default)]
pub struct Profile {
    raw: BTreeMap<String, Option<Vec<u8>>>,
    docs: Data,
    portable: BTreeMap<Category, Data>,
    pub snapshot: Snapshot,
}
fn read(path: &Path) -> Result<Option<Vec<u8>>, Error> {
    match fs::metadata(path) {
        Ok(meta) if meta.len() <= MAX && meta.is_file() && !path.is_symlink() => {
            Ok(Some(fs::read(path)?))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        _ => Err(Error::Local),
    }
}
impl Profile {
    /// # Errors
    /// Fails when a profile file cannot be read, parsed, validated or written.
    #[allow(clippy::too_many_lines)] // One pass over the profile files.
    pub fn load(
        root: &Path,
        enabled: &BTreeSet<Category>,
        base: &Snapshot,
        device: &str,
        at: i64,
        maps: &Mappings,
    ) -> Result<Self, Error> {
        let mut profile = Self::default();
        // A change is dated by its file, not by the sync that sends it, so
        // the latest listen wins even when a device syncs late.
        let mut stamps = BTreeMap::<Category, i64>::new();
        let mut absent = Vec::new();
        for part in parts()
            .into_iter()
            .filter(|p| enabled.contains(&p.category))
        {
            let path = root.join(part.file);
            if let Some(modified) = fs::metadata(&path)
                .and_then(|m| m.modified())
                .ok()
                .map(|t| chrono::DateTime::<chrono::Utc>::from(t).timestamp_millis())
            {
                let stamp = stamps.entry(part.category).or_insert(i64::MIN);
                *stamp = (*stamp).max(modified.min(at));
            }
            if !profile.raw.contains_key(part.file) {
                let bytes = read(&path)?;
                let value = if let Some(bytes) = &bytes {
                    serde_json::from_slice(bytes)?
                } else if matches!(
                    part.file,
                    "settings.json" | "playback_positions.json" | "radio.json"
                ) {
                    json!({})
                } else {
                    json!([])
                };
                profile.raw.insert(part.file.into(), bytes);
                profile.docs.insert(part.file.into(), value);
            }
            let doc = &profile.docs[part.file];
            let out = profile.portable.entry(part.category).or_default();
            if part.file == "settings.json" || part.category == Category::Positions {
                for (key, v) in doc.as_object().ok_or(Error::Invalid)? {
                    if allowed(part.category, key, v) {
                        out.insert(key.clone(), v.clone());
                    }
                }
            } else {
                let Some(rows) = rows(doc, part)?.filter(|_| profile.raw[part.file].is_some())
                else {
                    absent.push(part);
                    continue;
                };
                if part.category == Category::Queue {
                    if let Some(queue) = rows
                        .iter()
                        .map(|v| maps.media(v))
                        .collect::<Option<Vec<_>>>()
                    {
                        out.insert("queue".into(), Value::Array(queue));
                    } else {
                        profile.portable.remove(&part.category);
                    }
                    continue;
                }
                for row in rows {
                    if let Some(v) = maps.project(part, row) {
                        if let Some(id) = identity(part, &v) {
                            out.entry(id).or_insert(v);
                        }
                    } else if let Some(id) = identity(part, row)
                        && let Some(value) = base
                            .get(&part.category)
                            .and_then(|records| records.get(&id))
                            .and_then(|record| record.value.clone())
                    {
                        // A row that can no longer sync as it is now, such
                        // as a playlist with a private address, is not a
                        // deletion: it keeps what was synced from it.
                        out.entry(id).or_insert(value);
                    }
                }
            }
        }
        for (&cat, values) in &profile.portable {
            let at = stamps
                .get(&cat)
                .copied()
                .filter(|&s| s > i64::MIN)
                .unwrap_or(at);
            let previous = base.get(&cat).cloned().unwrap_or_default();
            // A missing station file or section is not a list of
            // deletions: what was synced from it stays, and the next write
            // puts it back on disk.
            let mut values = values.clone();
            for part in absent.iter().filter(|p| p.category == cat) {
                let prefix = format!("{}:", part.section);
                for (id, record) in &previous {
                    if let Some(value) = &record.value
                        && id.starts_with(&prefix)
                    {
                        values.entry(id.clone()).or_insert_with(|| value.clone());
                    }
                }
            }
            if previous.values().any(|r| r.value.is_some())
                && parts().iter().any(|p| {
                    p.category == cat
                        && profile.raw[p.file].is_none()
                        && !matches!(cat, Category::Stations)
                })
            {
                return Err(Error::Local);
            }
            profile
                .snapshot
                .insert(cat, observe(&previous, values, device, at));
        }
        Ok(profile)
    }

    /// # Errors
    /// Fails when a profile file cannot be read, parsed, validated or written.
    #[allow(clippy::too_many_lines)] // One branch per profile file shape.
    pub fn prepare(&self, next: &Snapshot, maps: &Mappings) -> Result<Changes, Error> {
        let mut docs = self.docs.clone();
        for part in parts() {
            let Some(before) = self.portable.get(&part.category) else {
                continue;
            };
            let Some(records) = next.get(&part.category) else {
                continue;
            };
            let mut after: Data = records
                .iter()
                .filter_map(|(id, r)| Some((id.clone(), r.value.clone()?)))
                .collect();
            if before == &after {
                continue;
            }
            let doc = docs.get_mut(part.file).ok_or(Error::Invalid)?;
            if part.file == "settings.json" || part.category == Category::Positions {
                let obj = doc.as_object_mut().ok_or(Error::Invalid)?;
                for id in before.keys() {
                    if !after.contains_key(id) {
                        obj.remove(id);
                    }
                }
                for (id, v) in after {
                    if !allowed(part.category, &id, &v) {
                        return Err(Error::Invalid);
                    }
                    obj.insert(id, v);
                }
                continue;
            }
            if part.category == Category::Queue {
                let q = after.remove("queue").ok_or(Error::Invalid)?;
                for v in q.as_array().ok_or(Error::Invalid)? {
                    if maps.media(v).as_ref() != Some(v) {
                        return Err(Error::Invalid);
                    }
                }
                *doc = q;
                continue;
            }
            let mut kept = Vec::new();
            for row in rows(doc, part)?.into_iter().flatten() {
                let Some(v) = maps.project(part, row) else {
                    // A row that cannot sync as it is now stays as it is,
                    // even when another device edited or deleted the synced
                    // version: replacing it would drop its private entries.
                    // Its synced version is never added beside it.
                    if let Some(id) = identity(part, row) {
                        after.remove(&id);
                    }
                    kept.push(row.clone());
                    continue;
                };
                let Some(id) = identity(part, &v) else {
                    kept.push(row.clone());
                    continue;
                };
                if !after.contains_key(&id)
                    && before.contains_key(&id)
                    && records.get(&id).is_none_or(|r| r.value.is_none())
                {
                    continue;
                }
                let mut row = row.clone();
                if let Some(item) = after.remove(&id)
                    && before.get(&id) != Some(&item)
                {
                    validate(part, &id, &item, maps)?;
                    if matches!(part.category, Category::Subscriptions | Category::Podcasts) {
                        row.as_object_mut()
                            .ok_or(Error::Invalid)?
                            .extend(item.as_object().ok_or(Error::Invalid)?.clone());
                    } else {
                        row = item;
                    }
                }
                kept.push(row);
            }
            let mut added = vec![];
            for (id, item) in after {
                if !id.starts_with(&format!("{}:", part.section)) {
                    continue;
                }
                validate(part, &id, &item, maps)?;
                added.push(item);
            }
            added.sort_by_key(|v| {
                std::cmp::Reverse(
                    identity(part, v)
                        .and_then(|key| records.get(&key))
                        .map(|r| r.changed_ms),
                )
            });
            added.extend(kept);
            if part.category == Category::History {
                // Replaying an existing item moves it to the front, too.
                let time = |row: &Value| row["timestamp"].as_f64().unwrap_or_default();
                added.sort_by(|a, b| time(b).total_cmp(&time(a)));
            }
            if part.section.is_empty() {
                *doc = Value::Array(added);
            } else {
                doc[part.section] = Value::Array(added);
            }
        }
        // Mappings and file availability are local. A portable record can be
        // identical while its playable path changes, including in a queue.
        for part in parts() {
            if matches!(
                part.category,
                Category::Favorites
                    | Category::History
                    | Category::Queue
                    | Category::Bookmarks
                    | Category::Playlists
                    | Category::Notifications
            ) && next.contains_key(&part.category)
                && self.portable.contains_key(&part.category)
                && let Some(rows) = docs.get_mut(part.file).and_then(Value::as_array_mut)
            {
                for row in rows {
                    maps.materialize(row);
                }
            }
        }
        let mut changes = Changes::default();
        for (name, doc) in docs {
            if doc != self.docs[&name] {
                changes.files.insert(
                    name.clone(),
                    (self.raw[&name].clone(), serde_json::to_vec_pretty(&doc)?),
                );
            }
        }
        Ok(changes)
    }
}

fn rows(doc: &Value, part: Part) -> Result<Option<&Vec<Value>>, Error> {
    let value = if part.section.is_empty() {
        doc
    } else {
        let obj = doc.as_object().ok_or(Error::Invalid)?;
        let Some(section) = obj.get(part.section) else {
            return Ok(None);
        };
        section
    };
    value.as_array().map(Some).ok_or(Error::Invalid)
}
fn allowed(category: Category, key: &str, v: &Value) -> bool {
    if category == Category::Positions {
        return public_url(key)
            && v.as_f64()
                .or_else(|| v.as_str()?.parse().ok())
                .is_some_and(|n| n.is_finite() && n >= 0.);
    }
    fields(category).split_ascii_whitespace().any(|k| k == key)
}
fn validate(part: Part, id: &str, item: &Value, maps: &Mappings) -> Result<(), Error> {
    if identity(part, item).as_deref() != Some(id)
        || maps.project(part, item).as_ref() != Some(item)
    {
        return Err(Error::Invalid);
    }
    Ok(())
}
#[derive(Default)]
pub struct Changes {
    files: BTreeMap<String, (Option<Vec<u8>>, Vec<u8>)>,
}
impl Changes {
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.files.keys().map(String::as_str)
    }
    /// # Errors
    /// Fails when a profile file cannot be read, parsed, validated or written.
    pub fn verify(&self, root: &Path) -> Result<(), Error> {
        for (file, (previous, _)) in &self.files {
            if &read(&root.join(file))? != previous {
                return Err(Error::Changed);
            }
        }
        Ok(())
    }
    /// # Errors
    /// Fails when a profile file cannot be read, parsed, validated or written.
    pub fn validate(&self, root: &Path) -> Result<(), Error> {
        let staging = tempfile::tempdir_in(root)?;
        for (name, (_, bytes)) in &self.files {
            let path = staging.path().join(name);
            fs::write(&path, bytes)?;
            let ok = match name.as_str() {
                "settings.json" => {
                    serde_json::from_slice::<storage::SettingsDocument>(bytes).is_ok()
                }
                "playback_queue.json" => storage::PlaybackQueueFile::new(path).load().is_ok(),
                "favorites.json" | "history.json" => {
                    storage::MediaListFile::new(path).load().is_ok()
                }
                "bookmarks.json" => storage::BookmarkFile::new(path).load().is_ok_and(|v| {
                    serde_json::from_slice::<Vec<Value>>(bytes)
                        .is_ok_and(|rows| rows.len() == v.len())
                }),
                "playlists.json" => storage::UserPlaylistFile::new(path).load().is_ok(),
                "subscriptions.json" => storage::SubscriptionFile::new(path).load().is_ok(),
                "rss_feeds.json" => storage::RssFeedFile::new(path).load().is_ok(),
                "notifications.json" => storage::NotificationFile::new(path).load().is_ok(),
                "playback_positions.json" => {
                    storage::PlaybackPositionFile::new(path).load().is_ok()
                }
                "radio.json" => {
                    serde_json::from_slice::<apricot_platform::radio::RadioLibrary>(bytes).is_ok()
                }
                "iptv-sources.json" => {
                    serde_json::from_slice::<Vec<apricot_platform::iptv::IptvSource>>(bytes).is_ok()
                }
                _ => false,
            };
            if !ok {
                return Err(Error::Invalid);
            }
        }
        Ok(())
    }
    /// Run on the UI thread after rechecking the file images captured by the worker.
    ///
    /// # Errors
    /// Fails when a profile file cannot be read, parsed, validated or written.
    pub fn apply(&self, root: &Path) -> Result<(), Error> {
        self.verify(root)?;
        let mut done = Vec::<&str>::new();
        for (name, (_, bytes)) in &self.files {
            if write_bytes_atomic(&root.join(name), bytes).is_err() {
                for undo in done.into_iter().rev() {
                    let path = root.join(undo);
                    if let Some(original) = &self.files[undo].0 {
                        write_bytes_atomic(&path, original).map_err(|_| Error::Local)?;
                    } else {
                        fs::remove_file(path)?;
                    }
                }
                return Err(Error::Local);
            }
            done.push(name);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_list(path: &Path) -> Value {
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    }

    #[test]
    fn new_mappings_resolve_unchanged_files_without_creating_remote_edits() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = root.join("history.json");
        let file = root.join("song.mp3");
        fs::write(&file, b"").unwrap();
        let item = json!({"title":"song.mp3", "apricot_sync_file":"music/song.mp3",
                          "timestamp":3.5, "action":"play"});
        fs::write(&path, json!([item]).to_string()).unwrap();
        fs::write(
            root.join("playlists.json"),
            json!([{"title":"songs","items":[item]}]).to_string(),
        )
        .unwrap();
        fs::write(root.join("playback_queue.json"), json!([item]).to_string()).unwrap();
        let categories = BTreeSet::from([Category::History, Category::Playlists, Category::Queue]);
        let mut maps = Mappings::default();
        let load = |maps: &Mappings, base: &Snapshot| {
            Profile::load(root, &categories, base, "here", 10, maps).unwrap()
        };
        let original = load(&maps, &Snapshot::new());
        let base = &original.snapshot;
        original.prepare(base, &maps).unwrap().apply(root).unwrap();
        assert!(
            read_list(&path)[0]["local_path"]
                .as_str()
                .unwrap()
                .starts_with("apricot-unavailable-")
        );
        maps.folders.insert("music".into(), root.to_owned());
        let profile = load(&maps, base);
        assert_eq!(&profile.snapshot, base);
        let changes = profile.prepare(base, &maps).unwrap();
        changes.validate(root).unwrap();
        changes.apply(root).unwrap();
        let resolved = json!(file.canonicalize().unwrap());
        let history = read_list(&path);
        assert_eq!(history[0]["local_path"], resolved);
        assert_eq!(history[0]["action"], "play");
        assert_eq!(history[0]["timestamp"], 3.5);
        assert_eq!(
            read_list(&root.join("playlists.json"))[0]["items"][0]["url"],
            resolved
        );
        assert_eq!(
            read_list(&root.join("playback_queue.json"))[0]["url"],
            resolved
        );
        let after = load(&maps, base);
        assert_eq!(&after.snapshot, base);
        assert_eq!(after.prepare(base, &maps).unwrap().names().count(), 0);
        maps.folders.clear();
        after.prepare(base, &maps).unwrap().apply(root).unwrap();
        assert!(read_list(&path)[0].get("url").is_none());
    }

    #[test]
    fn history_preserves_events_and_moves_replayed_media_to_the_front() {
        let source = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        let maps = Mappings::default();
        let enabled = BTreeSet::from([Category::History, Category::Favorites]);
        let load = |root: &Path, base: &Snapshot| {
            Profile::load(root, &enabled, base, "device", 10, &maps).unwrap()
        };
        let event = |id: &str, time: f64, action: &str| {
            json!({
                "kind":"youtube", "title":id, "url":format!("https://www.youtube.com/watch?v={id}"),
                "timestamp":time, "action":action
            })
        };
        let first = event("a", 1.5, "play");
        let second = event("b", 2.5, "play");
        let history = source.path().join("history.json");
        let dest = target.path().join("history.json");
        let initial = json!([second, first]);
        fs::write(&history, initial.to_string()).unwrap();
        fs::write(source.path().join("favorites.json"), initial.to_string()).unwrap();
        let base = load(source.path(), &Snapshot::new()).snapshot;
        let empty = load(target.path(), &Snapshot::new());
        let changes = empty.prepare(&base, &maps).unwrap();
        changes.validate(target.path()).unwrap();
        changes.apply(target.path()).unwrap();
        assert_eq!(read_list(&dest), initial);
        assert!(
            read_list(&target.path().join("favorites.json"))[0]
                .get("action")
                .is_none()
        );
        let replay = json!([event("a", 3.5, "download"), second]);
        fs::write(&history, replay.to_string()).unwrap();
        let next = load(source.path(), &base).snapshot;
        assert_ne!(base[&Category::History], next[&Category::History]);
        let changes = load(target.path(), &base).prepare(&next, &maps).unwrap();
        changes.apply(target.path()).unwrap();
        assert_eq!(read_list(&dest), replay);
    }

    #[test]
    fn addresses_with_iptv_logins_never_sync() {
        for private in [
            "http://tv.example.com/live/user/pass/1.ts",
            "http://tv.example.com/iptv/live/user/pass/1.ts",
            "http://tv.example.com/timeshift/user/pass/60/2024/1.ts",
            "http://tv.example.com/get.php",
            "http://user:pass@tv.example.com/stream",
        ] {
            assert!(!public_url(private), "{private}");
        }
        for public in [
            "https://www.youtube.com/watch?v=abc",
            "https://example.com/podcast/feed.xml",
        ] {
            assert!(public_url(public), "{public}");
        }
    }
}
