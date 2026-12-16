//! Signed-in requests for My `YouTube`. Only explicit menu commands change the account.
use std::fmt::Write as _;
use std::io::Read;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;
use sha1::{Digest, Sha1};

const ORIGIN: &str = "https://www.youtube.com";

const WEB_CLIENT_VERSION: &str = "2.20251120.01.00";

use apricot_core::youtube_session::{session_key, youtube_cookies};

/// `YouTube`'s web authorization: `SAPISIDHASH <time>_<sha1(time sapisid origin)>`.
fn sapisid_hash(sapisid: &str, seconds: u64) -> String {
    let digest = Sha1::digest(format!("{seconds} {sapisid} {ORIGIN}").as_bytes());
    let hex = digest.iter().fold(String::new(), |mut hex, byte| {
        let _ = write!(hex, "{byte:02x}");
        hex
    });
    format!("SAPISIDHASH {seconds}_{hex}")
}

/// The account name in an account menu answer.
fn account_name_of(answer: &Value) -> Option<String> {
    let header = answer.pointer(
        "/actions/0/openPopupAction/popup/multiPageMenuRenderer/header/activeAccountHeaderRenderer",
    )?;
    let name = header
        .pointer("/accountName/simpleText")
        .and_then(Value::as_str)
        .or_else(|| {
            header
                .pointer("/accountName/runs/0/text")
                .and_then(Value::as_str)
        })?
        .trim();
    (!name.is_empty()).then(|| name.to_owned())
}

/// The signed-in account's name, `None` when the cookies hold no sign-in
/// `YouTube` accepts.
///
/// # Errors
/// The network error text.
pub fn account_name(netscape: &str) -> Result<Option<String>, String> {
    Ok(
        request(netscape, "account/account_menu", serde_json::json!({}))?
            .as_ref()
            .and_then(account_name_of),
    )
}

fn request(
    netscape: &str,
    endpoint: &'static str,
    mut body: Value,
) -> Result<Option<Value>, String> {
    let cookies = youtube_cookies(netscape);
    let Some(sapisid) = session_key(&cookies) else {
        return Ok(None);
    };
    let header = cookies
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join("; ");
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs());
    body["context"] = serde_json::json!({
        "client": { "clientName": "WEB", "clientVersion": WEB_CLIENT_VERSION, "hl": "en" }
    });
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .build()
        .map_err(|error| error.to_string())?;
    let response = client
        .post(format!("{ORIGIN}/youtubei/v1/{endpoint}?prettyPrint=false"))
        .header("X-Youtube-Client-Name", "1")
        .header("X-Youtube-Client-Version", WEB_CLIENT_VERSION)
        .header(reqwest::header::COOKIE, header)
        .header(reqwest::header::AUTHORIZATION, sapisid_hash(sapisid, seconds))
        .header("X-Origin", ORIGIN)
        .header(reqwest::header::ORIGIN, ORIGIN)
        .header(
            reqwest::header::USER_AGENT,
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36",
        )
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(body.to_string())
        .send()
        .map_err(|error| error.to_string())?;
    if response.status().as_u16() == 401 {
        return Ok(None);
    }
    if !response.status().is_success() {
        return Err(format!("YouTube answered {}", response.status()));
    }
    let answer: Value = serde_json::from_reader(response.take(4_000_000))
        .map_err(|_| "Invalid YouTube response".to_owned())?;
    if answer.pointer("/responseContext/mainAppWebResponseContext/loggedOut")
        == Some(&Value::Bool(true))
    {
        return Ok(None);
    }
    if answer.get("error").is_some() {
        return Err("YouTube rejected the request".to_owned());
    }
    Ok(Some(answer))
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Destination {
    pub title: String,
    id: String,
    privacy: Option<&'static str>,
}

