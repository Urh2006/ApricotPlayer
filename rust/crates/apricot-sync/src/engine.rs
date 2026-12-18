//! Single worker synchronization. The caller commits staged changes on the
//! application thread only if the underlying profile is still current.
use crate::{
    Error,
    drive::{Drive, Repository},
    merge::{self, Conflict, Snapshot},
    oauth,
    policy::{Backup, Category, Initial, Preferences},
    profile::{Changes, Mappings, Profile},
    vault::{Header, Vault},
};
use apricot_platform::audiovault_credentials::{forget_protected, protect_data, unprotect_data};
use apricot_storage::write_bytes_atomic;
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};
use zeroize::Zeroizing;

const STATE: &str = "drive-sync-v1.json";
const PURPOSE: &[u8] = b"ApricotPlayer Google Drive v1";
const SYNC: &str = "sync";
const BACKUP: &str = "backup";

/// # Errors
/// Fails when the local profile, the credential store or Google Drive cannot complete the step.
pub fn protect(text: &str) -> Result<String, Error> {
    protect_data(text.as_bytes(), PURPOSE, "ApricotPlayer Drive").map_err(|_| Error::Local)
}
fn secret(text: &str) -> Result<Zeroizing<String>, Error> {
    unprotect_data(text, PURPOSE)
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .map(Zeroizing::new)
        .ok_or(Error::Locked)
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Device {
    pub name: String,
    pub system: String,
    pub version: String,
    pub last: DateTime<Utc>,
    pub since: DateTime<Utc>,
    pub categories: BTreeSet<Category>,
    pub approved: bool,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cloud {
    data: Snapshot,
    devices: BTreeMap<String, Device>,
    revoked: BTreeSet<String>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    version: u8,
    header: Option<Header>,
    data: String,
}
fn encode(vault: Option<&Vault>, role: &str, cloud: &Cloud) -> Result<Vec<u8>, Error> {
    let bytes = serde_json::to_vec(cloud)?;
    let data = if let Some(v) = vault {
        v.encrypt(role, &bytes)?
    } else {
        bytes
    };
    Ok(serde_json::to_vec(&Envelope {
        version: 1,
        header: vault.map(|v| v.header().clone()),
        data: B64.encode(data),
    })?)
}
fn decode(
    bytes: &[u8],
    role: &str,
    password: &str,
    recovery: bool,
    expected_encryption: Option<bool>,
) -> Result<(Cloud, Option<Vault>), Error> {
    let envelope: Envelope = serde_json::from_slice(bytes)?;
    if envelope.version != 1 {
        return Err(Error::Invalid);
    }
    if expected_encryption.is_some_and(|expected| envelope.header.is_some() != expected) {
        return Err(Error::Locked);
    }
    let data = B64.decode(envelope.data).map_err(|_| Error::Invalid)?;
    if let Some(header) = envelope.header {
        let v = if recovery {
            header.recover(password)?
        } else {
            header.unlock(password)?
        };
        let cloud = serde_json::from_slice(&v.decrypt(role, &data)?)?;
        Ok((cloud, Some(v)))
    } else {
        Ok((serde_json::from_slice(&data)?, None))
    }
}
/// A backup may predate a key change or the encryption setting: it opens
/// with the current data key, the current password, or the password or
/// recovery key that was in use when it was made. An unencrypted backup is
/// restored into encrypted sync only once the user confirmed it.
fn decode_backup(
    bytes: &[u8],
    current: Option<&Vault>,
    key: &BackupKey,
    password: &str,
    recovery: bool,
) -> Result<Cloud, Error> {
    let envelope: Envelope = serde_json::from_slice(bytes)?;
    if envelope.version != 1 {
        return Err(Error::Invalid);
    }
    let data = B64.decode(envelope.data).map_err(|_| Error::Invalid)?;
    let Some(header) = envelope.header else {
        if current.is_some() && !matches!(key, BackupKey::Unencrypted) {
            return Err(Error::Unencrypted);
        }
        return Ok(serde_json::from_slice(&data)?);
    };
    if let Some(plain) =
        current.and_then(|v| v.with_header(header.clone()).decrypt(BACKUP, &data).ok())
    {
        return Ok(serde_json::from_slice(&plain)?);
    }
    let mut tries: Vec<(&str, bool)> = vec![];
    if let BackupKey::Earlier(secret) = key {
        tries.extend([(secret.trim(), true), (secret.as_str(), false)]);
    }
    if !password.is_empty() {
        tries.push((password, recovery));
    }
    let vault = tries
        .into_iter()
        .find_map(|(secret, as_recovery)| {
            if as_recovery {
                header.recover(secret).ok()
            } else {
                header.unlock(secret).ok()
            }
        })
        .ok_or(Error::BackupLocked)?;
    // The key opened the header: a failure now means a damaged backup.
    let plain = vault.decrypt(BACKUP, &data).map_err(|_| Error::Invalid)?;
    Ok(serde_json::from_slice(&plain)?)
}

#[derive(Clone, Serialize, Deserialize)]
pub struct State {
    pub prefs: Preferences,
    pub maps: Mappings,
    pub device: String,
    pub name: String,
    pub token: String,
    pub password: String,
    pub recovery: bool,
    pub code: Option<String>,
    pub first: Initial,
    pub remote_id: Option<String>,
    pub devices: BTreeMap<String, Device>,
    pub last: Option<DateTime<Utc>>,
    pub copied: Option<DateTime<Utc>>,
    pub backups: Vec<Backup>,
    pub history: Vec<(DateTime<Utc>, String)>,
    pub conflicts: Vec<Conflict>,
    base: Snapshot,
}
impl Default for State {
    fn default() -> Self {
        Self {
            prefs: Preferences::default(),
            maps: Mappings::default(),
            device: format!("{:032x}", rand::random::<u128>()),
            name: std::env::consts::OS.into(),
            token: String::new(),
            password: String::new(),
            recovery: false,
            code: None,
            first: Initial::Merge,
            remote_id: None,
            devices: BTreeMap::new(),
            last: None,
            copied: None,
            backups: vec![],
            history: vec![],
            conflicts: vec![],
            base: Snapshot::new(),
        }
    }
}
impl State {
    /// # Errors
    /// Fails when the local profile, the credential store or Google Drive cannot complete the step.
    pub fn load(root: &Path) -> Result<Self, Error> {
        match fs::read(root.join(STATE)) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(_) => Err(Error::Local),
        }
    }
    pub fn exists(root: &Path) -> bool {
        root.join(STATE).is_file()
    }
    /// # Errors
    /// Fails when the local profile, the credential store or Google Drive cannot complete the step.
    pub fn save(&self, root: &Path) -> Result<(), Error> {
        write_bytes_atomic(&root.join(STATE), &serde_json::to_vec(self)?).map_err(|_| Error::Local)
    }
    /// # Errors
    /// Fails when the local profile, the credential store or Google Drive cannot complete the step.
    pub fn disconnect(&self, root: &Path) -> Result<(), Error> {
        if Self::exists(root) {
            fs::remove_file(root.join(STATE))?;
        }
        for value in [&self.token, &self.password]
            .into_iter()
            .chain(self.code.iter())
        {
            forget_protected(value);
        }
        Ok(())
    }
    /// Removes from the credential store the secrets `self` had and `next`
    /// no longer uses (a refreshed sign-in, a new password or recovery key).
    pub fn forget_replaced(&self, next: &Self) {
        for (before, after) in [(&self.token, &next.token), (&self.password, &next.password)] {
            if !before.is_empty() && before != after {
                forget_protected(before);
            }
        }
        if let Some(code) = &self.code
            && next.code.as_ref() != Some(code)
        {
            forget_protected(code);
        }
    }
    /// # Errors
    /// Fails when the local profile, the credential store or Google Drive cannot complete the step.
    pub fn recovery_code(&self) -> Result<Zeroizing<String>, Error> {
        secret(self.code.as_deref().ok_or(Error::Locked)?)
    }
    /// Adds an entry; a repeat of the newest one only updates its time.
    pub fn log(&mut self, key: &str) {
        if let Some((time, newest)) = self.history.first_mut()
            && newest == key
        {
            *time = Utc::now();
            return;
        }
        self.history.insert(0, (Utc::now(), key.to_string()));
        self.history.truncate(50);
    }
    /// # Errors
    /// Fails when the local profile, the credential store or Google Drive cannot complete the step.
    pub fn run(mut self, root: &Path, job: &Job) -> Result<Outcome, Error> {
        let tokens = if let Job::Connect { message, cancel } = job {
            let login = oauth::Login::start()?;
            apricot_platform::shell::open_sign_in(login.url().as_str())
                .map_err(|_| Error::Login)?;
            login.finish(cancel, message)?
        } else {
            oauth::refresh(&secret(&self.token)?)?
        };
        self.token = protect(&tokens.refresh)?;
        let drive = Drive::new(tokens.access)?;
        let password = if self.prefs.encrypt {
            secret(&self.password)?
        } else {
            Zeroizing::new(String::new())
        };
        self.execute(root, &drive, job, &password)
    }
    #[allow(clippy::too_many_lines)] // One linear transaction per job.
    fn execute(
        mut self,
        root: &Path,
        drive: &dyn Repository,
        job: &Job,
        password: &str,
    ) -> Result<Outcome, Error> {
        let now = Utc::now();
        let rollback = Rollback::of(&self);
        if matches!(job, Job::List) {
            self.backups = list(drive)?;
            return Ok(Outcome::unchanged(self, "drive_list_ready"));
        }
        if matches!(job, Job::Reset) {
            // The password and the recovery key may be lost: nothing is
            // decrypted. The next sync publishes this device's data anew.
            drive.reset()?;
            self.remote_id = None;
            self.recovery = false;
            self.code = None;
            self.first = Initial::Merge;
            self.last = None;
            self.base = Snapshot::new();
            self.devices.clear();
            self.conflicts.clear();
            return Ok(Outcome::unchanged(self, "drive_reset"));
        }
        let revision = drive.read()?;
        if let Some(id) = &self.remote_id
            && revision
                .as_ref()
                .is_none_or(|r| &r.id != id && !r.superseded.contains(id))
        {
            return Err(Error::Replaced);
        }
        // Only the explicit, confirmed "Turn encryption off" command may
        // accept a peer's change to plaintext on an already linked device.
        let confirmed_off = self.prefs.encrypt
            && self.remote_id.is_some()
            && matches!(job, Job::Rekey { remove: None, new_password } if new_password.is_empty());
        let (mut cloud, mut vault) = if let Some(old) = &revision {
            decode(
                &old.bytes,
                SYNC,
                password,
                self.recovery,
                (!confirmed_off).then_some(self.prefs.encrypt),
            )?
        } else {
            if self.remote_id.is_some() {
                return Err(Error::Replaced);
            }
            if self.recovery {
                return Err(Error::Replaced);
            }
            let vault = self.new_vault(password)?;
            (Cloud::default(), vault)
        };
        // A recovery key kept from before another device made a new key no
        // longer opens anything: never show it again.
        // The credential store forgets it once this state is taken.
        if let (Some(code), Some(v)) = (&self.code, &vault)
            && !secret(code).is_ok_and(|code| v.header().recover(&code).is_ok())
        {
            self.code = None;
        }
        let existing = cloud.devices.get(&self.device);
        if cloud.revoked.contains(&self.device) {
            return Err(Error::Untrusted);
        }
        let trusted = revision.is_none()
            || existing.is_some_and(|d| d.approved)
            || (vault.is_some() && self.recovery);
        let mut dirty = existing.is_none_or(|d| {
            d.name != self.name
                || d.categories != self.prefs.enabled
                || d.approved != trusted
                || now - d.last >= chrono::Duration::hours(1)
        });
        let since = existing.map_or(now, |d| d.since);
        cloud.devices.insert(
            self.device.clone(),
            Device {
                name: self.name.clone(),
                system: std::env::consts::OS.into(),
                version: env!("CARGO_PKG_VERSION").into(),
                last: now,
                since,
                categories: self.prefs.enabled.clone(),
                approved: trusted,
            },
        );
        self.devices.clone_from(&cloud.devices);
        if !trusted {
            if dirty {
                self.remote_id =
                    Some(drive.publish(revision.as_ref(), encode(vault.as_ref(), SYNC, &cloud)?)?);
            }
            return Ok(Outcome::unchanged(self, "drive_pending"));
        }
        let enabled = match &job {
            Job::Restore(_, categories, _) => categories.clone(),
            _ => self.prefs.enabled.clone(),
        };
        let profile = Profile::load(
            root,
            &enabled,
            &self.base,
            &self.device,
            now.timestamp_millis(),
            &self.maps,
        )?;
        let local = Cloud {
            data: profile.snapshot.clone(),
            ..Cloud::default()
        };
        if self.last.is_none() || matches!(job, Job::Restore(..)) {
            let bytes = encode(vault.as_ref(), BACKUP, &local)?;
            write_bytes_atomic(
                &root.join(if self.last.is_none() {
                    "drive-before-first.apricot"
                } else {
                    "drive-before-restore.apricot"
                }),
                &bytes,
            )
            .map_err(|_| Error::Local)?;
        }
        if let Job::Restore(id, selected, key) = &job {
            let backup = decode_backup(
                &drive.read_copy(id)?,
                vault.as_ref(),
                key,
                password,
                self.recovery,
            )?;
            let restore = backup
                .data
                .into_iter()
                .filter(|(k, _)| selected.contains(k))
                .collect::<Snapshot>();
            if restore.is_empty() {
                return Err(Error::Invalid);
            }
            let changes = profile.prepare(&restore, &self.maps)?;
            changes.validate(root)?;
            let rollback = Some(Rollback::of(&self));
            return Ok(Outcome {
                state: self,
                changes,
                message: "drive_restored",
                rollback,
            });
        }
        if matches!(job, Job::Backup) {
            save_copy(drive, &local, vault.as_ref(), &self.name, true)?;
            self.backups = list(drive)?;
            return Ok(Outcome::unchanged(self, "drive_backed_up"));
        }
        match &job {
            Job::Approve(id) => {
                cloud.devices.get_mut(id).ok_or(Error::Changed)?.approved = true;
                dirty = true;
            }
            Job::Rekey {
                remove,
                new_password,
            } => {
                if let Some(id) = remove {
                    if id == &self.device || cloud.devices.remove(id).is_none() {
                        return Err(Error::Changed);
                    }
                    cloud.revoked.insert(id.clone());
                }
                let encrypt = !new_password.is_empty();
                // Every change makes a new data key and recovery key, so a
                // leaked old password or a removed device opens nothing new.
                // Earlier backups open with the password of then.
                self.prefs.encrypt = encrypt;
                self.password = if encrypt {
                    protect(new_password)?
                } else {
                    String::new()
                };
                self.recovery = false;
                self.code = None;
                vault = self.new_vault(new_password)?;
                dirty = true;
            }
            Job::Resolve(index, decision) => {
                let conflict = self.conflicts.get(*index).ok_or(Error::Changed)?;
                let key = &conflict.key;
                let cat = conflict.category;
                let items = cloud.data.get_mut(&cat).ok_or(Error::Changed)?;
                let local = profile
                    .snapshot
                    .get(&cat)
                    .and_then(|v| v.get(key))
                    .ok_or(Error::Changed)?;
                if items.get(key) != Some(&conflict.remote) || local.value != conflict.local.value {
                    return Err(Error::Changed);
                }
                match decision {
                    Decision::Local => {
                        items.insert(key.clone(), local.clone());
                        dirty = true;
                    }
                    Decision::Both => {
                        if cat != Category::Playlists {
                            return Err(Error::Invalid);
                        }
                        let mut copy = local.clone();
                        let v = copy.value.as_mut().ok_or(Error::Invalid)?;
                        let title = format!(
                            "{} ({})",
                            v["title"].as_str().ok_or(Error::Invalid)?,
                            self.name
                        );
                        v["title"] = title.clone().into();
                        let id = crate::profile::playlist_id(&title);
                        if items.contains_key(&id) || profile.snapshot[&cat].contains_key(&id) {
                            return Err(Error::Changed);
                        }
                        items.insert(id, copy);
                        dirty = true;
                    }
                    Decision::Remote => {}
                }
                self.base
                    .entry(cat)
                    .or_default()
                    .insert(key.clone(), local.clone());
            }
            _ => {}
        }
        let result = merge::reconcile(
            &self.base,
            &profile.snapshot,
            &cloud.data,
            &enabled,
            self.first,
            self.prefs.strategy,
        );
        let changes = profile.prepare(&result.local, &self.maps)?;
        changes.validate(root)?;
        changes.verify(root)?;
        if self.first == Initial::ReplaceRemote && self.last.is_none() && revision.is_some() {
            save_copy(drive, &cloud, vault.as_ref(), &self.name, true)?;
        }
        if dirty || result.remote != cloud.data {
            cloud.data = result.remote;
            self.remote_id =
                Some(drive.publish(revision.as_ref(), encode(vault.as_ref(), SYNC, &cloud)?)?);
        } else if let Some(r) = revision {
            self.remote_id = Some(r.id);
        }
        self.devices = cloud.devices;
        self.first = Initial::Merge;
        self.conflicts = result.conflicts;
        let mut next = result.local;
        for conflict in &self.conflicts {
            if let Some(collection) = next.get_mut(&conflict.category) {
                if let Some(previous) = self
                    .base
                    .get(&conflict.category)
                    .and_then(|c| c.get(&conflict.key))
                {
                    collection.insert(conflict.key.clone(), previous.clone());
                } else {
                    collection.remove(&conflict.key);
                }
            }
        }
        self.base.extend(next);
        self.last = Some(now);
        let mut message = if self.conflicts.is_empty() {
            "drive_done"
        } else {
            "drive_conflicts"
        };
        if self
            .copied
            .is_none_or(|date| date.date_naive() != now.date_naive())
        {
            if self.automatic(drive, vault.as_ref(), now).is_err() {
                message = "drive_copy_failed";
            } else {
                self.copied = Some(now);
            }
        }
        Ok(Outcome {
            state: self,
            changes,
            message,
            rollback: Some(rollback),
        })
    }
    fn new_vault(&mut self, password: &str) -> Result<Option<Vault>, Error> {
        if !self.prefs.encrypt {
            return Ok(None);
        }
        let (vault, code) = Vault::create(password)?;
        self.code = Some(protect(&code)?);
        Ok(Some(vault))
    }
    fn automatic(
        &mut self,
        drive: &dyn Repository,
        vault: Option<&Vault>,
        now: DateTime<Utc>,
    ) -> Result<(), Error> {
        let cloud = Cloud {
            data: self
                .base
                .iter()
                .filter(|(k, _)| self.prefs.enabled.contains(k))
                .map(|(k, v)| (*k, v.clone()))
                .collect(),
            ..Cloud::default()
        };
        save_copy(drive, &cloud, vault, &self.name, false)?;
        self.backups = list(drive)?;
        let keep = self.prefs.retention.keep(now, &self.backups);
        for file in &self.backups {
            if !file.manual && !keep.contains(&file.id) {
                drive.trash_copy(&file.id)?;
            }
        }
        self.backups.retain(|b| keep.contains(&b.id));
        Ok(())
    }
}

fn save_copy(
    drive: &dyn Repository,
    cloud: &Cloud,
    vault: Option<&Vault>,
    device: &str,
    manual: bool,
) -> Result<(), Error> {
    let label = if manual { "manual" } else { "automatic" };
    let name = device
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == ' ')
        .take(48)
        .collect::<String>();
    let filename = format!(
        "{label}-{}-{}-{name}.apricot",
        Utc::now().format("%Y%m%dT%H%M%SZ"),
        env!("CARGO_PKG_VERSION")
    );
    drive.save_copy(&filename, encode(vault, BACKUP, cloud)?)
}

