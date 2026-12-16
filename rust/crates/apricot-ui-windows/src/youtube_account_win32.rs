//! My `YouTube` (2.2.0): the main menu entry below Spotify with the lists of
//! the signed-in `YouTube` account. Each list opens as a `YouTube` collection
//! (Enter plays, Load more at the end, the usual context menu); Back returns
//! to the same row here. The sign-in first reads the user's own browser, as
//! the cookie export in Settings does, and otherwise opens `ApricotPlayer`'s
//! own sign-in window, which closes by itself once `YouTube` knows the user.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use apricot_app::YoutubeCollectionKind;
use apricot_app::youtube_account::{MyYoutubeEntry, MyYoutubeModel};
use apricot_core::{Route, RouteFrame};
use windows::Win32::{
    Foundation::{HWND, WPARAM},
    UI::WindowsAndMessaging::{
        LB_GETCURSEL, LB_RESETCONTENT, LB_SETCURSEL, SendMessageW, SetForegroundWindow,
    },
};

use super::{
    MainView, add_list_string, ask_yes_no, cancel_local_folder_scan, cancel_youtube_work,
    catalog_text, focus_list, layout_controls_state, remember_menu_item, restore_from_tray,
    set_open_button_label, set_status, show_error_message, show_main_menu,
    start_youtube_collection_work, state, state_mut, stop_controlled_repeat,
};

/// How long the own sign-in window waits for the user.
const SIGN_IN_TIMEOUT: std::time::Duration = std::time::Duration::from_mins(15);

#[derive(Default)]
pub(super) struct MyYoutubeState {
    edits: apricot_shell::youtube_edits::Edits,
    rows: Vec<MyYoutubeEntry>,
    selected: Option<MyYoutubeEntry>,
    /// The own sign-in window is open; setting it closes the window.
    signing_in: Option<Arc<AtomicBool>>,
    /// The worker that drives the sign-in window and closes it.
    worker: Option<std::thread::JoinHandle<()>>,
    /// The user's browser the cookies came from, until `YouTube` confirms
    /// them; when it does not, the own window follows.
    from_browser: Option<String>,
    /// A sign-in runs: the browser export, the own window or `YouTube`'s
    /// answer. A second one does not start meanwhile.
    busy: bool,
}

pub(super) const EDIT_TIMER: usize = 8602;

unsafe fn edit_status(window: HWND, state: &super::WindowState, key: &str) {
    set_status(state, catalog(state).text(key), true);
    if state.my_youtube.edits.busy() {
        windows::Win32::UI::WindowsAndMessaging::SetTimer(Some(window), EDIT_TIMER, 100, None);
    }
}

pub(super) unsafe fn edit(
    window: HWND,
    item: &apricot_core::MediaItem,
    command: apricot_app::youtube_account::YoutubeCommand,
) {
    let Some(state) = state_mut(window) else {
        return;
    };
    let key = state
        .my_youtube
        .edits
        .begin(&state.application, item, command);
    edit_status(window, state, key);
}

pub(super) unsafe fn poll_edits(window: HWND) {
    use apricot_shell::youtube_edits::Response;
    use windows::Win32::UI::{
        Input::KeyboardAndMouse::IsWindowEnabled, WindowsAndMessaging::KillTimer,
    };
    if !IsWindowEnabled(window).as_bool()
        || !super::app_has_focus(window)
        || state(window).is_none_or(|s| s.modal_open || s.settings_open)
    {
        return;
    }
    let Some(state) = state_mut(window) else {
        return;
    };
    let response = state.my_youtube.edits.poll(&state.application);
    if !state.my_youtube.edits.busy() {
        let _ = KillTimer(Some(window), EDIT_TIMER);
    }
    match response {
        Some(Response::Message(key)) => edit_status(window, state, key),
        Some(Response::Select(selection)) => {
            let dialog = selection.dialog(&catalog(state));
            if !selection.still_selected(super::active_media_item(window).as_ref()) {
                if let Some(current) = super::state(window) {
                    edit_status(window, current, "download_state_cancelled");
                }
                return;
            }
            let Some(current) = state_mut(window) else {
                return;
            };
            current.modal_open = true;
            let chosen = crate::playlist_dialog_win32::choose_with_initial(
                window,
                &dialog.title,
                &dialog.prompt,
                &dialog.choices,
                dialog.initial,
                &dialog.ok,
                &dialog.cancel,
            );
            let Some(current) = state_mut(window) else {
                return;
            };
            current.modal_open = false;
            let key = match chosen {
                Ok(Some(index)) => {
                    current
                        .my_youtube
                        .edits
                        .add(&current.application, selection, index)
                }
                Ok(None) => "download_state_cancelled",
                Err(_) => "file_action_unavailable",
            };
            edit_status(window, current, key);
            super::resume_deferred_window_work(window);
        }
        None => {}
    }
}

