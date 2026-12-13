//! Authorization code flow for the installed desktop application.
//! The caller launches the system browser and keeps refresh tokens in the
//! platform credential store. No access token or provider response is logged.
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use reqwest::blocking::Client;

use sha2::{Digest, Sha256};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, TcpListener},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use url::Url;
use zeroize::Zeroizing;

#[derive(thiserror::Error, Debug, PartialEq, Eq)]
pub enum Error {
    #[error("provider is not configured for this build")]
    Configuration,
    #[error("the local sign-in callback is unavailable")]
    Callback,
    #[error("sign-in was not granted")]
    Denied,
    #[error("could not reach the provider")]
    Offline,
    #[error("sign-in cancelled or timed out")]
    Cancelled,
    #[error("sign in again to continue syncing")]
    Reauthorize,
    #[error("invalid token response")]
    Invalid,
}

struct Registration {
    id: String,
    secret: Zeroizing<String>,
    authorize: &'static str,
    token: &'static str,
    scope: &'static str,
}

impl Registration {
    fn desktop_client() -> Option<(String, Zeroizing<String>)> {
        if let (Some(id), Some(secret)) = (
            option_env!("APRICOT_GOOGLE_CLIENT_ID"),
            option_env!("APRICOT_GOOGLE_CLIENT_SECRET"),
        ) {
            return Some((id.into(), Zeroizing::new(secret.into())));
        }
        #[cfg(all(debug_assertions, windows))]
        {
            // Developer builds use the encrypted registration in the ignored
            // build directory, without exporting it to Cargo or child processes.
            let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../local-dist/apricot-sync/windows.dpapi");
            let sealed =
                base64::engine::general_purpose::STANDARD.encode(std::fs::read(file).ok()?);
            let bytes = Zeroizing::new(apricot_platform::audiovault_credentials::unprotect_data(
                &sealed,
                b"ApricotPlayer desktop OAuth v1",
            )?);
            let doc: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
            let config = &doc["installed"];
            if config["project_id"] != "apricotplayer" {
                return None;
            }
            Some((
                config["client_id"].as_str()?.into(),
                Zeroizing::new(config["client_secret"].as_str()?.into()),
            ))
        }
        #[cfg(not(all(debug_assertions, windows)))]
        None
    }
    fn google() -> Result<Self, Error> {
        let (id, secret) = Self::desktop_client().ok_or(Error::Configuration)?;
        let config = Self {
            id,
            secret,
            authorize: "https://accounts.google.com/o/oauth2/v2/auth",
            token: "https://oauth2.googleapis.com/token",
            scope: "https://www.googleapis.com/auth/drive.appdata https://www.googleapis.com/auth/drive.file",
        };
        if config.id.trim().is_empty() || config.secret.is_empty() {
            return Err(Error::Configuration);
        }
        Ok(config)
    }
}

pub struct Login {
    listener: TcpListener,
    registration: Registration,
    state: String,
    verifier: Zeroizing<String>,
    redirect: String,
    url: Url,
}

pub struct Tokens {
    pub access: Zeroizing<String>,
    pub refresh: Zeroizing<String>,
}

impl Login {
    /// # Errors
    /// Fails if this build lacks the official registration or the port is busy.
    pub fn start() -> Result<Self, Error> {
        Self::bind(Registration::google()?)
    }
    fn bind(registration: Registration) -> Result<Self, Error> {
        let port = 0;
        let listener =
            TcpListener::bind((Ipv4Addr::LOCALHOST, port)).map_err(|_| Error::Callback)?;
        listener
            .set_nonblocking(true)
            .map_err(|_| Error::Callback)?;
        let port = listener.local_addr().map_err(|_| Error::Callback)?.port();
        let host = "127.0.0.1";
        let redirect = format!("http://{host}:{port}/");
        let state = B64.encode(rand::random::<[u8; 32]>());
        let verifier = Zeroizing::new(B64.encode(rand::random::<[u8; 48]>()));
        let mut url = Url::parse(registration.authorize).map_err(|_| Error::Configuration)?;
        {
            let mut query = url.query_pairs_mut();
            query
                .append_pair("client_id", &registration.id)
                .append_pair("response_type", "code")
                .append_pair("scope", registration.scope)
                .append_pair("state", &state)
                .append_pair("redirect_uri", &redirect)
                .append_pair("code_challenge_method", "S256")
                .append_pair(
                    "code_challenge",
                    &B64.encode(Sha256::digest(verifier.as_bytes())),
                );
            query
                .append_pair("access_type", "offline")
                .append_pair("prompt", "consent");
        }
        Ok(Self {
            listener,
            registration,
            state,
            verifier,
            redirect,
            url,
        })
    }
    pub fn url(&self) -> &Url {
        &self.url
    }

