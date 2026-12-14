//! Canonical action and shortcut catalog.

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ActionId(pub &'static str);

impl ActionId {
    pub const fn as_str(self) -> &'static str {
        self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ActionScope {
    Global,
    List,
    Player,
    Dialog,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RepeatPolicy {
    None,
    Controlled,
    Native,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ActionDefinition {
    pub id: ActionId,
    pub label_key: &'static str,
    pub default_windows_shortcut: &'static str,
    pub scopes: &'static [ActionScope],
    pub repeat: RepeatPolicy,
}

impl ActionDefinition {
    /// The platform's default logical chord. Explicit custom values remain
    /// separate; macOS stores Command with the logical Ctrl name.
    pub fn default_shortcut(&self) -> &'static str {
        if cfg!(target_os = "macos") {
            macos_default_shortcut(self.id.as_str()).unwrap_or(self.default_windows_shortcut)
        } else {
            self.default_windows_shortcut
        }
    }
}

/// macOS defaults that differ from Windows: there Command takes the place of
/// Ctrl, and these Windows chords would be system shortcuts.
pub fn macos_default_shortcut(id: &str) -> Option<&'static str> {
    match id {
        // Command+Space opens Spotlight.
        "background_play_pause" => Some("Ctrl+Shift+Space"),
        // Command+Option+Shift+Q logs out of macOS at once, without asking.
        "spotify_queue" => Some("Ctrl+Alt+Shift+U"),
        // Command+Shift+Q opens the macOS log out dialog (beta 17).
        "add_to_playback_queue" => Some("Ctrl+Shift+Enter"),
        // Command+Option+D turns Dock hiding on and off (beta 17).
        "open_current_downloads" => Some("Ctrl+Alt+J"),
        // Command+Shift+3 to 6 take screenshots, so the jumps to 15 to 95
        // percent use Command+Option there.
        "player_jump_15" => Some("Ctrl+Alt+1"),
        "player_jump_25" => Some("Ctrl+Alt+2"),
        "player_jump_35" => Some("Ctrl+Alt+3"),
        "player_jump_45" => Some("Ctrl+Alt+4"),
        "player_jump_55" => Some("Ctrl+Alt+5"),
        "player_jump_65" => Some("Ctrl+Alt+6"),
        "player_jump_75" => Some("Ctrl+Alt+7"),
        "player_jump_85" => Some("Ctrl+Alt+8"),
        "player_jump_95" => Some("Ctrl+Alt+9"),
        // Command+M minimizes the window.
        "player_silence_toggle" => Some("Ctrl+Alt+Shift+N"),
        _ => None,
    }
}

/// Player actions only for a playing Spotify song (beta 17). While one
/// plays, they take their chord before the other player actions.
pub const SPOTIFY_PLAYER_ACTIONS: [&str; 2] = ["spotify_first_track", "spotify_last_track"];

/// Player actions that never act on a Spotify song.
const NEVER_FOR_SPOTIFY: [&str; 1] = ["player_next_related"];

/// Two actions may share one chord when one only acts on a Spotify song and
/// the other never does: `Ctrl+Shift+PageDown` is the next related video on
/// `YouTube` and the last song of a Spotify list.
pub fn actions_may_share_a_chord(first: &str, second: &str) -> bool {
    let pair = |spotify: &str, other: &str| {
        SPOTIFY_PLAYER_ACTIONS.contains(&spotify) && NEVER_FOR_SPOTIFY.contains(&other)
    };
    pair(first, second) || pair(second, first)
}

const GLOBAL: &[ActionScope] = &[ActionScope::Global];
const LIST: &[ActionScope] = &[ActionScope::List];
const PLAYER: &[ActionScope] = &[ActionScope::Player];
const LIST_PLAYER: &[ActionScope] = &[ActionScope::List, ActionScope::Player];
const LIST_PLAYER_DIALOG: &[ActionScope] =
    &[ActionScope::List, ActionScope::Player, ActionScope::Dialog];

macro_rules! action {
    ($id:literal, $shortcut:literal, $scopes:expr) => {
        ActionDefinition {
            id: ActionId($id),
            label_key: concat!("shortcut_", $id),
            default_windows_shortcut: $shortcut,
            scopes: $scopes,
            repeat: RepeatPolicy::None,
        }
    };
    ($id:literal, $shortcut:literal, $scopes:expr, $repeat:ident) => {
        ActionDefinition {
            id: ActionId($id),
            label_key: concat!("shortcut_", $id),
            default_windows_shortcut: $shortcut,
            scopes: $scopes,
            repeat: RepeatPolicy::$repeat,
        }
    };
}

pub const ACTIONS: &[ActionDefinition] = &[
    action!("open_main_menu", "Ctrl+Alt+M", GLOBAL),
    action!("open_search", "Ctrl+Alt+Y", GLOBAL),
    action!("open_audiovault", "Ctrl+Alt+A", GLOBAL),
    action!("open_play_from_folder", "Ctrl+Alt+O", GLOBAL),
    action!("open_play_file", "Ctrl+Alt+I", GLOBAL),
    action!("open_direct_link", "Ctrl+Alt+L", GLOBAL),
    action!("open_favorites", "Ctrl+Alt+F", GLOBAL),
    action!("open_bookmarks", "Ctrl+Alt+K", GLOBAL),
    action!("open_playlists", "Ctrl+Alt+P", GLOBAL),
    action!("open_subscriptions", "Ctrl+Alt+B", GLOBAL),
    action!("open_current_downloads", "Ctrl+Alt+D", GLOBAL),
    action!("open_history", "Ctrl+Alt+H", GLOBAL),
    action!("open_podcasts_rss", "Ctrl+Alt+R", GLOBAL),
    action!("open_settings", "Ctrl+Alt+S", GLOBAL),
    action!("open_action_finder", "Ctrl+Shift+J", GLOBAL),
    action!("background_play_pause", "Ctrl+Space", GLOBAL),
    action!("copy_diagnostic_report", "Ctrl+Alt+Shift+D", GLOBAL),
    action!("download_audio", "Ctrl+Shift+A", LIST_PLAYER),
    action!("download_video", "Ctrl+Shift+D", LIST_PLAYER),
    action!("subscribe_channel", "Ctrl+Shift+S", LIST),
    action!("unsubscribe_channel", "Ctrl+Shift+U", LIST),
    action!("open_channel", "Ctrl+Shift+O", LIST_PLAYER),
    action!("queue_audio", "Shift+A", LIST),
    action!("result_column_previous", "Ctrl+Alt+Left", LIST),
    action!("result_column_next", "Ctrl+Alt+Right", LIST),
    action!("add_to_playback_queue", "Ctrl+Shift+Q", LIST_PLAYER),
    action!(
        "remove_from_playback_queue",
        "Ctrl+Shift+Delete",
        LIST_PLAYER
    ),
    action!("open_playback_queue", "Ctrl+Alt+Q", GLOBAL),
    action!("create_playlist", "Ctrl+Shift+N", LIST),
    action!("add_favorite", "Ctrl+F", LIST_PLAYER),
    action!("remove_favorite", "Ctrl+Shift+F", LIST_PLAYER),
    action!("add_to_playlist", "Ctrl+P", LIST_PLAYER),
    action!("remove_from_playlist", "Ctrl+Shift+P", LIST_PLAYER),
    action!("copy_link", "Ctrl+L", LIST),
    action!("copy_stream_url", "Ctrl+D", LIST_PLAYER),
    action!("context_menu", "Applications", LIST_PLAYER_DIALOG),
    action!("open_selected", "Enter", LIST_PLAYER_DIALOG),
    action!("new_subscription_videos", "Ctrl+Shift+V", GLOBAL),
    action!("remove_selected", "Delete", LIST_PLAYER_DIALOG),
    action!("toggle_podcast_played", "Ctrl+Shift+X", LIST),
    action!("clear_podcast_progress", "Ctrl+Shift+R", LIST),
    action!("save_podcast_speed_preset", "Ctrl+Shift+E", LIST_PLAYER),
    action!("player_copy_link", "L", PLAYER),
    action!("player_copy_timestamp_link", "Ctrl+Shift+L", PLAYER),
    action!("player_play_pause", "Space", PLAYER),
    action!("player_time", "T", PLAYER),
    action!("player_bpm", "B", PLAYER),
    action!("player_speed_down", "S", PLAYER, Controlled),
    action!("player_speed_up", "D", PLAYER, Controlled),
    action!("player_reset_speed_pitch", "Ctrl+0", PLAYER),
    action!("player_pitch_up", "Ctrl+Up", PLAYER, Controlled),
    action!("player_pitch_down", "Ctrl+Down", PLAYER, Controlled),
    action!("player_volume_status", "V", PLAYER),
    action!("player_format_status", "F", PLAYER),
    action!("player_details", "F7", PLAYER),
    action!("player_output_devices", "O", PLAYER),
    action!("player_equalizer", "F4", PLAYER),
    action!("player_fullscreen", "F11", PLAYER),
    action!("player_replaygain", "Ctrl+Shift+G", PLAYER),
    action!("player_add_bookmark", "Ctrl+Shift+B", PLAYER),
    action!("player_bookmarks", "Ctrl+Shift+K", PLAYER),
    action!("player_chapters", "Ctrl+Shift+C", PLAYER),
    action!("player_transcript", "Ctrl+Shift+T", PLAYER),
    action!("player_lyrics", "Ctrl+Shift+Y", PLAYER),
    action!("player_comments", "Ctrl+Shift+M", PLAYER),
    action!("player_previous_chapter", "Alt+Left", PLAYER),
    action!("player_next_chapter", "Alt+Right", PLAYER),
    action!("player_edit_mode", "E", PLAYER),
    action!("player_save_edit_copy", "Ctrl+S", PLAYER),
    action!("player_replace_edit_original", "Ctrl+R", PLAYER),
    action!("player_marker_start", "LeftBracket", PLAYER),
    action!("player_marker_end", "RightBracket", PLAYER),
    action!("player_preview_marked_clip", "P", PLAYER),
    action!("player_previous", "Ctrl+PageUp", PLAYER),
    action!("player_next", "Ctrl+PageDown", PLAYER),
    action!("player_next_related", "Ctrl+Shift+PageDown", PLAYER),
    action!("player_back", "Escape", PLAYER),
    action!("player_volume_boost", "F2", PLAYER),
    action!("player_bass_boost", "F3", PLAYER),
    action!("player_repeat", "R", PLAYER),
    action!("player_shuffle", "Shift+S", PLAYER),
    action!("player_seek_back", "Left", PLAYER, Controlled),
    action!("player_seek_forward", "Right", PLAYER, Controlled),
    action!("player_seek_back_large", "Ctrl+Left", PLAYER, Controlled),
    action!(
        "player_seek_forward_large",
        "Ctrl+Right",
        PLAYER,
        Controlled
    ),
    action!(
        "player_seek_back_huge",
        "Ctrl+Shift+Left",
        PLAYER,
        Controlled
    ),
    action!(
        "player_seek_forward_huge",
        "Ctrl+Shift+Right",
        PLAYER,
        Controlled
    ),
    action!("player_seek_start", "Ctrl+Home", PLAYER),
    action!("player_seek_end", "Ctrl+End", PLAYER),
    action!("player_volume_up", "Up", PLAYER, Native),
    action!("player_volume_down", "Down", PLAYER, Native),
    // Spotify (`docs/SPOTIFY_PLAN.md` 5.2). Not in Python 1.0.21; the first
    // `PYTHON_BASELINE_ACTIONS` entries stay the Python catalog.
    action!("open_spotify", "Ctrl+Alt+C", GLOBAL),
    action!("spotify_accounts", "Ctrl+Alt+Shift+C", GLOBAL),
    action!("spotify_search", "Ctrl+Alt+Shift+Y", GLOBAL),
    action!("spotify_library", "Ctrl+Alt+Shift+L", GLOBAL),
    action!("spotify_liked_songs", "Ctrl+Alt+Shift+F", GLOBAL),
    action!("spotify_playlists", "Ctrl+Alt+Shift+P", GLOBAL),
    action!("spotify_queue", "Ctrl+Alt+Shift+Q", GLOBAL),
    action!("spotify_devices", "Ctrl+Alt+Shift+O", GLOBAL),
    action!("spotify_toggle_saved", "Ctrl+Shift+I", LIST_PLAYER),
    action!("spotify_dislike", "Ctrl+Shift+H", LIST_PLAYER),
    action!("spotify_daily_mixes", "Ctrl+Alt+Shift+M", GLOBAL),
    action!("spotify_radio", "Ctrl+Alt+Shift+R", LIST_PLAYER),
    // Beta 17: only in the shortcut editor, never as player labels.
    action!("spotify_first_track", "Ctrl+Shift+PageUp", PLAYER),
    action!("spotify_last_track", "Ctrl+Shift+PageDown", PLAYER),
    // ApricotPlayer 2.1 additions. Existing action identities and defaults stay stable.
    action!("open_sleep_timer", "Ctrl+Alt+T", GLOBAL),
    action!("cancel_sleep_timer", "Ctrl+Alt+Shift+T", GLOBAL),
    action!("sleep_timer_remaining", "Alt+Shift+T", GLOBAL),
    action!("open_radio", "Ctrl+Alt+Shift+1", GLOBAL),
    action!("open_iptv", "Ctrl+Alt+Shift+2", GLOBAL),
    action!("open_recording", "Ctrl+Alt+Shift+3", GLOBAL),
    action!("recording_start", "Ctrl+Alt+F9", GLOBAL),
    action!("recording_pause", "Ctrl+Alt+F10", GLOBAL),
    action!("recording_stop", "Ctrl+Alt+F11", GLOBAL),
    action!("open_recordings_folder", "Ctrl+Alt+Shift+F10", GLOBAL),
    action!("radio_now_playing", "Alt+Shift+N", PLAYER),
    action!("open_integrations", "Ctrl+Alt+Shift+4", GLOBAL),
    action!("player_audio_processing", "F5", PLAYER),
    action!("player_pan_left", "Alt+Shift+Left", PLAYER),
    action!("player_pan_right", "Alt+Shift+Right", PLAYER),
    action!("player_pan_status", "Alt+Shift+V", PLAYER),
    action!("player_spatial_rotate_left", "Ctrl+Alt+Shift+Left", PLAYER),
    action!(
        "player_spatial_rotate_right",
        "Ctrl+Alt+Shift+Right",
        PLAYER
    ),
    action!("player_spatial_up", "Ctrl+Alt+Shift+Up", PLAYER),
    action!("player_spatial_down", "Ctrl+Alt+Shift+Down", PLAYER),
    action!("player_audio_tracks", "Alt+A", PLAYER),
    action!("player_audio_track_next", "Alt+PageDown", PLAYER),
    action!("player_audio_track_previous", "Alt+PageUp", PLAYER),
    action!("player_subtitles", "Alt+S", PLAYER),
    action!("player_subtitle_file", "Alt+Shift+S", PLAYER),
    action!("player_subtitle_url", "Ctrl+Alt+Shift+F8", PLAYER),
    action!("player_ab_loop", "Alt+L", PLAYER),
    action!("player_ranges", "Alt+B", PLAYER),
    action!("player_range_previous", "Alt+Shift+PageUp", PLAYER),
    action!("player_range_next", "Alt+Shift+PageDown", PLAYER),
    action!("player_audiobook_mode", "Alt+K", PLAYER),
    action!("player_chapter_stop", "Alt+Shift+C", PLAYER),
    action!("player_go_to_time", "Ctrl+T", PLAYER),
    action!("player_go_to_percent", "Alt+P", PLAYER),
    action!("player_go_to_item", "Ctrl+G", PLAYER),
    action!("player_first_item", "Ctrl+Alt+PageUp", PLAYER),
    action!("player_last_item", "Ctrl+Alt+PageDown", PLAYER),
    action!("player_list_info", "Alt+Shift+I", PLAYER),
    action!("player_slot_set_1", "Alt+Shift+1", PLAYER),
    action!("player_slot_set_2", "Alt+Shift+2", PLAYER),
    action!("player_slot_set_3", "Alt+Shift+3", PLAYER),
    action!("player_slot_set_4", "Alt+Shift+4", PLAYER),
    action!("player_slot_set_5", "Alt+Shift+5", PLAYER),
    action!("player_slot_set_6", "Alt+Shift+6", PLAYER),
    action!("player_slot_set_7", "Alt+Shift+7", PLAYER),
    action!("player_slot_set_8", "Alt+Shift+8", PLAYER),
    action!("player_slot_set_9", "Alt+Shift+9", PLAYER),
    action!("player_slot_set_0", "Alt+Shift+0", PLAYER),
    action!("player_slot_go_1", "Alt+1", PLAYER),
    action!("player_slot_go_2", "Alt+2", PLAYER),
    action!("player_slot_go_3", "Alt+3", PLAYER),
    action!("player_slot_go_4", "Alt+4", PLAYER),
    action!("player_slot_go_5", "Alt+5", PLAYER),
    action!("player_slot_go_6", "Alt+6", PLAYER),
    action!("player_slot_go_7", "Alt+7", PLAYER),
    action!("player_slot_go_8", "Alt+8", PLAYER),
    action!("player_slot_go_9", "Alt+9", PLAYER),
    action!("player_slot_go_0", "Alt+0", PLAYER),
    action!("player_elapsed", "Alt+T", PLAYER),
    action!("player_remaining", "Alt+R", PLAYER),
    action!("player_duration", "Alt+D", PLAYER),
    action!("player_percent", "Alt+Shift+P", PLAYER),
    action!("player_title", "Alt+N", PLAYER),
    action!("player_artist", "Alt+I", PLAYER),
    action!("spotify_subscriptions", "Ctrl+Alt+Shift+B", GLOBAL),
    action!("spotify_subscribe_playlist", "Ctrl+Alt+Shift+S", LIST),
    action!("spotify_unsubscribe_playlist", "Ctrl+Alt+Shift+F7", LIST),
    action!("spotify_check_subscriptions", "Ctrl+Alt+Shift+F9", GLOBAL),
    action!("playlist_save_current", "Ctrl+Alt+Shift+F2", GLOBAL),
    action!("playlist_edit", "Alt+E", LIST),
    action!("delete_file_permanently", "Shift+Delete", LIST),
    action!("manage_files", "Alt+Shift+M", LIST),
    action!("converter_options", "Ctrl+Alt+Shift+K", GLOBAL),
    action!("cancel_conversion", "Ctrl+Alt+Shift+X", GLOBAL),
    action!("download_with_options", "Alt+Shift+D", LIST_PLAYER),
    action!("search_suggestions", "Ctrl+Shift+Down", LIST),
    action!("bookmarks_import", "Ctrl+Alt+Shift+F3", GLOBAL),
    action!("bookmarks_export", "Ctrl+Alt+Shift+F4", GLOBAL),
    action!("settings_import", "Ctrl+Alt+Shift+F5", GLOBAL),
    action!("settings_export", "Ctrl+Alt+Shift+F6", GLOBAL),
    action!("player_seek_amount_1", "Shift+1", PLAYER),
    action!("player_seek_amount_2", "Shift+2", PLAYER),
    action!("player_seek_amount_3", "Shift+3", PLAYER),
    action!("player_seek_amount_4", "Shift+4", PLAYER),
    action!("player_seek_amount_5", "Shift+5", PLAYER),
    action!("player_seek_amount_6", "Shift+6", PLAYER),
    action!("player_seek_amount_7", "Shift+7", PLAYER),
    action!("player_seek_amount_8", "Shift+8", PLAYER),
    action!("player_seek_amount_9", "Shift+9", PLAYER),
    action!("player_seek_amount_0", "Shift+0", PLAYER),
    action!("player_seek_amount_custom", "Shift+C", PLAYER),
    action!("player_jump_10", "Ctrl+1", PLAYER),
    action!("player_jump_20", "Ctrl+2", PLAYER),
    action!("player_jump_30", "Ctrl+3", PLAYER),
    action!("player_jump_40", "Ctrl+4", PLAYER),
    action!("player_jump_50", "Ctrl+5", PLAYER),
    action!("player_jump_60", "Ctrl+6", PLAYER),
    action!("player_jump_70", "Ctrl+7", PLAYER),
    action!("player_jump_80", "Ctrl+8", PLAYER),
    action!("player_jump_90", "Ctrl+9", PLAYER),
    action!("player_jump_15", "Ctrl+Shift+1", PLAYER),
    action!("player_jump_25", "Ctrl+Shift+2", PLAYER),
    action!("player_jump_35", "Ctrl+Shift+3", PLAYER),
    action!("player_jump_45", "Ctrl+Shift+4", PLAYER),
    action!("player_jump_55", "Ctrl+Shift+5", PLAYER),
    action!("player_jump_65", "Ctrl+Shift+6", PLAYER),
    action!("player_jump_75", "Ctrl+Shift+7", PLAYER),
    action!("player_jump_85", "Ctrl+Shift+8", PLAYER),
    action!("player_jump_95", "Ctrl+Shift+9", PLAYER),
    action!("player_silence_toggle", "Ctrl+M", PLAYER),
    action!("player_spatial_toggle", "Ctrl+Alt+Shift+H", PLAYER),
    action!("open_global_shortcuts", "Ctrl+Alt+Shift+G", GLOBAL),
    action!("player_volume_max", "Ctrl+Alt+Up", PLAYER),
    action!("player_volume_min", "Ctrl+Alt+Down", PLAYER),
    action!("player_name_path", "N", PLAYER),
    action!("player_opened_files", "Alt+Shift+L", PLAYER),
    action!("open_recents", "Ctrl+Alt+Shift+E", GLOBAL),
    action!("open_from_clipboard", "Ctrl+Alt+V", GLOBAL),
    action!("copy_file_to_clipboard", "Alt+Shift+F", LIST_PLAYER),
    action!("rename_file", "Shift+F2", LIST_PLAYER),
    action!("show_in_folder", "Alt+Shift+E", LIST_PLAYER),
    action!("file_properties", "Alt+Enter", LIST_PLAYER),
    action!("open_in_browser", "Ctrl+B", LIST_PLAYER),
    action!("open_channel_in_browser", "Alt+Shift+B", LIST_PLAYER),
    action!("player_mark_file", "Ctrl+K", PLAYER),
    action!("player_marked_count", "K", PLAYER),
    action!("player_manage_marked", "Alt+Shift+K", PLAYER),
    action!("toggle_announcement_verbosity", "Ctrl+Alt+Shift+V", GLOBAL),
    // My YouTube (2.2.0).
    action!("open_my_youtube", "Ctrl+Alt+U", GLOBAL),
    action!("open_drive_sync", "Ctrl+Alt+G", GLOBAL),
    action!("drive_sync_now", "Ctrl+Alt+Shift+J", GLOBAL),
];

/// Number of leading [`ACTIONS`] that mirror the Python 1.0.21 catalog.
pub const PYTHON_BASELINE_ACTIONS: usize = 91;

pub fn action_by_id(id: &str) -> Option<&'static ActionDefinition> {
    ACTIONS
        .iter()
        .find(|definition| definition.id.as_str() == id)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{ACTIONS, ActionScope, PYTHON_BASELINE_ACTIONS, RepeatPolicy, action_by_id};

    #[test]
    fn baseline_contains_91_unique_actions() {
        let ids: HashSet<_> = ACTIONS.iter().map(|action| action.id.as_str()).collect();
        assert_eq!(PYTHON_BASELINE_ACTIONS, 91);
        // 14 Spotify actions, then the 2.1 additions.
        assert_eq!(ACTIONS.len(), PYTHON_BASELINE_ACTIONS + 14 + 131);
        assert_eq!(ids.len(), ACTIONS.len());
        assert!(
            ACTIONS[PYTHON_BASELINE_ACTIONS..PYTHON_BASELINE_ACTIONS + 14]
                .iter()
                .all(|action| action.id.as_str().contains("spotify"))
        );
        assert_eq!(
            ACTIONS[PYTHON_BASELINE_ACTIONS + 14].id.as_str(),
            "open_sleep_timer"
        );
    }

    #[test]
    fn all_actions_have_labels_shortcuts_and_scopes() {
        for action in ACTIONS {
            assert!(
                !action.label_key.is_empty(),
                "missing label for {:?}",
                action.id
            );
            assert!(
                !action.default_windows_shortcut.is_empty(),
                "missing shortcut for {:?}",
                action.id
            );
            assert!(
                !action.scopes.is_empty(),
                "missing scope for {:?}",
                action.id
            );
        }
    }

    #[test]
    fn player_holds_are_explicit_and_scoped() {
        let pitch = action_by_id("player_pitch_up").expect("pitch action");
        assert_eq!(pitch.repeat, RepeatPolicy::Controlled);
        assert_eq!(pitch.scopes, &[ActionScope::Player]);

        let volume = action_by_id("player_volume_up").expect("volume action");
        assert_eq!(volume.repeat, RepeatPolicy::Native);
    }

    #[test]
    fn macos_defaults_avoid_system_shortcuts_and_stay_unique() {
        use super::{ActionDefinition, macos_default_shortcut};
        use crate::shortcut::ShortcutChord;
        let mac = |action: &ActionDefinition| {
            macos_default_shortcut(action.id.as_str()).unwrap_or(action.default_windows_shortcut)
        };
        // Command+Option+Shift+Q logs out of macOS at once, Command+Shift+Q
        // asks to log out, Command+Option+D hides the Dock and Command+Space
        // opens Spotlight; none may be a default there.
        let reserved = [
            "Ctrl+Alt+Shift+Q",
            "Ctrl+Shift+Q",
            "Ctrl+Alt+D",
            "Ctrl+Space",
        ]
        .map(ShortcutChord::parse);
        for action in ACTIONS {
            let chord = ShortcutChord::parse(mac(action));
            assert!(chord.is_some(), "{:?}", action.id);
            assert!(!reserved.contains(&chord), "{:?}", action.id);
        }
        assert_eq!(
            action_by_id("spotify_queue").map(mac),
            Some("Ctrl+Alt+Shift+U")
        );
        assert_eq!(
            action_by_id("spotify_search").map(mac),
            Some("Ctrl+Alt+Shift+Y")
        );
        assert_eq!(
            action_by_id("add_to_playback_queue").map(mac),
            Some("Ctrl+Shift+Enter")
        );
        assert_eq!(
            action_by_id("open_current_downloads").map(mac),
            Some("Ctrl+Alt+J")
        );
    }

    /// No two defaults share a chord, on Windows or on macOS, except a
    /// Spotify-only player action with one that never acts on Spotify.
    #[test]
    fn default_chords_are_unique_except_the_spotify_pair() {
        use super::{ActionDefinition, actions_may_share_a_chord, macos_default_shortcut};
        use crate::shortcut::ShortcutChord;
        let windows = |action: &ActionDefinition| action.default_windows_shortcut;
        let mac = |action: &ActionDefinition| {
            macos_default_shortcut(action.id.as_str()).unwrap_or(action.default_windows_shortcut)
        };
        for default in [windows, mac] {
            for (index, first) in ACTIONS.iter().enumerate() {
                for second in &ACTIONS[index + 1..] {
                    if ShortcutChord::parse(default(first)) == ShortcutChord::parse(default(second))
                    {
                        assert!(
                            actions_may_share_a_chord(first.id.as_str(), second.id.as_str()),
                            "{:?} and {:?}",
                            first.id,
                            second.id
                        );
                    }
                }
            }
        }
        assert!(actions_may_share_a_chord(
            "player_next_related",
            "spotify_last_track"
        ));
        assert!(!actions_may_share_a_chord(
            "player_next",
            "spotify_last_track"
        ));
    }

    #[test]
    fn notification_center_shortcut_is_global_like_python() {
        let action = action_by_id("new_subscription_videos").expect("notification action");
        assert_eq!(action.scopes, &[ActionScope::Global]);
    }
}
