//! Story links: stories she keeps on FanFiction.net, Wattpad and other sites
//! that FicShelf can't download. She pastes a link; FicShelf keeps it with
//! a title, her status, tags and notes, and opens it on the site. Nothing
//! is fetched from the site: the title comes from the link itself (both
//! sites put it there), and she can change it.

#[cfg_attr(not(nodeps), derive(serde::Serialize))]
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Parsed {
    /// "fanfiction.net", "fictionpress.com", "wattpad.com", or the host.
    pub site: String,
    /// The address kept: one per story (chapter numbers taken out).
    pub url: String,
    pub title: String,
    /// The chapter the link pointed at (FanFiction.net), if past the first.
    pub chapter: Option<i64>,
}

fn host_of(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let host = rest.split(['/', '?', '#']).next()?.to_ascii_lowercase();
    let host = host.rsplit_once('@').map(|(_, h)| h.to_string()).unwrap_or(host);
    let host = host.split(':').next()?.to_string();
    Some(host.trim_start_matches("www.").trim_start_matches("m.").to_string())
}

/// "Story-Title" or "123-the-title" → "Story Title" / "The Title".
fn words_of(slug: &str) -> String {
    let decoded = slug.replace("%20", " ").replace(['-', '_', '+'], " ");
    decoded
        .split_whitespace()
        .map(|w| {
            let mut c = w.chars();
            match c.next() {
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn parse(link: &str) -> Option<Parsed> {
    let link = link.trim();
    if !(link.starts_with("http://") || link.starts_with("https://")) {
        return None;
    }
    let host = host_of(link)?;
    let path = link.split_once("://")?.1.split_once('/').map(|(_, p)| p).unwrap_or("");
    let path = path.split(['?', '#']).next().unwrap_or("");
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    match host.as_str() {
        // /s/<id>/<chapter>/<Title>
        "fanfiction.net" | "fictionpress.com" => {
            if parts.first() != Some(&"s") {
                return Some(Parsed { site: host.clone(), url: link.to_string(), title: host, chapter: None });
            }
            let id = parts.get(1).filter(|p| p.chars().all(|c| c.is_ascii_digit()))?;
            let chapter = parts.get(2).and_then(|c| c.parse::<i64>().ok()).filter(|c| *c > 1);
            let title = parts.get(3).map(|t| words_of(t)).filter(|t| !t.is_empty()).unwrap_or_else(|| format!("Story {id}"));
            Some(Parsed { url: format!("https://www.{host}/s/{id}/1/"), site: host, title, chapter })
        }
        // /story/<id>-<title>, or a part: /<id>-<part-title>
        "wattpad.com" => {
            if parts.first() == Some(&"story") {
                let slug = parts.get(1)?;
                let (id, rest) = slug.split_once('-').unwrap_or((slug, ""));
                let title = if rest.is_empty() { format!("Story {id}") } else { words_of(rest) };
                return Some(Parsed { url: format!("https://www.wattpad.com/story/{slug}"), site: host, title, chapter: None });
            }
            let slug = parts.first()?;
            let (_, rest) = slug.split_once('-').unwrap_or((slug, ""));
            let title = if rest.is_empty() { "Wattpad story".to_string() } else { words_of(rest) };
            Some(Parsed { url: format!("https://www.wattpad.com/{slug}"), site: host, title, chapter: None })
        }
        _ => {
            let title = parts.last().map(|t| words_of(t.trim_end_matches(".html"))).filter(|t| !t.is_empty()).unwrap_or_else(|| host.clone());
            Some(Parsed { site: host, url: link.to_string(), title, chapter: None })
        }
    }
}

/// The address to open: on FanFiction.net, at the chapter she reached.
pub fn open_url(url: &str, chapter: Option<i64>) -> String {
    match (url.find("/s/"), chapter.filter(|c| *c > 1)) {
        (Some(i), Some(ch)) if url.contains("fanfiction.net") || url.contains("fictionpress.com") => {
            let rest = &url[i + 3..];
            let id = rest.split('/').next().unwrap_or("");
            format!("{}/s/{id}/{ch}/", &url[..i])
        }
        _ => url.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fanfiction_links() {
        let p = parse("https://m.fanfiction.net/s/1234567/12/A-Story-of-Things").unwrap();
        assert_eq!(p.site, "fanfiction.net");
        assert_eq!(p.url, "https://www.fanfiction.net/s/1234567/1/");
        assert_eq!(p.title, "A Story Of Things");
        assert_eq!(p.chapter, Some(12));
        assert_eq!(open_url(&p.url, Some(12)), "https://www.fanfiction.net/s/1234567/12/");
        assert_eq!(open_url(&p.url, None), "https://www.fanfiction.net/s/1234567/1/");
        let short = parse("https://www.fanfiction.net/s/7654321").unwrap();
        assert_eq!(short.title, "Story 7654321");
        assert_eq!(short.chapter, None);
    }

    #[test]
    fn wattpad_links() {
        let p = parse("https://www.wattpad.com/story/123456789-the-long-night?utm_source=x").unwrap();
        assert_eq!(p.site, "wattpad.com");
        assert_eq!(p.url, "https://www.wattpad.com/story/123456789-the-long-night");
        assert_eq!(p.title, "The Long Night");
        let part = parse("https://www.wattpad.com/987654321-chapter-one").unwrap();
        assert_eq!(part.title, "Chapter One");
    }

    #[test]
    fn other_links() {
        let p = parse("https://example.org/fics/my-fic.html").unwrap();
        assert_eq!(p.site, "example.org");
        assert_eq!(p.title, "My Fic");
        assert!(parse("not a link").is_none());
    }
}
