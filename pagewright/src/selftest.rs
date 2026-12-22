//! `pagewright --test`: every tool once, on files it makes itself.
use crate::cli::{Job, Msg};
use crate::engine::{Pdf, Style};
use crate::geom::{pt, Rect};
use crate::tools::{self, Scratch, Takes};
use anyhow::{bail, Result};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

struct Out {
    files: Vec<PathBuf>,
    said: Vec<String>,
}
fn sample(dir: &Path) -> Result<PathBuf> {
    let mut d = Pdf::new()?;
    for i in 0..5 { d.insert_blank(i, 612., 792.)?; }
    let st = Style { size: 14., ..Default::default() };
    let img = image::RgbaImage::from_fn(200, 100, |x, y| image::Rgba([x as u8, y as u8 * 2, 150, 255]));
    // Page 5 stays blank.
    for i in 0..4 {
        d.add_text(i, pt(72., 100.), &format!("Chapter {}\nThe quick brown fox jumps over the lazy dog.\nName    Cost\nPens    12.50\nPaper   8.25", i + 1), &st)?;
        d.add_text(i, pt(290., 745.), &format!("A - {}", i + 1), &st)?;
        d.add_image(i, &img, None, &Rect::new(72., 300., 272., 400.))?;
    }
    d.add_note(0, pt(400., 200.), "A comment", [200, 0, 0])?;
    let m = d.view_matrix(0)?.inv();
    d.restructure(|x| {
        crate::structure::add_field(x, 0, &m.rect(&Rect::new(72., 450., 300., 480.)), crate::structure::Field::Text, "Name", &[], Default::default())?;
        crate::structure::add_bookmark(x, None, "Chapter 1", 0)?;
        Ok(())
    })?;
    let p = dir.join("sample.pdf");
    std::fs::write(&p, d.save()?)?;
    img.save(dir.join("picture.png"))?;
    for (n, t) in [("words.txt", "Plain words"), ("table.csv", "Name,Cost\nPens,12.50\n"), ("page.html", "<h1>Title</h1><p>Some <b>words</b></p>"), ("notes.md", "# Title\n\n- one\n- two\n"), ("data.json", "{\"a\": [1, 2]}"), ("rich.rtf", "{\\rtf1 Rich \\b words\\b0}"), ("mail.eml", "From: a@b.c\nTo: d@e.f\nSubject: Hi\nContent-Type: text/plain\n\nHello\n"), ("answers.csv", "Name\nAnn\nBob\n")] {
        std::fs::write(dir.join(n), t)?;
    }
    std::fs::write(dir.join("letter.docx"), crate::html::docx("<h1>Letter</h1><p>Some words</p><table border=1><tr><th>A<td>B</table>", false)?)?;
    Ok(p)
}
/// In a process of its own, as the window does it
fn run(id: &str, files: Vec<PathBuf>, out: &Path, opts: &[(&str, &str)]) -> Result<Out> {
    let _ = std::fs::remove_dir_all(out);
    std::fs::create_dir_all(out)?;
    let mut c = Command::new(std::env::current_exe()?).arg("--job").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    let job = Job { tool: id.into(), files, out: Some(out.into()), opts: opts.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect() };
    c.stdin.take().unwrap().write_all(&serde_json::to_vec(&job)?)?;
    let mut o = Out { files: vec![], said: vec![] };
    let mut end = Err(anyhow::anyhow!("It stopped unexpectedly."));
    for m in std::io::BufReader::new(c.stdout.take().unwrap()).lines().map_while(Result::ok).filter_map(|l| serde_json::from_str::<Msg>(&l).ok()) {
        match m {
            Msg::Output(p) => o.files.push(p),
            Msg::Note(n) => o.said.push(n),
            Msg::Hit(_, _, t) => o.said.push(t),
            Msg::Error(e) => end = Err(anyhow::anyhow!(e)),
            Msg::Done => end = Ok(()),
            Msg::Progress(..) => {}
        }
    }
    let _ = c.wait();
    end?;
    if o.files.is_empty() && o.said.is_empty() { bail!("It made nothing."); }
    for f in &o.files {
        if f.is_dir() {
            if std::fs::read_dir(f)?.next().is_none() { bail!("It made an empty folder."); }
            continue;
        }
        if std::fs::metadata(f)?.len() == 0 { bail!("It made an empty file."); }
        if f.extension().is_some_and(|e| e == "pdf") && Pdf::open(f, Some("test-pass-1").filter(|_| id == "protect"))?.page_count() == 0 { bail!("It made a PDF without pages."); }
    }
    Ok(o)
}
pub fn main() -> i32 {
    println!("Pagewright {}: trying every tool on sample files. Your own files are not touched.\n", env!("CARGO_PKG_VERSION"));
    let t = match Scratch::new() { Ok(t) => t, Err(e) => { println!("Could not make a temporary folder: {e}"); return 2; } };
    let dir = &t.0;
    let pdf = match sample(dir) { Ok(p) => p, Err(e) => { println!("FAILED   Making the sample PDF: {e}"); return 1; } };
    let at = |n: &str| dir.join(n);
    let s = |p: PathBuf| p.to_string_lossy().into_owned();
    let (mut good, mut bad, mut need) = (0, vec![], vec![]);
    let mut show = |name: &str, missing: bool, r: Result<()>| match r {
        Ok(()) => { good += 1; println!("works    {name}"); }
        Err(e) if missing || e.to_string().contains("install") || e.to_string().contains("pacman") || e.to_string().contains("winget") => { println!("needs    {name}: {e}"); need.push(name.to_string()); }
        Err(e) => { println!("FAILED   {name}: {e}"); bad.push(name.to_string()); }
    };
    let (id_file, locked, signed, sheet, slides) = (at("id.p12"), at("locked.pdf"), at("signed.pdf"), at("made.xlsx"), at("made.pptx"));
    // Some tools need what others make, so those go first.
    let mut list: Vec<&tools::Tool> = tools::TOOLS.iter().filter(|t| t.group < 9).collect();
    let early = ["makeid", "certsign", "protect"];
    list.sort_by_key(|t| early.iter().position(|e| *e == t.id).unwrap_or(9));
    let (pic, ans, idf, folder) = (s(at("picture.png")), s(at("answers.csv")), s(id_file.clone()), s(dir.clone()));
    for tool in list {
        if tool.id == "scan" {
            println!("skipped  {}: needs a scanner and some paper", tool.name);
            continue;
        }
        let opts: Vec<(&str, &str)> = match tool.id {
            "makeid" => vec![("name", "Test"), ("new_password", "test-pass-1"), ("confirm", "test-pass-1")],
            "certsign" => vec![("id", &idf), ("id_password", "test-pass-1")],
            "protect" => vec![("new_password", "test-pass-1"), ("confirm", "test-pass-1")],
            "unlock" => vec![("password", "test-pass-1")],
            "extract" | "remove" | "split" => vec![("pages", "1-2"), ("ranges", "1-2")],
            "findin" => vec![("folder", &folder), ("text", "quick brown")],
            "action" => vec![("steps", r#"[["rotate",{"angle":"90"}],["number",{}]]"#)],
            "header" => vec![("tl", "Page {n}")],
            "watermark" => vec![("text", "DRAFT")],
            "logo" => vec![("file", &pic)],
            "formfill" => vec![("data", &ans)],
            _ => vec![],
        };
        let files = match (tool.id, tool.takes) {
            ("unlock", _) => vec![locked.clone()],
            ("checksign", _) => vec![signed.clone()],
            (_, Takes::Nothing) => vec![],
            (_, Takes::Pdfs | Takes::TwoPdfs) => vec![pdf.clone(), pdf.clone()],
            (_, Takes::Images) => vec![at("picture.png")],
            (_, Takes::Office) => vec![at("letter.docx")],
            (_, Takes::Any) => vec![pdf.clone(), at("picture.png")],
            _ => vec![pdf.clone()],
        };
        let r = run(tool.id, files, &at("out"), &opts).and_then(|o| {
            let keep = match tool.id { "makeid" => &id_file, "protect" => &locked, "certsign" => &signed, "pdf2excel" => &sheet, "pdf2ppt" => &slides, _ => return Ok(()) };
            if let Some(f) = o.files.first() { std::fs::copy(f, keep)?; }
            Ok(())
        });
        show(tool.name, tools::missing(tool.id).is_some(), r);
    }
    println!("\nFiles that can become a PDF:");
    for (n, f) in [("Word", "letter.docx"), ("Excel", "made.xlsx"), ("PowerPoint", "made.pptx"), ("Text", "words.txt"), ("CSV Table", "table.csv"), ("Web page", "page.html"), ("Markdown", "notes.md"), ("JSON", "data.json"), ("RTF", "rich.rtf"), ("Email", "mail.eml")] {
        show(n, false, run("office2pdf", vec![at(f)], &at("out"), &[]).map(|_| ()));
    }
    println!("\n{good} work, {} need another program, {} failed.", need.len(), bad.len());
    if !bad.is_empty() { println!("Failed: {}", bad.join(", ")); }
    (!bad.is_empty()) as i32
}
