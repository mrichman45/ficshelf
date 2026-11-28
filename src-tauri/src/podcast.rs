//! Podcasts: reading a show's RSS feed (the open format every podcast app
//! reads), and finding shows through Apple's public podcast directory.
//! Episodes are played from the address the feed gives, or downloaded from
//! it when she asks; nothing else is fetched.

use anyhow::{anyhow, Context, Result};
use quick_xml::events::Event;
use quick_xml::Reader;
use serde::Serialize;

#[derive(Serialize, Clone, Debug, Default)]
pub struct Show {
    pub title: String,
    pub author: Option<String>,
    pub image: Option<String>,
    pub description: Option<String>,
    /// Set when the feed says it has moved (itunes:new-feed-url).
    pub moved_to: Option<String>,
    pub episodes: Vec<Episode>,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct Episode {
    pub guid: String,
    pub title: String,
    /// Unix seconds.
    pub published: Option<i64>,
    /// Seconds.
    pub duration: Option<i64>,
    pub audio_url: String,
    pub audio_type: Option<String>,
    pub size: Option<i64>,
    pub description: Option<String>,
    pub image: Option<String>,
}

pub fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .user_agent(concat!("FicShelf/", env!("CARGO_PKG_VERSION"), " (podcast app; https://github.com/mrichman45/ficshelf)"))
        .connect_timeout(std::time::Duration::from_secs(15))
        .timeout(std::time::Duration::from_secs(60))
        .build()?)
}

