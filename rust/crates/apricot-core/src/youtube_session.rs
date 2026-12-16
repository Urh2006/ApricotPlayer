//! One cookie selection rule for account confirmation and signed web requests.
use std::time::{SystemTime, UNIX_EPOCH};

/// Only live cookies applicable to the www.youtube.com web API.
#[must_use]
pub fn youtube_cookies(netscape: &str) -> Vec<(&str, &str)> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |t| t.as_secs());
    netscape
        .lines()
        .filter_map(|line| {
            let line = line.strip_prefix("#HttpOnly_").unwrap_or(line);
            let mut fields = line.split('\t');
            let domain = fields.next()?.trim_start_matches('.');
            let include_subdomains = fields.next()?;
            let path = fields.next()?;
            let _secure = fields.next()?;
            let expiry = fields.next()?;
            let name = fields.next()?;
            let value = fields.next()?;
            let valid_domain = domain.eq_ignore_ascii_case("www.youtube.com")
                || (domain.eq_ignore_ascii_case("youtube.com")
                    && include_subdomains.eq_ignore_ascii_case("true"));
            let expires = if expiry.is_empty() {
                0
            } else {
                expiry.parse::<u64>().ok()?
            };
            (valid_domain
                && (expires == 0 || expires > now)
                && matches!(
                    path,
                    "/" | "/youtubei" | "/youtubei/" | "/youtubei/v1" | "/youtubei/v1/"
                )
                && !name.is_empty()
                && !value.is_empty()
                && !name.contains([';', '='])
                && !value.contains(';')
                && fields.next().is_none())
            .then_some((name, value))
        })
        .collect()
}

/// Use the same credential for signing and for binding the local confirmation.
#[must_use]
pub fn session_key<'a>(cookies: &[(&str, &'a str)]) -> Option<&'a str> {
    for wanted in ["SAPISID", "__Secure-3PAPISID"] {
        let mut values = cookies
            .iter()
            .filter(|(name, _)| *name == wanted)
            .map(|(_, value)| *value);
        if let Some(first) = values.next() {
            return values.all(|other| other == first).then_some(first);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn same_www_session_is_used_for_check_and_write() {
        let text = ".youtube.com\tTRUE\t/\tTRUE\t0\t__Secure-3PAPISID\tfallback\n\
            .youtube.com\tTRUE\t/\tTRUE\t1\tSAPISID\texpired\n\
            music.youtube.com\tFALSE\t/\tTRUE\t0\tSAPISID\tmusic\n\
            .youtube.com\tTRUE\t/watch\tTRUE\t0\tSAPISID\tother\n\
            www.youtube.com\tFALSE\t/\tTRUE\t0\tSAPISID\tprimary\n";
        let cookies = youtube_cookies(text);
        assert_eq!(cookies.len(), 2);
        assert_eq!(session_key(&cookies), Some("primary"));
        assert_eq!(session_key(&cookies[..1]), Some("fallback"));
        assert_eq!(session_key(&[("SAPISID", "a"), ("SAPISID", "b")]), None);
    }
}
