//! An independent random data key is wrapped twice. The server never receives
//! either unlocking secret. All parameters are fixed by the format version.
use argon2::{Algorithm, Argon2, Params, Version};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305, XNonce,
    aead::{Aead, Payload},
};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

const MAGIC: &[u8] = b"ApricotPlayer/sync/1";
type Secret = Zeroizing<[u8; 32]>;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    #[error("invalid synchronization password, recovery key or damaged data")]
    Locked,
    #[error("unsupported archive format")]
    Format,
    #[error("a password is required")]
    Empty,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Header {
    version: u8,
    salt: [u8; 16],
    password: String,
    recovery: String,
}

pub struct Vault {
    header: Header,
    key: Secret,
}

fn derive(password: &str, salt: &[u8; 16]) -> Result<Secret, Error> {
    if password.is_empty() {
        return Err(Error::Empty);
    }
    let params = Params::new(65536, 3, 1, Some(32)).map_err(|_| Error::Format)?;
    let mut key = Secret::default();
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(password.as_bytes(), salt, &mut key[..])
        .map_err(|_| Error::Locked)?;
    Ok(key)
}

fn seal(key: &Secret, aad: &[u8], msg: &[u8]) -> Result<Vec<u8>, Error> {
    let nonce = rand::random::<[u8; 24]>();
    let cipher = XChaCha20Poly1305::new((&**key).into());
    let bytes = cipher
        .encrypt(XNonce::from_slice(&nonce), Payload { msg, aad })
        .map_err(|_| Error::Format)?;
    Ok([nonce.as_slice(), &bytes].concat())
}

fn open(key: &Secret, aad: &[u8], bytes: &[u8]) -> Result<Zeroizing<Vec<u8>>, Error> {
    let (nonce, msg) = bytes.split_at_checked(24).ok_or(Error::Locked)?;
    let cipher = XChaCha20Poly1305::new((&**key).into());
    cipher
        .decrypt(XNonce::from_slice(nonce), Payload { msg, aad })
        .map(Zeroizing::new)
        .map_err(|_| Error::Locked)
}

impl Header {
    fn context(&self, role: &[u8]) -> Vec<u8> {
        [MAGIC, &self.salt, role].concat()
    }
    fn unwrap_key(&self, secret: &Secret, role: &[u8], wrapped: &str) -> Result<Vault, Error> {
        if self.version != 1 || wrapped.len() != 96 {
            return Err(Error::Format);
        }
        let bytes = B64.decode(wrapped).map_err(|_| Error::Format)?;
        let plain = open(secret, &self.context(role), &bytes)?;
        let key = Secret::new(plain.as_slice().try_into().map_err(|_| Error::Format)?);
        Ok(Vault {
            header: self.clone(),
            key,
        })
    }
    /// # Errors
    /// Fails for a wrong password, damaged key slot or unknown version.
    pub fn unlock(&self, password: &str) -> Result<Vault, Error> {
        self.unwrap_key(&derive(password, &self.salt)?, b"password", &self.password)
    }
    /// # Errors
    /// Fails for a wrong recovery key, damaged key slot or unknown version.
    pub fn recover(&self, code: &str) -> Result<Vault, Error> {
        let mut key = Secret::default();
        if B64
            .decode_slice(code.trim(), &mut key[..])
            .map_err(|_| Error::Locked)?
            != 32
        {
            return Err(Error::Locked);
        }
        self.unwrap_key(&key, b"recovery", &self.recovery)
    }
}

impl Vault {
    /// Returns the recovery code once. Store only the header with the data.
    /// # Errors
    /// Rejects empty passwords and key derivation failures.
    pub fn create(password: &str) -> Result<(Self, Zeroizing<String>), Error> {
        let key = Secret::new(rand::random());
        let recovery = Secret::new(rand::random());
        let mut header = Header {
            version: 1,
            salt: rand::random(),
            password: String::new(),
            recovery: String::new(),
        };
        header.password = B64.encode(seal(
            &derive(password, &header.salt)?,
            &header.context(b"password"),
            &key[..],
        )?);
        header.recovery = B64.encode(seal(&recovery, &header.context(b"recovery"), &key[..])?);
        Ok((
            Self { header, key },
            Zeroizing::new(B64.encode(&recovery[..])),
        ))
    }
    pub fn header(&self) -> &Header {
        &self.header
    }
    /// The same data key under a new password. The salt and the recovery
    /// slot stay, so the recovery key keeps working and earlier backups
    /// still open with this key.
    /// # Errors
    /// Rejects empty passwords and key derivation failures.
    pub fn rewrap(&self, password: &str) -> Result<Self, Error> {
        let mut header = self.header.clone();
        header.password = B64.encode(seal(
            &derive(password, &header.salt)?,
            &header.context(b"password"),
            &self.key[..],
        )?);
        Ok(Self {
            header,
            key: self.key.clone(),
        })
    }
    /// This data key with another header, for an archive written before a
    /// password change. Decryption still authenticates that header.
    #[must_use]
    pub fn with_header(&self, header: Header) -> Self {
        Self {
            header,
            key: self.key.clone(),
        }
    }
    fn context(&self, object: &str) -> Vec<u8> {
        [
            self.header.context(b"object").as_slice(),
            self.header.password.as_bytes(),
            self.header.recovery.as_bytes(),
            object.as_bytes(),
        ]
        .concat()
    }
    /// # Errors
    /// Fails if encryption fails. Object names bind backups to their identity.
    pub fn encrypt(&self, object: &str, bytes: &[u8]) -> Result<Vec<u8>, Error> {
        seal(&self.key, &self.context(object), bytes)
    }
    /// # Errors
    /// Rejects truncation, substitutions and authentication failures.
    pub fn decrypt(&self, object: &str, bytes: &[u8]) -> Result<Zeroizing<Vec<u8>>, Error> {
        open(&self.key, &self.context(object), bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn both_slots_unlock_and_authenticate_the_same_archive() {
        let (vault, code) = Vault::create("a long test passphrase").unwrap();
        let data = vault.encrypt("sync", b"private bookmark").unwrap();
        let encoded = serde_json::to_string(vault.header()).unwrap();
        assert!(!encoded.contains(code.as_str()));
        let header: Header = serde_json::from_str(&encoded).unwrap();
        for other in [
            header.recover(&code).unwrap(),
            header.unlock("a long test passphrase").unwrap(),
        ] {
            assert_eq!(&*other.decrypt("sync", &data).unwrap(), b"private bookmark");
            assert!(other.decrypt("backup", &data).is_err());
            assert!(other.decrypt("sync", &data[..12]).is_err());
            let mut damaged = data.clone();
            damaged[30] ^= 1;
            assert!(other.decrypt("sync", &damaged).is_err());
        }
        assert!(header.unlock("wrong").is_err());
        assert!(header.recover("wrong").is_err());
        assert_ne!(data, vault.encrypt("sync", b"private bookmark").unwrap());
    }

    #[test]
    fn a_new_password_keeps_the_key_and_the_recovery_key() {
        let (vault, code) = Vault::create("the first passphrase").unwrap();
        let old = vault.encrypt("backup", b"history").unwrap();
        let old_header = vault.header().clone();
        let renewed = vault.rewrap("the second passphrase").unwrap();
        let header = renewed.header().clone();
        assert!(header.unlock("the first passphrase").is_err());
        let unlocked = header.unlock("the second passphrase").unwrap();
        assert!(header.recover(&code).is_ok());
        assert_eq!(
            &*unlocked
                .with_header(old_header)
                .decrypt("backup", &old)
                .unwrap(),
            b"history"
        );
    }
}
