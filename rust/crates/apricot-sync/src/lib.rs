//! Google Drive synchronization for the native shells.
pub mod drive;
pub mod engine;
pub mod merge;
pub mod oauth;
pub mod policy;
pub mod profile;
pub mod vault;

pub use zeroize::Zeroizing;

#[derive(thiserror::Error, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    #[error("drive_sign_in")]
    Login,
    #[error("drive_forbidden")]
    Forbidden,
    #[error("drive_concurrent")]
    Concurrent,
    #[error("drive_offline")]
    Offline,
    #[error("drive_invalid")]
    Invalid,
    #[error("drive_locked")]
    Locked,
    #[error("drive_local_error")]
    Local,
    #[error("drive_no_client")]
    Configuration,
    #[error("drive_untrusted")]
    Untrusted,
    #[error("drive_changed")]
    Changed,
    /// The synced data in Google Drive was deleted or started over.
    #[error("drive_replaced")]
    Replaced,
    /// Neither the current key nor the secret given opens this backup.
    #[error("drive_backup_locked")]
    BackupLocked,
    /// An unencrypted backup while sync is encrypted: it cannot be
    /// verified, so the user confirms it first.
    #[error("drive_backup_plain")]
    Unencrypted,
}
impl From<oauth::Error> for Error {
    fn from(error: oauth::Error) -> Self {
        match error {
            oauth::Error::Configuration => Self::Configuration,
            oauth::Error::Offline => Self::Offline,
            _ => Self::Login,
        }
    }
}
impl From<vault::Error> for Error {
    fn from(_: vault::Error) -> Self {
        Self::Locked
    }
}
impl From<serde_json::Error> for Error {
    fn from(_: serde_json::Error) -> Self {
        Self::Invalid
    }
}
impl From<std::io::Error> for Error {
    fn from(_: std::io::Error) -> Self {
        Self::Local
    }
}