pub(super) const fn is_view(view: MainView) -> bool {
    matches!(view, MainView::MyYoutube)
}

fn catalog(state: &super::WindowState) -> apricot_core::TranslationCatalog {
    apricot_app::embedded_catalog(&state.application.settings().language)
}

/// Main menu My `YouTube`, `open_my_youtube`.
pub(super) unsafe fn show(window: HWND) {
    remember_menu_item(window, "my_youtube");
    restore_from_tray(window);
    stop_controlled_repeat(window);
    let Some(state) = state_mut(window) else {
        return;
    };
    cancel_youtube_work(window, state);
    cancel_local_folder_scan(window, state);
    if state.application.current_route() != Route::MyYoutube {
        state.application.navigate_main_menu();
        state
            .application
            .navigate_to(RouteFrame::new(Route::MyYoutube));
    }
    state.view = MainView::MyYoutube;
    let catalog = catalog(state);
    let model = MyYoutubeModel::build(
        &catalog,
        state.application.youtube_signed_in(),
        state.application.youtube_account_name().as_deref(),
    );
    set_open_button_label(state, "open");
    SendMessageW(state.list, LB_RESETCONTENT, None, None);
    crate::accessibility_win32::set_control_name(state.list, &model.accessible_name);
    for row in &model.rows {
        add_list_string(state.list, &row.label);
    }
    state.my_youtube.rows = model.rows.iter().map(|row| row.entry).collect();
    let selected = state
        .my_youtube
        .selected
        .and_then(|entry| state.my_youtube.rows.iter().position(|row| *row == entry))
        .unwrap_or(0);
    SendMessageW(state.list, LB_SETCURSEL, Some(WPARAM(selected)), None);
    layout_controls_state(window, state);
    focus_list(state.list);
}

/// Enter or Open on a row.
pub(super) unsafe fn activate(window: HWND) {
    let Some(entry) = state(window).and_then(|state| {
        let index = usize::try_from(SendMessageW(state.list, LB_GETCURSEL, None, None).0).ok()?;
        state.my_youtube.rows.get(index).copied()
    }) else {
        return;
    };
    if let Some(state) = state_mut(window) {
        state.my_youtube.selected = Some(entry);
    }
    match entry {
        MyYoutubeEntry::SignIn => sign_in(window),
        MyYoutubeEntry::Feed(feed) => open_feed(window, feed),
        MyYoutubeEntry::ImportSubscriptions => import_subscriptions(window),
        MyYoutubeEntry::SignOut => sign_out(window),
    }
}

/// Escape and Back: the main menu.
pub(super) unsafe fn back(window: HWND) {
    show_main_menu(window);
}

unsafe fn open_feed(window: HWND, feed: apricot_app::YoutubeAccountFeed) {
    let work = {
        let Some(state) = state_mut(window) else {
            return;
        };
        let catalog = catalog(state);
        if !state.application.youtube_signed_in() {
            set_status(state, catalog.text("my_youtube_not_signed_in"), true);
            return;
        }
        let title = catalog.text(feed.text_key()).to_owned();
        match state.application.begin_youtube_collection(
            title.clone(),
            feed.web_url(),
            YoutubeCollectionKind::Account(feed),
        ) {
            Ok(work) => {
                let message = catalog.text("my_youtube_loading");
                set_status(state, message, false);
                work
            }
            Err(error) => {
                set_status(state, &error.to_string(), true);
                return;
            }
        }
    };
    start_youtube_collection_work(window, work);
}

// ---------------------------------------------------------------------------
// Sign-in

unsafe fn sign_in(window: HWND) {
    let Some(state) = state(window) else {
        return;
    };
    let catalog = catalog(state);
    if state.my_youtube.busy {
        set_status(state, catalog.text("my_youtube_signing_in"), true);
        return;
    }
    // The browser chosen in Settings, otherwise the default browser.
    let mut browser =
        apricot_app::cookies::normalized_cookies_browser(state.application.settings());
    if browser.is_empty() {
        browser = apricot_platform::browser_cookies::default_browser().unwrap_or_default();
    }
    let chromium = apricot_app::cookies::CHROMIUM_COOKIE_BROWSERS.contains(&browser.as_str());
    // Urh (2.2.0): first the user's own browser, then the own window.
    if !browser.is_empty() && crate::cookies_win32::ytdlp_available() {
        let title = apricot_app::cookies::browser_title(&browser);
        let running = apricot_platform::browser_cookies::cookie_browser_is_running(&browser);
        let question = catalog
            .text(if running {
                "my_youtube_browser_close_question"
            } else {
                "my_youtube_browser_question"
            })
            .replace("{browser}", &title);
        if ask_yes_no(window, &question) {
            let Some(state) = state_mut(window) else {
                return;
            };
            state.my_youtube.busy = true;
            set_status(state, catalog.text("my_youtube_signing_in"), true);
            let settings = state.application.settings();
            crate::cookies_win32::spawn_export(
                window,
                crate::cookies_win32::CookieExportOrigin::MyYoutube,
                settings.language.clone(),
                browser,
                settings.cookies_browser_profile.clone(),
                state.application.cached_cookies_file(),
            );
            return;
        }
    }
    open_sign_in_window(window, if chromium { &browser } else { "" });
}

