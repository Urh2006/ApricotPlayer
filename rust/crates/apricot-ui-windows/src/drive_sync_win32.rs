//! Native wrapper for the shared Google Drive sync and backups
//! (`apricot_shell::drive_sync`): the modal lists and forms on the main
//! window, the one-second timer and the last sync when the window closes.
use super::{
    MainMenuSelection, MainView, WindowState, ask_yes_no, refresh_main_menu, set_status,
    show_error_message, state, state_mut,
};
use apricot_shell::drive_sync::{DriveSync, DriveSyncUi, Report, TICK_SECONDS};
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::{
        Input::KeyboardAndMouse::IsWindowEnabled,
        WindowsAndMessaging::{KillTimer, PostMessageW, SetTimer},
    },
};

/// The main window's sync timer.
pub(super) const TIMER_ID: usize = 8601;

/// The sync screens, owned by the main window.
struct Dialogs {
    owner: HWND,
}

impl DriveSyncUi for Dialogs {
    fn finish_pending(&mut self, sync: &mut DriveSync, catalog: &apricot_core::TranslationCatalog) {
        // SAFETY: the choice dialog has returned. with_sync still owns
        // the sync state, preventing reentry from the window timer.
        unsafe {
            let Some(state) = state_mut(self.owner) else {
                return;
            };
            let busy = state.settings_open
                || !IsWindowEnabled(self.owner).as_bool()
                || !matches!(state.view, MainView::MainMenu | MainView::Player);
            if let Some(report) = sync.tick(&mut state.application, catalog, busy) {
                apply(self.owner, &report);
                if report.prompt {
                    sync.show_pending(catalog, self);
                }
            }
        }
    }

    fn form(&mut self, form: &apricot_shell::FeatureForm) -> Option<apricot_shell::FormValues> {
        crate::feature_form_win32::show(self.owner, form)
    }

    fn choose(&mut self, dialog: &apricot_shell::ChoiceDialog) -> Option<usize> {
        crate::playlist_dialog_win32::choose_with_initial(
            self.owner,
            &dialog.title,
            &dialog.prompt,
            &dialog.choices,
            dialog.initial,
            &dialog.ok,
            &dialog.cancel,
        )
        .ok()
        .flatten()
    }

    fn ask_yes_no(&mut self, message: &str) -> bool {
        // SAFETY: the owner is the live main window.
        unsafe { ask_yes_no(self.owner, message) }
    }

    fn copy_text(&mut self, text: &str) -> bool {
        crate::clipboard_win32::copy_text(self.owner, text).is_ok()
    }

    fn save_text_file(&mut self, title: &str, default_name: &str) -> Option<std::path::PathBuf> {
        let directory = std::env::var_os("USERPROFILE")
            .map(|home| std::path::PathBuf::from(home).join("Documents"))
            .unwrap_or_default();
        crate::file_dialog_win32::save_file_with_filters(
            self.owner,
            title,
            &[(title.to_owned(), "*.txt".to_owned())],
            &directory,
            default_name,
            "txt",
        )
        .ok()
        .flatten()
    }

    fn choose_folder(&mut self, title: &str) -> Option<std::path::PathBuf> {
        crate::folder_dialog_win32::choose_media_folder(self.owner, title)
    }

    fn status(&mut self, message: &str) {
        // SAFETY: the owner is the live main window.
        unsafe {
            if let Some(state) = state(self.owner) {
                set_status(state, message, true);
            }
        }
    }

    fn error(&mut self, message: &str) {
        // SAFETY: the owner is the live main window.
        unsafe { show_error_message(self.owner, message) }
    }
}

pub(super) fn new_state(application: &apricot_app::Application) -> DriveSync {
    DriveSync::new(application.app_data_folder())
}

fn catalog(state: &WindowState) -> apricot_core::TranslationCatalog {
    apricot_app::embedded_catalog(&state.application.settings().language)
}

/// Starts the timer when the window shows.
pub(super) unsafe fn start(window: HWND) {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // One second.
    let interval = (TICK_SECONDS * 1000.0) as u32;
    let _ = SetTimer(Some(window), TIMER_ID, interval, None);
}

