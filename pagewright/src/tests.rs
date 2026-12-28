use crate::engine::*;
use crate::geom::*;
use crate::{surgery, tools};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

// PDFium is not thread-safe, so tests take turns.
static L: Mutex<()> = Mutex::new(());
fn lock() -> MutexGuard<'static, ()> {
    L.lock().unwrap_or_else(|e| e.into_inner())
}
fn fx(n: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(n)
}
fn basic() -> Pdf {
    Pdf::open(&fx("basic.pdf"), None).unwrap()
}
fn again(p: &Pdf) -> Pdf {
    Pdf::load(Arc::new(p.save().unwrap()), None).unwrap()
}
fn text_item(p: &Pdf, page: usize, has: &str) -> (Item, String, Style) {
    let it = p.items(page).unwrap().into_iter().find(|i| matches!(&i.kind, ItemKind::Text { text, .. } if text.contains(has))).expect(has);
    let ItemKind::Text { text, style, .. } = it.kind.clone() else { unreachable!() };
    (it, text, style)
}
fn ink(p: &Pdf, page: usize, r: Rect) -> usize {
    let k = 2.0;
    let img = p.render(page, k, true, false).unwrap();
    let mut n = 0;
    for y in (r.y0 * k) as u32..((r.y1 * k) as u32).min(img.height()) {
        for x in (r.x0 * k) as u32..((r.x1 * k) as u32).min(img.width()) {
            n += (img.get_pixel(x, y).0[..3].iter().any(|c| *c < 200)) as usize;
        }
    }
    n
}

#[test]
fn edits_standard_font_in_place() {
    let _g = lock();
    let mut p = basic();
    let (it, t, st) = text_item(&p, 0, "Invoice");
    assert_eq!(t, "Invoice number 4471 for March");
    assert!((st.size - 14.0).abs() < 0.1 && st.family == Family::Sans && !st.bold);
    assert!(!p.edit_text(0, &it, "Invoice number 9920 for “April” – café €5", &st).unwrap());
    let q = again(&p);
    let s = q.text(0).unwrap();
    assert!(s.contains("Invoice number 9920 for “April” – café €5") && !s.contains("4471"), "{s}");
}
#[test]
fn embedded_subset_font_is_kept_or_replaced() {
    let _g = lock();
    let mut p = basic();
    let (it, t, st) = text_item(&p, 0, "subset");
    assert_eq!(t, "Embedded subset: total due now");
    // letters already in the subset keep the font
    assert!(!p.edit_text(0, &it, "Embedded note: due", &st).unwrap());
    let (it, t, st) = text_item(&p, 0, "note");
    assert_eq!(t, "Embedded note: due");
    // Z, Q and Cyrillic are not in it
    assert!(p.edit_text(0, &it, "Zebra Quiz Привет", &st).unwrap());
    let q = again(&p);
    assert!(q.text(0).unwrap().contains("Zebra Quiz Привет"));
    let (it, _, _) = text_item(&q, 0, "Zebra");
    assert!(ink(&q, 0, it.rect) > 300);
}
#[test]
fn rest_of_line_moves_with_edit() {
    let _g = lock();
    let mut p = basic();
    let (it, _, st) = text_item(&p, 0, "Bold start");
    assert!(st.bold);
    let x = text_item(&p, 0, "then plain").0.rect.x0;
    p.edit_text(0, &it, "A much longer bold start", &st).unwrap();
    let q = again(&p);
    let (a, b) = (text_item(&q, 0, "longer").0.rect, text_item(&q, 0, "then plain").0.rect);
    assert!(b.x0 > x + 30. && b.x0 > a.x1 && b.x0 < a.x1 + 8., "{a:?} {b:?}");
}
#[test]
fn restyle_move_delete() {
    let _g = lock();
    let mut p = basic();
    let (it, t, mut st) = text_item(&p, 0, "Invoice");
    st.size = 28.;
    st.color = [0, 0, 255];
    p.edit_text(0, &it, &t, &st).unwrap();
    let mut q = again(&p);
    let (it, _, s2) = text_item(&q, 0, "Invoice");
    assert!((s2.size - 28.).abs() < 0.2 && s2.color == [0, 0, 255] && (it.rect.x0 - 72.).abs() < 5.);
    let to = it.rect.shift(40., 100.);
    q.place_item(0, &it, &to).unwrap();
    let mut r = again(&q);
    let (it, _, _) = text_item(&r, 0, "Invoice");
    assert!((it.rect.x0 - to.x0).abs() < 1. && (it.rect.y0 - to.y0).abs() < 1.);
    r.delete_item(0, &it).unwrap();
    assert!(!again(&r).text(0).unwrap().contains("Invoice"));
}
#[test]
fn adds_on_rotated_page_where_clicked() {
    let _g = lock();
    let mut p = basic();
    let (w, h) = p.page_size(1);
    assert!(w > h);
    p.add_text(1, pt(300., 200.), "Hello\nSecond", &Style::default()).unwrap();
    let img = image::RgbaImage::from_pixel(10, 20, image::Rgba([0, 0, 0, 255]));
    p.add_image(1, &img, None, &Rect::new(500., 300., 520., 340.)).unwrap();
    p.add_shape(1, &Shape::Rect, pt(100., 400.), pt(180., 440.), [255, 0, 0], 2., None).unwrap();
    let q = again(&p);
    let (it, _, _) = text_item(&q, 1, "Hello");
    assert!((it.rect.x0 - 300.).abs() < 3. && it.rect.y0 > 198. && it.rect.y1 < 216., "{:?}", it.rect);
    assert!(ink(&q, 1, Rect::new(500., 300., 520., 340.)) > 3000);
    assert!(ink(&q, 1, Rect::new(98., 398., 182., 402.)) > 300);
    assert_eq!(ink(&q, 1, Rect::new(110., 410., 170., 430.)), 0);
}
#[test]
fn annotations_draw_move_and_delete() {
    let _g = lock();
    let p = basic();
    let spots = Rect::new(100., 400., 200., 450.);
    for s in [Shape::Rect, Shape::Ellipse, Shape::Line, Shape::Arrow, Shape::Ink(vec![vec![pt(100., 400.), pt(150., 440.), pt(200., 410.)]]), Shape::Marker(vec![pt(100., 420.), pt(200., 420.)])] {
        p.add_shape(0, &s, pt(100., 400.), pt(200., 450.), [0, 0, 0], 3., None).unwrap();
        let mut q = again(&p);
        assert!(ink(&q, 0, spots.grow(4.)) > 300);
        q.place_annot(0, 0, &spots.shift(200., 100.)).unwrap();
        assert_eq!(ink(&q, 0, spots.grow(6.)), 0);
        assert!(ink(&q, 0, spots.shift(200., 100.)) > 200);
        p.delete_annot(0, 0).unwrap();
        assert_eq!(ink(&p, 0, spots.grow(6.)), 0);
    }
    p.add_stamp_text(0, pt(300., 500.), "APPROVED", [200, 0, 0]).unwrap();
    p.add_stamp_image(0, &image::RgbaImage::from_pixel(40, 20, image::Rgba([0, 0, 90, 255])), &Rect::new(300., 600., 340., 620.)).unwrap();
    p.add_note(0, pt(20., 20.), "remember ü", [255, 200, 0]).unwrap();
    let (it, _, _) = text_item(&p, 0, "Invoice");
    for k in [AN_HIGHLIGHT, AN_UNDERLINE, AN_STRIKE] {
        p.add_markup(0, k, &[it.rect], [255, 220, 0]).unwrap();
    }
    let q = again(&p);
    let a = q.annots(0).unwrap();
    assert_eq!(a.len(), 6);
    assert_eq!(a[2].contents, "remember ü");
    assert!(ink(&q, 0, Rect::new(300., 600., 340., 620.)) > 2000 && ink(&q, 0, Rect::new(230., 480., 370., 520.)) > 1000);
    let px = *q.render(0, 2., true, false).unwrap().get_pixel((it.rect.x0 * 2. + 1.) as u32, (it.rect.y0 * 2. + 1.) as u32);
    assert!(px[2] < 60, "highlight missing: {px:?}");
}
#[test]
fn redaction_really_removes() {
    let _g = lock();
    let mut p = basic();
    let r = text_item(&p, 2, "Secret").0.rect;
    let (out, hard) = surgery::redact(&mut p, &BTreeMap::from([(2usize, vec![r])]), true).unwrap();
    assert_eq!(hard, 1);
    let d = lopdf::Document::load_mem(&out).unwrap();
    let mut all = format!("{:?}", d.trailer);
    for o in d.objects.values() {
        all += &match o {
            lopdf::Object::Stream(s) => format!("{:?}{}", s.dict, String::from_utf8_lossy(&s.decompressed_content().unwrap_or(s.content.clone()))),
            o => format!("{o:?}"),
        };
    }
    for w in ["123-45", "Secret", "Hidden Person", "Public line"] {
        assert!(!all.contains(w), "{w} survived");
    }
    let q = Pdf::load(Arc::new(out), None).unwrap();
    assert_eq!(q.page_count(), 3);
    assert!(q.text(0).unwrap().contains("Invoice") && q.text(2).unwrap().trim().is_empty());
    let area = (r.w() * 2.).floor() * (r.h() * 2.).floor();
    assert!(ink(&q, 2, r) as f64 > area * 0.9);
}
#[test]
fn forms_fill_by_mouse_and_keyboard() {
    let _g = lock();
    let mut p = basic();
    p.enable_form();
    let field = pt(100., 792. - 412.);
    assert!(p.field_at(2, field) && !p.field_at(2, pt(10., 10.)));
    for k in [0, 1, 2] {
        p.form_mouse(2, field, k);
    }
    p.form_select_all(2);
    p.form_text(2, "Ada");
    p.form_key(2, 8, 0);
    p.form_text(2, "a L.");
    let check = pt(80., 792. - 368.);
    for k in [0, 1, 2] {
        p.form_mouse(2, check, k);
    }
    p.form_blur();
    assert!(p.form_poll().0);
    let v = p.save().unwrap();
    let d = lopdf::Document::load_mem(&v).unwrap();
    let vals: Vec<String> = d.objects.values().filter_map(|o| o.as_dict().ok()?.get(b"V").ok().map(|v| format!("{v:?}"))).collect();
    assert!(vals.iter().any(|v| v.contains("Ada L.")), "{vals:?}");
    assert!(vals.iter().any(|v| v.contains("Yes")), "{vals:?}");
}
#[test]
fn page_operations() {
    let _g = lock();
    let p = basic();
    p.move_pages(&[2], 0).unwrap();
    assert!(p.text(0).unwrap().contains("Secret"));
    p.insert_blank(1, 300., 400.).unwrap();
    p.delete_pages(&[0]).unwrap();
    assert_eq!((p.page_count(), p.page_size(0)), (3, (300., 400.)));
    p.rotate(&[0], 1).unwrap();
    assert_eq!(again(&p).page_size(0), (400., 300.));
    assert!(p.delete_pages(&[0, 1, 2]).is_err());
    p.crop(1, 50., 60., 70., 80.).unwrap();
    let q = again(&p);
    assert_eq!(q.page_size(1), (612. - 120., 792. - 140.));
    let (it, _, _) = text_item(&q, 1, "Invoice");
    assert!((it.rect.x0 - 22.).abs() < 3. && (it.rect.y1 - 32.).abs() < 6., "{:?}", it.rect);
}
#[test]
fn passwords() {
    let _g = lock();
    let v = surgery::encrypt(&basic().save().unwrap(), "pä ss").unwrap();
    let a = Arc::new(v);
    assert_eq!(Pdf::load(a.clone(), Some("no")).err().unwrap().to_string(), ERR_PASSWORD);
    let p = Pdf::load(a, Some("pä ss")).unwrap();
    assert!(!p.restricted());
    assert!(again(&p).text(0).unwrap().contains("Invoice"));
}
#[test]
fn page_ranges() {
    assert_eq!(tools::parse_pages("1-3, 7,9-", 10).unwrap(), [0, 1, 2, 6, 8, 9]);
    assert_eq!(tools::parse_pages("3-1", 5).unwrap(), [2, 1, 0]);
    assert_eq!(tools::parse_pages("", 2).unwrap(), [0, 1]);
    for bad in ["0", "6", "x", "1-9", ","] {
        assert!(tools::parse_pages(bad, 5).is_err(), "{bad}");
    }
}
#[test]
fn deleted_pages_leave_nothing_behind() {
    let _g = lock();
    let p = basic();
    p.delete_pages(&[2]).unwrap();
    let v = surgery::purge_deleted(&p.save().unwrap()).unwrap();
    let d = lopdf::Document::load_mem(&v).unwrap();
    assert!(!format!("{:?}", d.objects).contains("Hidden Person"));
    assert!(Pdf::load(Arc::new(v), None).unwrap().text(0).unwrap().contains("Invoice"));
    // pages that stay keep their fields
    let p = basic();
    p.delete_pages(&[0]).unwrap();
    let v = surgery::purge_deleted(&p.save().unwrap()).unwrap();
    let mut q = Pdf::load(Arc::new(v), None).unwrap();
    q.enable_form();
    assert!(q.has_form() && q.field_at(1, pt(100., 792. - 412.)));
}
#[test]
fn search() {
    let _g = lock();
    let p = basic();
    assert_eq!(p.find(0, "").unwrap(), []);
    assert_eq!(p.find(0, "  ").unwrap(), []);
    assert_eq!(p.find(0, "INVOICE").unwrap(), [(0, 7)]);
    // across a line break
    assert_eq!(p.find(0, "march embedded").unwrap().len(), 1);
}
/// Stress check over a folder of real files: PAGEWRIGHT_CORPUS=dir cargo test corpus -- --ignored --nocapture
#[test]
#[ignore]
fn corpus() {
    let _g = lock();
    for f in std::fs::read_dir(std::env::var("PAGEWRIGHT_CORPUS").unwrap()).unwrap().map(|f| f.unwrap().path()) {
        let Ok(mut p) = Pdf::open(&f, None) else { println!("{f:?}: did not open"); continue };
        let before = p.render(0, 1.5, true, false).unwrap();
        // adding things must never disturb what is there
        let mut a = Pdf::open(&f, None).unwrap();
        a.add_labels(&[(0, Label { at: pt(60., 12.), text: "under".into(), style: Style::default(), deg: 0., alpha: 255, art: None })], true, None, &mut |_| Ok(())).unwrap();
        a.add_text(0, pt(5., 5.), "Aё", &Style::default()).unwrap();
        let ar = again(&a).render(0, 1.5, true, false).unwrap();
        let harm = before.enumerate_pixels().filter(|(x, y, p)| !Rect::new(0., 0., 120., 26.).contains(pt(*x as f64 / 1.5, *y as f64 / 1.5)) && p.0.iter().zip(ar.get_pixel(*x, *y).0).any(|(m, n)| m.abs_diff(n) > 24)).count();
        if harm > 0 { println!("{f:?}: ADDING disturbed {harm} pixels"); ar.save(format!("/tmp/d_add_{}.png", f.file_stem().unwrap().to_string_lossy())).unwrap(); }
        if again(&a).text(0).unwrap().matches("Aё").count() != 1 { println!("{f:?}: added text is missing"); }
        let mut fl = again(&a);
        fl.flatten().unwrap();
        let fr = again(&fl).render(0, 1.5, true, false).unwrap();
        let harm = ar.enumerate_pixels().filter(|(x, y, p)| p.0.iter().zip(fr.get_pixel(*x, *y).0).any(|(m, n)| m.abs_diff(n) > 60)).count();
        if harm > 20 { println!("{f:?}: FLATTEN changed {harm} pixels"); }
        let items = p.items(0).unwrap();
        let texts: Vec<&Item> = items.iter().filter(|i| matches!(&i.kind, ItemKind::Text { text, .. } if text.trim().chars().count() > 4)).collect();
        let Some(it) = texts.get(texts.len() / 2) else { println!("{f:?}: no editable text ({} items)", items.len()); continue };
        let ItemKind::Text { text, style, font } = &it.kind else { unreachable!() };
        let new: String = text.trim().chars().rev().collect::<String>().trim().into();
        let sub = p.edit_text(0, it, &new, style);
        let q = again(&p);
        let after = q.render(0, 1.5, true, false).unwrap();
        let keep = Rect::new(0., it.rect.y0 - 3., 9999., it.rect.y1 + 3.);
        let bad = before.enumerate_pixels().filter(|(x, y, a)| !keep.contains(pt(*x as f64 / 1.5, *y as f64 / 1.5)) && a.0.iter().zip(after.get_pixel(*x, *y).0).any(|(m, n)| m.abs_diff(n) > 24)).count();
        if bad > 0 { let n = f.file_stem().unwrap().to_string_lossy().into_owned(); before.save(format!("/tmp/d_{n}_a.png")).unwrap(); after.save(format!("/tmp/d_{n}_b.png")).unwrap(); }
        let sq = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
        println!("{:<26} items {:<4} changed-elsewhere {bad:<6} readback {:<5} substituted {:?} [{font} {:.1}] {text:.40?}", f.file_name().unwrap().to_string_lossy(), items.len(), sq(&q.text(0).unwrap()).contains(&sq(&new)), sub.map_err(|e| e.to_string()), style.size);
    }
}