impl Destination {
    #[must_use]
    pub fn labels(lists: &[Self], catalog: &apricot_core::TranslationCatalog) -> Vec<String> {
        use std::collections::HashSet;
        let mut seen = HashSet::new();
        let duplicates: HashSet<_> = lists
            .iter()
            .filter_map(|list| (!seen.insert(&list.title)).then_some(&list.title))
            .collect();
        lists
            .iter()
            .map(|list| {
                let mut label = list.title.clone();
                if let Some(key) = list.privacy {
                    label.push_str(" · ");
                    label.push_str(catalog.text(key));
                }
                if duplicates.contains(&list.title) {
                    label.push_str(" · ");
                    label.push_str(&list.id);
                }
                label
            })
            .collect()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum VideoEdit {
    Like,
    Unlike,
    Destinations,
    Add(Destination),
}

#[derive(Debug, Eq, PartialEq)]
pub enum EditResult {
    Updated,
    Choose(Vec<Destination>),
    SignedOut,
    Unconfirmed,
}

fn destinations(answer: &Value) -> Option<Vec<Destination>> {
    let rows = answer
        .pointer("/contents/0/addToPlaylistRenderer/playlists")
        .or_else(|| answer.pointer("/addToPlaylistRenderer/playlists"))
        .or_else(|| answer.get("playlists"))?
        .as_array()?;
    let mut choices = Vec::new();
    let mut known = rows.is_empty();
    let mut seen = std::collections::HashSet::new();
    for row in rows {
        let Some(option) = row.get("playlistAddToOptionRenderer") else {
            continue;
        };
        let Some(id) = option.get("playlistId").and_then(Value::as_str) else {
            continue;
        };
        if !(id == "WL" || id.starts_with("PL") && id.len() > 2)
            || !id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        {
            continue;
        }
        match option["containsSelectedVideos"].as_str() {
            Some("ALL") => {
                known = true;
                continue;
            }
            Some("NONE") => {}
            _ => continue,
        }
        let title = option
            .pointer("/title/simpleText")
            .or_else(|| option.pointer("/title/runs/0/text"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim();
        if !title.is_empty() && seen.insert(id) {
            known = true;
            let privacy = match option["privacy"].as_str() {
                Some("PUBLIC") => Some("youtube_public"),
                Some("UNLISTED") => Some("youtube_unlisted"),
                Some("PRIVATE") => Some("youtube_private"),
                _ => None,
            };
            choices.push(Destination {
                privacy,
                id: id.to_owned(),
                title: title.to_owned(),
            });
        }
    }
    known.then_some(choices)
}

fn rating_confirmed(edit: &VideoEdit, action: &Value) -> bool {
    if action
        .get("updateToggleButtonStateCommand")
        .is_some_and(Value::is_object)
        || action
            .pointer("/addToToastAction/item/notificationTextRenderer/successResponseText")
            .is_some_and(Value::is_object)
    {
        return true;
    }
    // A generic toast can also describe an error. The web client requests
    // English, so only treat the corresponding positive acknowledgement as success.
    let Some(text) = action
        .pointer("/addToToastAction/item/notificationActionRenderer/responseText")
        .or_else(|| {
            action.pointer("/openPopupAction/popup/notificationActionRenderer/responseText")
        })
    else {
        return false;
    };
    let message = text["simpleText"].as_str().map_or_else(
        || {
            text["runs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|run| run["text"].as_str())
                .collect::<String>()
        },
        str::to_owned,
    );
    let message = message.trim().to_ascii_lowercase();
    match edit {
        VideoEdit::Like => message.starts_with("added to liked videos"),
        VideoEdit::Unlike => message.starts_with("removed from liked videos"),
        _ => false,
    }
}

fn outcome(edit: &VideoEdit, answer: &Value) -> EditResult {
    let bad_alert = answer.get("alerts").is_some_and(|alerts| {
        alerts.as_array().is_none_or(|rows| {
            rows.iter().any(|row| {
                let alert = row
                    .get("alertRenderer")
                    .or_else(|| row.get("alertWithButtonRenderer"))
                    .unwrap_or(row);
                !matches!(alert["type"].as_str(), Some("INFO" | "SUCCESS"))
            })
        })
    });
    if answer.get("error").is_some() || bad_alert {
        return EditResult::Unconfirmed;
    }
    match edit {
        VideoEdit::Destinations => {
            destinations(answer).map_or(EditResult::Unconfirmed, EditResult::Choose)
        }
        VideoEdit::Add(_) if answer["status"] == "STATUS_SUCCEEDED" => EditResult::Updated,
        VideoEdit::Like | VideoEdit::Unlike
            if answer["actions"].as_array().is_some_and(|actions| {
                !actions.iter().any(|a| {
                    a.get("signInEndpoint").is_some()
                        || a.pointer("/openPopupAction/popup/confirmDialogRenderer")
                            .is_some()
                }) && actions.iter().any(|a| rating_confirmed(edit, a))
            }) =>
        {
            EditResult::Updated
        }
        _ => EditResult::Unconfirmed,
    }
}

/// One user-selected action. Never retry an ambiguous write.
#[must_use]
pub fn edit_video(netscape: &str, video: &str, edit: &VideoEdit) -> EditResult {
    use serde_json::json;
    if video.len() != 11
        || !video
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    {
        return EditResult::Unconfirmed;
    }
    let (endpoint, body) = match edit {
        VideoEdit::Like => ("like/like", json!({"target":{"videoId":video}})),
        VideoEdit::Unlike => ("like/removelike", json!({"target":{"videoId":video}})),
        VideoEdit::Destinations => ("playlist/get_add_to_playlist", json!({"videoIds":[video]})),
        VideoEdit::Add(list) => (
            "browse/edit_playlist",
            json!({
                "playlistId":list.id, "actions":[{"action":"ACTION_ADD_VIDEO","addedVideoId":video}]
            }),
        ),
    };
    match request(netscape, endpoint, body) {
        Ok(Some(answer)) => outcome(edit, &answer),
        Ok(None) => EditResult::SignedOut,
        Err(_) => EditResult::Unconfirmed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_available_destinations_are_offered() {
        use serde_json::json;
        let option = |id: &str, state: &str| {
            json!({"playlistAddToOptionRenderer":{
                "playlistId":id,"title":{"runs":[{"text":"Road"}]},"containsSelectedVideos":state
            }})
        };
        let answer = json!({"contents":[{"addToPlaylistRenderer":{"playlists":[
            option("WL","ALL"),option("PLabc","NONE"),option("PLother","ALL"),
            option("PLinvalid/path","NONE"),option("LL","NONE"),option("PLmissing","UNKNOWN")
        ]}}]});
        let chosen = Destination {
            title: "Road".into(),
            id: "PLabc".into(),
            privacy: None,
        };
        assert_eq!(
            outcome(&VideoEdit::Destinations, &answer),
            EditResult::Choose(vec![chosen.clone()])
        );
        assert_eq!(
            outcome(
                &VideoEdit::Add(chosen),
                &json!({"status":"STATUS_SUCCEEDED","alerts":[{"alertRenderer":{"type":"INFO"}}]})
            ),
            EditResult::Updated
        );
        assert_eq!(
            destinations(&json!({"playlists":[option("WL","ALL"),option("LL","NONE"),{}]})),
            Some(vec![])
        );
        assert_eq!(destinations(&json!({"playlists":[{}]})), None);
    }

    #[test]
    fn duplicate_names_expose_visibility_and_distinct_destinations() {
        let catalog = apricot_core::TranslationCatalog::new(
            "en",
            [
                ("youtube_private".to_owned(), "Private".to_owned()),
                ("youtube_public".to_owned(), "Public".to_owned()),
            ]
            .into(),
            std::collections::BTreeMap::new(),
        );
        let item = |id: &str, privacy: &str| {
            serde_json::json!({"playlistAddToOptionRenderer":{
                "playlistId":id,"privacy":privacy,"title":{"simpleText":"Road"},"containsSelectedVideos":"NONE"
            }})
        };
        let answer = serde_json::json!({"playlists":[item("PLa","PUBLIC"),item("PLb","PRIVATE"),item("PLb","PRIVATE")]});
        let lists = destinations(&answer).unwrap();
        assert_eq!(
            Destination::labels(&lists, &catalog),
            ["Road · Public · PLa", "Road · Private · PLb"]
        );
    }

    #[test]
    fn ambiguous_responses_do_not_confirm_writes() {
        use serde_json::json;
        for edit in [VideoEdit::Like, VideoEdit::Unlike] {
            for answer in [
                json!({}),
                json!({"actions":[]}),
                json!({"error":{},"actions":[{"updateToggleButtonStateCommand":{}}]}),
            ] {
                assert_eq!(outcome(&edit, &answer), EditResult::Unconfirmed);
            }
            let ack = if edit == VideoEdit::Like {
                "Added to Liked videos"
            } else {
                "Removed from Liked videos"
            };
            let response = |message: &str| json!({"actions":[{"addToToastAction":{"item":{"notificationActionRenderer":{"responseText":{"simpleText":message}}}}}]});
            assert_eq!(outcome(&edit, &response(ack)), EditResult::Updated);
            assert_eq!(
                outcome(&edit, &response("Sign in")),
                EditResult::Unconfirmed
            );
            let mut warned = response(ack);
            warned["alerts"] = json!([{"alertRenderer":{"type":"ERROR"}}]);
            assert_eq!(outcome(&edit, &warned), EditResult::Unconfirmed);
            assert_eq!(edit_video("", "dQw4w9WgXcQ", &edit), EditResult::SignedOut);
            assert_eq!(edit_video("", "invalid", &edit), EditResult::Unconfirmed);
        }
    }

    #[test]
    fn only_youtube_cookies_go_to_youtube() {
        let text = "# Netscape HTTP Cookie File\n\
            .youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tabc\n\
            #HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t0\tSID\tsid\n\
            .google.com\tTRUE\t/\tTRUE\t0\tSAPISID\tother\n\
            broken line\n";
        assert_eq!(youtube_cookies(text), [("SAPISID", "abc"), ("SID", "sid")]);
    }

    #[test]
    fn the_authorization_follows_youtubes_web_format() {
        // sha1("1700000000 abc https://www.youtube.com")
        let expected = Sha1::digest(b"1700000000 abc https://www.youtube.com")
            .iter()
            .fold(String::new(), |mut hex, byte| {
                let _ = write!(hex, "{byte:02x}");
                hex
            });
        assert_eq!(expected.len(), 40);
        assert_eq!(
            sapisid_hash("abc", 1_700_000_000),
            format!("SAPISIDHASH 1700000000_{expected}")
        );
    }

    #[test]
    fn the_account_menu_names_the_account() {
        let answer = serde_json::json!({ "actions": [{ "openPopupAction": { "popup": {
            "multiPageMenuRenderer": { "header": { "activeAccountHeaderRenderer": {
                "accountName": { "simpleText": "Urh" } } } } } } }] });
        assert_eq!(account_name_of(&answer).as_deref(), Some("Urh"));
        assert_eq!(account_name_of(&serde_json::json!({})), None);
    }

    #[test]
    fn cookies_without_a_sign_in_ask_nothing() {
        assert_eq!(account_name("# Netscape HTTP Cookie File\n"), Ok(None));
    }
}
