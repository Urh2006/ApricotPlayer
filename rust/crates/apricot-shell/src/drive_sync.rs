//! Google Drive sync and backups, shared by both native frontends.
//!
//! The window (Windows `drive_sync_win32`, macOS through [`crate::Shell`])
//! calls [`DriveSync::tick`] about once a second. Network work runs on one
//! worker thread; its result is written to the profile on the UI thread only
//! when no dialog or the Settings window is open, so a synced file never
//! replaces data the user is editing. Every screen is a modal list or form,
//! so the whole feature works from the keyboard and with a screen reader.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    time::{Duration, Instant, SystemTime},
};

use apricot_app::Application;
use apricot_core::TranslationCatalog;
use apricot_storage::AppNotification;
use apricot_sync::{
    Error, Zeroizing,
    engine::{self, BackupKey, Decision, Job, Outcome, State},
    merge::Conflict,
    policy::{Backup, Category, Initial, Mode, Strategy},
};
use chrono::{DateTime, Utc};

use crate::{ChoiceDialog, FeatureForm, FormField, FormValue, FormValues};

/// How often the window calls [`DriveSync::tick`].
pub const TICK_SECONDS: f64 = 1.0;

/// The profile files whose changes start a sync after the quiet period.
const WATCHED: [&str; 12] = [
    "settings.json",
    "playback_positions.json",
    "favorites.json",
    "bookmarks.json",
    "history.json",
    "playlists.json",
    "subscriptions.json",
    "rss_feeds.json",
    "playback_queue.json",
    "notifications.json",
    "radio.json",
    "iptv-sources.json",
];

/// The first automatic sync waits this long, so the start stays fast.
const STARTUP_DELAY: Duration = Duration::from_secs(4);
/// A failed automatic sync without a network is tried again after this.
const OFFLINE_RETRY: Duration = Duration::from_secs(60);
/// The exit sync never keeps the closing app alive longer than this.
const EXIT_LIMIT: Duration = Duration::from_secs(20);
/// Notification kind; never synced (see `apricot_sync::profile`).
const NOTIFICATION_KIND: &str = "drive_sync";

/// What the sync screens need from the native window.
pub trait DriveSyncUi {
    /// A menu choice just closed. Apply a completed job before opening
    /// another dialog, subject to the same view guards as the timer.
    fn finish_pending(&mut self, sync: &mut DriveSync, catalog: &TranslationCatalog);

    fn form(&mut self, form: &FeatureForm) -> Option<FormValues>;
    fn choose(&mut self, dialog: &ChoiceDialog) -> Option<usize>;
    /// A warning with Yes and No, No being the default.
    fn ask_yes_no(&mut self, message: &str) -> bool;
    fn copy_text(&mut self, text: &str) -> bool;
    fn save_text_file(&mut self, title: &str, default_name: &str) -> Option<PathBuf>;
    fn choose_folder(&mut self, title: &str) -> Option<PathBuf>;
    /// Spoken once on the status line, without moving focus.
    fn status(&mut self, message: &str);
    fn error(&mut self, message: &str);
}

/// What one [`DriveSync::tick`] asks the window to do.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// Profile files the sync replaced; the window applies them again.
    pub files: Vec<String>,
    /// Shown on the status line.
    pub message: Option<String>,
    /// Speak `message`; only for work the user started and for problems.
    pub announce: bool,
    /// A new recovery key or a question waits: call [`DriveSync::show_pending`].
    pub prompt: bool,
    /// The synced settings changed the equalizer: it replaces the player's.
    pub equalizer_changed: bool,
}

impl Report {
    /// Settings, shortcuts, the main menu or the equalizer changed.
    #[must_use]
    pub fn settings_changed(&self) -> bool {
        self.files.iter().any(|file| file == "settings.json")
    }

