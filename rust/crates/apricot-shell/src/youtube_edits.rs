//! Explicit My `YouTube` actions shared by the two native context menus.
use crate::ChoiceDialog;
use apricot_app::{
    Application,
    youtube_account::{YoutubeCommand, account_confirmed, editable_video, sign_in_fingerprint},
};
use apricot_core::{MediaItem, TranslationCatalog};
use apricot_platform::youtube_account::{Destination, EditResult, VideoEdit, edit_video};
use std::sync::mpsc::{self, Receiver, TryRecvError};

#[derive(Default)]
pub struct Edits(Option<Pending>);

struct Pending {
    target: Target,
    receiver: Receiver<EditResult>,
}

struct Target {
    video: String,
    title: String,
    fingerprint: String,
}

pub enum Response {
    Message(&'static str),
    Select(Selection),
}

pub struct Selection {
    target: Target,
    choices: Vec<Destination>,
}

impl Selection {
    #[must_use]
    pub fn dialog(&self, catalog: &TranslationCatalog) -> ChoiceDialog {
        let title = catalog.text("youtube_add").to_owned();
        ChoiceDialog {
            title: title.clone(),
            prompt: self.target.title.clone(),
            list_name: title,
            choices: Destination::labels(&self.choices, catalog),
            initial: 0,
            ok: catalog.text("add_to_playlist").to_owned(),
            cancel: catalog.text("cancel").to_owned(),
        }
    }

    #[must_use]
    pub fn still_selected(&self, item: Option<&MediaItem>) -> bool {
        item.and_then(editable_video).as_ref() == Some(&self.target.video)
    }
}

// Read and verify the very same snapshot the worker will send.
fn session(app: &Application) -> Option<(String, String)> {
    let cookies = app.youtube_cookies_text()?;
    let jar = apricot_app::cookies::parse_netscape_cookie_text(&cookies, "cookies.txt").ok()?;
    if !apricot_app::cookies::cookie_jar_has_login_cookies(&jar) {
        return None;
    }
    let fingerprint = sign_in_fingerprint(&cookies)?;
    app.youtube_account_name()?;
    account_confirmed(&app.app_data_folder(), Some(&fingerprint)).then_some((cookies, fingerprint))
}

impl Edits {
    #[must_use]
    pub const fn busy(&self) -> bool {
        self.0.is_some()
    }

    pub fn begin(
        &mut self,
        app: &Application,
        item: &MediaItem,
        command: YoutubeCommand,
    ) -> &'static str {
        if self.busy() {
            return "my_youtube_loading";
        }
        let Some(video) = editable_video(item) else {
            return "no_selection";
        };
        let Some((cookies, fingerprint)) = session(app) else {
            return "my_youtube_not_signed_in";
        };
        let edit = match command {
            YoutubeCommand::Like => VideoEdit::Like,
            YoutubeCommand::Unlike => VideoEdit::Unlike,
            YoutubeCommand::AddToPlaylist => VideoEdit::Destinations,
        };
        self.start(
            Target {
                video,
                title: item.title.clone(),
                fingerprint,
            },
            cookies,
            edit,
        )
    }