fn para_doc() -> Pdf {
    Pdf::open(&fx("para.pdf"), None).unwrap()
}
#[test]
fn paragraphs_rewrap_and_keep_bold() {
    let _g = lock();
    let mut p = para_doc();
    let para = p.paras(0).unwrap().into_iter().find(|x| x.text.contains("committee")).unwrap();
    assert_eq!(para.line_count(), 3, "{}", para.text);
    let n = p.paras(0).unwrap().len();
    let new = para.text.replace("lazy dog", "extremely lazy and rather elderly dog next door");
    p.rewrite(0, &[para.rewrite(&new, &para.style)]).unwrap();
    let q = again(&p);
    let after = q.paras(0).unwrap();
    let b = after.iter().find(|x| x.text.contains("elderly")).unwrap();
    assert_eq!(b.text, new);
    assert_eq!(after.len(), n);
    assert!((b.rect.x1 - para.rect.x1).abs() < 4. && b.line_count() >= 3, "{:?} {:?}", b.rect, para.rect);
    // the emphasised word keeps its own font
    let font = |p: &Pdf| p.items(0).unwrap().into_iter().find_map(|i| match i.kind { ItemKind::Text { text, font, .. } if text.trim() == "committee" => Some(font), _ => None });
    assert!(font(&q).is_some() && font(&q) == font(&para_doc()));
}
#[test]
fn unchanged_paragraph_text_lands_where_it_was() {
    let _g = lock();
    let mut p = para_doc();
    let para = p.paras(0).unwrap().into_iter().find(|x| x.text.contains("committee")).unwrap();
    // change only the last letter's line; widths must match the original typesetting
    let mut st = para.style;
    st.color = [0, 0, 200];
    p.rewrite(0, &[para.rewrite(&para.text, &st)]).unwrap();
    let b = again(&p).paras(0).unwrap().into_iter().find(|x| x.text.contains("committee")).unwrap();
    assert_eq!((b.line_count(), &b.text), (para.line_count(), &para.text));
    assert!((b.rect.x1 - para.rect.x1).abs() < 2. && (b.rect.y1 - para.rect.y1).abs() < 1.);
}
#[test]
fn find_and_replace() {
    let _g = lock();
    let mut p = basic();
    assert_eq!(p.replace_all(0..3, "line", "row", false, false).unwrap().0, 1);
    assert_eq!(p.replace_all(0..3, "INVOICE", "Receipt", false, false).unwrap().0, 1);
    assert_eq!(p.replace_all(0..3, "INVOICE", "x", true, false).unwrap().0, 0);
    let q = again(&p);
    assert!(q.text(0).unwrap().contains("Receipt number 4471 for March") && q.text(2).unwrap().contains("Public row"));
}

#[test]
fn fields_links_bookmarks_files_info() {
    use crate::structure::*;
    let _g = lock();
    let mut p = basic();
    p.enable_form();
    p.restructure(|d| {
        add_field(d, 0, &Rect::new(72., 300., 272., 322.), Field::Text, "city", &[], Rules::default())?;
        add_field(d, 0, &Rect::new(72., 260., 88., 276.), Field::Check, "agree", &[], Rules::default())?;
        add_field(d, 0, &Rect::new(72., 220., 200., 240.), Field::Choice, "size", &["S".into(), "Größe L".into()], Rules::default())?;
        add_link(d, 0, &Rect::new(300., 300., 400., 320.), &Target::Url("example.com/a".into()))?;
        add_link(d, 0, &Rect::new(300., 200., 400., 220.), &Target::Page(2))?;
        assert!(add_link(d, 0, &Rect::new(0., 0., 1., 1.), &Target::Url("javascript://x".into())).is_err());
        add_bookmark(d, None, "One", 0)?;
        add_bookmark(d, None, "Três", 2)?;
        add_bookmark(d, Some(0), "Two", 1)?;
        rename_bookmark(d, 0, "Uno")?;
        attach(d, "note.txt", b"hello".to_vec())?;
        attach(d, "../evil.txt", b"x".to_vec())?;
        set_info(d, &["Tïtle".into(), "Me".into(), String::new(), String::new()])
    })
    .unwrap();
    let at = pt(100., 792. - 311.);
    assert!(p.field_at(0, at) && p.field_at(0, pt(80., 792. - 268.)));
    (0..3).for_each(|w| p.form_mouse(0, at, w));
    p.form_text(0, "Paris");
    (0..3).for_each(|w| p.form_mouse(0, pt(80., 792. - 268.), w));
    p.form_blur();
    assert!(matches!(p.link_at(0, pt(350., 792. - 310.)), Some(LinkTarget::Url(u)) if u == "https://example.com/a"));
    assert!(matches!(p.link_at(0, pt(350., 792. - 210.)), Some(LinkTarget::Page(2))));
    let o: Vec<_> = p.outline().into_iter().map(|o| (o.title, o.page)).collect();
    assert_eq!(o, [("Uno".into(), Some(0)), ("Two".into(), Some(1)), ("Três".into(), Some(2))]);
    let v = p.save().unwrap();
    let mut d = lopdf::Document::load_mem(&v).unwrap();
    assert!(format!("{:?}", d.objects).contains("Paris"));
    let f = attachments(&d);
    assert_eq!(f.iter().map(|f| f.0.as_str()).collect::<std::collections::BTreeSet<_>>(), ["evil.txt", "note.txt"].into());
    assert_eq!(info(&d)[0], "Tïtle");
    delete_bookmark(&mut d, 1).unwrap();
    detach(&mut d, 0).unwrap();
    assert_eq!(attachments(&d).len(), 1);
    let mut v = vec![];
    d.save_to(&mut v).unwrap();
    assert_eq!(Pdf::load(Arc::new(v), None).unwrap().outline().len(), 2);
}
#[test]
fn permissions_are_enforced() {
    let _g = lock();
    let v = Arc::new(surgery::lock(&basic().save().unwrap(), "", "boss", lopdf::Permissions::PRINTABLE).unwrap());
    assert!(Pdf::load(v.clone(), None).unwrap().restricted());
    assert!(!Pdf::load(v, Some("boss")).unwrap().restricted());
}
#[test]
fn certificate_signature() {
    use crate::cert::Spot;
    let _g = lock();
    let id = crate::cert::create("Ada Lövelace", "ada@example.com", "secret1").unwrap();
    let src = std::fs::read(fx("basic.pdf")).unwrap();
    assert!(crate::cert::sign(&src, &id, "wrong", "", "", Spot::Corner).is_err());
    let (one, name) = crate::cert::sign(&src, &id, "secret1", "I approve", "Paris", Spot::Corner).unwrap();
    assert!(one.starts_with(&src) && name.contains("Ada"));
    let (two, _) = crate::cert::sign(&one, &id, "secret1", "", "", Spot::Hidden).unwrap();
    assert_eq!(Pdf::load(Arc::new(two.clone()), None).unwrap().page_count(), 3);
    std::fs::write(std::env::temp_dir().join("pw-signed.pdf"), two).unwrap();
    std::fs::write(std::env::temp_dir().join("pw-id.p12"), id).unwrap();
}
#[test]
fn sheets_and_sizes() {
    let _g = lock();
    let p = basic();
    p.crop(0, 20., 30., 40., 50.).unwrap();
    p.crop(1, 25., 35., 45., 55.).unwrap();
    let n = Pdf::load(Arc::new(p.n_up(2, 1, (792., 612.)).unwrap()), None).unwrap();
    assert_eq!((n.page_count(), n.page_size(0)), (2, (792., 612.)));
    let mut r = Pdf::load(Arc::new(p.save().unwrap()), None).unwrap();
    let all: Vec<usize> = (0..r.page_count()).collect();
    r.resize_pages(&all, 306., 396., None, crate::content::Fit::Scale).unwrap();
    assert_eq!((r.page_size(0), r.page_size(1)), ((306., 396.), (396., 306.)));
    for i in 0..3 {
        // same picture, scaled and centred
        let ((w, h), (pw, ph)) = (r.page_size(i), p.page_size(i));
        let z = (w / pw).min(h / ph);
        let c = p.chars(i).unwrap();
        let t = Rect::from_pts(&c.iter().filter(|c| !c.c.is_control() && c.c != ' ').flat_map(|c| c.r.corners()).collect::<Vec<_>>());
        let (dx, dy) = ((w - pw * z) / 2., (h - ph * z) / 2.);
        let want = Rect::new(t.x0 * z + dx - 2., t.y0 * z + dy - 2., t.x1 * z + dx + 2., t.y1 * z + dy + 2.);
        assert!(ink(&r, i, want) > 100, "page {i}");
        assert_eq!(ink(&r, i, Rect::new(0., 0., w, want.y0.max(0.))), 0, "page {i}");
    }
}
#[test]
fn edited_paragraph_stays_one_paragraph() {
    let _g = lock();
    let mut p = para_doc();
    let para = p.paras(0).unwrap().into_iter().find(|x| x.text.contains("committee")).unwrap();
    assert!(para.style.family == Family::Serif);
    // S is not in the document's font, so a stand-in is drawn after everything else
    let new = format!("Surprisingly, {}", para.text);
    assert!(p.rewrite(0, &[para.rewrite(&new, &para.style)]).unwrap());
    let b = again(&p).paras(0).unwrap().into_iter().find(|x| x.text.contains("committee")).unwrap();
    assert_eq!(b.text, new);
    assert_eq!(b.line_count(), 3);
}
#[test]
#[ignore]
fn corpus_paragraphs() {
    let _g = lock();
    for f in std::fs::read_dir(std::env::var("PAGEWRIGHT_CORPUS").unwrap()).unwrap().map(|f| f.unwrap().path()) {
        let Ok(p) = Pdf::open(&f, None) else { continue };
        let t = std::time::Instant::now();
        let paras = p.paras(0).unwrap_or_default();
        let ms = t.elapsed().as_millis();
        let (mut ok, mut sub, mut errs) = (0, 0, vec![]);
        for q in paras.iter().filter(|q| q.text.chars().count() > 12).take(8) {
            let mut d = Pdf::open(&f, None).unwrap();
            let k = q.text.find(' ').map(|k| k + 1).unwrap_or(0);
            let word: String = q.text[k..].split(' ').next().unwrap().into();
            let new = format!("{}{word} {}", &q.text[..k], &q.text[k..]);
            match d.rewrite(0, &[q.rewrite(&new, &q.style)]) {
                Ok(s) => {
                    let sq = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
                    if sq(&again(&d).text(0).unwrap()).contains(&sq(&format!("{word}{word}"))) { ok += 1 } else { errs.push(format!("lost {new:.40}")) }
                    sub += s as usize;
                }
                Err(e) => errs.push(e.to_string()),
            }
        }
        if !paras.is_empty() { println!("{:<16} paras {:<3} multi {:<3} {ms}ms ok {ok} sub {sub} {errs:.1?}", f.file_name().unwrap().to_string_lossy(), paras.len(), paras.iter().filter(|q| q.line_count() > 1).count()); }
    }
}
#[test]
fn header_codes() {
    let f = |t: &str| tools::fill_codes(t, 3, 12, (2026, 12, 7), "Report {n}", "000042");
    assert_eq!(f("A - <<1>>"), "A - 3");
    assert_eq!(f("<<Page 1 of n>> <<1/n>>"), "Page 3 of 12 3/12");
    assert_eq!(f("<<mm/dd/yyyy>> <<d mmm yy>>"), "12/07/2026 7 Dec 26");
    assert_eq!(f("<<Bates Number#6#1>> {bates}"), "000042 000042");
    assert_eq!(f("{n}/{t} {file} {date}"), "3/12 Report {n} 2026-12-07");
    assert_eq!(f("a << b >> c <<draft>> é<<"), "a << b >> c <<draft>> é<<");
}
#[test]
fn profiles_leave_out_passwords() {
    let t = tools::find("protect").unwrap();
    let mut o = tools::defaults(t);
    o.insert("new_password".into(), "secret".into());
    o.insert("owner".into(), "boss".into());
    o.insert("password".into(), "old".into());
    let k = crate::profiles::keep(t, &o);
    assert_eq!(k.keys().collect::<Vec<_>>(), ["limit"]);
    assert_eq!(crate::profiles::next_name(&[("Profile 1".into(), k)]), "Profile 2");
}
#[test]
fn even_and_odd_subsets() {
    assert_eq!(tools::parse_pages("even", 5).unwrap(), [1, 3]);
    assert_eq!(tools::parse_pages("2-5 Odd", 9).unwrap(), [2, 4]);
    assert!(tools::parse_pages("3 even", 5).is_err() && tools::parse_pages("2-9", 5).is_err());
    // pages 3 to 8, even only: 4, 6, 8 are 2nd, 4th and 6th of six
    assert_eq!(tools::parse_subset("3-8 even", 10).unwrap(), (vec![(1, 3), (3, 5), (5, 7)], 6));
}

// ------------------------------------------------------------------ 0.3

