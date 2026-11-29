//! An AO3 work's rating and fandoms, read from the preface page that AO3
//! puts at the front of every EPUB it makes:
//!
//! <dl class="tags"><dt>Rating:</dt><dd><a>Explicit</a></dd>
//!                  <dt>Fandom:</dt><dd><a>…</a>, <a>…</a></dd> …</dl>
//!
//! Stories saved from FanFiction.net or Wattpad (with FanFicFare and similar
//! tools) carry the same kind of details on a title page instead, as
//! "Label: value" lines ("Rating: T", "Category: Naruto", "Status:
//! Completed"), and the story's address in the OPF (dc:source). Those are
//! read too.
//!
//! Used to hide Explicit works on request, to group the library by fandom,
//! and for "Open on the site".

use scraper::{ElementRef, Html, Selector};
use std::io::Read;
use std::path::Path;

#[derive(Debug, Default, PartialEq)]
pub struct Meta {
    pub rating: Option<String>,
    pub fandoms: Vec<String>,
    /// The story's address on its site.
    pub source: Option<String>,
    /// "Complete" or "In progress", when the page says.
    pub status: Option<String>,
}

/// A story site's address in an EPUB's OPF (dc:source, or an identifier
/// that is a web address).
pub fn source_from_opf(opf: &str) -> Option<String> {
    let doc = Html::parse_document(opf);
    for sel in ["dc\\:source", "source", "dc\\:identifier", "identifier"] {
        let Ok(sel) = Selector::parse(sel) else { continue };
        for el in doc.select(&sel) {
            let t = words(el);
            let t = t.trim().trim_start_matches("url:");
            if (t.starts_with("http://") || t.starts_with("https://")) && is_story_site(t) {
                return Some(t.to_string());
            }
        }
    }
    None
}

pub fn is_story_site(url: &str) -> bool {
    ["fanfiction.net", "fictionpress.com", "wattpad.com", "archiveofourown.org"].iter().any(|h| url.contains(h))
}

/// Normalise a status word.
fn status_of(v: &str) -> Option<String> {
    let l = v.to_lowercase();
    if l.starts_with("complete") {
        Some("Complete".into())
    } else if l.contains("progress") || l.starts_with("ongoing") || l.starts_with("incomplete") {
        Some("In progress".into())
    } else {
        None
    }
}

/// "Label: value" lines from a title page (FanFicFare and the like).
pub fn from_title_page(html: &str) -> Meta {
    // Lines: break at <br>, paragraphs and divs, then read the text.
    let mut flat = String::with_capacity(html.len());
    let mut i = 0;
    let b = html.as_bytes();
    while i < b.len() {
        if b[i] == b'<' {
            // ASCII-only lowering keeps byte positions the same.
            let rest: String = html[i..].chars().take(6).collect::<String>().to_ascii_lowercase();
            if rest.starts_with("<br") || rest.starts_with("</p") || rest.starts_with("</div") || rest.starts_with("</li") || rest.starts_with("</dd") || rest.starts_with("</tr") {
                flat.push('\n');
            }
            match html[i..].find('>') {
                Some(j) => i += j + 1,
                None => break,
            }
            continue;
        }
        let ch = html[i..].chars().next().unwrap_or(' ');
        flat.push(ch);
        i += ch.len_utf8();
    }
    let flat = flat.replace("&amp;", "&").replace("&nbsp;", " ").replace("&#39;", "'").replace("&quot;", "\"");
    let mut m = Meta::default();
    for line in flat.lines() {
        let Some((label, value)) = line.split_once(':') else { continue };
        let label = label.trim().to_lowercase();
        let value = value.trim();
        if value.is_empty() || label.len() > 20 {
            continue;
        }
        match label.as_str() {
            "rating" | "rated" => {
                if m.rating.is_none() {
                    m.rating = Some(value.trim_start_matches("Fiction ").to_string());
                }
            }
            "category" | "categories" | "fandom" | "fandoms" => {
                if m.fandoms.is_empty() {
                    m.fandoms = value.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
                }
            }
            "status" => m.status = m.status.take().or_else(|| status_of(value)),
            "source" | "story url" | "url" => {
                if m.source.is_none() && value.contains("http") {
                    let url = value[value.find("http").unwrap_or(0)..].split_whitespace().next().unwrap_or("");
                    if is_story_site(url) {
                        m.source = Some(url.to_string());
                    }
                }
            }
            _ => {}
        }
    }
    m
}