/// `ApricotPlayer`'s own sign-in window with its own browser profile.
unsafe fn open_sign_in_window(window: HWND, preferred: &str) {
    let Some(state) = state_mut(window) else {
        return;
    };
    let catalog = catalog(state);
    let Some(browser) = apricot_platform::browser_cookies::youtube_sign_in_browser(preferred)
    else {
        state.my_youtube.busy = false;
        show_error_message(window, catalog.text("my_youtube_no_browser"));
        return;
    };
    let profile =
        apricot_app::youtube_account::sign_in_user_data_dir(&state.application.app_data_folder());
    let cancel = Arc::new(AtomicBool::new(false));
    state.my_youtube.signing_in = Some(cancel.clone());
    state.my_youtube.busy = true;
    set_status(state, catalog.text("my_youtube_own_window"), true);
    let target = window.0 as isize;
    state.my_youtube.worker = Some(std::thread::spawn(move || {
        let result = apricot_platform::browser_cookies::youtube_sign_in_with_own_profile(
            &browser,
            &profile,
            SIGN_IN_TIMEOUT,
            &cancel,
            apricot_app::youtube_account::devtools_cookies_signed_in,
        );
        crate::cookies_win32::post_event(
            target,
            crate::cookies_win32::CookieEvent::YoutubeSignIn {
                browser,
                result: Box::new(result),
            },
        );
    }));
}

/// The user's browser was read (or could not be): signed in, or on to the
/// own sign-in window.
pub(super) unsafe fn browser_read(window: HWND, browser: &str, succeeded: bool) {
    let signed_in =
        state(window).is_some_and(|state| state.application.youtube_cookies_have_sign_in());
    if succeeded && signed_in {
        if let Some(state) = state_mut(window) {
            state.my_youtube.from_browser = Some(browser.to_owned());
        }
        signed_in_now(window);
    } else {
        let chromium = apricot_app::cookies::CHROMIUM_COOKIE_BROWSERS.contains(&browser);
        open_sign_in_window(window, if chromium { browser } else { "" });
    }
}

/// The own sign-in window ended.
pub(super) unsafe fn sign_in_window_ended(
    window: HWND,
    browser: &str,
    result: Result<Vec<serde_json::Value>, apricot_platform::browser_cookies::SignInEnd>,
) {
    use apricot_platform::browser_cookies::SignInEnd;
    let Some(state) = state_mut(window) else {
        return;
    };
    state.my_youtube.signing_in = None;
    // Signed in cookies go on to YouTube's answer, which is busy again.
    state.my_youtube.busy = false;
    let catalog = catalog(state);
    restore_from_tray(window);
    let _ = SetForegroundWindow(window);
    match result {
        Ok(cookies) => match state.application.finish_youtube_sign_in(browser, &cookies) {
            Ok(()) => {
                crate::cookies_win32::reset_repair_suppression();
                crate::cookies_win32::update_repair_settings(state.application.settings());
                signed_in_now(window);
            }
            Err(error) => show_error_message(
                window,
                &catalog
                    .text("my_youtube_sign_in_failed")
                    .replace("{error}", &error),
            ),
        },
        Err(SignInEnd::Closed) => {
            set_status(state, catalog.text("my_youtube_sign_in_cancelled"), true);
        }
        Err(SignInEnd::TimedOut) => {
            set_status(state, catalog.text("my_youtube_sign_in_timeout"), true);
        }
        Err(SignInEnd::Failed(error)) => show_error_message(
            window,
            &catalog
                .text("my_youtube_sign_in_failed")
                .replace("{error}", &error),
        ),
    }
    if state_mut(window).is_some_and(|state| is_view(state.view)) {
        show(window);
    }
}

/// The cookies hold a sign-in: `YouTube` is asked whether it accepts it and
/// for the name, in the background. Only its answer makes the account
/// signed in.
unsafe fn signed_in_now(window: HWND) {
    let Some(state) = state_mut(window) else {
        return;
    };
    state.my_youtube.busy = true;
    let cookies = state.application.youtube_cookies_text().unwrap_or_default();
    let target = window.0 as isize;
    std::thread::spawn(move || {
        let answer = apricot_shell::my_youtube::AccountCheck::run(&cookies);
        crate::cookies_win32::post_event(
            target,
            crate::cookies_win32::CookieEvent::YoutubeAccountChecked(answer),
        );
    });
}

