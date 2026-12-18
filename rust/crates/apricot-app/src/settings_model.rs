//! Platform-neutral projection of Settings sections and controls.

use std::path::Path;

#[cfg(test)]
use apricot_core::action::ACTIONS;
use apricot_core::{
    CUSTOMIZABLE_MAIN_MENU, SETTINGS_SECTIONS, SettingId, SettingsSection, TranslationCatalog,
    audio::EQUALIZER_BANDS, locale::LANGUAGES,
};
use apricot_spotify::settings::{Autoplay, LibraryOrder, Quality, SpotifySettings};
use apricot_storage::SettingsDocument;

use crate::equalizer::EqualizerSettings;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SettingsChoiceOption {
    pub value: String,
    pub label: String,
}

impl SettingsChoiceOption {
    pub(crate) fn raw(value: impl Into<String>) -> Self {
        let value = value.into();
        Self {
            label: value.clone(),
            value,
        }
    }

    pub(crate) fn labeled(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SettingsCommand {
    BrowseDownloadFolder,
    SetDefaultPlayer,
    /// macOS only: import the data of the Windows version.
    ImportWindowsData,
    CheckYtdlpUpdates,
    CheckAppUpdates,
    CheckSubscriptions,
    ChooseCookiesFile,
    OpenYoutubeLoginProfile,
    ExportBrowserCookies,
    ObtainYoutubeApiKey,
    AudiovaultLogin,
    AudiovaultLogout,
    AudiovaultRegister,
    ResetEqualizerPreset,
    AddEqualizerProfile,
    ImportEqualizerProfile,
    ExportEqualizerProfile,
    DeleteEqualizerProfile,
    ResetSection,
    AudioProcessing,
    PlaybackTransitions,
    ResetShortcut,
    ResetShortcutCategory,
    ClearShortcut,
    EditShortcutAlternatives,
    RecordingSettings,
    OpenIntegrations,
    ConverterOptions,
    DriveSync,
    DriveSyncSettings,
    ExportSettings,
    ImportSettings,
    ExportBookmarks,
    ImportBookmarks,
    GlobalShortcuts,
    /// Spotify: the followed artists whose new releases are announced.
    SpotifyReleases,
    /// Spotify: check the subscriptions of the active account now (2.1.3).
    CheckSpotifySubscriptions,
    /// Deletes the whole data folder after `ApricotPlayer` exits (2.1.8).
    DeleteAllData,
}

impl SettingsCommand {
    /// The global action a command runs after the Settings window closes.
    #[must_use]
    pub const fn deferred_action(self) -> Option<&'static str> {
        Some(match self {
            Self::OpenIntegrations => "open_integrations",
            Self::GlobalShortcuts => "open_global_shortcuts",
            Self::DriveSyncSettings => "open_drive_sync_settings",
            Self::DriveSync => "open_drive_sync",
            Self::ExportSettings => "settings_export",
            Self::ImportSettings => "settings_import",
            Self::ExportBookmarks => "bookmarks_export",
            Self::ImportBookmarks => "bookmarks_import",
            Self::DeleteAllData => "delete_all_data",
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SettingsValueType {
    String,
    Integer,
    Float,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SettingsControl {
    ReadOnlyText {
        id: &'static str,
        label: String,
        value: String,
    },
    Text {
        setting: SettingId,
        label: String,
        value: String,
        secret: bool,
    },
    Choice {
        setting: SettingId,
        label: String,
        value: String,
        value_type: SettingsValueType,
        options: Vec<SettingsChoiceOption>,
    },
    Checkbox {
        setting: SettingId,
        label: String,
        checked: bool,
    },
    Integer {
        setting: SettingId,
        label: String,
        value: i64,
        minimum: i64,
        maximum: i64,
    },
    IntegerSlider {
        setting: SettingId,
        label: String,
        value: i64,
        minimum: i64,
        maximum: i64,
        unit: &'static str,
    },
    EqualizerDevicePresetChoice {
        device_id: String,
        label: String,
        value: String,
        options: Vec<SettingsChoiceOption>,
    },
    EqualizerPresetName {
        preset_id: String,
        label: String,
        value: String,
    },
    EqualizerBandSlider {
        preset_id: String,
        band_id: &'static str,
        label: String,
        value_db: f64,
        minimum_db: i64,
        maximum_db: i64,
    },
    ShortcutActionList {
        label: String,
        actions: Vec<ShortcutActionItem>,
    },
    ShortcutCategoryList {
        label: String,
        categories: Vec<SettingsChoiceOption>,
    },
    ShortcutSearch {
        label: String,
    },
    ShortcutFilter {
        label: String,
        options: Vec<String>,
    },
    ShortcutCapture {
        label: String,
        action_id: String,
        value: String,
    },
    MenuItemCheckbox {
        action_id: &'static str,
        label: String,
        checked: bool,
    },
    Command {
        command: SettingsCommand,
        label: String,
    },
    /// One of the Spotify choices, stored in `spotify/settings.json`.
    SpotifyChoice {
        field: SpotifyField,
        label: String,
        selected: usize,
        options: Vec<String>,
    },
    /// Spotify volume normalisation.
    SpotifyNormalisation {
        label: String,
        checked: bool,
    },
    SpotifyListeningHistory {
        label: String,
        checked: bool,
    },
    /// Keep Spotify audio keys between sessions (beta 24).
    SpotifyKeyCache {
        label: String,
        checked: bool,
    },
    /// 2.1: a field of a feature with its own settings file (Recording),
    /// edited in place and saved with Save.
    FieldText {
        field: String,
        label: String,
        value: String,
    },
    FieldChoice {
        field: String,
        label: String,
        options: Vec<String>,
        selected: usize,
    },
    FieldCheckbox {
        field: String,
        label: String,
        checked: bool,
    },
}

/// The Spotify choices of the Spotify section, in the order of the options
/// of `apricot_spotify::settings`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SpotifyField {
    Quality,
    Autoplay,
    LibraryOrder,
}

impl SpotifyField {
    /// Applies the option at `index` to `settings`; an unknown index changes
    /// nothing.
    pub fn apply(self, settings: &mut SpotifySettings, index: usize) {
        match self {
            Self::Quality => {
                if let Some(value) = Quality::ALL.get(index) {
                    settings.quality = *value;
                }
            }
            Self::Autoplay => {
                if let Some(value) = Autoplay::ALL.get(index) {
                    settings.autoplay = *value;
                }
            }
            Self::LibraryOrder => {
                if let Some(value) = LibraryOrder::ALL.get(index) {
                    settings.library_order = *value;
                }
            }
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SettingsSectionItem {
    pub section: SettingsSection,
    pub label: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShortcutActionItem {
    pub action_id: String,
    pub label: String,
    pub shortcut: String,
    pub scope: String,
    /// Shown instead of an empty shortcut ("Unassigned").
    pub unassigned: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SettingsScreenModel {
    pub title: String,
    pub section_list_name: String,
    pub sections: Vec<SettingsSectionItem>,
    pub selected_section: SettingsSection,
    pub controls: Vec<SettingsControl>,
    /// Named groups of neighbouring controls (2.1.1, Urh): on Windows a
    /// group box, so the screen reader says the group's name when the
    /// focus enters it; on the Mac nothing, so the controls stay one flat
    /// list for VoiceOver.
    pub groups: Vec<SettingsGroup>,
}

/// Controls `first..=last` of a section, under one name.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SettingsGroup {
    pub label: String,
    pub first: usize,
    pub last: usize,
}

impl SettingsScreenModel {
    /// Replaces the options of one choice, as Python does when a device probe
    /// finishes while the section is open.
    pub fn replace_choice_options(
        &mut self,
        target: SettingId,
        options: Vec<SettingsChoiceOption>,
    ) {
        for control in &mut self.controls {
            if let SettingsControl::Choice {
                setting,
                options: current,
                ..
            } = control
                && *setting == target
            {
                *current = options;
                return;
            }
        }
    }

    /// Python `equalizer_current_device_key`: the equalizer device choice
    /// belongs to the running player's output device when a player is open.
    pub fn set_equalizer_device(&mut self, device_key: &str, settings: &SettingsDocument) {
        for control in &mut self.controls {
            if let SettingsControl::EqualizerDevicePresetChoice {
                device_id, value, ..
            } = control
            {
                device_key.clone_into(device_id);
                *value = settings
                    .equalizer_device_presets
                    .get(device_key)
                    .cloned()
                    .unwrap_or_default();
                return;
            }
        }
    }

    pub fn build(
        catalog: &TranslationCatalog,
        settings: &SettingsDocument,
        settings_file: &Path,
        selected_section: SettingsSection,
    ) -> Self {
        Self::build_with_spotify(
            catalog,
            settings,
            settings_file,
            selected_section,
            SpotifySettings::default(),
        )
    }

    pub fn build_with_spotify(
        catalog: &TranslationCatalog,
        settings: &SettingsDocument,
        settings_file: &Path,
        selected_section: SettingsSection,
        spotify: SpotifySettings,
    ) -> Self {
        let sections = SETTINGS_SECTIONS
            .iter()
            .map(|definition| SettingsSectionItem {
                section: definition.section,
                label: catalog.text(definition.label_key).to_owned(),
            })
            .collect();
        let mut controls = match selected_section {
            SettingsSection::General => general_controls(catalog, settings, settings_file),
            SettingsSection::MainMenu => main_menu_controls(catalog, settings),
            SettingsSection::Playback => playback_controls(catalog, settings),
            SettingsSection::Equalizer => equalizer_controls(catalog, settings),
            SettingsSection::Downloads => download_controls(catalog, settings),
            SettingsSection::Library => library_controls(catalog, settings),
            SettingsSection::Podcasts => podcast_controls(catalog, settings),
            SettingsSection::Notifications => notification_controls(catalog, settings),
            SettingsSection::Cookies => cookie_controls(catalog, settings),
            SettingsSection::Audiovault => audiovault_controls(catalog, settings),
            SettingsSection::Spotify => spotify_controls(catalog, settings, spotify),
            // `Shell::settings_screen` shows the fields of this form in
            // place; the Windows window still opens it with this button.
            SettingsSection::Recording => vec![SettingsControl::Command {
                command: SettingsCommand::RecordingSettings,
                label: catalog.text("recording_settings").to_owned(),
            }],
            SettingsSection::Sync => vec![
                SettingsControl::Command {
                    command: SettingsCommand::DriveSyncSettings,
                    label: catalog.text("drive_menu_settings").to_owned(),
                },
                SettingsControl::Command {
                    command: SettingsCommand::DriveSync,
                    label: catalog.text("drive_sync").to_owned(),
                },
            ],
            SettingsSection::Shortcuts => shortcut_controls(catalog, settings),
        };
        if selected_section == SettingsSection::General {
            controls.push(SettingsControl::Command {
                command: SettingsCommand::OpenIntegrations,
                label: catalog.text("integrations_settings").to_owned(),
            });
            controls.push(SettingsControl::Command {
                command: SettingsCommand::GlobalShortcuts,
                label: catalog.text("shortcut_open_global_shortcuts").to_owned(),
            });
            for (command, label) in [
                (SettingsCommand::DriveSync, "drive_sync"),
                (SettingsCommand::ExportSettings, "settings_export"),
                (SettingsCommand::ImportSettings, "settings_import"),
                (SettingsCommand::ExportBookmarks, "bookmarks_export"),
                (SettingsCommand::ImportBookmarks, "bookmarks_import"),
                (SettingsCommand::DeleteAllData, "delete_all_data"),
            ] {
                controls.push(SettingsControl::Command {
                    command,
                    label: catalog.text(label).to_owned(),
                });
            }
        }
        if selected_section == SettingsSection::Downloads {
            controls.push(SettingsControl::Command {
                command: SettingsCommand::ConverterOptions,
                label: catalog.text("converter_options").to_owned(),
            });
        }
        if selected_section == SettingsSection::Playback {
            controls.push(SettingsControl::Command {
                command: SettingsCommand::AudioProcessing,
                label: catalog.text("audio_processing").to_owned(),
            });
            controls.push(SettingsControl::Command {
                command: SettingsCommand::PlaybackTransitions,
                label: catalog.text("playback_transitions").to_owned(),
            });
        }
        let section_label = SETTINGS_SECTIONS
            .iter()
            .find(|definition| definition.section == selected_section)
            .map_or(selected_section.id(), |definition| {
                catalog.text(definition.label_key)
            });
        let (mut controls, groups) = arrange(controls, &section_groups(selected_section), catalog);
        if !matches!(
            selected_section,
            SettingsSection::Recording | SettingsSection::Sync
        ) {
            controls.push(SettingsControl::Command {
                command: SettingsCommand::ResetSection,
                label: catalog
                    .text("reset_settings_for_section")
                    .replace("{section}", section_label),
            });
        }
        Self {
            title: catalog.text("settings").to_owned(),
            section_list_name: catalog.text("settings_sections").to_owned(),
            sections,
            selected_section,
            controls,
            groups,
        }
    }
}

/// What places a control in a group.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum GroupMember {
    Setting(SettingId),
    Command(SettingsCommand),
    Info(&'static str),
    Spotify(&'static str),
}

fn group_member(control: &SettingsControl) -> Option<GroupMember> {
    use GroupMember::{Command, Info, Setting, Spotify};
    Some(match control {
        SettingsControl::ReadOnlyText { id, .. } => Info(id),
        SettingsControl::Text { setting, .. }
        | SettingsControl::Choice { setting, .. }
        | SettingsControl::Checkbox { setting, .. }
        | SettingsControl::Integer { setting, .. }
        | SettingsControl::IntegerSlider { setting, .. } => Setting(*setting),
        SettingsControl::Command { command, .. } => Command(*command),
        SettingsControl::SpotifyChoice { field, .. } => Spotify(match field {
            SpotifyField::Quality => "quality",
            SpotifyField::Autoplay => "autoplay",
            SpotifyField::LibraryOrder => "library_order",
        }),
        SettingsControl::SpotifyNormalisation { .. } => Spotify("normalisation"),
        SettingsControl::SpotifyListeningHistory { .. } => Spotify("history"),
        SettingsControl::SpotifyKeyCache { .. } => Spotify("key_cache"),
        _ => return None,
    })
}

type GroupTable = Vec<(&'static str, Vec<GroupMember>)>;

/// The groups of a section, in order, by the translation key of their
/// name; controls of no group come first, in their own order (2.1.1, Urh).
fn section_groups(section: SettingsSection) -> GroupTable {
    match section {
        SettingsSection::General => general_groups(),
        SettingsSection::Playback => playback_groups(),
        SettingsSection::Downloads => download_groups(),
        SettingsSection::Library => library_groups(),
        SettingsSection::Podcasts => podcast_groups(),
        SettingsSection::Cookies => cookie_groups(),
        SettingsSection::Spotify => spotify_groups(),
        _ => Vec::new(),
    }
}

fn general_groups() -> GroupTable {
    use GroupMember::{Command, Info, Setting};
    use SettingsCommand as C;
    vec![
        (
            "settings_group_language_files",
            vec![
                Setting(SettingId::Language),
                Info("settings_file"),
                Setting(SettingId::DownloadFolder),
                Command(C::BrowseDownloadFolder),
                Command(C::SetDefaultPlayer),
                Command(C::ImportWindowsData),
            ],
        ),
        (
            "settings_group_lists_announcements",
            vec![
                Setting(SettingId::AnnouncementVerbosity),
                Setting(SettingId::ShowShortcutsInLabels),
                Setting(SettingId::ResultsLimit),
                Setting(SettingId::DirectLinkEnterAction),
            ],
        ),
        (
            "settings_group_app_updates",
            vec![
                Setting(SettingId::AutoUpdateApp),
                Setting(SettingId::UpdateChannel),
                Setting(SettingId::AppUpdateIntervalHours),
                Command(C::CheckAppUpdates),
            ],
        ),
        (
            "settings_group_ytdlp",
            vec![
                Setting(SettingId::AutoUpdateYtdlp),
                Setting(SettingId::YtdlpUpdateChannel),
                Command(C::CheckYtdlpUpdates),
            ],
        ),
        (
            "settings_group_window",
            vec![
                Setting(SettingId::CloseToTray),
                Setting(SettingId::StartWithWindows),
                Setting(SettingId::TrayNotification),
            ],
        ),
        (
            "settings_group_tools_backups",
            vec![
                Command(C::OpenIntegrations),
                Command(C::GlobalShortcuts),
                Command(C::DriveSync),
                Command(C::ExportSettings),
                Command(C::ImportSettings),
                Command(C::ExportBookmarks),
                Command(C::ImportBookmarks),
                Command(C::DeleteAllData),
            ],
        ),
    ]
}

fn playback_groups() -> GroupTable {
    use GroupMember::{Command, Setting};
    use SettingsCommand as C;
    vec![
        (
            "settings_group_playing",
            vec![
                Setting(SettingId::AutoplayNext),
                Setting(SettingId::AutoplayRelated),
                Setting(SettingId::EnableBackgroundPlayback),
                Setting(SettingId::ResumePlayback),
                Setting(SettingId::PlayerStartPaused),
                Setting(SettingId::PlayerFullscreen),
                Setting(SettingId::PreferBrowserPlayback),
                Setting(SettingId::OpenFileMode),
                Setting(SettingId::VideoPlaylistLinkChoice),
            ],
        ),
        (
            "settings_group_announcements_details",
            vec![
                Setting(SettingId::AnnouncePlayPause),
                Setting(SettingId::AnnouncePlaybackFinished),
                Setting(SettingId::ShowVideoDetailsByDefault),
            ],
        ),
        (
            "settings_group_volume_sound",
            vec![
                Setting(SettingId::DefaultVolume),
                Setting(SettingId::VolumeStep),
                Setting(SettingId::VolumeBoostByDefault),
                Setting(SettingId::AudioOutputDevice),
                Setting(SettingId::ReplaygainMode),
                Command(C::AudioProcessing),
                Command(C::PlaybackTransitions),
            ],
        ),
        (
            "settings_group_seeking",
            vec![
                Setting(SettingId::SeekSeconds),
                Setting(SettingId::CustomSeekSeconds),
            ],
        ),
        (
            "settings_group_speed_pitch",
            vec![
                Setting(SettingId::PlayerSpeed),
                Setting(SettingId::PlayerPitch),
                Setting(SettingId::SpeedAudioMode),
                Setting(SettingId::PitchMode),
                Setting(SettingId::SpeedStep),
                Setting(SettingId::PitchStep),
                Setting(SettingId::SpeedPitchHoldDelayMs),
                Setting(SettingId::SpeedPitchHoldIntervalMs),
            ],
        ),
        (
            "settings_group_streaming_cache",
            vec![
                Setting(SettingId::StreamFormatPreference),
                Setting(SettingId::PrefetchNextStreamUrl),
                Setting(SettingId::GaplessPlayback),
                Setting(SettingId::EnableAgeRestrictedVideos),
                Setting(SettingId::EnableOnlineLyrics),
                Setting(SettingId::EnableStreamUrlCache),
                Setting(SettingId::StreamUrlCacheMinutes),
                Setting(SettingId::EnableStreamCache),
                Setting(SettingId::CacheFolder),
                Setting(SettingId::CacheSizeMb),
            ],
        ),
    ]
}

fn download_groups() -> GroupTable {
    use GroupMember::{Command, Setting};
    use SettingsCommand as C;
    vec![
        (
            "settings_group_download_steps",
            vec![
                Setting(SettingId::ConfirmBeforeDownload),
                Setting(SettingId::AskDownloadLocationEachTime),
                Setting(SettingId::OpenFolderAfterDownload),
                Setting(SettingId::PopupWhenDownloadComplete),
                Setting(SettingId::PopupWhenConversionComplete),
                Setting(SettingId::QuietDownloads),
            ],
        ),
        (
            "settings_group_formats_quality",
            vec![
                Setting(SettingId::AudioFormat),
                Setting(SettingId::AudioQuality),
                Setting(SettingId::VideoFormat),
                Setting(SettingId::MaxVideoHeight),
                Command(C::ConverterOptions),
            ],
        ),
        (
            "settings_group_file_names",
            vec![
                Setting(SettingId::FilenameTemplate),
                Setting(SettingId::RestrictFilenames),
                Setting(SettingId::KeepPlaylistOrder),
                Setting(SettingId::DownloadArchive),
            ],
        ),
        (
            "settings_group_download_extras",
            vec![
                Setting(SettingId::EmbedMetadata),
                Setting(SettingId::EmbedThumbnail),
                Setting(SettingId::EmbedChapters),
                Setting(SettingId::SponsorblockRemove),
                Setting(SettingId::WriteThumbnail),
                Setting(SettingId::WriteDescription),
                Setting(SettingId::WriteInfoJson),
            ],
        ),
        (
            "settings_group_subtitles",
            vec![
                Setting(SettingId::WriteSubtitles),
                Setting(SettingId::AutoSubtitles),
                Setting(SettingId::SubtitleLanguages),
            ],
        ),
    ]
}

fn library_groups() -> GroupTable {
    use GroupMember::{Command, Setting};
    vec![
        (
            "settings_group_history_trending",
            vec![
                Setting(SettingId::EnableHistory),
                Setting(SettingId::HistoryLimit),
                Setting(SettingId::EnableTrending),
            ],
        ),
        (
            "settings_group_subscriptions",
            vec![
                Setting(SettingId::SubscriptionCheckEnabled),
                Setting(SettingId::SubscriptionCheckIntervalHours),
                Command(SettingsCommand::CheckSubscriptions),
            ],
        ),
    ]
}

fn podcast_groups() -> GroupTable {
    use GroupMember::{Info, Setting};
    vec![
        (
            "settings_group_podcast_search",
            vec![
                Info("podcast_source"),
                Setting(SettingId::PodcastSearchProvider),
                Setting(SettingId::PodcastSearchCountry),
                Setting(SettingId::PodcastSearchLimit),
            ],
        ),
        (
            "settings_group_feeds",
            vec![
                Setting(SettingId::RssMaxItems),
                Setting(SettingId::RssRefreshOnStartup),
                Setting(SettingId::RssAutoRefreshEnabled),
                Setting(SettingId::RssRefreshIntervalHours),
            ],
        ),
    ]
}

fn cookie_groups() -> GroupTable {
    use GroupMember::{Command, Setting};
    use SettingsCommand as C;
    vec![
        (
            "settings_group_cookies",
            vec![
                Setting(SettingId::CookiesFile),
                Command(C::ChooseCookiesFile),
                Setting(SettingId::CookiesFromBrowser),
                Setting(SettingId::CookiesBrowserProfile),
                Command(C::OpenYoutubeLoginProfile),
                Command(C::ExportBrowserCookies),
                Setting(SettingId::YoutubeMarkWatched),
                Setting(SettingId::CookieUserAgent),
            ],
        ),
        (
            "settings_group_network",
            vec![
                Setting(SettingId::Proxy),
                Setting(SettingId::YoutubeDataApiKey),
                Command(C::ObtainYoutubeApiKey),
                Setting(SettingId::ShowAdvancedNetworkSettings),
                Setting(SettingId::RateLimit),
                Setting(SettingId::ConcurrentFragments),
                Setting(SettingId::Retries),
                Setting(SettingId::SocketTimeout),
                Setting(SettingId::FfmpegLocation),
            ],
        ),
    ]
}

fn spotify_groups() -> GroupTable {
    use GroupMember::{Command, Setting, Spotify};
    vec![
        (
            "settings_group_spotify_playback",
            vec![
                Spotify("quality"),
                Spotify("normalisation"),
                Spotify("autoplay"),
                Spotify("key_cache"),
            ],
        ),
        (
            "settings_group_spotify_library",
            vec![Spotify("library_order"), Spotify("history")],
        ),
        (
            "settings_group_spotify_subscriptions",
            vec![
                Setting(SettingId::SpotifySubscriptionCheckEnabled),
                Setting(SettingId::SpotifyFollowPlaylists),
                Command(SettingsCommand::SpotifyReleases),
                Command(SettingsCommand::CheckSpotifySubscriptions),
            ],
        ),
    ]
}

/// Orders the controls by their groups and finds where each group is.
/// Controls of no group come first, then every group's controls in the
/// group's order; a group without controls on this system is left out.
fn arrange(
    controls: Vec<SettingsControl>,
    groups: &GroupTable,
    catalog: &TranslationCatalog,
) -> (Vec<SettingsControl>, Vec<SettingsGroup>) {
    if groups.is_empty() {
        return (controls, Vec::new());
    }
    let grouped = |member: Option<GroupMember>| {
        member.is_some_and(|member| groups.iter().any(|(_, members)| members.contains(&member)))
    };
    let mut remaining: Vec<Option<SettingsControl>> = controls.into_iter().map(Some).collect();
    let mut ordered = Vec::with_capacity(remaining.len());
    for slot in &mut remaining {
        if !grouped(slot.as_ref().and_then(group_member)) {
            ordered.extend(slot.take());
        }
    }
    let mut found = Vec::new();
    for (label, members) in groups {
        let first = ordered.len();
        for member in members {
            if let Some(control) = remaining
                .iter_mut()
                .find(|slot| slot.as_ref().and_then(group_member) == Some(*member))
                .and_then(Option::take)
            {
                ordered.push(control);
            }
        }
        if ordered.len() > first {
            found.push(SettingsGroup {
                label: catalog.text(label).to_owned(),
                first,
                last: ordered.len() - 1,
            });
        }
    }
    // Never a control lost, also one named twice.
    for slot in &mut remaining {
        ordered.extend(slot.take());
    }
    (ordered, found)
}

#[allow(clippy::too_many_lines)]
fn general_controls(
    catalog: &TranslationCatalog,
    settings: &SettingsDocument,
    settings_file: &Path,
) -> Vec<SettingsControl> {
    let result_limits = ["0", "10", "20", "50", "100", "150", "200", "250"]
        .into_iter()
        .map(|value| {
            if value == "0" {
                SettingsChoiceOption::labeled(value, catalog.text("dynamic_results"))
            } else {
                SettingsChoiceOption::raw(value)
            }
        })
        .collect();
    let direct_link_options = [
        ("play", "direct_link_enter_play"),
        ("download_audio", "direct_link_enter_audio"),
        ("download_video", "direct_link_enter_video"),
        ("copy_stream_url", "direct_link_enter_stream"),
    ]
    .into_iter()
    .map(|(value, key)| SettingsChoiceOption::labeled(value, catalog.text(key)))
    .collect();
    let update_intervals = ["0.5", "1", "2", "3", "6", "12", "24"]
        .into_iter()
        .map(|value| {
            let label = match value {
                "0.5" => catalog.text("interval_30_minutes").to_owned(),
                "1" => catalog.text("interval_1_hour").to_owned(),
                hours => catalog.text("interval_hours").replace("{hours}", hours),
            };
            SettingsChoiceOption::labeled(value, label)
        })
        .collect();

    let mut controls = vec![
        SettingsControl::Choice {
            setting: SettingId::Language,
            label: catalog.text("language").to_owned(),
            value: settings.language.clone(),
            value_type: SettingsValueType::String,
            options: LANGUAGES
                .iter()
                .map(|language| SettingsChoiceOption::labeled(language.code, language.name))
                .collect(),
        },
        SettingsControl::ReadOnlyText {
            id: "settings_file",
            label: catalog.text("settings_file").to_owned(),
            value: settings_file.display().to_string(),
        },
        SettingsControl::Text {
            setting: SettingId::DownloadFolder,
            label: catalog.text("download_folder").to_owned(),
            value: settings.download_folder.clone(),
            secret: false,
        },
        SettingsControl::Command {
            command: SettingsCommand::BrowseDownloadFolder,
            label: catalog.text("browse").to_owned(),
        },
        SettingsControl::Command {
            command: SettingsCommand::SetDefaultPlayer,
            label: catalog.text("set_default_player").to_owned(),
        },
        SettingsControl::Choice {
            setting: SettingId::ResultsLimit,
            label: catalog.text("results_limit").to_owned(),
            value: settings.results_limit.min(250).to_string(),
            value_type: SettingsValueType::Integer,
            options: result_limits,
        },
        SettingsControl::Choice {
            setting: SettingId::DirectLinkEnterAction,
            label: catalog.text("direct_link_enter_action").to_owned(),
            value: settings.direct_link_enter_action.clone(),
            value_type: SettingsValueType::String,
            options: direct_link_options,
        },
        checkbox(
            SettingId::ShowShortcutsInLabels,
            "show_shortcuts_in_labels",
            settings.show_shortcuts_in_labels,
            catalog,
        ),
        checkbox(
            SettingId::AutoUpdateYtdlp,
            "auto_update",
            settings.auto_update_ytdlp,
            catalog,
        ),
        choice_labeled(
            SettingId::AnnouncementVerbosity,
            "announcement_verbosity",
            &settings.announcement_verbosity,
            &[
                ("full", "announcement_verbosity_full"),
                ("short", "announcement_verbosity_short"),
            ],
            catalog,
        ),
        choice_labeled(
            SettingId::YtdlpUpdateChannel,
            "ytdlp_update_channel",
            &settings.ytdlp_update_channel,
            &[
                ("stable", "ytdlp_channel_stable"),
                ("nightly", "ytdlp_channel_nightly"),
                ("master", "ytdlp_channel_master"),
            ],
            catalog,
        ),
        checkbox(
            SettingId::AutoUpdateApp,
            "auto_update_app",
            settings.auto_update_app,
            catalog,
        ),
        SettingsControl::Choice {
            setting: SettingId::UpdateChannel,
            label: catalog.text("update_channel").to_owned(),
            value: settings.update_channel.clone(),
            value_type: SettingsValueType::String,
            options: [
                SettingsChoiceOption::labeled("stable", catalog.text("update_channel_stable")),
                SettingsChoiceOption::labeled("beta", catalog.text("update_channel_beta")),
            ]
            .into(),
        },
        SettingsControl::Choice {
            setting: SettingId::AppUpdateIntervalHours,
            label: catalog.text("app_update_interval").to_owned(),
            value: compact_number(settings.app_update_interval_hours),
            value_type: SettingsValueType::Float,
            options: update_intervals,
        },
        SettingsControl::Command {
            command: SettingsCommand::CheckYtdlpUpdates,
            label: catalog.text("check_ytdlp_updates_now").to_owned(),
        },
        SettingsControl::Command {
            command: SettingsCommand::CheckAppUpdates,
            label: catalog.text("check_app_updates_now").to_owned(),
        },
        checkbox(
            SettingId::CloseToTray,
            "close_to_tray",
            settings.close_to_tray,
            catalog,
        ),
        checkbox(
            SettingId::StartWithWindows,
            "start_with_windows",
            settings.start_with_windows,
            catalog,
        ),
        checkbox(
            SettingId::TrayNotification,
            "tray_notification",
            settings.tray_notification,
            catalog,
        ),
    ];
    // The Windows data a Mac user brings along (plan unit M17).
    if cfg!(target_os = "macos")
        && let Some(position) = controls.iter().position(|control| {
            matches!(
                control,
                SettingsControl::Command {
                    command: SettingsCommand::SetDefaultPlayer,
                    ..
                }
            )
        })
    {
        controls.insert(
            position + 1,
            SettingsControl::Command {
                command: SettingsCommand::ImportWindowsData,
                label: catalog.text("import_windows_data").to_owned(),
            },
        );
    }
    controls
}

fn main_menu_controls(
    catalog: &TranslationCatalog,
    settings: &SettingsDocument,
) -> Vec<SettingsControl> {
    CUSTOMIZABLE_MAIN_MENU
        .iter()
        .map(|definition| SettingsControl::MenuItemCheckbox {
            action_id: definition.action_id,
            label: catalog.text(definition.label_key).to_owned(),
            checked: !settings
                .main_menu_hidden_actions
                .iter()
                .any(|hidden| hidden == definition.action_id),
        })
        .collect()
}

#[allow(clippy::too_many_lines)]
fn playback_controls(
    catalog: &TranslationCatalog,
    settings: &SettingsDocument,
) -> Vec<SettingsControl> {
    let playback_rates = [
        "0.25", "0.5", "0.6", "0.7", "0.75", "0.8", "0.9", "1.0", "1.1", "1.2", "1.25", "1.3",
        "1.4", "1.5", "1.75", "2.0",
    ];
    // The pitch keys reach 0.5 to 2.0.
    let pitches = [
        "0.5", "0.6", "0.7", "0.75", "0.8", "0.9", "1.0", "1.1", "1.2", "1.25", "1.3", "1.4",
        "1.5", "1.75", "2.0",
    ];
    let audio_modes = [
        ("Rubberband high quality", "speed_audio_mode_rubberband"),
        ("High quality scaletempo2", "speed_audio_mode_scaletempo2"),
        ("mpv default scaletempo2", "speed_audio_mode_mpv"),
        ("Classic scaletempo", "speed_audio_mode_scaletempo"),
    ];
    let pitch_modes = [
        (
            "Independent pitch - highest quality (mpv built-in)",
            "pitch_mode_mpv",
        ),
        (
            "Independent pitch - advanced (Rubberband)",
            "pitch_mode_rubberband",
        ),
        (
            "Linked pitch and speed - pitch keys change both",
            "pitch_mode_linked_speed",
        ),
    ];
    let stream_cache_options = ["5", "10", "20", "30", "60", "240", "1440", "10080", "0"]
        .into_iter()
        .map(|value| {
            let minutes = value.parse::<i64>().expect("constant minutes");
            let label = if minutes == 0 {
                catalog.text("stream_cache_permanent").to_owned()
            } else if minutes < 60 {
                catalog
                    .text("stream_cache_minutes_label")
                    .replace("{minutes}", value)
            } else if minutes % 1_440 == 0 {
                catalog
                    .text("stream_cache_days_label")
                    .replace("{days}", &(minutes / 1_440).to_string())
            } else {
                catalog
                    .text("stream_cache_hours_label")
                    .replace("{hours}", &(minutes / 60).to_string())
            };
            SettingsChoiceOption::labeled(value, label)
        })
        .collect();
    vec![
        choice_raw(
            SettingId::PlayerSpeed,
            "player_speed",
            &settings.player_speed,
            &playback_rates,
            SettingsValueType::String,
            catalog,
        ),
        choice_raw(
            SettingId::PlayerPitch,
            "player_pitch",
            &settings.player_pitch,
            &pitches,
            SettingsValueType::String,
            catalog,
        ),
        choice_labeled(
            SettingId::SpeedAudioMode,
            "speed_audio_mode",
            &settings.speed_audio_mode,
            &audio_modes,
            catalog,
        ),
        choice_labeled(
            SettingId::PitchMode,
            "pitch_mode",
            &settings.pitch_mode,
            &pitch_modes,
            catalog,
        ),
        choice_raw(
            SettingId::SpeedStep,
            "speed_step",
            &compact_number(settings.speed_step),
            &["0.01", "0.02", "0.05", "0.10", "0.25"],
            SettingsValueType::Float,
            catalog,
        ),
        choice_raw(
            SettingId::PitchStep,
            "pitch_step",
            &compact_number(settings.pitch_step),
            &["0.01", "0.02", "0.05", "0.10", "0.25"],
            SettingsValueType::Float,
            catalog,
        ),
        integer(
            SettingId::SpeedPitchHoldDelayMs,
            "speed_pitch_hold_delay_ms",
            settings.speed_pitch_hold_delay_ms,
            50,
            1_000,
            catalog,
        ),
        integer(
            SettingId::SpeedPitchHoldIntervalMs,
            "speed_pitch_hold_interval_ms",
            settings.speed_pitch_hold_interval_ms,
            20,
            500,
            catalog,
        ),
        checkbox(
            SettingId::ShowVideoDetailsByDefault,
            "show_video_details_by_default",
            settings.show_video_details_by_default,
            catalog,
        ),
        checkbox(
            SettingId::EnableAgeRestrictedVideos,
            "enable_age_restricted_videos",
            settings.enable_age_restricted_videos,
            catalog,
        ),
        checkbox(
            SettingId::EnableStreamCache,
            "enable_stream_cache",
            settings.enable_stream_cache,
            catalog,
        ),
        checkbox(
            SettingId::EnableStreamUrlCache,
            "enable_stream_url_cache",
            settings.enable_stream_url_cache,
            catalog,
        ),
        SettingsControl::Choice {
            setting: SettingId::StreamUrlCacheMinutes,
            label: catalog.text("stream_url_cache_minutes").to_owned(),
            value: settings.stream_url_cache_minutes.to_string(),
            value_type: SettingsValueType::Integer,
            options: stream_cache_options,
        },
        choice_labeled(
            SettingId::StreamFormatPreference,
            "stream_format_preference",
            &settings.stream_format_preference,
            &[
                ("auto", "stream_format_preference_auto"),
                ("video", "stream_format_preference_video"),
                ("audio", "stream_format_preference_audio"),
            ],
            catalog,
        ),
        checkbox(
            SettingId::PrefetchNextStreamUrl,
            "prefetch_next_stream_url",
            settings.prefetch_next_stream_url,
            catalog,
        ),
        checkbox(
            SettingId::GaplessPlayback,
            "gapless_playback",
            settings.gapless_playback,
            catalog,
        ),
        choice_labeled(
            SettingId::ReplaygainMode,
            "replaygain_mode",
            &settings.replaygain_mode,
            &[
                ("no", "replaygain_off"),
                ("track", "replaygain_track"),
                ("album", "replaygain_album"),
            ],
            catalog,
        ),
        checkbox(
            SettingId::EnableOnlineLyrics,
            "enable_online_lyrics",
            settings.enable_online_lyrics,
            catalog,
        ),
        text(
            SettingId::CacheFolder,
            "cache_folder",
            &settings.cache_folder,
            false,
            catalog,
        ),
        choice_raw(
            SettingId::CacheSizeMb,
            "cache_size_mb",
            &settings.cache_size_mb.to_string(),
            &["128", "256", "512", "1024", "2048", "4096"],
            SettingsValueType::Integer,
            catalog,
        ),
        checkbox(
            SettingId::ResumePlayback,
            "resume_playback",
            settings.resume_playback,
            catalog,
        ),
        SettingsControl::Choice {
            setting: SettingId::AudioOutputDevice,
            label: catalog.text("default_audio_device").to_owned(),
            value: crate::audio_devices::normalized_device(&settings.audio_output_device),
            value_type: SettingsValueType::String,
            options: crate::audio_devices::unprobed_device_options(&settings.audio_output_device),
        },
        seek_amount_choice(settings, catalog),
        integer(
            SettingId::CustomSeekSeconds,
            "custom_seek_seconds",
            settings.custom_seek_seconds,
            1,
            600,
            catalog,
        ),
        choice_labeled(
            SettingId::OpenFileMode,
            "open_file_mode",
            &settings.open_file_mode,
            &[
                ("file", "open_file_mode_file"),
                ("folder", "open_file_mode_folder"),
                ("folder_and_subfolders", "open_file_mode_subfolders"),
            ],
            catalog,
        ),
        choice_labeled(
            SettingId::VideoPlaylistLinkChoice,
            "video_playlist_link_choice",
            &settings.video_playlist_link_choice,
            &[
                ("ask", "link_choice_ask"),
                ("video", "link_choice_always_video"),
                ("playlist", "link_choice_always_playlist"),
            ],
            catalog,
        ),
        choice_raw(
            SettingId::VolumeStep,
            "volume_step",
            &settings.volume_step.to_string(),
            &["1", "2", "5", "10"],
            SettingsValueType::Integer,
            catalog,
        ),
        SettingsControl::IntegerSlider {
            setting: SettingId::DefaultVolume,
            label: catalog.text("default_volume").to_owned(),
            value: settings.default_volume,
            minimum: 0,
            maximum: if settings.volume_boost_by_default {
                300
            } else {
                100
            },
            unit: "percent",
        },
        checkbox(
            SettingId::VolumeBoostByDefault,
            "volume_boost_by_default",
            settings.volume_boost_by_default,
            catalog,
        ),
        checkbox(
            SettingId::AutoplayNext,
            "autoplay_next",
            settings.autoplay_next,
            catalog,
        ),
        checkbox(
            SettingId::AutoplayRelated,
            "autoplay_related",
            settings.autoplay_related,
            catalog,
        ),
        checkbox(
            SettingId::PreferBrowserPlayback,
            "browser_playback",
            settings.prefer_browser_playback,
            catalog,
        ),
        checkbox(
            SettingId::PlayerFullscreen,
            "fullscreen",
            settings.player_fullscreen,
            catalog,
        ),
        checkbox(
            SettingId::PlayerStartPaused,
            "start_paused",
            settings.player_start_paused,
            catalog,
        ),
        checkbox(
            SettingId::AnnouncePlayPause,
            "announce_play_pause",
            settings.announce_play_pause,
            catalog,
        ),
        checkbox(
            SettingId::AnnouncePlaybackFinished,
            "announce_playback_finished",
            settings.announce_playback_finished,
            catalog,
        ),
        checkbox(
            SettingId::EnableBackgroundPlayback,
            "enable_background_playback",
            settings.enable_background_playback,
            catalog,
        ),
    ]
}

fn equalizer_controls(
    catalog: &TranslationCatalog,
    settings: &SettingsDocument,
) -> Vec<SettingsControl> {
    let mut controls = vec![
        checkbox(
            SettingId::GlobalEqualizerEnabled,
            "global_equalizer",
            settings.global_equalizer_enabled,
            catalog,
        ),
        checkbox(
            SettingId::EqualizerClippingProtection,
            "equalizer_clipping_protection",
            settings.equalizer_clipping_protection,
            catalog,
        ),
        // 2.1: bass boost (F3) works with the equalizer off as well.
        choice_labeled(
            SettingId::BassBoostIntensity,
            "bass_boost_intensity",
            &settings.bass_boost_intensity,
            &[
                ("low", "bass_boost_low"),
                ("medium", "bass_boost_medium"),
                ("high", "bass_boost_high"),
                ("extreme", "bass_boost_extreme"),
            ],
            catalog,
        ),
    ];
    if !settings.global_equalizer_enabled {
        return controls;
    }

    controls.extend(enabled_equalizer_controls(catalog, settings));
    controls
}

fn enabled_equalizer_controls(
    catalog: &TranslationCatalog,
    settings: &SettingsDocument,
) -> Vec<SettingsControl> {
    let mut controls = Vec::new();
    let equalizer = EqualizerSettings::from_document(settings);
    let preset = equalizer.normalized_preset(&settings.global_equalizer_preset);
    let preset_options = equalizer_preset_options(catalog, &equalizer);
    controls.push(SettingsControl::Choice {
        setting: SettingId::GlobalEqualizerPreset,
        label: catalog.text("equalizer_preset").to_owned(),
        value: preset.clone(),
        value_type: SettingsValueType::String,
        options: preset_options.clone(),
    });
    let device_id = crate::equalizer::device_key(&settings.audio_output_device);
    let device_value = settings
        .equalizer_device_presets
        .get(&device_id)
        .cloned()
        .unwrap_or_default();
    let mut device_options = vec![SettingsChoiceOption::labeled(
        "",
        catalog.text("equalizer_use_global_preset"),
    )];
    device_options.extend(preset_options);
    controls.push(SettingsControl::EqualizerDevicePresetChoice {
        device_id,
        label: catalog.text("equalizer_device_preset").to_owned(),
        value: device_value,
        options: device_options,
    });
    let custom = crate::equalizer::is_custom_preset(&preset);
    if custom {
        controls.push(SettingsControl::EqualizerPresetName {
            preset_id: preset.clone(),
            label: catalog.text("equalizer_preset_name").to_owned(),
            value: equalizer.custom_name(&preset),
        });
    }
    let db_range = equalizer.db_range();
    controls.push(choice_raw(
        SettingId::EqualizerDbRange,
        "equalizer_db_range",
        &db_range.to_string(),
        &crate::equalizer::RANGE_OPTIONS,
        SettingsValueType::Integer,
        catalog,
    ));
    let gains = equalizer.gains_for_preset(&preset);
    for band in EQUALIZER_BANDS {
        controls.push(SettingsControl::EqualizerBandSlider {
            preset_id: preset.clone(),
            band_id: band.id,
            label: crate::equalizer::band_gain_label(catalog, band.id),
            value_db: gains.get(band.id).copied().unwrap_or(0.0),
            minimum_db: -db_range,
            maximum_db: db_range,
        });
    }
    controls.extend([
        SettingsControl::Command {
            command: SettingsCommand::ResetEqualizerPreset,
            label: catalog.text("reset_equalizer").to_owned(),
        },
        SettingsControl::Command {
            command: SettingsCommand::AddEqualizerProfile,
            label: catalog.text("add_equalizer_profile").to_owned(),
        },
        SettingsControl::Command {
            command: SettingsCommand::ImportEqualizerProfile,
            label: catalog.text("import_equalizer_profile").to_owned(),
        },
        SettingsControl::Command {
            command: SettingsCommand::ExportEqualizerProfile,
            label: catalog.text("export_equalizer_profile").to_owned(),
        },
    ]);
    if custom {
        controls.push(SettingsControl::Command {
            command: SettingsCommand::DeleteEqualizerProfile,
            label: catalog.text("delete_equalizer_profile").to_owned(),
        });
    }
    controls
}

/// Python `equalizer_preset_options` with `equalizer_preset_labels`.
fn equalizer_preset_options(
    catalog: &TranslationCatalog,
    equalizer: &EqualizerSettings,
) -> Vec<SettingsChoiceOption> {
    equalizer
        .preset_options()
        .into_iter()
        .map(|id| {
            let label = equalizer.preset_label(catalog, &id);
            SettingsChoiceOption::labeled(id, label)
        })
        .collect()
}

#[allow(clippy::too_many_lines)]
fn download_controls(
    catalog: &TranslationCatalog,
    settings: &SettingsDocument,
) -> Vec<SettingsControl> {
    let audio_quality_options = crate::youtube_extras::AUDIO_QUALITY_VALUES
        .into_iter()
        .map(|value| {
            SettingsChoiceOption::labeled(value, crate::youtube_extras::audio_quality_label(value))
        })
        .collect();
    vec![
        checkbox(
            SettingId::ConfirmBeforeDownload,
            "confirm_download",
            settings.confirm_before_download,
            catalog,
        ),
        checkbox(
            SettingId::OpenFolderAfterDownload,
            "open_after_download",
            settings.open_folder_after_download,
            catalog,
        ),
        checkbox(
            SettingId::PopupWhenDownloadComplete,
            "download_complete_popup",
            settings.popup_when_download_complete,
            catalog,
        ),
        checkbox(
            SettingId::PopupWhenConversionComplete,
            "conversion_complete_popup",
            settings.popup_when_conversion_complete,
            catalog,
        ),
        checkbox(
            SettingId::AskDownloadLocationEachTime,
            "ask_download_location_each_time",
            settings.ask_download_location_each_time,
            catalog,
        ),
        choice_raw(
            SettingId::AudioFormat,
            "audio_format",
            &settings.audio_format,
            &["mp3", "m4a", "opus", "wav", "flac"],
            SettingsValueType::String,
            catalog,
        ),
        SettingsControl::Choice {
            setting: SettingId::AudioQuality,
            label: catalog.text("audio_quality").to_owned(),
            value: settings.audio_quality.clone(),
            value_type: SettingsValueType::String,
            options: audio_quality_options,
        },
        choice_labeled(
            SettingId::VideoFormat,
            "video_format",
            &settings.video_format,
            &[
                ("mp4", "video_format_mp4_recommended"),
                ("best-any", "video_format_best_available"),
                ("mp4-single", "video_format_mp4_single"),
                ("smallest", "video_format_smallest"),
            ],
            catalog,
        ),
        choice_raw(
            SettingId::MaxVideoHeight,
            "max_height",
            &settings.max_video_height.to_string(),
            &["0", "360", "480", "720", "1080", "1440", "2160"],
            SettingsValueType::Integer,
            catalog,
        ),
        text(
            SettingId::FilenameTemplate,
            "filename_template",
            &settings.filename_template,
            false,
            catalog,
        ),
        text(
            SettingId::SubtitleLanguages,
            "subtitle_langs",
            &settings.subtitle_languages,
            false,
            catalog,
        ),
        checkbox(
            SettingId::QuietDownloads,
            "quiet_downloads",
            settings.quiet_downloads,
            catalog,
        ),
        checkbox(
            SettingId::KeepPlaylistOrder,
            "playlist_order",
            settings.keep_playlist_order,
            catalog,
        ),
        checkbox(
            SettingId::WriteThumbnail,
            "write_thumbnail",
            settings.write_thumbnail,
            catalog,
        ),
        checkbox(
            SettingId::WriteDescription,
            "write_description",
            settings.write_description,
            catalog,
        ),
        checkbox(
            SettingId::WriteInfoJson,
            "write_info_json",
            settings.write_info_json,
            catalog,
        ),
        checkbox(
            SettingId::WriteSubtitles,
            "write_subtitles",
            settings.write_subtitles,
            catalog,
        ),
        checkbox(
            SettingId::AutoSubtitles,
            "auto_subtitles",
            settings.auto_subtitles,
            catalog,
        ),
        checkbox(
            SettingId::EmbedMetadata,
            "embed_metadata",
            settings.embed_metadata,
            catalog,
        ),
        checkbox(
            SettingId::EmbedThumbnail,
            "embed_thumbnail",
            settings.embed_thumbnail,
            catalog,
        ),
        checkbox(
            SettingId::EmbedChapters,
            "embed_chapters",
            settings.embed_chapters,
            catalog,
        ),
        checkbox(
            SettingId::SponsorblockRemove,
            "sponsorblock_remove",
            settings.sponsorblock_remove,
            catalog,
        ),
        checkbox(
            SettingId::RestrictFilenames,
            "restrict_filenames",
            settings.restrict_filenames,
            catalog,
        ),
        checkbox(
            SettingId::DownloadArchive,
            "download_archive",
            settings.download_archive,
            catalog,
        ),
    ]
}

fn library_controls(
    catalog: &TranslationCatalog,
    settings: &SettingsDocument,
) -> Vec<SettingsControl> {
    vec![
        checkbox(
            SettingId::EnableTrending,
            "enable_trending",
            settings.enable_trending,
            catalog,
        ),
        checkbox(
            SettingId::EnableHistory,
            "enable_history",
            settings.enable_history,
            catalog,
        ),
        choice_raw(
            SettingId::HistoryLimit,
            "history_limit",
            &settings.history_limit.to_string(),
            &["100", "250", "500", "1000", "2000"],
            SettingsValueType::Integer,
            catalog,
        ),
        checkbox(
            SettingId::SubscriptionCheckEnabled,
            "subscription_check_enabled",
            settings.subscription_check_enabled,
            catalog,
        ),
        interval_choice(
            SettingId::SubscriptionCheckIntervalHours,
            "subscription_check_interval",
            settings.subscription_check_interval_hours,
            catalog,
        ),
        SettingsControl::Command {
            command: SettingsCommand::CheckSubscriptions,
            label: catalog.text("subscription_check_now").to_owned(),
        },
    ]
}

fn podcast_controls(
    catalog: &TranslationCatalog,
    settings: &SettingsDocument,
) -> Vec<SettingsControl> {
    vec![
        checkbox(
            SettingId::EnablePodcastsRss,
            "enable_podcasts_rss",
            settings.enable_podcasts_rss,
            catalog,
        ),
        SettingsControl::ReadOnlyText {
            id: "podcast_source",
            label: catalog.text("podcast_source").to_owned(),
            value: catalog.text("podcast_source_info").to_owned(),
        },
        choice_labeled(
            SettingId::PodcastSearchProvider,
            "podcast_search_provider",
            &settings.podcast_search_provider,
            &[("apple", "podcast_search_provider_apple")],
            catalog,
        ),
        choice_raw(
            SettingId::PodcastSearchCountry,
            "podcast_search_country",
            &settings.podcast_search_country,
            PODCAST_COUNTRIES,
            SettingsValueType::String,
            catalog,
        ),
        choice_raw(
            SettingId::PodcastSearchLimit,
            "podcast_search_limit",
            &settings.podcast_search_limit.to_string(),
            &["10", "20", "50", "100", "150", "200"],
            SettingsValueType::Integer,
            catalog,
        ),
        choice_raw(
            SettingId::RssMaxItems,
            "rss_episode_batch_size",
            &settings.rss_max_items.to_string(),
            &["25", "50", "100", "200", "500"],
            SettingsValueType::Integer,
            catalog,
        ),
        checkbox(
            SettingId::RssRefreshOnStartup,
            "rss_refresh_on_startup",
            settings.rss_refresh_on_startup,
            catalog,
        ),
        checkbox(
            SettingId::RssAutoRefreshEnabled,
            "rss_auto_refresh_enabled",
            settings.rss_auto_refresh_enabled,
            catalog,
        ),
        interval_choice(
            SettingId::RssRefreshIntervalHours,
            "rss_refresh_interval",
            settings.rss_refresh_interval_hours,
            catalog,
        ),
    ]
}

fn notification_controls(
    catalog: &TranslationCatalog,
    settings: &SettingsDocument,
) -> Vec<SettingsControl> {
    vec![
        checkbox(
            SettingId::WindowsNotifications,
            "windows_notifications",
            settings.windows_notifications,
            catalog,
        ),
        checkbox(
            SettingId::DownloadNotifications,
            "download_notifications",
            settings.download_notifications,
            catalog,
        ),
        checkbox(
            SettingId::SubscriptionNotifications,
            "subscription_notifications",
            settings.subscription_notifications,
            catalog,
        ),
        checkbox(
            SettingId::SpotifySubscriptionNotifications,
            "spotify_subscription_notifications",
            settings.spotify_subscription_notifications,
            catalog,
        ),
        checkbox(
            SettingId::AppUpdateNotifications,
            "app_update_notifications",
            settings.app_update_notifications,
            catalog,
        ),
    ]
}

#[allow(clippy::too_many_lines)]
fn cookie_controls(
    catalog: &TranslationCatalog,
    settings: &SettingsDocument,
) -> Vec<SettingsControl> {
    let mut controls = vec![
        text(
            SettingId::CookiesFile,
            "cookies",
            &crate::cookies::configured_cookies_display_path(settings),
            false,
            catalog,
        ),
        SettingsControl::Command {
            command: SettingsCommand::ChooseCookiesFile,
            label: catalog.text("choose_cookies_file").to_owned(),
        },
        choice_raw(
            SettingId::CookiesFromBrowser,
            "cookies_from_browser",
            &settings.cookies_from_browser,
            &[
                "none", "chrome", "edge", "firefox", "brave", "chromium", "opera", "vivaldi",
            ],
            SettingsValueType::String,
            catalog,
        ),
        choice_raw(
            SettingId::CookiesBrowserProfile,
            "cookies_browser_profile",
            &settings.cookies_browser_profile,
            &["auto"],
            SettingsValueType::String,
            catalog,
        ),
        SettingsControl::Command {
            command: SettingsCommand::OpenYoutubeLoginProfile,
            label: catalog.text("open_youtube_login_profile").to_owned(),
        },
        SettingsControl::Command {
            command: SettingsCommand::ExportBrowserCookies,
            label: catalog.text("export_browser_cookies").to_owned(),
        },
        // My YouTube (2.2.0).
        checkbox(
            SettingId::YoutubeMarkWatched,
            "youtube_mark_watched",
            settings.youtube_mark_watched,
            catalog,
        ),
        text(SettingId::Proxy, "proxy", &settings.proxy, false, catalog),
        text(
            SettingId::YoutubeDataApiKey,
            "youtube_data_api_key",
            &settings.youtube_data_api_key,
            true,
            catalog,
        ),
        SettingsControl::Command {
            command: SettingsCommand::ObtainYoutubeApiKey,
            label: catalog.text("obtain_youtube_api_key").to_owned(),
        },
        checkbox(
            SettingId::ShowAdvancedNetworkSettings,
            "show_advanced_network_settings",
            settings.show_advanced_network_settings,
            catalog,
        ),
    ];
    if settings.show_advanced_network_settings {
        controls.extend([
            text(
                SettingId::CookieUserAgent,
                "cookie_user_agent",
                &settings.cookie_user_agent,
                false,
                catalog,
            ),
            text(
                SettingId::RateLimit,
                "rate_limit",
                &settings.rate_limit,
                false,
                catalog,
            ),
            text(
                SettingId::FfmpegLocation,
                "ffmpeg",
                &settings.ffmpeg_location,
                false,
                catalog,
            ),
            choice_raw(
                SettingId::ConcurrentFragments,
                "fragments",
                &settings.concurrent_fragments.to_string(),
                &["1", "2", "4", "8", "16"],
                SettingsValueType::Integer,
                catalog,
            ),
        ]);
    }
    controls.extend([
        choice_raw(
            SettingId::Retries,
            "retries",
            &settings.retries.to_string(),
            &["0", "3", "5", "10", "20"],
            SettingsValueType::Integer,
            catalog,
        ),
        choice_raw(
            SettingId::SocketTimeout,
            "timeout",
            &settings.socket_timeout.to_string(),
            &["5", "10", "20", "30", "60"],
            SettingsValueType::Integer,
            catalog,
        ),
    ]);
    controls
}

fn audiovault_controls(
    catalog: &TranslationCatalog,
    settings: &SettingsDocument,
) -> Vec<SettingsControl> {
    vec![
        text(
            SettingId::AudiovaultEmail,
            "audiovault_email",
            &settings.audiovault_email,
            false,
            catalog,
        ),
        SettingsControl::Command {
            command: SettingsCommand::AudiovaultLogin,
            label: catalog.text("audiovault_login").to_owned(),
        },
        SettingsControl::Command {
            command: SettingsCommand::AudiovaultLogout,
            label: catalog.text("audiovault_logout").to_owned(),
        },
        SettingsControl::Command {
            command: SettingsCommand::AudiovaultRegister,
            label: catalog.text("register").to_owned(),
        },
    ]
}

/// The fields of the Spotify settings dialog, in its order.
fn spotify_controls(
    catalog: &TranslationCatalog,
    settings: &SettingsDocument,
    spotify: SpotifySettings,
) -> Vec<SettingsControl> {
    let texts = |keys: &[&str]| -> Vec<String> {
        keys.iter()
            .map(|key| catalog.text(key).to_owned())
            .collect()
    };
    vec![
        SettingsControl::SpotifyChoice {
            field: SpotifyField::Quality,
            label: catalog.text("spotify_quality").to_owned(),
            selected: Quality::ALL
                .iter()
                .position(|value| *value == spotify.quality)
                .unwrap_or_default(),
            options: texts(&[
                "spotify_quality_normal",
                "spotify_quality_high",
                "spotify_quality_very_high",
            ]),
        },
        SettingsControl::SpotifyNormalisation {
            label: catalog.text("spotify_normalisation").to_owned(),
            checked: spotify.normalisation,
        },
        SettingsControl::SpotifyChoice {
            field: SpotifyField::Autoplay,
            label: catalog.text("spotify_autoplay").to_owned(),
            selected: Autoplay::ALL
                .iter()
                .position(|value| *value == spotify.autoplay)
                .unwrap_or_default(),
            options: texts(&[
                "spotify_autoplay_account",
                "spotify_autoplay_on",
                "spotify_autoplay_off",
            ]),
        },
        SettingsControl::SpotifyChoice {
            field: SpotifyField::LibraryOrder,
            label: catalog.text("spotify_library_order").to_owned(),
            selected: LibraryOrder::ALL
                .iter()
                .position(|value| *value == spotify.library_order)
                .unwrap_or_default(),
            options: texts(&[
                "spotify_order_recents",
                "spotify_order_recently_added",
                "spotify_order_alphabetical",
                "spotify_order_creator",
                "spotify_order_custom",
            ]),
        },
        SettingsControl::SpotifyListeningHistory {
            label: catalog.text("spotify_listening_history").to_owned(),
            checked: spotify.listening_history,
        },
        SettingsControl::SpotifyKeyCache {
            label: catalog.text("spotify_key_cache").to_owned(),
            checked: spotify.key_cache,
        },
        checkbox(
            SettingId::SpotifySubscriptionCheckEnabled,
            "spotify_subscription_check_enabled",
            settings.spotify_subscription_check_enabled,
            catalog,
        ),
        checkbox(
            SettingId::SpotifyFollowPlaylists,
            "spotify_follow_playlists",
            settings.spotify_follow_playlists,
            catalog,
        ),
        SettingsControl::Command {
            command: SettingsCommand::SpotifyReleases,
            label: catalog.text("spotify_releases_settings").to_owned(),
        },
        SettingsControl::Command {
            command: SettingsCommand::CheckSpotifySubscriptions,
            label: catalog.text("spotify_subscriptions_check_now").to_owned(),
        },
    ]
}

fn shortcut_controls(
    catalog: &TranslationCatalog,
    settings: &SettingsDocument,
) -> Vec<SettingsControl> {
    let actions = crate::shortcut_catalog::shortcut_actions(catalog, settings);
    let first = actions.first().cloned();
    // Search and filter come first; Tab from the category list goes
    // straight to the commands of the selected category.
    let mut controls = vec![
        SettingsControl::ShortcutSearch {
            label: catalog.text("shortcut_search_all").to_owned(),
        },
        SettingsControl::ShortcutFilter {
            label: catalog.text("shortcut_filter").to_owned(),
            options: [
                "shortcut_filter_all",
                "shortcut_filter_assigned",
                "shortcut_filter_unassigned",
                "shortcut_filter_changed",
            ]
            .iter()
            .map(|key| catalog.text(key).to_owned())
            .collect(),
        },
        SettingsControl::ShortcutCategoryList {
            label: catalog.text("shortcut_categories").to_owned(),
            categories: crate::shortcut_catalog::SHORTCUT_CATEGORIES
                .iter()
                .map(|category| {
                    SettingsChoiceOption::labeled(category.id, catalog.text(category.label_key))
                })
                .collect(),
        },
        SettingsControl::ShortcutActionList {
            label: catalog.text("shortcut_actions").to_owned(),
            actions,
        },
    ];
    if let Some(first) = first {
        controls.push(SettingsControl::ShortcutCapture {
            label: format!(
                "{}. {}",
                catalog.text("shortcut_value"),
                catalog.text("shortcut_capture_hint")
            ),
            action_id: first.action_id,
            value: first.shortcut,
        });
    }
    for (command, key) in [
        (
            SettingsCommand::EditShortcutAlternatives,
            "shortcut_edit_alternatives",
        ),
        (SettingsCommand::ResetShortcut, "shortcut_reset_action"),
        (SettingsCommand::ClearShortcut, "shortcut_clear_action"),
        (
            SettingsCommand::ResetShortcutCategory,
            "shortcut_reset_category",
        ),
    ] {
        controls.push(SettingsControl::Command {
            command,
            label: catalog.text(key).to_owned(),
        });
    }
    controls
}

fn text(
    setting: SettingId,
    label_key: &str,
    value: &str,
    secret: bool,
    catalog: &TranslationCatalog,
) -> SettingsControl {
    SettingsControl::Text {
        setting,
        label: catalog.text(label_key).to_owned(),
        value: value.to_owned(),
        secret,
    }
}

fn integer(
    setting: SettingId,
    label_key: &str,
    value: i64,
    minimum: i64,
    maximum: i64,
    catalog: &TranslationCatalog,
) -> SettingsControl {
    SettingsControl::Integer {
        setting,
        label: catalog.text(label_key).to_owned(),
        value,
        minimum,
        maximum,
    }
}

/// The seek step, with the amounts Shift and a digit select (up to ten
/// minutes) and the current value when it is a custom one.
fn seek_amount_choice(
    settings: &SettingsDocument,
    catalog: &TranslationCatalog,
) -> SettingsControl {
    let mut options: Vec<f64> = vec![
        0.1, 0.25, 0.5, 0.75, 1.0, 1.5, 2.0, 2.5, 3.0, 4.0, 5.0, 7.5, 10.0, 15.0, 20.0, 30.0, 45.0,
        60.0, 120.0, 180.0, 300.0, 600.0,
    ];
    if !options
        .iter()
        .any(|option| (option - settings.seek_seconds).abs() < 1e-9)
    {
        options.push(settings.seek_seconds);
        options.sort_by(f64::total_cmp);
    }
    let options: Vec<String> = options.into_iter().map(compact_number).collect();
    let options: Vec<&str> = options.iter().map(String::as_str).collect();
    choice_raw(
        SettingId::SeekSeconds,
        "seek_seconds",
        &compact_number(settings.seek_seconds),
        &options,
        SettingsValueType::Float,
        catalog,
    )
}

/// 2.1: what a setting does, spoken when F1 is pressed on its control.
#[must_use]
pub fn setting_help(catalog: &TranslationCatalog, setting: SettingId) -> String {
    let key = format!("setting_help_{}", setting.key());
    // A Mac wording where the Windows one names the system tray.
    let mac_key = format!("{key}_mac");
    let key = if cfg!(target_os = "macos") && catalog.text(&mac_key) != mac_key {
        mac_key
    } else {
        key
    };
    let text = catalog.text(&key);
    if text == key {
        catalog.text("setting_help_missing").to_owned()
    } else {
        mac_shortcuts(text)
    }
}

/// The shortcuts a help text names ("Ctrl+Alt+Shift+V"), as the Mac
/// keyboard has them ("Command+Option+Shift+V"); other words stay.
fn mac_shortcuts(text: &str) -> String {
    if !cfg!(target_os = "macos") {
        return text.to_owned();
    }
    text.split(' ')
        .map(|word| {
            let chord = word.trim_end_matches(|character: char| !character.is_alphanumeric());
            if chord.contains('+') && apricot_core::shortcut::ShortcutChord::parse(chord).is_some()
            {
                word.replacen(chord, &apricot_core::shortcut::display_shortcut(chord), 1)
            } else {
                word.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn choice_raw(
    setting: SettingId,
    label_key: &str,
    value: &str,
    options: &[&str],
    value_type: SettingsValueType,
    catalog: &TranslationCatalog,
) -> SettingsControl {
    SettingsControl::Choice {
        setting,
        label: catalog.text(label_key).to_owned(),
        value: value.to_owned(),
        value_type,
        options: options
            .iter()
            .map(|option| SettingsChoiceOption::raw(*option))
            .collect(),
    }
}

fn choice_labeled(
    setting: SettingId,
    label_key: &str,
    value: &str,
    options: &[(&str, &str)],
    catalog: &TranslationCatalog,
) -> SettingsControl {
    SettingsControl::Choice {
        setting,
        label: catalog.text(label_key).to_owned(),
        value: value.to_owned(),
        value_type: SettingsValueType::String,
        options: options
            .iter()
            .map(|(option, key)| SettingsChoiceOption::labeled(*option, catalog.text(key)))
            .collect(),
    }
}

fn interval_choice(
    setting: SettingId,
    label_key: &str,
    value: f64,
    catalog: &TranslationCatalog,
) -> SettingsControl {
    let options = ["0.5", "1", "2", "3", "6", "12", "24"]
        .into_iter()
        .map(|option| {
            let label = match option {
                "0.5" => catalog.text("interval_30_minutes").to_owned(),
                "1" => catalog.text("interval_1_hour").to_owned(),
                hours => catalog.text("interval_hours").replace("{hours}", hours),
            };
            SettingsChoiceOption::labeled(option, label)
        })
        .collect();
    SettingsControl::Choice {
        setting,
        label: catalog.text(label_key).to_owned(),
        value: compact_number(value),
        value_type: SettingsValueType::Float,
        options,
    }
}

const PODCAST_COUNTRIES: &[&str] = &[
    "US", "SI", "GB", "DE", "FR", "ES", "IT", "AT", "HR", "RS", "CA", "AU", "NL", "SE", "PL", "AR",
    "BE", "BR", "CH", "CL", "CO", "CZ", "DK", "EG", "FI", "GR", "HK", "HU", "ID", "IE", "IL", "IN",
    "JP", "KR", "MX", "NO", "NZ", "PH", "PT", "RO", "RU", "SG", "SK", "TH", "TR", "TW", "UA", "VN",
    "ZA",
];

fn checkbox(
    setting: SettingId,
    label_key: &str,
    checked: bool,
    catalog: &TranslationCatalog,
) -> SettingsControl {
    SettingsControl::Checkbox {
        setting,
        label: catalog.text(label_key).to_owned(),
        checked,
    }
}

fn compact_number(value: f64) -> String {
    if value.fract().abs() < f64::EPSILON {
        format!("{value:.0}")
    } else {
        value.to_string()
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use apricot_core::{CUSTOMIZABLE_MAIN_MENU, SettingId, SettingsSection};
    use apricot_storage::SettingsDocument;

    use crate::english_catalog;

    use super::{SettingsControl, SettingsScreenModel};

    #[test]
    fn help_texts_name_the_keys_of_this_computer() {
        let catalog = english_catalog();
        let help = super::setting_help(&catalog, SettingId::AnnouncementVerbosity);
        if cfg!(target_os = "macos") {
            assert!(help.contains("Command+Option+Shift+V"), "{help}");
            let tray = super::setting_help(&catalog, SettingId::CloseToTray);
            assert!(
                tray.contains("menu bar") && !tray.contains("Alt+F4"),
                "{tray}"
            );
        } else {
            assert!(help.contains("Ctrl+Alt+Shift+V"), "{help}");
        }
    }

    #[test]
    fn every_setting_control_has_its_own_f1_help() {
        let catalog = english_catalog();
        let settings = SettingsDocument {
            show_advanced_network_settings: true,
            ..SettingsDocument::default()
        };
        let missing = catalog.text("setting_help_missing").to_owned();
        let mut checked = 0;
        for section in SettingsSection::ALL {
            let model = SettingsScreenModel::build(
                &catalog,
                &settings,
                Path::new(r"C:\Profile\settings.json"),
                *section,
            );
            for control in &model.controls {
                let setting = match control {
                    SettingsControl::Text { setting, .. }
                    | SettingsControl::Choice { setting, .. }
                    | SettingsControl::Checkbox { setting, .. }
                    | SettingsControl::Integer { setting, .. }
                    | SettingsControl::IntegerSlider { setting, .. } => *setting,
                    _ => continue,
                };
                assert_ne!(
                    super::setting_help(&catalog, setting),
                    missing,
                    "{} has no F1 help",
                    setting.key()
                );
                checked += 1;
            }
        }
        assert!(checked >= 100, "only {checked} settings were checked");
    }

    #[test]
    fn settings_shell_has_all_sections_in_canonical_order() {
        let model = SettingsScreenModel::build(
            &english_catalog(),
            &SettingsDocument::default(),
            Path::new(r"C:\Profile\settings.json"),
            SettingsSection::General,
        );
        assert_eq!(model.sections.len(), 14);
        assert_eq!(model.sections[0].section, SettingsSection::General);
        assert_eq!(model.sections[1].section, SettingsSection::MainMenu);
        assert_eq!(model.selected_section, SettingsSection::General);
        assert_eq!(model.section_list_name, "Settings sections");
    }

    #[test]
    fn general_controls_are_grouped_and_keep_current_values() {
        let settings = SettingsDocument {
            language: "sl".to_owned(),
            results_limit: 50,
            ..SettingsDocument::default()
        };
        let model = SettingsScreenModel::build(
            &english_catalog(),
            &settings,
            Path::new(r"C:\Profile\settings.json"),
            SettingsSection::General,
        );
        // macOS adds "Import data from Windows" after "Set default player";
        // 2.3 adds Sync and backups (Google Drive).
        let mac = usize::from(cfg!(target_os = "macos"));
        assert_eq!(model.controls.len(), 28 + mac);
        assert!(matches!(
            &model.controls[0],
            SettingsControl::Choice {
                setting: SettingId::Language,
                value,
                options,
                ..
            } if value == "sl" && options.len() == 27
        ));
        // 2.1.1 (Urh): named groups in a sensible order; the announcement
        // length opens "Announcements and lists".
        let names: Vec<_> = model
            .groups
            .iter()
            .map(|group| group.label.as_str())
            .collect();
        assert_eq!(
            names,
            [
                "Language and files",
                "Announcements and lists",
                "ApricotPlayer updates",
                "yt-dlp",
                "Window behavior",
                "Tools and backups"
            ]
        );
        assert_eq!((model.groups[0].first, model.groups[0].last), (0, 4 + mac));
        assert!(matches!(
            &model.controls[5 + mac],
            SettingsControl::Choice {
                setting: SettingId::AnnouncementVerbosity,
                label,
                ..
            } if label == "Announcement verbosity"
        ));
        assert!(matches!(
            &model.controls[7 + mac],
            SettingsControl::Choice {
                setting: SettingId::ResultsLimit,
                value,
                ..
            } if value == "50"
        ));
        let ytdlp = &model.groups[3];
        assert!(matches!(
            &model.controls[ytdlp.first],
            SettingsControl::Checkbox {
                setting: SettingId::AutoUpdateYtdlp,
                ..
            }
        ));
        // Groups follow each other without a gap; Reset stays outside.
        for pair in model.groups.windows(2) {
            assert_eq!(pair[0].last + 1, pair[1].first);
        }
        assert_eq!(
            model.groups.last().map(|group| group.last),
            Some(model.controls.len() - 2)
        );
    }

    #[test]
    fn main_menu_customization_is_nineteen_real_checkboxes() {
        let settings = SettingsDocument {
            main_menu_hidden_actions: vec!["search".to_owned()],
            ..SettingsDocument::default()
        };
        let model = SettingsScreenModel::build(
            &english_catalog(),
            &settings,
            Path::new("settings.json"),
            SettingsSection::MainMenu,
        );
        assert_eq!(model.controls.len(), CUSTOMIZABLE_MAIN_MENU.len() + 1);
        assert!(matches!(
            &model.controls[0],
            SettingsControl::MenuItemCheckbox {
                action_id: "current_downloads",
                checked: true,
                ..
            }
        ));
        assert!(model.controls.iter().any(|control| matches!(
            control,
            SettingsControl::MenuItemCheckbox {
                action_id: "search",
                checked: false,
                ..
            }
        )));
        assert!(model.controls.iter().all(|control| !matches!(
            control,
            SettingsControl::MenuItemCheckbox {
                action_id: "settings" | "exit",
                ..
            }
        )));
    }

    #[test]
    fn spotify_section_shows_and_applies_the_spotify_settings() {
        use apricot_spotify::settings::{Autoplay, LibraryOrder, Quality, SpotifySettings};

        let spotify = SpotifySettings {
            quality: Quality::High,
            normalisation: true,
            listening_history: false,
            autoplay: Autoplay::Off,
            library_order: LibraryOrder::Alphabetical,
            key_cache: true,
            defaults: 1,
        };
        let model = SettingsScreenModel::build_with_spotify(
            &english_catalog(),
            &SettingsDocument::default(),
            Path::new("settings.json"),
            SettingsSection::Spotify,
            spotify,
        );
        let selections: Vec<_> = model
            .controls
            .iter()
            .filter_map(|control| match control {
                SettingsControl::SpotifyChoice {
                    field,
                    selected,
                    options,
                    ..
                } => Some((*field, *selected, options.len())),
                _ => None,
            })
            .collect();
        assert_eq!(
            selections,
            [
                (super::SpotifyField::Quality, 1, 3),
                (super::SpotifyField::Autoplay, 2, 3),
                (super::SpotifyField::LibraryOrder, 2, 5),
            ]
        );
        assert!(model.controls.iter().any(|control| matches!(
            control,
            SettingsControl::SpotifyNormalisation { checked: true, .. }
        )));
        assert!(matches!(
            model.controls.last(),
            Some(SettingsControl::Command {
                command: super::SettingsCommand::ResetSection,
                ..
            })
        ));

        assert!(model.controls.iter().any(|control| matches!(
            control,
            SettingsControl::SpotifyListeningHistory { checked: false, .. }
        )));
        assert!(model.controls.iter().any(|control| matches!(
            control,
            SettingsControl::SpotifyKeyCache { checked: true, .. }
        )));
        let mut changed = spotify;
        super::SpotifyField::Quality.apply(&mut changed, 2);
        super::SpotifyField::LibraryOrder.apply(&mut changed, 9);
        assert_eq!(changed.quality, Quality::VeryHigh);
        assert_eq!(changed.library_order, LibraryOrder::Alphabetical);
    }

    #[test]
    fn implemented_sections_preserve_complete_control_counts() {
        let settings = SettingsDocument::default();
        let expected = [
            // 2.1 adds the yt-dlp channel and appends integrations, global
            // shortcuts and the four import and export commands; 2.1.8
            // appends "Delete all ApricotPlayer data"; 2.3 adds Sync and
            // backups (Google Drive).
            (
                SettingsSection::General,
                28 + usize::from(cfg!(target_os = "macos")),
            ),
            // 19 Python items, Spotify, My YouTube (2.2.0), the four 2.1
            // entries, Sync and backups (2.3) and the reset button.
            (SettingsSection::MainMenu, 27),
            // 2.1 adds "Custom seek amount" and "Open a file from the
            // system with" and appends "Audio processing" and "Playback
            // transitions".
            // 2.1.8 adds "Playback pitch" after "Playback speed"; 2.2.0
            // moves the resume menu choice to Customize main menu.
            (SettingsSection::Playback, 40),
            // 2.1 appends "Bass boost intensity".
            (SettingsSection::Equalizer, 4),
            // 2.1 adds chapters and SponsorBlock and appends "Converter
            // options".
            (SettingsSection::Downloads, 26),
            (SettingsSection::Library, 7),
            (SettingsSection::Podcasts, 10),
            // 2.1.3 adds Spotify subscription notifications.
            (SettingsSection::Notifications, 6),
            // 2.2.0 adds "Mark played videos as watched on YouTube".
            (SettingsSection::Cookies, 14),
            (SettingsSection::Audiovault, 5),
            // 2.1.3 adds two subscription checkboxes and Check now.
            (SettingsSection::Spotify, 11),
            (SettingsSection::Sync, 2),
            // Recording has no reset button yet.
            (SettingsSection::Recording, 1),
            // Search, categories, filter, list, capture, four commands, reset.
            (SettingsSection::Shortcuts, 10),
        ];
        for (section, count) in expected {
            let model = SettingsScreenModel::build(
                &english_catalog(),
                &settings,
                Path::new("settings.json"),
                section,
            );
            assert_eq!(model.controls.len(), count, "{}", section.id());
        }
    }

    #[test]
    fn advanced_network_controls_are_conditional_without_losing_values() {
        let settings = SettingsDocument {
            show_advanced_network_settings: true,
            concurrent_fragments: 8,
            ..SettingsDocument::default()
        };
        let model = SettingsScreenModel::build(
            &english_catalog(),
            &settings,
            Path::new("settings.json"),
            SettingsSection::Cookies,
        );
        assert_eq!(model.controls.len(), 18);
        assert!(model.controls.iter().any(|control| matches!(
            control,
            SettingsControl::Choice {
                setting: SettingId::ConcurrentFragments,
                value,
                ..
            } if value == "8"
        )));
    }

    #[test]
    fn enabled_equalizer_exposes_fifteen_independent_band_sliders() {
        let settings = SettingsDocument {
            global_equalizer_enabled: true,
            ..SettingsDocument::default()
        };
        let model = SettingsScreenModel::build(
            &english_catalog(),
            &settings,
            Path::new("settings.json"),
            SettingsSection::Equalizer,
        );
        assert_eq!(model.controls.len(), 26);
        // Bass boost intensity follows clipping protection, Medium by default.
        assert!(matches!(
            &model.controls[2],
            SettingsControl::Choice {
                setting: SettingId::BassBoostIntensity,
                value,
                options,
                ..
            } if value == "medium" && options.len() == 4
        ));
        let bands: Vec<_> = model
            .controls
            .iter()
            .filter_map(|control| match control {
                SettingsControl::EqualizerBandSlider { band_id, .. } => Some(*band_id),
                _ => None,
            })
            .collect();
        assert_eq!(
            bands,
            [
                "25", "31", "62", "100", "125", "250", "400", "500", "1000", "1600", "2000",
                "4000", "8000", "10000", "16000"
            ]
        );
    }

    #[test]
    fn shortcut_editor_projects_all_actions_into_one_accessible_list() {
        let model = SettingsScreenModel::build(
            &english_catalog(),
            &SettingsDocument::default(),
            Path::new("settings.json"),
            SettingsSection::Shortcuts,
        );
        assert!(matches!(
            model.controls.iter().find(|control| matches!(control, SettingsControl::ShortcutActionList { .. })).expect("shortcut list"),
            SettingsControl::ShortcutActionList { actions, .. } if actions.len() == super::ACTIONS.len()
        ));
        assert!(matches!(
            model.controls.iter().find(|control| matches!(control, SettingsControl::ShortcutCapture { .. })).expect("capture field"),
            SettingsControl::ShortcutCapture { action_id, value, .. }
                if action_id == "open_main_menu" && value == "Ctrl+Alt+M"
        ));
        assert!(
            model
                .controls
                .iter()
                .any(|control| matches!(control, SettingsControl::ShortcutSearch { .. }))
        );
        assert!(model.controls.iter().any(|control| matches!(control, SettingsControl::ShortcutCategoryList { categories, .. } if categories.iter().any(|category| category.value == "spotify"))));
    }
}
