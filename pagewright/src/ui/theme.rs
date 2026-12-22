use crate::engine::{Family, Style};
use egui::{Color32, CornerRadius, FontData, FontFamily, FontId, Stroke, TextStyle};
use std::sync::Arc;

pub const SCRIPT: &[u8] = include_bytes!("../../assets/fonts/Script.ttf");
pub const ACCENT: Color32 = Color32::from_rgb(0x0E, 0x7C, 0x74);
pub const GROUP: [Color32; 5] = [
    Color32::from_rgb(0xD9, 0x5D, 0x39),
    Color32::from_rgb(0x3D, 0x8B, 0x4F),
    Color32::from_rgb(0xB8, 0x86, 0x1B),
    Color32::from_rgb(0x2E, 0x6F, 0xBF),
    Color32::from_rgb(0x8A, 0x4F, 0xA8),
];

const PDF_FONTS: [&[u8]; 12] = [
    include_bytes!("../../assets/fonts/LiberationSans-Regular.ttf"),
    include_bytes!("../../assets/fonts/LiberationSans-Bold.ttf"),
    include_bytes!("../../assets/fonts/LiberationSans-Italic.ttf"),
    include_bytes!("../../assets/fonts/LiberationSans-BoldItalic.ttf"),
    include_bytes!("../../assets/fonts/LiberationSerif-Regular.ttf"),
    include_bytes!("../../assets/fonts/LiberationSerif-Bold.ttf"),
    include_bytes!("../../assets/fonts/LiberationSerif-Italic.ttf"),
    include_bytes!("../../assets/fonts/LiberationSerif-BoldItalic.ttf"),
    include_bytes!("../../assets/fonts/LiberationMono-Regular.ttf"),
    include_bytes!("../../assets/fonts/LiberationMono-Bold.ttf"),
    include_bytes!("../../assets/fonts/LiberationMono-Italic.ttf"),
    include_bytes!("../../assets/fonts/LiberationMono-BoldItalic.ttf"),
];
static WORLD: std::sync::OnceLock<Vec<(&'static [u8], u32)>> = std::sync::OnceLock::new();
fn add_world(ctx: &egui::Context, to: &[FontFamily]) {
    use egui::epaint::text::{FontInsert, FontPriority, InsertFontFamily};
    for (n, (d, i)) in WORLD.get().into_iter().flatten().enumerate() {
        let data = FontData { index: *i, ..FontData::from_static(d) };
        ctx.add_font(FontInsert::new(&format!("world{n}"), data, to.iter().map(|f| InsertFontFamily { family: f.clone(), priority: FontPriority::Lowest }).collect()));
    }
}
/// Letters from other writing systems on screen. Looks through the installed fonts, so run it in the background.
pub fn world(ctx: &egui::Context) {
    WORLD.get_or_init(crate::script::for_screen);
    let mut to = vec![FontFamily::Proportional, FontFamily::Name("semi".into())];
    to.extend((0..12).map(|n| FontFamily::Name(format!("pdf{n}").into())));
    add_world(ctx, &to);
}
/// Screen font matching what will be written into the PDF.
pub fn page_font(ctx: &egui::Context, s: &Style, px: f32) -> FontId {
    if let Family::System(n) = s.family {
        let name = format!("sys{n}-{}{}", s.bold as u8, s.italic as u8);
        let fam = FontFamily::Name(name.as_str().into());
        if ctx.fonts(|f| f.families().contains(&fam)) {
            return FontId::new(px, fam);
        }
        // Usable from the next frame on.
        if let Ok(d) = crate::fonts::data(s) {
            ctx.add_font(egui::epaint::text::FontInsert::new(&name, FontData::from_static(d), vec![egui::epaint::text::InsertFontFamily { family: fam.clone(), priority: egui::epaint::text::FontPriority::Highest }]));
            add_world(ctx, &[fam]);
            ctx.request_repaint();
        }
    }
    let n = match s.family {
        Family::Sans | Family::System(_) => 0,
        Family::Serif => 4,
        Family::Mono => 8,
    } + s.bold as usize
        + 2 * s.italic as usize;
    FontId::new(px, FontFamily::Name(format!("pdf{n}").into()))
}
/// Searchable list of the built-in and installed fonts. Returns a newly chosen name.
pub fn font_picker(ui: &mut egui::Ui, id: &str, current: &str, width: f32) -> Option<String> {
    let mut out = None;
    let fid = ui.id().with((id, "filter"));
    egui::ComboBox::from_id_salt(id).selected_text(current).width(width).height(340.).truncate().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show_ui(ui, |ui| {
        let mut q: String = ui.data_mut(|d| d.get_temp(fid).unwrap_or_default());
        let box_ = ui.add(egui::TextEdit::singleline(&mut q).hint_text("Search fonts").desired_width(width.max(220.)).margin(egui::vec2(8., 6.)));
        if ui.memory(|m| m.focused().is_none()) {
            box_.request_focus();
        }
        let low = q.to_lowercase();
        let names: Vec<&str> = crate::fonts::BUILT_IN.iter().map(|b| b.1).chain(crate::fonts::ready().iter().map(|f| f.name.as_str())).filter(|n| n.to_lowercase().contains(&low)).collect();
        if names.is_empty() {
            ui.label("No font by that name");
        }
        egui::ScrollArea::vertical().max_height(260.).show_rows(ui, 28., names.len(), |ui, r| {
            for n in &names[r] {
                let fill = if *n == current { ui.visuals().selection.bg_fill } else { Color32::TRANSPARENT };
                if ui.add(egui::Button::new(*n).fill(fill).stroke(Stroke::NONE).truncate()).clicked() {
                    out = Some(n.to_string());
                    q.clear();
                    ui.memory_mut(|m| m.close_popup());
                }
            }
        });
        ui.data_mut(|d| d.insert_temp(fid, q));
    });
    out
}
pub fn semibold(px: f32) -> FontId {
    FontId::new(px, FontFamily::Name("semi".into()))
}

pub fn fonts(ctx: &egui::Context) {
    let mut f = egui::FontDefinitions::default();
    let mut add = |k: &str, d: &'static [u8]| {
        f.font_data.insert(k.into(), Arc::new(FontData::from_static(d)));
    };
    add("inter", include_bytes!("../../assets/fonts/Inter-Regular.otf"));
    add("intersemi", include_bytes!("../../assets/fonts/Inter-SemiBold.otf"));
    add("script", SCRIPT);
    for (n, d) in PDF_FONTS.iter().enumerate() {
        add(&format!("lib{n}"), d);
    }
    egui_phosphor::add_to_fonts(&mut f, egui_phosphor::Variant::Regular);
    let prop = f.families.get_mut(&FontFamily::Proportional).unwrap();
    prop.insert(0, "inter".into());
    let rest = prop.clone();
    let with = |k: &str| std::iter::once(k.to_string()).chain(rest.clone()).collect::<Vec<_>>();
    f.families.insert(FontFamily::Name("semi".into()), with("intersemi"));
    f.families.insert(FontFamily::Name("script".into()), with("script"));
    for n in 0..12 {
        f.families.insert(FontFamily::Name(format!("pdf{n}").into()), with(&format!("lib{n}")));
    }
    ctx.set_fonts(f);
}