fn doc(p: &Pdf) -> lopdf::Document {
    lopdf::Document::load_mem(&p.save().unwrap()).unwrap()
}
#[test]
fn joined_forms_stay_fillable() {
    use crate::structure::*;
    let _g = lock();
    let mut a = basic();
    let names = fields(&doc(&a)).len();
    assert!(names > 0);
    let n = a.page_count();
    a.join(&basic(), 1, Some("Second copy")).unwrap();
    assert_eq!(a.page_count(), 2 * n);
    let f = fields(&doc(&a));
    assert_eq!(f.len(), 2 * names);
    assert_eq!(f.iter().map(|f| &f.name).collect::<std::collections::HashSet<_>>().len(), 2 * names);
    assert!(a.outline().iter().any(|o| o.title == "Second copy" && o.page == Some(1)));
    a.enable_form();
    // Page 3 of the copy is now page 4; typing there leaves the first copy alone.
    let field = pt(100., 792. - 412.);
    for k in [0, 1, 2] { a.form_mouse(3, field, k); }
    a.form_select_all(3);
    a.form_text(3, "Copy");
    a.form_blur();
    assert_eq!(fields(&doc(&a)).iter().filter(|f| f.value == "Copy").count(), 1);
    for (i, j) in [(0, 0), (1, 0), (2, 1)] {
        assert_eq!(a.text(i).unwrap() == basic().text(j).unwrap(), true, "page {i}");
    }
    let one = Pdf::load(Arc::new(a.extract(&[3]).unwrap()), None).unwrap();
    assert!(one.page_count() == 1 && fields(&doc(&one)).iter().any(|f| f.value == "Copy"));
    let two = Pdf::load(Arc::new(a.extract(&[3, 0]).unwrap()), None).unwrap();
    assert!(two.page_count() == 2 && two.text(1).unwrap() == basic().text(0).unwrap());
}
#[test]
fn headers_update_and_come_off() {
    let _g = lock();
    let mut p = basic();
    let (clean, size) = (p.render(0, 1., true, false).unwrap(), p.save().unwrap().len());
    let mut o = tools::defaults(tools::find("header").unwrap());
    o.insert("tl".into(), "First {n}".into());
    tools::set_layer(&mut p, "header", "x", Some(&o)).unwrap();
    let mut w = tools::defaults(tools::find("watermark").unwrap());
    w.insert("layer".into(), "under".into());
    tools::set_layer(&mut p, "watermark", "x", Some(&w)).unwrap();
    let parts = doc(&p).get_page_contents(doc(&p).get_pages()[&1]).len();
    for k in 0..4 {
        o.insert("tl".into(), format!("Round{k} {{n}}"));
        tools::set_layer(&mut p, "header", "x", Some(&o)).unwrap();
    }
    assert_eq!(parts, doc(&p).get_page_contents(doc(&p).get_pages()[&1]).len());
    let t = p.text(1).unwrap();
    assert!(t.contains("Round3 2") && !t.contains("First") && !t.contains("Round2") && t.contains("CONFIDENTIAL"), "{t}");
    assert_eq!(tools::recall_layer(&p.save().unwrap(), "header").unwrap()["tl"], "Round3 {n}");
    // Editing text rewrites the page; the layers must still come off afterwards.
    let (it, _, st) = text_item(&p, 0, "Invoice");
    p.edit_text(0, &it, "Invoice number 4471 for March", &Style { color: st.color, ..st }).unwrap();
    tools::set_layer(&mut p, "header", "x", None).unwrap();
    tools::set_layer(&mut p, "watermark", "x", None).unwrap();
    assert!(tools::set_layer(&mut p, "watermark", "x", None).is_err());
    let after = p.render(0, 1., true, false).unwrap();
    assert!(clean.pixels().zip(after.pixels()).filter(|(a, b)| a[0].abs_diff(b[0]) > 60).count() < 12);
    assert!(p.save().unwrap().len() < size + 3000, "{} {size}", p.save().unwrap().len());
}
#[test]
fn header_whose_text_is_already_gone_can_be_removed() {
    let _g = lock();
    let mut p = basic();
    let mut o = tools::defaults(tools::find("header").unwrap());
    o.insert("tl".into(), "Gone {n}".into());
    tools::set_layer(&mut p, "header", "x", Some(&o)).unwrap();
    // Its text taken off the pages another way, leaving Pagewright's record behind.
    assert!(p.remove_layer("header").unwrap());
    assert!(!p.text(0).unwrap().contains("Gone"));
    assert!(tools::recall_layer(&p.save().unwrap(), "header").is_some());
    // Remove forgets the record instead of failing every time.
    tools::set_layer(&mut p, "header", "x", None).unwrap();
    assert!(tools::recall_layer(&p.save().unwrap(), "header").is_none());
    assert!(tools::set_layer(&mut p, "header", "x", None).is_err());
}
#[test]
fn bookmarks_move_nest_and_repoint() {
    use crate::structure::{add_bookmark, move_bookmark, set_bookmark_page, Place};
    let _g = lock();
    let mut p = basic();
    p.restructure(|d| { add_bookmark(d, None, "A", 0)?; add_bookmark(d, None, "B", 1)?; add_bookmark(d, None, "C", 2) }).unwrap();
    let list = |p: &Pdf| again(p).outline().into_iter().map(|o| format!("{}{}{}", "  ".repeat(o.depth), o.title, o.page.map(|n| n.to_string()).unwrap_or_default())).collect::<Vec<_>>();
    assert_eq!(list(&p), ["A0", "B1", "C2"]);
    // Reorder: C before A
    p.restructure(|d| move_bookmark(d, 2, 0, Place::Before)).unwrap();
    assert_eq!(list(&p), ["C2", "A0", "B1"]);
    // Nest: B inside A, then C inside A too (after B)
    p.restructure(|d| move_bookmark(d, 2, 1, Place::Inside)).unwrap();
    assert_eq!(list(&p), ["C2", "A0", "  B1"]);
    p.restructure(|d| move_bookmark(d, 0, 1, Place::Inside)).unwrap();
    assert_eq!(list(&p), ["A0", "  B1", "  C2"]);
    // Not into itself or its own bookmarks
    assert!(p.restructure(|d| move_bookmark(d, 0, 1, Place::Inside)).is_err());
    assert_eq!(list(&p), ["A0", "  B1", "  C2"]);
    // Out again: C after A, at the top level
    p.restructure(|d| move_bookmark(d, 2, 0, Place::After)).unwrap();
    assert_eq!(list(&p), ["A0", "  B1", "C2"]);
    // Moving a bookmark takes the ones inside it along
    p.restructure(|d| move_bookmark(d, 0, 2, Place::After)).unwrap();
    assert_eq!(list(&p), ["C2", "A0", "  B1"]);
    // Point B at another page
    p.restructure(|d| set_bookmark_page(d, 2, 2)).unwrap();
    assert_eq!(list(&p), ["C2", "A0", "  B2"]);
}
#[test]
fn bookmark_neighbours() {
    use crate::ui::{bookmark_next, bookmark_parent, bookmark_prev};
    // A, A1, A2, B, B1
    let d = [0, 1, 1, 0, 1];
    assert_eq!((bookmark_prev(&d, 0), bookmark_next(&d, 0), bookmark_parent(&d, 0)), (None, Some(3), None));
    assert_eq!((bookmark_prev(&d, 1), bookmark_next(&d, 1), bookmark_parent(&d, 1)), (None, Some(2), Some(0)));
    assert_eq!((bookmark_prev(&d, 2), bookmark_next(&d, 2), bookmark_parent(&d, 2)), (Some(1), None, Some(0)));
    assert_eq!((bookmark_prev(&d, 3), bookmark_next(&d, 3), bookmark_parent(&d, 3)), (Some(0), None, None));
    assert_eq!((bookmark_prev(&d, 4), bookmark_next(&d, 4), bookmark_parent(&d, 4)), (None, None, Some(3)));
}
#[test]
fn radio_required_and_sums() {
    use crate::structure::*;
    let _g = lock();
    let mut p = Pdf::new().unwrap();
    p.insert_blank(0, 612., 792.).unwrap();
    p.restructure(|d| {
        let need = Rules { required: true, ..Default::default() };
        for (k, v) in ["Red", "Blue"].iter().enumerate() {
            add_field(d, 0, &Rect::new(50. + 40. * k as f64, 600., 66. + 40. * k as f64, 616.), Field::Radio, "color", &[v.to_string()], need)?;
        }
        for (k, n) in ["a", "b \"x\""].iter().enumerate() {
            add_field(d, 0, &Rect::new(50., 500. - 30. * k as f64, 150., 520. - 30. * k as f64), Field::Text, n, &[], Rules::default())?;
        }
        add_field(d, 0, &Rect::new(50., 400., 150., 420.), Field::Text, "total", &[], Rules { calc: Some(("SUM", &["a".into(), "b \"x\"".into()])), ..Default::default() })
    }).unwrap();
    p.enable_form();
    assert_eq!(unanswered(&doc(&p)), ["color"]);
    let tap = |p: &mut Pdf, x: f64, y: f64, t: &str| {
        for k in [0, 1, 2] { p.form_mouse(0, pt(x, 792. - y), k); }
        p.form_text(0, t);
    };
    tap(&mut p, 58., 608., "");
    tap(&mut p, 98., 608., "");
    tap(&mut p, 60., 510., "1,200.5");
    tap(&mut p, 60., 480., "3");
    assert!(p.form_recalc(&mut Default::default(), None).unwrap().0);
    // Still typing in the second box
    p.form_text(0, "4");
    p.form_blur();
    p.form_recalc(&mut Default::default(), None).unwrap();
    let f = fields(&doc(&p));
    let v = |n: &str| f.iter().find(|f| f.name == n).unwrap().value.clone();
    assert_eq!(v("color"), "Blue");
    assert!(["1234.50", "1243.50", "1204.50"].contains(&v("total").as_str()), "{}", v("total"));
    assert!(unanswered(&doc(&p)).is_empty());
    assert!(ink(&p, 0, Rect::new(100., 792. - 418., 148., 792. - 402.)) > 40);
}
#[test]
fn text_boxes_and_replies() {
    use crate::structure::TextBox;
    let _g = lock();
    let mut p = basic();
    p.rotate(&[1], 1).unwrap();
    let b = || TextBox { area: Rect::new(100., 100., 220., 120.), tip: Some(pt(300., 200.)), text: "Please check this figure – it looks (too) high".into(), lines: vec![], size: 12., color: [200, 0, 0] };
    for i in [0, 1] {
        p.write_box(i, None, b()).unwrap();
        let a = p.annots(i).unwrap().into_iter().find(|a| a.subtype == AN_FREETEXT).unwrap();
        assert!((a.rect.x0 - 94.).abs() < 1. && (a.rect.x1 - 306.).abs() < 1., "{:?}", a.rect);
        let r = p.read_box(i, a.index).unwrap();
        assert!((r.area.x0 - 100.).abs() < 1. && r.area.h() > 30. && r.tip.is_some() && r.color == [200, 0, 0], "{:?}", r.area);
        p.place_annot(i, a.index, &a.rect.shift(50., 0.)).unwrap();
        assert!((p.read_box(i, a.index).unwrap().area.x0 - 150.).abs() < 1.);
        p.add_reply(i, a.index, "Agreed").unwrap();
        let all = p.annots(i).unwrap();
        let r = all.iter().find(|r| r.contents == "Agreed").unwrap();
        assert!(r.reply_to == Some(a.index) && !r.date.is_empty());
        p.add_reply(i, r.index, "Me too").unwrap();
        let n = p.annots(i).unwrap().len();
        p.delete_annot(i, a.index).unwrap();
        assert_eq!(p.annots(i).unwrap().len(), n - 3);
    }
    assert!(again(&p).write_box(0, None, TextBox { text: "日本".into(), ..b() }).is_ok());
}
#[test]
fn signatures_are_checked() {
    use crate::cert::*;
    let _g = lock();
    let id = create("Ada Tester", "", "secret1").unwrap();
    let raw = std::fs::read(fx("basic.pdf")).unwrap();
    assert!(verify(&raw).unwrap().is_empty());
    let (once, _) = sign(&raw, &id, "secret1", "", "", Spot::Corner).unwrap();
    let v = verify(&once).unwrap();
    assert!(v.len() == 1 && v[0].verdict == Verdict::Good && !v[0].later && v[0].signer == "Ada Tester" && v[0].self_made, "{v:?}");
    let (twice, _) = sign(&once, &id, "secret1", "", "", Spot::Hidden).unwrap();
    let v = verify(&twice).unwrap();
    assert!(v.len() == 2 && v.iter().all(|s| s.verdict == Verdict::Good) && v[0].later && !v[1].later, "{v:?}");
    let mut bad = once.clone();
    let at = bad.windows(4).position(|w| w == b"/Pag").unwrap();
    bad[at + 1] = b'p';
    let v = verify(&bad);
    assert!(v.is_err() || v.unwrap().iter().all(|s| s.verdict == Verdict::Broken));
}
#[test]
fn pictures_turn_crop_and_swap() {
    let _g = lock();
    let mut p = Pdf::new().unwrap();
    p.insert_blank(0, 300., 300.).unwrap();
    // left half red, right half blue; top edge green
    let img = image::RgbaImage::from_fn(200, 100, |x, y| if y < 10 { image::Rgba([0, 200, 0, 255]) } else if x < 100 { image::Rgba([220, 0, 0, 255]) } else { image::Rgba([0, 0, 220, 255]) });
    for rot in 0..2 {
        p.rotate(&[0], rot).unwrap();
        p.add_image(0, &img, None, &Rect::new(50., 100., 250., 200.)).unwrap();
        let pic = |p: &Pdf| p.items(0).unwrap().into_iter().rev().find(|i| i.kind == ItemKind::Image).unwrap();
        let dot = |p: &Pdf, x: u32, y: u32| p.render(0, 1., true, false).unwrap().get_pixel(x, y).0;
        let it = pic(&p);
        p.turn_item(0, &it, 1).unwrap();
        let it = pic(&p);
        assert!((it.rect.x0 - 100.).abs() < 1. && (it.rect.y0 - 50.).abs() < 1., "{:?}", it.rect);
        assert!(dot(&p, 120, 80)[0] > 200 && dot(&p, 120, 220)[2] > 200 && dot(&p, 196, 80)[1] > 150);
        p.crop_item(0, &it, &Rect::new(100., 150., 200., 250.)).unwrap();
        let it = pic(&p);
        assert!((it.rect.y0 - 150.).abs() < 1.5 && (it.rect.y1 - 250.).abs() < 1.5, "{:?}", it.rect);
        assert!(dot(&p, 120, 80) == [255; 4] && dot(&p, 120, 220)[2] > 200 && p.item_image(0, &it).unwrap().width() >= 99);
        p.replace_item(0, &it, &image::RgbaImage::from_pixel(50, 100, image::Rgba([0, 0, 0, 255])), None).unwrap();
        let it = pic(&p);
        assert!((it.rect.w() * it.rect.h() - 5000.).abs() < 100., "{:?}", it.rect);
        p.delete_item(0, &it).unwrap();
    }
}
#[test]
fn splits_by_bookmark_and_size() {
    let _g = lock();
    let t = std::env::temp_dir().join(format!("pw-split-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&t);
    std::fs::create_dir(&t).unwrap();
    let mut p = basic();
    p.restructure(|d| { crate::structure::add_bookmark(d, None, "Part A/B: one", 1)?; crate::structure::add_bookmark(d, None, "Two", 2) }).unwrap();
    std::fs::write(t.join("x.pdf"), p.save().unwrap()).unwrap();
    let go = |o: &[(&str, &str)]| {
        let mut v = vec![];
        let o: BTreeMap<String, String> = o.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        tools::run("split", &[t.join("x.pdf")], None, &o, &mut |e| if let tools::Event::Output(p) = e { v.push(p) }).map(|_| v)
    };
    let names: Vec<String> = go(&[("mode", "bookmarks")]).unwrap().iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
    assert_eq!(names, ["x 1 Start.pdf", "x 2 Part A B one.pdf", "x 3 Two.pdf"]);
    assert_eq!(go(&[("mode", "size"), ("mb", "50")]).unwrap().len(), 1);
    assert_eq!(go(&[("mode", "size"), ("mb", "0.001")]).unwrap().len(), 3);
    std::fs::remove_dir_all(&t).unwrap();
}

#[test]
fn pages_flip_and_flip_back() {
    let _g = lock();
    for f in ["basic.pdf", "para.pdf"] {
        let mut p = Pdf::open(&fx(f), None).unwrap();
        let all: Vec<usize> = (0..p.page_count()).collect();
        p.add_shape(0, &Shape::Arrow, pt(100., 400.), pt(200., 450.), [200, 0, 0], 3., None).unwrap();
        for side in [true, false] {
            let before: Vec<_> = all.iter().map(|i| p.render(*i, 1., true, false).unwrap()).collect();
            let near = |a: &image::RgbaImage, b: &image::RgbaImage| a.pixels().zip(b.pixels()).filter(|(x, y)| (0..3).any(|c| x[c].abs_diff(y[c]) > 110)).count();
            p.flip(&all, side).unwrap();
            for i in &all {
                let want = if side { image::imageops::flip_horizontal(&before[*i]) } else { image::imageops::flip_vertical(&before[*i]) };
                let got = p.render(*i, 1., true, false).unwrap();
                // Form answers stay readable, so page 3 of the form differs a little.
                assert!(near(&want, &got) < 450, "{f} page {i}: {}", near(&want, &got));
            }
            p.flip(&all, side).unwrap();
            for i in &all { assert!(near(&before[*i], &p.render(*i, 1., true, false).unwrap()) < 40, "{f} {i} back"); }
        }
    }
}

fn everything(out: &[u8]) -> String {
    let d = lopdf::Document::load_mem(out).unwrap();
    d.objects.values().map(|o| match o {
        lopdf::Object::Stream(s) => format!("{:?}{}", s.dict, String::from_utf8_lossy(&s.decompressed_content().unwrap_or(s.content.clone()))),
        o => format!("{o:?}"),
    }).collect::<String>() + &format!("{:?}", d.trailer)
}
#[test]
fn redaction_keeps_other_text() {
    let _g = lock();
    let mut p = basic();
    // Only the number in the middle of "Secret SSN 123-45-6789 here"
    let c = p.chars(2).unwrap();
    let (a, n) = find_in(&c, "123-45-6789")[0];
    let r = c[a..a + n].iter().fold(c[a].r, |r, x| r.union(&x.r)).grow(0.3);
    let before = p.render(2, 2., false, false).unwrap();
    let (out, hard) = surgery::redact(&mut p, &BTreeMap::from([(2usize, vec![r])]), false).unwrap();
    assert_eq!(hard, 0);
    let all = everything(&out);
    assert!(!all.contains("123-45") && !all.contains("6789"));
    let q = Pdf::load(Arc::new(out), None).unwrap();
    let t = q.text(2).unwrap();
    assert!(t.contains("Secret SSN") && t.contains("here") && t.contains("Public line") && !t.contains("123"), "{t}");
    assert!(ink(&q, 2, r) as f64 > (r.w() * 2.).floor() * (r.h() * 2.).floor() * 0.95);
    let after = q.render(2, 2., false, false).unwrap();
    let moved = before.enumerate_pixels().filter(|(x, y, a)| a[0].abs_diff(after.get_pixel(*x, *y)[0]) > 60 && !r.grow(1.).contains(pt(*x as f64 / 2., *y as f64 / 2.))).count();
    assert!(moved < 30, "{moved}");
    // The form answer elsewhere on the page survives; a mark over it removes it.
    assert!(all.contains("Hidden Person"));
    let field = Rect::new(60., 792. - 425., 280., 792. - 400.);
    let (out, _) = surgery::redact(&mut basic(), &BTreeMap::from([(2usize, vec![field])]), false).unwrap();
    assert!(!everything(&out).contains("Hidden Person") && everything(&out).contains("123-45"));
}
#[test]
fn redaction_paints_into_pictures() {
    let _g = lock();
    let mut p = Pdf::new().unwrap();
    p.insert_blank(0, 300., 300.).unwrap();
    let img = image::RgbaImage::from_pixel(100, 100, image::Rgba([250, 40, 40, 255]));
    p.add_image(0, &img, None, &Rect::new(50., 50., 250., 250.)).unwrap();
    let (out, hard) = surgery::redact(&mut p, &BTreeMap::from([(0usize, vec![Rect::new(100., 100., 150., 150.)])]), false).unwrap();
    assert_eq!(hard, 0);
    let mut q = Pdf::load(Arc::new(out.clone()), None).unwrap();
    let it = q.items(0).unwrap().into_iter().find(|i| i.kind == ItemKind::Image).unwrap();
    let pic = q.item_image(0, &it).unwrap();
    assert!(pic.get_pixel(35, 35)[0] == 0 && pic.get_pixel(60, 60)[0] > 200 && pic.get_pixel(10, 35)[0] > 200);
    // The untouched original is gone from the file.
    let n = lopdf::Document::load_mem(&out).unwrap().objects.values().filter(|o| o.as_stream().is_ok_and(|s| s.dict.get(b"Subtype").and_then(|t| t.as_name()).is_ok_and(|t| t == b"Image"))).count();
    assert_eq!(n, 1);
    q.rotate(&[0], 1).unwrap();
    let (out, hard) = surgery::redact(&mut q, &BTreeMap::from([(0usize, vec![Rect::new(50., 50., 80., 80.)])]), false).unwrap();
    let q = Pdf::load(Arc::new(out), None).unwrap();
    assert!(hard == 0 && q.render(0, 1., false, false).unwrap().get_pixel(60, 60)[0] < 5);
}
/// Marks a band across the middle of every page and leaves the results for an outside check.
#[test]
#[ignore]
fn corpus_redact() {
    let _g = lock();
    for f in std::fs::read_dir(std::env::var("PAGEWRIGHT_CORPUS").unwrap()).unwrap().map(|f| f.unwrap().path()) {
        let Ok(mut p) = Pdf::open(&f, None) else { continue };
        let mut areas = BTreeMap::new();
        for i in 0..p.page_count().min(4) {
            let c: Vec<Ch> = p.chars(i).unwrap().into_iter().filter(|c| c.c.is_alphanumeric()).collect();
            if let Some(m) = c.get(c.len() / 2) { areas.insert(i, vec![Rect::new(m.r.x0 - 1., m.r.y0, m.r.x0 + 60., m.r.y1)]); }
        }
        if areas.is_empty() { continue; }
        let (out, hard) = surgery::redact(&mut p, &areas, false).unwrap();
        let n = f.file_stem().unwrap().to_string_lossy().into_owned();
        std::fs::write(format!("/tmp/red/{n}.pdf"), out).unwrap();
        println!("R {n} {hard}/{} {}", areas.len(), areas.iter().map(|(i, r)| format!("{i}:{:.2},{:.2},{:.2},{:.2}", r[0].x0, r[0].y0, r[0].x1, r[0].y1)).collect::<Vec<_>>().join(" "));
    }
}

// ------------------------------------------------------------------ 0.4

fn tool(id: &str, files: &[PathBuf], o: &[(&str, &str)]) -> (Vec<PathBuf>, Vec<String>) {
    let dir = std::env::temp_dir().join(format!("pw-{id}-{}", rand::random::<u32>()));
    let o: BTreeMap<String, String> = o.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
    let (mut v, mut n) = (vec![], vec![]);
    tools::run(id, files, Some(&dir), &o, &mut |e| match e { tools::Event::Output(p) => v.push(p), tools::Event::Note(s) => n.push(s), tools::Event::Hit(_, p, s) => n.push(format!("{p}:{s}")), _ => {} }).unwrap();
    (v, n)
}
#[test]
fn diff_is_right() {
    use crate::extra::*;
    for (a, b) in [("", ""), ("abc", "abc"), ("abc", ""), ("", "xy"), ("kitten", "sitting"), ("abcabba", "cbabac"), ("aaaa", "aa"), ("xabcx", "yabcyz")] {
        let (x, y): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
        let e = diff(&x, &y, 100).unwrap();
        let old: String = e.iter().filter_map(|e| match e { Edit::Same(i, _) | Edit::Old(i) => Some(x[*i]), _ => None }).collect();
        let new: String = e.iter().filter_map(|e| match e { Edit::Same(_, j) | Edit::New(j) => Some(y[*j]), _ => None }).collect();
        assert!(old == a && new == b && e.iter().all(|e| !matches!(e, Edit::Same(i, j) if x[*i] != y[*j])), "{a} {b} {e:?}");
    }
    assert_eq!(diff(&[1, 2, 3, 4, 5], &[1, 2, 9, 4, 5], 100).unwrap().iter().filter(|e| matches!(e, Edit::Same(..))).count(), 4);
}
#[test]
fn compare_lists_wording_and_lines_up_pages() {
    let _g = lock();
    let t = std::env::temp_dir();
    let mut p = basic();
    let (it, _, st) = text_item(&p, 0, "Invoice");
    p.edit_text(0, &it, "Invoice number 4471 for April", &st).unwrap();
    p.insert_blank(0, 612., 792.).unwrap();
    p.add_text(0, pt(50., 50.), "Completely new opening page", &Style::default()).unwrap();
    std::fs::write(t.join("pwcmp.pdf"), p.save().unwrap()).unwrap();
    let (v, n) = tool("compare", &[fx("basic.pdf"), t.join("pwcmp.pdf")], &[]);
    let r = Pdf::open(&v[0], None).unwrap();
    let s = r.text(0).unwrap();
    assert!(s.contains("Removed: March") && s.contains("Added: April") && s.contains("not in the old version"), "{s}");
    assert!(n[0].contains("page 1, 2."), "{n:?}");
}
#[test]
fn logo_is_stored_once_and_comes_off() {
    let _g = lock();
    let f = std::env::temp_dir().join("pwlogo.png");
    image::RgbaImage::from_fn(300, 150, |x, y| image::Rgba([x as u8, y as u8, 77, 255])).save(&f).unwrap();
    let mut p = Pdf::new().unwrap();
    for i in 0..30 { p.insert_blank(i, 612., 792.).unwrap(); }
    let mut o = tools::defaults(tools::find("logo").unwrap());
    o.insert("file".into(), f.to_string_lossy().into());
    tools::set_layer(&mut p, "logo", "x", Some(&o)).unwrap();
    let pics = |p: &Pdf| doc(p).objects.values().filter(|o| o.as_stream().is_ok_and(|s| s.dict.get(b"Subtype").and_then(|t| t.as_name()).is_ok_and(|t| t == b"Image"))).count();
    assert_eq!(pics(&p), 1);
    assert!(ink(&p, 29, Rect::new(30., 30., 140., 80.)) > 10000);
    tools::set_layer(&mut p, "logo", "x", None).unwrap();
    assert!(pics(&p) == 0 && ink(&p, 29, Rect::new(30., 30., 140., 80.)) == 0);
}
#[test]
fn scans_get_straight_and_white() {
    let _g = lock();
    // Lines of "text", leaning 2 degrees on gray paper, with specks
    let a = 2f64.to_radians();
    let img = image::RgbaImage::from_fn(1000, 1300, |x, y| {
        let (dx, dy) = (x as f64 - 500., y as f64 - 650.);
        let (u, v) = (dx * a.cos() + dy * a.sin() + 500., -dx * a.sin() + dy * a.cos() + 650.);
        let ink = u > 120. && u < 880. && v > 150. && v < 1150. && v.rem_euclid(40.) < 14. && u.rem_euclid(23.) < 15.;
        let speck = x % 211 == 7 && y % 173 == 5;
        let g = if ink || speck { 40 } else { 200 - (x / 25) as u8 };
        image::Rgba([g, g, g, 255])
    });
    assert!((crate::tidy::lean(&img) - 2.).abs() < 0.15, "{}", crate::tidy::lean(&img));
    let mut p = Pdf::new().unwrap();
    p.insert_blank(0, 500., 650.).unwrap();
    p.add_image(0, &img, None, &Rect::new(0., 0., 500., 650.)).unwrap();
    let t = p.tidy_scan(0, &crate::tidy::Clean { straighten: true, whiten: true, specks: true }).unwrap().unwrap();
    assert!((t - 2.).abs() < 0.15);
    let r = p.render(0, 2., false, false).unwrap();
    assert!(r.get_pixel(60, 600)[0] > 250 && r.get_pixel(940, 1200)[0] > 250);
    assert_eq!(crate::tidy::lean(&r), 0.);
    let dark = (0..100).flat_map(|x| (0..1300).map(move |y| (x, y))).filter(|(x, y)| r.get_pixel(*x, *y)[0] < 128).count();
    assert!(dark == 0, "{dark} specks left");
}
#[test]
fn labels_layers_posters_and_bundles() {
    use crate::structure::*;
    let _g = lock();
    let mut p = basic();
    p.restructure(|d| set_page_labels(d, &[(Some('r'), String::new(), 1), (Some('r'), String::new(), 2), (Some('D'), "A-".into(), 1)])).unwrap();
    assert_eq!(page_labels(&doc(&p)).iter().map(spell_label).collect::<Vec<_>>(), ["i", "ii", "A-1"]);
    assert_eq!(spell_label(&(Some('A'), String::new(), 28)), "BB");
    p.restructure(|d| {
        let g = d.add_object(lopdf::dictionary! { "Type" => "OCG", "Name" => text("Notes") });
        d.catalog_mut()?.set("OCProperties", lopdf::dictionary! { "OCGs" => vec![g.into()], "D" => lopdf::dictionary! {} });
        Ok(())
    }).unwrap();
    let l = layers(&doc(&p));
    assert!(l.len() == 1 && l[0].1 == "Notes" && l[0].2);
    p.restructure(|d| { let id = layers(d)[0].0; show_layer(d, id, false) }).unwrap();
    assert!(!layers(&doc(&p))[0].2);
    let (v, n) = tool("poster", &[fx("basic.pdf")], &[("across", "2"), ("sheet", "letter")]);
    let q = Pdf::open(&v[0], None).unwrap();
    assert!(q.page_count() >= 12 && n[0].contains("2 sheets across"), "{} {n:?}", q.page_count());
    assert!(q.text(0).unwrap().contains("Invoice") && q.page_size(0) == (612., 792.));
    let (v, _) = tool("portfolio", &[fx("basic.pdf"), fx("para.pdf")], &[]);
    let q = Pdf::open(&v[0], None).unwrap();
    assert!(attachments(&doc(&q)).len() == 2 && q.text(0).unwrap().contains("para.pdf"));
}
#[test]
fn actions_chain_and_folders_search() {
    let _g = lock();
    let (v, _) = tool("action", &[fx("basic.pdf")], &[("steps", r#"[["rotate",{"angle":"90"}],["header",{"tl":"Copy {n}"}],["extract",{"pages":"1"}]]"#)]);
    let p = Pdf::open(&v[0], None).unwrap();
    assert!(p.page_count() == 1 && p.page_size(0) == (792., 612.) && p.text(0).unwrap().contains("Copy 1"));
    let (_, n) = tool("findin", &[], &[("folder", fx("").to_str().unwrap()), ("text", "public LINE")]);
    assert!(n[0].starts_with("2:") && n.last().unwrap().starts_with("1 page matches"), "{n:?}");
}
#[test]
fn comments_resolve_and_export() {
    let _g = lock();
    let mut p = basic();
    p.add_note(0, pt(50., 50.), "=Check this", [255, 220, 0]).unwrap();
    let k = p.annots(0).unwrap()[0].index;
    p.resolve(0, k, true).unwrap();
    assert!(p.annots(0).unwrap().len() == 1 && p.annots(0).unwrap()[0].resolved);
    let f = std::env::temp_dir().join("pwnotes.pdf");
    std::fs::write(&f, p.save().unwrap()).unwrap();
    let s = std::fs::read_to_string(&tool("comments", &[f.clone()], &[("format", "csv")]).0[0]).unwrap();
    assert!(s.contains("'=Check this") && s.contains("yes"), "{s}");
    let q = Pdf::open(&tool("comments", &[f], &[]).0[0], None).unwrap();
    assert!(q.text(0).unwrap().contains("Resolved"));
    p.resolve(0, k, false).unwrap();
    assert!(!p.annots(0).unwrap()[0].resolved);
}

#[test]
fn finds_blanks_and_fills_from_tables() {
    use crate::structure::*;
    let _g = lock();
    let mut p = Pdf::new().unwrap();
    p.insert_blank(0, 612., 792.).unwrap();
    p.add_text(0, pt(60., 90.), "Full name: ______________________", &Style::default()).unwrap();
    p.add_text(0, pt(60., 140.), "City:", &Style::default()).unwrap();
    p.restructure(|d| { let id = d.get_pages()[&1]; crate::content::over(d, id, b"q 0 G 1 w 95 640 m 300 640 l S 60 600 10 10 re S 60 500 200 60 re S Q ".to_vec()) }).unwrap();
    p.add_text(0, pt(76., 182.), "I agree", &Style { size: 10., ..Default::default() }).unwrap();
    let b = crate::forms::blanks(&p, 0).unwrap();
    let got: Vec<(Field, &str)> = b.iter().map(|b| (b.kind, b.name.as_str())).collect();
    assert_eq!(got, [(Field::Text, "Full name"), (Field::Text, "City"), (Field::Check, "I agree"), (Field::Multiline, "")]);
    let m = p.view_matrix(0).unwrap().inv();
    p.restructure(|d| b.iter().try_for_each(|b| add_field(d, 0, &m.rect(&b.area), b.kind, &b.name, &[], Rules { date: b.name == "City", ..Default::default() }))).unwrap();
    assert!(is_date(&doc(&p), 0, 1) && !is_date(&doc(&p), 0, 0));
    let t = std::env::temp_dir();
    std::fs::write(t.join("pwform.pdf"), p.save().unwrap()).unwrap();
    std::fs::write(t.join("pwform.csv"), "Full name;City;I agree;Extra\n\"Ada \"\"A\"\" (L)\";Köln;yes;1\nBob;Rome;no;2\n").unwrap();
    let (v, n) = tool("formfill", &[t.join("pwform.pdf")], &[("data", t.join("pwform.csv").to_str().unwrap())]);
    assert!(v.len() == 2 && n[0].contains("Extra"), "{v:?} {n:?}");
    let mut q = Pdf::open(&v[0], None).unwrap();
    q.enable_form();
    assert!(fields(&doc(&q)).iter().any(|f| f.value == "Ada \"A\" (L)"));
    assert!(ink(&q, 0, b[2].area.grow(-2.)) > 20);
    q.flatten().unwrap();
    assert!(again(&q).text(0).unwrap().contains("Ada \"A\" (L)"));
    let c = std::fs::read_to_string(&tool("formdata", &v, &[]).0[0]).unwrap();
    assert!(c.contains("Full name,City,I agree") && c.contains("Köln,Yes") && c.contains("Bob,Rome,"), "{c}");
}
#[test]
fn tags_for_screen_readers() {
    let _g = lock();
    for f in ["basic.pdf", "para.pdf", "table.pdf"] {
        let mut p = Pdf::open(&fx(f), None).unwrap();
        if f == "basic.pdf" { p.add_image(0, &image::RgbaImage::from_pixel(20, 20, image::Rgba([200, 0, 0, 255])), None, &Rect::new(400., 400., 450., 450.)).unwrap(); }
        let before: Vec<_> = (0..p.page_count()).map(|i| p.render(i, 1., true, false).unwrap()).collect();
        let text = p.text(0).unwrap();
        let alts = BTreeMap::from([((0, 0), "A red box".to_string())]);
        for _ in 0..2 {
            assert_eq!(crate::access::tag(&mut p, "My title", "en-US", &alts).unwrap(), 0, "{f}");
            for (i, b) in before.iter().enumerate() { assert!(b.pixels().zip(p.render(i, 1., true, false).unwrap().pixels()).all(|(a, c)| a[0].abs_diff(c[0]) < 40), "{f} {i}"); }
            assert_eq!(p.text(0).unwrap(), text);
        }
        let l = crate::access::look(&p).unwrap();
        assert!(l.tagged && l.title == "My title" && l.lang == "en-US" && l.unnamed_fields == 0);
        if f == "basic.pdf" { assert_eq!(l.pictures, [(0, 0, "A red box".to_string())]); }
        std::fs::write(std::env::temp_dir().join(format!("pwtag_{f}")), p.save().unwrap()).unwrap();
        let kinds = doc(&p).objects.values().filter_map(|o| o.as_dict().ok()?.get(b"S").ok()?.as_name().ok().map(|n| String::from_utf8_lossy(n).into_owned())).fold(BTreeMap::<String, usize>::new(), |mut m, k| { *m.entry(k).or_default() += 1; m });
        println!("{f} {kinds:?}");
        assert_eq!(kinds.contains_key("Table"), f == "table.pdf", "{f} {kinds:?}");
    }
}

#[test]
fn spelling() {
    use crate::spell::*;
    load("en_US");
    let t = "The quikc brown fox’s e-mail (PDF) costs $40 at a.b@c.com, isn't recieve?";
    assert_eq!(wrong(t).into_iter().map(|r| &t[r]).collect::<Vec<_>>(), ["quikc", "recieve"]);
    assert!(suggest("recieve").contains(&"receive".to_string()));
    learn("quikc", false);
    assert_eq!(wrong(t).len(), 1);
}
#[test]
fn paragraphs_align_space_and_make_room() {
    let _g = lock();
    let find = |p: &Pdf, s: &str| p.paras(0).unwrap().into_iter().find(|q| q.text.starts_with(s)).unwrap_or_else(|| panic!("{s}: {:?}", p.paras(0).unwrap().iter().map(|q| q.text.clone()).collect::<Vec<_>>()));
    let base = para_doc();
    let q = find(&base, "The quick");
    for (a, side) in [(Align::Right, 1), (Align::Center, 0)] {
        let mut p = para_doc();
        p.rewrite(0, &[q.rewrite(&q.text, &q.style).lay_out(Some(a), 1.)]).unwrap();
        let last = p.items(0).unwrap().into_iter().find(|i| matches!(&i.kind, ItemKind::Text { text, .. } if text.starts_with("estimates"))).unwrap().rect;
        if side == 1 { assert!((last.x1 - q.rect.x1).abs() < 2., "{last:?}") } else { assert!(((last.x0 + last.x1) / 2. - (q.rect.x0 + q.rect.x1) / 2.).abs() < 2., "{last:?}") }
    }
    let mut p = para_doc();
    let (below, was) = (find(&p, "Gradient").rect, p.spots(0).unwrap());
    p.rewrite(0, &[q.rewrite(&format!("{} {}", q.text, q.text), &q.style).lay_out(None, 1.5)]).unwrap();
    assert!(p.grown > 40., "{}", p.grown);
    let d = p.grown;
    assert!(p.make_room(0, &q.rect, d, &was).unwrap());
    let now = find(&p, "Gradient").rect;
    let new = find(&p, "The quick");
    assert!(new.rect.y1 < now.y0 && new.line_count() == 5, "{} {:?}", new.line_count(), new.rect);
    assert!((now.y0 - below.y0 - d).abs() < 1., "{now:?} {below:?} {d}");
    // Bullets: the second line of an item hangs under its text.
    let mut p = para_doc();
    p.rewrite(0, &[q.rewrite(&format!("1. {}\n2. Short", q.text), &q.style)]).unwrap();
    let c = p.chars(0).unwrap();
    let at = |t: &str| c[find_in(&c, t)[0].0].r;
    let (one, two) = (at("1. The"), at("2. Short"));
    let second = c.iter().filter(|x| !x.c.is_whitespace() && x.r.y0 > one.y0 + 8. && x.r.y0 < one.y0 + 18.).map(|x| x.r.x0).fold(1e9, f64::min);
    assert!((one.x0 - two.x0).abs() < 1.5 && second > one.x0 + 6., "{one:?} {two:?} {second}");
}
#[test]
fn drawn_shapes_change_alone() {
    let _g = lock();
    // Two lines under a scaled, flipped page matrix, one filled box, one clip box that must not count
    let mut d = lopdf::Document::with_version("1.5");
    let pages = d.new_object_id();
    let c = d.add_object(lopdf::Stream::new(lopdf::dictionary! {}, b"q 0 0 500 500 re W n Q q 0.5 0 0 -0.5 0 600 cm 4 w 100 100 m 300 100 l S 1 0 0 rg 100 200 100 60 re f 0 0 1 RG 400 200 m 500 300 l 400 300 l s Q".to_vec()));
    let pg = d.add_object(lopdf::dictionary! { "Type" => "Page", "Parent" => pages, "Contents" => c, "MediaBox" => vec![0.into(), 0.into(), 400.into(), 600.into()] });
    d.objects.insert(pages, lopdf::Object::Dictionary(lopdf::dictionary! { "Type" => "Pages", "Kids" => vec![pg.into()], "Count" => 1 }));
    let cat = d.add_object(lopdf::dictionary! { "Type" => "Catalog", "Pages" => pages });
    d.trailer.set("Root", cat);
    let mut v = vec![];
    d.save_to(&mut v).unwrap();
    let mut p = Pdf::load(Arc::new(v), None).unwrap();
    let s = p.shapes(0).unwrap();
    assert_eq!(s.len(), 3);
    let (o, r) = s[1];
    assert!((r.x0 - 50.).abs() < 1.5 && (r.y0 - 100.).abs() < 1.5, "{r:?}");
    let to = Rect::new(r.x0 + 100., r.y0 + 200., r.x1 + 150., r.y1 + 230.);
    p.place_shape(0, o, &r, &to).unwrap();
    assert_eq!(ink(&p, 0, r), 0);
    assert!(ink(&p, 0, to) > 3000);
    let now = p.shapes(0).unwrap();
    assert!((now[1].1.x0 - to.x0).abs() < 1.5 && (now[1].1.y1 - to.y1).abs() < 1.5, "{:?}", now[1].1);
    assert_eq!(now[0].1.x0, s[0].1.x0);
    p.paint_shape(0, now[0].0, &now[0].1, [0, 160, 0], Some(10.)).unwrap();
    let l = p.shapes(0).unwrap()[0].1;
    let img = p.render(0, 1., true, false).unwrap();
    assert_eq!(img.get_pixel(100, 50).0[..3], [0, 160, 0]);
    assert_eq!(img.get_pixel(100, 53).0[..3], [0, 160, 0]); // 10 points thick on the page
    assert_eq!(img.get_pixel(100, 57).0[..3], [255, 255, 255]);
    p.delete_shape(0, 0, &l).unwrap();
    assert_eq!(p.shapes(0).unwrap().len(), 2);
}
#[test]
fn polygons_and_clouds() {
    let _g = lock();
    let p = basic();
    let n = p.annots(0).unwrap().len();
    for (k, f) in [Shape::Poly as fn(Vec<Pt>) -> Shape, Shape::Cloud].into_iter().enumerate() {
        let y = 300. + k as f64 * 180.;
        let v = vec![pt(100., y), pt(220., y), pt(220., y + 100.), pt(100., y + 100.)];
        p.add_shape(0, &f(v), pt(0., 0.), pt(0., 0.), [200, 0, 0], 2., None).unwrap();
        // Bumps stick out of a cloud and not out of a polygon.
        let out = ink(&p, 0, Rect::new(120., y - 8., 200., y - 3.));
        assert_eq!(out > 20, k == 1, "{k} {out}");
    }
    assert_eq!(p.annots(0).unwrap().len(), n + 2);
}
#[cfg(not(windows))]
#[test]
fn printer_choices() {
    let v = crate::print::parse_choices("PageSize/Media Size: *Letter A4 Custom.WIDTHxHEIGHT\nDuplex/2-Sided: None *DuplexNoTumble\nColorModel/Color: *Gray RGB\nFoo/Bar: a b\n");
    assert_eq!(v.iter().map(|c| (c.label, c.now.as_str(), c.values.len())).collect::<Vec<_>>(), [("Paper", "Letter", 2), ("Sides", "DuplexNoTumble", 2), ("Color", "Gray", 2)]);
}
#[test]
fn signs_into_a_field_or_a_box() {
    use crate::{cert::{create, sign, Spot}, structure::*};
    let _g = lock();
    let id = create("Ada Lovelace", "a@b.c", "secret1").unwrap();
    let mut p = basic();
    p.enable_form();
    let r = Rect::new(100., 400., 320., 460.);
    p.restructure(|d| add_field(d, 0, &r, Field::Sign, "", &[], Rules::default())).unwrap();
    let v = p.save().unwrap();
    let name = doc(&p).get_dictionary(*doc(&p).get_pages().get(&1).unwrap()).ok().and_then(|_| (0..30).find_map(|k| empty_sign(&doc(&p), 0, k))).unwrap();
    let (one, _) = sign(&v, &id, "secret1", "", "", Spot::Field(name.clone())).unwrap();
    assert!(one.starts_with(&v));
    assert!(sign(&one, &id, "secret1", "", "", Spot::Field(name)).is_err(), "signed twice");
    let b = Rect::new(60., 500., 200., 540.);
    let (two, _) = sign(&one, &id, "secret1", "", "", Spot::Area(1, b)).unwrap();
    let q = Pdf::load(Arc::new(two), None).unwrap();
    assert!(q.annots(1).unwrap().len() >= 1);
}
#[test]
fn writes_the_worlds_scripts() {
    let _g = lock();
    let mut p = basic();
    let all = ["日本語のテキスト、漢字", "简体中文测试 PDF 2026", "한국어 텍스트", "مرحبا بالعالم 123", "שלום עולם (בדיקה)", "नमस्ते दुनिया", "e\u{301}a"];
    for (k, t) in all.iter().enumerate() {
        p.add_text(1, pt(60., 60. + 40. * k as f64), t, &Style { size: 20., bold: k == 1, ..Default::default() }).unwrap();
    }
    let v = p.save().unwrap();
    assert!(v.len() < 250_000, "{}", v.len());
    std::fs::write("/tmp/world.pdf", &v).ok();
    let q = again(&p);
    let got: Vec<String> = q.items(1).unwrap().into_iter().filter_map(|i| match i.kind { ItemKind::Text { text, .. } => Some(text), _ => None }).collect();
    for t in &all {
        assert!(got.iter().any(|g| g.trim_end() == *t), "{t} in {got:?}");
    }
    // Typing into what was written: Chinese re-wraps, Hebrew keeps its order.
    for (has, was, now) in [("简体", "测试", "新的测试"), ("שלום", "עולם", "לכולם עולם")] {
        let q = p.paras(1).unwrap().into_iter().find(|q| q.text.contains(has)).unwrap();
        let new = q.text.trim_end().replace(was, now);
        p.rewrite(1, &[q.rewrite(&new, &q.style)]).unwrap();
        let t: Vec<String> = p.paras(1).unwrap().into_iter().map(|q| q.text).collect();
        assert!(t.iter().any(|t| t.trim_end() == new), "{new} in {t:?}");
    }
    let lines = p.wrap_text("日本語の文章は、単語の間に空白がありません。", &Style::default(), 100.);
    assert!(lines.len() > 2 && lines.iter().all(|l| !l.starts_with(['、', '。']) && p.text_width(l, &Style::default()) < 101.), "{lines:?}");
    // A box on the page
    let t = crate::structure::TextBox { area: Rect::new(300., 400., 460., 440.), tip: None, text: "مرحبا\nПривет 漢字".into(), lines: vec![], size: 14., color: [0, 0, 0] };
    p.write_box(0, None, t).unwrap();
    std::fs::write("/tmp/world.pdf", p.save().unwrap()).ok();
}
#[test]
fn form_scripts() {
    use crate::{formjs::*, structure};
    let f = |n: &str, v: &str, c: &str, fm: &str, ck: &str, was: Option<&str>| { let o = |s: &str| (!s.is_empty()).then(|| s.to_string()); Field { name: n.into(), kind: "text".into(), value: v.into(), calc: o(c), format: o(fm), check: o(ck), was: was.map(Into::into), ..Default::default() } };
    let out = eval(&Input {
        fields: vec![
            f("price", "1,250.5", "", "AFNumber_Format(2, 0, 0, 0, '$', true);", "", None),
            f("qty", "3", "", "", "", None),
            f("tax", "", "var p = AFMakeNumber(this.getField('price').value); event.value = round2(p * getField('qty').value * 0.2);", "AFNumber_Format(2, 2, 0, 0, ' €', false);", "", None),
            f("when", "3/7/2026", "", "AFDate_FormatEx('d mmm yyyy');", "", None),
            f("age", "300", "", "", "AFRange_Validate(true, 0, true, 120);", Some("30")),
            f("loop", "", "while (true) {}", "", "", None),
            f("bad", "x", "this.nope.nope();", "", "", None),
            f("rate", "0.075", "", "AFPercent_Format(1, 0);", "", None),
            f("tel", "5551234567", "", "AFSpecial_Format(2);", "", None),
        ],
        shared: vec!["function round2(x) { return Math.round(x * 100) / 100; }".into()],
        order: vec!["tax".into(), "loop".into(), "bad".into()],
        press: Some(("go".into(), "getField('tel').hidden = true; app.alert('Hi ' + util.printf('%05.1f|%,0.2f', 3.14159, 1234567.891));".into())),
    }).unwrap();
    assert_eq!(out.set["tax"], "750.3");
    assert_eq!(out.set["age"], "30");
    assert_eq!(out.show["price"], "$1,250.50");
    assert_eq!(out.show["tax"], "750,30 €");
    assert_eq!(out.show["when"], "3 Jul 2026");
    assert_eq!(out.show["rate"], "7.5%");
    assert_eq!(out.show["tel"], "(555) 123-4567");
    assert!(out.hide["tel"]);
    assert_eq!(out.say, ["Enter a number from 0 to 120.", "Hi 003.1|1,234,567.89"]);

    let _g = lock();
    let mut p = basic();
    p.enable_form();
    p.restructure(|d| {
        for (k, n) in ["a", "b"].iter().enumerate() {
            structure::add_field(d, 0, &Rect::new(72., 400. + 30. * k as f64, 200., 420. + 30. * k as f64), structure::Field::Text, n, &[], Default::default())?;
        }
        let id = |d: &lopdf::Document, n: &str| structure::fields(d).into_iter().find(|f| f.name == n).unwrap().id;
        let js = |s: &str| lopdf::dictionary! { "S" => "JavaScript", "JS" => lopdf::Object::string_literal(s) };
        let b = id(d, "b");
        d.get_object_mut(b)?.as_dict_mut()?.set("AA", lopdf::dictionary! { "C" => js("event.value = getField('a').value * 2 + 1;"), "F" => js("AFNumber_Format(2, 0, 0, 0, '$', true);") });
        let root = d.trailer.get(b"Root")?.as_reference()?;
        let form = d.get_dictionary(root)?.get(b"AcroForm")?.as_reference()?;
        d.get_object_mut(form)?.as_dict_mut()?.set("CO", vec![b.into()]);
        crate::forms::fill(d, &[("a".to_string(), "1000".to_string())].into())?;
        assert_eq!(structure::values(d)["b"], "2001");
        Ok(())
    }).unwrap();
    let v = p.save().unwrap();
    assert!(everything(&v).contains("($2,001.00) Tj"));
    std::fs::write(std::env::temp_dir().join("js.pdf"), v).ok();
}
#[test]
#[ignore]
fn corpus_tags() {
    let _g = lock();
    for f in std::fs::read_dir(std::env::var("PAGEWRIGHT_CORPUS").unwrap()).unwrap().map(|f| f.unwrap().path()) {
        let Ok(mut p) = Pdf::open(&f, None) else { continue };
        if p.page_count() > 40 { continue; }
        let r = crate::access::tag(&mut p, "T", "en", &BTreeMap::new());
        let n = |k: &str| doc(&p).objects.values().filter(|o| o.as_dict().is_ok_and(|d| d.get(b"S").is_ok_and(|s| s.as_name().is_ok_and(|s| s == k.as_bytes())))).count();
        println!("{} pages {} failed {:?} tables {} links {}", f.file_name().unwrap().to_string_lossy(), p.page_count(), r.map_err(|e| e.to_string()), n("Table"), n("Link"));
        std::fs::write(std::path::Path::new("/tmp/tg").join(f.file_name().unwrap()), p.save().unwrap()).ok();
    }
}
#[test]
fn locks_to_people() {
    use crate::cert::*;
    let _g = lock();
    let ids: Vec<Vec<u8>> = ["Ann", "Bob", "Eve"].iter().map(|n| create(n, "", "secret1").unwrap()).collect();
    let (name, ann) = public_part(&ids[0], "secret1").unwrap();
    let bob = public_part(&ids[1], "secret1").unwrap().1;
    assert_eq!(name, "Ann");
    let src = basic().save().unwrap();
    let v = lock_to(&src, &[ann, bob]).unwrap();
    assert!(locked_to_people(&v) && !locked_to_people(&src));
    assert!(Pdf::load(Arc::new(v.clone()), None).is_err());
    for id in &ids[..2] {
        let open = Pdf::load(Arc::new(unlock(&v, id, "secret1").unwrap()), None).unwrap();
        assert_eq!((open.page_count(), open.text(0).unwrap(), open.is_encrypted()), (3, basic().text(0).unwrap(), false));
    }
    assert!(unlock(&v, &ids[2], "secret1").unwrap_err().to_string().contains("not locked for"));
    let t = std::env::temp_dir();
    std::fs::write(t.join("pw-people.pdf"), v).unwrap();
    std::fs::write(t.join("pw-bob.p12"), &ids[1]).unwrap();
    // One made by another program, if it is there
    if let (Ok(v), Ok(id)) = (std::fs::read(t.join("pyh.pdf")), std::fs::read(t.join("pyh.p12"))) {
        let open = Pdf::load(Arc::new(unlock(&v, &id, "secret1").unwrap()), None).unwrap();
        println!("other program: {}", open.text(0).unwrap().len());
    }
}
#[test]
fn media_goes_in_and_comes_out() {
    use crate::structure::*;
    let _g = lock();
    let mut p = basic();
    for (k, n) in ["clip.mp4", "part.stl", "run.exe"].iter().enumerate() {
        let r = Rect::new(60., 300. + 120. * k as f64, 220., 400. + 120. * k as f64);
        let v = p.view_matrix(0).unwrap();
        let x = p.restructure(|d| add_media(d, 0, &r, &v, n, vec![k as u8; 5000]));
        assert_eq!(x.is_ok(), k < 2);
        if k < 2 { assert!(ink(&p, 0, r) > 8000); }
    }
    let got: Vec<_> = p.annots(0).unwrap().iter().filter(|a| AN_MEDIA.contains(&a.subtype)).filter_map(|a| media_at(&doc(&p), 0, a.index)).collect();
    assert_eq!(got, [("clip.mp4".to_string(), vec![0; 5000]), ("part.stl".to_string(), vec![1; 5000])]);
    std::fs::write(std::env::temp_dir().join("pw-media.pdf"), p.save().unwrap()).unwrap();
}
#[test]
fn compressed_files_have_a_whole_index() {
    let _g = lock();
    let v = basic().save().unwrap();
    let c = crate::surgery::compress(&v, crate::surgery::Preset { dpi: 150., quality: 75 }, 792., &mut |_| {}).unwrap().unwrap();
    let t = String::from_utf8_lossy(&c);
    assert!(t.contains("/Index[0 ") || t.contains("\nxref\n0 "), "index must start at object 0");
    assert_eq!(Pdf::load(Arc::new(c), None).unwrap().text(0).unwrap(), basic().text(0).unwrap());
}
#[test]
fn old_compressed_files_are_mended() {
    let _g = lock();
    // Enough objects for several packed blocks, saved the way Compress used to
    let d = Pdf::new().unwrap();
    for i in 0..120 {
        d.insert_blank(i, 400., 400.).unwrap();
        d.write_line(i, pt(40., 60.), &format!("Page number {i}"), &Style::default()).unwrap();
    }
    d.close_pages();
    let mut doc = lopdf::Document::load_mem(&d.save().unwrap()).unwrap();
    doc.renumber_objects();
    let mut v = vec![];
    doc.save_with_options(&mut v, lopdf::SaveOptions::builder().use_object_streams(true).use_xref_streams(true).build()).unwrap();
    let p = Pdf::load(Arc::new(v), None).unwrap();
    assert_eq!(p.page_count(), 120);
    assert!((0..120).all(|i| p.text(i).unwrap().contains(&format!("Page number {i}"))));
}
#[test]
fn hidden_layers_really_go() {
    let _g = lock();
    let mut d = lopdf::Document::with_version("1.5");
    let pages = d.new_object_id();
    let font = d.add_object(lopdf::dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
    let (on, off) = (d.add_object(lopdf::dictionary! { "Type" => "OCG", "Name" => lopdf::Object::string_literal("seen") }), d.add_object(lopdf::dictionary! { "Type" => "OCG", "Name" => lopdf::Object::string_literal("secret layer") }));
    let c = d.add_object(lopdf::Stream::new(lopdf::dictionary! {}, b"/OC /A BDC BT /F 20 Tf 50 300 Td (Visible) Tj ET EMC /OC /B BDC /P BMC BT /F 20 Tf 50 200 Td (Hidden) Tj ET EMC EMC 1 0 0 rg 50 50 20 20 re f BT 1 g /F 20 Tf 50 100 Td (white) Tj ET 80 50 20 20 re f".to_vec()));
    let js = || lopdf::dictionary! { "S" => "JavaScript", "JS" => lopdf::Object::string_literal("evil()") };
    let link = d.add_object(lopdf::dictionary! { "Type" => "Annot", "Subtype" => "Link", "Rect" => vec![0.into(), 0.into(), 9.into(), 9.into()], "A" => js() });
    let pg = d.add_object(lopdf::dictionary! { "Type" => "Page", "Parent" => pages, "Contents" => c, "Annots" => vec![link.into()], "MediaBox" => vec![0.into(), 0.into(), 400.into(), 400.into()], "AA" => lopdf::dictionary! { "O" => js() }, "Resources" => lopdf::dictionary! { "Font" => lopdf::dictionary! { "F" => font }, "Properties" => lopdf::dictionary! { "A" => on, "B" => off } } });
    d.objects.insert(pages, lopdf::Object::Dictionary(lopdf::dictionary! { "Type" => "Pages", "Kids" => vec![pg.into()], "Count" => 1 }));
    let cat = d.add_object(lopdf::dictionary! { "Type" => "Catalog", "Pages" => pages, "OpenAction" => js(), "OCProperties" => lopdf::dictionary! { "OCGs" => vec![on.into(), off.into()], "D" => lopdf::dictionary! { "OFF" => vec![off.into()] } } });
    d.trailer.set("Root", cat);
    let mut v = vec![];
    d.save_to(&mut v).unwrap();
    let (out, did) = crate::more::sanitize(&v, false).unwrap();
    let all = everything(&out);
    assert!(all.contains("Visible") && !all.contains("Hidden") && !all.contains("secret layer") && !all.contains("evil") && !all.contains("JavaScript"), "{did:?}");
    // Recoloring touches the letters and nothing drawn around them.
    let p = Pdf::load(Arc::new(crate::more::recolor_text(&v, [0, 0, 255], true).unwrap()), None).unwrap();
    let img = p.render(0, 1., true, false).unwrap();
    assert!(img.pixels().any(|p| p[2] > 200 && p[0] < 60) && img.get_pixel(60, 340).0[..3] == [255, 0, 0] && img.get_pixel(90, 340).0[..3] == [255, 255, 255]);
}
#[test]
fn page_shuffles() {
    use crate::more::*;
    assert_eq!(interleave(&[3, 3], false), [0, 3, 1, 4, 2, 5]);
    assert_eq!(interleave(&[3, 3], true), [0, 5, 1, 4, 2, 3]);
    assert_eq!(interleave(&[3, 1], false), [0, 3, 1, 2]);
    let _g = lock();
    let p = basic();
    p.insert_blank(1, 300., 300.).unwrap();
    assert_eq!(blanks(&p, true, &mut |_| {}).unwrap(), [1]);
    assert_eq!(blanks(&p, false, &mut |_| {}).unwrap(), [1]);
    let h = Pdf::load(Arc::new(halves(&basic(), &[0], false).unwrap()), None).unwrap();
    assert_eq!((h.page_count(), h.page_size(0).0, h.page_size(2).0), (4, 306., 792.));
    let mut t = basic();
    t.tilt(&[0], 90., true).unwrap();
    assert!((t.page_size(0).0 - 792.).abs() < 0.5, "{:?}", t.page_size(0));
    assert_eq!(pieces_of("a 👍🏽👩‍👧 b"), [(false, "a ".to_string()), (true, "👍🏽👩‍👧".into()), (false, " b".into())]);
    let s = crate::import::offline("<img src='http://x/y'><img src=\"data:image/png;base64,AA\"><script>x</script><p style=\"background:url(file:///etc/passwd)\">hi</p><link href=x>");
    assert!(!s.contains("http") && !s.contains("script") && !s.contains("passwd") && s.contains("data:image/png") && s.contains("hi"), "{s}");
}
fn pieces_of(t: &str) -> Vec<(bool, String)> {
    crate::script::pieces(t)
}
#[test]
fn inserting_in_the_background_keeps_everything() {
    let _g = lock();
    let t = crate::tools::Scratch::new().unwrap();
    let (a, b, c) = (t.0.join("a.pdf"), t.0.join("b.pdf"), t.0.join("c.png"));
    std::fs::write(&a, basic().save().unwrap()).unwrap();
    std::fs::write(&b, basic().extract(&[2]).unwrap()).unwrap();
    image::RgbImage::from_pixel(200, 100, image::Rgb([9, 9, 200])).save(&c).unwrap();
    let mut out = None;
    let mut last = 0.;
    crate::tools::run("insert", &[a, b, c], Some(&t.0), &[("at".to_string(), "1".to_string())].into(), &mut |e| match e {
        crate::tools::Event::Output(p) => out = Some(p),
        crate::tools::Event::Progress(f, _) => { assert!(f >= last && f <= 1.); last = f; }
        _ => {}
    }).unwrap();
    let p = Pdf::open(&out.unwrap(), None).unwrap();
    let o = basic();
    assert_eq!(p.page_count(), 5);
    assert_eq!([p.text(0).unwrap(), p.text(1).unwrap(), p.text(3).unwrap()], [o.text(0).unwrap(), o.text(2).unwrap(), o.text(1).unwrap()]);
    assert_eq!(p.page_size(2), (150., 75.));
}
#[test]
fn a_canceled_save_leaves_the_old_file() {
    let t = crate::tools::Scratch::new().unwrap();
    let f = t.0.join("a.pdf");
    let new = vec![7u8; 3 << 20];
    std::fs::write(&f, b"old").unwrap();
    let e = crate::tools::write_steps(&f, &new, &mut |p| p < 0.5).unwrap_err();
    assert_eq!(e.to_string(), crate::tools::CANCELED);
    assert_eq!(std::fs::read(&f).unwrap(), b"old");
    assert_eq!(std::fs::read_dir(&t.0).unwrap().count(), 1);
    crate::tools::write_atomic(&f, &new).unwrap();
    assert_eq!(std::fs::read(&f).unwrap(), new);
    crate::tools::write_atomic(&f, b"").unwrap();
    assert_eq!(std::fs::read(&f).unwrap(), b"");
}
#[test]
fn pasted_paths_become_files() {
    let t = crate::tools::Scratch::new().unwrap();
    let f = t.0.join("a b.docx");
    std::fs::write(&f, b"x").unwrap();
    let get = crate::ui::pasted_files;
    let p = f.display().to_string();
    assert_eq!(get(&p), Some(vec![f.clone()]));
    if cfg!(unix) { assert_eq!(get(&format!("file://{}\n", p.replace(' ', "%20"))), Some(vec![f])); }
    assert_eq!(get("some words"), None);
    assert_eq!(get(&format!("{p}\nwords")), None);
}
#[test]
fn other_programs_headers_come_off() {
    let _g = lock();
    for (marked, form) in [(true, false), (false, false), (false, true)] {
        let d = Pdf::new().unwrap();
        for i in 0..5 { d.insert_blank(i, 612., 792.).unwrap(); }
        let mut x = lopdf::Document::load_mem(&d.save().unwrap()).unwrap();
        for (n, id) in x.get_pages() {
            use lopdf::{dictionary, Stream};
            let font = x.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
            let head = "BT /F1 10 Tf 72 750 Td (Maple School) Tj ET 72 745 400 1 re f ".to_string();
            let foot = format!("BT /F1 10 Tf 280 30 Td (Page {} of 6) Tj ET ", n + 1);
            let (a, b) = if marked { ("/Artifact <</Type /Pagination /Subtype /Header>> BDC ", "/Artifact <</Attached [/Bottom]/Type/Pagination/Subtype/Footer>> BDC ") } else { ("/Span BMC ", "/Span BMC ") };
            let fx = x.add_object(Stream::new(dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 20.into(), 612.into(), 45.into()], "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } } }, foot.clone().into_bytes()));
            let body = format!("{a}{head}EMC BT /F1 12 Tf 72 600 Td (Body text {}) Tj ET {b}{}EMC", ["one", "two", "three", "four", "five"][n as usize - 1], if form { "/Fx Do " } else { &foot });
            let c = x.add_object(Stream::new(dictionary! {}, body.into_bytes()));
            let p = x.get_object_mut(id).unwrap().as_dict_mut().unwrap();
            p.set("Contents", c);
            p.set("Resources", dictionary! { "Font" => dictionary! { "F1" => font }, "XObject" => dictionary! { "Fx" => fx } });
        }
        let mut v = vec![];
        x.save_to(&mut v).unwrap();
        let mut d = Pdf::load(std::sync::Arc::new(v), None).unwrap();
        let f = d.margins().unwrap();
        let foot = f.iter().find(|f| !f.top && f.text.is_some()).unwrap();
        assert_eq!((foot.code.as_str(), foot.first, foot.side), ("Page <<1>> of {t}", 2, 'c'), "{marked} {form}");
        assert_eq!(f.iter().find(|f| f.top && f.text.is_some()).unwrap().code, "Maple School");
        assert_eq!(d.strip_margins(false, None, true, &|top, _| !top, &mut |_| {}).unwrap(), (5, 0));
        let t = d.text(2).unwrap();
        assert!(t.contains("Maple") && t.contains("Body text three") && !t.contains("Page"), "{t}");
        assert_eq!(d.strip_margins(false, None, true, &|_, _| true, &mut |_| {}).unwrap(), (5, 0));
        assert_eq!(d.text(4).unwrap().trim(), "Body text five");
        assert!(d.shapes(0).unwrap().is_empty());
        assert!(d.margins().unwrap().is_empty());
    }
}
#[test]
fn word_bullets_without_symbol_fonts() {
    let f = crate::import::plain_symbols;
    assert_eq!(f(r#"<w:r><w:sym w:font="Wingdings" w:char="F0A8"/></w:r>"#), "<w:r><w:t>☐</w:t></w:r>");
    let l = "<w:lvl w:ilvl=\"0\"><w:lvlText w:val=\"\u{f0b7}\"/><w:rPr><w:rFonts w:ascii=\"Symbol\" w:hAnsi=\"Symbol\"/></w:rPr></w:lvl>";
    assert_eq!(f(l), "<w:lvl w:ilvl=\"0\"><w:lvlText w:val=\"•\"/><w:rPr><w:rFonts w:ascii=\"Arial\" w:hAnsi=\"Arial\"/></w:rPr></w:lvl>");
}
#[test]
fn files_become_pages_without_libreoffice() {
    let _g = lock();
    let t = crate::tools::Scratch::new().unwrap();
    let go = |n: &str, d: &[u8]| {
        let f = t.0.join(n);
        std::fs::write(&f, d).unwrap();
        let p = Pdf::open(&crate::import::by_itself(&f, &t.0).unwrap(), None).unwrap();
        (p.page_count(), p.text(0).unwrap())
    };
    let has = |x: (usize, String), w: &str| assert!(x.1.replace(['\r', '\n'], " ").contains(w), "{x:?}");
    has(go("a.txt", "Plain café words".as_bytes()), "Plain café words");
    has(go("a.csv", b"Name,Cost\n\"Smith, J\",12.50\n"), "Smith, J");
    has(go("a.html", b"<h1>Big</h1><p>One <b>two</b> three<ul><li>Item</ul><table border=1><tr><th>H<td>Cell</table>"), "One two three");
    has(go("a.rtf", br"{\rtf1\ansi{\fonttbl{\f0 Arial;}}Hello \b bold\b0  caf\'e9 \u8212? end\par}"), "Hello bold café — end");
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| go("x.docx", b"PK nonsense"))).is_err());
    // Samples on the build machine
    for f in std::fs::read_dir("/tmp/ob/t").into_iter().flatten().flatten().map(|e| e.path()).filter(|f| crate::import::own(f)) {
        match crate::import::by_itself(&f, &t.0) {
            Ok(p) => { std::fs::copy(p, format!("/tmp/ob/own/{}.pdf", f.file_name().unwrap().to_string_lossy())).unwrap(); }
            Err(e) => println!("{}: {e}", f.display()),
        }
    }
}
#[test]
fn undo_keeps_only_what_changed() {
    use crate::history::*;
    let mut x = 1u64;
    let a: Vec<u8> = (0..3_000_000).map(|_| { x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); (x >> 56) as u8 }).collect();
    let mut b = a.clone();
    b.splice(1_000_000..1_000_003, *b"a longer piece of text");
    let mut s = Store::default();
    let (va, vb) = (s.keep(&a), s.keep(&b));
    assert!(va.bytes() == a && vb.bytes() == b && s.keep(&[0; 500_000]).bytes() == [0; 500_000]);
    assert!(size([&va, &vb].into_iter()) < 3_300_000, "{}", size([&va, &vb].into_iter()));
}
#[test]
fn two_headers_side_by_side() {
    let _g = lock();
    let mut p = basic();
    let mut o = tools::defaults(tools::find("header").unwrap());
    o.insert("tl".into(), "First one".into());
    tools::set_layer(&mut p, "header", "x", Some(&o)).unwrap();
    let mine = tools::layers(&p.save().unwrap(), "header");
    let slot = tools::free_slot("header", &mine);
    assert_eq!(slot, "header-2");
    o.insert("tl".into(), "".into());
    o.insert("br".into(), "Second one".into());
    tools::set_layer(&mut p, &slot, "x", Some(&o)).unwrap();
    assert!(p.text(0).unwrap().contains("First one") && p.text(0).unwrap().contains("Second one"));
    assert_eq!(tools::layers(&p.save().unwrap(), "header").len(), 2);
    tools::set_layer(&mut p, "header", "x", None).unwrap();
    let t = p.text(0).unwrap();
    assert!(!t.contains("First one") && t.contains("Second one"));
}
#[test]
#[ignore]
fn how_long() {
    let _g = lock();
    let t = |n: &str, f: &mut dyn FnMut()| { let s = std::time::Instant::now(); f(); println!("{n}: {:?}", s.elapsed()); };
    let d = std::fs::read("/tmp/ob/long.pdf").unwrap();
    let mut p = Pdf::load(std::sync::Arc::new(d.clone()), None).unwrap();
    t("Pdf::load", &mut || { Pdf::load(std::sync::Arc::new(d.clone()), None).unwrap(); });
    t("save", &mut || { p.save().unwrap(); });
    t("lopdf load", &mut || { lopdf::Document::load_mem(&d).unwrap(); });
    let mut v = vec![];
    t("lopdf load+save", &mut || { v.clear(); lopdf::Document::load_mem(&d).unwrap().save_to(&mut v).unwrap(); });
    t("load of lopdf's", &mut || { Pdf::load(std::sync::Arc::new(v.clone()), None).unwrap(); });
    t("prune", &mut || { lopdf::Document::load_mem(&d).unwrap().prune_objects(); });
    let mut x = vec![];
    t("extract 1", &mut || { x = p.extract(&[0]).unwrap(); });
    let one = Pdf::load(std::sync::Arc::new(x.clone()), None).unwrap();
    t("join 1", &mut || { p.join(&one, 1, None).unwrap(); });
    t("outline", &mut || { p.outline(); });
    t("page sizes", &mut || { for i in 0..p.page_count() { p.page_size(i); } });
    let mut h = crate::history::Store::default();
    t("history", &mut || { h.keep(&d); });
    t("rotate", &mut || { p.rotate(&[0], 1).unwrap(); });
    t("delete", &mut || { p.delete_pages(&[0]).unwrap(); });
    t("enable_form", &mut || { p.enable_form(); });
    let o = { let mut o = tools::defaults(tools::find("header").unwrap()); o.insert("tl".into(), "Page {n} of {t}".into()); o };
    t("labels", &mut || { tools::labels("header", &p, &o, "x", &mut 1).unwrap(); });
    t("set header", &mut || { tools::set_layer(&mut p, "header", "x", Some(&o)).unwrap(); });
    t("update header", &mut || { tools::set_layer(&mut p, "header", "x", Some(&o)).unwrap(); });
    t("margins", &mut || { p.margins().unwrap(); });
    t("render thumb", &mut || { p.render(5, 0.2, true, true).unwrap(); });
    t("items", &mut || { p.items(5).unwrap(); });
    let it = p.items(5).unwrap().into_iter().find(|i| matches!(i.kind, crate::engine::ItemKind::Text { .. })).unwrap();
    t("delete text", &mut || { p.delete_item(5, &it).unwrap(); });
}
#[test]
fn exhibit_footers_are_told_from_tables() {
    let _g = lock();
    let d = Pdf::new().unwrap();
    let st = Style { size: 18., ..Default::default() };
    let mut d = { for i in 0..12 { d.insert_blank(i, 612., 792.).unwrap(); } d };
    // A one page, B 3 to 8, exhibit 4 on the rest; amounts where a table happens to end.
    for i in 0..12usize {
        let t = match i { 0 => "A - 1".to_string(), 1..=6 => format!("B - {}", i + 2), _ => format!("4 - {}", i - 6) };
        d.add_text(i, crate::geom::pt(290., 740.), &t, &st).unwrap();
        if i % 3 == 0 { d.add_text(i, crate::geom::pt(400., 60.), "$17.35", &st).unwrap(); }
        d.add_text(i, crate::geom::pt(60., 300.), &format!("Body {i}"), &st).unwrap();
    }
    let f = d.margins().unwrap();
    let v: Vec<_> = f.iter().map(|f| (f.code.as_str(), f.range.as_str(), f.first, f.side)).collect();
    assert_eq!(v, [("A - 1", "1", 1, 'c'), ("B - <<1>>", "2-7", 3, 'c'), ("4 - <<1>>", "8-12", 1, 'c')]);
    let b: Vec<usize> = (1..7).collect();
    assert_eq!(d.strip_margins(false, Some(&b), true, &|top, k| !top && k == f[1].key, &mut |_| {}).unwrap(), (6, 0));
    assert!(!d.text(3).unwrap().contains("B -") && d.text(0).unwrap().contains("A - 1") && d.text(3).unwrap().contains("$17.35"));
    // The batch tool leaves amounts alone as well.
    d.strip_margins(true, None, true, &|_, _| true, &mut |_| {}).unwrap();
    assert!(d.text(9).unwrap().contains("$17.35") && !d.text(9).unwrap().contains("4 -"));
    // In a packet, a one-page exhibit's footer goes as well...
    assert!(!d.text(0).unwrap().contains("A - 1"), "{}", d.text(0).unwrap());
    // ...but one lone line like that in an ordinary file stays.
    let mut e = basic();
    e.add_text(2, crate::geom::pt(290., 740.), "Table - 1", &st).unwrap();
    e.strip_margins(true, None, true, &|_, _| true, &mut |_| {}).unwrap();
    assert!(e.text(2).unwrap().contains("Table - 1"));
}
#[test]
fn pages_get_new_paper() {
    let _g = lock();
    let mut d = basic();
    d.rotate(&[1], 1).unwrap();
    d.add_note(0, crate::geom::pt(100., 100.), "note", [255, 0, 0]).unwrap();
    let (t, was) = (d.text(0).unwrap(), d.annots(0).unwrap()[0].rect);
    let (w, h) = d.page_size(0);
    let two = d.page_size(1);
    d.resize_pages(&[0, 1], 612., 1008., None, crate::content::Fit::Scale).unwrap();
    let near = |a: (f64, f64), b: (f64, f64)| assert!((a.0 - b.0).abs() < 0.1 && (a.1 - b.1).abs() < 0.1, "{a:?} {b:?}");
    near(d.page_size(0), (612., 1008.));
    near(d.page_size(1), if two.0 > two.1 { (1008., 612.) } else { (612., 1008.) });
    assert_eq!(d.text(0).unwrap(), t);
    let z = (612. / w).min(1008. / h);
    let now = d.annots(0).unwrap()[0].rect;
    near(((now.x0 + now.x1) / 2., (now.y0 + now.y1) / 2.), ((was.x0 + was.x1) / 2. * z + (612. - w * z) / 2., (was.y0 + was.y1) / 2. * z + (1008. - h * z) / 2.));
    // A header still lands where it should, and comes off again.
    let mut o = tools::defaults(tools::find("header").unwrap());
    o.insert("tl".into(), "Head".into());
    tools::set_layer(&mut d, "header", "x", Some(&o)).unwrap();
    let c = d.chars(0).unwrap().into_iter().rev().find(|c| c.c == 'H' && c.r.y0 < 60.).unwrap();
    assert!((c.r.x0 - 36.).abs() < 3. && (c.r.h() - 11.).abs() < 4., "{:?}", c.r);
    d.resize_pages(&[2], 300., 400., Some(true), crate::content::Fit::Keep).unwrap();
    near(d.page_size(2), (400., 300.));
    assert!(d.resize_pages(&[0], 1., 5., None, crate::content::Fit::Keep).is_err());
}
#[test]
fn word_pictures_in_the_left_margin() {
    // Made-up letterhead: one picture anchored right within the left margin, one right within the
    // text area. Both used to land on the right.
    let _g = lock();
    let t = crate::tools::Scratch::new().unwrap();
    let f = t.0.join("m.docx");
    std::fs::copy(fx("margin-pictures.docx"), &f).unwrap();
    let p = Pdf::open(&crate::import::by_itself(&f, &t.0).unwrap(), None).unwrap();
    let w = p.page_size(0).0;
    let xs: Vec<f64> = p.items(0).unwrap().iter().filter(|i| matches!(i.kind, crate::engine::ItemKind::Image)).map(|i| (i.rect.x0 + i.rect.x1) / 2.).collect();
    assert_eq!(xs.len(), 2, "{xs:?}");
    assert!(xs.iter().any(|x| *x < 72.) && xs.iter().any(|x| *x > w / 2.), "{xs:?}");
}
#[test]
fn every_found_footer_can_be_updated() {
    let _g = lock();
    // Made-up packet: exhibits of 1 to 5 pages, red 18 pt footers, plus pages brought in
    // from another file that carry that file's own Pagewright footer.
    let mut d = Pdf::new().unwrap();
    let red = Style { size: 18., color: [255, 0, 0], ..Default::default() };
    let lens = [1usize, 3, 1, 5, 2, 1, 4, 2, 1, 3, 1, 2, 5, 1, 2];
    let mut n = 0;
    for (e, len) in lens.iter().enumerate() {
        for k in 0..*len {
            d.insert_blank(n, 612., 792.).unwrap();
            d.add_text(n, crate::geom::pt(60., 300.), &format!("Body {n}"), &Style::default()).unwrap();
            d.add_text(n, crate::geom::pt(280., 40.), &format!("{} - {}", (b'A' + e as u8) as char, k + 1), &red).unwrap();
            n += 1;
        }
    }
    let mut other = Pdf::new().unwrap();
    for i in 0..3 { other.insert_blank(i, 612., 792.).unwrap(); other.add_text(i, crate::geom::pt(60., 300.), "Other", &Style::default()).unwrap(); }
    let mut o = tools::defaults(tools::find("header").unwrap());
    o.insert("bc".into(), "Z - <<1>>".into());
    tools::set_layer(&mut other, "header", "o", Some(&o)).unwrap();
    let other = Pdf::load(std::sync::Arc::new(other.save().unwrap()), None).unwrap();
    d.import(&other, &[0, 1, 2], n).unwrap();
    let mut d = Pdf::load(std::sync::Arc::new(d.save().unwrap()), None).unwrap();
    let found = d.margins().unwrap();
    // Pages PDFium has written out again are found and changed just the same.
    for i in (0..d.page_count()).step_by(2) { d.tidy_page(i).unwrap(); }
    let mut d = Pdf::load(std::sync::Arc::new(d.save().unwrap()), None).unwrap();
    let again = d.margins().unwrap();
    assert_eq!(found.iter().map(|f| (&f.key, f.from, f.to)).collect::<Vec<_>>(), again.iter().map(|f| (&f.key, f.from, f.to)).collect::<Vec<_>>());
    assert_eq!(found.iter().filter(|f| f.code.contains(" - ")).count(), lens.len() + 1, "{:?}", found.iter().map(|f| &f.code).collect::<Vec<_>>());
    for f in found.iter().filter(|f| f.code.contains(" - ")) {
        let pages: Vec<usize> = (f.from..f.to + 1).collect();
        let (did, left) = d.strip_margins(false, Some(&pages), true, &|t, k| (t, k) == (f.top, f.key.as_str()), &mut |_| {}).unwrap();
        assert_eq!((did, left), (pages.len(), 0), "{}", f.code);
        for p in &pages { let t = d.text(*p).unwrap(); assert!(t.contains("Body") || t.contains("Other"), "{t}"); }
    }
    for p in 0..d.page_count() { assert!(!d.text(p).unwrap().contains(" - "), "page {p}"); }
}
#[test]
fn tidied_pages_look_and_read_the_same() {
    let _g = lock();
    let d = basic();
    let before: Vec<String> = (0..d.page_count()).map(|i| d.text(i).unwrap()).collect();
    let a = d.render(0, 1., false, false).unwrap();
    d.tidy_page(0).unwrap();
    let d = Pdf::load(std::sync::Arc::new(d.save().unwrap()), None).unwrap();
    assert_eq!(before[0], d.text(0).unwrap());
    let b = d.render(0, 1., false, false).unwrap();
    assert!(a.enumerate_pixels().filter(|(x, y, p)| (0..3).any(|c| p[c].abs_diff(b.get_pixel(*x, *y)[c]) > 48)).count() < 12);
}
/// Heavy: `PW_STRESS=/path/packet.pdf cargo test --release -- --ignored stress_packet --nocapture`
#[test]
#[ignore]
fn stress_packet() {
    let _g = lock();
    let path = std::env::var("PW_STRESS").unwrap();
    let mut d = Pdf::load(std::sync::Arc::new(std::fs::read(&path).unwrap()), None).unwrap();
    let t = std::time::Instant::now();
    let found = d.margins().unwrap();
    eprintln!("find: {} in {:.1} s", found.len(), t.elapsed().as_secs_f64());
    let ex: Vec<_> = found.iter().filter(|f| !f.top && f.code.contains(" - <<1>>") || f.code.ends_with(" - 1")).cloned().collect();
    let (mut worst, all) = (0f64, std::time::Instant::now());
    for (k, f) in ex.iter().enumerate() {
        let t = std::time::Instant::now();
        let pages: Vec<usize> = (f.from..f.to + 1).collect();
        let (n, left) = d.strip_margins(false, Some(&pages), true, &|t, key| (t, key) == (f.top, f.key.as_str()), &mut |_| {}).unwrap();
        assert_eq!((n, left), (pages.len(), 0), "{}", f.code);
        let mut o = tools::defaults(tools::find("header").unwrap());
        let name = f.code.split(" - ").next().unwrap();
        o.insert("bc".into(), format!("{name} - <<1>>"));
        o.insert("pages".into(), format!("{}-{}", f.from + 1, f.to + 1));
        o.insert("color".into(), "#ff0000".into());
        o.insert("size".into(), "18".into());
        let slot = tools::free_slot("header", &tools::layers(&d.save().unwrap(), "header"));
        tools::set_layer(&mut d, &slot, "packet", Some(&o)).unwrap();
        let s = t.elapsed().as_secs_f64();
        worst = worst.max(s);
        if k % 20 == 0 { eprintln!("update {k}: {name} {s:.2} s"); }
    }
    eprintln!("updated {} exhibits in {:.1} s, slowest {:.2} s", ex.len(), all.elapsed().as_secs_f64(), worst);
    let t = std::time::Instant::now();
    let again = d.margins().unwrap();
    eprintln!("find again: {} left in {:.1} s: {:?}", again.len(), t.elapsed().as_secs_f64(), again.iter().map(|f| &f.code).collect::<Vec<_>>());
    std::fs::write(format!("{path}.updated.pdf"), d.save().unwrap()).unwrap();
    // Take ten of them off again.
    let t = std::time::Instant::now();
    for slot in tools::layers(&d.save().unwrap(), "header").iter().take(10).map(|l| l.0.clone()) { tools::set_layer(&mut d, &slot, "packet", None).unwrap(); }
    eprintln!("removed 10 own in {:.1} s", t.elapsed().as_secs_f64());
    std::fs::write(format!("{path}.removed10.pdf"), d.save().unwrap()).unwrap();
    let hwm = std::fs::read_to_string("/proc/self/status").unwrap().lines().find(|l| l.starts_with("VmHWM")).unwrap().to_string();
    eprintln!("{hwm}");
}
#[test]
fn locked_files_name_their_key_length() {
    let _g = lock();
    // Poppler (Okular, Evince) can't open AES-256 files whose crypt filter leaves out /Length.
    let v = surgery::lock(&basic().save().unwrap(), "pw1", "pw1", lopdf::Permissions::all()).unwrap();
    let at = v.windows(10).position(|w| w == b"/CFM/AESV3").expect("crypt filter");
    let near = String::from_utf8_lossy(&v[at.saturating_sub(80)..at + 80]).into_owned();
    assert!(near.contains("/Length 32"), "{near}");
}
#[test]
fn a_page_with_only_a_stamp_is_not_blank() {
    let _g = lock();
    let mut d = Pdf::new().unwrap();
    for i in 0..3 { d.insert_blank(i, 612., 792.).unwrap(); }
    d.add_text(1, crate::geom::pt(290., 770.), "D - 1", &Style::default()).unwrap();
    assert_eq!(crate::more::blanks(&d, true, &mut |_| {}).unwrap(), vec![0, 2]);
}
#[test]
fn flatten_draws_answers_that_have_no_picture() {
    let _g = lock();
    // A filled form some programs write: the answer is stored, but not drawn, and NeedAppearances asks readers to draw it.
    let objs = [
        "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R] /NeedAppearances true /DA (/Helv 12 Tf 0 g) /DR << /Font << /Helv 5 0 R >> >> >> >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Annots [4 0 R] >>",
        "<< /Type /Annot /Subtype /Widget /FT /Tx /T (who) /V (Made Up Answer) /Rect [100 600 400 630] /P 3 0 R /DA (/Helv 12 Tf 0 g) >>",
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    ];
    let mut v = b"%PDF-1.7\n".to_vec();
    let mut at = vec![];
    for (i, o) in objs.iter().enumerate() { at.push(v.len()); v.extend(format!("{} 0 obj\n{o}\nendobj\n", i + 1).bytes()); }
    let x = v.len();
    v.extend(format!("xref\n0 6\n0000000000 65535 f \n{}trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{x}\n%%EOF\n", at.iter().map(|a| format!("{a:010} 00000 n \n")).collect::<String>()).bytes());
    let mut d = Pdf::load(std::sync::Arc::new(v), None).unwrap();
    d.flatten().unwrap();
    let d = Pdf::load(std::sync::Arc::new(d.save().unwrap()), None).unwrap();
    assert!(d.text(0).unwrap().contains("Made Up Answer"), "{}", d.text(0).unwrap());
}
#[test]
fn footer_ranges_follow_pages_when_a_cover_goes_on() {
    let _g = lock();
    let mut d = Pdf::new().unwrap();
    for i in 0..6 { d.insert_blank(i, 612., 792.).unwrap(); }
    for (slot, code, pages) in [("header", "A - <<1>>", "1-3"), ("header-2", "B - <<1>>", "4-6")] {
        let mut o = tools::defaults(tools::find("header").unwrap());
        o.insert("bc".into(), code.into());
        o.insert("pages".into(), pages.into());
        tools::set_layer(&mut d, slot, "packet", Some(&o)).unwrap();
    }
    let pages = |d: &Pdf| tools::layers(&d.save().unwrap(), "header").into_iter().map(|(_, o)| o["pages"].clone()).collect::<Vec<_>>();
    // A cover from another file, put in front with Insert File.
    let mut cover = Pdf::new().unwrap();
    cover.insert_blank(0, 612., 792.).unwrap();
    cover.add_text(0, crate::geom::pt(100., 100.), "Made-up cover", &Style::default()).unwrap();
    let cover = again(&cover);
    d.join(&cover, 0, None).unwrap();
    assert_eq!(pages(&d), ["2-4", "5-7"]);
    // A blank page inside exhibit A, B’s middle page deleted, and B’s last page moved to the front.
    d.insert_blank(2, 612., 792.).unwrap();
    assert_eq!(pages(&d), ["2, 4-5", "6-8"]);
    d.delete_pages(&[6]).unwrap();
    assert_eq!(pages(&d), ["2, 4-5", "6-7"]);
    d.move_pages(&[6], 0).unwrap();
    assert_eq!(pages(&d), ["3, 5-6", "1, 7"]);
    // The stamps themselves stay on their pages, and none look foreign.
    let d = again(&d);
    assert!(d.text(0).unwrap().contains("B - 3") && d.text(1).unwrap().contains("Made-up cover"), "{:?} {:?}", d.text(0), d.text(1));
    assert!(d.margins().unwrap().iter().all(|f| !f.code.contains(" - ")), "{:?}", d.margins().unwrap().iter().map(|f| &f.code).collect::<Vec<_>>());
}

/// A made-up Word file whose Status cells "center" with indents, the way files converted from PDF do.
fn squeezed_word() -> Vec<u8> {
    use std::io::Write;
    let cell = |w: u32, ind: &str, t: &str| format!(r#"<w:tc><w:tcPr><w:tcW w:w="{w}" w:type="dxa"/></w:tcPr><w:p><w:pPr>{ind}</w:pPr><w:r><w:rPr><w:sz w:val="22"/></w:rPr><w:t>{t}</w:t></w:r></w:p></w:tc>"#);
    let row = |a: &str, s: &str| format!(r#"<w:tr><w:tblPrEx><w:tblCellMar><w:left w:w="0" w:type="dxa"/><w:right w:w="0" w:type="dxa"/></w:tblCellMar></w:tblPrEx>{}{}</w:tr>"#, cell(8000, "", a), cell(999, r#"<w:ind w:left="172" w:right="259" w:firstLine="210"/>"#, s));
    let doc = format!(r#"<?xml version="1.0" encoding="UTF-8"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:tbl><w:tblPr><w:tblW w:w="0" w:type="auto"/></w:tblPr><w:tblGrid><w:gridCol w:w="8000"/><w:gridCol w:w="999"/></w:tblGrid>{}{}</w:tbl><w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:left="1440" w:right="1440"/></w:sectPr></w:body></w:document>"#, row("Document", "Status"), row("Letter", "Submitted"));
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
    let types = r#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#;
    let rels = r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;
    for (n, t) in [("[Content_Types].xml", types), ("_rels/.rels", rels), ("word/document.xml", doc.as_str())] {
        z.start_file(n, zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(t.as_bytes()).unwrap();
    }
    z.finish().unwrap().into_inner()
}

#[test]
fn word_table_columns_too_narrow_for_their_words_are_widened() {
    use crate::wordtable::{fix_docx, note, squeezed_xml, Squeeze};
    let raw = squeezed_word();
    let (fixed, bad) = fix_docx(&raw).expect("needs fixing");
    assert!(bad.contains(&Squeeze { column: "Status".into(), word: "Submitted".into() }), "{bad:?}");
    assert!(fix_docx(&fixed).is_none(), "fixed once is enough");
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(&fixed)).unwrap();
    assert_eq!(z.len(), 3);
    let mut doc = String::new();
    std::io::Read::read_to_string(&mut z.by_name("word/document.xml").unwrap(), &mut doc).unwrap();
    assert!(squeezed_xml(&doc, None).is_empty() && !doc.contains(r#"w:firstLine="210""#) && doc.contains(r#"<w:jc w:val="center"/>"#), "{doc}");
    let widths: i64 = doc.match_indices("gridCol w:w=\"").map(|(i, m)| doc[i + m.len()..].split('"').next().unwrap().parse::<i64>().unwrap()).sum();
    assert!(widths <= 9360, "fits between the margins: {widths}");
    assert_eq!(note("Cover.docx", &[Squeeze { column: "Status".into(), word: "Submitted".into() }]), "Widened the Status column in Cover.docx, where \u{201c}Submitted\u{201d} was splitting across two lines. Your file wasn\u{2019}t changed.");

    // Files to PDF converts the fixed copy and says so, and leaves the person's file alone; "Leave as They Are" keeps it as it was.
    let t = crate::tools::Scratch::new().unwrap();
    let f = t.0.join("Cover.docx");
    std::fs::write(&f, &raw).unwrap();
    let (_, notes) = tool("office2pdf", &[f.clone()], &[]);
    assert!(notes.iter().any(|n| n.starts_with("Widened the Status column")), "{notes:?}");
    assert_eq!(std::fs::read(&f).unwrap(), raw);
    let (_, notes) = tool("office2pdf", &[f.clone()], &[("tables", "keep")]);
    assert!(!notes.iter().any(|n| n.starts_with("Widened")), "{notes:?}");
}

/// A made-up report with too-narrow columns in the body (centered by a style's indents, Arial, bold capitals),
/// a table inside a table, a merged cell, a landscape section, a header and a footer.
#[test]
fn word_tables_are_fixed_everywhere_in_a_file() {
    use std::io::Read;
    let raw = std::fs::read(fx("narrow-tables.docx")).unwrap();
    let (fixed, bad) = crate::wordtable::fix_docx(&raw).expect("needs fixing");
    let words: Vec<&str> = bad.iter().map(|s| s.word.as_str()).collect();
    for w in ["Submitted", "Approved", "Status", "Acknowledged", "Reimbursement", "Outstanding", "Confidential", "Prepared"] { assert!(words.contains(&w), "{w} in {words:?}") }
    assert!(!words.contains(&"Alpha") && !words.contains(&"1,000.00"), "{words:?}");
    assert!(crate::wordtable::fix_docx(&fixed).is_none(), "fixed once is enough");
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(&fixed)).unwrap();
    assert_eq!(z.len(), zip::ZipArchive::new(std::io::Cursor::new(&raw)).unwrap().len());
    let mut part = |n: &str| { let mut s = String::new(); z.by_name(n).unwrap().read_to_string(&mut s).unwrap(); s };
    let doc = part("word/document.xml");
    for n in ["word/document.xml", "word/header1.xml", "word/footer1.xml"] { roxmltree::Document::parse(&part(n)).unwrap(); }
    // Each table it changed fits its page or the cell it sits in.
    let d = roxmltree::Document::parse(&doc).unwrap();
    let w = |n: roxmltree::Node| n.attribute(("http://schemas.openxmlformats.org/wordprocessingml/2006/main", "w")).unwrap().parse::<i64>().unwrap();
    let sums: Vec<i64> = d.descendants().filter(|n| n.tag_name().name() == "tblGrid").map(|g| g.children().filter(|c| c.is_element()).map(w).sum()).collect();
    assert_eq!(sums, [8640, 9000, 3784, 7767, 12014], "{sums:?}");
    // Real centering, with each setting where Word expects it.
    for p in d.descendants().filter(|n| n.tag_name().name() == "pPr") {
        let names: Vec<&str> = p.children().filter(|c| c.is_element()).map(|c| c.tag_name().name()).collect();
        if let (Some(i), Some(j)) = (names.iter().position(|x| *x == "ind"), names.iter().position(|x| *x == "jc")) { assert!(i < j, "{names:?}") }
    }
    assert!(doc.contains(r#"<w:ind w:left="0" w:right="0" w:firstLine="0"/><w:jc w:val="center"/>"#));
    assert!(crate::wordtable::note("Report.docx", &bad).starts_with("Widened "));
}