fn list(drive: &dyn Repository) -> Result<Vec<Backup>, Error> {
    drive
        .backups()?
        .into_iter()
        .map(|f| {
            let mut pieces = f.name.trim_end_matches(".apricot").splitn(4, '-');
            let manual = pieces.next() != Some("automatic");
            let _ = pieces.next();
            let version = pieces.next().unwrap_or_default().into();
            let device = pieces.next().unwrap_or_default().into();
            Ok(Backup {
                id: f.id,
                manual,
                version,
                device,
                created: f.created_time.parse().map_err(|_| Error::Invalid)?,
                bytes: f.size.and_then(|s| s.parse().ok()).unwrap_or_default(),
            })
        })
        .collect()
}
pub enum Decision {
    Local,
    Remote,
    Both,
}
/// How a backup opens.
pub enum BackupKey {
    /// With the current key or password.
    Current,
    /// Also with the password or recovery key in use when it was made.
    Earlier(Zeroizing<String>),
    /// Unencrypted, and the user confirmed restoring it anyway.
    Unencrypted,
}
pub enum Job {
    Connect {
        message: String,
        cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    },
    Sync,
    Backup,
    List,
    /// A backup, the categories to restore and how to open the backup.
    Restore(String, BTreeSet<Category>, BackupKey),
    Approve(String),
    Rekey {
        remove: Option<String>,
        new_password: Zeroizing<String>,
    },
    Resolve(usize, Decision),
    /// Delete the synced data in Google Drive and start over from this device.
    Reset,
}
pub struct Outcome {
    pub state: State,
    pub changes: Changes,
    pub message: &'static str,
    /// What the profile files matched before this job, for when they
    /// cannot be written after Google Drive already has the result.
    rollback: Option<Rollback>,
}
struct Rollback {
    base: Snapshot,
    first: Initial,
    last: Option<DateTime<Utc>>,
    conflicts: Vec<Conflict>,
}
impl Rollback {
    fn of(state: &State) -> Self {
        Self {
            base: state.base.clone(),
            first: state.first,
            last: state.last,
            conflicts: state.conflicts.clone(),
        }
    }
}
/// A result that could not be written. `state` still holds what Google
/// Drive and the credential store already have (a new password, recovery
/// key or device list), with the profile baseline of before the job, so the
/// next sync merges the files again.
pub struct Failed {
    pub error: Error,
    pub state: Option<Box<State>>,
}
impl std::fmt::Debug for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.error.fmt(f)
    }
}
impl From<Failed> for Error {
    fn from(failed: Failed) -> Self {
        failed.error
    }
}
impl Outcome {
    fn unchanged(state: State, message: &'static str) -> Self {
        Self {
            state,
            changes: Changes::default(),
            message,
            rollback: None,
        }
    }
    /// # Errors
    /// Fails when the profile files changed meanwhile or cannot be written;
    /// [`Failed::state`] then replaces the old state. It is `None` only for
    /// a job that writes no profile file, which cannot fail this way.
    pub fn commit(self, root: &Path) -> Result<State, Failed> {
        let mut state = self.state;
        if let Err(error) = self.changes.apply(root) {
            let Some(rollback) = self.rollback else {
                return Err(Failed { error, state: None });
            };
            state.base = rollback.base;
            state.first = rollback.first;
            state.last = rollback.last;
            state.conflicts = rollback.conflicts;
            state.log(&error.to_string());
            // Even unsaved, the state in memory keeps what Google Drive has.
            let _ = state.save(root);
            return Err(Failed {
                error,
                state: Some(Box::new(state)),
            });
        }
        state.log(self.message);
        if let Err(error) = state.save(root) {
            return Err(Failed {
                error,
                state: Some(Box::new(state)),
            });
        }
        Ok(state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drive::{File, Revision};
    use serde_json::json;
    use std::cell::RefCell;

    /// Google Drive in memory: one versioned state file and the backups.
    #[derive(Default)]
    struct Fake {
        /// File id (new after a reset), version and content.
        state: RefCell<Option<(String, u32, Vec<u8>)>>,
        created: std::cell::Cell<u32>,
        copies: RefCell<Vec<(File, Vec<u8>)>>,
        /// Newer duplicate state files that `read` reports beside the kept one.
        superseded: RefCell<Vec<String>>,
    }

    impl Repository for Fake {
        fn read(&self) -> Result<Option<Revision>, Error> {
            Ok(self
                .state
                .borrow()
                .as_ref()
                .map(|(id, tag, bytes)| Revision {
                    id: id.clone(),
                    etag: tag.to_string(),
                    bytes: bytes.clone(),
                    superseded: self.superseded.borrow().clone(),
                }))
        }
        fn publish(&self, revision: Option<&Revision>, data: Vec<u8>) -> Result<String, Error> {
            let mut state = self.state.borrow_mut();
            match (state.as_mut(), revision) {
                (Some((id, tag, bytes)), Some(old)) if old.etag == tag.to_string() => {
                    *tag += 1;
                    *bytes = data;
                    Ok(id.clone())
                }
                (None, None) => {
                    self.created.set(self.created.get() + 1);
                    let id = format!("state{}", self.created.get());
                    *state = Some((id.clone(), 1, data));
                    Ok(id)
                }
                _ => Err(Error::Concurrent),
            }
        }
        fn backups(&self) -> Result<Vec<File>, Error> {
            Ok(self
                .copies
                .borrow()
                .iter()
                .map(|(file, _)| file.clone())
                .collect())
        }
        fn save_copy(&self, name: &str, data: Vec<u8>) -> Result<(), Error> {
            let mut copies = self.copies.borrow_mut();
            let id = format!("copy{}", copies.len());
            copies.push((
                File {
                    id,
                    name: name.into(),
                    created_time: Utc::now().to_rfc3339(),
                    size: Some(data.len().to_string()),
                },
                data,
            ));
            Ok(())
        }
        fn read_copy(&self, id: &str) -> Result<Vec<u8>, Error> {
            self.copies
                .borrow()
                .iter()
                .find(|(file, _)| file.id == id)
                .map(|(_, data)| data.clone())
                .ok_or(Error::Invalid)
        }
        fn trash_copy(&self, id: &str) -> Result<(), Error> {
            self.copies.borrow_mut().retain(|(file, _)| file.id != id);
            Ok(())
        }
        fn reset(&self) -> Result<(), Error> {
            *self.state.borrow_mut() = None;
            Ok(())
        }
    }

    fn write_favorites(root: &Path, names: &[&str]) {
        let items: Vec<_> = names
            .iter()
            .map(|name| {
                json!({"kind": "youtube", "title": name,
                       "url": format!("https://www.youtube.com/watch?v={name}")})
            })
            .collect();
        fs::write(
            root.join("favorites.json"),
            serde_json::to_vec(&items).unwrap(),
        )
        .unwrap();
    }

    fn favorites(root: &Path) -> BTreeSet<String> {
        let items: Vec<serde_json::Value> =
            serde_json::from_slice(&fs::read(root.join("favorites.json")).unwrap()).unwrap();
        items
            .iter()
            .map(|item| item["title"].as_str().unwrap().to_owned())
            .collect()
    }

    fn device(name: &str) -> State {
        let mut state = State {
            name: name.into(),
            ..State::default()
        };
        state.prefs.encrypt = false;
        state.prefs.enabled = BTreeSet::from([Category::Favorites]);
        state
    }

    fn run(state: State, root: &Path, drive: &Fake, job: &Job) -> (State, &'static str) {
        let outcome = state.execute(root, drive, job, "").unwrap();
        let message = outcome.message;
        (outcome.commit(root).unwrap(), message)
    }

    #[test]
    fn a_new_device_waits_for_approval_then_merges_and_deletions_propagate() {
        let (a_root, b_root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (a_root, b_root) = (a_root.path(), b_root.path());
        let drive = Fake::default();
        write_favorites(a_root, &["a", "b"]);
        write_favorites(b_root, &["b", "c"]);
        let (a, message) = run(device("Windows"), a_root, &drive, &Job::Sync);
        assert_eq!(message, "drive_done");
        assert!(a_root.join("drive-before-first.apricot").is_file());

        let (b, message) = run(device("Mac"), b_root, &drive, &Job::Sync);
        assert_eq!(message, "drive_pending");
        assert_eq!(favorites(b_root), BTreeSet::from(["b".into(), "c".into()]));
        assert!(!b.devices[&b.device].approved);

        let (a, _) = run(a, a_root, &drive, &Job::Approve(b.device.clone()));
        let (b, message) = run(b, b_root, &drive, &Job::Sync);
        assert_eq!(message, "drive_done");
        let all = BTreeSet::from(["a".into(), "b".into(), "c".into()]);
        assert_eq!(favorites(b_root), all);
        let (a, _) = run(a, a_root, &drive, &Job::Sync);
        assert_eq!(favorites(a_root), all);

        write_favorites(a_root, &["a", "b"]);
        let (_, _) = run(a, a_root, &drive, &Job::Sync);
        let (_, _) = run(b, b_root, &drive, &Job::Sync);
        assert_eq!(favorites(b_root), BTreeSet::from(["a".into(), "b".into()]));
    }

    #[test]
    fn first_sync_merges_overlapping_histories_and_converges_on_both_devices() {
        let drive = Fake::default();
        let connect = |name, newer_parity: i32| {
            let root = tempfile::tempdir().unwrap();
            let mut state = device(name);
            state.prefs.enabled = BTreeSet::from([Category::History]);
            let rows: Vec<_> = (0..97)
                .map(|i| {
                    json!({
                        "kind":"youtube", "title":format!("track {i}"),
                        "url":format!("https://www.youtube.com/watch?v={i}"),
                        "timestamp": if i % 2 == newer_parity { 200+i } else { 100+i },
                        "action":"played"
                    })
                })
                .collect();
            fs::write(
                root.path().join("history.json"),
                serde_json::to_vec(&rows).unwrap(),
            )
            .unwrap();
            let (state, _) = run(state, root.path(), &drive, &Job::Sync);
            (root, state)
        };
        let (windows, a) = connect("Windows", 0);
        let (mac, b) = connect("Mac", 1);
        let (a, _) = run(a, windows.path(), &drive, &Job::Approve(b.device.clone()));
        let (b, _) = run(b, mac.path(), &drive, &Job::Sync);
        let (a, _) = run(a, windows.path(), &drive, &Job::Sync);
        assert!(a.conflicts.is_empty() && b.conflicts.is_empty());
        for root in [mac, windows] {
            let rows: Vec<serde_json::Value> =
                serde_json::from_slice(&fs::read(root.path().join("history.json")).unwrap())
                    .unwrap();
            assert_eq!(rows.len(), 97);
            assert!(
                rows.iter()
                    .zip((200..297).rev())
                    .all(|(row, time)| row["timestamp"] == time)
            );
        }
    }

    #[test]
    fn a_device_on_a_duplicate_state_file_joins_the_oldest_copy() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let drive = Fake::default();
        write_favorites(root, &["a"]);
        let (state, _) = run(device("Windows"), root, &drive, &Job::Sync);
        assert_eq!(state.remote_id.as_deref(), Some("state1"));
        // Two devices created the state at once: Google Drive keeps the oldest
        // file and this device's copy is the newer duplicate.
        drive.state.borrow_mut().as_mut().unwrap().0 = "oldest".into();
        drive.superseded.borrow_mut().push("state1".into());
        let (state, message) = run(state, root, &drive, &Job::Sync);
        assert_eq!(message, "drive_done");
        assert_eq!(state.remote_id.as_deref(), Some("oldest"));

        drive.superseded.borrow_mut().clear();
        drive.state.borrow_mut().as_mut().unwrap().0 = "unrelated".into();
        assert!(matches!(
            state.execute(root, &drive, &Job::Sync, ""),
            Err(Error::Replaced)
        ));
    }

    #[test]
    fn a_local_edit_during_the_sync_is_never_overwritten() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let drive = Fake::default();
        write_favorites(root, &["a"]);
        let (state, _) = run(device("Windows"), root, &drive, &Job::Sync);
        let (state, _) = run(state, root, &drive, &Job::Backup);
        let copy = state.backups[0].id.clone();
        write_favorites(root, &["b"]);
        let outcome = state
            .execute(
                root,
                &drive,
                &Job::Restore(
                    copy,
                    BTreeSet::from([Category::Favorites]),
                    BackupKey::Current,
                ),
                "",
            )
            .unwrap();
        write_favorites(root, &["b", "edited meanwhile"]);
        assert!(matches!(
            outcome.commit(root),
            Err(Failed {
                error: Error::Changed,
                ..
            })
        ));
        assert_eq!(favorites(root).len(), 2);
    }

    #[test]
    fn starting_over_deletes_only_the_sync_state_and_republishes_this_device() {
        let (a_root, b_root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (a_root, b_root) = (a_root.path(), b_root.path());
        let drive = Fake::default();
        write_favorites(a_root, &["a"]);
        write_favorites(b_root, &["b"]);
        let (a, _) = run(device("Windows"), a_root, &drive, &Job::Sync);
        let (a, _) = run(a, a_root, &drive, &Job::Backup);
        let (b, _) = run(device("Mac"), b_root, &drive, &Job::Sync);
        let copies = drive.copies.borrow().len();
        let (b, message) = run(b, b_root, &drive, &Job::Reset);
        assert_eq!(message, "drive_reset");
        assert!(drive.state.borrow().is_none());
        assert_eq!(drive.copies.borrow().len(), copies);
        let (b, message) = run(b, b_root, &drive, &Job::Sync);
        assert_eq!(message, "drive_done");
        assert_eq!(b.devices.len(), 1);
        assert_eq!(favorites(b_root), BTreeSet::from(["b".into()]));
        // The old device no longer matches the new state and stops.
        assert!(matches!(
            a.execute(a_root, &drive, &Job::Sync, ""),
            Err(Error::Replaced)
        ));
    }

    #[test]
    fn a_selected_category_is_restored_from_a_manual_backup() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let drive = Fake::default();
        write_favorites(root, &["kept"]);
        let (state, _) = run(device("Windows"), root, &drive, &Job::Sync);
        let (state, message) = run(state, root, &drive, &Job::Backup);
        assert_eq!(message, "drive_backed_up");
        let manual = state
            .backups
            .iter()
            .find(|copy| copy.manual)
            .unwrap()
            .id
            .clone();
        write_favorites(root, &["replaced"]);
        let (_, message) = run(
            state,
            root,
            &drive,
            &Job::Restore(
                manual,
                BTreeSet::from([Category::Favorites]),
                BackupKey::Current,
            ),
        );
        assert_eq!(message, "drive_restored");
        assert_eq!(favorites(root), BTreeSet::from(["kept".into()]));
        assert!(root.join("drive-before-restore.apricot").is_file());
    }

    fn write_json(root: &Path, file: &str, value: &serde_json::Value) {
        fs::write(root.join(file), serde_json::to_vec(value).unwrap()).unwrap();
    }

    fn read_json(root: &Path, file: &str) -> serde_json::Value {
        serde_json::from_slice(&fs::read(root.join(file)).unwrap()).unwrap()
    }

    /// Two devices, the second approved and in step with the first.
    fn pair(
        a_root: &Path,
        b_root: &Path,
        drive: &Fake,
        setup: impl Fn(&mut State),
    ) -> (State, State) {
        let (mut a, mut b) = (device("Windows"), device("Mac"));
        setup(&mut a);
        setup(&mut b);
        let (a, _) = run(a, a_root, drive, &Job::Sync);
        let (b, _) = run(b, b_root, drive, &Job::Sync);
        let (a, _) = run(a, a_root, drive, &Job::Approve(b.device.clone()));
        let (b, _) = run(b, b_root, drive, &Job::Sync);
        let (a, _) = run(a, a_root, drive, &Job::Sync);
        (a, b)
    }

    #[test]
    fn a_local_file_stays_on_its_device_and_is_unavailable_elsewhere() {
        let (a_root, b_root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (a_root, b_root) = (a_root.path(), b_root.path());
        let song = a_root.join("song.mp3");
        fs::write(&song, b"audio").unwrap();
        let path = song.to_str().unwrap();
        write_json(
            a_root,
            "favorites.json",
            &json!([{"kind": "local_file", "title": "My song", "local_path": path, "url": path}]),
        );
        write_favorites(b_root, &[]);
        let drive = Fake::default();
        let (a, b) = pair(a_root, b_root, &drive, |_| {});
        let there = read_json(b_root, "favorites.json");
        assert_eq!(there[0]["title"], "[Unavailable] song.mp3");
        let version = drive.state.borrow().as_ref().unwrap().1;
        // The placeholder is not an edit: nothing goes back to Drive ...
        let (_, message) = run(b, b_root, &drive, &Job::Sync);
        assert_eq!(message, "drive_done");
        assert_eq!(drive.state.borrow().as_ref().unwrap().1, version);
        // ... and the device with the file keeps its own row.
        let _ = run(a, a_root, &drive, &Job::Sync);
        let here = read_json(a_root, "favorites.json");
        assert_eq!(here[0]["local_path"], path);
        assert_eq!(here[0]["title"], "My song");
    }

    #[test]
    fn keeping_this_devices_side_of_a_conflict_reaches_the_other_device() {
        let (a_root, b_root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (a_root, b_root) = (a_root.path(), b_root.path());
        let url = "https://www.youtube.com/watch?v=x";
        let favorite = |title: &str| json!([{"kind": "youtube", "title": title, "url": url}]);
        write_json(a_root, "favorites.json", &favorite("Name on Windows"));
        write_json(b_root, "favorites.json", &favorite("Name on Mac"));
        let drive = Fake::default();
        let (a, b) = pair(a_root, b_root, &drive, |state| {
            state.prefs.strategy = crate::policy::Strategy::Ask;
        });
        assert_eq!(b.conflicts.len(), 1);
        let (b, _) = run(b, b_root, &drive, &Job::Resolve(0, Decision::Local));
        assert!(b.conflicts.is_empty());
        let _ = run(a, a_root, &drive, &Job::Sync);
        assert_eq!(
            read_json(a_root, "favorites.json")[0]["title"],
            "Name on Mac"
        );
        let _ = run(b, b_root, &drive, &Job::Sync);
        assert_eq!(
            read_json(b_root, "favorites.json")[0]["title"],
            "Name on Mac"
        );
    }

    #[test]
    fn notifications_without_an_item_sync_with_their_message() {
        let (a_root, b_root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (a_root, b_root) = (a_root.path(), b_root.path());
        write_json(
            a_root,
            "notifications.json",
            &json!([{"kind": "info", "title": "Notice", "message": "Done",
                     "item": {}, "timestamp": 42, "read": false}]),
        );
        write_json(b_root, "notifications.json", &json!([]));
        let drive = Fake::default();
        let _ = pair(a_root, b_root, &drive, |state| {
            state.prefs.enabled = BTreeSet::from([Category::Notifications]);
        });
        let there = read_json(b_root, "notifications.json");
        assert_eq!(there[0]["message"], "Done");
        assert_eq!(there[0]["title"], "Notice");
    }

    #[test]
    fn a_missing_radio_file_deletes_no_station_anywhere() {
        let (a_root, b_root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (a_root, b_root) = (a_root.path(), b_root.path());
        write_json(
            a_root,
            "radio.json",
            &json!({"favorites": [{"stationuuid": "u1", "name": "Radio",
                                   "url": "https://radio.example/stream"}]}),
        );
        let drive = Fake::default();
        let (a, b) = pair(a_root, b_root, &drive, |state| {
            state.prefs.enabled = BTreeSet::from([Category::Stations]);
        });
        assert_eq!(
            read_json(b_root, "radio.json")["favorites"][0]["name"],
            "Radio"
        );
        fs::remove_file(a_root.join("radio.json")).unwrap();
        let _ = run(a, a_root, &drive, &Job::Sync);
        // The device without the file gets it back from the synced data.
        assert_eq!(
            read_json(a_root, "radio.json")["favorites"][0]["name"],
            "Radio"
        );
        let _ = run(b, b_root, &drive, &Job::Sync);
        assert_eq!(
            read_json(b_root, "radio.json")["favorites"][0]["name"],
            "Radio"
        );
    }

    #[test]
    fn a_private_entry_keeps_its_playlist_on_every_device() {
        let (a_root, b_root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (a_root, b_root) = (a_root.path(), b_root.path());
        let song = json!({"kind": "youtube", "title": "Song",
                          "url": "https://www.youtube.com/watch?v=song"});
        write_json(
            a_root,
            "playlists.json",
            &json!([{"title": "Mix", "items": [song.clone()]}]),
        );
        let drive = Fake::default();
        let (a, b) = pair(a_root, b_root, &drive, |state| {
            state.prefs.enabled = BTreeSet::from([Category::Playlists]);
        });
        assert_eq!(read_json(b_root, "playlists.json")[0]["title"], "Mix");
        let private = json!({"kind": "iptv", "title": "TV",
                             "url": "http://tv.example.com/live/user/pass/1.ts"});
        write_json(
            a_root,
            "playlists.json",
            &json!([{"title": "Mix", "items": [song, private]}]),
        );
        let (a, _) = run(a, a_root, &drive, &Job::Sync);
        assert_eq!(
            read_json(a_root, "playlists.json")[0]["items"][1]["title"],
            "TV"
        );
        let (b, _) = run(b, b_root, &drive, &Job::Sync);
        let mix = &read_json(b_root, "playlists.json")[0];
        assert_eq!(mix["title"], "Mix");
        assert_eq!(mix["items"].as_array().unwrap().len(), 1);

        // Another device's edit, and then its deletion, never take the
        // private entry away from the device that holds it.
        let mut edited = read_json(b_root, "playlists.json");
        edited[0]["items"]
            .as_array_mut()
            .unwrap()
            .push(json!({"kind": "youtube", "title": "Second",
                         "url": "https://www.youtube.com/watch?v=second"}));
        write_json(b_root, "playlists.json", &edited);
        let (b, _) = run(b, b_root, &drive, &Job::Sync);
        let (a, _) = run(a, a_root, &drive, &Job::Sync);
        let held = read_json(a_root, "playlists.json");
        assert_eq!(held.as_array().unwrap().len(), 1);
        assert_eq!(held[0]["items"][1]["title"], "TV");
        write_json(b_root, "playlists.json", &json!([]));
        let (b, _) = run(b, b_root, &drive, &Job::Sync);
        let (a, _) = run(a, a_root, &drive, &Job::Sync);
        let (a, _) = run(a, a_root, &drive, &Job::Sync);
        assert_eq!(
            read_json(a_root, "playlists.json")[0]["items"][1]["title"],
            "TV"
        );
        // The deletion stays a deletion elsewhere, and a new playlist of the
        // same name never appears twice beside the held one.
        let (b, _) = run(b, b_root, &drive, &Job::Sync);
        assert_eq!(read_json(b_root, "playlists.json"), json!([]));
        write_json(
            b_root,
            "playlists.json",
            &json!([{"title": "Mix", "items": []}]),
        );
        let _ = run(b, b_root, &drive, &Job::Sync);
        let (a, _) = run(a, a_root, &drive, &Job::Sync);
        let _ = run(a, a_root, &drive, &Job::Sync);
        let held = read_json(a_root, "playlists.json");
        assert_eq!(held.as_array().unwrap().len(), 1);
        assert_eq!(held[0]["items"][1]["title"], "TV");
    }

    /// A new password, encryption off and on, and a file written while the
    /// new password reached Google Drive.
    #[cfg(windows)]
    #[test]
    fn backups_and_a_new_password_survive_key_changes() {
        let (a_root, b_root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (a_root, b_root) = (a_root.path(), b_root.path());
        let drive = Fake::default();
        let go = |state: State, root: &Path, job: &Job, password: &str| {
            state
                .execute(root, &drive, job, password)
                .unwrap()
                .commit(root)
                .unwrap()
        };
        let encrypted = |name: &str| {
            let mut state = device(name);
            state.prefs.encrypt = true;
            state
        };
        let (one, two) = ("the first password", "the second password");
        write_favorites(a_root, &["first"]);
        write_favorites(b_root, &["b"]);
        let a = go(encrypted("Windows"), a_root, &Job::Sync, one);
        let code = a.recovery_code().unwrap();
        let a = go(a, a_root, &Job::Backup, one);
        let backup = a.backups.iter().find(|b| b.manual).unwrap().id.clone();
        let b = go(encrypted("Mac"), b_root, &Job::Sync, one);
        let a = go(a, a_root, &Job::Approve(b.device.clone()), one);
        let b = go(b, b_root, &Job::Sync, one);

        // The new password reaches Drive with B's favorite to write here;
        // a file written meanwhile stops the write but not the password.
        let rekey = Job::Rekey {
            remove: None,
            new_password: Zeroizing::new(two.into()),
        };
        let outcome = a.execute(a_root, &drive, &rekey, one).unwrap();
        assert!(outcome.changes.names().next().is_some());
        write_favorites(a_root, &["first", "meanwhile"]);
        let a = match outcome.commit(a_root) {
            Err(Failed {
                error: Error::Changed,
                state: Some(state),
            }) => *state,
            _ => panic!("the changed file must stop the write"),
        };
        assert_ne!(&*a.recovery_code().unwrap(), &*code);
        let a = go(a, a_root, &Job::Sync, two);
        assert_eq!(
            favorites(a_root),
            BTreeSet::from(["first".into(), "b".into(), "meanwhile".into()])
        );

        // The backup from before needs the password of then.
        let restore =
            |key| Job::Restore(backup.clone(), BTreeSet::from([Category::Favorites]), key);
        assert!(matches!(
            a.clone()
                .execute(a_root, &drive, &restore(BackupKey::Current), two),
            Err(Error::BackupLocked)
        ));
        let earlier = BackupKey::Earlier(Zeroizing::new(one.into()));
        let a = go(a, a_root, &restore(earlier), two);
        assert_eq!(favorites(a_root), BTreeSet::from(["first".into()]));

        // An unencrypted backup restores into encrypted sync only when the
        // user confirmed it.
        let off = Job::Rekey {
            remove: None,
            new_password: Zeroizing::new(String::new()),
        };
        let a = go(a, a_root, &off, two);
        // B still requires encryption. An ordinary sync or a password
        // change must not consent to A's switch to plaintext.
        for job in [&Job::Sync, &rekey] {
            assert!(matches!(
                b.clone().execute(b_root, &drive, job, one),
                Err(Error::Locked)
            ));
        }
        let b = go(b, b_root, &off, one);
        assert!(!b.prefs.encrypt);
        assert!(b.password.is_empty() && b.code.is_none() && !b.recovery);
        let _ = go(b, b_root, &Job::Sync, "");
        let a = go(a, a_root, &Job::Backup, "");
        let plain = a
            .backups
            .iter()
            .find(|b| b.manual && b.id != backup)
            .unwrap()
            .id
            .clone();
        let a = go(a, a_root, &rekey, "");
        let restore_plain =
            |key| Job::Restore(plain.clone(), BTreeSet::from([Category::Favorites]), key);
        assert!(matches!(
            a.clone()
                .execute(a_root, &drive, &restore_plain(BackupKey::Current), two),
            Err(Error::Unencrypted)
        ));
        let message = a
            .execute(a_root, &drive, &restore_plain(BackupKey::Unencrypted), two)
            .unwrap()
            .message;
        assert_eq!(message, "drive_restored");
    }

    /// The key slots use the platform credential store (DPAPI here).
    #[cfg(windows)]
    #[test]
    fn encrypted_data_needs_the_password_and_only_the_recovery_key_is_trusted() {
        let roots: Vec<_> = (0..3).map(|_| tempfile::tempdir().unwrap()).collect();
        let drive = Fake::default();
        let encrypted = |name: &str| {
            let mut state = device(name);
            state.prefs.encrypt = true;
            state
        };
        write_favorites(roots[0].path(), &["secret"]);
        let first = encrypted("Windows")
            .execute(roots[0].path(), &drive, &Job::Sync, "a long passphrase")
            .unwrap();
        let first = first.commit(roots[0].path()).unwrap();
        let stored = drive.state.borrow().clone().unwrap().2;
        assert!(!String::from_utf8_lossy(&stored).contains("secret"));
        let code = first.recovery_code().unwrap();

        assert!(matches!(
            encrypted("Mac").execute(roots[1].path(), &drive, &Job::Sync, "wrong password"),
            Err(Error::Locked)
        ));
        let pending = encrypted("Mac")
            .execute(roots[1].path(), &drive, &Job::Sync, "a long passphrase")
            .unwrap();
        assert_eq!(pending.message, "drive_pending");

        let mut recovered = encrypted("Laptop");
        recovered.recovery = true;
        let outcome = recovered
            .execute(roots[2].path(), &drive, &Job::Sync, &code)
            .unwrap();
        assert_eq!(outcome.message, "drive_done");
        outcome.commit(roots[2].path()).unwrap();
        assert_eq!(
            favorites(roots[2].path()),
            BTreeSet::from(["secret".into()])
        );
    }

    /// Live: `cargo test -p apricot-sync live_google_drive -- --ignored
    /// --nocapture`, with the developer registration. Signs in in the
    /// browser, syncs a temporary profile through the real Drive API
    /// (create, If-Match update, automatic copy, restore) and deletes what
    /// it wrote. It stops before writing if this account already syncs.
    #[test]
    #[ignore = "signs in to Google Drive in the browser"]
    fn live_google_drive_round_trip_cleans_up() {
        let login = oauth::Login::start().expect("registration");
        apricot_platform::shell::open_sign_in(login.url().as_str()).expect("browser");
        println!(
            "Sign in to Google in the browser that opened, or open: {}",
            login.url()
        );
        let tokens = login
            .finish(
                &std::sync::atomic::AtomicBool::new(false),
                "ApricotPlayer live check: done, close this tab.",
            )
            .expect("sign-in");
        let drive = crate::drive::Drive::new(tokens.access).unwrap();
        assert!(
            drive.read().unwrap().is_none(),
            "this account already syncs; nothing was written"
        );
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        write_favorites(root, &["a", "b"]);
        let mut state = device("ApricotPlayer live check");
        state.prefs.encrypt = true;
        let password = "live check passphrase";
        let result = (|| {
            let outcome = state.clone().execute(root, &drive, &Job::Sync, password)?;
            assert_eq!(outcome.message, "drive_done");
            let state = outcome.commit(root)?;
            let older = drive.read()?.expect("the state file");
            write_favorites(root, &["a", "b", "c"]);
            let outcome = state.execute(root, &drive, &Job::Sync, password)?;
            let state = outcome.commit(root)?;
            // Google Drive refuses a write based on an older version.
            assert_eq!(
                drive.publish(Some(&older), older.bytes.clone()).err(),
                Some(Error::Concurrent),
                "a stale etag must be refused"
            );
            let copy = state
                .backups
                .iter()
                .find(|copy| !copy.manual && copy.device == "ApricotPlayer live check")
                .expect("automatic copy")
                .id
                .clone();
            let outcome = state.execute(
                root,
                &drive,
                &Job::Restore(
                    copy,
                    BTreeSet::from([Category::Favorites]),
                    BackupKey::Current,
                ),
                password,
            )?;
            outcome.commit(root)?;
            Ok::<_, Error>(())
        })();
        let stored = drive.read().unwrap().map(|revision| revision.bytes);
        drive.reset().unwrap();
        for copy in drive.backups().unwrap() {
            if copy.name.starts_with("automatic-") && copy.name.contains("ApricotPlayer live check")
            {
                drive.trash_copy(&copy.id).unwrap();
            }
        }
        assert!(drive.read().unwrap().is_none());
        result.unwrap();
        assert!(!String::from_utf8_lossy(&stored.unwrap()).contains("youtube"));
        assert_eq!(favorites(root), BTreeSet::from(["a".into(), "b".into()]));
        println!("Live round trip passed; the test data is deleted.");
    }
}