    fn callback(&self, line: &str) -> Option<Result<String, Error>> {
        let mut parts = line.split_ascii_whitespace();
        if parts.next() != Some("GET") {
            return None;
        }
        let query = parts.next()?.strip_prefix("/?")?;
        let mut pairs = url::form_urlencoded::parse(query.as_bytes());
        let mut states = pairs.filter(|(k, _)| k == "state");
        if states.next()?.1 != self.state || states.next().is_some() {
            return None;
        }
        if pairs.any(|(k, _)| k == "error") {
            return Some(Err(Error::Denied));
        }
        let mut codes = url::form_urlencoded::parse(query.as_bytes()).filter(|(k, _)| k == "code");
        let code = codes.next()?.1;
        if code.is_empty() || codes.next().is_some() {
            return None;
        }
        Some(Ok(code.into_owned()))
    }
    /// Run on a worker thread. Supply a localized plain text return message.
    /// # Errors
    /// Denial, network failure or cancellation leaves saved tokens untouched.
    pub fn finish(self, cancel: &AtomicBool, message: &str) -> Result<Tokens, Error> {
        let deadline = Instant::now() + Duration::from_secs(300);
        while Instant::now() < deadline && !cancel.load(Ordering::Acquire) {
            let mut stream = match self.listener.accept() {
                Ok((s, _)) => s,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                }
                Err(_) => return Err(Error::Callback),
            };
            stream.set_nonblocking(false).map_err(|_| Error::Callback)?;
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .map_err(|_| Error::Callback)?;
            stream
                .set_write_timeout(Some(Duration::from_secs(2)))
                .map_err(|_| Error::Callback)?;
            let mut line = String::new();
            if BufReader::new((&stream).take(8192))
                .read_line(&mut line)
                .is_err()
                || !line.ends_with("\r\n")
            {
                continue;
            }
            if let Some(result) = self.callback(&line) {
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{message}",
                    message.len()
                );
                // Close our side first and read what the browser still sent,
                // so it shows the page instead of a connection reset.
                let _ = stream.shutdown(std::net::Shutdown::Write);
                let _ = std::io::copy(&mut (&stream).take(65536), &mut std::io::sink());
                drop(stream);
                if cancel.load(Ordering::Acquire) {
                    return Err(Error::Cancelled);
                }
                return exchange(
                    &self.registration,
                    vec![
                        ("grant_type", "authorization_code"),
                        ("redirect_uri", &self.redirect),
                        ("code_verifier", &self.verifier),
                        ("code", &result?),
                    ],
                    None,
                );
            }
        }
        Err(Error::Cancelled)
    }
}

/// # Errors
/// Returns a distinct reauthorization error for expired or revoked grants.
pub fn refresh(previous: &str) -> Result<Tokens, Error> {
    exchange(
        &Registration::google()?,
        vec![("grant_type", "refresh_token"), ("refresh_token", previous)],
        Some(previous),
    )
}

fn exchange<'a>(
    registration: &'a Registration,
    mut values: Vec<(&str, &'a str)>,
    previous: Option<&str>,
) -> Result<Tokens, Error> {
    values.push(("client_id", &registration.id));
    values.push(("client_secret", &registration.secret));
    let client = Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|_| Error::Offline)?;
    let response = client
        .post(registration.token)
        .form(&values)
        .send()
        .map_err(|_| Error::Offline)?;
    let status = response.status();
    if status.is_server_error() || status.as_u16() == 429 {
        return Err(Error::Offline);
    }
    let mut bytes = Zeroizing::new(Vec::new());
    response
        .take(65537)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Offline)?;
    if bytes.len() > 65536 {
        return Err(Error::Invalid);
    }
    let body: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)?;
    if body["error"] == "invalid_grant" {
        return Err(Error::Reauthorize);
    }
    if !status.is_success() {
        return Err(Error::Denied);
    }
    let access = body["access_token"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(Error::Invalid)?;
    let refresh = body["refresh_token"]
        .as_str()
        .or(previous)
        .filter(|s| !s.is_empty())
        .ok_or(Error::Reauthorize)?;
    Ok(Tokens {
        access: Zeroizing::new(access.into()),
        refresh: Zeroizing::new(refresh.into()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn loopback_only_accepts_a_single_matching_state_and_code() {
        let login = Login::bind(Registration {
            id: "test".into(),
            secret: Zeroizing::new("fixture".into()),
            authorize: "https://example.org/auth",
            token: "https://example.org/token",
            scope: "demo",
        })
        .unwrap();
        assert!(!login.url().as_str().contains("fixture"));
        assert!(!login.url().as_str().contains(login.verifier.as_str()));
        assert!(
            login
                .callback("GET /?code=one&state=other HTTP/1.1")
                .is_none()
        );
        let target = format!("GET /?state={}", login.state);
        assert!(
            login
                .callback(&format!("{target}&state=bad&code=x HTTP/1.1"))
                .is_none()
        );
        assert_eq!(
            login.callback(&format!("{target}&code=a%2Bb HTTP/1.1")),
            Some(Ok("a+b".into()))
        );
        assert_eq!(
            login.callback(&format!("{target}&error=access_denied HTTP/1.1")),
            Some(Err(Error::Denied))
        );
    }
}
