# Pagewright

Offline PDF editor and toolbox for Linux and Windows, written in Rust.

- **Edit:** whole paragraphs that re-wrap (alignment, spacing, lists, text below moves down), spell check, single lines, pictures (turn, crop, replace), drawn shapes (move, resize, recolor), video and sound, links, crop, find and replace. Writes Chinese, Japanese, Korean, Arabic, Hebrew, Hindi and more with your installed fonts. Headers, page numbers, watermarks, logos and backgrounds with a live preview; update or remove them later.
- **Comment:** highlight, underline, strike out, draw, polygons and clouds, notes, text boxes, callouts, replies, resolve, search, your own stamps, measure (distance, area, scale), printable summary, list of all comments.
- **Forms and sign:** fill in, create fields (with radio buttons, dates, required fields and sums), find the blanks on a flat form, run the form’s own scripts, fill many forms from a table, “Sign here” fields, drawn/typed/photo signatures, certificate signatures, signature check.
- **Pages:** reorder, cut, copy, paste, duplicate, rotate, flip, delete, extract, print a selection. Drop PDFs, Word, Excel, OpenDocument files or pictures on the thumbnails to insert them, drag pages onto another PDF’s tab to copy them, or scan straight in. **Protect:** redact (removes only what you mark, with a private-info finder), passwords, locking to certain people’s certificates, properties, attachments, accessibility check and tags.
- **View:** side by side, two pages, your last tabs and pages, your own shortcuts, sepia, night, full-screen presenting, layers, bookmarks, read aloud, snapshot.
- **64 tools** for merging, splitting, compressing, OCR (with a check of doubtful words), converting, cleaning, signing and protecting in bulk, plus batch actions, folder search, comparison and print-shop checks. Turns Office files, photos (HEIC and PSD too), Markdown, email, e-books, comics and ZIPs into PDFs. Find any of them with Ctrl+K.

## Install
Pagewright is built and released from this repository, together with the reading library: on Linux and Windows the program called Pagewright is this editor and FicShelf's library in one (see the [main README](../README.md)). Install it from the [releases](https://github.com/mrichman45/ficshelf/releases); on CachyOS, unpack the `linux-arch-cachyos` file and run `sudo ./install-local.sh`. Updates come through **Check for updates** (the editor hands over to the library's updater).

This folder is the editor itself, a Rust library (`src/lib.rs`) the program in `src-tauri` carries inside it; its build settings and crate patches are in `src-tauri/Cargo.toml`. Its history from when it had its own repository is kept: `git log` the second parent of the commit that brought it in ("Bring in Pagewright, with its history").

Virtual machines without a graphics driver (WinBoat, for example) are fine: the window is then drawn on the CPU. `--software` forces that.

Optional helpers: LibreOffice (only for old or unusual formats such as .doc, .ppt and .odt; used for other Office files too when installed), Tesseract (OCR), Ghostscript (PDF/A, PDF/X, ink preview), SANE (scanning on Linux), DjVuLibre (DjVu) and MuPDF tools (XPS). Unsaved work is copied aside every 30 seconds and offered again after a crash.

## If something goes wrong
Start it from a terminal with `--debug` to see a log, on Windows too. Compress in versions before 0.5.1 could lose content: Repair PDF in newer versions brings it back.

## Command line (Linux)
`pagewright --help` lists every tool, e.g. `pagewright tool compress scan.pdf --level strong`. Originals are never overwritten.

## Build
`./build-all.sh windows` makes a single `dist/Pagewright.exe` from Linux, `./build-all.sh linux` the Linux package, and `./build-all.sh` both. Packages needed are listed at the top of the script. Tests: `cargo test`.

## Code
| File | Job |
|---|---|
| `src/ffi.rs` | loads PDFium at run time |
| `src/engine.rs` | one open PDF: rendering, text, annotations, forms, pages |
| `src/content.rs` | edits page instructions in place, then checks nothing else moved |
| `src/merge.rs` | joins PDFs, keeping forms, links and bookmarks |
| `src/script.rs` | writing systems: shaping, right-to-left, a small font per line |
| `src/formjs.rs` | form scripts, run in a separate process |
| `src/more.rs`, `src/import.rs` | page and cleanup tools, other file types to PDF |
| `src/surgery.rs` | passwords, compression, redaction |
| `src/tools.rs`, `src/export.rs` | batch tools, Word/Excel/PowerPoint output |
| `src/ui/` | the window (egui) |

## Known limits
- Text below a growing paragraph only moves if no lines or boxes are drawn there and the page has room.
- Arabic and Hebrew look right on the page but not in the box while typing. Editing a paragraph in a joined-up script gives it one look throughout. Color emoji work in Add text only.
- Redaction turns a page into a picture when it can’t take it apart safely. Document title and bookmarks are left alone.
- Certificate signing supports RSA IDs, without a timestamp server. The signature check says whether the content changed. It confirms who signed only if the certificate leads to an authority this computer trusts; it does not check for revoked certificates.
- Form scripts cover what most forms use (calculating, formatting, checking, buttons), not all of Acrobat’s. Scripts that react to every keystroke, send data or open windows do nothing.
- Accessibility tags miss tables whose columns almost touch.
- Files locked to people with the older (pre-AES-256) method don’t open.
- Video, sound and 3D open in the computer’s own player, not inside the page.
- On Windows, scanning takes one page at a time.
