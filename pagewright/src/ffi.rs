//! Minimal runtime binding to the PDFium C API. The library is loaded from next to the
//! executable (or the install directory) rather than linked at build time.
#![allow(non_snake_case, clippy::too_many_arguments, clippy::missing_safety_doc)]
use std::os::raw::{c_char, c_double, c_float, c_int, c_uint, c_ulong, c_ushort, c_void};
use std::path::PathBuf;
use std::sync::OnceLock;

pub type H = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct RectF {
    pub left: c_float,
    pub top: c_float,
    pub right: c_float,
    pub bottom: c_float,
}
#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct MatrixF {
    pub a: c_float,
    pub b: c_float,
    pub c: c_float,
    pub d: c_float,
    pub e: c_float,
    pub f: c_float,
}
#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct Quad {
    pub x1: c_float,
    pub y1: c_float,
    pub x2: c_float,
    pub y2: c_float,
    pub x3: c_float,
    pub y3: c_float,
    pub x4: c_float,
    pub y4: c_float,
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct PointF {
    pub x: c_float,
    pub y: c_float,
}
#[repr(C)]
pub struct FileWrite {
    pub version: c_int,
    pub write: extern "C" fn(*mut FileWrite, *const c_void, c_ulong) -> c_int,
    pub out: Vec<u8>,
}
#[repr(C)]
pub struct FileAccess {
    pub len: c_ulong,
    pub get: extern "C" fn(*mut c_void, c_ulong, *mut u8, c_ulong) -> c_int,
    pub param: *mut c_void,
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct SystemTime {
    v: [c_ushort; 8],
}

/// Version 1 layout of FPDF_FORMFILLINFO, padded with the version 2 tail so that
/// PDFium never reads past the end of our allocation.
#[repr(C)]
pub struct FormFillInfo {
    pub version: c_int,
    pub release: Option<extern "C" fn(*mut FormFillInfo)>,
    pub invalidate: extern "C" fn(*mut FormFillInfo, H, c_double, c_double, c_double, c_double),
    pub output_selected: Option<extern "C" fn(*mut FormFillInfo, H, c_double, c_double, c_double, c_double)>,
    pub set_cursor: extern "C" fn(*mut FormFillInfo, c_int),
    pub set_timer: extern "C" fn(*mut FormFillInfo, c_int, *const c_void) -> c_int,
    pub kill_timer: extern "C" fn(*mut FormFillInfo, c_int),
    pub local_time: extern "C" fn(*mut FormFillInfo) -> SystemTime,
    pub on_change: Option<extern "C" fn(*mut FormFillInfo)>,
    pub get_page: extern "C" fn(*mut FormFillInfo, H, c_int) -> H,
    pub get_current_page: extern "C" fn(*mut FormFillInfo, H) -> H,
    pub get_rotation: extern "C" fn(*mut FormFillInfo, H) -> c_int,
    pub named_action: extern "C" fn(*mut FormFillInfo, *const c_char),
    pub text_focus: Option<extern "C" fn(*mut FormFillInfo, *const u16, c_ulong, c_int)>,
    pub uri_action: Option<extern "C" fn(*mut FormFillInfo, *const c_char)>,
    pub goto_action: Option<extern "C" fn(*mut FormFillInfo, c_int, c_int, *mut c_float, c_int)>,
    pub js: *mut c_void,
    pub tail: [*mut c_void; 24],
    // --- ours, not PDFium's ---
    pub changed: bool,
    pub dirty_view: bool,
    pub pages: *const std::cell::RefCell<std::collections::HashMap<usize, H>>,
}

macro_rules! api {
    ($($name:ident($($a:ident: $t:ty),*) $(-> $r:ty)?;)*) => {
        struct Api { $($name: unsafe extern "C" fn($($t),*) $(-> $r)?,)* }
        impl Api {
            unsafe fn load(lib: &'static libloading::Library) -> Result<Api, String> {
                Ok(Api { $($name: *lib.get(concat!(stringify!($name), "\0").as_bytes())
                    .map_err(|e| format!("{}: {e}", stringify!($name)))?,)* })
            }
        }
        $(#[inline] #[allow(dead_code)] pub unsafe fn $name($($a: $t),*) $(-> $r)? { (api().$name)($($a),*) })*
    };
}

api! {
    FPDF_InitLibrary();
    FPDF_GetLastError() -> c_ulong;
    FPDF_LoadMemDocument64(data: *const c_void, size: usize, pw: *const c_char) -> H;
    FPDF_CreateNewDocument() -> H;
    FPDF_CloseDocument(d: H);
    FPDF_GetPageCount(d: H) -> c_int;
    FPDF_GetDocPermissions(d: H) -> c_ulong;
    FPDF_GetSecurityHandlerRevision(d: H) -> c_int;
    FPDF_SaveAsCopy(d: H, w: *mut FileWrite, flags: c_ulong) -> c_int;
    FPDF_LoadPage(d: H, i: c_int) -> H;
    FPDF_ClosePage(p: H);
    FPDF_GetPageWidthF(p: H) -> c_float;
    FPDF_GetPageHeightF(p: H) -> c_float;
    FPDF_GetPageSizeByIndexF(d: H, i: c_int, s: *mut PointF) -> c_int;
    FPDF_PageToDevice(p: H, x: c_int, y: c_int, w: c_int, h: c_int, rot: c_int, px: c_double, py: c_double, dx: *mut c_int, dy: *mut c_int) -> c_int;
    FPDFBitmap_CreateEx(w: c_int, h: c_int, fmt: c_int, buf: *mut c_void, stride: c_int) -> H;
    FPDFBitmap_FillRect(b: H, x: c_int, y: c_int, w: c_int, h: c_int, color: c_ulong) -> c_int;
    FPDFBitmap_GetBuffer(b: H) -> *mut c_void;
    FPDFBitmap_GetWidth(b: H) -> c_int;
    FPDFBitmap_GetHeight(b: H) -> c_int;
    FPDFBitmap_GetStride(b: H) -> c_int;
    FPDFBitmap_GetFormat(b: H) -> c_int;
    FPDFBitmap_Destroy(b: H);
    FPDF_RenderPageBitmap(b: H, p: H, x: c_int, y: c_int, w: c_int, h: c_int, rot: c_int, flags: c_int);
    FPDF_ImportPagesByIndex(dst: H, src: H, idx: *const c_int, n: c_ulong, at: c_int) -> c_int;
    FPDF_ImportNPagesToOne(src: H, w: c_float, h: c_float, x: usize, y: usize) -> H;
    FPDF_CopyViewerPreferences(dst: H, src: H) -> c_int;
    FPDF_MovePages(d: H, idx: *const c_int, n: c_ulong, dest: c_int) -> c_int;
    FPDFPage_New(d: H, i: c_int, w: c_double, h: c_double) -> H;
    FPDFPage_Delete(d: H, i: c_int);
    FPDFPage_GetRotation(p: H) -> c_int;
    FPDFPage_SetRotation(p: H, r: c_int);
    FPDFPage_SetCropBox(p: H, l: c_float, b: c_float, r: c_float, t: c_float);
    FPDFPage_Flatten(p: H, flag: c_int) -> c_int;
    FPDFPage_CountObjects(p: H) -> c_int;
    FPDFPage_GetObject(p: H, i: c_int) -> H;
    FPDFPage_InsertObject(p: H, o: H);
    FPDFPage_GenerateContent(p: H) -> c_int;
    FPDFPageObj_Destroy(o: H);
    FPDFPageObj_GetType(o: H) -> c_int;
    FPDFPageObj_GetBounds(o: H, l: *mut c_float, b: *mut c_float, r: *mut c_float, t: *mut c_float) -> c_int;
    FPDFPageObj_Transform(o: H, a: c_double, b: c_double, c: c_double, d: c_double, e: c_double, f: c_double);
    FPDFPageObj_GetMatrix(o: H, m: *mut MatrixF) -> c_int;
    FPDFPageObj_SetMatrix(o: H, m: *const MatrixF) -> c_int;
    FPDFPageObj_SetBlendMode(o: H, m: *const c_char);
    FPDFPageObj_SetFillColor(o: H, r: c_uint, g: c_uint, b: c_uint, a: c_uint) -> c_int;
    FPDFPageObj_GetFillColor(o: H, r: *mut c_uint, g: *mut c_uint, b: *mut c_uint, a: *mut c_uint) -> c_int;
    FPDFPageObj_SetStrokeColor(o: H, r: c_uint, g: c_uint, b: c_uint, a: c_uint) -> c_int;
    FPDFPageObj_SetStrokeWidth(o: H, w: c_float) -> c_int;
    FPDFPageObj_SetLineJoin(o: H, j: c_int) -> c_int;
    FPDFPageObj_SetLineCap(o: H, j: c_int) -> c_int;
    FPDFPageObj_CreateNewPath(x: c_float, y: c_float) -> H;
    FPDFPageObj_SetIsActive(o: H, on: c_int) -> c_int;
    FPDF_GetPageLabel(d: H, i: c_int, b: *mut c_void, n: c_ulong) -> c_ulong;
    FPDFPath_CountSegments(o: H) -> c_int;
    FPDFPath_LineTo(o: H, x: c_float, y: c_float) -> c_int;
    FPDFPath_BezierTo(o: H, x1: c_float, y1: c_float, x2: c_float, y2: c_float, x3: c_float, y3: c_float) -> c_int;
    FPDFPath_Close(o: H) -> c_int;
    FPDFPath_SetDrawMode(o: H, fill: c_int, stroke: c_int) -> c_int;
    FPDFPageObj_NewImageObj(d: H) -> H;
    FPDFImageObj_SetBitmap(pages: *mut H, n: c_int, o: H, b: H) -> c_int;
    FPDFImageObj_LoadJpegFileInline(pages: *mut H, n: c_int, o: H, f: *mut FileAccess) -> c_int;
    FPDFImageObj_GetRenderedBitmap(d: H, p: H, o: H) -> H;
    FPDFPageObj_CreateTextObj(d: H, f: H, size: c_float) -> H;
    FPDFText_SetText(o: H, t: *const u16) -> c_int;
    FPDFText_LoadCidType2Font(d: H, data: *const u8, len: c_uint, says: *const c_char, map: *const u8, maplen: c_uint) -> H;
    FPDFText_SetCharcodes(o: H, c: *const u32, n: usize) -> c_int;
    FPDFText_LoadFont(d: H, data: *const u8, len: c_uint, ty: c_int, cid: c_int) -> H;
    FPDFText_LoadStandardFont(d: H, name: *const c_char) -> H;
    FPDFTextObj_GetFont(o: H) -> H;
    FPDFTextObj_GetFontSize(o: H, s: *mut c_float) -> c_int;
    FPDFTextObj_GetText(o: H, tp: H, buf: *mut u16, len: c_ulong) -> c_ulong;
    FPDFTextObj_GetTextRenderMode(o: H) -> c_int;
    FPDFTextObj_SetTextRenderMode(o: H, m: c_int) -> c_int;
    FPDFFont_GetBaseFontName(f: H, buf: *mut c_char, len: usize) -> usize;
    FPDFFont_GetIsEmbedded(f: H) -> c_int;
    FPDFFont_GetFlags(f: H) -> c_int;
    FPDFFont_GetWeight(f: H) -> c_int;
    FPDFFont_GetGlyphWidth(f: H, glyph: c_uint, size: c_float, w: *mut c_float) -> c_int;
    FPDFFont_Close(f: H);
    FPDFText_LoadPage(p: H) -> H;
    FPDFText_ClosePage(tp: H);
    FPDFText_CountChars(tp: H) -> c_int;
    FPDFText_GetUnicode(tp: H, i: c_int) -> c_uint;
    FPDFText_GetCharOrigin(tp: H, i: c_int, x: *mut c_double, y: *mut c_double) -> c_int;
    FPDFText_IsGenerated(tp: H, i: c_int) -> c_int;
    FPDFText_GetCharBox(t: H, i: c_int, l: *mut c_double, r: *mut c_double, b: *mut c_double, top: *mut c_double) -> c_int;
    FPDFText_GetLooseCharBox(tp: H, i: c_int, r: *mut RectF) -> c_int;
    FPDFFormObj_CountObjects(o: H) -> c_int;
    FPDFFormObj_GetObject(o: H, i: std::ffi::c_ulong) -> H;
    FPDFText_GetTextObject(tp: H, i: c_int) -> H;
    FPDFBookmark_GetFirstChild(d: H, b: H) -> H;
    FPDFBookmark_GetNextSibling(d: H, b: H) -> H;
    FPDFBookmark_GetTitle(b: H, buf: *mut c_void, len: c_ulong) -> c_ulong;
    FPDFBookmark_GetDest(d: H, b: H) -> H;
    FPDFBookmark_GetAction(b: H) -> H;
    FPDFAction_GetDest(d: H, a: H) -> H;
    FPDFAction_GetURIPath(d: H, a: H, buf: *mut c_void, len: c_ulong) -> c_ulong;
    FPDFDest_GetDestPageIndex(d: H, dest: H) -> c_int;
    FPDFLink_GetLinkAtPoint(p: H, x: c_double, y: c_double) -> H;
    FPDFLink_GetDest(d: H, l: H) -> H;
    FPDFLink_GetAction(l: H) -> H;
    FPDFPage_CreateAnnot(p: H, sub: c_int) -> H;
    FPDFPage_GetAnnotCount(p: H) -> c_int;
    FPDFPage_GetAnnot(p: H, i: c_int) -> H;
    FPDFPage_CloseAnnot(a: H);
    FPDFPage_RemoveAnnot(p: H, i: c_int) -> c_int;
    FPDFAnnot_GetSubtype(a: H) -> c_int;
    FPDFAnnot_AppendObject(a: H, o: H) -> c_int;
    FPDFAnnot_SetColor(a: H, ty: c_int, r: c_uint, g: c_uint, b: c_uint, al: c_uint) -> c_int;
    FPDFAnnot_GetColor(a: H, ty: c_int, r: *mut c_uint, g: *mut c_uint, b: *mut c_uint, al: *mut c_uint) -> c_int;
    FPDFAnnot_AppendAttachmentPoints(a: H, q: *const Quad) -> c_int;
    FPDFAnnot_SetRect(a: H, r: *const RectF) -> c_int;
    FPDFAnnot_GetRect(a: H, r: *mut RectF) -> c_int;
    FPDFAnnot_SetStringValue(a: H, k: *const c_char, v: *const u16) -> c_int;
    FPDFAnnot_GetStringValue(a: H, k: *const c_char, buf: *mut u16, len: c_ulong) -> c_ulong;
    FPDFAnnot_GetLinkedAnnot(a: H, k: *const c_char) -> H;
    FPDFPage_GetAnnotIndex(p: H, a: H) -> c_int;
    FPDFImageObj_GetImagePixelSize(o: H, w: *mut c_uint, h: *mut c_uint) -> c_int;
    FPDFAnnot_SetFlags(a: H, f: c_int) -> c_int;
    FPDF_NewXObjectFromPage(dst: H, src: H, i: c_int) -> H;
    FPDF_CloseXObject(x: H);
    FPDF_NewFormObjectFromXObject(x: H) -> H;
    FPDFDOC_InitFormFillEnvironment(d: H, info: *mut FormFillInfo) -> H;
    FPDFDOC_ExitFormFillEnvironment(f: H);
    FORM_OnAfterLoadPage(p: H, f: H);
    FORM_OnBeforeClosePage(p: H, f: H);
    FORM_OnMouseMove(f: H, p: H, m: c_int, x: c_double, y: c_double) -> c_int;
    FORM_OnLButtonDown(f: H, p: H, m: c_int, x: c_double, y: c_double) -> c_int;
    FORM_OnLButtonUp(f: H, p: H, m: c_int, x: c_double, y: c_double) -> c_int;
    FORM_OnKeyDown(f: H, p: H, k: c_int, m: c_int) -> c_int;
    FORM_OnChar(f: H, p: H, ch: c_int, m: c_int) -> c_int;
    FORM_ForceToKillFocus(f: H) -> c_int;
    FORM_GetFocusedAnnot(f: H, page: *mut c_int, a: *mut H) -> c_int;
    FPDFAnnot_GetFormFieldType(f: H, a: H) -> c_int;
    FORM_SetFocusedAnnot(f: H, a: H) -> c_int;
    FORM_SelectAllText(f: H, p: H) -> c_int;
    FORM_ReplaceSelection(f: H, p: H, t: *const u16);
    FPDFPage_HasFormFieldAtPoint(f: H, p: H, x: c_double, y: c_double) -> c_int;
    FPDF_GetFormType(d: H) -> c_int;
    FPDF_SetFormFieldHighlightColor(f: H, ty: c_int, c: c_ulong);
    FPDF_SetFormFieldHighlightAlpha(f: H, a: u8);
    FPDF_FFLDraw(f: H, b: H, p: H, x: c_int, y: c_int, w: c_int, h: c_int, rot: c_int, flags: c_int);
}

static API: OnceLock<Result<Api, String>> = OnceLock::new();

fn api() -> &'static Api {
    API.get().and_then(|r| r.as_ref().ok()).expect("PDFium is not loaded")
}

/// Windows builds carry PDFium inside the exe. It is unpacked once to the user's own
/// app-data folder, and replaced if that copy is not byte-for-byte ours.
#[cfg(windows)]
fn candidates() -> Result<Vec<PathBuf>, String> {
    const DLL: &[u8] = include_bytes!("../vendor/windows/pdfium.dll");
    let dir = dirs::data_local_dir().unwrap_or_else(std::env::temp_dir).join("pagewright");
    let path = dir.join(format!("pdfium-{}.dll", env!("CARGO_PKG_VERSION")));
    let good = || std::fs::read(&path).is_ok_and(|d| d == DLL);
    if !good() {
        let tmp = dir.join(format!("pdfium-{}.part", std::process::id()));
        let r = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&tmp, DLL)).and_then(|_| std::fs::rename(&tmp, &path));
        // Another window may have unpacked it at the same moment.
        if !good() {
            return Err(format!("Could not unpack the PDF library to {}: {}", dir.display(), r.err().map(|e| e.to_string()).unwrap_or_default()));
        }
    }
    Ok(vec![path])
}
#[cfg(not(windows))]
fn candidates() -> Result<Vec<PathBuf>, String> {
    let name = "libpdfium.so";
    let mut v = vec![];
    #[cfg(feature = "embedded")]
    {
        const SO: &[u8] = include_bytes!("../vendor/linux/libpdfium.so");
        let dir = dirs::data_local_dir().unwrap_or_else(std::env::temp_dir).join("pagewright");
        let path = dir.join(format!("pdfium-{}.so", env!("CARGO_PKG_VERSION")));
        if !std::fs::read(&path).is_ok_and(|d| d == SO) {
            let tmp = dir.join(format!("pdfium-{}.part", std::process::id()));
            let _ = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&tmp, SO)).and_then(|_| std::fs::rename(&tmp, &path));
        }
        v.push(path);
    }
    if let Some(p) = std::env::var_os("PAGEWRIGHT_PDFIUM") {
        v.push(PathBuf::from(p));
    }
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.canonicalize().ok()).and_then(|e| e.parent().map(|p| p.to_path_buf())) {
        v.push(dir.join(name));
        v.push(dir.join("../lib/pagewright").join(name));
    }
    v.push(PathBuf::from("/usr/lib/pagewright").join(name));
    if cfg!(debug_assertions) || cfg!(test) {
        v.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("vendor/linux").join(name));
    }
    Ok(v)
}

/// Load PDFium once. Safe to call repeatedly.
pub fn init() -> Result<(), String> {
    API.get_or_init(|| unsafe {
        let tried = candidates()?;
        for p in tried.iter().filter(|p| p.exists()) {
            let lib = libloading::Library::new(p).map_err(|e| format!("Could not load {}: {e}", p.display()))?;
            let api = Api::load(Box::leak(Box::new(lib)))?;
            (api.FPDF_InitLibrary)();
            return Ok(api);
        }
        Err(format!("The PDF library is missing. Looked in: {}", tried.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ")))
    })
    .as_ref()
    .map(|_| ())
    .map_err(|e| e.clone())
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn from_wide(b: &[u16]) -> String {
    let end = b.iter().position(|c| *c == 0).unwrap_or(b.len());
    String::from_utf16_lossy(&b[..end])
}