/// Runs a sync screen with the window's sync state taken out of it, so a
/// nested message loop never sees it twice.
unsafe fn with_sync(
    window: HWND,
    run: impl FnOnce(&mut DriveSync, &apricot_core::TranslationCatalog, &mut Dialogs),
) {
    let Some(state) = state_mut(window) else {
        return;
    };
    let catalog = catalog(state);
    let Some(mut sync) = state.drive_sync.take() else {
        return;
    };
    let previous_modal = state.modal_open;
    state.modal_open = true;
    let mut dialogs = Dialogs { owner: window };
    run(&mut sync, &catalog, &mut dialogs);
    if let Some(state) = state_mut(window) {
        state.modal_open = previous_modal;
        state.drive_sync = Some(sync);
    }
    if !previous_modal {
        super::resume_deferred_window_work(window);
    }
}

/// Main menu Sync and backups, `open_drive_sync`.
pub(super) unsafe fn show(window: HWND) {
    with_sync(window, |sync, catalog, dialogs| sync.open(catalog, dialogs));
}

pub(super) unsafe fn settings(window: HWND) {
    with_sync(window, |sync, catalog, dialogs| {
        sync.open_settings(catalog, dialogs);
    });
}

/// `drive_sync_now`.
pub(super) unsafe fn sync_now(window: HWND) {
    with_sync(window, |sync, catalog, dialogs| {
        sync.sync_now(catalog, dialogs);
    });
}

/// `TIMER_ID`.
pub(super) unsafe fn tick(window: HWND) {
    let Some(state) = state_mut(window) else {
        return;
    };
    let busy = state.modal_open
        || state.settings_open
        || !IsWindowEnabled(window).as_bool()
        || !matches!(state.view, MainView::MainMenu | MainView::Player);
    let catalog = catalog(state);
    let Some(sync) = state.drive_sync.as_mut() else {
        return;
    };
    let Some(report) = sync.tick(&mut state.application, &catalog, busy) else {
        return;
    };
    apply(window, &report);
    if report.prompt {
        with_sync(window, |sync, catalog, dialogs| {
            sync.show_pending(catalog, dialogs);
        });
    }
}

/// The profile files a sync replaced take effect without moving focus.
unsafe fn apply(window: HWND, report: &Report) {
    if report.stations_changed()
        && let Some(state) = state_mut(window)
    {
        state.source_tools.invalidate_synced_lists();
    }
    if report.settings_changed() {
        super::apply_integrations(window);
        let _ = super::apply_global_shortcuts(window);
    }
    // As after Settings: a synced equalizer replaces the player's own, but
    // only when the equalizer itself changed; then audio processing, in the
    // order Settings applies them.
    if report.equalizer_changed {
        if let Some(state) = state_mut(window) {
            state.application.set_player_equalizer(None);
        }
        let _ = PostMessageW(
            Some(window),
            super::WM_APPLY_GLOBAL_EQUALIZER,
            WPARAM(1),
            LPARAM(0),
        );
    }
    if report.settings_changed() {
        let _ = PostMessageW(
            Some(window),
            super::WM_APPLY_AUDIO_PROCESSING,
            WPARAM(0),
            LPARAM(0),
        );
    }
    let Some(state) = state_mut(window) else {
        return;
    };
    // Only a menu that really changed is rebuilt: rebuilding the focused
    // list makes the screen reader read the item again.
    if !report.files.is_empty()
        && state.view == MainView::MainMenu
        && state.application.main_menu_model() != state.model
    {
        refresh_main_menu(state, MainMenuSelection::Preserve);
    }
    if let Some(message) = &report.message {
        set_status(state, message, report.announce);
    }
}

/// `WM_DESTROY`: the last sync, before the window state is dropped.
pub(super) unsafe fn shutdown(window: HWND, state: &mut WindowState) {
    let _ = KillTimer(Some(window), TIMER_ID);
    if let Some(sync) = state.drive_sync.as_mut() {
        sync.cancel();
        sync.shutdown();
    }
}
