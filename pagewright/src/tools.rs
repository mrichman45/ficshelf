//! The toolbox: each tool takes files and options and writes new files. Originals are never changed.
use crate::engine::*;
use crate::geom::*;
use crate::{export, surgery};
use anyhow::{anyhow, bail, Context, Result};
use image::{DynamicImage, ImageDecoder, RgbImage};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq)]
pub enum Opt {
    /// key, label, default, choices (value, label)
    Choice(&'static str, &'static str, &'static [(&'static str, &'static str)]),
    Text(&'static str, &'static str, &'static str, &'static str),
    Num(&'static str, &'static str, f64, f64, f64),
    Pass(&'static str, &'static str),
    /// key, label, extension
    File(&'static str, &'static str, &'static [&'static str]),
    Font(&'static str, &'static str),
    Color(&'static str, &'static str, &'static str),
    Folder(&'static str, &'static str),
    /// A list of tools with their settings, as text
    Steps(&'static str),
}
#[derive(Clone, Copy, PartialEq)]
pub enum Takes {
    /// Any number of PDFs, combined into one result
    Pdfs,
    /// Any number of PDFs, each handled separately
    EachPdf,
    TwoPdfs,
    Images,
    Office,
    /// Files of any kind
    Any,
    Nothing,
}
#[derive(Clone, Copy, PartialEq)]
pub struct Tool {
    pub id: &'static str,
    pub name: &'static str,
    pub about: &'static str,
    pub group: usize,
    pub takes: Takes,
    pub opts: &'static [Opt],
}
pub const GROUPS: [&str; 5] = ["Organize", "Optimize", "Convert to PDF", "Convert from PDF", "Finish and protect"];
pub const IMG_EXT: &[&str] = &["jpg", "jpeg", "png", "webp", "bmp", "gif", "tif", "tiff", "heic", "heif", "psd"];
pub const OFFICE_EXT: &[&str] = &[
    "doc", "docx", "docm", "dot", "dotx", "odt", "ott", "fodt", "rtf", "txt", "wps", "wpd", "pages", "xls", "xlsx", "xlsm", "xlsb", "xltx", "ods", "ots", "fods", "csv", "tsv", "numbers", "ppt", "pptx", "pptm", "pps",
    "ppsx", "odp", "otp", "fodp", "key", "odg", "fodg", "vsd", "vsdx", "pub", "svg", "epub", "html", "htm",
    "md", "markdown", "json", "eml", "msg", "mobi", "azw", "azw3", "prc", "cbz", "djvu", "djv", "xps", "oxps", "hwp", "zip",
];

const FONT: Opt = Opt::Font("font", "Font");
const LOOK: Opt = Opt::Choice("look", "Font Style", &[("regular", "Regular"), ("bold", "Bold"), ("italic", "Italic"), ("bolditalic", "Bold Italic")]);
const LOOK_BOLD: Opt = Opt::Choice("look", "Font Style", &[("bold", "Bold"), ("regular", "Regular"), ("italic", "Italic"), ("bolditalic", "Bold Italic")]);
pub const PAGES: Opt = Opt::Text("pages", "Page Range", "", "All pages, or e.g. 1-3, 7, 10-");
const SHEET: Opt = Opt::Choice("sheet", "Paper", &[("letter", "Letter"), ("a4", "A4"), ("legal", "Legal"), ("a3", "A3"), ("a5", "A5")]);
/// Paper sizes: key, name, width and height in points
pub const PAPER: &[(&str, &str, f64, f64)] = &[
    ("letter", "Letter (8.5 × 11 in)", 612., 792.), ("legal", "Legal (8.5 × 14 in)", 612., 1008.), ("tabloid", "Tabloid (11 × 17 in)", 792., 1224.), ("half", "Half letter (5.5 × 8.5 in)", 396., 612.),
    ("executive", "Executive (7.25 × 10.5 in)", 522., 756.), ("folio", "Folio (8.5 × 13 in)", 612., 936.),
    ("a2", "A2 (420 × 594 mm)", 1190.55, 1683.78), ("a3", "A3 (297 × 420 mm)", 841.89, 1190.55), ("a4", "A4 (210 × 297 mm)", 595.28, 841.89), ("a5", "A5 (148 × 210 mm)", 419.53, 595.28), ("a6", "A6 (105 × 148 mm)", 297.64, 419.53),
    ("b4", "B4 (250 × 353 mm)", 708.66, 1000.63), ("b5", "B5 (176 × 250 mm)", 498.9, 708.66), ("photo4", "Photo (4 × 6 in)", 288., 432.), ("photo5", "Photo (5 × 7 in)", 360., 504.), ("photo8", "Photo (8 × 10 in)", 576., 720.),
];
pub const TOOLS: &[Tool] = &[
    Tool { id: "merge", name: "Merge PDF", about: "Join files in any order", group: 0, takes: Takes::Pdfs, opts: &[] },
    Tool { id: "split", name: "Split PDF", about: "One file into several", group: 0, takes: Takes::EachPdf, opts: &[
        Opt::Choice("mode", "Split", &[("every", "Every So Many Pages"), ("ranges", "By Page Ranges"), ("bookmarks", "At Each Main Bookmark"), ("size", "By File Size")]),
        Opt::Num("every", "Pages per File", 1., 1., 5000.),
        Opt::Text("ranges", "Ranges", "", "One file per range, e.g. 1-3, 4-10"),
        Opt::Num("mb", "Largest File (MB)", 10., 0.1, 2000.) ] },
    Tool { id: "extract", name: "Extract Pages", about: "Keep the pages you pick", group: 0, takes: Takes::EachPdf, opts: &[Opt::Text("pages", "Pages to Keep", "", "e.g. 1-3, 7, 10-")] },
    Tool { id: "remove", name: "Remove Pages", about: "Delete pages you pick", group: 0, takes: Takes::EachPdf, opts: &[Opt::Text("pages", "Pages to Remove", "", "e.g. 2, 5-6")] },
    Tool { id: "rotate", name: "Rotate PDF", about: "Turn pages upright", group: 0, takes: Takes::EachPdf, opts: &[
        Opt::Choice("angle", "Turn", &[("90", "90° Right"), ("180", "180°"), ("270", "90° Left")]), PAGES] },
    Tool { id: "nup", name: "Pages per Sheet", about: "Or a fold-over booklet", group: 0, takes: Takes::EachPdf, opts: &[
        Opt::Choice("layout", "Layout", &[("2", "2 per Sheet"), ("4", "4 per Sheet"), ("6", "6 per Sheet"), ("9", "9 per Sheet"), ("booklet", "Booklet (Print Both Sides, Fold)")]), SHEET] },
    Tool { id: "resize", name: "Resize Pages", about: "Letter, A4, A3 and more", group: 0, takes: Takes::EachPdf, opts: &[
        Opt::Choice("sheet", "Paper", &[("letter", "Letter"), ("legal", "Legal"), ("tabloid", "Tabloid"), ("half", "Half Letter"), ("executive", "Executive"), ("folio", "Folio"), ("a2", "A2"), ("a3", "A3"), ("a4", "A4"), ("a5", "A5"), ("a6", "A6"), ("b4", "B4"), ("b5", "B5"), ("photo4", "Photo 4 × 6"), ("photo5", "Photo 5 × 7"), ("photo8", "Photo 8 × 10"), ("custom", "Custom")]),
        Opt::Num("wide", "Custom Width (Inches)", 8.5, 0.3, 200.), Opt::Num("high", "Custom Height (Inches)", 11., 0.3, 200.),
        Opt::Choice("way", "Orientation", &[("same", "As Each Page Is"), ("tall", "Portrait"), ("wide", "Landscape")]),
        Opt::Choice("fit", "Contents", &[("scale", "Scale to Fit the Page"), ("keep", "Keep Their Size")]), PAGES] },
    Tool { id: "poster", name: "Poster", about: "One page, many sheets", group: 0, takes: Takes::EachPdf, opts: &[
        Opt::Num("across", "Sheets Across", 2., 1., 10.), SHEET, Opt::Num("overlap", "Overlap (Points)", 18., 0., 100.)] },
    Tool { id: "portfolio", name: "Portfolio", about: "Any files in one PDF", group: 0, takes: Takes::Any, opts: &[] },
    Tool { id: "findin", name: "Search a Folder", about: "Every PDF inside it", group: 0, takes: Takes::Nothing, opts: &[Opt::Folder("folder", "Folder"), Opt::Text("text", "Look For", "", "Words to find")] },
    Tool { id: "action", name: "Batch Actions", about: "Several steps in one go", group: 1, takes: Takes::EachPdf, opts: &[Opt::Steps("steps")] },
    Tool { id: "cleanscan", name: "Clean Up Scans", about: "Straighten and whiten", group: 1, takes: Takes::EachPdf, opts: &[
        Opt::Choice("straighten", "Straighten", &[("yes", "Yes"), ("no", "No")]), Opt::Choice("whiten", "White Paper", &[("yes", "Yes"), ("no", "No")]),
        Opt::Choice("specks", "Remove Specks", &[("yes", "Yes"), ("no", "No")]), PAGES] },
    Tool { id: "compress", name: "Compress PDF", about: "Make the file smaller", group: 1, takes: Takes::EachPdf, opts: &[
        Opt::Choice("level", "Strength", &[("balanced", "Balanced (150 DPI)"), ("light", "Light (200 DPI, Best Quality)"), ("strong", "Strong (96 DPI, Smallest)")])] },
    Tool { id: "repair", name: "Repair PDF", about: "Rebuild a damaged file", group: 1, takes: Takes::EachPdf, opts: &[] },
    Tool { id: "ocr", name: "OCR PDF", about: "Make scans searchable", group: 1, takes: Takes::EachPdf, opts: &[
        Opt::Text("lang", "Language", "eng", "Tesseract code, e.g. eng, spa, eng+fra"),
        Opt::Choice("which", "Pages", &[("scans", "Only Pages Without Text"), ("all", "Every Page")])] },
    Tool { id: "img2pdf", name: "Images to PDF", about: "JPG, PNG, HEIC, PSD", group: 2, takes: Takes::Images, opts: &[
        Opt::Choice("size", "Page Size", &[("fit", "Same as Picture"), ("letter", "Letter"), ("a4", "A4")]),
        Opt::Num("margin", "Margin (Points)", 0., 0., 144.)] },
    Tool { id: "office2pdf", name: "Files to PDF", about: "Office, email, e-books", group: 2, takes: Takes::Office, opts: &[Opt::Choice("tables", "Narrow Table Columns", &[("fix", "Widen to Fit Their Words"), ("keep", "Leave as They Are")])] },
    Tool { id: "scan", name: "Scan to PDF", about: "Straight from a scanner", group: 2, takes: Takes::Nothing, opts: if cfg!(windows) { &[
        Opt::Text("title", "File Name", "Scan", "")] } else { &[
        Opt::Text("title", "File Name", "Scan", ""),
        Opt::Choice("source", "From", &[("glass", "The Glass (One Page)"), ("feeder", "The Document Feeder (All Pages)")]),
        Opt::Choice("mode", "Color", &[("color", "Color"), ("gray", "Gray")]), Opt::Num("dpi", "Resolution (DPI)", 300., 75., 1200.), SHEET,
        Opt::Text("device", "Scanner", "", "Part of its name, if you have several")] } },
    Tool { id: "pdf2img", name: "PDF to Images", about: "JPG, PNG, WebP, TIFF", group: 3, takes: Takes::EachPdf, opts: &[
        Opt::Choice("format", "Format", &[("jpg", "JPG"), ("png", "PNG"), ("webp", "WebP"), ("tiff", "TIFF"), ("bmp", "BMP")]), Opt::Choice("tone", "Color", &[("color", "Color"), ("gray", "Grayscale")]), Opt::Num("dpi", "Resolution (DPI)", 150., 36., 600.), PAGES] },
    Tool { id: "pdf2word", name: "PDF to Word", about: "Editable text, pictures", group: 3, takes: Takes::EachPdf, opts: &[] },
    Tool { id: "pdf2excel", name: "PDF to Excel", about: "Tables into cells", group: 3, takes: Takes::EachPdf, opts: &[] },
    Tool { id: "pdf2ppt", name: "PDF to PowerPoint", about: "Slides you can edit", group: 3, takes: Takes::EachPdf, opts: &[Opt::Choice("text", "Text", &[("edit", "Editable"), ("picture", "Part of the Picture (Exact Look)")])] },
    Tool { id: "pdf2text", name: "PDF to Text", about: "Plain text, nothing else", group: 3, takes: Takes::EachPdf, opts: &[] },
    Tool { id: "pdf2html", name: "PDF to HTML", about: "A simple web page", group: 3, takes: Takes::EachPdf, opts: &[] },
    Tool { id: "pdf2csv", name: "PDF to CSV", about: "Tables as plain data", group: 3, takes: Takes::EachPdf, opts: &[] },
    Tool { id: "protect", name: "Protect PDF", about: "Lock with a password", group: 4, takes: Takes::EachPdf, opts: &[
        Opt::Pass("new_password", "Password to Open"), Opt::Pass("confirm", "Type It Again"),
        Opt::Choice("limit", "Without the Owner Password", &[("none", "No Limits"), ("edit", "No Changes"), ("copy", "No Changes or Copying"), ("all", "No Changes, Copying or Printing")]),
        Opt::Pass("owner", "Owner Password (for Limits)")] },
    Tool { id: "certsign", name: "Certificate Sign", about: "Sign with a Digital ID", group: 4, takes: Takes::EachPdf, opts: &[
        Opt::File("id", "Digital ID", &["p12", "pfx"]), Opt::Pass("id_password", "ID Password"),
        Opt::Text("reason", "Reason", "", "Optional, e.g. I approve this"), Opt::Text("place", "Location", "", "Optional"),
        Opt::Choice("show", "Signature Box", &[("yes", "On the Last Page"), ("no", "Invisible")])] },
    Tool { id: "checksign", name: "Check Signatures", about: "Is a signed PDF intact?", group: 4, takes: Takes::EachPdf, opts: &[] },
    Tool { id: "makeid", name: "Create Digital ID", about: "For certificate signing", group: 4, takes: Takes::Nothing, opts: &[
        Opt::Text("name", "Your Name", "", ""), Opt::Text("email", "Email", "", "Optional"), Opt::Pass("new_password", "New Password"), Opt::Pass("confirm", "Type It Again")] },
    Tool { id: "unlock", name: "Unlock PDF", about: "Remove its password", group: 4, takes: Takes::EachPdf, opts: &[] },
    Tool { id: "watermark", name: "Watermark", about: "Text across every page", group: 4, takes: Takes::EachPdf, opts: &[
        Opt::Text("text", "Text", "CONFIDENTIAL", ""), FONT, LOOK_BOLD, Opt::Color("color", "Font Color", "#B03030"),
        Opt::Num("opacity", "Opacity (%)", 20., 5., 100.),
        Opt::Choice("angle", "Direction", &[("45", "Diagonal"), ("0", "Straight")]),
        Opt::Choice("layer", "Place", &[("over", "Over the Page"), ("under", "Behind the Page")]), PAGES] },
    Tool { id: "logo", name: "Logo or Background", about: "A picture on every page", group: 4, takes: Takes::EachPdf, opts: &[
        Opt::Choice("what", "Add", &[("picture", "A Picture"), ("color", "A Background Color")]), Opt::File("file", "Picture", IMG_EXT), Opt::Color("color", "Page Color", "#FFF8E7"),
        Opt::Choice("place", "Position", &[("tl", "Top Left"), ("tc", "Top Center"), ("tr", "Top Right"), ("mc", "Middle"), ("bl", "Bottom Left"), ("bc", "Bottom Center"), ("br", "Bottom Right"), ("fit", "Whole Page"), ("fill", "Whole Page, Stretched")]),
        Opt::Num("wide", "Width (% of Page)", 20., 2., 100.), Opt::Num("edge", "From the Edge (Points)", 24., 0., 300.), Opt::Num("opacity", "Opacity (%)", 100., 5., 100.),
        Opt::Choice("layer", "Place", &[("under", "Behind the Page"), ("over", "Over the Page")]), PAGES] },
    Tool { id: "number", name: "Page Numbers", about: "Numbers on every page", group: 4, takes: Takes::EachPdf, opts: &[
        Opt::Choice("pos", "Position", &[("bc", "Bottom Center"), ("br", "Bottom Right"), ("bl", "Bottom Left"), ("tc", "Top Center"), ("tr", "Top Right"), ("tl", "Top Left")]),
        Opt::Choice("format", "Format", &[("{n}", "1"), ("{n} / {t}", "1 / 10"), ("Page {n} of {t}", "Page 1 of 10")]),
        FONT, LOOK, Opt::Num("size", "Font Size", 11., 4., 144.), Opt::Color("color", "Font Color", "#141414"), PAGES, Opt::Num("start", "First Number", 1., 0., 99999.)] },
    Tool { id: "header", name: "Headers and Footers", about: "Also Bates numbering", group: 4, takes: Takes::EachPdf, opts: &[
        PAGES, FONT, LOOK, Opt::Num("size", "Font Size", 10., 4., 144.), Opt::Color("color", "Font Color", "#141414"),
        Opt::Text("tl", "Top Left", "", ""), Opt::Text("tc", "Top Center", "", ""), Opt::Text("tr", "Top Right", "", ""),
        Opt::Text("bl", "Bottom Left", "", ""), Opt::Text("bc", "Bottom Center", "", ""), Opt::Text("br", "Bottom Right", "", ""),
        Opt::Num("first", "First Page Number", 1., 0., 99999.), Opt::Num("start", "Bates Start", 1., 0., 99999999.), Opt::Num("digits", "Bates Digits", 6., 1., 12.)] },
    Tool { id: "crop", name: "Crop PDF", about: "Trim the page margins", group: 4, takes: Takes::EachPdf, opts: &[
        Opt::Num("left", "Left (Points)", 36., 0., 2000.), Opt::Num("top", "Top (Points)", 36., 0., 2000.),
        Opt::Num("right", "Right (Points)", 36., 0., 2000.), Opt::Num("bottom", "Bottom (Points)", 36., 0., 2000.), PAGES] },
    Tool { id: "comments", name: "Comment Summary", about: "List them in a PDF or CSV", group: 4, takes: Takes::EachPdf, opts: &[Opt::Choice("format", "Save As", &[("pdf", "PDF to Read or Print"), ("csv", "CSV for a Spreadsheet")])] },
    Tool { id: "formdata", name: "Form Answers", about: "Many forms to one table", group: 3, takes: Takes::EachPdf, opts: &[] },
    Tool { id: "formfill", name: "Fill from a Table", about: "One PDF per row", group: 2, takes: Takes::EachPdf, opts: &[Opt::File("data", "CSV Table", &["csv", "tsv", "txt"])] },
    Tool { id: "flatten", name: "Flatten PDF", about: "Lock in form answers", group: 4, takes: Takes::EachPdf, opts: &[] },
    Tool { id: "pdfa", name: "PDF/A", about: "For long-term archiving", group: 1, takes: Takes::EachPdf, opts: &[] },
    Tool { id: "pdfx", name: "PDF/X", about: "For a print shop", group: 1, takes: Takes::EachPdf, opts: &[] },
    Tool { id: "inks", name: "Ink Preview", about: "See each printing plate", group: 1, takes: Takes::EachPdf, opts: &[PAGES] },
    Tool { id: "compare", name: "Compare PDFs", about: "See changes in red", group: 1, takes: Takes::TwoPdfs, opts: &[] },
    Tool { id: "clean", name: "Remove Metadata", about: "Strip author, app info", group: 4, takes: Takes::EachPdf, opts: &[] },
    Tool { id: "reverse", name: "Reverse Pages", about: "Last page first", group: 0, takes: Takes::EachPdf, opts: &[] },
    Tool { id: "weave", name: "Interleave PDFs", about: "Fronts and backs together", group: 0, takes: Takes::Pdfs, opts: &[
        Opt::Choice("flip", "Second File", &[("no", "In Normal Order"), ("yes", "Back to Front (as Scanned)")])] },
    Tool { id: "halves", name: "Cut Pages in Half", about: "Split double pages", group: 0, takes: Takes::EachPdf, opts: &[Opt::Choice("cut", "Cut Into", &[("sides", "Left and Right"), ("rows", "Top and Bottom")]), PAGES] },
    Tool { id: "tilt", name: "Rotate Any Angle", about: "Not just quarter turns", group: 0, takes: Takes::EachPdf, opts: &[Opt::Num("deg", "Degrees Right (Minus: Left)", 5., -180., 180.), Opt::Choice("grow", "Corners", &[("no", "Keep the Page Size"), ("yes", "Make the Page Bigger")]), PAGES] },
    Tool { id: "onepage", name: "One Big Page", about: "A long strip, or a grid", group: 0, takes: Takes::EachPdf, opts: &[Opt::Num("across", "Pages in a Row", 1., 1., 50.), Opt::Num("gap", "Space Between (Points)", 0., 0., 200.)] },
    Tool { id: "blanks", name: "Remove Blank Pages", about: "Finds them for you", group: 0, takes: Takes::EachPdf, opts: &[Opt::Choice("kind", "Pages Are", &[("scan", "Scans (Ignore Dust)"), ("exact", "Digital (Completely Empty)")])] },
    Tool { id: "contents", name: "Contents Page", about: "Made from bookmarks", group: 0, takes: Takes::EachPdf, opts: &[Opt::Text("title", "Heading", "Contents", "")] },
    Tool { id: "gray", name: "Grayscale PDF", about: "Color to shades of gray", group: 1, takes: Takes::EachPdf, opts: &[] },
    Tool { id: "invert", name: "Invert Colors", about: "A dark version", group: 1, takes: Takes::EachPdf, opts: &[] },
    Tool { id: "textcolor", name: "Text Color", about: "Recolor all text", group: 1, takes: Takes::EachPdf, opts: &[Opt::Color("color", "Color", "#000000"), Opt::Choice("white", "White Text", &[("keep", "Leave White"), ("change", "Change Too")])] },
    Tool { id: "raster", name: "Pages to Pictures", about: "Nothing left to select", group: 1, takes: Takes::EachPdf, opts: &[Opt::Num("dpi", "Resolution (DPI)", 200., 50., 600.)] },
    Tool { id: "outlines", name: "Text to Outlines", about: "Fonts become shapes", group: 1, takes: Takes::EachPdf, opts: &[] },
    Tool { id: "webview", name: "Fast Web View", about: "First page loads first", group: 1, takes: Takes::EachPdf, opts: &[] },
    Tool { id: "sizes", name: "Page Sizes", about: "What size is each page?", group: 1, takes: Takes::EachPdf, opts: &[] },
    Tool { id: "pics", name: "Extract Pictures", about: "Every one in the PDF", group: 3, takes: Takes::EachPdf, opts: &[] },
    Tool { id: "pdf2md", name: "PDF to Markdown", about: "Headings, lists, tables", group: 3, takes: Takes::EachPdf, opts: &[] },
    Tool { id: "pdf2json", name: "PDF to JSON", about: "Text and details as data", group: 3, takes: Takes::EachPdf, opts: &[] },
    Tool { id: "zip", name: "Files to ZIP", about: "Pack them together", group: 3, takes: Takes::Any, opts: &[] },
    Tool { id: "sanitize", name: "Remove Hidden Data", about: "Scripts, files, layers", group: 4, takes: Takes::EachPdf, opts: &[Opt::Choice("comments", "Comments", &[("keep", "Keep"), ("remove", "Remove Too")])] },
    Tool { id: "unheader", name: "Remove Headers and Footers", about: "Made by any program", group: 4, takes: Takes::EachPdf, opts: &[
        Opt::Choice("which", "Remove", &[("both", "Headers and Footers"), ("top", "Headers"), ("bottom", "Footers")])] },
    Tool { id: "uncomment", name: "Remove Comments", about: "All of them at once", group: 4, takes: Takes::EachPdf, opts: &[] },
    Tool { id: "ocrwords", name: "", about: "", group: 9, takes: Takes::EachPdf, opts: &[Opt::Text("lang", "", "eng", "")] },
];
pub fn find(id: &str) -> Option<&'static Tool> {
    TOOLS.iter().find(|t| t.id == id)
}
/// Starting value for every option.
pub fn defaults(t: &Tool) -> BTreeMap<String, String> {
    t.opts.iter().map(|o| match o {
        Opt::Choice(k, _, c) => (k.to_string(), c[0].0.to_string()),
        Opt::Text(k, _, d, _) | Opt::Color(k, _, d) => (k.to_string(), d.to_string()),
        Opt::Num(k, _, d, _, _) => (k.to_string(), d.to_string()),
        Opt::Pass(k, _) | Opt::File(k, ..) | Opt::Folder(k, _) => (k.to_string(), String::new()),
        Opt::Steps(k) => (k.to_string(), "[]".into()),
        Opt::Font(k, _) => (k.to_string(), "Helvetica".into()),
    }).collect()
}

/// "1-3, 7, 10-" to zero-based indexes, in the order written. Empty means every page.
/// A final "even" or "odd" keeps only those page numbers.
pub fn parse_pages(s: &str, n: usize) -> Result<Vec<usize>> {
    Ok(parse_subset(s, n)?.0.into_iter().map(|p| p.1).collect())
}
/// Split "2-10 even" into the range and its subset word.
pub fn split_subset(s: &str) -> (&str, &'static str) {
    let t = s.trim();
    for k in ["even", "odd"] {
        if t.len() >= k.len() && t.is_char_boundary(t.len() - k.len()) && t[t.len() - k.len()..].eq_ignore_ascii_case(k) {
            return (t[..t.len() - k.len()].trim(), k);
        }
    }
    (t, "")
}
/// Kept pages as (place in the whole range, page), and the range's length. Page numbering uses
/// the place, so even-only numbers run 2, 4, 6 and not 1, 2, 3.
pub fn parse_subset(s: &str, n: usize) -> Result<(Vec<(usize, usize)>, usize)> {
    let (range, sub) = split_subset(s);
    let all: Vec<usize> = if range.is_empty() { (0..n).collect() } else { parse_ranges(range, n)?.concat() };
    let len = all.len();
    let v: Vec<(usize, usize)> = all.into_iter().enumerate().filter(|(_, p)| match sub { "even" => p % 2 == 1, "odd" => p % 2 == 0, _ => true }).collect();
    if v.is_empty() && n > 0 {
        bail!("There are no {sub} pages in that range.");
    }
    Ok((v, len))
}
pub fn parse_ranges(s: &str, n: usize) -> Result<Vec<Vec<usize>>> {
    let mut out = vec![];
    for part in s.split([',', ';']).map(str::trim).filter(|p| !p.is_empty()) {
        let num = |t: &str, d: usize| -> Result<usize> {
            let t = t.trim();
            if t.is_empty() { Ok(d) } else { t.parse().map_err(|_| anyhow!("“{part}” is not a page or range. Try something like 1-3, 7.")) }
        };
        let (a, b) = match part.split_once(['-', '–']) {
            Some((a, b)) => (num(a, 1)?, num(b, n)?),
            None => { let a = num(part, 1)?; (a, a) }
        };
        if a < 1 || b < 1 || a > n || b > n {
            bail!("“{part}” is outside this PDF, which has {n} page{}.", if n == 1 { "" } else { "s" });
        }
        out.push(if a <= b { (a - 1..b).collect() } else { (b - 1..a).rev().collect() });
    }
    if out.is_empty() {
        bail!("Enter which pages you want.");
    }
    Ok(out)
}
pub fn parse_color(s: &str) -> Rgb {
    let h = s.trim_start_matches('#');
    let v = u32::from_str_radix(h, 16).unwrap_or(0);
    [(v >> 16) as u8, (v >> 8) as u8, v as u8]
}

/// A path that does not exist yet, so nothing is ever overwritten.
pub fn fresh(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let dot = if ext.is_empty() { String::new() } else { format!(".{ext}") };
    (1..).map(|k| dir.join(if k == 1 { format!("{stem}{dot}") } else { format!("{stem} ({k}){dot}") })).find(|p| !p.exists()).unwrap()
}
/// Write to a temporary file first so a failure cannot leave a half-written PDF behind.
pub const CANCELED: &str = "canceled";
pub fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    write_steps(path, data, &mut |_| true)
}
/// The same, telling `step` how far it is. When that answers false, the old file stays as it was.
pub fn write_steps(path: &Path, data: &[u8], step: &mut dyn FnMut(f64) -> bool) -> Result<()> {
    use std::io::Write;
    // Follow symlinks so saving does not replace the link itself.
    let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let tmp = dir.join(format!(".{}.{}-{:04x}.part", path.file_name().unwrap_or_default().to_string_lossy(), std::process::id(), rand::random::<u16>()));
    let mut stopped = false;
    let r = std::fs::File::create(&tmp).and_then(|mut f| {
        for (n, c) in data.chunks(1 << 20).enumerate() {
            if !step((n << 20) as f64 / data.len() as f64) {
                stopped = true;
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            f.write_all(c)?;
        }
        // Really on the disk before it takes the old file's place. Some network drives can't say.
        let _ = f.sync_all();
        drop(f);
        if !step(1.) {
            stopped = true;
            return Err(std::io::ErrorKind::Interrupted.into());
        }
        if let Ok(m) = std::fs::metadata(&path) {
            let _ = std::fs::set_permissions(&tmp, m.permissions());
        }
        std::fs::rename(&tmp, &path)
    });
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    if stopped { bail!(CANCELED); }
    r.with_context(|| format!("Could not save {}", path.display()))
}

pub struct Scratch(pub PathBuf);
impl Scratch {
    pub fn new() -> Result<Scratch> {
        let d = std::env::temp_dir().join(format!("pagewright-{}-{:08x}", std::process::id(), rand::random::<u32>()));
        std::fs::create_dir(&d)?;
        // Other people on this computer must not see what passes through.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700))?;
        }
        Ok(Scratch(d))
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
pub fn quiet(c: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    c.stdin(std::process::Stdio::null())
}
pub fn locate(names: &[&str], windows: &[&str]) -> Option<PathBuf> {
    let exts: &[&str] = if cfg!(windows) { &[".exe", ".com"] } else { &[""] };
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut v = vec![];
    for d in std::env::split_paths(&path) {
        for n in names {
            v.extend(exts.iter().map(|e| d.join(format!("{n}{e}"))));
        }
    }
    if cfg!(windows) {
        v.extend(windows.iter().map(PathBuf::from));
    }
    v.into_iter().find(|p| p.is_file())
}
pub fn tesseract() -> Option<PathBuf> {
    locate(&["tesseract"], &[r"C:\Program Files\Tesseract-OCR\tesseract.exe"])
}
pub fn libreoffice() -> Option<PathBuf> {
    locate(&["soffice", "libreoffice"], &[r"C:\Program Files\LibreOffice\program\soffice.com", r"C:\Program Files (x86)\LibreOffice\program\soffice.com"])
}
pub fn ghostscript() -> Option<PathBuf> {
    locate(&["gs", "gswin64c", "gswin32c"], &[]).or_else(|| {
        let mut v: Vec<PathBuf> = [r"C:\Program Files\gs", r"C:\Program Files (x86)\gs"].iter().filter_map(|d| std::fs::read_dir(d).ok()).flatten().flatten().flat_map(|d| ["gswin64c.exe", "gswin32c.exe"].map(|n| d.path().join("bin").join(n))).filter(|p| p.is_file()).collect();
        v.sort();
        v.pop()
    })
}
/// Shown up front when a tool needs a program that is not installed.
pub fn missing(id: &str) -> Option<&'static str> {
    match id {
        "ocr" | "ocrwords" if tesseract().is_none() => Some(if cfg!(windows) { "OCR needs the free Tesseract program. In a terminal: winget install UB-Mannheim.TesseractOCR" } else { "OCR needs Tesseract. On CachyOS or Arch: sudo pacman -S tesseract tesseract-data-eng" }),
        "libre" if libreoffice().is_none() => Some(if cfg!(windows) { "Or install LibreOffice. In a terminal: winget install TheDocumentFoundation.LibreOffice" } else { "Or install LibreOffice. On CachyOS or Arch: sudo pacman -S libreoffice-fresh" }),
        "pdfx" | "inks" | "outlines" if ghostscript().is_none() => Some(if cfg!(windows) { "This needs the free Ghostscript program. In a terminal: winget install ArtifexSoftware.GhostScript" } else { "This needs Ghostscript. On CachyOS or Arch: sudo pacman -S ghostscript" }),
        "pdfa" if ghostscript().is_none() => Some(if cfg!(windows) { "PDF/A needs the free Ghostscript program. In a terminal: winget install ArtifexSoftware.GhostScript" } else { "PDF/A needs Ghostscript. On CachyOS or Arch: sudo pacman -S ghostscript" }),
        "scan" if !cfg!(windows) && locate(&["scanimage"], &[]).is_none() => Some("Scanning needs SANE. On CachyOS or Arch: sudo pacman -S sane sane-airscan"),
        _ => None,
    }
}

pub enum Event {
    Progress(f64, String),
    Output(PathBuf),
    Note(String),
    /// Found in this file, on this page, with the words around it
    Hit(PathBuf, usize, String),
}

/// A picture as a page of its own size
pub fn picture_page(f: &Path) -> Result<Pdf> {
    let (img, jpg) = load_image(f)?;
    let z = 0.75f64.min(1000. / img.width().max(img.height()) as f64);
    let (w, h) = (img.width() as f64 * z, img.height() as f64 * z);
    let d = Pdf::new()?;
    d.insert_blank(0, w, h)?;
    d.add_image_new_page(0, &img, jpg.as_deref(), &Rect::new(0., 0., w, h))?;
    d.close_pages();
    Ok(d)
}
/// For the editor: the first file with the others put in before page `at`.
fn insert(files: &[PathBuf], at: usize, out: &Path, emit: &mut dyn FnMut(Event)) -> Result<()> {
    let (base, new) = files.split_first().ok_or_else(|| anyhow!("Add a file first."))?;
    let ext = |f: &Path| f.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    // A document to convert takes far longer than its size suggests.
    let cost = |f: &PathBuf| std::fs::metadata(f).map(|m| m.len() as f64 / 1e6).unwrap_or(0.) + if OFFICE_EXT.contains(&ext(f).as_str()) { 30. } else { 1. };
    let total = cost(base) * 2. + new.iter().map(cost).sum::<f64>();
    let mut done = 0.;
    emit(Event::Progress(0., "Getting ready".into()));
    let mut doc = lopdf::Document::load_mem(&Pdf::open_rw(base, None)?.save()?)?;
    done += cost(base);
    let start = at.min(doc.get_pages().len());
    let mut n = 0;
    for f in new {
        let name = f.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let e = ext(f);
        let office = OFFICE_EXT.contains(&e.as_str());
        emit(Event::Progress(done / total, format!("{} {name}", if office { "Converting" } else { "Inserting" })));
        let t = Scratch::new()?;
        let src = if IMG_EXT.contains(&e.as_str()) { picture_page(f)? } else {
            let p = if office { crate::tools::office(f, &t.0)? } else { f.clone() };
            Pdf::open_rw(&p, None).map_err(|x| anyhow!("{name}: {}{}", crate::cli::explain(&x), if x.to_string() == ERR_PASSWORD { " Use Unlock PDF first." } else { "" }))?
        };
        let count = src.page_count();
        crate::merge::graft_pages(&mut doc, lopdf::Document::load_mem(&src.save()?)?, start + n, None)?;
        n += count;
        done += cost(f);
    }
    emit(Event::Progress(done / total, "Finishing".into()));
    doc.prune_objects();
    let mut v = vec![];
    doc.save_to(&mut v)?;
    std::fs::create_dir_all(out)?;
    let p = out.join("inserted.pdf");
    std::fs::write(&p, v)?;
    emit(Event::Output(p));
    emit(Event::Note(n.to_string()));
    if new.iter().any(|f| own_word(f)) { emit(Event::Note(OWN_WORD.into())); }
    for n in take_notes() { emit(Event::Note(n)); }
    Ok(())
}

pub fn run(id: &str, inputs: &[PathBuf], out: Option<&Path>, o: &BTreeMap<String, String>, emit: &mut dyn FnMut(Event)) -> Result<()> {
    if id == "findheader" {
        crate::fonts::load();
        let f = Pdf::open(inputs.first().ok_or_else(|| anyhow!("Add a file first."))?, None)?.margins()?;
        emit(Event::Note(serde_json::to_string(&f)?));
        return Ok(());
    }
    if id == "insert" {
        return insert(inputs, o.get("at").and_then(|a| a.parse().ok()).unwrap_or(usize::MAX), out.unwrap_or(Path::new(".")), emit);
    }
    let tool = find(id).ok_or_else(|| anyhow!("There is no tool called “{id}”."))?;
    let mut opts = defaults(tool);
    opts.extend(o.clone());
    let get = |k: &str| opts.get(k).map(String::as_str).unwrap_or("");
    let num = |k: &str| get(k).parse::<f64>().map_err(|_| anyhow!("“{}” is not a number.", get(k)));
    let pw = Some(get("password")).filter(|p| !p.is_empty());
    if id == "scan" {
        if let Some(m) = missing(id) {
            bail!(m);
        }
        emit(Event::Progress(0.1, "Scanning".into()));
        let t = Scratch::new()?;
        let sheets = scan(&t.0, &get)?;
        let d = bind(&sheets)?;
        let dir = out.map(Path::to_path_buf).or_else(dirs::document_dir).or_else(dirs::home_dir).unwrap_or_default();
        std::fs::create_dir_all(&dir)?;
        let name = file_name(get("title"));
        let p = fresh(&dir, if name.is_empty() { "Scan" } else { &name }, "pdf");
        write_atomic(&p, &d.save()?)?;
        emit(Event::Output(p));
        emit(Event::Note(format!("Scanned {} page{}. Run OCR PDF on it to make the text searchable.", sheets.len(), if sheets.len() == 1 { "" } else { "s" })));
        return Ok(());
    }
    if id == "findin" {
        if get("folder").is_empty() { bail!("Choose a folder."); }
        return crate::extra::find_in_folder(Path::new(get("folder")), get("text"), emit);
    }
    if tool.takes == Takes::Nothing {
        if o.contains_key("confirm") && get("confirm") != get("new_password") { bail!("The two passwords do not match."); }
        let id = crate::cert::create(get("name"), get("email"), get("new_password"))?;
        let dir = out.map(Path::to_path_buf).or_else(dirs::document_dir).or_else(dirs::home_dir).unwrap_or_default();
        std::fs::create_dir_all(&dir)?;
        let safe: String = get("name").trim().chars().filter(|c| c.is_alphanumeric() || " -_.".contains(*c)).collect();
        let p = fresh(&dir, &format!("{safe} digital ID"), "p12");
        write_atomic(&p, &id)?;
        emit(Event::Output(p));
        emit(Event::Note("Keep this file and its password safe. Because you made it yourself, other people’s PDF apps will show your name as “not verified” until they choose to trust it.".into()));
        return Ok(());
    }
    if inputs.is_empty() {
        bail!("Add a file first.");
    }
    // Some kinds of file don't need LibreOffice.
    if let Some(m) = missing(id) {
        bail!(m);
    }
    let dir_for = |p: &Path| out.map(Path::to_path_buf).unwrap_or_else(|| p.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new(".")).to_path_buf());
    if let Some(d) = out {
        std::fs::create_dir_all(d)?;
    }
    let stem = |p: &Path| p.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let count = inputs.len() as f64;
    let mut bates = get("start").parse::<f64>().unwrap_or(1.) as u64;
    let sheet = match get("sheet") { "a4" => (595.28, 841.89), "legal" => (612., 1008.), "a3" => (841.89, 1190.55), "a5" => (419.53, 595.28), _ => (612., 792.) };

    match tool.takes {
        Takes::Pdfs => {
            let mut all = lopdf::Document::load_mem(&Pdf::new()?.save()?)?;
            if id == "weave" && inputs.len() < 2 { bail!("Add at least two PDFs."); }
            let mut counts = vec![];
            for (k, f) in inputs.iter().enumerate() {
                emit(Event::Progress(k as f64 / count, format!("Adding {}", stem(f))));
                let s = Pdf::open_rw(f, pw).with_context(|| f.display().to_string())?;
                counts.push(s.page_count());
                crate::merge::graft_pages(&mut all, lopdf::Document::load_mem(&s.save()?)?, usize::MAX, Some(&stem(f)))?;
            }
            all.prune_objects();
            let mut v = vec![];
            all.save_to(&mut v)?;
            let d = Pdf::load(Arc::new(v), None)?;
            if id == "weave" { d.move_pages(&crate::more::interleave(&counts, get("flip") == "yes"), 0)?; }
            let p = fresh(&dir_for(&inputs[0]), &format!("{} {}", stem(&inputs[0]), if id == "weave" { "interleaved" } else { "merged" }), "pdf");
            write_atomic(&p, &d.save()?)?;
            emit(Event::Output(p));
            return Ok(());
        }
        Takes::Any if id == "zip" => {
            use std::io::Write;
            let p = fresh(&dir_for(&inputs[0]), &if inputs.len() == 1 { stem(&inputs[0]) } else { "Files".into() }, "zip");
            let mut z = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
            let mut used = std::collections::HashSet::new();
            for (k, f) in inputs.iter().enumerate() {
                emit(Event::Progress(k as f64 / count, stem(f)));
                let (n, e) = (stem(f), f.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default());
                let name = (1..).map(|k| if k == 1 { format!("{n}{e}") } else { format!("{n} ({k}){e}") }).find(|x| !used.contains(x)).unwrap();
                used.insert(name.clone());
                z.start_file(name, zip::write::SimpleFileOptions::default().large_file(true))?;
                z.write_all(&std::fs::read(f).with_context(|| f.display().to_string())?)?;
            }
            write_atomic(&p, &z.finish()?.into_inner())?;
            emit(Event::Output(p));
            return Ok(());
        }
        Takes::Any => {
            let p = fresh(&dir_for(&inputs[0]), "Portfolio", "pdf");
            write_atomic(&p, &crate::extra::portfolio(inputs)?)?;
            emit(Event::Output(p));
            return Ok(());
        }
        Takes::TwoPdfs => {
            if inputs.len() != 2 {
                bail!("Choose exactly two PDFs: the old version, then the new one.");
            }
            return compare(&inputs[0], &inputs[1], pw, &fresh(&dir_for(&inputs[1]), &format!("{} compared", stem(&inputs[1])), "pdf"), emit);
        }
        Takes::Images => {
            let d = Pdf::new()?;
            for (k, f) in inputs.iter().enumerate() {
                emit(Event::Progress(k as f64 / count, format!("Adding {}", stem(f))));
                let (img, jpg) = load_image(f)?;
                let m = num("margin")?;
                let (iw, ih) = (img.width() as f64, img.height() as f64);
                let (w, h) = match get("size") {
                    "fit" => { let z = 0.75f64.min(1400. / iw.max(ih)); (iw * z + 2. * m, ih * z + 2. * m) }
                    s => { let (a, b) = if s == "a4" { (595.28, 841.89) } else { (612., 792.) }; if iw > ih { (b, a) } else { (a, b) } }
                };
                let z = ((w - 2. * m) / iw).min((h - 2. * m) / ih);
                let (dw, dh) = (iw * z, ih * z);
                let n = d.page_count();
                d.insert_blank(n, w, h)?;
                d.add_image_new_page(n, &img, jpg.as_deref(), &Rect::new((w - dw) / 2., (h - dh) / 2., (w + dw) / 2., (h + dh) / 2.))?;
                d.close_pages();
            }
            let p = fresh(&dir_for(&inputs[0]), &stem(&inputs[0]), "pdf");
            let data = d.save()?;
            let data = surgery::compress(&data, surgery::Preset { dpi: 1e6, quality: 92 }, 1400., &mut |_| {}).ok().flatten().unwrap_or(data);
            write_atomic(&p, &data)?;
            emit(Event::Output(p));
            return Ok(());
        }
        Takes::Office => {
            for (k, f) in inputs.iter().enumerate() {
                emit(Event::Progress(k as f64 / count, format!("Converting {}", stem(f))));
                let t = Scratch::new()?;
                let made = office_with(f, &t.0, o.get("tables").is_none_or(|v| v != "keep"))?;
                let p = fresh(&dir_for(f), &stem(f), "pdf");
                write_atomic(&p, &std::fs::read(made)?)?;
                emit(Event::Output(p));
                for n in take_notes() { emit(Event::Note(n)); }
            }
            return Ok(());
        }
        Takes::EachPdf | Takes::Nothing => {}
    }

    if id == "formdata" {
        let mut v = vec![];
        for f in inputs {
            v.push((f.file_name().unwrap_or_default().to_string_lossy().into_owned(), lopdf::Document::load_mem(&Pdf::open_rw(f, pw).with_context(|| f.display().to_string())?.save()?)?));
        }
        let p = fresh(&dir_for(&inputs[0]), "Form Answers", "csv");
        write_atomic(&p, &crate::forms::table(&v)?)?;
        emit(Event::Output(p));
        return Ok(());
    }
    for (k, f) in inputs.iter().enumerate() {
        let name = stem(f);
        let dir = dir_for(f);
        emit(Event::Progress(k as f64 / count, name.clone()));
        let mut step = |x: f64| emit(Event::Progress((k as f64 + x) / count, name.clone()));
        let ctx = || f.display().to_string();
        let mut done: Vec<(String, &str, Vec<u8>)> = vec![];
        let mut notes: Vec<String> = vec![];

        if id == "action" {
            let steps: Vec<(String, BTreeMap<String, String>)> = serde_json::from_str(get("steps"))?;
            if steps.is_empty() { bail!("Add at least one step."); }
            let t = Scratch::new()?;
            let mut now = vec![f.clone()];
            for (n, (tool, o)) in steps.iter().enumerate() {
                let what = find(tool).filter(|t| chains(t)).ok_or_else(|| anyhow!("“{tool}” can’t be used in an action."))?;
                step(n as f64 / steps.len() as f64);
                let dir = t.0.join(n.to_string());
                std::fs::create_dir(&dir)?;
                let mut o = o.clone();
                if n == 0 { if let Some(p) = pw { o.insert("password".into(), p.into()); } }
                let mut next = vec![];
                run(tool, &now, Some(&dir), &o, &mut |e| match e { Event::Output(p) => next.push(p), Event::Note(s) => notes.push(format!("{}: {s}", what.name)), _ => {} }).with_context(|| format!("Step {} ({})", n + 1, what.name))?;
                // Many parts arrive as a folder.
                next = next.into_iter().flat_map(|p| if p.is_dir() { let mut v: Vec<PathBuf> = std::fs::read_dir(&p).into_iter().flatten().flatten().map(|e| e.path()).collect(); v.sort(); v } else { vec![p] }).collect();
                // "Already small enough" and the like: carry on with what we have.
                if !next.is_empty() { now = next; }
            }
            for (k, p) in now.iter().enumerate() {
                done.push((if now.len() == 1 { format!("{name} done") } else { format!("{name} part {}", k + 1) }, "pdf", std::fs::read(p)?));
            }
        } else if id == "checksign" {
            let v = crate::cert::verify(&std::fs::read(f).with_context(ctx)?)?;
            if v.is_empty() {
                notes.push(format!("{name} has no digital signatures."));
            }
            notes.extend(v.iter().map(|s| { let (a, b) = s.explain(); format!("{name} – {a}. {b}") }));
        } else if id == "repair" {
            let data = std::fs::read(f).with_context(ctx)?;
            let mut tried = Pdf::load(std::sync::Arc::new(data.clone()), pw);
            if tried.as_ref().is_err_and(|e| e.to_string() != ERR_PASSWORD) {
                // The index at the end is gone: point PDFium at the catalog and let it rebuild.
                if let Some(r) = catalog_ref(&data) {
                    let mut v = data.clone();
                    v.extend(format!("\ntrailer\n<< /Root {r} 0 R >>\nstartxref\n0\n%%EOF\n").bytes());
                    tried = Pdf::load(std::sync::Arc::new(v), pw);
                }
            }
            let fixed = match tried {
                Ok(p) if p.restricted() => bail!(ERR_RESTRICTED),
                Ok(p) if p.page_count() > 0 => p.save()?,
                Err(e) if e.to_string() == ERR_PASSWORD => return Err(e),
                _ => {
                    let mut d = lopdf::Document::load_mem(&data).map_err(|_| anyhow!("{name} is too damaged to repair."))?;
                    let mut v = vec![];
                    d.save_to(&mut v)?;
                    v
                }
            };
            let pages = Pdf::load(std::sync::Arc::new(fixed.clone()), None).map(|p| p.page_count()).unwrap_or(0);
            if pages == 0 {
                bail!("{name} is too damaged to repair.");
            }
            notes.push(format!("Recovered {pages} page{}.", if pages == 1 { "" } else { "s" }));
            done.push((format!("{name} repaired"), "pdf", fixed));
        } else {
            let mut d = Pdf::open_rw(f, pw).with_context(ctx)?;
            let n = d.page_count();
            let pages = || parse_pages(get("pages"), n);
            match id {
                "split" => {
                    let mut titles: Vec<String> = vec![];
                    let sets: Vec<Vec<usize>> = match get("mode") {
                        "ranges" => parse_ranges(get("ranges"), n)?,
                        "bookmarks" => {
                            let mut at: Vec<(usize, String)> = d.outline().into_iter().filter(|b| b.depth == 0).filter_map(|b| Some((b.page?, b.title))).collect();
                            at.sort_by_key(|a| a.0);
                            at.dedup_by_key(|a| a.0);
                            if at.is_empty() { bail!("{name} has no bookmarks to split at."); }
                            if at[0].0 > 0 { at.insert(0, (0, "Start".into())); }
                            titles = at.iter().map(|a| file_name(&a.1)).collect();
                            (0..at.len()).map(|k| (at[k].0..at.get(k + 1).map(|b| b.0).unwrap_or(n)).collect()).collect()
                        }
                        "size" => {
                            let cap = (num("mb")? * 1e6) as usize;
                            let (mut a, mut sets, mut big) = (0, vec![], 0);
                            let mut guess = n;
                            while a < n {
                                let fits = |len: usize| -> Result<bool> { Ok(d.extract(&(a..a + len).collect::<Vec<_>>())?.len() <= cap) };
                                // Most parts hold about as many pages as the one before.
                                let (mut ok, mut no) = (0, n - a + 1);
                                let mut len = guess.clamp(1, n - a);
                                while no - ok > 1 {
                                    if fits(len)? { ok = len; } else { no = len; }
                                    len = if no > n - a && ok > 0 { (ok * 2).min(n - a) } else { (ok + no) / 2 };
                                }
                                if ok == 0 { big += 1; }
                                let take = ok.max(1);
                                sets.push((a..a + take).collect());
                                a += take;
                                guess = take;
                                step(a as f64 / n as f64 * 0.5);
                            }
                            if big > 0 { notes.push(format!("{big} page{} in {name} {} larger than that by {}. Try Compress PDF first.", if big == 1 { "" } else { "s" }, if big == 1 { "is" } else { "are" }, if big == 1 { "itself" } else { "themselves" })); }
                            sets
                        }
                        _ => (0..n).collect::<Vec<_>>().chunks(num("every")?.max(1.) as usize).map(|c| c.to_vec()).collect(),
                    };
                    let total = sets.len() as f64;
                    for (j, s) in sets.iter().enumerate() {
                        step(j as f64 / total);
                        let label = match titles.get(j) {
                            Some(t) => format!("{:0w$} {t}", j + 1, w = titles.len().to_string().len()),
                            None if s.len() == 1 => format!("page {}", s[0] + 1),
                            None => format!("pages {}-{}", s[0] + 1, s[s.len() - 1] + 1),
                        };
                        done.push((format!("{name} {}", label.trim()), "pdf", d.extract(s)?));
                    }
                }
                "extract" => {
                    if get("pages").trim().is_empty() { bail!("Enter which pages to keep."); }
                    done.push((format!("{name} extracted"), "pdf", d.extract(&pages()?)?));
                }
                "remove" => {
                    if get("pages").trim().is_empty() { bail!("Enter which pages to remove."); }
                    d.delete_pages(&pages()?)?;
                    done.push((format!("{name} trimmed"), "pdf", surgery::purge_deleted(&d.save()?)?));
                }
                "rotate" => {
                    d.rotate(&pages()?, num("angle")? as i32 / 90)?;
                    done.push((format!("{name} rotated"), "pdf", d.save()?));
                }
                "compress" => {
                    let p = match get("level") { "light" => (200., 85), "strong" => (96., 55), _ => (150., 75) };
                    let side = (0..n).map(|i| { let s = d.page_size(i); s.0.max(s.1) }).fold(0., f64::max);
                    let orig = if d.is_encrypted() { d.save()? } else { d.raw().to_vec() };
                    match surgery::compress(&orig, surgery::Preset { dpi: p.0, quality: p.1 }, side, &mut step)? {
                        Some(v) => {
                            notes.push(format!("{}: {} → {} ({}% smaller)", name, human(orig.len()), human(v.len()), 100 - v.len() * 100 / orig.len().max(1)));
                            done.push((format!("{name} compressed"), "pdf", v));
                        }
                        None => notes.push(format!("{name} is already as small as this tool can make it, so no new file was saved.")),
                    }
                }
                "ocr" => {
                    let t = Scratch::new()?;
                    let mut layers = vec![];
                    for i in 0..n {
                        step(i as f64 / n as f64);
                        if get("which") != "all" && d.text(i)?.trim().chars().count() > 8 { continue; }
                        let (png, base) = (t.0.join("p.png"), t.0.join("o"));
                        d.render_rgb(i, 300.)?.save(&png)?;
                        let lang = get("lang");
                        if !lang.chars().all(|c| c.is_ascii_alphanumeric() || "+_".contains(c)) || lang.is_empty() { bail!("“{lang}” is not a language code."); }
                        let r = quiet(Command::new(tesseract().unwrap()).arg(&png).arg(&base).args(["-l", lang, "--dpi", "300", "-c", "textonly_pdf=1", "pdf"])).output()?;
                        if !r.status.success() { bail!("OCR failed: {}", String::from_utf8_lossy(&r.stderr).trim()); }
                        layers.push((i, Pdf::open(&t.0.join("o.pdf"), None)?));
                        d.trim_pages(4);
                    }
                    let hit = layers.len();
                    if hit == 0 { notes.push(format!("{name} already has text on every page, so no new file was saved.")); } else {
                        d.overlay(&layers)?;
                        notes.push(format!("Added searchable text to {hit} of {n} pages."));
                        done.push((format!("{name} searchable"), "pdf", d.save()?));
                    }
                }
                "pdf2img" => {
                    d.enable_form();
                    let list = pages()?;
                    let target = if list.len() > 1 { let t = fresh(&dir, &format!("{name} images"), ""); std::fs::create_dir(&t)?; t } else { dir.clone() };
                    for (j, i) in list.iter().enumerate() {
                        step(j as f64 / list.len() as f64);
                        let img = DynamicImage::ImageRgb8(d.render_rgb(*i, num("dpi")?.clamp(10., 1200.))?);
                        let img = if get("tone") == "gray" { DynamicImage::ImageLuma8(img.to_luma8()) } else { img };
                        let as_is = match get("format") { "png" => Some(image::ImageFormat::Png), "webp" => Some(image::ImageFormat::WebP), "tiff" => Some(image::ImageFormat::Tiff), "bmp" => Some(image::ImageFormat::Bmp), _ => None };
                        let img = if get("format") == "webp" { DynamicImage::ImageRgb8(img.to_rgb8()) } else { img };
                        let v = match as_is { Some(f) => { let mut v = vec![]; img.write_to(&mut std::io::Cursor::new(&mut v), f)?; v } None => surgery::jpeg(&img, 90)? };
                        write_atomic(&fresh(&target, &format!("{name} page {}", i + 1), get("format")), &v)?;
                    }
                    let o = if list.len() > 1 { target } else { fresh_last(&dir, &format!("{name} page {}", list[0] + 1), get("format")) };
                    emit(Event::Output(o));
                }
                "pdf2word" => { let v = export::docx(&d, &mut step)?; done.push((name.clone(), "docx", v)); }
                "pdf2excel" => { let v = export::xlsx(&d, &mut step)?; done.push((name.clone(), "xlsx", v)); }
                "pdf2ppt" => { d.enable_form(); let v = export::pptx(&d, get("text") != "picture", &mut step)?; done.push((name.clone(), "pptx", v)); }
                "pdf2text" => {
                    let mut s = String::new();
                    for i in 0..n { s += &d.text(i)?; s += "\n\n"; }
                    if s.trim().is_empty() { notes.push(format!("{name} has no text. If it is a scan, run OCR PDF first.")); } else { done.push((name.clone(), "txt", s.into_bytes())); }
                }
                "protect" => {
                    if opts.contains_key("confirm") && o.contains_key("confirm") && get("confirm") != get("new_password") { bail!("The two passwords do not match."); }
                    let (user, owner, all) = (get("new_password"), get("owner"), lopdf::Permissions::all());
                    let (edit, copy) = (lopdf::Permissions::MODIFIABLE | lopdf::Permissions::ANNOTABLE | lopdf::Permissions::FILLABLE | lopdf::Permissions::ASSEMBLABLE, lopdf::Permissions::COPYABLE | lopdf::Permissions::COPYABLE_FOR_ACCESSIBILITY);
                    let allow = match get("limit") {
                        "edit" => all - edit,
                        "copy" => all - edit - copy,
                        "all" => all - edit - copy - lopdf::Permissions::PRINTABLE - lopdf::Permissions::PRINTABLE_IN_HIGH_QUALITY,
                        _ => all,
                    };
                    let data = if get("limit") == "none" { surgery::encrypt(&d.save()?, user)? } else {
                        if owner.is_empty() { bail!("Limits need an owner password, which is what lifts them again."); }
                        if owner == user { bail!("Use a different owner password, or the limits would not apply to anyone."); }
                        notes.push("Well-behaved PDF apps respect these limits, but they are not a hard lock. Only the password to open truly protects the content.".into());
                        surgery::lock(&d.save()?, user, owner, allow)?
                    };
                    done.push((format!("{name} protected"), "pdf", data));
                }
                "unlock" => {
                    if !d.is_encrypted() { notes.push(format!("{name} is not locked.")); } else { done.push((format!("{name} unlocked"), "pdf", d.save()?)); }
                }
                "formfill" => {
                    if get("data").is_empty() { bail!("Choose a CSV table. The first row must hold the field names; Form answers makes one to start from."); }
                    let raw = std::fs::read(get("data")).with_context(|| get("data").to_string())?;
                    let rows = crate::forms::read_csv(&String::from_utf8(raw).unwrap_or_else(|e| e.into_bytes().iter().map(|b| *b as char).collect()));
                    let Some((head, rows)) = rows.split_first().filter(|r| !r.1.is_empty()) else { bail!("That table has no rows to fill in.") };
                    let base = d.save()?;
                    let mut odd = std::collections::BTreeSet::new();
                    for (n, row) in rows.iter().enumerate() {
                        step(n as f64 / rows.len() as f64);
                        let mut doc = lopdf::Document::load_mem(&base)?;
                        let v: BTreeMap<String, String> = head.iter().map(|h| h.trim().to_string()).zip(row.iter().cloned()).filter(|x| x.0 != "File").collect();
                        odd.extend(crate::forms::fill(&mut doc, &v)?);
                        let mut out = vec![];
                        doc.save_to(&mut out)?;
                        let tag = row.iter().map(|c| file_name(c)).find(|c| !c.is_empty()).unwrap_or_default();
                        done.push((format!("{name} {:0w$} {tag}", n + 1, w = rows.len().to_string().len()).trim().to_string(), "pdf", out));
                    }
                    if !odd.is_empty() { notes.push(format!("These columns match no field: {}", odd.into_iter().collect::<Vec<_>>().join(", "))); }
                }
                "poster" => {
                    d.flatten()?;
                    let (v, w, h) = crate::extra::poster(&d, num("across")? as usize, sheet, num("overlap")?, &mut step)?;
                    notes.push(format!("{name}: {w} sheet{} across, {h} down. Print at 100%, cut along the marks and tape the overlaps.", if w == 1 { "" } else { "s" }));
                    done.push((format!("{name} poster"), "pdf", v));
                }
                "cleanscan" => {
                    let o = crate::tidy::Clean { straighten: get("straighten") == "yes", whiten: get("whiten") == "yes", specks: get("specks") == "yes" };
                    let (mut fixed, mut turned, list) = (0, 0, pages()?);
                    for (k, i) in list.iter().enumerate() {
                        step(k as f64 / list.len() as f64);
                        if let Some(a) = d.tidy_scan(*i, &o)? { fixed += 1; turned += (a != 0.) as usize; }
                    }
                    if fixed == 0 { notes.push(format!("{name} has no pages that are plain scans, so nothing was changed.")); } else {
                        notes.push(format!("Cleaned {fixed} page{}, straightened {turned}. Run OCR PDF next if you want searchable text.", if fixed == 1 { "" } else { "s" }));
                        done.push((format!("{name} clean scan"), "pdf", d.save()?));
                    }
                }
                "comments" => {
                    let list = crate::extra::comment_list(&d);
                    if list.is_empty() { notes.push(format!("{name} has no comments.")); } else if get("format") == "csv" {
                        let q = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
                        // Spreadsheets run cells that start like a formula.
                        let safe = |s: &str| if s.starts_with(['=', '+', '-', '@']) { format!("'{s}") } else { s.to_string() };
                        let mut s = String::from("\u{feff}Page,Type,Author,Date,Resolved,Marked text,Comment\r\n");
                        for (p, _, a) in &list { s += &format!("{},{},{},{},{},{},{}\r\n", p + 1, crate::extra::kind(a), q(&safe(&a.author)), a.date, if a.resolved { "yes" } else { "" }, q(&safe(&crate::extra::marked_text(&d, *p, a))), q(&safe(&a.contents))); }
                        done.push((format!("{name} comments"), "csv", s.into_bytes()));
                    } else { done.push((format!("{name} comments"), "pdf", crate::extra::comment_pdf(&d, &name)?)); }
                }
                "pdfx" => {
                    d.flatten()?;
                    done.push((format!("{name} PDFX"), "pdf", press(&d, &name)?));
                    notes.push("Made as PDF/X-3 with CMYK colors for US web printing (SWOP). Ask your print shop to check it before a big run.".into());
                }
                "inks" => {
                    let list = pages()?;
                    done.push((format!("{name} inks"), "pdf", crate::extra::plates(&inks(&d, &list, &mut step)?)?));
                }
                "watermark" | "number" | "header" | "logo" => {
                    let l = labels(id, &d, &opts, &name, &mut bates)?;
                    let slot = free_slot(id, &layers(&d.save()?, id));
                    d.add_labels(&l, get("layer") == "under", Some(&slot), &mut |x| note_layer(x, &slot, Some(&opts)))?;
                    done.push((format!("{name} {}", match id { "watermark" => "watermarked", "number" => "numbered", "logo" => "with picture", _ => "headed" }), "pdf", d.save()?));
                }
                "pdfa" => {
                    d.flatten()?;
                    // PDF/A allows no scripts and, in part 2, no attached files of other kinds.
                    let (v, did) = crate::more::sanitize(&d.save()?, false)?;
                    if !did.is_empty() { notes.push(format!("Not allowed in PDF/A, so removed: {}.", did.join(", "))); }
                    done.push((format!("{name} PDFA"), "pdf", archive(&v, &name)?));
                    notes.push("Made as PDF/A-2b, which keeps the look of every page. Form fields and comments became part of the page.".into());
                }
                "certsign" => {
                    if get("id").is_empty() { bail!("Choose your digital ID (a .p12 or .pfx file). You can make one with Create digital ID."); }
                    let id = std::fs::read(get("id")).with_context(|| get("id").to_string())?;
                    // Earlier signatures stay valid only if their bytes are left alone.
                    let raw = d.raw().to_vec();
                    let (v, who) = crate::cert::sign(&raw, &id, get("id_password"), get("reason"), get("place"), if get("show") == "yes" { crate::cert::Spot::Corner } else { crate::cert::Spot::Hidden })?;
                    notes.push(format!("Signed as {who}. Any later change to the file will show the signature as broken."));
                    done.push((format!("{name} signed"), "pdf", v));
                }
                "resize" => {
                    let (w, h) = match PAPER.iter().find(|p| p.0 == get("sheet")) { Some(p) => (p.2, p.3), None => (num("wide")? * 72., num("high")? * 72.) };
                    let way = match get("way") { "tall" => Some(false), "wide" => Some(true), _ if get("sheet") == "custom" => Some(w > h), _ => None };
                    let list: Vec<usize> = parse_subset(get("pages"), d.page_count())?.0.into_iter().map(|p| p.1).collect();
                    d.resize_pages(&list, w, h, way, if get("fit") == "keep" { crate::content::Fit::Keep } else { crate::content::Fit::Scale })?;
                    done.push((format!("{name} resized"), "pdf", d.save()?));
                }
                "nup" => {
                    d.flatten()?;
                    let wide = (sheet.1, sheet.0);
                    let v = match get("layout") {
                        "booklet" => {
                            let (w, h) = d.page_size(0);
                            while d.page_count() % 4 != 0 { d.insert_blank(d.page_count(), w, h)?; }
                            let n = d.page_count();
                            let order: Vec<usize> = (0..n / 4).flat_map(|s| [n - 1 - 2 * s, 2 * s, 2 * s + 1, n - 2 - 2 * s]).collect();
                            let b = Pdf::new()?;
                            b.import(&d, &order, 0)?;
                            notes.push("Print on both sides, flipping on the short edge, then fold the stack in half.".into());
                            b.n_up(2, 1, wide)?
                        }
                        "4" => d.n_up(2, 2, sheet)?,
                        "6" => d.n_up(3, 2, wide)?,
                        "9" => d.n_up(3, 3, sheet)?,
                        _ => d.n_up(2, 1, wide)?,
                    };
                    done.push((format!("{name} sheets"), "pdf", v));
                }
                "pdf2html" => { let v = export::html(&d, &name, &mut step)?; done.push((name.clone(), "html", v)); }
                "pdf2csv" => { let v = export::csv(&d)?; done.push((name.clone(), "csv", v)); }
                "crop" => {
                    for i in pages()? { d.crop(i, num("left")?, num("top")?, num("right")?, num("bottom")?)?; }
                    notes.push("Cropping hides the margins; the content there is still in the file. Use Redact to remove something for good.".into());
                    done.push((format!("{name} cropped"), "pdf", d.save()?));
                }
                "reverse" => { d.move_pages(&(0..n).rev().collect::<Vec<_>>(), 0)?; done.push((format!("{name} reversed"), "pdf", d.save()?)); }
                "halves" => {
                    done.push((format!("{name} halves"), "pdf", crate::more::halves(&d, &pages()?, get("cut") == "rows")?));
                    notes.push("Each half still holds the hidden other half. Use Pages to Pictures if that matters.".into());
                }
                "tilt" => { let p = pages()?; d.tilt(&p, num("deg")?, get("grow") == "yes")?; done.push((format!("{name} rotated"), "pdf", d.save()?)); }
                "onepage" => { d.flatten()?; done.push((format!("{name} one page"), "pdf", d.one_page(num("across")? as usize, num("gap")?)?)); }
                "blanks" => {
                    d.enable_form();
                    let b = crate::more::blanks(&d, get("kind") == "scan", &mut step)?;
                    if b.is_empty() { notes.push(format!("{name} has no blank pages.")); } else if b.len() == n { notes.push(format!("Every page of {name} is blank, so nothing was changed.")); } else {
                        notes.push(format!("Removed page{} {}.", if b.len() == 1 { "" } else { "s" }, b.iter().map(|p| (p + 1).to_string()).collect::<Vec<_>>().join(", ")));
                        d.delete_pages(&b)?;
                        done.push((format!("{name} no blanks"), "pdf", surgery::purge_deleted(&d.save()?)?));
                    }
                }
                "contents" => { crate::more::contents(&mut d, if get("title").trim().is_empty() { "Contents" } else { get("title") })?; done.push((format!("{name} with contents"), "pdf", d.save()?)); }
                "gray" => {
                    d.flatten()?;
                    let (v, real) = crate::more::gray(&d.save()?)?;
                    if !real { notes.push("It looks gray everywhere, but the colors are still stored underneath. With Ghostscript installed they are truly converted.".into()); }
                    done.push((format!("{name} gray"), "pdf", v));
                }
                "invert" => { d.flatten()?; done.push((format!("{name} inverted"), "pdf", crate::more::invert(&d.save()?)?)); }
                "textcolor" => done.push((format!("{name} recolored"), "pdf", crate::more::recolor_text(&d.save()?, parse_color(get("color")), get("white") != "change")?)),
                "raster" => { d.enable_form(); done.push((format!("{name} pictures"), "pdf", crate::more::raster(&d, num("dpi")?, &mut step)?)); }
                "outlines" => { d.flatten()?; done.push((format!("{name} outlines"), "pdf", crate::more::outlines(&d.save()?)?)); }
                "webview" => done.push((format!("{name} web"), "pdf", crate::more::web_view(&d.save()?)?)),
                "sizes" => { if inputs.len() > 1 { notes.push(format!("{name}:")); } notes.extend(crate::more::sizes(&d)); }
                "pics" => {
                    let v = crate::more::pictures(&d.save()?, &mut step)?;
                    if v.is_empty() { notes.push(format!("{name} has no pictures in it.")); }
                    let w = v.len().to_string().len();
                    for (k, (e, b)) in v.into_iter().enumerate() { done.push((format!("{name} picture {:0w$}", k + 1), e, b)); }
                }
                "pdf2md" => { let s = crate::more::markdown(&d, &mut step)?; if s.trim().is_empty() { notes.push(format!("{name} has no text. If it is a scan, run OCR PDF first.")); } else { done.push((name.clone(), "md", s.into_bytes())); } }
                "pdf2json" => { let v = crate::more::json(&d, &name, &mut step)?; done.push((name.clone(), "json", v)); }
                "sanitize" => {
                    let (v, did) = crate::more::sanitize(&d.save()?, get("comments") == "remove")?;
                    notes.push(if did.is_empty() { format!("{name} had nothing hidden in it that this tool looks for.") } else { format!("Removed: {}.", did.join(", ")) });
                    notes.push("Searchable text behind scans and cropped-off margins are kept. Pages to pictures removes those too.".into());
                    done.push((format!("{name} cleaned"), "pdf", v));
                }
                "unheader" => {
                    let which = get("which").to_string();
                    let only: Option<Vec<(bool, String)>> = o.get("only").and_then(|s| serde_json::from_str(s).ok());
                    let mut ours = false;
                    if only.is_none() && which == "both" {
                        let data = d.save()?;
                        for k in ["header", "number"].iter().flat_map(|k| layers(&data, k)) { if d.remove_layer(&k.0)? { remember_layer(&mut d, &k.0, None)?; ours = true; } }
                    }
                    let (n, left) = d.strip_margins(only.is_none(), None, true, &|top, key| (which == "both" || top == (which == "top")) && only.as_ref().is_none_or(|o| key == " " || o.iter().any(|x| x.0 == top && x.1 == key)), &mut step)?;
                    if left > 0 { notes.push(format!("{left} page{} could not be changed without altering the rest of the page, so {} left as before.", if left == 1 { "" } else { "s" }, if left == 1 { "it was" } else { "they were" })); }
                    if n == 0 && !ours { if left == 0 { notes.push(format!("{name} has no header or footer that repeats from page to page.")); } } else {
                        if n > 0 { notes.push(format!("Removed from {n} page{}.", if n == 1 { "" } else { "s" })); }
                        done.push((format!("{name} no header"), "pdf", d.save()?));
                    }
                }
                "uncomment" => {
                    let mut k = 0;
                    d.restructure(|x| { k = crate::more::uncomment(x)?; x.prune_objects(); Ok(()) })?;
                    if k == 0 { notes.push(format!("{name} has no comments.")); } else { notes.push(format!("Removed {k}.")); done.push((format!("{name} no comments"), "pdf", d.save()?)); }
                }
                "ocrwords" => {
                    let t = Scratch::new()?;
                    let lang = get("lang");
                    if !lang.chars().all(|c| c.is_ascii_alphanumeric() || "+_".contains(c)) || lang.is_empty() { bail!("“{lang}” is not a language code."); }
                    let mut all = vec![];
                    for i in 0..n {
                        step(i as f64 / n as f64);
                        if d.text(i)?.trim().chars().count() > 8 { continue; }
                        let png = t.0.join("p.png");
                        d.render_rgb(i, 300.)?.save(&png)?;
                        let r = quiet(Command::new(tesseract().unwrap()).arg(&png).arg("-").args(["-l", lang, "--dpi", "300", "tsv"])).output()?;
                        if !r.status.success() { bail!("OCR failed: {}", String::from_utf8_lossy(&r.stderr).trim()); }
                        all.extend(crate::more::words(&String::from_utf8_lossy(&r.stdout), i, 300.));
                        d.trim_pages(4);
                    }
                    done.push(("words".into(), "json", serde_json::to_vec(&all)?));
                }
                "flatten" => { d.flatten()?; done.push((format!("{name} flattened"), "pdf", d.save()?)); }
                "clean" => done.push((format!("{name} clean"), "pdf", surgery::strip_metadata(&d.save()?)?)),
                _ => bail!("There is no tool called “{id}”."),
            }
        }
        let many = done.len() > 3;
        let target = if many { let t = fresh(&dir, &format!("{name} {}", if id == "pics" { "pictures" } else { "split" }), ""); std::fs::create_dir(&t)?; t } else { dir };
        for (s, ext, data) in done {
            let p = fresh(&target, &s, ext);
            write_atomic(&p, &data)?;
            if !many { emit(Event::Output(p)); }
        }
        if many { emit(Event::Output(target)); }
        notes.into_iter().for_each(|n| emit(Event::Note(n)));
    }
    Ok(())
}
/// The words a watermark, page numbers or a header put on each page.
pub fn labels(id: &str, d: &Pdf, o: &BTreeMap<String, String>, name: &str, bates: &mut u64) -> Result<Vec<(usize, Label)>> {
    let get = |k: &str| o.get(k).map(String::as_str).unwrap_or("");
    let num = |k: &str| get(k).parse::<f64>().map_err(|_| anyhow!("“{}” is not a number.", get(k)));
    let (list, len) = parse_subset(get("pages"), d.page_count())?;
    let st = Style { family: if id == "logo" { Family::Sans } else { crate::fonts::by_name(get("font"))? }, bold: get("look").starts_with("bold"), italic: get("look").ends_with("italic"), size: get("size").parse().unwrap_or(100.), color: parse_color(get("color")) };
    // Widths come from a scratch file, so nothing is added to the PDF itself.
    let ruler = Pdf::new()?;
    // Most headers read the same on every page.
    let widths = std::cell::RefCell::new(std::collections::HashMap::<String, f64>::new());
    let mut out = vec![];
    let place = |pos: &str, page: usize, text: String, edge: f64| {
        let (w, h) = d.page_size(page);
        let half = *widths.borrow_mut().entry(text.clone()).or_insert_with(|| ruler.text_width(&text, &st)) / 2.;
        let x = match &pos[1..] { "l" => 36. + half, "r" => w - 36. - half, _ => w / 2. };
        (page, Label { at: pt(x, if pos.starts_with('t') { edge + st.size / 2. } else { h - edge - st.size / 2. }), text, style: st, deg: 0., alpha: 255, art: None })
    };
    match id {
        "logo" => {
            let color = get("what") == "color";
            let img = if color { None } else {
                if get("file").is_empty() { bail!("Choose a picture."); }
                let img = load_image(Path::new(get("file")))?.0;
                let z = 2400. / img.width().max(img.height()) as f64;
                Some(Arc::new(if z < 1. { image::imageops::resize(&img, (img.width() as f64 * z) as u32, (img.height() as f64 * z) as u32, image::imageops::FilterType::Lanczos3) } else { img }))
            };
            let (pos, m) = (get("place"), num("edge")?);
            for (_, i) in list {
                let (w, h) = d.page_size(i);
                let whole = Rect::new(0., 0., w, h);
                let art = match &img {
                    None => Art::Fill(whole),
                    Some(img) => {
                        let a = img.height() as f64 / img.width() as f64;
                        let (iw, ih) = if pos == "fit" { let z = w.min(h / a); (z, z * a) } else { let z = w * num("wide")? / 100.; (z, z * a) };
                        let x = match pos.chars().nth(1) { Some('l') => m, Some('r') => w - m - iw, _ => (w - iw) / 2. };
                        let y = match pos.chars().next() { Some('t') => m, Some('b') => h - m - ih, _ => (h - ih) / 2. };
                        Art::Picture(img.clone(), match pos { "fill" => whole, "fit" => Rect::new((w - iw) / 2., (h - ih) / 2., (w + iw) / 2., (h + ih) / 2.), _ => Rect::new(x, y, x + iw, y + ih) })
                    }
                };
                out.push((i, Label { at: pt(0., 0.), text: String::new(), style: st, deg: 0., alpha: (num("opacity")? * 2.55).round() as u8, art: Some(art) }));
            }
        }
        "watermark" => {
            let t = get("text").trim().to_string();
            if t.is_empty() { bail!("Enter the watermark text."); }
            let wide = ruler.text_width(&t, &Style { size: 100., ..st }).max(1.);
            for (_, i) in list {
                let (w, h) = d.page_size(i);
                let deg = if num("angle")? == 0. { 0. } else { h.atan2(w).to_degrees() };
                let span = if deg == 0. { w * 0.8 } else { w.hypot(h) * 0.68 };
                out.push((i, Label { at: pt(w / 2., h / 2.), text: t.clone(), style: Style { size: (100. * span / wide).min(w.min(h) / 4.), ..st }, deg, alpha: (num("opacity")? * 2.55).round() as u8, art: None }));
            }
        }
        "number" => {
            let start = num("start")? as usize;
            for (j, i) in list {
                out.push(place(get("pos"), i, get("format").replace("{n}", &(start + j).to_string()).replace("{t}", &(start + len - 1).to_string()), 22.5));
            }
        }
        _ => {
            let first = num("first")? as usize;
            let (y, mo, da, ..) = crate::cert::local();
            for (j, i) in list {
                let b = format!("{bates:0w$}", w = num("digits")? as usize);
                for pos in ["tl", "tc", "tr", "bl", "bc", "br"] {
                    let text = fill_codes(get(pos), first + j, first + len - 1, (y, mo, da), name, &b);
                    if !text.trim().is_empty() { out.push(place(pos, i, text, 21.)); }
                }
                *bates += 1;
            }
            if out.is_empty() { bail!("Fill in at least one of the six positions."); }
        }
    }
    Ok(out)
}
const LAYERS: &str = "PagewrightLayers";
/// The pages (counted from 0) each of this document's own Pagewright layers is on; None means all.
/// Stamps carrying a layer name that isn't listed here came in with pages from another file.
pub fn layer_pages(doc: &lopdf::Document) -> std::collections::HashMap<String, Option<std::collections::HashSet<usize>>> {
    let n = doc.get_pages().len();
    let get = || -> Option<std::collections::HashMap<String, Option<std::collections::HashSet<usize>>>> {
        let p = doc.dereference(doc.catalog().ok()?.get(LAYERS.as_bytes()).ok()?).ok()?.1.as_dict().ok()?;
        Some(p.iter().map(|(k, v)| {
            let o: BTreeMap<String, String> = serde_json::from_str(&crate::structure::untext(v)).unwrap_or_default();
            let r = o.get("pages").map(|r| split_subset(r).0.trim().to_string()).unwrap_or_default();
            let pages = (!r.is_empty()).then(|| parse_ranges(&r, n).ok()).flatten().map(|v| v.into_iter().flatten().collect());
            (String::from_utf8_lossy(k).into_owned(), pages)
        }).collect())
    };
    get().unwrap_or_default()
}
/// After pages were added, removed or moved (`now[i]` = where page i was, among `n`), make each
/// header, footer or number layer's page range name the same pages as before.
pub fn move_layer_pages(doc: &mut lopdf::Document, n: usize, now: &[Option<usize>]) -> Result<()> {
    let Ok(id) = doc.catalog().and_then(|c| c.get(LAYERS.as_bytes())).and_then(|o| o.as_reference()) else {
        // Kept directly in the catalog rather than as its own object.
        let Ok(c) = doc.catalog_mut() else { return Ok(()) };
        let Ok(p) = c.get_mut(LAYERS.as_bytes()).and_then(|o| o.as_dict_mut()) else { return Ok(()) };
        return move_in(p, n, now);
    };
    let Ok(p) = doc.get_object_mut(id).and_then(|o| o.as_dict_mut()) else { return Ok(()) };
    move_in(p, n, now)
}
fn move_in(p: &mut lopdf::Dictionary, n: usize, now: &[Option<usize>]) -> Result<()> {
    let mut gone = vec![];
    for (k, v) in p.iter_mut() {
        let Ok(mut o) = serde_json::from_str::<BTreeMap<String, String>>(&crate::structure::untext(v)) else { continue };
        let Some(r) = o.get("pages").cloned() else { continue };
        let (range, sub) = split_subset(&r);
        if range.is_empty() { continue; }
        let Ok(was) = parse_ranges(range, n) else { continue };
        let was: std::collections::HashSet<usize> = was.into_iter().flatten().collect();
        let mut kept: Vec<usize> = now.iter().enumerate().filter_map(|(i, o)| o.filter(|o| was.contains(o)).map(|_| i)).collect();
        kept.sort_unstable();
        if kept.is_empty() { gone.push(k.clone()); continue; }
        let mut parts: Vec<String> = vec![];
        let mut i = 0;
        while i < kept.len() {
            let mut j = i;
            while j + 1 < kept.len() && kept[j + 1] == kept[j] + 1 { j += 1; }
            parts.push(if j > i { format!("{}-{}", kept[i] + 1, kept[j] + 1) } else { format!("{}", kept[i] + 1) });
            i = j + 1;
        }
        let mut r = parts.join(", ");
        if !sub.is_empty() { r = format!("{r} {sub}"); }
        o.insert("pages".into(), r);
        *v = crate::structure::text(&serde_json::to_string(&o)?);
    }
    for k in gone { p.remove(&k); }
    Ok(())
}
/// Keep the settings in the PDF, so that Update can start from them.
pub fn remember_layer(d: &mut Pdf, id: &str, o: Option<&BTreeMap<String, String>>) -> Result<()> {
    d.restructure(|doc| note_layer(doc, id, o))
}
fn note_layer(doc: &mut lopdf::Document, id: &str, o: Option<&BTreeMap<String, String>>) -> Result<()> {
    let keep = o.map(|o| serde_json::to_string(&o.iter().filter(|x| find(kind(id)).is_some_and(|t| defaults(t).contains_key(x.0))).collect::<BTreeMap<_, _>>())).transpose()?;
    let p = crate::structure::catalog_part(doc, LAYERS, lopdf::Dictionary::new())?;
    let p = doc.get_object_mut(p)?.as_dict_mut()?;
    match keep {
        Some(k) => p.set(id, crate::structure::text(&k)),
        None => { p.remove(id.as_bytes()); }
    }
    Ok(())
}
/// "header" for the second header, "header-2"
fn kind(slot: &str) -> &str {
    slot.split('-').next().unwrap_or(slot)
}
/// The headers (or page numbers, watermarks, logos) Pagewright put in a PDF, each with its settings
pub fn layers(data: &[u8], id: &str) -> Vec<(String, BTreeMap<String, String>)> {
    let has = |w: &[u8]| memchr::memmem::find(data, w).is_some();
    // Most files have none, and reading a big one just to learn that takes a while.
    if !has(LAYERS.as_bytes()) && !has(b"/ObjStm") { return vec![]; }
    let get = || -> Option<Vec<(String, BTreeMap<String, String>)>> {
        let d = lopdf::Document::load_mem(data).ok()?;
        let p = d.dereference(d.catalog().ok()?.get(LAYERS.as_bytes()).ok()?).ok()?.1.as_dict().ok()?;
        let mut v: Vec<_> = p.iter().filter_map(|(k, v)| { let k = String::from_utf8_lossy(k).into_owned(); (kind(&k) == id).then(|| Some((k, serde_json::from_str(&crate::structure::untext(v)).ok()?)))? }).collect();
        v.sort_by_key(|x: &(String, _)| slot_number(&x.0));
        Some(v)
    };
    get().unwrap_or_default()
}
fn slot_number(slot: &str) -> usize {
    slot.split_once('-').and_then(|s| s.1.parse().ok()).unwrap_or(1)
}
/// Name for one more
pub fn free_slot(id: &str, taken: &[(String, BTreeMap<String, String>)]) -> String {
    match taken.iter().map(|t| slot_number(&t.0)).max() { None => id.into(), Some(n) => format!("{id}-{}", n + 1) }
}
#[cfg(test)]
pub fn recall_layer(data: &[u8], id: &str) -> Option<BTreeMap<String, String>> {
    layers(data, kind(id)).into_iter().find(|l| l.0 == id).map(|l| l.1)
}
/// Put on, change or (without settings) take off a header, page numbers or a watermark.
pub fn set_layer(d: &mut Pdf, id: &str, name: &str, o: Option<&BTreeMap<String, String>>) -> Result<()> {
    let new = match o {
        Some(o) => Some(labels(kind(id), d, o, name, &mut (o.get("start").and_then(|s| s.parse::<f64>().ok()).unwrap_or(1.) as u64))?),
        None => None,
    };
    let Some(l) = new else {
        if !d.remove_layer(id)? {
            // Its record can outlive it: the text was already taken off another way (as a
            // header found on the pages, or in another program). Forget the record, or Remove
            // stays offered and fails every time.
            if layers(&d.save()?, kind(id)).iter().any(|x| x.0 == id) {
                return remember_layer(d, id, None);
            }
            bail!("There is nothing of that kind here that Pagewright added, so there is nothing to remove.");
        }
        return remember_layer(d, id, None);
    };
    // Only look for an old one to take off where there is one.
    if layers(&d.save()?, kind(id)).iter().any(|x| x.0 == id) {
        d.remove_layer(id)?;
    }
    d.add_labels(&l, o.is_some_and(|o| o.get("layer").is_some_and(|l| l == "under")), Some(id), &mut |x| note_layer(x, id, o))
}
/// Safe to use as a file name on every system
fn file_name(s: &str) -> String {
    let t: String = s.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { ' ' } else { c }).collect();
    t.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(80).collect::<String>().trim_matches(['.', ' ']).to_string()
}
/// Will Pagewright lay this out itself, because LibreOffice isn't installed?
pub fn own_word(f: &Path) -> bool {
    libreoffice().is_none() && crate::import::own(f)
}
pub const OWN_WORD: &str = "Laid out by Pagewright itself, so check that the pages look right.";
/// What conversions had to fix, for the window to show once the work is done.
static NOTES: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
pub fn take_notes() -> Vec<String> {
    std::mem::take(&mut *NOTES.lock().unwrap_or_else(|e| e.into_inner()))
}
pub fn office(f: &Path, dir: &Path) -> Result<PathBuf> {
    office_with(f, dir, true)
}
/// `fix`: when a table column in a Word file is too narrow for its words, convert a copy with it widened.
pub fn office_with(f: &Path, dir: &Path, fix: bool) -> Result<PathBuf> {
    let mut f = f.to_path_buf();
    let name = f.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let e = f.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    // Other word-processor files are read as .docx first, through LibreOffice, to look at their tables.
    let as_word = if fix && OTHER_WORD.contains(&e.as_str()) && libreoffice().is_some() { libre_as(&f, &dir.join("asword"), "docx").ok() } else { None };
    if fix && (crate::import::is_word(&f) || as_word.is_some()) {
        if let Some((v, bad)) = std::fs::read(as_word.as_ref().unwrap_or(&f)).ok().and_then(|r| crate::wordtable::fix_docx(&r)) {
            let d = dir.join("fixed");
            std::fs::create_dir_all(&d)?;
            let stem = f.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            let copy = d.join(if as_word.is_some() { format!("{stem}.docx") } else { name.clone() });
            std::fs::write(&copy, v)?;
            NOTES.lock().unwrap_or_else(|e| e.into_inner()).push(crate::wordtable::note(&name, &bad));
            f = copy;
        }
    }
    let f = f.as_path();
    match crate::import::special(f, dir)? {
        Some(p) => Ok(p),
        None if own_word(f) => crate::import::by_itself(f, dir),
        None => libre(f, dir, false),
    }
}
/// Word-processor files other than .docx whose tables are worth a look.
const OTHER_WORD: &[&str] = &["doc", "dot", "rtf", "odt", "ott", "fodt", "wps", "wpd"];
/// Saves a file as another kind (such as "docx") with LibreOffice, into `dir`.
fn libre_as(f: &Path, dir: &Path, to: &str) -> Result<PathBuf> {
    let exe = libreoffice().ok_or_else(|| anyhow!("LibreOffice is not installed."))?;
    std::fs::create_dir_all(dir)?;
    let prof = dir.join("profile").to_string_lossy().replace('\\', "/");
    let slash = if prof.starts_with('/') { "" } else { "/" };
    quiet(Command::new(exe).arg(format!("-env:UserInstallation=file://{slash}{}", prof.replace(' ', "%20"))).args(["--headless", "--norestore", "--convert-to", to, "--outdir"]).arg(dir).arg(std::path::absolute(f)?)).output()?;
    let made = dir.join(format!("{}.{to}", f.file_stem().unwrap_or_default().to_string_lossy()));
    if !made.exists() { bail!("LibreOffice could not read {}.", f.display()) }
    Ok(made)
}
/// `web`: a page of HTML, laid out like a document
pub fn libre(f: &Path, dir: &Path, web: bool) -> Result<PathBuf> {
    let Some(exe) = libreoffice() else { bail!("Pagewright can’t lay out {} by itself. Save it as a newer kind such as .docx, .xlsx or .pptx, or as PDF. {}", f.file_name().unwrap_or_default().to_string_lossy(), missing("libre").unwrap()) };
    let prof = dir.join("profile").to_string_lossy().replace('\\', "/");
    let slash = if prof.starts_with('/') { "" } else { "/" };
    let r = quiet(Command::new(exe).arg(format!("-env:UserInstallation=file://{slash}{}", prof.replace(' ', "%20"))).args(["--headless", if web { "--writer" } else { "--norestore" }, "--convert-to", if web { "pdf:writer_web_pdf_Export" } else { "pdf" }, "--outdir"]).arg(dir).arg(std::path::absolute(f)?)).output()?;
    let made = dir.join(format!("{}.pdf", f.file_stem().unwrap_or_default().to_string_lossy()));
    if !made.exists() {
        bail!("LibreOffice could not convert {}. {}", f.display(), String::from_utf8_lossy(&r.stderr).trim());
    }
    Ok(made)
}
/// Tools the editor can run on the open document itself
pub fn in_place(id: &str) -> bool {
    find(id).is_some_and(chains) && !matches!(id, "split" | "extract" | "sizes" | "protect" | "unlock" | "certsign" | "repair" | "poster")
}
/// Tools that turn a PDF into a PDF, and so can follow one another
pub fn chains(t: &Tool) -> bool {
    t.takes == Takes::EachPdf && !t.id.starts_with("pdf2") && t.group < 9 && !matches!(t.id, "action" | "sizes" | "pics" | "checksign" | "comments" | "inks" | "formdata" | "formfill")
}
fn press(d: &Pdf, title: &str) -> Result<Vec<u8>> {
    let t = Scratch::new()?;
    // PDF/X allows no scripts, actions or attached files.
    let (clean, _) = crate::more::sanitize(&d.save()?, false)?;
    let mut doc = lopdf::Document::load_mem(&clean)?;
    for id in doc.get_pages().into_values().collect::<Vec<_>>() {
        doc.get_object_mut(id)?.as_dict_mut()?.remove(b"Annots");
    }
    let mut v = vec![];
    doc.save_to(&mut v)?;
    std::fs::write(t.0.join("in.pdf"), v)?;
    let name: String = [0xFEFF].into_iter().chain(title.encode_utf16()).map(|u| format!("{u:04X}")).collect();
    std::fs::write(t.0.join("def.ps"), format!("%!\n[ /Title <{name}> /Trapped /False /GTS_PDFXVersion (PDF/X-3:2002) /DOCINFO pdfmark\n[ /_objdef {{out}} /type /dict /OBJ pdfmark\n[ {{out}} << /Type /OutputIntent /S /GTS_PDFX /OutputCondition (Commercial and specialty printing) /Info (none) /OutputConditionIdentifier (CGATS TR001) /RegistryName (http://www.color.org) >> /PUT pdfmark\n[ {{Catalog}} << /OutputIntents [ {{out}} ] >> /PUT pdfmark\n"))?;
    let mut c = Command::new(ghostscript().ok_or_else(|| anyhow!(missing("pdfx").unwrap_or_default()))?);
    c.args(["-q", "-dPDFX", "-dBATCH", "-dNOPAUSE", "-dSAFER", "-sColorConversionStrategy=CMYK", "-sProcessColorModel=DeviceCMYK", "-sDEVICE=pdfwrite", "-dCompatibilityLevel=1.3", "-dAutoRotatePages=/None", "-dDownsampleColorImages=false", "-dDownsampleGrayImages=false", "-dDownsampleMonoImages=false"]);
    let r = quiet(c.arg(format!("-sOutputFile={}", t.0.join("out.pdf").display())).arg(t.0.join("def.ps")).arg(t.0.join("in.pdf"))).output()?;
    let v = std::fs::read(t.0.join("out.pdf")).unwrap_or_default();
    if !r.status.success() || !marked(&v, b"GTS_PDFX") {
        bail!("Ghostscript could not turn this file into PDF/X. {}", String::from_utf8_lossy(&r.stderr).lines().next().unwrap_or(""));
    }
    Ok(v)
}
fn inks(d: &Pdf, pages: &[usize], step: &mut dyn FnMut(f64)) -> Result<Vec<(usize, Vec<(String, RgbImage)>)>> {
    let t = Scratch::new()?;
    std::fs::write(t.0.join("in.pdf"), d.save()?)?;
    let gs = ghostscript().ok_or_else(|| anyhow!(missing("inks").unwrap_or_default()))?;
    let mut out = vec![];
    for (k, i) in pages.iter().enumerate() {
        step(k as f64 / pages.len() as f64);
        let dir = t.0.join(i.to_string());
        std::fs::create_dir_all(&dir)?;
        quiet(Command::new(&gs).args(["-q", "-dBATCH", "-dNOPAUSE", "-dSAFER", "-sDEVICE=tiffsep", "-sCompression=none", "-r80"]).args([format!("-dFirstPage={}", i + 1), format!("-dLastPage={}", i + 1), format!("-sOutputFile={}", dir.join("p.tif").display())]).arg(t.0.join("in.pdf"))).output()?;
        let mut v: Vec<(String, RgbImage)> = vec![];
        for e in std::fs::read_dir(&dir)?.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if let (Some((_, ink)), Ok(img)) = (n.split_once('('), image::open(e.path())) {
                let ink = ink.split(')').next().unwrap_or(ink).to_string();
                v.push((ink, img.to_rgb8()));
            }
        }
        if v.is_empty() { bail!("Ghostscript could not separate page {}.", i + 1); }
        let order = |n: &str| ["Cyan", "Magenta", "Yellow", "Black"].iter().position(|x| *x == n).unwrap_or(9);
        v.sort_by(|a, b| (order(&a.0), &a.0).cmp(&(order(&b.0), &b.0)));
        out.push((*i, v));
    }
    Ok(out)
}
/// Does this PDF say it is PDF/A or PDF/X? Newer Ghostscripts store that compressed, so plain
/// searching isn't enough.
fn marked(v: &[u8], kind: &[u8]) -> bool {
    let Ok(d) = lopdf::Document::load_mem(v) else { return false };
    let list = d.catalog().ok().and_then(|c| c.get(b"OutputIntents").ok()).and_then(|o| d.dereference(o).ok()).and_then(|o| o.1.as_array().ok().cloned()).unwrap_or_default();
    list.iter().any(|o| d.dereference(o).ok().and_then(|o| o.1.as_dict().ok().cloned()).is_some_and(|o| o.get(b"S").and_then(|s| s.as_name()).is_ok_and(|s| s == kind)))
}
fn archive(pdf: &[u8], title: &str) -> Result<Vec<u8>> {
    let t = Scratch::new()?;
    let path = |n: &str| t.0.join(n);
    std::fs::write(path("in.pdf"), pdf)?;
    std::fs::write(path("srgb.icc"), include_bytes!("../assets/srgb.icc"))?;
    let icc = path("srgb.icc").to_string_lossy().replace('\\', "/");
    let hex = |s: &str| s.bytes().map(|b| format!("{b:02X}")).collect::<String>();
    let name: String = [0xFEFF].into_iter().chain(title.encode_utf16()).map(|u| format!("{u:04X}")).collect();
    let info = !lopdf::Document::load_mem(pdf).is_ok_and(|d| !crate::structure::info(&d)[0].is_empty());
    let title = if info { format!("[ /Title <{name}> /DOCINFO pdfmark\n") } else { String::new() };
    std::fs::write(path("def.ps"), format!("%!\n{title}[ /_objdef {{icc}} /type /stream /OBJ pdfmark\n[ {{icc}} << /N 3 >> /PUT pdfmark\n[ {{icc}} <{}> (r) file /PUT pdfmark\n[ /_objdef {{out}} /type /dict /OBJ pdfmark\n[ {{out}} << /Type /OutputIntent /S /GTS_PDFA1 /DestOutputProfile {{icc}} /OutputConditionIdentifier (sRGB) >> /PUT pdfmark\n[ {{Catalog}} << /OutputIntents [ {{out}} ] >> /PUT pdfmark\n", hex(&icc)))?;
    let mut c = Command::new(ghostscript().ok_or_else(|| anyhow!(missing("pdfa").unwrap_or_default()))?);
    c.args(["-q", "-dPDFA=2", "-dBATCH", "-dNOPAUSE", "-dSAFER", "-dPDFACompatibilityPolicy=1", "-sColorConversionStrategy=RGB", "-sDEVICE=pdfwrite", "-dCompatibilityLevel=1.7", "-dAutoRotatePages=/None", "-dDownsampleColorImages=false", "-dDownsampleGrayImages=false", "-dDownsampleMonoImages=false", "-dAutoFilterColorImages=true"]);
    let r = quiet(c.arg(format!("--permit-file-read={icc}")).arg(format!("-sOutputFile={}", path("out.pdf").display())).arg(path("def.ps")).arg(path("in.pdf"))).output()?;
    let say = String::from_utf8_lossy(&r.stdout).into_owned() + &String::from_utf8_lossy(&r.stderr);
    let v = std::fs::read(path("out.pdf")).unwrap_or_default();
    if !r.status.success() || v.is_empty() || !marked(&v, b"GTS_PDFA1") {
        bail!("Ghostscript could not turn this file into PDF/A. {}", say.lines().next().map(str::to_string).unwrap_or_else(|| format!("It gave no reason (exit {}, {} bytes).", r.status.code().unwrap_or(-1), v.len())));
    }
    Ok(v)
}
/// Scanned sheets as a PDF in their real size
pub fn bind(sheets: &[(PathBuf, f64)]) -> Result<Pdf> {
    let d = Pdf::new()?;
    for (n, (f, dpi)) in sheets.iter().enumerate() {
        let img = image::open(f)?.to_rgb8();
        let (w, h) = (img.width() as f64 * 72. / dpi, img.height() as f64 * 72. / dpi);
        let jpg = surgery::jpeg(&DynamicImage::ImageRgb8(img.clone()), 85)?;
        d.insert_blank(n, w, h)?;
        d.add_image_new_page(n, &DynamicImage::ImageRgb8(img).to_rgba8(), Some(&jpg), &Rect::new(0., 0., w, h))?;
        d.close_pages();
    }
    Ok(d)
}
/// Scan into `dir`. Returns each sheet's picture and its resolution.
#[cfg(not(windows))]
pub fn scan<'a>(dir: &Path, get: &impl Fn(&str) -> &'a str) -> Result<Vec<(PathBuf, f64)>> {
    let tool = || Command::new("scanimage");
    let mut dev = std::env::var("SANE_DEFAULT_DEVICE").unwrap_or_default();
    if dev.is_empty() || !get("device").is_empty() {
        let r = quiet(tool().args(["-f", "%d\t%v %m%n"])).output()?;
        let list = String::from_utf8_lossy(&r.stdout).into_owned();
        // Webcams show up as scanners too.
        let all: Vec<&str> = list.lines().filter(|l| !l.starts_with("v4l:") && l.contains('\t')).collect();
        let want = get("device").to_lowercase();
        let names = || all.iter().filter_map(|l| l.split('\t').nth(1)).collect::<Vec<_>>().join(", ");
        dev = match all.iter().find(|l| l.to_lowercase().contains(&want)) {
            Some(l) => l.split('\t').next().unwrap_or("").to_string(),
            None if all.is_empty() => bail!("No scanner was found. Check that it is switched on. Wireless scanners also need sane-airscan (sudo pacman -S sane-airscan)."),
            None => bail!("No scanner is called “{}”. Found: {}", get("device"), names()),
        };
    }
    let help = String::from_utf8_lossy(&quiet(tool().args(["-d", &dev, "-A"])).output()?.stdout).into_owned();
    let line = |o: &str| help.lines().find_map(|l| l.trim().strip_prefix(o).filter(|r| r.starts_with(' ') || r.starts_with('[')).map(|r| r.split(" [").next().unwrap_or("").trim().to_string()));
    let pick = |o: &str, words: &[&str]| line(o).and_then(|l| words.iter().find_map(|w| l.split('|').map(str::trim).find(|c| c.to_lowercase().contains(w)).map(String::from)));
    let mut c = tool();
    c.args(["-d", &dev, "--format=png"]);
    let feeder = get("source") == "feeder";
    let words: &[&str] = if feeder { &["adf front", "adf", "feeder"] } else { &["flatbed", "normal", "platen"] };
    match pick("--source", words) {
        Some(s) => { c.arg(format!("--source={s}")); }
        None if feeder => bail!("This scanner has no document feeder."),
        None => {}
    }
    if let Some(m) = pick("--mode", if get("mode") == "gray" { &["gray", "grey"] } else { &["color", "24bit"] }) {
        c.arg(format!("--mode={m}"));
    }
    let mut dpi = get("dpi").parse::<f64>().unwrap_or(300.);
    if let Some(l) = line("--resolution") {
        let near: Vec<f64> = if l.contains('|') { l.split('|').filter_map(|v| v.trim_end_matches(|c: char| !c.is_ascii_digit()).trim().parse().ok()).collect() } else { vec![] };
        dpi = near.into_iter().min_by(|a, b| (a - dpi).abs().total_cmp(&(b - dpi).abs())).unwrap_or(dpi);
        if let (true, Some((a, b))) = (l.contains(".."), l.split_once("..")) {
            let n = |s: &str| s.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect::<String>().trim_end_matches('.').parse::<f64>().ok();
            dpi = dpi.clamp(n(a).unwrap_or(1.), n(b).unwrap_or(1e5));
        }
        c.arg(format!("--resolution={dpi}"));
    }
    let (w, h) = match get("sheet") { "a4" => (210., 297.), "legal" => (215.9, 355.6), "a3" => (297., 420.), "a5" => (148., 210.), _ => (215.9, 279.4) };
    let most = |o: &str| line(o).and_then(|l| l.split("..").nth(1).map(|v| v.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect::<String>())).and_then(|v| v.parse::<f64>().ok());
    for (o, v) in [("-x", w), ("-y", h)] as [(&str, f64); 2] {
        if let Some(m) = most(o) {
            c.arg(o).arg(format!("{}", v.min(m)));
        }
    }
    let r = if feeder {
        quiet(c.arg(format!("--batch={}/%04d.png", dir.display()))).output()?
    } else {
        quiet(c.stdout(std::fs::File::create(dir.join("0001.png"))?)).stderr(std::process::Stdio::piped()).spawn()?.wait_with_output()?
    };
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)?.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "png") && image::image_dimensions(p).is_ok()).collect();
    v.sort();
    if v.is_empty() || (!feeder && !r.status.success()) {
        let say = String::from_utf8_lossy(&r.stderr).into_owned();
        bail!("The scan did not work. {}", say.lines().filter(|l| !l.starts_with("Output format") && !l.contains("rounded value")).next_back().unwrap_or("Check the scanner and try again."));
    }
    Ok(v.into_iter().map(|p| (p, dpi)).collect())
}
/// Windows shows its own scanning window, with the scanner's settings.
#[cfg(windows)]
pub fn scan<'a>(dir: &Path, _: &impl Fn(&str) -> &'a str) -> Result<Vec<(PathBuf, f64)>> {
    let file = dir.join("0001.png");
    let script = "$ErrorActionPreference='Stop'; try { $i = (New-Object -ComObject WIA.CommonDialog).ShowAcquireImage(1, 1, 131072, '{B96B3CAF-0728-11D3-9D7B-0000F81EF32E}', $false, $true, $false) } catch { Write-Output ('E ' + $_.Exception.Message); exit 1 }; if (!$i) { Write-Output 'E Cancelled.'; exit 1 }; if ($i.FormatID -ne '{B96B3CAF-0728-11D3-9D7B-0000F81EF32E}') { $p = New-Object -ComObject WIA.ImageProcess; $p.Filters.Add($p.FilterInfos.Item('Convert').FilterID); $p.Filters.Item(1).Properties.Item('FormatID').Value = '{B96B3CAF-0728-11D3-9D7B-0000F81EF32E}'; $i = $p.Apply($i) }; $i.SaveFile($env:PAGEWRIGHT_SCAN); Write-Output ('D ' + [int]$i.HorizontalResolution)";
    let r = quiet(Command::new("powershell").args(["-NoProfile", "-STA", "-Command", script]).env("PAGEWRIGHT_SCAN", &file)).output()?;
    let say = String::from_utf8_lossy(&r.stdout).into_owned();
    if image::image_dimensions(&file).is_err() {
        bail!("Nothing was scanned. {}", say.lines().find_map(|l| l.strip_prefix("E ")).unwrap_or("Check that Windows can see your scanner."));
    }
    let dpi = say.lines().find_map(|l| l.strip_prefix("D ")?.trim().parse::<f64>().ok()).filter(|d| *d > 30.).unwrap_or(200.);
    Ok(vec![(file, dpi)])
}
fn catalog_ref(d: &[u8]) -> Option<u32> {
    let s = String::from_utf8_lossy(d);
    let at = ["/Type /Catalog", "/Type/Catalog"].iter().filter_map(|k| s.rfind(k)).max()?;
    let head = &s[..at];
    let obj = head.rfind(" obj")?;
    let mut w = head[..obj].split_whitespace().rev();
    w.next()?;
    w.next()?.parse().ok()
}
/// Replace {n}-style codes and Acrobat's <<1>>, <<Page 1 of n>>, <<mm/dd/yyyy>>.
pub fn fill_codes(t: &str, n: usize, last: usize, (y, m, d): (i64, u64, u64), file: &str, bates: &str) -> String {
    let words = |s: &str, f: &dyn Fn(&str) -> Option<String>| {
        let (mut out, mut w) = (String::new(), String::new());
        for c in s.chars().chain(['\0']) {
            if c.is_alphanumeric() {
                w.push(c);
            } else {
                out += &f(&w).unwrap_or_else(|| w.clone());
                w.clear();
                if c != '\0' {
                    out.push(c);
                }
            }
        }
        out
    };
    const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    let month = MONTHS[(m as usize).clamp(1, 12) - 1];
    let date = |w: &str| Some(match w {
        "d" => d.to_string(),
        "dd" => format!("{d:02}"),
        "m" => m.to_string(),
        "mm" => format!("{m:02}"),
        "mmm" => month[..3].to_string(),
        "mmmm" => month.to_string(),
        "yy" => format!("{:02}", y % 100),
        "yyyy" => y.to_string(),
        _ => return None,
    });
    let one = |code: &str| -> Option<String> {
        if code.to_lowercase().starts_with("bates number") {
            return Some(bates.into());
        }
        let parts: Vec<&str> = code.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
        if parts.iter().any(|w| *w == "1" || *w == "n") {
            return Some(words(code, &|w| match w { "1" => Some(n.to_string()), "n" => Some(last.to_string()), _ => None }));
        }
        (!parts.is_empty() && parts.iter().all(|w| date(&w.to_lowercase()).is_some())).then(|| words(&code.to_lowercase(), &date))
    };
    let (mut out, mut rest) = (String::new(), t);
    while let Some(c) = rest.chars().next() {
        if let Some(inner) = rest.strip_prefix("<<") {
            if let Some((code, v)) = inner.find(">>").and_then(|e| one(&inner[..e]).map(|v| (e, v))) {
                out += &v;
                rest = &inner[code + 2..];
                continue;
            }
        }
        let simple = [("{n}", n.to_string()), ("{t}", last.to_string()), ("{date}", format!("{y}-{m:02}-{d:02}")), ("{file}", file.to_string()), ("{bates}", bates.to_string())];
        if let Some((k, v)) = simple.iter().find(|s| rest.starts_with(s.0)) {
            out += v;
            rest = &rest[k.len()..];
            continue;
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}
/// The most recent name `fresh` would have produced.
fn fresh_last(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let mut last = dir.join(format!("{stem}.{ext}"));
    for k in 2.. {
        let p = dir.join(format!("{stem} ({k}).{ext}"));
        if !p.exists() { break; }
        last = p;
    }
    last
}
pub fn human(n: usize) -> String {
    match n { 0..=1023 => format!("{n} B"), 1024..=1048575 => format!("{:.0} KB", n as f64 / 1024.), _ => format!("{:.1} MB", n as f64 / 1048576.) }
}

/// Decoded picture turned upright, plus the original JPEG bytes when they can be used as they are.
pub fn load_image(f: &Path) -> Result<(image::RgbaImage, Option<Vec<u8>>)> {
    let data = std::fs::read(f).with_context(|| f.display().to_string())?;
    let (img, keep) = decode_image(&data).with_context(|| f.display().to_string())?;
    Ok((img, keep.then_some(data)))
}
/// The picture, and whether its bytes are a plain JPEG that can be used as it is
pub fn decode_image(data: &[u8]) -> Result<(image::RgbaImage, bool)> {
    if data.starts_with(b"8BPS") { return Ok((crate::import::psd(data)?, false)); }
    if data.get(4..8) == Some(b"ftyp") { return Ok((crate::import::heic(data)?, false)); }
    let bad = || "This is not a picture this app can read.";
    let r = image::ImageReader::new(std::io::Cursor::new(data)).with_guessed_format()?;
    let is_jpg = r.format() == Some(image::ImageFormat::Jpeg);
    let mut dec = r.into_decoder().with_context(bad)?;
    let rot = dec.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let rgb = dec.original_color_type() == image::ExtendedColorType::Rgb8;
    let mut img = DynamicImage::from_decoder(dec).with_context(bad)?;
    img.apply_orientation(rot);
    let keep = is_jpg && rgb && rot == image::metadata::Orientation::NoTransforms;
    Ok((img.to_rgba8(), keep))
}

fn compare(a: &Path, b: &Path, pw: Option<&str>, out: &Path, emit: &mut dyn FnMut(Event)) -> Result<()> {
    let (mut x, mut y) = (Pdf::open_rw(a, pw)?, Pdf::open_rw(b, pw)?);
    x.enable_form();
    y.enable_form();
    const DPI: f64 = 110.;
    let d = Pdf::new()?;
    let pairs = crate::extra::pair_pages(&x, &y);
    let n = pairs.len();
    let mut changed = vec![];
    for (i, (pa, pb)) in pairs.iter().enumerate() {
        emit(Event::Progress(i as f64 / n as f64, format!("Page {}", i + 1)));
        let get = |p: &Pdf, k: &Option<usize>| k.map(|k| p.render_rgb(k, DPI)).transpose();
        let (l, r) = (get(&x, pa)?, get(&y, pb)?);
        let (w, h) = [&l, &r].iter().filter_map(|i| i.as_ref()).fold((1, 1), |m, i| (m.0.max(i.width()), m.1.max(i.height())));
        let white = image::Rgb([255u8; 3]);
        let at = |i: &Option<RgbImage>, x: u32, y: u32| i.as_ref().and_then(|i| i.get_pixel_checked(x, y).copied()).unwrap_or(white);
        // Mark 8-pixel tiles that differ, so single changed letters stay readable.
        const T: u32 = 8;
        let mut tiles = std::collections::HashSet::new();
        for yy in 0..h { for xx in 0..w {
            let (p, q) = (at(&l, xx, yy), at(&r, xx, yy));
            if (0..3).any(|c| p[c].abs_diff(q[c]) > 60) { tiles.insert((xx / T, yy / T)); }
        } }
        if !tiles.is_empty() { changed.push(match (pa, pb) { (_, Some(q)) => (q + 1).to_string(), (Some(p), _) => format!("{} (old, removed)", p + 1), _ => String::new() }); }
        let mut both = RgbImage::from_pixel(w * 2 + 20, h, image::Rgb([120, 120, 125]));
        for (side, src) in [(0, &l), (w + 20, &r)] { for yy in 0..h { for xx in 0..w {
            let mut p = at(src, xx, yy);
            if src.is_none() { p = image::Rgb([225; 3]); } else if tiles.contains(&(xx / T, yy / T)) { p[1] = (p[1] as u32 * 70 / 100) as u8; p[2] = (p[2] as u32 * 70 / 100) as u8; p[0] = p[0].max(150); }
            both.put_pixel(side + xx, yy, p);
        } } }
        let k = 72. / DPI;
        let (pw, ph) = (both.width() as f64 * k, h as f64 * k);
        d.insert_blank(i, pw, ph)?;
        let j = surgery::jpeg(&DynamicImage::ImageRgb8(both), 85)?;
        d.add_image_new_page(i, &image::RgbaImage::new(1, 1), Some(&j), &Rect::new(0., 0., pw, ph))?;
        d.close_pages();
    }
    let words = crate::extra::wording(&x, &y, &pairs);
    let mut d = d;
    if !changed.is_empty() {
        let mut r = crate::extra::Report::new("What changed")?;
        r.line(&format!("Old: {}", a.file_name().unwrap_or_default().to_string_lossy()), 10., false, [110, 110, 110], 0.)?;
        r.line(&format!("New: {}", b.file_name().unwrap_or_default().to_string_lossy()), 10., false, [110, 110, 110], 0.)?;
        r.gap(8.);
        if words.is_empty() { r.line("The wording is the same. Pictures, layout or colors differ; see the marked pages that follow.", 11., false, [20, 20, 20], 0.)?; }
        for c in words.iter().take(1500) {
            let at = match (c.old, c.new) { (Some(p), Some(q)) if p == q => format!("Page {}", p + 1), (Some(p), Some(q)) => format!("Old page {}, new page {}", p + 1, q + 1), (Some(p), None) => format!("Old page {}, not in the new version", p + 1), (None, Some(q)) => format!("New page {}, not in the old version", q + 1), _ => String::new() };
            r.line(&if c.before.is_empty() { at } else { format!("{at}, after “{}”", c.before) }, 9., false, [110, 110, 110], 0.)?;
            if !c.cut.is_empty() { r.line(&format!("Removed: {}", c.cut), 11., false, [176, 48, 48], 12.)?; }
            if !c.added.is_empty() { r.line(&format!("Added: {}", c.added), 11., false, [30, 120, 60], 12.)?; }
            r.gap(5.);
        }
        d.join(&r.done()?, 0, None)?;
    }
    write_atomic(out, &d.save()?)?;
    emit(Event::Output(out.to_path_buf()));
    emit(Event::Note(if changed.is_empty() { "The two files look identical.".into() } else { format!("Differences on page {}. Wording changes: {}, listed at the front. After that, the old version is on the left and the new one on the right.", changed.join(", "), words.len()) }));
    Ok(())
}
