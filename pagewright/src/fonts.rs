//! Fonts installed on this computer, for text the person adds.
use crate::engine::{Family, Style};
use anyhow::{anyhow, bail, Result};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

pub struct SysFont {
    pub name: String,
    key: String,
    /// regular, bold, italic, bold italic
    files: [Option<PathBuf>; 4],
}
/// Drawn to the same widths as Calibri, for computers that have neither
pub const CARLITO: [&[u8]; 4] = [
    include_bytes!("../assets/fonts/Carlito-Regular.ttf"),
    include_bytes!("../assets/fonts/Carlito-Bold.ttf"),
    include_bytes!("../assets/fonts/Carlito-Italic.ttf"),
    include_bytes!("../assets/fonts/Carlito-BoldItalic.ttf"),
];
const INSIDE: &str = "inside:Carlito";
static LIST: OnceLock<Vec<SysFont>> = OnceLock::new();
pub const BUILT_IN: [(Family, &str); 3] = [(Family::Sans, "Helvetica"), (Family::Serif, "Times"), (Family::Mono, "Courier")];
const BIGGEST: u64 = 8 << 20;

/// Looks through every installed font once. Takes a moment, so the window does it in the background.
pub fn load() -> &'static [SysFont] {
    LIST.get_or_init(|| {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        let mut all: BTreeMap<String, [Option<PathBuf>; 4]> = BTreeMap::new();
        for f in db.faces() {
            let (fontdb::Source::File(p) | fontdb::Source::SharedFile(p, _)) = &f.source else { continue };
            // PDF text needs plain TrueType outlines.
            let ttf = p.extension().is_some_and(|e| e.eq_ignore_ascii_case("ttf")) && std::fs::metadata(p).is_ok_and(|m| m.len() < BIGGEST);
            let Some((name, _)) = f.families.first() else { continue };
            let slot = (f.weight.0 >= 600) as usize + 2 * (f.style != fontdb::Style::Normal) as usize;
            if !ttf || name.starts_with('.') || f.stretch != fontdb::Stretch::Normal || !matches!(f.weight.0, 400 | 700) {
                continue;
            }
            let usable = db.with_face_data(f.id, |d, i| {
                ttf_parser::Face::parse(d, i).is_ok_and(|t| t.tables().glyf.is_some() && t.permissions() != Some(ttf_parser::Permissions::Restricted) && t.is_outline_embedding_allowed() && "Aa1".chars().all(|c| t.glyph_index(c).is_some()))
            });
            if usable == Some(true) {
                all.entry(name.clone()).or_default()[slot].get_or_insert(p.clone());
            }
        }
        all.entry("Carlito".into()).or_insert_with(|| std::array::from_fn(|k| Some(format!("{INSIDE}{k}").into())));
        let mut v: Vec<SysFont> = all.into_iter().filter(|f| !BUILT_IN.iter().any(|b| b.1.eq_ignore_ascii_case(&f.0))).map(|(name, files)| SysFont { key: key(&name), name, files }).collect();
        v.sort_by_key(|f| f.name.to_lowercase());
        v.truncate(60_000);
        v
    })
}
/// The list, if it has been loaded.
pub fn ready() -> &'static [SysFont] {
    LIST.get().map(Vec::as_slice).unwrap_or(&[])
}
pub fn name(f: Family) -> &'static str {
    match f {
        Family::System(n) => ready().get(n as usize).map(|f| f.name.as_str()).unwrap_or("Helvetica"),
        f => BUILT_IN.iter().find(|b| b.0 == f).map(|b| b.1).unwrap_or("Helvetica"),
    }
}
pub fn by_name(n: &str) -> Result<Family> {
    let n = n.trim();
    if let Some(b) = BUILT_IN.iter().find(|b| n.is_empty() || b.1.eq_ignore_ascii_case(n)) {
        return Ok(b.0);
    }
    load().iter().position(|f| f.name.eq_ignore_ascii_case(n)).map(|i| Family::System(i as u16)).ok_or_else(|| anyhow!("The font “{n}” is not installed, or can’t be used in a PDF."))
}
fn key(n: &str) -> String {
    n.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase()
}
/// The installed font a PDF's own font came from, e.g. "ABCDEF+Calibri-Bold".
pub fn matching(pdf_name: &str) -> Option<Family> {
    let n = pdf_name.split_once('+').map(|x| x.1).unwrap_or(pdf_name);
    let mut k = key(n.split(['-', ',']).next()?);
    for end in ["psmt", "mt", "ps"] {
        if let Some(s) = k.strip_suffix(end) {
            k = s.to_string();
            break;
        }
    }
    if k.is_empty() || ["helvetica", "times", "courier"].contains(&k.as_str()) {
        return None;
    }
    // Same letter widths, drawn to stand in for fonts that only come with Windows or Office.
    let twin = match k.as_str() { "calibri" => "carlito", "cambria" => "caladea", _ => "" };
    ready().iter().position(|f| f.key == k).or_else(|| ready().iter().position(|f| f.key == twin)).map(|i| Family::System(i as u16))
}
/// A font file for as long as the program runs. Mapped, so only the parts that are used take memory.
/// Package managers put a new file in place of the old one, which leaves this one intact.
pub fn open(p: &std::path::Path) -> std::io::Result<&'static [u8]> {
    let f = std::fs::File::open(p)?;
    Ok(Box::leak(Box::new(unsafe { memmap2::Mmap::map(&f)? })))
}
/// Font file for a style, falling back to a lighter or upright cut when there is no exact one.
pub fn data(st: &Style) -> Result<&'static [u8]> {
    static CACHE: Mutex<Option<HashMap<PathBuf, &'static [u8]>>> = Mutex::new(None);
    let Family::System(n) = st.family else { bail!("Not an installed font.") };
    let f = ready().get(n as usize).ok_or_else(|| anyhow!("That font is not available."))?;
    let (b, i) = (st.bold as usize, 2 * st.italic as usize);
    let p = [b + i, i, b, 0, 1, 2, 3].iter().find_map(|k| f.files[*k].as_ref()).ok_or_else(|| anyhow!("That font is not available."))?;
    if let Some(k) = p.to_str().and_then(|p| p.strip_prefix(INSIDE)).and_then(|k| k.parse::<usize>().ok()) {
        return Ok(CARLITO[k]);
    }
    let mut c = CACHE.lock().unwrap();
    let c = c.get_or_insert_with(HashMap::new);
    if let Some(d) = c.get(p) {
        return Ok(d);
    }
    let d: &'static [u8] = open(p)?;
    c.insert(p.clone(), d);
    Ok(d)
}
/// The first character this font cannot draw.
pub fn lacks(st: &Style, text: &str) -> Option<char> {
    if !matches!(st.family, Family::System(_)) {
        return None;
    }
    let face = ttf_parser::Face::parse(data(st).ok()?, 0).ok()?;
    text.chars().find(|c| !c.is_whitespace() && face.glyph_index(*c).is_none())
}
