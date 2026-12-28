# What's new in FicShelf

Each release's section here is shown at the top of its page on GitHub.

## 3.0.4

- **Narrow table columns are fixed in every document, everywhere in it.** 3.0.3 looked at tables in the body of .docx files. Now Pagewright also checks tables in headers, footers, footnotes, endnotes and text boxes, tables inside other tables, and merged cells, in any document it turns into a PDF.
- **Measured with the real fonts.** Words are measured with the font they're set in (or one drawn to the same widths, such as Liberation Serif for Times New Roman and Carlito for Calibri), at their size, in bold, italic or capitals. That includes fonts set by the document's theme and styles. A word that just fits, as in Word, is left alone.
- **Each page's own width:** landscape pages and pages in columns get tables sized to them. A table inside a cell stays inside that cell.
- **Centering done with indents set in a style** is fixed too, not only indents typed on the paragraph itself.
- **Older files:** .doc, .rtf, .odt and other word-processor files get the same check when LibreOffice is installed.

## 3.0.3

- **Word tables with columns too narrow for their words now convert cleanly.** Word files that started out as PDFs often fake centering with indents, so a narrow column, such as a Status column, splits "Submitted" into "Sub" and "mitted" on every row. When Pagewright turns a Word file into a PDF (**Files to PDF**, opening or inserting it in the editor, or an attachment in an email), it now widens those columns, centers the cells properly and keeps the table inside the page margins. It says which column it widened. Your Word file isn't changed. To keep the original layout, set **Narrow Table Columns** to **Leave as They Are** in Files to PDF.

## 3.0.2

- **A pacman package for CachyOS and Arch**: `pagewright-3.0.2-1-x86_64.pkg.tar.zst`. Install it with `sudo pacman -U`, and pacman brings in everything Pagewright needs, above all WebKitGTK, and keeps it. Without WebKitGTK, Pagewright can't start at all, and an orphan clean-up could remove it when FicShelf was installed with `install-local.sh`. **Check for updates** installs new versions of the package the same way.
- `install-local.sh` now stops and says how to install WebKitGTK if it's missing, instead of installing a program that can't start.

## 3.0.1

- **Bookmarks in the PDF editor** (View → Bookmarks): drag a bookmark to reorder it, or drop it onto another to put it inside. Right-click for **Move Up**, **Move Down**, **Indent**, **Outdent** and **Point to This Page**, which sends the bookmark to the page you're on.
- **Headers and footers in the PDF editor:** **Remove** no longer fails over and over with "There is nothing of that kind here that Pagewright added". That happened when a header's text had already been taken off another way, for example from the panel's list of headers found on the pages. Pressing Remove now clears it.

## 3.0.0

**On computers, FicShelf is now Pagewright**: the Pagewright PDF editor and your FicShelf library in one program. The Android app is still FicShelf.

- **Opening Pagewright** shows the PDF editor's home. The new **Library** button opens your books; so does right-click → **Library** on Pagewright's menu entry or taskbar icon. Typing `ficshelf` in a terminal still opens the library.
- **Double-click a PDF** to edit it in Pagewright. **Double-click an EPUB** (or a comic or Kindle book) to read it in the library. If it isn't in your library yet, the reader shows **Add to library**, and nothing about the book is kept until you press it. If the library is already open, the book opens there.
- **Edit this PDF**: in the library's PDF reader, **⋮ → Edit this PDF** opens the file in the editor. In the editor, **View → Open In Library** goes back.
- **Your library stays where it is**, with every book, position and setting. Pagewright's editor settings carry over too.
- **Page numbers are much faster** for books split into many files: a Bible-sized book with a file per chapter numbers its pages in about 30 seconds instead of over two minutes.
- Fixed: memory crept up with every book opened, until the app was restarted.

**Installing on CachyOS:** unpack the `linux-arch-cachyos` file and run `sudo ./install-local.sh`; it replaces FicShelf. If you also had Pagewright installed separately, remove it: `sudo pacman -R pagewright`, and any copy in `~/.local` from Pagewright's own installer. **On Windows**, the installer removes earlier FicShelf and Pagewright installs first.

## 2.4.0

FanFiction.net and Wattpad, the honest way: FicShelf doesn't download from either (FanFiction.net sits behind a bot check, and Wattpad only allows reading in a browser or its app), but it keeps track of them.

