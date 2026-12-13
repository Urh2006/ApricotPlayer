//! Google Drive transport. Only the application's private state and the
//! backup files it marked (and, with `drive.file`, created itself) are
//! eligible for reads and writes.
use crate::Error;
use reqwest::blocking::{Client, RequestBuilder};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{io::Read, time::Duration};
use zeroize::Zeroizing;
const API: &str = "https://www.googleapis.com";
const MAX: u64 = 64 * 1024 * 1024;
const FOLDER: &str = "application/vnd.google-apps.folder";
const STATE: &str = "apricot-sync-v1.bin";
const MARKER: &str = "appProperties has { key='apricot' and value='backup-v1' }";

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct File {
    pub id: String,
    pub name: String,
    pub created_time: String,
    pub size: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    files: Vec<File>,
    next_page_token: Option<String>,
    incomplete_search: Option<bool>,
}
pub struct Revision {
    pub id: String,
    pub etag: String,
    pub bytes: Vec<u8>,
    /// Newer copies of the state file, deleted because two devices created
    /// one at the same moment; a device that wrote one merges into this.
    pub superseded: Vec<String>,
}
pub trait Repository {
    /// # Errors
    /// Fails when Google Drive cannot be reached, refuses the request or returns unexpected data.
    fn read(&self) -> Result<Option<Revision>, Error>;
    /// # Errors
    /// Fails when Google Drive cannot be reached, refuses the request or returns unexpected data.
    fn publish(&self, revision: Option<&Revision>, data: Vec<u8>) -> Result<String, Error>;
    /// # Errors
    /// Fails when Google Drive cannot be reached, refuses the request or returns unexpected data.
    fn backups(&self) -> Result<Vec<File>, Error>;
    /// # Errors
    /// Fails when Google Drive cannot be reached, refuses the request or returns unexpected data.
    fn save_copy(&self, name: &str, data: Vec<u8>) -> Result<(), Error>;
    /// # Errors
    /// Fails when Google Drive cannot be reached, refuses the request or returns unexpected data.
    fn read_copy(&self, id: &str) -> Result<Vec<u8>, Error>;
    /// # Errors
    /// Fails when Google Drive cannot be reached, refuses the request or returns unexpected data.
    fn trash_copy(&self, id: &str) -> Result<(), Error>;
    /// Deletes the private sync state, so the next sync starts over from
    /// this device. Backups stay.
    /// # Errors
    /// Fails when Google Drive cannot be reached, refuses the request or returns unexpected data.
    fn reset(&self) -> Result<(), Error>;
}
pub struct Drive {
    client: Client,
    token: Zeroizing<String>,
}
fn valid_id(id: &str) -> Result<&str, Error> {
    if id.is_empty()
        || id.len() > 256
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err(Error::Invalid);
    }
    Ok(id)
}
fn network(_: reqwest::Error) -> Error {
    Error::Offline
}
fn metadata(data: &[u8]) -> Result<Value, Error> {
    serde_json::from_slice(data).map_err(|_| Error::Invalid)
}
fn oldest_first(files: &mut [File]) {
    files.sort_by(|a, b| (&a.created_time, &a.id).cmp(&(&b.created_time, &b.id)));
}
fn id_of(bytes: &[u8]) -> Result<String, Error> {
    Ok(valid_id(metadata(bytes)?["id"].as_str().ok_or(Error::Invalid)?)?.to_owned())
}
impl Drive {
    /// # Errors
    /// Fails when Google Drive cannot be reached, refuses the request or returns unexpected data.
    pub fn new(token: Zeroizing<String>) -> Result<Self, Error> {
        let client = Client::builder()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(60))
            .connect_timeout(Duration::from_secs(10))
            .build()
            .map_err(network)?;
        Ok(Self { client, token })
    }
    fn send(&self, request: RequestBuilder) -> Result<Vec<u8>, Error> {
        let response = request
            .bearer_auth(self.token.as_str())
            .send()
            .map_err(network)?;
        match response.status().as_u16() {
            200..=299 => {}
            401 => return Err(Error::Login),
            403 => return Err(Error::Forbidden),
            409 | 412 => return Err(Error::Concurrent),
            _ => return Err(Error::Offline),
        }
        let mut bytes = Vec::new();
        response
            .take(MAX + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| Error::Offline)?;
        if bytes.len() as u64 > MAX {
            return Err(Error::Invalid);
        }
        Ok(bytes)
    }
    fn list(&self, space: &str, filter: &str) -> Result<Vec<File>, Error> {
        let mut files = vec![];
        let mut page = None;
        for _ in 0..100 {
            let mut request = self.client.get(format!("{API}/drive/v3/files")).query(&[
                ("spaces", space),
                ("q", &format!("trashed = false and {filter}")),
                (
                    "fields",
                    "nextPageToken,incompleteSearch,files(id,name,createdTime,size)",
                ),
                ("pageSize", "100"),
            ]);
            if let Some(token) = page {
                request = request.query(&[("pageToken", token)]);
            }
            let result: Page =
                serde_json::from_slice(&self.send(request)?).map_err(|_| Error::Invalid)?;
            if result.incomplete_search == Some(true) {
                return Err(Error::Offline);
            }
            for item in result.files {
                valid_id(&item.id)?;
                files.push(item);
            }
            page = result.next_page_token;
            if page.is_none() {
                return Ok(files);
            }
        }
        Err(Error::Invalid)
    }
    /// Every copy of the state file, oldest first. Two devices that
    /// connect at the same moment can each create one; the oldest counts.
    fn states(&self) -> Result<Vec<File>, Error> {
        let mut matches = self.list("appDataFolder", &format!("name = '{STATE}'"))?;
        oldest_first(&mut matches);
        Ok(matches)
    }
    fn state(&self) -> Result<Option<File>, Error> {
        Ok(self.states()?.into_iter().next())
    }
    fn folder(&self, create: bool) -> Result<Option<String>, Error> {
        let mut dirs = self.list("drive", &format!("mimeType = '{FOLDER}' and {MARKER}"))?;
        oldest_first(&mut dirs);
        if let Some(dir) = dirs.into_iter().next() {
            return Ok(Some(dir.id));
        }
        if !create {
            return Ok(None);
        }
        let body = json!({"name":"ApricotPlayer Backups","mimeType":FOLDER,"appProperties":{"apricot":"backup-v1"}});
        id_of(
            &self.send(
                self.client
                    .post(format!("{API}/drive/v3/files"))
                    .json(&body),
            )?,
        )
        .map(Some)
    }
    fn create(&self, name: &str, parent: &str, bytes: &[u8]) -> Result<String, Error> {
        if bytes.len() as u64 > MAX {
            return Err(Error::Invalid);
        }
        let mut meta =
            json!({"name":name,"parents":[parent],"mimeType":"application/octet-stream"});
        if parent != "appDataFolder" {
            meta["appProperties"] = json!({"apricot":"backup-v1"});
        }
        let boundary = format!("apricot{:032x}", rand::random::<u128>());
        let mut body=format!("--{boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n{meta}\r\n--{boundary}\r\nContent-Type: application/octet-stream\r\n\r\n").into_bytes();
        body.extend_from_slice(bytes);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        id_of(
            &self.send(
                self.client
                    .post(format!("{API}/upload/drive/v3/files?uploadType=multipart"))
                    .header(
                        "Content-Type",
                        format!("multipart/related; boundary={boundary}"),
                    )
                    .body(body),
            )?,
        )
    }
    fn download(&self, id: &str) -> Result<Vec<u8>, Error> {
        self.send(
            self.client
                .get(format!("{API}/drive/v3/files/{}?alt=media", valid_id(id)?)),
        )
    }
    fn delete(&self, id: &str) -> Result<(), Error> {
        self.send(
            self.client
                .delete(format!("{API}/drive/v3/files/{}", valid_id(id)?)),
        )
        .map(|_| ())
    }
    fn etag(&self, id: &str) -> Result<String, Error> {
        let info = metadata(&self.send(self.client.get(format!(
            "{API}/drive/v2/files/{}?fields=etag",
            valid_id(id)?
        )))?)?;
        let tag = info["etag"]
            .as_str()
            .filter(|v| v.starts_with('"') && v.ends_with('"') && v.len() > 2)
            .ok_or(Error::Invalid)?;
        Ok(tag.to_owned())
    }
}