    pub fn add(&mut self, app: &Application, selection: Selection, index: usize) -> &'static str {
        if self.busy() {
            return "my_youtube_loading";
        }
        let Some(list) = selection.choices.get(index) else {
            return "no_selection";
        };
        let Some((cookies, fingerprint)) = session(app) else {
            return "my_youtube_not_signed_in";
        };
        if selection.target.fingerprint != fingerprint {
            return "youtube_unconfirmed";
        }
        self.start(selection.target, cookies, VideoEdit::Add(list.clone()))
    }

    fn start(&mut self, target: Target, cookies: String, edit: VideoEdit) -> &'static str {
        let (sender, receiver) = mpsc::channel();
        let video = target.video.clone();
        std::thread::spawn(move || {
            let _ = sender.send(edit_video(&cookies, &video, &edit));
        });
        self.0 = Some(Pending { target, receiver });
        "my_youtube_loading"
    }

    pub fn poll(&mut self, app: &Application) -> Option<Response> {
        let result = match self.0.as_ref()?.receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Disconnected) => EditResult::Unconfirmed,
            Err(TryRecvError::Empty) => return None,
        };
        let target = self.0.take()?.target;
        if session(app).is_none_or(|(_, key)| key != target.fingerprint) {
            return Some(Response::Message("youtube_unconfirmed"));
        }
        Some(match result {
            EditResult::Updated => Response::Message("done"),
            EditResult::SignedOut => Response::Message("my_youtube_not_signed_in"),
            EditResult::Unconfirmed => Response::Message("youtube_unconfirmed"),
            EditResult::Choose(choices) if choices.is_empty() => {
                Response::Message("youtube_no_destinations")
            }
            EditResult::Choose(choices) => Response::Select(Selection { target, choices }),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use apricot_app::youtube_account::sign_in_snapshot;

    #[test]
    fn a_completed_playlist_request_waits_for_the_modal_to_close() {
        let mut shell = crate::tests::keyboard::shell();
        let mut ui = crate::tests::equalizer::Ui::default();
        let (sender, receiver) = mpsc::channel();
        shell.my_youtube.edits = Edits(Some(Pending {
            target: Target {
                video: "dQw4w9WgXcQ".into(),
                title: "Video".into(),
                fingerprint: "expired".into(),
            },
            receiver,
        }));
        sender.send(EditResult::Choose(vec![])).unwrap();
        ui.modal_open = true;
        assert!(shell.poll_youtube_edits(&mut ui));
        assert!(ui.announcements.is_empty());
        ui.modal_open = false;
        // The stale session is detected only after the dialog closes.
        assert!(!shell.poll_youtube_edits(&mut ui));
        assert_eq!(ui.announcements, [shell.text("youtube_unconfirmed")]);
        assert!(!shell.poll_youtube_edits(&mut ui));
        assert_eq!(ui.announcements.len(), 1);
    }

    fn test_application(dir: &std::path::Path) -> Application {
        let paths = apricot_storage::SettingsPaths::for_app_data(dir, &dir.join("old"));
        let defaults = apricot_storage::SettingsDocument::with_platform_defaults(
            String::new(),
            String::new(),
            "beta",
        );
        Application::new(
            apricot_app::SettingsController::load(paths, defaults),
            apricot_app::MainMenuAvailability::default(),
        )
    }

    #[test]
    fn only_an_unchanged_unsigned_import_can_fall_back_to_the_sign_in_window() {
        use crate::my_youtube::AccountCheck;
        let folder = tempfile::tempdir().unwrap();
        let app = test_application(folder.path());
        let cookies =
            "# Netscape HTTP Cookie File\n.youtube.com\tTRUE\t/\tTRUE\t0\tLOGIN_INFO\tfirst\n";
        std::fs::write(app.cached_cookies_file(), cookies).unwrap();
        assert!(app.youtube_cookies_have_sign_in());
        assert_eq!(AccountCheck::run(cookies).finish(&app), Ok(None));
        assert!(
            app.confirm_youtube_sign_in(sign_in_snapshot(cookies), Ok(Some("Invalid".into())))
                .is_err()
        );
        assert!(app.youtube_account_name().is_none());
        let check = AccountCheck::run(cookies);
        std::fs::write(
            app.cached_cookies_file(),
            cookies.replace("first", "second"),
        )
        .unwrap();
        assert_eq!(check.finish(&app), Err("download_state_cancelled"));
        let check = AccountCheck::run(cookies);
        std::fs::remove_file(app.cached_cookies_file()).unwrap();
        assert_eq!(check.finish(&app), Err("download_state_cancelled"));
    }

    #[test]
    fn another_session_cannot_receive_an_old_playlist_picker() {
        let folder = tempfile::tempdir().unwrap();
        let app = test_application(folder.path());
        let cookies =
            "# Netscape HTTP Cookie File\n.youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tfirst\n";
        std::fs::write(app.cached_cookies_file(), cookies).unwrap();
        assert!(session(&app).is_none());
        let first = sign_in_snapshot(cookies);
        assert!(
            app.confirm_youtube_sign_in(first, Err("offline".into()))
                .is_err()
        );
        assert!(session(&app).is_none());
        app.confirm_youtube_sign_in(first, Ok(Some("Example".into())))
            .unwrap();
        let (_, fingerprint) = session(&app).unwrap();
        let (sender, receiver) = mpsc::channel();
        let mut edits = Edits(Some(Pending {
            target: Target {
                video: "dQw4w9WgXcQ".into(),
                title: "test".into(),
                fingerprint,
            },
            receiver,
        }));
        assert!(edits.poll(&app).is_none());
        assert!(edits.busy());
        std::fs::write(
            app.cached_cookies_file(),
            cookies.replace("first", "second"),
        )
        .unwrap();
        assert!(
            app.confirm_youtube_sign_in(first, Ok(Some("Stale".into())))
                .is_err()
        );
        assert!(app.confirm_youtube_sign_in(first, Ok(None)).is_err());
        assert!(session(&app).is_none());
        let next = sign_in_snapshot(&cookies.replace("first", "second"));
        app.confirm_youtube_sign_in(next, Ok(Some("Someone else".into())))
            .unwrap();
        sender.send(EditResult::Choose(vec![])).unwrap();
        assert!(matches!(
            edits.poll(&app),
            Some(Response::Message("youtube_unconfirmed"))
        ));
        assert!(!edits.busy());
    }
}
