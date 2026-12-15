//! The newest videos of a `YouTube` channel from its public uploads feed
//! (2.2.0). The `UULF` playlist holds the same videos as the channel's
//! Videos tab that yt-dlp reads, without Shorts and live streams, and one
//! feed takes a fraction of a second instead of a yt-dlp run. A
//! subscription check reads it first and asks yt-dlp only about channels
//! whose newest videos changed.

use std::time::Duration;

/// One client for all feeds of a check.
///
/// # Errors
/// The reason the client could not be built.
pub fn client(proxy: &str) -> Result<reqwest::blocking::Client, String> {
    let mut builder = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent(format!("ApricotPlayer/{}", env!("CARGO_PKG_VERSION")));
    if !proxy.trim().is_empty() {
        let proxy = reqwest::Proxy::all(proxy.trim()).map_err(|_| "Invalid proxy")?;
        builder = builder.proxy(proxy);
    }
    builder.build().map_err(|error| error.to_string())
}

/// The uploads feed of a `UC...` channel id.
#[must_use]
pub fn uploads_feed_url(channel_id: &str) -> Option<String> {
    let rest = channel_id.strip_prefix("UC")?;
    (!rest.is_empty()
        && rest
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_')))
    .then(|| format!("https://www.youtube.com/feeds/videos.xml?playlist_id=UULF{rest}"))
}

/// The video ids of a feed, newest first.
#[must_use]
pub fn video_ids_of_feed(xml: &str) -> Vec<String> {
    xml.split("<yt:videoId>")
        .skip(1)
        .filter_map(|part| part.split_once("</yt:videoId>"))
        .map(|(id, _)| id.trim().to_owned())
        .filter(|id| !id.is_empty())
        .collect()
}

/// The newest video ids of a channel.
///
/// # Errors
/// The reason the feed could not be read.
pub fn latest_video_ids(
    client: &reqwest::blocking::Client,
    channel_id: &str,
) -> Result<Vec<String>, String> {
    let url = uploads_feed_url(channel_id).ok_or_else(|| "Not a channel id".to_owned())?;
    let response = client.get(url).send().map_err(|error| error.to_string())?;
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status().as_u16()));
    }
    let text = response.text().map_err(|error| error.to_string())?;
    Ok(video_ids_of_feed(&text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_proxy_does_not_fall_back_to_a_direct_connection() {
        assert!(client("   ").is_ok());
        assert!(client("http://[invalid").is_err());
    }

    #[test]
    fn feed_client_routes_requests_through_the_configured_proxy() {
        use std::io::{BufRead, BufReader, Write};
        let proxy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let client = client(&format!(" http://{} ", proxy.local_addr().unwrap())).unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = proxy.accept().unwrap();
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
                .unwrap();
            line
        });
        client.get("http://feed.invalid/videos.xml").send().unwrap();
        assert_eq!(
            server.join().unwrap(),
            "GET http://feed.invalid/videos.xml HTTP/1.1\r\n"
        );
    }

    #[test]
    fn the_uploads_feed_of_a_channel_lists_its_videos() {
        assert_eq!(
            uploads_feed_url("UCfi5kd2Xu_z0rYo93xAyxfA").as_deref(),
            Some("https://www.youtube.com/feeds/videos.xml?playlist_id=UULFfi5kd2Xu_z0rYo93xAyxfA")
        );
        assert_eq!(uploads_feed_url("@handle"), None);
        assert_eq!(uploads_feed_url("UC"), None);
        assert_eq!(uploads_feed_url("UCa&b"), None);
        let xml = "<feed><entry><yt:videoId>first</yt:videoId></entry>\
                   <entry><yt:videoId> second </yt:videoId></entry></feed>";
        assert_eq!(video_ids_of_feed(xml), ["first", "second"]);
        assert!(video_ids_of_feed("<feed></feed>").is_empty());
    }
}