    /// Radio or IPTV lists changed.
    #[must_use]
    pub fn stations_changed(&self) -> bool {
        self.files
            .iter()
            .any(|file| file == "radio.json" || file == "iptv-sources.json")
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Kind {
    Connect,
    Automatic,
    Manual,
    Backup,
    List,
    Restore,
    Approve,
    Rekey,
    Resolve,
}

impl Kind {
    /// The user started it and waits for the answer.
    const fn spoken(self) -> bool {
        !matches!(self, Self::Automatic)
    }
}

struct Running {
    kind: Kind,
    receiver: Receiver<Result<Outcome, Error>>,
    cancel: Arc<AtomicBool>,
}

type Signature = Vec<Option<(u64, SystemTime)>>;

/// The sync state of one window.
pub struct DriveSync {
    root: PathBuf,
    /// The legacy profile the application falls back to, if any.
    legacy: Option<PathBuf>,
    loaded: bool,
    /// `None` until Google Drive is connected on this device.
    state: Option<State>,
    running: Option<Running>,
    /// A result that waits until no dialog is open.
    finished: Option<(Kind, Result<Outcome, Error>)>,
    started: bool,
    next: Option<Instant>,
    last_run: Option<Instant>,
    signature: Option<Signature>,
    change_seen: Option<Instant>,
    /// Automatic sync waits for the user (sign-in, password, trust).
    blocked: Option<Error>,
    last_error: Option<Error>,
    /// Devices awaiting approval that were already reported.
    reported_devices: BTreeSet<String>,
    /// The number of conflicts last reported.
    reported_conflicts: usize,
    show_recovery_key: bool,
    /// The backup and categories of the restore that runs, and whether it
    /// already had the password of then: for the questions below.
    restore: Option<(String, BTreeSet<Category>, bool)>,
    /// That restore needs the password of then, or a yes to restore an
    /// unencrypted backup.
    restore_question: Option<Error>,
    /// The profile files when the running job started.
    job_signature: Option<Signature>,
    /// The message of the last finished sync.
    last_message: Option<&'static str>,
}

fn now_local(date: DateTime<Utc>) -> String {
    date.with_timezone(&chrono::Local)
        .format("%Y-%m-%d %H:%M")
        .to_string()
}

/// A watched file other than the ones a job wrote (and the notices it
/// adds) differs between two signatures.
fn changed_besides(before: &Signature, now: &Signature, written: &[String]) -> bool {
    WATCHED
        .iter()
        .zip(before.iter().zip(now))
        .any(|(name, (a, b))| {
            a != b && *name != "notifications.json" && !written.iter().any(|w| w == name)
        })
}

/// Collections the application still reads from the legacy profile while
/// the current file is missing (see `configure_*` in `main.rs`).
const LEGACY_FILES: [&str; 9] = [
    "favorites.json",
    "history.json",
    "notifications.json",
    "subscriptions.json",
    "rss_feeds.json",
    "playlists.json",
    "bookmarks.json",
    "playback_positions.json",
    "playback_queue.json",
];

/// Copies each legacy collection the application is showing into the
/// current profile, so the sync reads what the user sees instead of an empty
/// list and never hides the legacy data behind a new current file.
fn adopt_legacy_files(root: &Path, legacy: &Path) {
    for name in LEGACY_FILES {
        let (current, old) = (root.join(name), legacy.join(name));
        if current.exists() || old.is_symlink() || !old.is_file() {
            continue;
        }
        // Only valid JSON, written whole, so a failed copy never hides the
        // legacy file behind a damaged current one.
        if let Ok(bytes) = std::fs::read(&old)
            && serde_json::from_slice::<serde_json::Value>(&bytes).is_ok()
        {
            let _ = apricot_storage::write_bytes_atomic(&current, &bytes);
        }
    }
}

/// The legacy profile beside `root`, when `root` is this build's data folder.
fn legacy_folder(root: &Path) -> Option<PathBuf> {
    let paths = apricot_platform::discover_app_paths().ok()?;
    (paths.app_data == root).then_some(paths.legacy_app_data)
}

fn signature(root: &Path) -> Signature {
    WATCHED
        .iter()
        .map(|name| {
            let meta = std::fs::metadata(root.join(name)).ok()?;
            Some((meta.len(), meta.modified().ok()?))
        })
        .collect()
}

/// The synced equalizer settings, to tell whether a sync changed them.
fn equalizer(application: &Application) -> Vec<Option<serde_json::Value>> {
    let settings = serde_json::to_value(application.settings()).unwrap_or_default();
    EQUALIZER_SETTINGS
        .iter()
        .map(|key| settings.get(*key).cloned())
        .collect()
}

const EQUALIZER_SETTINGS: [&str; 10] = [
    "global_equalizer_enabled",
    "global_equalizer_preset",
    "global_equalizer_gains",
    "equalizer_preset_gains",
    "equalizer_custom_names",
    "equalizer_db_range",
    "equalizer_clipping_protection",
    "bass_boost_intensity",
    "equalizer_advanced_v1",
    "audio_processing_v1",
];

/// The message key of an error (`apricot_sync::Error` displays its key).
fn error_text(catalog: &TranslationCatalog, error: Error) -> String {
    catalog.text(&error.to_string()).to_owned()
}

fn category_label(catalog: &TranslationCatalog, category: Category) -> String {
    let key = match category {
        Category::Settings => "drive_cat_settings",
        Category::Favorites => "drive_cat_favorites",
        Category::Playlists => "drive_cat_playlists",
        Category::Bookmarks => "drive_cat_bookmarks",
        Category::Positions => "drive_cat_positions",
        Category::History => "drive_cat_history",
        Category::Subscriptions => "drive_cat_subscriptions",
        Category::Podcasts => "drive_cat_podcasts",
        Category::Stations => "drive_cat_stations",
        Category::Equalizer => "drive_cat_equalizer",
        Category::Shortcuts => "drive_cat_shortcuts",
        Category::MainMenu => "drive_cat_main_menu",
        Category::Queue => "drive_cat_queue",
        Category::Notifications => "drive_cat_notifications",
    };
    catalog.text(key).to_owned()
}

fn category_id(category: Category) -> String {
    format!("category_{category:?}").to_lowercase()
}

const MODES: [Mode; 3] = [Mode::Background, Mode::StartupAndExit, Mode::Manual];
const STRATEGIES: [Strategy; 3] = [Strategy::Smart, Strategy::Latest, Strategy::Ask];

fn mode_label(catalog: &TranslationCatalog, mode: Mode) -> String {
    catalog
        .text(match mode {
            Mode::Background => "drive_mode_background",
            Mode::StartupAndExit => "drive_mode_startup_exit",
            Mode::Manual => "drive_mode_manual",
        })
        .to_owned()
}

fn strategy_label(catalog: &TranslationCatalog, strategy: Strategy) -> String {
    catalog
        .text(match strategy {
            Strategy::Smart => "drive_strategy_smart",
            Strategy::Latest => "drive_strategy_latest",
            Strategy::Ask => "drive_strategy_ask",
        })
        .to_owned()
}

/// The device name shown to the other devices until the user renames it.
fn suggested_device_name() -> String {
    let fallback = if cfg!(target_os = "macos") {
        "Mac"
    } else {
        "Windows"
    };
    std::env::var("COMPUTERNAME")
        .ok()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| fallback.to_owned())
}

fn dialog(catalog: &TranslationCatalog, title: &str, choices: Vec<String>) -> ChoiceDialog {
    ChoiceDialog {
        title: title.to_owned(),
        prompt: title.to_owned(),
        list_name: title.to_owned(),
        choices,
        initial: 0,
        ok: catalog.text("open").to_owned(),
        cancel: catalog.text("drive_close").to_owned(),
    }
}

fn record_title(conflict: &Conflict) -> String {
    let value = conflict
        .local
        .value
        .as_ref()
        .or(conflict.remote.value.as_ref());
    value
        .and_then(|value| {
            value["title"]
                .as_str()
                .or(value["name"].as_str())
                .or(value["url"].as_str())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| conflict.key.clone())
}

fn record_date(changed_ms: i64) -> String {
    DateTime::from_timestamp_millis(changed_ms).map_or_else(String::new, now_local)
}

impl DriveSync {
    #[must_use]
    pub fn new(root: PathBuf) -> Self {
        Self {
            legacy: legacy_folder(&root),
            root,
            loaded: false,
            state: None,
            running: None,
            finished: None,
            started: false,
            next: None,
            last_run: None,
            signature: None,
            change_seen: None,
            blocked: None,
            last_error: None,
            reported_devices: BTreeSet::new(),
            reported_conflicts: 0,
            show_recovery_key: false,
            restore: None,
            restore_question: None,
            job_signature: None,
            last_message: None,
        }
    }

    fn ensure_loaded(&mut self) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        if State::exists(&self.root) {
            match State::load(&self.root) {
                Ok(state) => {
                    self.reported_conflicts = state.conflicts.len();
                    self.reported_devices = state
                        .devices
                        .iter()
                        .filter(|(_, device)| !device.approved)
                        .map(|(id, _)| id.clone())
                        .collect();
                    self.state = Some(state);
                }
                Err(error) => self.last_error = Some(error),
            }
        }
    }

    /// Google Drive is connected on this device.
    #[must_use]
    pub fn connected(&mut self) -> bool {
        self.ensure_loaded();
        self.state.is_some()
    }

    /// A worker runs or a result waits to be written.
    #[must_use]
    pub fn busy(&self) -> bool {
        self.running.is_some() || self.finished.is_some()
    }

    fn start(&mut self, kind: Kind, state: State, job: Job) {
        let cancel = match &job {
            Job::Connect { cancel, .. } => Arc::clone(cancel),
            _ => Arc::new(AtomicBool::new(false)),
        };
        if let Some(legacy) = &self.legacy {
            adopt_legacy_files(&self.root, legacy);
        }
        let (sender, receiver) = mpsc::channel();
        let root = self.root.clone();
        std::thread::spawn(move || {
            let _ = sender.send(state.run(&root, &job));
        });
        self.running = Some(Running {
            kind,
            receiver,
            cancel,
        });
        self.job_signature = Some(signature(&self.root));
        self.last_run = Some(Instant::now());
        self.next = None;
    }

    /// Start a job from the current state; `false` while another one runs.
    fn start_job(&mut self, kind: Kind, job: Job) -> bool {
        if self.busy() {
            return false;
        }
        let Some(state) = self.state.clone() else {
            return false;
        };
        self.start(kind, state, job);
        true
    }

    /// The window's timer, about once a second. `busy` is set while a
    /// dialog, the Settings window or a list of synced data is open:
    /// results then wait, so no row the user is on changes under them.
    pub fn tick(
        &mut self,
        application: &mut Application,
        catalog: &TranslationCatalog,
        busy: bool,
    ) -> Option<Report> {
        self.ensure_loaded();
        if let Some(running) = &self.running {
            match running.receiver.try_recv() {
                Ok(result) => {
                    let kind = running.kind;
                    self.running = None;
                    self.finished = Some((kind, result));
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    let kind = running.kind;
                    self.running = None;
                    self.finished = Some((kind, Err(Error::Local)));
                }
            }
        }
        if self.finished.is_some() {
            if busy {
                return None;
            }
            let (kind, result) = self.finished.take()?;
            return Some(self.finish(application, catalog, kind, result));
        }
        self.schedule();
        None
    }

    fn schedule(&mut self) {
        let Some(state) = &self.state else {
            return;
        };
        if self.running.is_some()
            || state.prefs.paused
            || self.blocked.is_some()
            || state.prefs.mode == Mode::Manual
        {
            return;
        }
        let now = Instant::now();
        if !self.started {
            self.started = true;
            self.next = Some(now + STARTUP_DELAY);
            self.signature = Some(signature(&self.root));
        }
        if state.prefs.mode == Mode::Background {
            let current = signature(&self.root);
            if self.signature.as_ref() != Some(&current) {
                self.signature = Some(current);
                self.change_seen = Some(now);
            }
            if let Some(seen) = self.change_seen {
                let settle = seen + Duration::from_secs(u64::from(state.prefs.settle_seconds));
                let spacing = self.last_run.map_or(settle, |last| {
                    last + Duration::from_secs(u64::from(state.prefs.position_seconds))
                });
                let due = settle.max(spacing);
                self.next = Some(self.next.map_or(due, |next| next.min(due)));
            }
            let poll = self.last_run.map(|last| {
                last + Duration::from_secs(u64::from(state.prefs.poll_seconds.max(30)))
            });
            if let Some(poll) = poll {
                self.next = Some(self.next.map_or(poll, |next| next.min(poll)));
            }
        }
        if self.next.is_some_and(|next| now >= next) {
            self.change_seen = None;
            if let Some(state) = self.state.clone() {
                self.start(Kind::Automatic, state, Job::Sync);
            }
        }
    }

    fn notify(application: &mut Application, catalog: &TranslationCatalog, message: &str) {
        let _ = application.add_notification(AppNotification::new(
            NOTIFICATION_KIND,
            catalog.text("drive_sync"),
            message,
            None,
            crate::unix_timestamp(),
        ));
    }

    #[allow(clippy::too_many_lines)] // One linear dialog flow.
    fn finish(
        &mut self,
        application: &mut Application,
        catalog: &TranslationCatalog,
        kind: Kind,
        result: Result<Outcome, Error>,
    ) -> Report {
        let mut report = Report::default();
        let outcome = match result {
            Ok(outcome) => {
                let files: Vec<String> = outcome.changes.names().map(str::to_owned).collect();
                let message = outcome.message;
                match outcome.commit(&self.root) {
                    Ok(state) => Ok((state, files, message)),
                    Err(failed) => {
                        // Google Drive already has this result (a new
                        // password, recovery key or device list): keep it,
                        // and merge the files again on the next sync.
                        if let Some(state) = failed.state {
                            self.adopt(*state, &mut report);
                        }
                        Err(failed.error)
                    }
                }
            }
            Err(error) => Err(error),
        };
        let restore = if kind == Kind::Restore {
            self.restore.take()
        } else {
            None
        };
        match outcome {
            Ok((state, files, message)) if message == "drive_reset" => {
                // Publish this device's data at once; the new recovery key
                // follows with that sync.
                self.adopt(state, &mut report);
                self.blocked = None;
                self.last_error = None;
                self.start_job(Kind::Manual, Job::Sync);
                report.files = files;
                report.message = Some(catalog.text(message).to_owned());
                report.announce = true;
            }
            Ok((state, files, message)) => {
                if !files.is_empty() {
                    let before = equalizer(application);
                    application.reload_synced(&files);
                    report.equalizer_changed = equalizer(application) != before;
                }
                self.blocked = None;
                self.last_error = None;
                let attention = self.attention(application, catalog, &state);
                self.adopt(state, &mut report);
                // After the notices above, which write notifications.json,
                // so they do not start another sync. A file the user changed
                // while the job ran still counts as a change.
                let now = signature(&self.root);
                if let Some(before) = self.job_signature.take()
                    && changed_besides(&before, &now, &files)
                {
                    self.change_seen = Some(Instant::now());
                }
                self.signature = Some(now);
                report.files = files;
                let repeated = self.last_message.replace(message) == Some(message);
                if kind.spoken() || message != "drive_done" {
                    report.message = Some(catalog.text(message).to_owned());
                    // An automatic sync speaks a problem once, not every poll.
                    report.announce = kind.spoken() || !repeated;
                }
                if let Some(attention) = attention {
                    report.message = Some(attention);
                    report.announce = true;
                }
            }
            Err(error @ (Error::BackupLocked | Error::Unencrypted))
                if restore.as_ref().is_some_and(|(_, _, asked)| !asked) =>
            {
                // A backup from before the key changed, or one without
                // encryption: ask the user. Automatic sync goes on.
                self.restore = restore;
                self.restore_question = Some(error);
                report.prompt = true;
            }
            Err(error) => {
                let text = error_text(catalog, error);
                if let Some(state) = &mut self.state {
                    state.log(&error.to_string());
                    let _ = state.save(&self.root);
                }
                match error {
                    Error::Offline => {
                        self.next = Some(Instant::now() + OFFLINE_RETRY);
                    }
                    // The changes are still to send, also at exit.
                    Error::Concurrent => {
                        self.next = Some(Instant::now() + OFFLINE_RETRY);
                        self.change_seen = Some(Instant::now());
                    }
                    Error::Changed => {
                        self.change_seen = Some(Instant::now());
                    }
                    Error::Login
                    | Error::Locked
                    | Error::Untrusted
                    | Error::Configuration
                    | Error::Replaced
                        if kind != Kind::Connect =>
                    {
                        if self.blocked.is_none() {
                            Self::notify(application, catalog, &text);
                        }
                        self.blocked = Some(error);
                    }
                    _ => {}
                }
                let repeated = self.last_message.replace("error") == Some("error")
                    && self.last_error == Some(error);
                let quiet = kind == Kind::Automatic
                    && (repeated
                        || matches!(error, Error::Offline | Error::Changed | Error::Concurrent));
                self.last_error = Some(error);
                if !quiet {
                    report.message = Some(text);
                    report.announce = true;
                }
            }
        }
        report
    }

    /// New devices awaiting approval and new conflicts, once each.
    fn attention(
        &mut self,
        application: &mut Application,
        catalog: &TranslationCatalog,
        state: &State,
    ) -> Option<String> {
        let mut message = None;
        for (id, device) in &state.devices {
            if !device.approved && id != &state.device && self.reported_devices.insert(id.clone()) {
                let text = catalog
                    .text("drive_new_device")
                    .replace("{name}", &device.name);
                Self::notify(application, catalog, &text);
                message = Some(text);
            }
        }
        let conflicts = state.conflicts.len();
        if conflicts > self.reported_conflicts {
            let text = catalog
                .text("drive_conflicts_notice")
                .replace("{count}", &conflicts.to_string());
            Self::notify(application, catalog, &text);
            message = Some(text);
        }
        self.reported_conflicts = conflicts;
        message
    }

    /// Takes a saved state: shows a new recovery key once and removes the
    /// secrets it replaced from the credential store.
    fn adopt(&mut self, state: State, report: &mut Report) {
        if let Some(previous) = &self.state {
            if state.code.is_some() && state.code != previous.code {
                self.show_recovery_key = true;
                report.prompt = true;
            }
            previous.forget_replaced(&state);
        } else if state.code.is_some() {
            self.show_recovery_key = true;
            report.prompt = true;
        }
        self.state = Some(state);
    }

    /// Shows the recovery key a new connection or password produced, or
    /// asks for the earlier password of a backup.
    pub fn show_pending(&mut self, catalog: &TranslationCatalog, ui: &mut dyn DriveSyncUi) {
        if std::mem::take(&mut self.show_recovery_key) {
            self.show_recovery_key(catalog, ui);
        }
        match self.restore_question.take() {
            Some(Error::BackupLocked) => self.backup_secret(catalog, ui),
            Some(Error::Unencrypted) => {
                if ui.ask_yes_no(catalog.text("drive_backup_plain")) {
                    self.restart_restore(catalog, ui, BackupKey::Unencrypted);
                } else {
                    self.restore = None;
                }
            }
            _ => {}
        }
    }

    /// A backup made before the key changed opens with the password or the
    /// recovery key that was in use then.
    fn backup_secret(&mut self, catalog: &TranslationCatalog, ui: &mut dyn DriveSyncUi) {
        let Some((id, categories, _)) = self.restore.take() else {
            return;
        };
        let mut form = FeatureForm::localized(
            catalog,
            catalog.text("drive_backup_secret"),
            vec![FormField::secret(
                "secret",
                catalog.text("drive_backup_secret_field"),
                "",
            )],
        );
        catalog.text("drive_restore").clone_into(&mut form.submit);
        let Some(values) = ui.form(&form) else {
            return;
        };
        let secret = Zeroizing::new(
            values
                .get("secret")
                .and_then(FormValue::text)
                .unwrap_or_default()
                .to_owned(),
        );
        if secret.trim().is_empty() {
            ui.error(catalog.text("drive_recovery_empty"));
            return;
        }
        self.restore = Some((id, categories, false));
        self.restart_restore(catalog, ui, BackupKey::Earlier(secret));
    }

    /// The restore that asked a question, again with the answer.
    fn restart_restore(
        &mut self,
        catalog: &TranslationCatalog,
        ui: &mut dyn DriveSyncUi,
        key: BackupKey,
    ) {
        let Some((id, categories, _)) = self.restore.take() else {
            return;
        };
        self.restore = Some((id.clone(), categories.clone(), true));
        let started = self.start_job(Kind::Restore, Job::Restore(id, categories, key));
        if !started {
            self.restore = None;
        }
        ui.status(catalog.text(if started {
            "drive_syncing"
        } else {
            "drive_running"
        }));
    }

    /// Sync now: the global shortcut and the menu row.
    pub fn sync_now(&mut self, catalog: &TranslationCatalog, ui: &mut dyn DriveSyncUi) {
        self.ensure_loaded();
        if self.state.is_none() {
            ui.status(catalog.text("drive_not_connected"));
            return;
        }
        if self.busy() {
            ui.status(catalog.text("drive_running"));
            return;
        }
        self.blocked = None;
        self.start_job(Kind::Manual, Job::Sync);
        ui.status(catalog.text("drive_syncing"));
    }

    /// The last sync before the app closes: writes a result that waited,
    /// waits for a running job and then pushes what changed, at most
    /// [`EXIT_LIMIT`] in all.
    pub fn shutdown(&mut self) {
        self.ensure_loaded();
        let deadline = Instant::now() + EXIT_LIMIT;
        // Taken before anything below writes files: a change still waiting
        // for its quiet time counts too.
        let mut pending =
            self.change_seen.is_some() || self.signature.as_ref() != Some(&signature(&self.root));
        if let Some(running) = self.running.take() {
            if running.kind == Kind::Connect {
                running.cancel.store(true, Ordering::Release);
            }
            let wait = deadline.saturating_duration_since(Instant::now());
            match running.receiver.recv_timeout(wait) {
                Ok(result) => self.finished = Some((running.kind, result)),
                // Still running: a second sync beside it would race it.
                Err(_) => return,
            }
        }
        // A result held back by a dialog: a new password, a restore or a
        // device list Google Drive already has.
        match self.finished.take() {
            Some((_, Ok(outcome))) => {
                // A restore, a reset or a write stopped by a changed file is
                // followed by the last sync.
                let follow = matches!(outcome.message, "drive_restored" | "drive_reset");
                if !self.commit_at_exit(outcome) || follow {
                    pending = true;
                }
            }
            Some((_, Err(Error::Concurrent | Error::Changed))) => pending = true,
            Some((
                _,
                Err(
                    Error::Login
                    | Error::Locked
                    | Error::Untrusted
                    | Error::Configuration
                    | Error::Replaced,
                ),
            )) => return,
            _ => {}
        }
        let Some(state) = self.state.clone() else {
            return;
        };
        if state.prefs.paused || state.prefs.mode == Mode::Manual || self.blocked.is_some() {
            return;
        }
        if !pending && state.prefs.mode == Mode::Background {
            return;
        }
        let (sender, receiver) = mpsc::channel();
        let root = self.root.clone();
        std::thread::spawn(move || {
            let _ = sender.send(state.run(&root, &Job::Sync));
        });
        let wait = deadline.saturating_duration_since(Instant::now());
        if let Ok(Ok(outcome)) = receiver.recv_timeout(wait) {
            self.commit_at_exit(outcome);
        }
    }

    /// `true` when the result was written as it is.
    fn commit_at_exit(&mut self, outcome: Outcome) -> bool {
        let (state, written) = match outcome.commit(&self.root) {
            Ok(state) => (state, true),
            Err(failed) => match failed.state {
                Some(state) => (*state, false),
                None => return false,
            },
        };
        if let Some(previous) = &self.state {
            previous.forget_replaced(&state);
        }
        self.state = Some(state);
        written
    }

    // Both deferred commands can run before the first timer tick after
    // Settings closes. Apply any result held by that window before
    // deciding whether to show setup, a busy notice or the requested UI.
    fn prepare_menu(&mut self, catalog: &TranslationCatalog, ui: &mut dyn DriveSyncUi) -> bool {
        self.ensure_loaded();
        if self.busy() {
            ui.finish_pending(self, catalog);
        }
        if self.state.is_none() {
            if self
                .running
                .as_ref()
                .is_some_and(|running| running.kind == Kind::Connect)
            {
                if ui.ask_yes_no(catalog.text("drive_cancel_sign_in")) {
                    self.cancel();
                }
                return false;
            }
            self.setup(catalog, ui, None);
            return false;
        }
        true
    }

    /// Direct entry from the application's Sync settings section.
    pub fn open_settings(&mut self, catalog: &TranslationCatalog, ui: &mut dyn DriveSyncUi) {
        if !self.prepare_menu(catalog, ui) {
            return;
        }
        if self.busy() {
            ui.status(catalog.text("drive_running"));
        } else {
            self.settings(catalog, ui);
        }
    }

    /// Main menu Sync and backups (`open_drive_sync`).
    pub fn open(&mut self, catalog: &TranslationCatalog, ui: &mut dyn DriveSyncUi) {
        if !self.prepare_menu(catalog, ui) {
            return;
        }
        let mut selected = 0;
        loop {
            let Some(state) = &self.state else {
                return;
            };
            let paused = state.prefs.paused;
            let rows = [
                catalog
                    .text("drive_menu_status")
                    .replace("{status}", &self.status_line(catalog)),
                catalog.text("shortcut_drive_sync_now").to_owned(),
                catalog
                    .text(if paused {
                        "drive_menu_resume"
                    } else {
                        "drive_menu_pause"
                    })
                    .to_owned(),
                catalog
                    .text("drive_menu_conflicts")
                    .replace("{count}", &state.conflicts.len().to_string()),
                catalog
                    .text("drive_menu_devices")
                    .replace("{count}", &state.devices.len().max(1).to_string()),
                catalog.text("drive_menu_backups").to_owned(),
                catalog.text("drive_menu_history").to_owned(),
                catalog.text("drive_menu_settings").to_owned(),
                catalog.text("drive_menu_folders").to_owned(),
                catalog.text("drive_menu_encryption").to_owned(),
                catalog.text("drive_menu_account").to_owned(),
            ];
            let mut choice = dialog(catalog, catalog.text("drive_sync"), rows.to_vec());
            choice.initial = selected;
            let Some(index) = ui.choose(&choice) else {
                return;
            };
            selected = index;
            if self.busy() {
                ui.finish_pending(self, catalog);
            }
            if matches!(index, 2..=5 | 7..=9) && self.busy() {
                // These change what a running sync also writes: wait, so
                // nothing typed is lost.
                ui.status(catalog.text("drive_running"));
                continue;
            }
            let close = match index {
                0 => {
                    self.show_status(catalog, ui);
                    false
                }
                1 => {
                    self.sync_now(catalog, ui);
                    false
                }
                2 => {
                    self.toggle_pause(catalog, ui);
                    false
                }
                3 => self.conflicts(catalog, ui),
                4 => self.devices(catalog, ui),
                5 => self.backups(catalog, ui),
                6 => {
                    self.history(catalog, ui);
                    false
                }
                7 => {
                    self.settings(catalog, ui);
                    false
                }
                8 => {
                    self.folders(catalog, ui);
                    false
                }
                9 => self.encryption(catalog, ui),
                _ => self.account(catalog, ui),
            };
            if close {
                return;
            }
        }
    }

    fn status_line(&self, catalog: &TranslationCatalog) -> String {
        let Some(state) = &self.state else {
            return catalog.text("drive_not_connected").to_owned();
        };
        if self.busy() {
            return catalog.text("drive_running").to_owned();
        }
        if let Some(error) = &self.blocked {
            return error_text(catalog, *error);
        }
        if state.prefs.paused {
            return catalog.text("drive_paused").to_owned();
        }
        if !state.conflicts.is_empty() {
            return catalog
                .text("drive_conflicts_notice")
                .replace("{count}", &state.conflicts.len().to_string());
        }
        if let Some(error) = &self.last_error {
            return error_text(catalog, *error);
        }
        state.last.map_or_else(
            || catalog.text("drive_never").to_owned(),
            |last| {
                catalog
                    .text("drive_last_sync")
                    .replace("{date}", &now_local(last))
            },
        )
    }

    fn show_status(&self, catalog: &TranslationCatalog, ui: &mut dyn DriveSyncUi) {
        let Some(state) = &self.state else {
            return;
        };
        let pending = state.devices.values().filter(|d| !d.approved).count();
        let yes_no = |value: bool| catalog.text(if value { "yes" } else { "no" }).to_owned();
        let fields = vec![
            FormField::read_only(
                "status",
                catalog.text("drive_field_status"),
                self.status_line(catalog),
            ),
            FormField::read_only(
                "last",
                catalog.text("drive_field_last"),
                state
                    .last
                    .map_or_else(|| catalog.text("drive_never").to_owned(), now_local),
            ),
            FormField::read_only(
                "device",
                catalog.text("drive_field_device"),
                state.name.clone(),
            ),
            FormField::read_only(
                "encrypted",
                catalog.text("drive_field_encrypted"),
                yes_no(state.prefs.encrypt),
            ),
            FormField::read_only(
                "mode",
                catalog.text("drive_field_mode"),
                mode_label(catalog, state.prefs.mode),
            ),
            FormField::read_only(
                "conflicts",
                catalog.text("drive_field_conflicts"),
                state.conflicts.len().to_string(),
            ),
            FormField::read_only(
                "pending",
                catalog.text("drive_field_pending"),
                pending.to_string(),
            ),
        ];
        let mut form = FeatureForm::localized(catalog, catalog.text("drive_field_status"), fields);
        catalog.text("drive_close").clone_into(&mut form.submit);
        let _ = ui.form(&form);
    }

    /// Change local-only state while no worker holds a copy of it.
    fn edit(
        &mut self,
        catalog: &TranslationCatalog,
        ui: &mut dyn DriveSyncUi,
        change: impl FnOnce(&mut State),
    ) -> bool {
        if self.busy() {
            ui.status(catalog.text("drive_running"));
            return false;
        }
        let Some(state) = &mut self.state else {
            return false;
        };
        change(state);
        if state.save(&self.root).is_err() {
            ui.error(&error_text(catalog, Error::Local));
            return false;
        }
        true
    }

    fn toggle_pause(&mut self, catalog: &TranslationCatalog, ui: &mut dyn DriveSyncUi) {
        let mut paused = false;
        if self.edit(catalog, ui, |state| {
            state.prefs.paused = !state.prefs.paused;
            paused = state.prefs.paused;
        }) {
            self.blocked = None;
            self.next = None;
            self.started = false;
            ui.status(catalog.text(if paused {
                "drive_paused"
            } else {
                "drive_resumed"
            }));
        }
    }

    /// Asks for a new password twice. `None` when cancelled.
    fn new_password(
        catalog: &TranslationCatalog,
        ui: &mut dyn DriveSyncUi,
        title: &str,
    ) -> Option<Zeroizing<String>> {
        loop {
            let mut form = FeatureForm::localized(
                catalog,
                title,
                vec![
                    FormField::secret("password", catalog.text("drive_password"), ""),
                    FormField::secret("confirm", catalog.text("drive_password_repeat"), ""),
                ],
            );
            catalog.text("ok").clone_into(&mut form.submit);
            let values = ui.form(&form)?;
            let password = Zeroizing::new(
                values
                    .get("password")
                    .and_then(FormValue::text)
                    .unwrap_or_default()
                    .to_owned(),
            );
            let confirm = values
                .get("confirm")
                .and_then(FormValue::text)
                .unwrap_or_default();
            if password.chars().count() < 8 {
                ui.error(catalog.text("drive_password_short"));
            } else if password.as_str() != confirm {
                ui.error(catalog.text("drive_password_mismatch"));
            } else {
                return Some(password);
            }
        }
    }

    // Ask only for the chosen secret. Native secure fields then have the
    // right accessible name from first focus on both platforms.
    fn existing_secret(
        catalog: &TranslationCatalog,
        ui: &mut dyn DriveSyncUi,
        recovery: bool,
    ) -> Option<Zeroizing<String>> {
        let label = catalog.text(if recovery {
            "drive_recovery_key"
        } else {
            "drive_password"
        });
        let mut form =
            FeatureForm::localized(catalog, label, vec![FormField::secret("secret", label, "")]);
        catalog.text("ok").clone_into(&mut form.submit);
        loop {
            let values = ui.form(&form)?;
            let secret = values
                .get("secret")
                .and_then(FormValue::text)
                .unwrap_or_default();
            let secret = if recovery { secret.trim() } else { secret };
            if !secret.is_empty() {
                return Some(Zeroizing::new(secret.to_owned()));
            }
            ui.error(&form.error_message(label));
        }
    }

    /// The first connection: device name, encryption and the first sync.
    #[allow(clippy::too_many_lines)] // One linear dialog flow.
    fn setup(
        &mut self,
        catalog: &TranslationCatalog,
        ui: &mut dyn DriveSyncUi,
        previous: Option<State>,
    ) {
        if self.busy() {
            ui.status(catalog.text("drive_running"));
            return;
        }
        let reconnect = previous.is_some();
        let mut state = previous.unwrap_or_default();
        if !reconnect {
            state.name = suggested_device_name();
        }
        let initial = [
            Initial::Merge,
            Initial::ReplaceRemote,
            Initial::ReplaceLocal,
        ];
        loop {
            let mut fields = vec![FormField::text(
                "name",
                catalog.text("drive_field_device"),
                state.name.clone(),
            )];
            if !reconnect {
                fields.extend([
                    FormField::checkbox(
                        "encrypt",
                        catalog.text("drive_encrypt"),
                        state.prefs.encrypt,
                    ),
                    FormField::choice(
                        "unlock",
                        catalog.text("drive_unlock_with"),
                        vec![
                            catalog.text("drive_unlock_password").to_owned(),
                            catalog.text("drive_unlock_recovery").to_owned(),
                        ],
                        usize::from(state.recovery),
                    ),
                    FormField::choice(
                        "first",
                        catalog.text("drive_first"),
                        vec![
                            catalog.text("drive_first_merge").to_owned(),
                            catalog.text("drive_first_replace_cloud").to_owned(),
                            catalog.text("drive_first_replace_local").to_owned(),
                        ],
                        0,
                    ),
                ]);
            }
            let mut form =
                FeatureForm::localized(catalog, catalog.text("drive_connect_title"), fields);
            catalog.text("drive_connect").clone_into(&mut form.submit);
            let Some(values) = ui.form(&form) else {
                return;
            };
            let name = values
                .get("name")
                .and_then(FormValue::text)
                .unwrap_or_default()
                .trim()
                .to_owned();
            if name.is_empty() {
                ui.error(catalog.text("drive_name_empty"));
                continue;
            }
            state.name = name;
            if reconnect {
                break;
            }
            state.prefs.encrypt = values
                .get("encrypt")
                .and_then(FormValue::checked)
                .unwrap_or(true);
            state.recovery =
                state.prefs.encrypt && values.get("unlock").and_then(FormValue::choice) == Some(1);
            state.first = initial[values
                .get("first")
                .and_then(FormValue::choice)
                .unwrap_or(0)
                .min(2)];
            if state.first != Initial::Merge
                && !ui.ask_yes_no(catalog.text("drive_replace_warning"))
            {
                continue;
            }
            if state.prefs.encrypt {
                let secret = if state.recovery {
                    Self::existing_secret(catalog, ui, true)
                } else {
                    Self::new_password(catalog, ui, catalog.text("drive_password"))
                };
                let Some(secret) = secret else { return };
                match engine::protect(&secret) {
                    Ok(sealed) => state.password = sealed,
                    Err(error) => {
                        ui.error(&error_text(catalog, error));
                        return;
                    }
                }
            }
            break;
        }
        let job = Job::Connect {
            message: catalog.text("drive_browser_done").to_owned(),
            cancel: Arc::new(AtomicBool::new(false)),
        };
        self.blocked = None;
        self.start(Kind::Connect, state, job);
        ui.status(catalog.text("drive_browser_opened"));
    }

    fn show_recovery_key(&self, catalog: &TranslationCatalog, ui: &mut dyn DriveSyncUi) {
        let Some(code) = self
            .state
            .as_ref()
            .and_then(|state| state.recovery_code().ok())
        else {
            ui.error(catalog.text("drive_no_recovery_key"));
            return;
        };
        let mut form = FeatureForm::localized(
            catalog,
            catalog.text("drive_recovery_title"),
            vec![
                FormField::read_only("key", catalog.text("drive_recovery_key"), code.as_str()),
                FormField::read_only(
                    "note",
                    catalog.text("drive_note"),
                    catalog.text("drive_recovery_note"),
                ),
                FormField::choice(
                    "keep",
                    catalog.text("drive_recovery_keep"),
                    vec![
                        catalog.text("drive_recovery_copy").to_owned(),
                        catalog.text("drive_recovery_save").to_owned(),
                        catalog.text("drive_recovery_both").to_owned(),
                    ],
                    0,
                ),
            ],
        );
        catalog.text("ok").clone_into(&mut form.submit);
        let Some(values) = ui.form(&form) else {
            return;
        };
        let keep = values.get("keep").and_then(FormValue::choice).unwrap_or(0);
        if keep != 1 && ui.copy_text(code.as_str()) {
            ui.status(catalog.text("drive_recovery_copied"));
        }
        if keep != 0
            && let Some(path) = ui.save_text_file(
                catalog.text("drive_recovery_save"),
                "ApricotPlayer recovery key.txt",
            )
        {
            let text = format!(
                "{}\n\n{}\n",
                catalog.text("drive_recovery_title"),
                code.as_str()
            );
            if apricot_storage::write_bytes_atomic(&path, text.as_bytes()).is_ok() {
                ui.status(catalog.text("drive_recovery_saved"));
            } else {
                ui.error(&error_text(catalog, Error::Local));
            }
        }
    }

    /// Returns `true` when a job started and the menu closes.
    fn conflicts(&mut self, catalog: &TranslationCatalog, ui: &mut dyn DriveSyncUi) -> bool {
        let Some(state) = &self.state else {
            return false;
        };
        if state.conflicts.is_empty() {
            ui.status(catalog.text("drive_no_conflicts"));
            return false;
        }
        let rows = state
            .conflicts
            .iter()
            .map(|conflict| {
                catalog
                    .text("drive_conflict_row")
                    .replace("{category}", &category_label(catalog, conflict.category))
                    .replace("{title}", &record_title(conflict))
                    .replace("{here}", &record_date(conflict.local.changed_ms))
                    .replace("{there}", &record_date(conflict.remote.changed_ms))
            })
            .collect();
        let Some(index) = ui.choose(&dialog(
            catalog,
            catalog.text("drive_menu_conflicts_title"),
            rows,
        )) else {
            return false;
        };
        let Some(conflict) = state.conflicts.get(index) else {
            return false;
        };
        let mut options = vec![
            catalog.text("drive_keep_here").to_owned(),
            catalog.text("drive_keep_there").to_owned(),
        ];
        if conflict.category == Category::Playlists {
            options.push(catalog.text("drive_keep_both").to_owned());
        }
        let Some(choice) = ui.choose(&dialog(catalog, &record_title(conflict), options)) else {
            return false;
        };
        let decision = match choice {
            0 => Decision::Local,
            1 => Decision::Remote,
            _ => Decision::Both,
        };
        let started = self.start_job(Kind::Resolve, Job::Resolve(index, decision));
        ui.status(catalog.text(if started {
            "drive_syncing"
        } else {
            "drive_running"
        }));
        started
    }

    #[allow(clippy::too_many_lines)] // One linear dialog flow.
    fn devices(&mut self, catalog: &TranslationCatalog, ui: &mut dyn DriveSyncUi) -> bool {
        let Some(state) = &self.state else {
            return false;
        };
        let mut devices: Vec<_> = state
            .devices
            .iter()
            .map(|(id, d)| (id.clone(), d.clone()))
            .collect();
        if !devices.iter().any(|(id, _)| id == &state.device) {
            devices.insert(
                0,
                (
                    state.device.clone(),
                    engine::Device {
                        name: state.name.clone(),
                        system: std::env::consts::OS.into(),
                        version: env!("CARGO_PKG_VERSION").into(),
                        last: state.last.unwrap_or_else(Utc::now),
                        since: state.last.unwrap_or_else(Utc::now),
                        categories: state.prefs.enabled.clone(),
                        approved: true,
                    },
                ),
            );
        }
        let this = state.device.clone();
        let rows = devices
            .iter()
            .map(|(id, device)| {
                let mut row = catalog
                    .text("drive_device_row")
                    .replace("{name}", &device.name)
                    .replace("{system}", &device.system)
                    .replace("{version}", &device.version)
                    .replace("{date}", &now_local(device.last))
                    .replace("{since}", &now_local(device.since))
                    .replace("{count}", &device.categories.len().to_string());
                if !device.approved {
                    row = format!("{row}, {}", catalog.text("drive_device_pending"));
                }
                if id == &this {
                    row = format!("{row}, {}", catalog.text("drive_device_this"));
                }
                row
            })
            .collect();
        let Some(index) = ui.choose(&dialog(
            catalog,
            catalog.text("drive_menu_devices_title"),
            rows,
        )) else {
            return false;
        };
        let Some((id, device)) = devices.get(index).cloned() else {
            return false;
        };
        if id == this {
            let mut form = FeatureForm::localized(
                catalog,
                catalog.text("drive_rename"),
                vec![FormField::text(
                    "name",
                    catalog.text("drive_field_device"),
                    device.name,
                )],
            );
            catalog.text("save").clone_into(&mut form.submit);
            if let Some(name) = ui
                .form(&form)
                .and_then(|values| {
                    values
                        .get("name")
                        .and_then(FormValue::text)
                        .map(str::trim)
                        .map(str::to_owned)
                })
                .filter(|name| !name.is_empty())
                && self.edit(catalog, ui, |state| state.name = name)
            {
                ui.status(catalog.text("drive_saved"));
            }
            return false;
        }
        let mut options = Vec::new();
        if !device.approved {
            options.push(catalog.text("drive_approve").to_owned());
        }
        options.push(catalog.text("drive_remove_device").to_owned());
        let Some(choice) = ui.choose(&dialog(catalog, &device.name, options)) else {
            return false;
        };
        if !device.approved && choice == 0 {
            let started = self.start_job(Kind::Approve, Job::Approve(id));
            ui.status(catalog.text(if started {
                "drive_syncing"
            } else {
                "drive_running"
            }));
            return started;
        }
        if !ui.ask_yes_no(
            &catalog
                .text("drive_remove_confirm")
                .replace("{name}", &device.name),
        ) {
            return false;
        }
        let encrypt = self.state.as_ref().is_some_and(|state| state.prefs.encrypt);
        let new_password = if encrypt {
            let Some(password) =
                Self::new_password(catalog, ui, catalog.text("drive_new_password_title"))
            else {
                return false;
            };
            password
        } else {
            Zeroizing::new(String::new())
        };
        let started = self.start_job(
            Kind::Rekey,
            Job::Rekey {
                remove: Some(id),
                new_password,
            },
        );
        ui.status(catalog.text(if started {
            "drive_syncing"
        } else {
            "drive_running"
        }));
        started
    }

    fn backups(&mut self, catalog: &TranslationCatalog, ui: &mut dyn DriveSyncUi) -> bool {
        let Some(state) = &self.state else {
            return false;
        };
        let copies: Vec<Backup> = state.backups.clone();
        let mut rows = vec![
            catalog.text("drive_backup_now").to_owned(),
            catalog.text("drive_backup_refresh").to_owned(),
        ];
        rows.extend(copies.iter().map(|copy| {
            catalog
                .text("drive_backup_row")
                .replace("{date}", &now_local(copy.created))
                .replace("{device}", &copy.device)
                .replace("{version}", &copy.version)
                .replace("{size}", &copy.bytes.div_ceil(1024).to_string())
                .replace(
                    "{kind}",
                    catalog.text(if copy.manual {
                        "drive_backup_manual"
                    } else {
                        "drive_backup_automatic"
                    }),
                )
        }));
        let Some(index) = ui.choose(&dialog(catalog, catalog.text("drive_menu_backups"), rows))
        else {
            return false;
        };
        let (kind, job) = match index {
            0 => (Kind::Backup, Job::Backup),
            1 => (Kind::List, Job::List),
            index => {
                let Some(copy) = copies.get(index - 2) else {
                    return false;
                };
                let fields = Category::ALL
                    .iter()
                    .map(|&category| {
                        FormField::checkbox(
                            &category_id(category),
                            category_label(catalog, category),
                            true,
                        )
                    })
                    .collect();
                let mut form =
                    FeatureForm::localized(catalog, catalog.text("drive_restore_title"), fields);
                catalog.text("drive_restore").clone_into(&mut form.submit);
                let Some(values) = ui.form(&form) else {
                    return false;
                };
                let selected: BTreeSet<Category> = Category::ALL
                    .into_iter()
                    .filter(|&category| {
                        values
                            .get(&category_id(category))
                            .and_then(FormValue::checked)
                            .unwrap_or(false)
                    })
                    .collect();
                if selected.is_empty() {
                    ui.error(catalog.text("drive_restore_none"));
                    return false;
                }
                if !ui.ask_yes_no(catalog.text("drive_restore_confirm")) {
                    return false;
                }
                self.restore = Some((copy.id.clone(), selected.clone(), false));
                (
                    Kind::Restore,
                    Job::Restore(copy.id.clone(), selected, BackupKey::Current),
                )
            }
        };
        let started = self.start_job(kind, job);
        if !started && kind == Kind::Restore {
            self.restore = None;
        }
        ui.status(catalog.text(if started {
            "drive_syncing"
        } else {
            "drive_running"
        }));
        started
    }

    fn history(&self, catalog: &TranslationCatalog, ui: &mut dyn DriveSyncUi) {
        let Some(state) = &self.state else {
            return;
        };
        let rows: Vec<String> = if state.history.is_empty() {
            vec![catalog.text("drive_never").to_owned()]
        } else {
            state
                .history
                .iter()
                .map(|(date, key)| format!("{}, {}", now_local(*date), catalog.text(key)))
                .collect()
        };
        let mut choice = dialog(catalog, catalog.text("drive_menu_history"), rows);
        catalog.text("ok").clone_into(&mut choice.ok);
        let _ = ui.choose(&choice);
    }

    #[allow(clippy::too_many_lines)] // One linear dialog flow.
    fn settings(&mut self, catalog: &TranslationCatalog, ui: &mut dyn DriveSyncUi) {
        let Some(state) = &self.state else {
            return;
        };
        let prefs = state.prefs.clone();
        let mut fields = vec![
            FormField::choice(
                "mode",
                catalog.text("drive_field_mode"),
                MODES
                    .iter()
                    .map(|&mode| mode_label(catalog, mode))
                    .collect(),
                MODES
                    .iter()
                    .position(|&mode| mode == prefs.mode)
                    .unwrap_or(0),
            ),
            FormField::choice(
                "strategy",
                catalog.text("drive_field_strategy"),
                STRATEGIES
                    .iter()
                    .map(|&s| strategy_label(catalog, s))
                    .collect(),
                STRATEGIES
                    .iter()
                    .position(|&s| s == prefs.strategy)
                    .unwrap_or(0),
            ),
        ];
        fields.extend(Category::ALL.iter().map(|&category| {
            FormField::checkbox(
                &category_id(category),
                category_label(catalog, category),
                prefs.enabled.contains(&category),
            )
        }));
        fields.extend([
            FormField::number(
                "settle",
                catalog.text("drive_field_settle"),
                f64::from(prefs.settle_seconds),
                1.0,
                300.0,
            ),
            FormField::number(
                "poll",
                catalog.text("drive_field_poll"),
                f64::from(prefs.poll_seconds / 60),
                1.0,
                1440.0,
            ),
            FormField::number(
                "position",
                catalog.text("drive_field_position"),
                f64::from(prefs.position_seconds),
                10.0,
                600.0,
            ),
            FormField::number(
                "daily",
                catalog.text("drive_field_daily"),
                f64::from(prefs.retention.daily),
                0.0,
                60.0,
            ),
            FormField::number(
                "weekly",
                catalog.text("drive_field_weekly"),
                f64::from(prefs.retention.weekly),
                0.0,
                52.0,
            ),
            FormField::number(
                "monthly",
                catalog.text("drive_field_monthly"),
                f64::from(prefs.retention.monthly),
                0.0,
                120.0,
            ),
        ]);
        let form = FeatureForm::localized(catalog, catalog.text("drive_menu_settings"), fields);
        let Some(values) = ui.form(&form) else {
            return;
        };
        let Ok(values) = form.validate(&values) else {
            ui.error(catalog.text("form_invalid_value"));
            return;
        };
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // Validated ranges.
        let number = |id: &str| {
            values
                .get(id)
                .and_then(FormValue::number)
                .unwrap_or(0.0)
                .round() as u32
        };
        let enabled: BTreeSet<Category> = Category::ALL
            .into_iter()
            .filter(|&category| {
                values
                    .get(&category_id(category))
                    .and_then(FormValue::checked)
                    .unwrap_or(false)
            })
            .collect();
        let mode = MODES[values
            .get("mode")
            .and_then(FormValue::choice)
            .unwrap_or(0)
            .min(2)];
        let strategy = STRATEGIES[values
            .get("strategy")
            .and_then(FormValue::choice)
            .unwrap_or(0)
            .min(2)];
        let settle = number("settle");
        let poll = number("poll") * 60;
        let position = number("position");
        let (daily, weekly, monthly) = (number("daily"), number("weekly"), number("monthly"));
        if self.edit(catalog, ui, |state| {
            let prefs = &mut state.prefs;
            prefs.mode = mode;
            prefs.strategy = strategy;
            prefs.enabled = enabled;
            prefs.settle_seconds = settle;
            prefs.poll_seconds = poll;
            prefs.position_seconds = position;
            prefs.retention.daily = u16::try_from(daily).unwrap_or(7);
            prefs.retention.weekly = u16::try_from(weekly).unwrap_or(4);
            prefs.retention.monthly = u16::try_from(monthly).unwrap_or(3);
        }) {
            self.started = false;
            self.next = None;
            ui.status(catalog.text("drive_saved"));
        }
    }

    fn folders(&mut self, catalog: &TranslationCatalog, ui: &mut dyn DriveSyncUi) {
        loop {
            let Some(state) = &self.state else {
                return;
            };
            let folders: Vec<(String, PathBuf)> = state
                .maps
                .folders
                .iter()
                .map(|(alias, path)| (alias.clone(), path.clone()))
                .collect();
            let mut rows = vec![catalog.text("drive_folder_add").to_owned()];
            rows.extend(
                folders
                    .iter()
                    .map(|(alias, path)| format!("{alias}: {}", path.display())),
            );
            let mut choice = dialog(catalog, catalog.text("drive_menu_folders"), rows);
            catalog
                .text("drive_folder_prompt")
                .clone_into(&mut choice.prompt);
            let Some(index) = ui.choose(&choice) else {
                return;
            };
            if index == 0 {
                let form = FeatureForm::localized(
                    catalog,
                    catalog.text("drive_folder_add"),
                    vec![FormField::text(
                        "alias",
                        catalog.text("drive_folder_alias"),
                        "",
                    )],
                );
                let Some(alias) = ui.form(&form).and_then(|values| {
                    values
                        .get("alias")
                        .and_then(FormValue::text)
                        .map(|s| s.trim().to_owned())
                }) else {
                    continue;
                };
                if alias.is_empty()
                    || alias == "unmapped"
                    || alias.contains(['/', '\\', ':', '\0'])
                    || alias == "."
                    || alias == ".."
                {
                    ui.error(catalog.text("drive_folder_alias_invalid"));
                    continue;
                }
                if let Some(path) = ui.choose_folder(catalog.text("drive_folder_choose")) {
                    self.edit(catalog, ui, |state| {
                        state.maps.folders.insert(alias, path);
                    });
                }
                continue;
            }
            let Some((alias, _)) = folders.get(index - 1).cloned() else {
                continue;
            };
            let options = vec![
                catalog.text("drive_folder_change").to_owned(),
                catalog.text("drive_folder_remove").to_owned(),
            ];
            match ui.choose(&dialog(catalog, &alias, options)) {
                Some(0) => {
                    if let Some(path) = ui.choose_folder(catalog.text("drive_folder_choose")) {
                        self.edit(catalog, ui, |state| {
                            state.maps.folders.insert(alias, path);
                        });
                    }
                }
                Some(_) => {
                    self.edit(catalog, ui, |state| {
                        state.maps.folders.remove(&alias);
                    });
                }
                None => {}
            }
        }
    }

    fn encryption(&mut self, catalog: &TranslationCatalog, ui: &mut dyn DriveSyncUi) -> bool {
        let Some(state) = &self.state else {
            return false;
        };
        let encrypted = state.prefs.encrypt;
        let mut options = Vec::new();
        if encrypted {
            options.push(("change", catalog.text("drive_password_change")));
            options.push(("off", catalog.text("drive_encrypt_off")));
            options.push(("show", catalog.text("drive_recovery_show")));
        } else {
            options.push(("on", catalog.text("drive_encrypt_on")));
        }
        options.push(("unlock", catalog.text("drive_unlock_again")));
        options.push(("reset", catalog.text("drive_reset_option")));
        let labels = options
            .iter()
            .map(|(_, label)| (*label).to_owned())
            .collect();
        let Some(index) = ui.choose(&dialog(
            catalog,
            catalog.text("drive_menu_encryption"),
            labels,
        )) else {
            return false;
        };
        let new_password = match options[index].0 {
            "show" => {
                self.show_recovery_key(catalog, ui);
                return false;
            }
            "unlock" => {
                self.unlock(catalog, ui);
                return false;
            }
            "reset" => return self.start_over(catalog, ui, encrypted),
            "off" => {
                if !ui.ask_yes_no(catalog.text("drive_encrypt_off_confirm")) {
                    return false;
                }
                Zeroizing::new(String::new())
            }
            _ => {
                let Some(password) =
                    Self::new_password(catalog, ui, catalog.text("drive_new_password_title"))
                else {
                    return false;
                };
                password
            }
        };
        let started = self.start_job(
            Kind::Rekey,
            Job::Rekey {
                remove: None,
                new_password,
            },
        );
        ui.status(catalog.text(if started {
            "drive_syncing"
        } else {
            "drive_running"
        }));
        started
    }

    /// Lost password and recovery key: delete the synced data in Google
    /// Drive and publish this device's data again, with a new password.
    fn start_over(
        &mut self,
        catalog: &TranslationCatalog,
        ui: &mut dyn DriveSyncUi,
        encrypted: bool,
    ) -> bool {
        if self.busy() {
            ui.status(catalog.text("drive_running"));
            return false;
        }
        if !ui.ask_yes_no(catalog.text("drive_reset_confirm")) {
            return false;
        }
        if encrypted {
            let Some(password) =
                Self::new_password(catalog, ui, catalog.text("drive_new_password_title"))
            else {
                return false;
            };
            let sealed = match engine::protect(&password) {
                Ok(sealed) => sealed,
                Err(error) => {
                    ui.error(&error_text(catalog, error));
                    return false;
                }
            };
            if !self.edit(catalog, ui, |state| {
                if state.password != sealed {
                    apricot_platform::audiovault_credentials::forget_protected(&state.password);
                }
                state.password = sealed;
                state.recovery = false;
            }) {
                return false;
            }
        }
        self.blocked = None;
        let started = self.start_job(Kind::Manual, Job::Reset);
        ui.status(catalog.text("drive_syncing"));
        started
    }

    /// Another device changed the password: enter it, or the recovery key.
    fn unlock(&mut self, catalog: &TranslationCatalog, ui: &mut dyn DriveSyncUi) {
        let mut method_dialog = dialog(
            catalog,
            catalog.text("drive_unlock_with"),
            vec![
                catalog.text("drive_unlock_password").to_owned(),
                catalog.text("drive_unlock_recovery").to_owned(),
            ],
        );
        catalog
            .text("drive_unlock_again")
            .clone_into(&mut method_dialog.title);
        catalog.text("ok").clone_into(&mut method_dialog.ok);
        let Some(method) = ui.choose(&method_dialog) else {
            return;
        };
        let recovery = method == 1;
        let Some(secret) = Self::existing_secret(catalog, ui, recovery) else {
            return;
        };
        let sealed = match engine::protect(&secret) {
            Ok(sealed) => sealed,
            Err(error) => {
                ui.error(&error_text(catalog, error));
                return;
            }
        };
        if self.edit(catalog, ui, |state| {
            // The Keychain names an item by its content: the same password
            // is the same item, which must stay.
            if state.password != sealed {
                apricot_platform::audiovault_credentials::forget_protected(&state.password);
            }
            state.password = sealed;
            state.recovery = recovery;
            state.prefs.encrypt = true;
        }) {
            self.blocked = None;
            self.sync_now(catalog, ui);
        }
    }

    fn account(&mut self, catalog: &TranslationCatalog, ui: &mut dyn DriveSyncUi) -> bool {
        let options = vec![
            catalog.text("drive_sign_in_again").to_owned(),
            catalog.text("drive_disconnect").to_owned(),
        ];
        match ui.choose(&dialog(
            catalog,
            catalog.text("drive_menu_account"),
            options,
        )) {
            Some(0) => {
                let previous = self.state.clone();
                self.setup(catalog, ui, previous);
                self.running.is_some()
            }
            Some(_) => {
                if self.busy() {
                    ui.status(catalog.text("drive_running"));
                    return false;
                }
                if !ui.ask_yes_no(catalog.text("drive_disconnect_confirm")) {
                    return false;
                }
                if let Some(state) = self.state.take()
                    && state.disconnect(&self.root).is_err()
                {
                    self.state = Some(state);
                    ui.error(&error_text(catalog, Error::Local));
                    return false;
                }
                self.blocked = None;
                self.last_error = None;
                self.started = false;
                ui.status(catalog.text("drive_disconnected"));
                true
            }
            None => false,
        }
    }

    /// Stops a sign-in that waits for the browser (the window closes).
    pub fn cancel(&self) {
        if let Some(running) = &self.running {
            running.cancel.store(true, Ordering::Release);
        }
    }
}

/// The sync screens on the shared shell UI (macOS).
struct ShellSyncUi<'a> {
    shell: &'a mut crate::Shell,
    ui: &'a mut dyn crate::ShellUi,
    yes: String,
    no: String,
}