pub fn apply(ctx: &egui::Context, dark: bool) {
    let mut v = if dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    let c = |l: u32, d: u32| {
        let x = if dark { d } else { l };
        Color32::from_rgb((x >> 16) as u8, (x >> 8) as u8, x as u8)
    };
    v.panel_fill = c(0xFBFBF9, 0x1F2322);
    v.window_fill = c(0xFFFFFF, 0x272C2B);
    v.extreme_bg_color = c(0xFFFFFF, 0x171A19);
    v.faint_bg_color = c(0xF2F3F0, 0x272C2B);
    v.hyperlink_color = if dark { Color32::from_rgb(0x5C, 0xC4, 0xBA) } else { ACCENT };
    v.selection.bg_fill = if dark { Color32::from_rgb(0x16, 0x5E, 0x58) } else { Color32::from_rgb(0xBF, 0xE3, 0xDF) };
    v.selection.stroke = Stroke::new(1.0_f32, c(0x0B4F4A, 0xD8F3F0));
    let r = CornerRadius::same(6);
    for (w, fill) in [(&mut v.widgets.inactive, c(0xECEEEA, 0x313837)), (&mut v.widgets.hovered, c(0xE0E5E1, 0x3C4543)), (&mut v.widgets.active, c(0xD3DBD6, 0x475250)), (&mut v.widgets.open, c(0xE0E5E1, 0x3C4543))] {
        w.corner_radius = r;
        w.bg_fill = fill;
        w.weak_bg_fill = fill;
        w.bg_stroke = Stroke::new(1.0_f32, c(0xD3D9D4, 0x434C4A));
        w.fg_stroke = Stroke::new(1.0_f32, c(0x1C2422, 0xE6EAE8));
        w.expansion = 0.0;
    }
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, c(0xDDE1DC, 0x363D3B));
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, c(0x1C2422, 0xE6EAE8));
    v.widgets.noninteractive.corner_radius = r;
    v.window_corner_radius = CornerRadius::same(10);
    v.window_stroke = Stroke::new(1.0_f32, c(0xDDE1DC, 0x3C4543));
    ctx.set_theme(if dark { egui::Theme::Dark } else { egui::Theme::Light });
    ctx.set_visuals(v);
    ctx.all_styles_mut(|s| {
        s.text_styles.insert(TextStyle::Body, FontId::proportional(14.0));
        s.text_styles.insert(TextStyle::Button, FontId::proportional(14.0));
        s.text_styles.insert(TextStyle::Small, FontId::proportional(12.0));
        s.text_styles.insert(TextStyle::Heading, semibold(20.0));
        s.spacing.button_padding = egui::vec2(10.0, 6.0);
        s.spacing.item_spacing = egui::vec2(8.0, 8.0);
        s.spacing.interact_size.y = 28.0;
        s.interaction.selectable_labels = false;
    });
}
pub fn canvas(dark: bool) -> Color32 {
    if dark { Color32::from_rgb(0x12, 0x15, 0x14) } else { Color32::from_rgb(0xDF, 0xE3, 0xE0) }
}
pub fn muted(ui: &egui::Ui) -> Color32 {
    if ui.visuals().dark_mode { Color32::from_rgb(0xA3, 0xAD, 0xAA) } else { Color32::from_rgb(0x5B, 0x67, 0x63) }
}
/// Amber, for a note that doesn't stop anything
pub fn warn(ui: &egui::Ui) -> Color32 {
    if ui.visuals().dark_mode { Color32::from_rgb(0xE8, 0xB8, 0x4A) } else { Color32::from_rgb(0x9A, 0x5B, 0x00) }
}
pub fn primary(text: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(egui::RichText::new(text.into()).color(Color32::WHITE).font(semibold(14.0))).fill(ACCENT)
}