/// Only a positive reply for the current session can confirm a sign-in.
pub(super) unsafe fn account_checked(
    window: HWND,
    answer: apricot_shell::my_youtube::AccountCheck,
) {
    let Some(state) = state_mut(window) else {
        return;
    };
    // The own window that may follow is busy again.
    state.my_youtube.busy = false;
    let catalog = catalog(state);
    let from_browser = state.my_youtube.from_browser.take();
    let name = match answer.finish(&state.application) {
        Ok(Some(name)) => name,
        Err(key) => {
            set_status(state, catalog.text(key), true);
            return;
        }
        Ok(None) => {
            let _ = state.application.sign_out_of_youtube();
            crate::cookies_win32::update_repair_settings(state.application.settings());
            if let Some(browser) = from_browser {
                let text = catalog
                    .text("my_youtube_browser_not_signed_in")
                    .replace("{browser}", &apricot_app::cookies::browser_title(&browser));
                set_status(state, &text, true);
                let chromium =
                    apricot_app::cookies::CHROMIUM_COOKIE_BROWSERS.contains(&browser.as_str());
                open_sign_in_window(window, if chromium { &browser } else { "" });
            } else {
                show_error_message(window, catalog.text("my_youtube_not_accepted"));
            }
            return;
        }
    };
    let text = catalog
        .text("my_youtube_signed_in")
        .replace("{name}", &name);
    set_status(state, &text, true);
    // The sign-in the user started has just finished: the lists appear
    // with Home selected.
    state.my_youtube.selected = Some(MyYoutubeEntry::Feed(apricot_app::YoutubeAccountFeed::Home));
    if is_view(state.view) {
        show(window);
    }
}

unsafe fn sign_out(window: HWND) {
    let Some(state) = state(window) else {
        return;
    };
    let catalog = catalog(state);
    if !ask_yes_no(window, catalog.text("my_youtube_sign_out_confirm")) {
        return;
    }
    let Some(state) = state_mut(window) else {
        return;
    };
    match state.application.sign_out_of_youtube() {
        Ok(()) => {
            crate::cookies_win32::update_repair_settings(state.application.settings());
            state.my_youtube.selected = Some(MyYoutubeEntry::SignIn);
            set_status(state, catalog.text("my_youtube_signed_out"), true);
            show(window);
        }
        Err(error) => show_error_message(window, &error),
    }
}

// ---------------------------------------------------------------------------
// Import of the account's subscriptions

unsafe fn import_subscriptions(window: HWND) {
    let Some(state) = state_mut(window) else {
        return;
    };
    let text = catalog_text(&state.application, "my_youtube_importing");
    set_status(state, &text, true);
    super::load_all_youtube_collection(
        window,
        apricot_app::YoutubeAccountFeed::Channels.web_url(),
        YoutubeCollectionKind::Account(apricot_app::YoutubeAccountFeed::Channels),
        super::AllCollectionPurpose::ImportSubscriptions,
    );
}

/// The account's channels arrived: the new ones join `ApricotPlayer`'s
/// subscriptions; nothing is removed.
pub(super) unsafe fn channels_read(window: HWND, channels: Vec<apricot_core::MediaItem>) {
    let Some(state) = state_mut(window) else {
        return;
    };
    let catalog = catalog(state);
    let total = channels
        .iter()
        .filter(|item| item.kind == apricot_core::MediaKind::Channel)
        .count();
    if total == 0 {
        set_status(state, catalog.text("my_youtube_import_empty"), true);
        return;
    }
    let new = apricot_app::youtube_account::channels_to_import(channels, |item| {
        state.application.is_subscribed(item)
    });
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |duration| duration.as_secs_f64());
    let mut added = 0;
    for item in &new {
        match state.application.subscribe_to_item(item, now) {
            Ok(_) => added += 1,
            Err(error) => {
                show_error_message(window, &error.to_string());
                break;
            }
        }
    }
    let Some(state) = state_mut(window) else {
        return;
    };
    let text = catalog
        .text("my_youtube_imported")
        .replace("{count}", &added.to_string())
        .replace("{existing}", &(total - new.len()).to_string());
    set_status(state, &text, true);
    focus_list(state.list);
}

/// Closes an open sign-in window when `ApricotPlayer` exits and waits until
/// its browser is gone (a few seconds at most).
pub(super) fn shutdown(state: &mut super::WindowState) {
    if let Some(cancel) = &state.my_youtube.signing_in {
        cancel.store(true, Ordering::SeqCst);
    }
    if let Some(worker) = state.my_youtube.worker.take() {
        let _ = worker.join();
    }
}