impl DriveSyncUi for ShellSyncUi<'_> {
    fn finish_pending(&mut self, sync: &mut DriveSync, catalog: &TranslationCatalog) {
        let busy = self.shell.sync_view_busy();
        if let Some(report) = sync.tick(&mut self.shell.application, catalog, busy) {
            self.shell.apply_drive_sync_report(self.ui, &report);
            if report.prompt {
                sync.show_pending(catalog, self);
            }
        }
    }

    fn form(&mut self, form: &FeatureForm) -> Option<FormValues> {
        self.ui.feature_form(form)
    }

    fn choose(&mut self, dialog: &ChoiceDialog) -> Option<usize> {
        self.ui.choose(dialog)
    }

    fn ask_yes_no(&mut self, message: &str) -> bool {
        self.ui.ask_yes_no(message, &self.yes, &self.no)
    }

    fn copy_text(&mut self, text: &str) -> bool {
        self.ui.copy_text(text)
    }

    fn save_text_file(&mut self, title: &str, default_name: &str) -> Option<PathBuf> {
        self.ui
            .choose_save_file(title, None, default_name, &["txt"])
    }

    fn choose_folder(&mut self, title: &str) -> Option<PathBuf> {
        self.ui.choose_folder(title)
    }

    fn status(&mut self, message: &str) {
        self.ui.set_status(message, true);
    }

    fn error(&mut self, message: &str) {
        self.ui.show_error(message);
    }
}