impl Repository for Drive {
    fn read(&self) -> Result<Option<Revision>, Error> {
        let mut states = self.states()?.into_iter();
        let Some(file) = states.next() else {
            return Ok(None);
        };
        let superseded = states
            .filter(|newer| self.delete(&newer.id).is_ok())
            .map(|newer| newer.id)
            .collect();
        let id = file.id;
        let etag = self.etag(&id)?;
        let bytes = self.download(&id)?;
        if etag != self.etag(&id)? {
            return Err(Error::Concurrent);
        }
        Ok(Some(Revision {
            id,
            etag,
            bytes,
            superseded,
        }))
    }
    fn publish(&self, revision: Option<&Revision>, data: Vec<u8>) -> Result<String, Error> {
        if data.len() as u64 > MAX {
            return Err(Error::Invalid);
        }
        if let Some(old) = revision {
            let id = valid_id(&old.id)?;
            let response = self.send(
                self.client
                    .put(format!(
                        "{API}/upload/drive/v2/files/{id}?uploadType=media&fields=id"
                    ))
                    .header("If-Match", &old.etag)
                    .header("Content-Type", "application/octet-stream")
                    .body(data),
            )?;
            if id_of(&response)? != id {
                return Err(Error::Concurrent);
            }
            return Ok(id.to_string());
        }
        if self.state()?.is_some() {
            return Err(Error::Concurrent);
        }
        let id = self.create(STATE, "appDataFolder", &data)?;
        if self.state()?.is_some_and(|file| file.id != id) {
            // Another device created it first: drop this copy and merge
            // with that one on the next try.
            let _ = self.delete(&id);
            return Err(Error::Concurrent);
        }
        Ok(id)
    }
    fn backups(&self) -> Result<Vec<File>, Error> {
        // Every backup this app wrote, also in a second folder that a race
        // created; the app only sees files it created itself.
        let mut files = self.list(
            "drive",
            &format!("{MARKER} and mimeType = 'application/octet-stream'"),
        )?;
        files.sort_by(|a, b| b.created_time.cmp(&a.created_time));
        Ok(files)
    }
    fn save_copy(&self, name: &str, data: Vec<u8>) -> Result<(), Error> {
        let parent = self.folder(true)?.ok_or(Error::Invalid)?;
        self.create(name, &parent, &data).map(|_| ())
    }
    fn read_copy(&self, id: &str) -> Result<Vec<u8>, Error> {
        if !self.backups()?.iter().any(|f| f.id == id) {
            return Err(Error::Invalid);
        }
        self.download(id)
    }
    fn reset(&self) -> Result<(), Error> {
        for file in self.states()? {
            self.delete(&file.id)?;
        }
        Ok(())
    }
    fn trash_copy(&self, id: &str) -> Result<(), Error> {
        if !self
            .backups()?
            .iter()
            .any(|f| f.id == id && f.name.starts_with("automatic-"))
        {
            return Err(Error::Invalid);
        }
        self.send(
            self.client
                .patch(format!("{API}/drive/v3/files/{}", valid_id(id)?))
                .json(&json!({"trashed":true})),
        )
        .map(|_| ())
    }
}
