//! Spell check with the built-in English dictionary, or any Hunspell one installed on Linux.
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Mutex;

struct Book {
    lang: String,
    dict: spellbook::Dictionary,
    mine: BTreeSet<String>,
}
static BOOK: Mutex<Option<Book>> = Mutex::new(None);

fn own_words() -> PathBuf {
    dirs::config_dir().unwrap_or_else(std::env::temp_dir).join("pagewright").join("words.txt")
}
fn folders() -> Vec<PathBuf> {
    ["/usr/share/hunspell", "/usr/share/myspell", "/usr/share/myspell/dicts"].iter().map(PathBuf::from).collect()
}
/// Language codes that can be used; the first is built in.
pub fn languages() -> Vec<String> {
    let mut v: BTreeSet<String> = folders().iter().filter_map(|d| std::fs::read_dir(d).ok()).flatten().flatten().filter_map(|e| {
        let p = e.path();
        (p.extension()? == "dic" && p.with_extension("aff").exists()).then(|| p.file_stem().map(|s| s.to_string_lossy().into_owned()))?
    }).collect();
    v.remove("en_US");
    ["en_US".to_string()].into_iter().chain(v).collect()
}
static LANG: Mutex<String> = Mutex::new(String::new());
/// The dictionary takes memory, so it is only read once something is typed or checked.
pub fn set(lang: &str) {
    *LANG.lock().unwrap() = lang.into();
}
fn wake() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let l = LANG.lock().unwrap().clone();
        if !l.is_empty() { std::thread::spawn(move || load(&l)); }
    });
}
pub fn ready() {
    let l = LANG.lock().unwrap().clone();
    load(if l.is_empty() { "en_US" } else { &l });
}
/// Slow the first time (a fraction of a second), so call it from a thread early on.
pub fn load(lang: &str) {
    set(lang);
    let mut b = BOOK.lock().unwrap_or_else(|e| e.into_inner());
    if b.as_ref().is_some_and(|b| b.lang == lang) {
        return;
    }
    let read = |p: PathBuf| std::fs::read(p).ok().map(|b| String::from_utf8(b).unwrap_or_else(|e| e.into_bytes().iter().map(|c| *c as char).collect()));
    let found = if lang == "en_US" || lang.contains(['/', '\\']) { None } else { folders().into_iter().find_map(|d| spellbook::Dictionary::new(&read(d.join(format!("{lang}.aff")))?, &read(d.join(format!("{lang}.dic")))?).ok()) };
    let dict = found.or_else(|| spellbook::Dictionary::new(include_str!("../assets/dict/en_US.aff"), include_str!("../assets/dict/en_US.dic")).ok());
    let mine = std::fs::read_to_string(own_words()).unwrap_or_default().lines().map(|l| l.trim().to_lowercase()).filter(|l| !l.is_empty()).collect();
    *b = dict.map(|dict| Book { lang: lang.into(), dict, mine });
}
/// Byte ranges of words that look misspelled. Empty until a dictionary is loaded.
pub fn wrong(text: &str) -> Vec<std::ops::Range<usize>> {
    let Ok(b) = BOOK.try_lock() else { return vec![] };
    let Some(b) = b.as_ref() else { wake(); return vec![] };
    let (mut out, mut start) = (vec![], None);
    for (i, c) in text.char_indices().chain([(text.len(), ' ')]) {
        if c.is_alphanumeric() || matches!(c, '\'' | '’' | '@' | '/' | '_' | '.' | '\u{ad}') {
            start.get_or_insert(i);
        } else if let Some(s) = start.take() {
            let raw = &text[s..i];
            let w = raw.trim_matches(['\'', '’', '.', '/', '_']);
            let at = s + raw.find(w).unwrap_or(0);
            // Codes, addresses, initials and single letters are not words.
            let skip = w.chars().count() < 2 || w.chars().any(crate::script::complex) || w.contains(['@', '/', '_', '.']) || w.chars().any(|c| c.is_numeric()) || (w.chars().count() < 6 && w.chars().all(|c| c.is_uppercase()));
            let plain = w.replace('’', "'").replace('\u{ad}', "");
            if !skip && !b.mine.contains(&plain.to_lowercase()) && !b.dict.check(&plain) {
                out.push(at..at + w.len());
            }
        }
    }
    out
}
pub fn suggest(word: &str) -> Vec<String> {
    let b = BOOK.lock().unwrap_or_else(|e| e.into_inner());
    let mut v = vec![];
    if let Some(b) = b.as_ref() {
        b.dict.suggest(&word.replace('’', "'"), &mut v);
    }
    v.truncate(6);
    v
}
/// Remember a word as correct. `keep` writes it down for next time.
pub fn learn(word: &str, keep: bool) {
    let mut b = BOOK.lock().unwrap_or_else(|e| e.into_inner());
    let w = word.replace('’', "'").to_lowercase();
    if let Some(b) = b.as_mut() {
        b.mine.insert(w.clone());
    }
    if keep {
        let mut all: BTreeSet<String> = std::fs::read_to_string(own_words()).unwrap_or_default().lines().map(String::from).collect();
        all.insert(w);
        let _ = std::fs::create_dir_all(own_words().parent().unwrap());
        let _ = crate::tools::write_atomic(&own_words(), all.into_iter().collect::<Vec<_>>().join("\n").as_bytes());
    }
}