/// Text without tags, for show notes shown as plain text.
fn plain(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    let out = out
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'");
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// "1:02:03", "62:03" or "3723" → seconds.
pub fn parse_duration(s: &str) -> Option<i64> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let mut total: i64 = 0;
    for part in s.split(':') {
        let n: f64 = part.trim().parse().ok()?;
        total = total * 60 + n as i64;
    }
    (total > 0).then_some(total)
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// RSS dates (RFC 822/2822), e.g. "Tue, 25 Nov 2025 08:00:00 +0000", or
/// the ISO form some feeds use instead → Unix seconds.
pub fn parse_date(s: &str) -> Option<i64> {
    let s = s.trim();
    // ISO 8601: 2025-11-25T08:00:00Z
    if s.len() >= 10 && s.as_bytes()[4] == b'-' {
        let y: i64 = s.get(0..4)?.parse().ok()?;
        let m: i64 = s.get(5..7)?.parse().ok()?;
        let d: i64 = s.get(8..10)?.parse().ok()?;
        let (hh, mm, ss) = if s.len() >= 19 {
            (s.get(11..13)?.parse().ok()?, s.get(14..16)?.parse().ok()?, s.get(17..19)?.parse().unwrap_or(0))
        } else {
            (0i64, 0i64, 0i64)
        };
        return Some(days_from_civil(y, m, d) * 86_400 + hh * 3600 + mm * 60 + ss);
    }
    let s = s.split_once(',').map(|(_, r)| r).unwrap_or(s).trim();
    let mut it = s.split_whitespace();
    let d: i64 = it.next()?.parse().ok()?;
    let mon = it.next()?.to_ascii_lowercase();
    let m = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"]
        .iter()
        .position(|x| mon.starts_with(x))? as i64
        + 1;
    let mut y: i64 = it.next()?.parse().ok()?;
    if y < 100 {
        y += 2000;
    }
    let (mut hh, mut mm, mut ss) = (0, 0, 0);
    if let Some(t) = it.next() {
        let p: Vec<i64> = t.split(':').filter_map(|x| x.parse().ok()).collect();
        hh = *p.first().unwrap_or(&0);
        mm = *p.get(1).unwrap_or(&0);
        ss = *p.get(2).unwrap_or(&0);
    }
    let offset = match it.next().unwrap_or("+0000") {
        z if z.starts_with('+') || z.starts_with('-') => {
            let sign = if z.starts_with('-') { -1 } else { 1 };
            let n: i64 = z[1..].parse().unwrap_or(0);
            sign * ((n / 100) * 3600 + (n % 100) * 60)
        }
        "EST" => -5 * 3600,
        "EDT" => -4 * 3600,
        "CST" => -6 * 3600,
        "CDT" => -5 * 3600,
        "MST" => -7 * 3600,
        "MDT" => -6 * 3600,
        "PST" => -8 * 3600,
        "PDT" => -7 * 3600,
        _ => 0,
    };
    Some(days_from_civil(y, m, d) * 86_400 + hh * 3600 + mm * 60 + ss - offset)
}

/// Read a podcast feed.
pub fn parse(xml: &str) -> Result<Show> {
    let mut r = Reader::from_str(xml);
    r.config_mut().trim_text(true);
    // Some feeds nest badly; read on rather than give up.
    r.config_mut().check_end_names = false;
    let mut show = Show::default();
    let mut path: Vec<String> = Vec::new();
    let mut ep: Option<Episode> = None;
    let mut text = String::new();
    let mut saw_rss = false;

    let attr = |e: &quick_xml::events::BytesStart, name: &[u8]| -> Option<String> {
        e.attributes()
            .flatten()
            .find(|a| a.key.as_ref() == name)
            .and_then(|a| a.unescape_value().ok().map(|v| v.trim().to_string()))
            .filter(|v| !v.is_empty())
    };

    loop {
        match r.read_event() {
            Err(e) => return Err(anyhow!("the feed is not valid XML: {e}")),
            Ok(Event::Eof) => break,
            Ok(ev @ (Event::Start(_) | Event::Empty(_))) => {
                let empty = matches!(ev, Event::Empty(_));
                let (Event::Start(e) | Event::Empty(e)) = ev else { unreachable!() };
                let name = String::from_utf8_lossy(e.name().as_ref()).to_lowercase();
                if name == "rss" || name == "channel" {
                    saw_rss = true;
                }
                match name.as_str() {
                    "item" => ep = Some(Episode::default()),
                    "enclosure" => {
                        if let Some(ep) = ep.as_mut() {
                            if ep.audio_url.is_empty() {
                                ep.audio_url = attr(&e, b"url").unwrap_or_default();
                                ep.audio_type = attr(&e, b"type");
                                ep.size = attr(&e, b"length").and_then(|v| v.parse().ok()).filter(|n: &i64| *n > 0);
                            }
                        }
                    }
                    "itunes:image" => {
                        if let Some(href) = attr(&e, b"href") {
                            match ep.as_mut() {
                                Some(ep) => ep.image = Some(href),
                                None => show.image = Some(href),
                            }
                        }
                    }
                    _ => {}
                }
                text.clear();
                // An empty element has no end tag, so it is not a parent.
                if !empty {
                    path.push(name);
                }
            }
            Ok(Event::Text(t)) => match t.unescape() {
                Ok(s) => text.push_str(&s),
                // HTML entities XML doesn't know (&nbsp;…): keep the raw text.
                Err(_) => text.push_str(&String::from_utf8_lossy(&t)),
            },
            Ok(Event::CData(c)) => text.push_str(&String::from_utf8_lossy(&c.into_inner())),
            Ok(Event::End(e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).to_lowercase();
                // Pop back to this element (tolerating badly nested feeds).
                if let Some(i) = path.iter().rposition(|p| *p == name) {
                    path.truncate(i);
                }
                let parent = path.last().map(String::as_str).unwrap_or("");
                let value = text.trim().to_string();
                text.clear();
                if name == "item" {
                    if let Some(mut done) = ep.take() {
                        if !done.audio_url.is_empty() {
                            if done.guid.is_empty() {
                                done.guid = done.audio_url.clone();
                            }
                            if done.title.is_empty() {
                                done.title = "Episode".into();
                            }
                            show.episodes.push(done);
                        }
                    }
                    continue;
                }
                if value.is_empty() {
                    continue;
                }
                match (ep.as_mut(), name.as_str(), parent) {
                    (Some(ep), "title", "item") => ep.title = value,
                    (Some(ep), "guid", "item") => ep.guid = value,
                    (Some(ep), "pubdate", "item") => ep.published = parse_date(&value),
                    (Some(ep), "itunes:duration", _) => ep.duration = parse_duration(&value),
                    (Some(ep), "description" | "itunes:summary" | "content:encoded", "item") => {
                        if ep.description.is_none() || name == "description" {
                            let t = plain(&value);
                            ep.description = Some(t.chars().take(2000).collect());
                        }
                    }
                    (None, "title", "channel") => show.title = value,
                    (None, "itunes:author", "channel") => show.author = Some(value),
                    (None, "description" | "itunes:summary", "channel") => {
                        if show.description.is_none() {
                            show.description = Some(plain(&value).chars().take(2000).collect());
                        }
                    }
                    (None, "url", "image") => {
                        if show.image.is_none() {
                            show.image = Some(value);
                        }
                    }
                    (None, "itunes:new-feed-url", _) => show.moved_to = Some(value),
                    _ => {}
                }
            }
            _ => {}
        }
    }
    if !saw_rss {
        return Err(anyhow!("that address is not a podcast feed"));
    }
    Ok(show)
}

pub async fn fetch(url: &str) -> Result<Show> {
    let resp = client()?.get(url).send().await.context("could not reach the podcast's feed")?;
    if !resp.status().is_success() {
        return Err(anyhow!("the feed answered {}", resp.status()));
    }
    let body = resp.text().await?;
    parse(&body)
}

#[derive(Serialize, Clone)]
pub struct Found {
    pub title: String,
    pub author: Option<String>,
    pub image: Option<String>,
    pub feed_url: String,
    pub episodes: Option<i64>,
    pub genre: Option<String>,
}

/// Search Apple's podcast directory (free, no account) by name.
pub async fn search(term: &str) -> Result<Vec<Found>> {
    let q = percent_encoding::utf8_percent_encode(term.trim(), percent_encoding::NON_ALPHANUMERIC).to_string();
    let url = format!("https://itunes.apple.com/search?media=podcast&entity=podcast&limit=25&term={q}");
    let body = client()?.get(url).send().await.context("could not reach the podcast directory")?.text().await?;
    let v: serde_json::Value = serde_json::from_str(&body).context("the podcast directory sent something unexpected")?;
    Ok(v["results"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| {
            Some(Found {
                title: r["collectionName"].as_str().or_else(|| r["trackName"].as_str())?.to_string(),
                author: r["artistName"].as_str().map(str::to_string),
                image: r["artworkUrl600"].as_str().or_else(|| r["artworkUrl100"].as_str()).map(str::to_string),
                feed_url: r["feedUrl"].as_str()?.to_string(),
                episodes: r["trackCount"].as_i64(),
                genre: r["primaryGenreName"].as_str().map(str::to_string),
            })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_and_durations() {
        assert_eq!(parse_date("Thu, 01 Jan 1970 00:00:00 +0000"), Some(0));
        assert_eq!(parse_date("Thu, 01 Jan 1970 01:00:00 +0100"), Some(0));
        assert_eq!(parse_date("Tue, 25 Nov 2025 08:00:00 GMT"), Some(1_764_057_600));
        assert_eq!(parse_date("2025-11-25T08:00:00Z"), Some(1_764_057_600));
        assert_eq!(parse_duration("1:02:03"), Some(3723));
        assert_eq!(parse_duration("62:03"), Some(3723));
        assert_eq!(parse_duration("3723"), Some(3723));
        assert_eq!(parse_duration(""), None);
    }

    #[test]
    fn reads_a_feed() {
        let xml = r#"<?xml version="1.0"?>
<rss version="2.0" xmlns:itunes="http://www.itunes.com/dtds/podcast-1.0.dtd">
<channel>
  <title><![CDATA[My Show & Co]]></title>
  <itunes:author>Someone</itunes:author>
  <itunes:image href="https://ex.com/show.jpg"/>
  <description>About &lt;b&gt;it&lt;/b&gt;</description>
  <item>
    <title>Ep 2</title>
    <guid isPermaLink="false">abc-2</guid>
    <pubDate>Tue, 25 Nov 2025 08:00:00 GMT</pubDate>
    <itunes:duration>1:02:03</itunes:duration>
    <enclosure url="https://ex.com/2.mp3" length="1234" type="audio/mpeg"/>
    <description><![CDATA[<p>Notes</p>]]></description>
  </item>
  <item>
    <title>No audio</title>
  </item>
</channel>
</rss>"#;
        let s = parse(xml).unwrap();
        assert_eq!(s.title, "My Show & Co");
        assert_eq!(s.author.as_deref(), Some("Someone"));
        assert_eq!(s.image.as_deref(), Some("https://ex.com/show.jpg"));
        assert_eq!(s.description.as_deref(), Some("About it"));
        assert_eq!(s.episodes.len(), 1);
        let e = &s.episodes[0];
        assert_eq!(e.title, "Ep 2");
        assert_eq!(e.guid, "abc-2");
        assert_eq!(e.duration, Some(3723));
        assert_eq!(e.size, Some(1234));
        assert_eq!(e.audio_url, "https://ex.com/2.mp3");
        assert_eq!(e.description.as_deref(), Some("Notes"));
        assert_eq!(e.published, Some(1_764_057_600));
    }
}