impl crate::Shell {
    /// Runs a sync screen with the sync state taken out of the shell, so a
    /// timer during a modal dialog never sees it twice.
    fn with_drive_sync(
        &mut self,
        ui: &mut dyn crate::ShellUi,
        run: impl FnOnce(&mut DriveSync, &TranslationCatalog, &mut ShellSyncUi<'_>),
    ) {
        let catalog = self.catalog();
        let Some(mut sync) = self.drive_sync.take() else {
            return;
        };
        let mut dialogs = ShellSyncUi {
            shell: self,
            ui,
            yes: catalog.text("yes").to_owned(),
            no: catalog.text("no").to_owned(),
        };
        run(&mut sync, &catalog, &mut dialogs);
        self.drive_sync = Some(sync);
    }

    /// Main menu Sync and backups, `open_drive_sync`.
    pub(crate) fn show_drive_sync(&mut self, ui: &mut dyn crate::ShellUi) {
        self.with_drive_sync(ui, |sync, catalog, dialogs| sync.open(catalog, dialogs));
    }

    pub(crate) fn open_drive_sync_settings(&mut self, ui: &mut dyn crate::ShellUi) {
        self.with_drive_sync(ui, |sync, catalog, dialogs| {
            sync.open_settings(catalog, dialogs);
        });
    }

    fn sync_view_busy(&self) -> bool {
        self.settings_window.open
            || !matches!(self.view, crate::View::MainMenu | crate::View::Player)
    }

    /// `drive_sync_now`.
    pub(crate) fn drive_sync_now(&mut self, ui: &mut dyn crate::ShellUi) {
        self.with_drive_sync(ui, |sync, catalog, dialogs| {
            sync.sync_now(catalog, dialogs);
        });
    }

    /// The window's sync timer ([`TICK_SECONDS`]); macOS does not fire it
    /// while a modal dialog runs.
    pub fn drive_sync_tick(&mut self, ui: &mut dyn crate::ShellUi) {
        if self.windows_import_committed {
            return;
        }
        let catalog = self.catalog();
        let busy = self.sync_view_busy();
        let Some(sync) = self.drive_sync.as_mut() else {
            return;
        };
        let Some(report) = sync.tick(&mut self.application, &catalog, busy) else {
            return;
        };
        self.apply_drive_sync_report(ui, &report);
        if report.prompt {
            self.with_drive_sync(ui, |sync, catalog, dialogs| {
                sync.show_pending(catalog, dialogs);
            });
        }
    }

    fn apply_drive_sync_report(&mut self, ui: &mut dyn crate::ShellUi, report: &Report) {
        if report.stations_changed() {
            self.sources.invalidate_synced_lists();
        }
        // The equalizer goes before audio processing, as in Settings.
        if report.equalizer_changed {
            self.application.set_player_equalizer(None);
            self.apply_player_equalizer(ui);
        }
        if report.settings_changed() {
            self.apply_integrations();
            self.apply_audio_processing_to_player(ui);
        }
        // Only a menu that really changed is rebuilt: rebuilding the focused
        // table makes VoiceOver read the row again.
        if !report.files.is_empty()
            && self.view == crate::View::MainMenu
            && self.application.main_menu_model() != self.model
        {
            let current = ui.selected_row();
            self.refresh_main_menu(ui, crate::MainMenuSelection::Preserve, current, false);
        }
        if let Some(message) = &report.message {
            ui.set_status(message, report.announce);
        }
    }

    /// Quitting: the last sync after everything else is saved.
    pub(crate) fn drive_sync_shutdown(&mut self) {
        if let Some(sync) = self.drive_sync.as_mut() {
            sync.cancel();
            sync.shutdown();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_flags_settings_and_station_files() {
        let report = Report {
            files: vec!["radio.json".into(), "settings.json".into()],
            ..Report::default()
        };
        assert!(report.settings_changed());
        assert!(report.stations_changed());
        assert!(!Report::default().settings_changed());
    }

    #[test]
    fn category_ids_are_unique_form_ids() {
        let ids: BTreeSet<String> = Category::ALL.into_iter().map(category_id).collect();
        assert_eq!(ids.len(), Category::ALL.len());
        assert!(ids.contains("category_mainmenu"));
    }

    #[test]
    fn legacy_collections_are_copied_only_where_the_current_file_is_missing() {
        let (root, legacy) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::write(legacy.path().join("favorites.json"), "[1]").unwrap();
        std::fs::write(legacy.path().join("history.json"), "[2]").unwrap();
        std::fs::write(legacy.path().join("bookmarks.json"), "[damaged").unwrap();
        std::fs::write(legacy.path().join("settings.json"), "{}").unwrap();
        std::fs::write(root.path().join("history.json"), "[3]").unwrap();
        adopt_legacy_files(root.path(), legacy.path());
        let read = |name| std::fs::read_to_string(root.path().join(name)).unwrap();
        assert_eq!(read("favorites.json"), "[1]");
        assert_eq!(read("history.json"), "[3]");
        assert!(!root.path().join("settings.json").exists());
        assert!(!root.path().join("bookmarks.json").exists());
        assert!(legacy_folder(root.path()).is_none());
    }

    #[test]
    fn disconnected_folder_has_no_state_and_never_schedules() {
        let folder = tempfile::tempdir().unwrap();
        let mut sync = DriveSync::new(folder.path().to_owned());
        assert!(!sync.connected());
        sync.schedule();
        assert!(!sync.busy());
        sync.shutdown();
        assert!(!folder.path().join("drive-sync-v1.json").exists());
    }

    use std::collections::VecDeque;

    enum Step {
        Choose(Option<usize>),
        Form(Option<FormValues>),
        YesNo(bool),
        Folder(Option<PathBuf>),
    }

    /// Answers the dialogs in order and records what was said.
    #[derive(Default)]
    struct Script {
        steps: VecDeque<Step>,
        said: Vec<String>,
        errors: Vec<String>,
        titles: Vec<String>,
        forms: Vec<FeatureForm>,
        selections: Vec<usize>,
    }

    impl Script {
        fn new(steps: Vec<Step>) -> Self {
            Self {
                steps: steps.into(),
                ..Self::default()
            }
        }
    }

    impl DriveSyncUi for Script {
        fn finish_pending(&mut self, _: &mut DriveSync, _: &TranslationCatalog) {}

        fn form(&mut self, form: &FeatureForm) -> Option<FormValues> {
            self.forms.push(form.clone());
            self.titles.push(form.title.clone());
            match self.steps.pop_front() {
                Some(Step::Form(values)) => values,
                _ => panic!("unexpected form {}", form.title),
            }
        }
        fn choose(&mut self, dialog: &ChoiceDialog) -> Option<usize> {
            self.selections.push(dialog.initial);
            self.titles.push(dialog.title.clone());
            match self.steps.pop_front() {
                Some(Step::Choose(index)) => index,
                _ => panic!("unexpected list {}", dialog.title),
            }
        }
        fn ask_yes_no(&mut self, message: &str) -> bool {
            match self.steps.pop_front() {
                Some(Step::YesNo(answer)) => answer,
                _ => panic!("unexpected question {message}"),
            }
        }
        fn copy_text(&mut self, _text: &str) -> bool {
            true
        }
        fn save_text_file(&mut self, _title: &str, _name: &str) -> Option<PathBuf> {
            None
        }
        fn choose_folder(&mut self, _title: &str) -> Option<PathBuf> {
            match self.steps.pop_front() {
                Some(Step::Folder(path)) => path,
                _ => panic!("unexpected folder dialog"),
            }
        }
        fn status(&mut self, message: &str) {
            self.said.push(message.to_owned());
        }
        fn error(&mut self, message: &str) {
            self.errors.push(message.to_owned());
        }
    }

    fn values(pairs: &[(&str, FormValue)]) -> FormValues {
        pairs
            .iter()
            .map(|(id, value)| ((*id).to_owned(), value.clone()))
            .collect()
    }

    fn connected() -> (tempfile::TempDir, DriveSync) {
        let folder = tempfile::tempdir().unwrap();
        let mut state = State::default();
        state.prefs.encrypt = false;
        state.name = "Desk".into();
        state.save(folder.path()).unwrap();
        let sync = DriveSync::new(folder.path().to_owned());
        (folder, sync)
    }

    fn setup_form(unlock: usize) -> Step {
        Step::Form(Some(values(&[
            ("name", FormValue::Text("Desk".into())),
            ("encrypt", FormValue::Checkbox(true)),
            ("unlock", FormValue::Choice(unlock)),
            ("first", FormValue::Choice(0)),
        ])))
    }

    #[test]
    fn recovery_has_one_named_secret_and_never_asks_to_repeat_a_password() {
        let folder = tempfile::tempdir().unwrap();
        let catalog = apricot_app::embedded_catalog("en");
        let mut sync = DriveSync::new(folder.path().to_owned());
        let mut ui = Script::new(vec![
            setup_form(1),
            Step::Form(Some(values(&[("secret", FormValue::Text("  ".into()))]))),
            Step::Form(None),
            Step::Choose(Some(1)),
            Step::Form(None),
        ]);
        sync.open(&catalog, &mut ui);
        sync.unlock(&catalog, &mut ui);
        assert!(ui.steps.is_empty());
        assert_eq!(
            ui.errors,
            [ui.forms[1].error_message(catalog.text("drive_recovery_key"))]
        );
        assert!(
            !ui.forms[0]
                .fields
                .iter()
                .any(|f| f.id == "password" || f.id == "confirm")
        );
        for form in &ui.forms[1..] {
            assert_eq!(
                form.fields,
                [FormField::secret(
                    "secret",
                    catalog.text("drive_recovery_key"),
                    ""
                )]
            );
        }
        assert!(!sync.busy());
    }

    #[test]
    fn setup_rejects_a_short_or_repeated_password_and_cancel_saves_nothing() {
        let folder = tempfile::tempdir().unwrap();
        let catalog = apricot_app::embedded_catalog("en");
        let mut sync = DriveSync::new(folder.path().to_owned());
        let form = |password: &str, confirm: &str| {
            Step::Form(Some(values(&[
                ("password", FormValue::Text(password.into())),
                ("confirm", FormValue::Text(confirm.into())),
            ])))
        };
        let mut ui = Script::new(vec![
            setup_form(0),
            form("short", "short"),
            form("a long password", "another password"),
            Step::Form(None),
        ]);
        sync.open(&catalog, &mut ui);
        assert_eq!(
            ui.errors,
            [
                catalog.text("drive_password_short"),
                catalog.text("drive_password_mismatch")
            ]
        );
        assert!(!sync.busy());
        assert!(!sync.connected());
        assert!(!folder.path().join("drive-sync-v1.json").exists());
    }

    #[test]
    fn replacing_data_on_the_first_sync_needs_a_second_yes() {
        let folder = tempfile::tempdir().unwrap();
        let catalog = apricot_app::embedded_catalog("en");
        let mut sync = DriveSync::new(folder.path().to_owned());
        let form = Step::Form(Some(values(&[
            ("name", FormValue::Text("Desk".into())),
            ("encrypt", FormValue::Checkbox(false)),
            ("unlock", FormValue::Choice(0)),
            ("first", FormValue::Choice(2)),
        ])));
        let mut ui = Script::new(vec![form, Step::YesNo(false), Step::Form(None)]);
        sync.open(&catalog, &mut ui);
        assert!(ui.steps.is_empty());
        assert!(!sync.busy());
    }

    #[test]
    fn the_menu_pauses_maps_a_folder_and_saves_settings_locally() {
        let (folder, mut sync) = connected();
        let catalog = apricot_app::embedded_catalog("en");
        let music = folder.path().join("Music");
        std::fs::create_dir(&music).unwrap();
        let mut settings: Vec<(&str, FormValue)> = vec![
            ("mode", FormValue::Choice(2)),
            ("strategy", FormValue::Choice(1)),
            ("settle", FormValue::Number(9.0)),
            ("poll", FormValue::Number(10.0)),
            ("position", FormValue::Number(60.0)),
            ("daily", FormValue::Number(3.0)),
            ("weekly", FormValue::Number(2.0)),
            ("monthly", FormValue::Number(1.0)),
        ];
        let ids: Vec<String> = Category::ALL.into_iter().map(category_id).collect();
        for id in &ids {
            settings.push((id, FormValue::Checkbox(id == "category_favorites")));
        }
        let mut ui = Script::new(vec![
            Step::Choose(Some(2)),
            Step::Choose(Some(8)),
            Step::Choose(Some(0)),
            Step::Form(Some(values(&[("alias", FormValue::Text("Music".into()))]))),
            Step::Folder(Some(music.clone())),
            Step::Choose(None),
            Step::Choose(Some(7)),
            Step::Form(Some(values(&settings))),
            Step::Choose(None),
        ]);
        sync.open(&catalog, &mut ui);
        assert!(ui.steps.is_empty());
        assert!(ui.errors.is_empty(), "{:?}", ui.errors);
        assert_eq!(ui.said[0], catalog.text("drive_paused"));
        let saved = State::load(folder.path()).unwrap();
        assert!(saved.prefs.paused);
        assert_eq!(saved.maps.folders["Music"], music);
        assert_eq!(saved.prefs.mode, Mode::Manual);
        assert_eq!(saved.prefs.strategy, Strategy::Latest);
        assert_eq!(saved.prefs.poll_seconds, 600);
        assert_eq!(saved.prefs.retention.daily, 3);
        assert_eq!(saved.prefs.enabled, BTreeSet::from([Category::Favorites]));
        // A paused, manual device never starts a sync by itself.
        sync.schedule();
        assert!(!sync.busy());
    }

    #[test]
    fn sync_now_keeps_its_selection_and_does_not_start_a_second_job() {
        let (_folder, mut sync) = connected();
        let catalog = apricot_app::embedded_catalog("en");
        // This fixture has no token, so the worker fails locally before
        // making a network request. The script holds its result for us.
        let mut ui = Script::new(vec![
            Step::Choose(Some(1)),
            Step::Choose(Some(1)),
            Step::Choose(None),
        ]);
        sync.open(&catalog, &mut ui);
        assert_eq!(ui.selections, [0, 1, 1]);
        assert_eq!(
            ui.said,
            [catalog.text("drive_syncing"), catalog.text("drive_running")]
        );
        let job = sync.running.take().unwrap();
        assert!(matches!(
            job.receiver.recv_timeout(Duration::from_secs(5)),
            Ok(Err(Error::Locked))
        ));
    }

    #[test]
    fn both_settings_commands_apply_a_result_held_while_settings_was_open() {
        for action in ["open_drive_sync_settings", "open_drive_sync"] {
            let (_folder, mut sync) = connected();
            assert!(sync.connected());
            let mut shell = crate::tests::keyboard::shell();
            let mut ui = crate::tests::equalizer::Ui::default();
            sync.finished = Some((Kind::Manual, Err(Error::Offline)));
            shell.drive_sync = Some(sync);
            shell.activate_action(&mut ui, action);
            let sync = shell.drive_sync.as_ref().unwrap();
            assert!(!sync.busy());
            assert_eq!(sync.last_error, Some(Error::Offline));
            assert_eq!(ui.announcements.len(), 1);
        }
    }

    #[test]
    fn settings_section_opens_preferences_directly() {
        let (_folder, mut sync) = connected();
        let catalog = apricot_app::embedded_catalog("en");
        let mut ui = Script::new(vec![Step::Form(None)]);
        sync.open_settings(&catalog, &mut ui);
        assert_eq!(ui.titles, [catalog.text("drive_menu_settings")]);
        let empty = tempfile::tempdir().unwrap();
        let mut sync = DriveSync::new(empty.path().to_owned());
        let mut ui = Script::new(vec![Step::Form(None)]);
        sync.open_settings(&catalog, &mut ui);
        assert_eq!(ui.titles, [catalog.text("drive_connect_title")]);
        assert!(!sync.busy());
    }

    #[test]
    fn sync_now_without_a_connection_explains_how_to_connect() {
        let folder = tempfile::tempdir().unwrap();
        let catalog = apricot_app::embedded_catalog("en");
        let mut sync = DriveSync::new(folder.path().to_owned());
        let mut ui = Script::default();
        sync.sync_now(&catalog, &mut ui);
        assert_eq!(ui.said, [catalog.text("drive_not_connected")]);
        assert!(!sync.busy());
    }
}