- **Links** (a new Library tab): paste a FanFiction.net, Wattpad or any other story's address to keep it, with your status (to read, reading, finished, on hold, dropped), the chapter you're on, tags and notes. **Open** takes you to the story (on FanFiction.net, at your chapter); on a computer it opens in a FicShelf window. Nothing is fetched from the site: the title comes from the link, and you can change it. Links sync between your devices like everything else.
- **FanFiction.net and Wattpad** are on the Sites list (Servers screen).
- **EPUBs of FanFiction.net and Wattpad stories you already have** (saved with FanFicFare and similar tools) now show their fandom (FanFiction.net's "category"), rating and whether the story is complete, in the book's menu, and group by fandom and rating in the Series tab. **Open on FanFiction.net / Wattpad / AO3** in the book's menu takes you to the story's page. Books already in your library are looked at again in the background.

## 2.3.4

- The Library resizes smoothly: covers grow and shrink with the window instead of jumping to phone size below 720 pixels, the Continue reading row matches the grid, and long titles stop at two lines so cards line up.

## 2.3.3

- **Update from the right-click menu**: right-click FicShelf in the application menu or on the taskbar → **Check for updates now**. FicShelf downloads the new version and installs it itself (on CachyOS/Arch it asks for your password, as for any system program; on Windows the installer opens), then starts again. The banner's button is now **Update now** too.
- **Open previous version** (same menu, and Settings → About and help): the version before the last update is kept, in case a new one misbehaves.
- Only one FicShelf opens at a time: starting it again brings the open one to the front.
- Install 2.3.3 by hand once (on CachyOS: unpack it and run `sudo ./install-local.sh`); updates after that can come from the menu.

## 2.3.2

- Drop-down menus (sort order, grouping and others) are readable on Linux: they no longer take a light background from the system theme under FicShelf's dark theme.

## 2.3.1

- A long series name gets a line of its own above the series' buttons, instead of being squeezed into a narrow column.

## 2.3.0

**Podcasts** (new in the menu).

- **Find shows** by name (from Apple's podcast directory), or **paste a feed link**: any show with an RSS feed, including private Patreon or Supercast feeds.
- **New episodes** across all your shows, newest first (ones you've started come first), and each show's full episode list with notes, dates, lengths and how much is left.
- **Stream or download**: play straight away, or download for offline listening (into Podcasts/<show> beside your books). Per show: download new episodes by themselves, and delete downloads once played.
- Plays in the **podfic player**: keeps going with the screen off, lock-screen controls, back 15 / forward 30, speed, sleep timer, and your place kept in every episode. An episode counts as played in its last half minute.
- **Synced** through Google Drive like your books: the shows you follow (and unfollow) and your place in every episode carry between your phone and computer.
- New episodes are looked for when you open Podcasts and a little after FicShelf starts (at most every couple of hours), or with ↻ Check.

## 2.2.0

A proper webtoon reader.

- **Webtoons tab** in the Library: every comic whose pages are long vertical strips (FicShelf measures them, in the background for comics already in the library), and any comic you switch to Long strip, grouped by series.
- **Episodes run on**: scroll to the end of an episode and FicShelf carries straight on into the next one in the series (or tap Read the next episode). Turn it off in the comic settings.
- **Strip width and gaps** (comic settings, in Long strip): Auto, Narrow, Medium, Wide or Full width, and no, small or large gaps between pages.
- **Webtoon and manga sites** (Servers): WEBTOON, Tapas, MANGA Plus, LINEマンガ and ピッコマ, to read on the official sites with your own account. On a computer they open in their own window; on a phone, in your browser.

## 2.1.0

Ideas from Komikku.

- **Hide books**: in Library ⋯ → Shelves and hiding, mark tags as **Hide** and/or hide works AO3 rates Explicit. They stay out of the Library and Continue reading until you turn on Library ⋯ → Show hidden books, which switches itself off again when FicShelf restarts.
- **Group the library** (Series tab → the new menu next to the sort): by series as before, or by author, fandom, tag, status, AO3 rating or folder. FicShelf now reads each AO3 work's rating and fandoms (books already in the library are looked at in the background), and you can search them: `fandom:"good omens"`, `rated:explicit`.
- **Your order**: Library ⋯ → Arrange books…, then drag books where you want them. The new sort "Your order" keeps it; books added later appear first.
- **Page-colour background** for comics: the space around a page takes the colour of its edges instead of black or white bars (Comic settings, on by default).
- **Cover colours and viewer**: the book menu and a series' header take their colour from the cover; **View cover** shows it large, to save or share.
- **Two-way AniList / MyAnimeList sync**: volumes you read in another app are brought in (the first ones in the series are marked finished); nothing is ever marked unread.
- **More like this**: recommendations from AniList or MyAnimeList for a tracked series (series header, or the Track dialog).
- **OCR translator** for comics (⋮ → Read and translate text on the page): drag a box round a speech bubble, and its text is read on your device (English, Japanese, or vertical Japanese), ready to correct, copy or translate.

## 2.0.0

FicShelf 2.0: everything from the 1.x releases together, finished.

- **Reading:** EPUB, PDF (with a Text view that rewraps small print), Kindle books, comics (CBZ, CBR, CB7, folders) with a long-strip mode for webtoons, and podfic audio that keeps playing with the screen off.
- **Read aloud**, dictionary and Wikipedia look-up, footnote pop-ups, a reading ruler, your own fonts and CSS, page-turn animations and tap zones you set yourself, and two books side by side.
- **Your library:** watched folders, series, tags, ratings, shelves, Calibre-style search, bulk editing, duplicates, metadata look-up, and removing books with the choice of deleting their files.
- **AO3:** search, bookmarks and update checks, paced and polite, with a cooldown when AO3 asks for one.
- **Elsewhere:** Google Drive sync, OPDS book servers (Komga, Kavita, Calibre-Web), AniList and MyAnimeList tracking, share over Wi-Fi, backups.
- **History and statistics**, Continue reading, and incognito mode.

The detail of each change is in the sections below.

## 1.3.1

- **Delete from disk:** after you confirm removing books from the library, FicShelf asks whether to delete their files from the device as well (Delete or Keep). Keep leaves them where they are, as before.

## 1.3.0

Features found in other reading apps (Moon+ Reader, KOReader, Readest, Librera, Kindle).

- **Read aloud** (⋮ → Read aloud, in EPUBs): your phone's or computer's voice reads the book, highlighting each paragraph and turning the pages as it goes. Pause, skip back or forward a paragraph, change the speed and voice, and set a sleep timer (15–60 minutes or the end of the chapter).
- **Look up** a selected word or name: its dictionary meanings (Wiktionary) and a Wikipedia summary in a pop-up, plus **Translate** for any passage.
- **Footnote pop-ups**: tap a note mark (¹, [2], *) to read the note without leaving the page.
- **Export** a book's highlights, notes and bookmarks as a Markdown file (Bookmarks and notes → Export…), sorted by chapter. On a phone you can send it straight to another app.
- **Reading ruler** (Display): a clear band over the lines you're reading, with the rest of the page dimmed. Drag its tab to move it.
- **Your own fonts and CSS** (Aa): add TTF, OTF or WOFF fonts, and your own styling for every book. Press and hold one of your fonts to remove it.
- **Page turns**: new Flip and Cover animations, and **your own tap zones**: choose what each of nine parts of the page does (next, previous, menu, bookmark, read aloud, chapters, search, day/night or nothing), and what swiping up or down does (Settings → Reading and appearance → Tapping the page → Your own).
- **Two books side by side** (⋮ → A second book beside this one): an EPUB or Kindle book in the right half, with its own pages and place. Made for the Fold's inner screen and computers.
- **PDF Text view** (⋮ in a PDF): a page's words rewrapped to fit the screen in your font and size, so small print reads on a phone.

## 1.2.5

- Opens EPUBs that stopped with "uncompressed data size mismatch": books whose files are labelled with the wrong sizes inside are mended as they open (your file is left as it is).
- An automatic sync that finds no internet (phones often cut apps off as they go into the background) is tried again when you come back to FicShelf, instead of going in the error log.

## 1.2.4

- **Connecting Google Drive works on phones.** FicShelf lost the sign-in while you approved it in the browser; it now keeps waiting, and checks as soon as you come back.
- Settings shows only the group you opened, not the list of groups above it.
- Sync problems are written to the error log, including automatic syncs.

## 1.2.3

- **Fixes Google Drive sync sign-in**, which Google refused with "invalid_scope". Sync now keeps its file, `ficshelf-sync.json`, in your Drive where you can see it, and FicShelf can still only see the files it made itself.

## 1.2.2

- **Tidier Settings**: it opens on six groups (Reading and appearance, Library and storage, AO3, Sync and sharing, AniList and MyAnimeList, About and help), and each opens on its own screen. The reader's ⋯ → Settings goes straight to Reading and appearance.

## 1.2.1

- **AniList and MyAnimeList sign-in now works** (Settings → AniList and MyAnimeList).

## 1.2.0

Ideas borrowed from Mangayomi, for manga and comics especially.

- **Long-strip (webtoon) mode** for comics: one continuous scroll instead of pages. It turns on by itself for books with very tall pages; switch between Pages, Right-to-left and Long strip in the comic settings.
- **Display settings** in the reader (⋯ → Display): brightness, warmth, black and white, crop white borders off comic pages, keep the screen on, and auto-scroll at a speed you choose.
- **History** (new in the menu): what you read and when, with **reading statistics**: time read this week, month and year, a daily streak, and the books you have spent most time with.
- **Continue reading** row at the top of the Library.
- **Incognito mode** (Library ⋯): nothing you open is added to history, statistics or AniList/MyAnimeList, and sync waits until you turn it off.
- **Shelves**: pin tags as tabs across the top of the Library (Library ⋯ → Shelves…).
- **Book servers** (new in the menu): browse, search and download from Komga, Kavita, Calibre-Web, Calibre's content server or any other OPDS catalogue.
- **AniList and MyAnimeList**: sign in under Settings, link a series with its **Track** button, and your list is updated as you finish volumes.

## 1.1.9

- The series header no longer stays on screen after going back to the list of all series.

## 1.1.8

- The Library remembers **All books / Series**, and the series you had open, after switching apps or restarting.

## 1.1.7

- **Removing several books** (Library ⋯ → Select books → Remove) removes them all at once and says how many went.
- Books you remove from a watched folder are not added back by the next folder check (unless the file changes).

## 1.1.6

- **The bookshelf icon on Android.** Phones showed Tauri's default logo; now they show FicShelf's own, shaped to fit the phone's icon style.

## 1.1.5

- Fixes backups (and AO3 saves, podfic downloads and conversions) failing with "Operation not permitted" in Android's Download and Documents folders, and tidies up the unfinished files they left.

## 1.1.4

- **Check for app updates** in the Library ⋯ menu (it is also under Settings → About FicShelf).

## 1.1.3

- **Rename a series** in one go: open it and tap Rename series, or long-press its cover in the Series view. Every book keeps its number; a name already in use merges the two.
- **Look again** in Find duplicates, to scan once more after merging.

## 1.1.2

- Fixes 1.1.0 and 1.1.1 closing straight away on Android phones.

## 1.1.1

- Withdrawn: still closed on Android.

## 1.1.0

Library tools in the spirit of Calibre:

- **Tags, ratings and read status.** Tag books your own way, give them 1–5
  stars, and mark them unread, reading or finished (Edit details, or Mark
  as finished in the book menu). They sync between devices.
- **Search like Calibre.** The library filter understands `tag:`,
  `author:`, `series:`, `rating:>=4`, `status:unread`, `format:manga` and
  more, with `-` to leave things out. Library ⋯ → Search tips lists them.
- **Edit many books at once.** Library ⋯ → Select books: set the author or
  series (and number them in order), add or remove tags, set the rating or
  status, or remove them, all together.
- **Find duplicates.** Library ⋯ → Find duplicates finds identical files and
  books added twice in different formats; keep one and the others' notes,
  tags and place move to it.
- **Find details online.** From a book's menu: look it up on Google Books
  and Open Library and use the title, author and cover.
- **More formats.** CBR, CB7 and folders of page images read as comics;
  DRM-free MOBI and AZW3 (Kindle) books open in the reader.
- **Convert.** Kindle books to EPUB and comics to CBZ, from the book menu,
  keeping notes and place. The original file is left as it was.
- **Share over Wi-Fi.** Settings → Share over Wi-Fi shows an address and a
  PIN; open it in a browser on another device on the same Wi-Fi to browse
  and download books. Off unless switched on.
- Android 8.0 or newer is now needed.

- **Folders are watched.** Folders added with Add folder (read in place on a
  phone; any folder on a computer) are checked for new books each time
  FicShelf opens, and with the new **Check folders** button in the Library.
  Only new files are opened, so it takes seconds even for a big library.
- Adding a folder again only adds what is new, quickly.
- Settings → Folders FicShelf watches lists them, with Stop watching.

## 1.0.0

The first stable release.

- **Big libraries**: on a phone, Add folder can read books where they are
  (no copies), folders import in the background with progress, and covers
  are kept as thumbnails.
- **New version notices.** FicShelf checks for a newer release once a day
  (one request to GitHub, never to AO3) and offers the download for your
  device. It can be switched off in Settings → About FicShelf.
- **Report a problem** in Settings → About FicShelf opens your email app
  with the error log filled in; nothing is sent until you press Send.
- **About FicShelf**: version, what's new, the privacy policy.
- **A short welcome** on a fresh install.
- **Accessibility**: every symbol-only button has a label for screen
  readers, keyboard focus is visible, and on phones the text follows the
  system font size.
- **Gentle with AO3**: a cooldown when AO3 says slow down or is overloaded,
  at most 30 works saved an hour, and automatic sign-in stops after two
  refused passwords.
- **Safe keeping**: backup and restore, and a weekly automatic backup of
  your reading data.
- **Podfics**: play in the background with lock-screen controls, players
  inside works stream the same way, and every chapter's audio is kept.

## 0.8.1

For big libraries:

- **Read in place** (phone): Add folder can read books straight from the
  folder, with no copies, using Android's All files access. Copying is still
  there for small folders.
- **Folders come in in the background** with a progress bar, instead of
  freezing the app on a big folder.
- **Covers are stored as thumbnails**, so a big comic library does not fill
  the database with full-size pages.

## 0.8.0

The release candidate for 1.0.0: everything in the 1.0.0 list, ready for testing. When 1.0.0 is published, this version will offer it by itself.
