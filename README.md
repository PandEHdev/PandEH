<p align="center"><img src="docs/banner.png" width="310" alt="PandEH - The EH makes it sound cool: a crying cartoon panda"></p>

# PandEH

*Pronounced "Panda"*. An all-in-one gallery manager for downloaded E-Hentai galleries kept on your own drives. It browses, reads, tags and organizes them, finds each one's source page to fill in its tags, takes archive downloads from the browser, and keeps them named and in order. It's built for libraries that are tens of thousands large and up but it works for any size.

It's a single Windows program, written in Rust with a GPU-drawn interface (egui). Everything it knows lives in a local SQLite index: it doesn't scan your library to show a list, so switching galleries, searching and picking a random one stay instant at any library size.

![The library: cover grid with collections on the left and the selected gallery's details on the right](docs/screenshots/library.png)

*All screenshots show a made-up library of generated landscapes (`peh showcase`).*

## What it does

**Library**
- Each gallery is a folder of images or a .zip/.cbz archive. Any number of library folders can be added, flat or nested. An *inbox* folder holds unread galleries, and finished ones can move to the library on their own.
- Cover grid and four list views, sorted by title, artist, circle, date, pages, rating, size, last read or shuffled. Type to jump through the current sort.
- Folder names are read for circle, artist, title, parody, language and event, the way E-Hentai names galleries, even when they're cut short or oddly bracketed. `info.json`, `info.txt` and `ComicInfo.xml` are read when present.
- Galleries are tracked by their contents, so moving or renaming one keeps its tags, rating and progress. Re-downloads with more pages are recognized as newer versions, and your data can move over to them.

![The Compact list view with tags, ratings and reading progress](docs/screenshots/list.png)

**Reader**
- Single page, double page (left-to-right or right-to-left) and continuous scroll; fit to screen, width or height, or original size; zoom and pan.
- Next pages are read ahead and decoded before you turn to them, so page turns land on the next frame even from a slow drive or share.
- Page strip, go to page, progress bar, slideshow, animated GIF and WebP, and optional AI upscaling through an external upscaler.
- Videos inside a gallery open in your default player.

| | |
| --- | --- |
| ![The reader showing two pages side by side](docs/screenshots/reader-double.png) | ![The reader with the page thumbnail strip along the bottom](docs/screenshots/reader-strip.png) |

**Tags and organizing**
- E-Hentai style namespaced tags (`artist:`, `parody:`, `female:` and so on) plus your own tags. Tags read from a site are kept separate from tags you add yourself, so a re-read never overwrites your edits.
- Search with tag syntax and autocomplete, saved searches, favorites, 1–5 ratings, collections, read/unread status.
- Tag highlights as on E-Hentai (importable from its My Tags page), category colors, and a tag manager to rename, merge and delete.
- Random gallery and shuffle mode within the current search: unread only, skip recently read, weight toward higher ratings.
- Bulk tagging, bulk rename on disk from the shown title or a naming template (with preview and undo), and renaming one gallery by hand.

![Tag highlights: chosen tags colored in the list, set up as on E-Hentai's My Tags](docs/screenshots/tag-highlights.png)

**Online lookup** (off until you switch it on)
- Searches E-Hentai/ExHentai, panda.chaika.moe, Koakuma and HentaiNexus for each gallery by title and page count, then imports its tags, title and category.
- Sure matches are accepted; the rest wait in a review view that shows candidate covers side by side and can compare pages.
- Paced to stay well within each site's limits: a queue that survives restarts, a daily cap, back-off on errors, and a full stop on a ban notice.
- Optional sign-ins (for ExHentai, favorites, Koakuma and HentaiNexus downloads) are kept in Windows Credential Manager and sent only to their own site.

**AI check** (experimental, off until you switch it on in Settings → Tools)
- A language model, on your own computer by default (Ollama, for one), goes through the galleries waiting for review and suggests an answer for each. Nothing changes until you accept it.

**Browser companion and downloads**
- A userscript, installed from Settings into a userscript manager ([Violentmonkey](https://violentmonkey.github.io/), for one), adds buttons to gallery pages on E-Hentai, ExHentai, Koakuma, panda.chaika.moe and HentaiNexus. They send the gallery to PandEH to link and tag, and show when you already have it or an older version of it.
- Archive downloads can be managed by PandEH instead of the browser. It downloads them a few at a time, resumes after interruptions, names them from the gallery's title through your optional naming template, and links each one to its gallery page when it lands in the library.
- The script talks only to PandEH on your own computer (`127.0.0.1`, with a key). PandEH never requests archives from E-Hentai itself by default.

![The Downloads view: archives downloading a few at a time, with progress, speed and time left](docs/screenshots/downloads.png)

**Tools**
- Duplicates by contents and by similar covers, reviewed side by side; nothing is deleted on its own.
- A delete queue that goes to the Recycle Bin, or with a clear warning on network shares.
- Pack folders into .cbz and unpack again, each checked file by file before the original is moved aside.
- A Problems list for damaged images and wrong file extensions, with opt-in fix and repair tools.
- Library export and import as one JSON file, scheduled backups, and copies of galleries exported with `ComicInfo.xml` and `info.json`.
- Statistics: counts by tag, artist and language, most read, pages read over time and library growth.

| | |
| --- | --- |
| ![The Dupe Checker comparing two copies of a gallery page by page](docs/screenshots/dupe-checker.png) | ![Statistics: pages read per day, galleries added per month, and counts by tag](docs/screenshots/statistics.png) |

**Privacy**
- An optional launch password, a panic key (F12) that hides the window at once, and blurred thumbnails (Ctrl+B).
- Nothing it picks or opens is added to Windows' Recent items.
- Offline by default: no telemetry ever. The network is used only by what you switch on or start: the lookup, downloads, the AI check, installing an upscaler, and looking for a new version of PandEH.
- Your GP is spent only if you turn on downloading newer versions by itself, and never past the limits you set there.
- Your library files are never changed except by tools you run: delete, rename, pack/unpack and the repair tools. Tags and progress live in the index, not in your gallery folders.

## Getting started

Download the zip from the **Releases** page, unpack it anywhere and run `pandeh.exe` (Windows 10 or 11, 64-bit; nothing to install). There is no download for Linux or macOS yet.

Windows will probably say **Windows protected your PC**, as it does for programs that aren't signed and not widely known yet: **More info → Run anyway**. The zip is built from this code by GitHub itself. To check that yours is that file, compare its SHA-256 with the one in the release's notes (`Get-FileHash <zip>` in PowerShell), or, with GitHub's command-line tool, run `gh attestation verify <zip> --repo PandEHdev/PandEH`.

Or build it with Rust:

```
cargo build --release
target\release\pandeh.exe
```

On first start, a short setup walks through library folders, online lookup, sign-ins, the browser companion and upscalers. Every step can be skipped, it can import a previous export instead, and it's under **Tools → Setup wizard** later. By hand:

![The setup wizard on its Library folders step](docs/screenshots/setup-wizard.png)

1. Open **Settings → Library folders…** and add the folder that holds your galleries. Add your unread folder too and mark it as an *inbox*. The first scan runs in the background, and galleries appear as they're found.
2. To use online lookup, open **Lookup → Settings**, switch on the sites you want, and sign in if you use ExHentai.
3. For the browser buttons and downloads, install a userscript manager in your browser (try [Violentmonkey](https://violentmonkey.github.io/), or any other one of your choosing), then use **Install the userscript** under Browser companion in Settings.

App data (index, thumbnails, page cache, backups, logs) lives in `%LOCALAPPDATA%\PandEH`. A file named `portable` beside the executable moves it to a `data` folder there instead.

**To update**, use **Look now** in **Settings → General**, or tick **Look for new versions of PandEH once a day** there (off by default). A new version is installed only when you say so, after its SHA-256 is checked against the one GitHub lists. By hand: quit PandEH, put the new `pandeh.exe` in place of the old one and start it. Your data stays as it is, but an older version may not open it afterward, so export or back up first if you might go back. **To remove it**, use **Settings → Remove PandEH's data**, then delete the program. Your galleries aren't touched.

## Problems and ideas

Open an [issue](https://github.com/PandEHdev/PandEH/issues). For a bug, **Copy a problem report** (click the status bar) gathers what helps, with titles, links and folder names anonymized. Issues are public, so please don't put real gallery data, sign-ins or keys in them. Security problems: see [SECURITY.md](SECURITY.md).

## Keyboard

Everything has a key. **F1** opens Help on what is on screen; **Shift+F1** lists every shortcut and rebinds any of them. Defaults follow IrfanView where it has an equivalent.

| Where | Keys |
| --- | --- |
| Library | V next view · Arrows, Home/End, PgUp/PgDn move · Enter opens · Shift+arrows, Space, Ctrl+A select · Ctrl+F or `/` search · I details · F2 edit title · Ctrl+T add tag · Ctrl+Shift+T tag manager |
| Reader | Right/Space/PgDn next · Left/Backspace/PgUp previous · Up/Down scroll · Home/End · Ctrl+Right/Left next/previous gallery · Enter fullscreen · Esc back · +/- zoom · F/W/H fit screen/width/height · Ctrl+H original size · P/D/C single/double/continuous · R right-to-left · T page strip · G go to page · Shift+A slideshow |
| Both | F1 help · Shift+F1 shortcuts · N full names · S favorite · 0–5 rating · Ctrl+M random gallery · Ctrl+Shift+M shuffle mode · Delete mark for deletion · F9 tools · Ctrl+B blur thumbnails · F12 hide the window |

## Search

| Type | Finds |
| --- | --- |
| `artist:name`, `female:glasses`, `language:english` | galleries with that tag; short forms like `a:` and `f:` work as on E-Hentai |
| `tag:name` | that tag in any namespace |
| `-tag` or `-artist:name` | leaves them out |
| `"two words"`, `name*` | an exact value with spaces; a prefix |
| `pages:>50`, `rating:>=4` | by page count or rating |
| `fav:yes`, `status:unread` / `reading` / `finished` | favorites and reading state |
| `collection:name`, `folder:path` | one collection, or one folder of the library |
| `category:manga`, `category:uncategorized` | by E-Hentai category, or galleries without one |
| `has:link`, `lookup:review` / `waiting` / `matched` / `nomatch` / `failed` | linked to a source page, or by lookup state |
| anything else | words in the title |

## Image formats

JPEG, PNG, GIF, WebP, BMP, TIFF, TGA, ICO, JPEG XL and PSD are decoded by PandEH itself. Files are recognized by their contents, so a PNG named `.jpg` still opens.

AVIF and HEIC are decoded by Windows once Microsoft's free extensions are installed from the Microsoft Store: *HEIF Image Extensions*, plus *AV1 Video Extension* for AVIF or *HEVC Video Extensions* for HEIC. Without them, those pages say what to install.

## Development

`BUILDING.md` says what to install and how to build it. `AGENTS.md` has the project's rules and checks, for contributors and their coding assistants. To report a security problem, see `SECURITY.md`.

| Crate | What it is |
| --- | --- |
| `crates/core` | Index database, scanner, decoding, caches, search, tools. No UI dependency. |
| `crates/app` | The egui application. |
| `crates/lookup` | Online lookup, the download manager and the companion's local server. |
| `crates/cli` | `peh`: synthetic library generator, showcase library for screenshots, scanner and benchmark. |
| `companion` | The browser userscript, built into the app. |

```
cargo test
target\release\peh gen --out bench-data\lib25k -n 25000 -m 20                  # synthetic library
target\release\peh bench --data bench-data\lib25k --db bench-data\bench.db     # index, scan and search targets
target\release\pandeh --data-dir <dir> --no-scan --bench-grid 30
target\release\pandeh --data-dir <dir> --no-scan --bench-reader 25
```

`scripts\screenshots.ps1` takes the screenshots for a release (`dist\screenshots`) from `peh showcase`: a made-up library of generated landscapes with safe-for-work tags, built under `C:\Users\Public` so no shown path names anyone. The README's pictures in `docs/screenshots` are a selection of them.

`--bench-reader` also checks a file-access log: switching galleries must open only the pages of the gallery being read. `PANDEH_SIM_LATENCY_MS=15` adds a delay to every page read to imitate a slow share. `PANDEH_SAMPLES=<folder>` with `cargo test -p pandeh-core --test samples -- --ignored` decodes a folder of real image files.

The icon is drawn in `crates/app/assets/icon.svg`. `icon.ico` and `icon-256.png` beside it are rendered from it, and the build puts the icon into the executable.

## Not affiliated

PandEH is an independent project. It isn't made, endorsed or supported by E-Hentai, ExHentai, panda.chaika.moe, Koakuma, HentaiNexus or anyone else it can work with. It contains no galleries and offers none: it manages files you already have, and what you download, and from where, is up to you. It is meant for adults; much of what those sites hold is for adults only.

## License and credits

MIT; see [LICENSE](LICENSE). What changed in each version: [CHANGELOG.md](CHANGELOG.md).

PandEH is built with the work of many others. Among them:

- [egui](https://github.com/emilk/egui) by Emil Ernerfeldt and contributors, the whole interface, drawn through [wgpu](https://github.com/gfx-rs/wgpu)
- [SQLite](https://sqlite.org), through [rusqlite](https://github.com/rusqlite/rusqlite), the library's index
- [image](https://github.com/image-rs/image), [zune-jpeg](https://github.com/etemesi254/zune-image), [libwebp](https://developers.google.com/speed/webp), [jxl-oxide](https://github.com/tirr-c/jxl-oxide), [psd](https://github.com/chinedufn/psd) and [fast_image_resize](https://github.com/Cykooz/fast_image_resize), the pictures
- [ureq](https://github.com/algesten/ureq) and [rustls](https://github.com/rustls/rustls), the online lookup; [zip](https://github.com/zip-rs/zip2), the archives; [BLAKE3](https://github.com/BLAKE3-team/BLAKE3), knowing a gallery by its contents
- the fonts Ubuntu Light, [Hack](https://github.com/source-foundry/Hack), Noto Emoji and [emoji-icon-font](https://github.com/jslegers/emoji-icon-font)

Every library built in, with its copyright notices and license: [THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt), also in Help → About.

The optional upscalers are separate programs, downloaded from their own releases only when you ask for one: [waifu2x-ncnn-vulkan](https://github.com/nihui/waifu2x-ncnn-vulkan) and [realcugan-ncnn-vulkan](https://github.com/nihui/realcugan-ncnn-vulkan) by nihui, and [Real-ESRGAN](https://github.com/xinntao/Real-ESRGAN) by Xintao Wang. Videos open in your own player; none is included.

Written with [Claude Code](https://claude.com/claude-code) by Anthropic.