fn words(el: ElementRef) -> String {
    el.text().collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Read the tag list from a preface page's HTML.
pub fn from_html(html: &str) -> Meta {
    let doc = Html::parse_document(html);
    let dt = Selector::parse("dt").expect("selector");
    let a = Selector::parse("a").expect("selector");
    let mut meta = Meta::default();
    for term in doc.select(&dt) {
        let label = words(term).trim_end_matches(':').trim().to_lowercase();
        // The <dd> that follows this <dt>.
        let Some(dd) = term.next_siblings().filter_map(ElementRef::wrap).find(|e| e.value().name() == "dd") else {
            continue;
        };
        let values: Vec<String> = {
            let links: Vec<String> = dd.select(&a).map(words).filter(|s| !s.is_empty()).collect();
            if links.is_empty() {
                words(dd).split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
            } else {
                links
            }
        };
        match label.as_str() {
            "rating" | "ratings" => meta.rating = values.into_iter().next(),
            "fandom" | "fandoms" => meta.fandoms = values,
            _ => {}
        }
    }
    meta
}

/// Look through the first pages of an EPUB for AO3's preface.
pub fn from_epub(path: &Path) -> Meta {
    let Ok(file) = std::fs::File::open(path) else { return Meta::default() };
    let Ok(mut zip) = zip::ZipArchive::new(file) else { return Meta::default() };
    // The story's address, from the OPF.
    let opf_name = zip
        .file_names()
        .find(|n| n.to_lowercase().ends_with(".opf"))
        .map(str::to_string);
    let source = opf_name.and_then(|n| {
            let mut f = zip.by_name(&n).ok()?;
            let mut s = String::new();
            f.read_to_string(&mut s).ok()?;
            source_from_opf(&s)
        });
    let mut m = from_pages(&mut zip);
    if m.source.is_none() {
        m.source = source;
    }
    m
}

fn from_pages(zip: &mut zip::ZipArchive<std::fs::File>) -> Meta {
    let mut names: Vec<String> = zip
        .file_names()
        .filter(|n| {
            let l = n.to_lowercase();
            l.ends_with(".xhtml") || l.ends_with(".html") || l.ends_with(".htm")
        })
        .map(str::to_string)
        .collect();
    // AO3 calls it "preface.xhtml", FanFicFare "title_page.xhtml"; try
    // those first, then the first few pages.
    names.sort_by_key(|n| {
        let l = n.to_lowercase();
        (!(l.contains("preface") || l.contains("title")), n.clone())
    });
    for name in names.into_iter().take(5) {
        let Ok(mut f) = zip.by_name(&name) else { continue };
        if f.size() > 2 * 1024 * 1024 {
            continue;
        }
        let mut html = String::new();
        if f.read_to_string(&mut html).is_err()
            || !["Rating", "Fandom", "Category", "Status", "Rated"].iter().any(|w| html.contains(w))
        {
            continue;
        }
        // AO3's tag list first; otherwise a "Label: value" title page.
        let mut m = from_html(&html);
        let lines = from_title_page(&html);
        if m.rating.is_none() && m.fandoms.is_empty() {
            m = lines;
        } else {
            m.source = lines.source;
            m.status = lines.status;
        }
        if m.rating.is_some() || !m.fandoms.is_empty() || m.source.is_some() {
            return m;
        }
    }
    Meta::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_ao3_preface() {
        let html = r#"<html><body><div class="meta"><dl class="tags">
          <dt class="rating">Rating:</dt><dd class="rating"><a href="x">Explicit</a></dd>
          <dt class="warning">Archive Warning:</dt><dd><a>No Archive Warnings Apply</a></dd>
          <dt class="fandom">Fandoms:</dt><dd class="fandom"><a>Good Omens (TV)</a>, <a>Good Omens - Neil Gaiman &amp; Terry Pratchett</a></dd>
        </dl></div></body></html>"#;
        let m = from_html(html);
        assert_eq!(m.rating.as_deref(), Some("Explicit"));
        assert_eq!(m.fandoms, vec!["Good Omens (TV)".to_string(), "Good Omens - Neil Gaiman & Terry Pratchett".to_string()]);
    }

    #[test]
    fn reads_a_fanficfare_title_page() {
        let html = r#"<html><body><h3><a href="https://www.fanfiction.net/s/1234567/1/">A Story</a> by Someone</h3>
          <div><b>Category:</b> Harry Potter<br />
          <b>Rating:</b> Fiction T<br />
          <b>Status:</b> In-Progress<br />
          <b>Source:</b> <a href="https://www.fanfiction.net/s/1234567/1/">https://www.fanfiction.net/s/1234567/1/</a><br/>
          <b>Words:</b> 12,000</div></body></html>"#;
        let m = from_title_page(html);
        assert_eq!(m.rating.as_deref(), Some("T"));
        assert_eq!(m.fandoms, vec!["Harry Potter".to_string()]);
        assert_eq!(m.status.as_deref(), Some("In progress"));
        assert_eq!(m.source.as_deref(), Some("https://www.fanfiction.net/s/1234567/1/"));
    }

    #[test]
    fn source_in_the_opf() {
        let opf = r#"<package><metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
          <dc:identifier>urn:uuid:1</dc:identifier>
          <dc:source>https://www.wattpad.com/story/123-a-title</dc:source></metadata></package>"#;
        assert_eq!(source_from_opf(opf).as_deref(), Some("https://www.wattpad.com/story/123-a-title"));
    }

    #[test]
    fn other_books_have_nothing() {
        assert_eq!(from_html("<p>Chapter one</p>"), Meta::default());
    }
}
