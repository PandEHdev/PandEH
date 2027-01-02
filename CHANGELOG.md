# Changelog

Versions are `MAJOR.MINOR.PATCH`: a minor version for new features, a patch version for
fixes alone.

## 1.4.0

Not released yet.

- **Gallery groups**: several copies of one gallery, such as translations, the work of different translators or an
  uncensored edition, show as one in the library, with an **N copies** marker. The copy ranked first opens, next
  and previous gallery pass the group once, and Details lists the other copies with **Read**. Grouped copies are no
  longer duplicates, and nothing is moved or deleted.
  - **Which copy opens** is a ranked list in Settings → Library (languages, translators, editions, most pages), and
    any group can have an order of its own.
  - **Dupe Checker → Gallery groups** suggests galleries to group. Or select them in the library and press Ctrl+G, or
    use **Group these** (G) in Duplicate galleries.
- **Remember your place** (Settings → General → When PandEH starts, off by default): PandEH reopens as it last
  closed, with its view, the library's search, filters and position, and the gallery you were reading at its
  page; or only the library's position and filters.
- **Side panels no longer stretch to fit a long line**: a failed lookup's message wraps, and so do the long
  values, links and buttons in the details of Lookup, Downloads, Other edition, AI check and the library. Long
  names of collections and saved searches are cut to the sidebar, whole on hover.
- **Dupe Checker**: moving with ↑ ↓ after a click left the clicked row lit too, as if both were picked, in
  Duplicate galleries, Newer versions and Doubled pages. The pick moves along now, and no list lights the row
  the mouse was left on while the keys are used.
- **Picked rows are the same blue in every list**, and in the library; gray is only for the mouse.
- **Newer versions picks copies as Duplicate galleries does**: each copy on a row has a number and **Keep this
  one**, in the list and in Compare side by side, and the number keys keep that copy. The newest is listed first,
  so **1** still uses the newer one; the others keep an older copy instead.
- **Ctrl with a number hides that copy**, where the number alone keeps it: Duplicate galleries, Newer versions,
  Compare side by side and AI check's duplicate groups. Ctrl+Z brings it back.
- Newer versions: "the site has earlier versions of the newest" now says **probably an earlier version from the
  site**, which is what it meant.
- **Lookup: a result tagged "already uploaded" counts for less** (10%), so the other upload wins when both fit. It
  isn't left out: with the same title and page count, and nothing better, a reupload is still matched.
- **PandEH holds less memory when idle**: pages you have read are let go a few minutes after the reader closes, or
  soon after the window is minimized (up to 670 MB; **Free memory when not reading** in Settings → Data, on by
  default, which also shows what is in use). Graphics memory is reserved in smaller pieces, thumbnails are counted at
  what they really take there, and the covers shown in Lookup have a limit.
- American spelling throughout: color, gray, canceled and so on. The browser script follows (1.71).

## 1.3.0 — Undo key, search in Settings and faster decisions

- **Ctrl+Z takes back the last change you made**, in every view and in the reader: a copy kept, Not duplicates,
  a gallery hidden, a rating, a tag and so on (Tools → Undo has them all). In the Dupe Checker the group comes back
  and is picked again. It asks first about a change from before PandEH was started, and about one that moves files.
- **Numbers decide**, in the number row or on the number pad: in Lookup's To review, 1–9 accepts that
  candidate (they only showed it before; ← → do that now), and in Duplicate galleries each copy has a
  number that keeps it. **Q** is none of these: skipped, or not duplicates. The same goes for Compare
  side by side, Newer versions (1 uses the newer one) and AI check.
- **A search box in Settings and in Tools**: finds a setting, tool or keyboard shortcut in either by its
  name or by other words for it, and opens its page at the place.
- **Find duplicates is much faster after the first time**: it remembers which look-alike pairs it has
  compared, and reads only new or changed ones. The list also updates by itself after a link is changed.
- **Duplicate galleries say when a copy is tagged "already uploaded" on E-Hentai**, in the list,
  side by side and in the details panel, and rank the group higher for it. A new rule in **Which copy
  to keep** (Settings → Dupe Checker, off by default) keeps the copy without the tag. The titles of a
  group line up now, too.
- **What PandEH does by itself is one state in the status bar**: **Background** beside the lookup's sites
  is running, paused, stopped or idle, and says on hover what that is (rescans, covers, newer versions,
  uploader comments and the like) and how much is left. The message on the left is now only for what
  you started, how it ended, and faults. It can be cleared with the ✖ before it, or by opening the
  activity log, where it stays.
- **Automatic backups can go in a folder you choose** (Settings → Tools, or Tools → Backup & export),
  on another drive say. While it can't be reached they are saved in the data folder, and the status
  bar says so; a backup that failed used to go unsaid.
- **Lookup settings are a sidebar in the Lookup view**, as Download settings are on the Downloads page:
  a button beside Back to library shows and hides them (or the Sidebar key), and their parts fold
  away. Hidden to start with. They are still in Settings and in Tools as well.
- **Reaching the share of the image limit set in PandEH is a pause, not a failure**: the download says
  **Paused: image limit** and goes on by itself when there is room again, looking once an hour. Those
  that had failed that way go on when PandEH starts.
- **What E-Hentai says it doesn't have is looked for on ExHentai too**, with ExHentai's sign-in: newer
  versions downloaded by themselves, and downloads image by image, no longer give up there.
- **A finished download no longer has the whole library looked through**: only what was saved is read,
  and the folder watcher doesn't start a second scan for it. The Rescan button, the start of PandEH,
  the rescan in the background and changes made outside PandEH look through everything as before.
- **Problem reports are anonymized instead of blanked out.** A gallery of yours goes by its number in
  PandEH (`[gallery #1234]`), and anything else by a label that stays the same through the report
  (`[text 3]`, `[path 4]`), so it shows which lines are about the same thing. At the end is what
  those names are like: roughly how long, which scripts, and any unusual character. The words of a
  title are never in it. A crash says which gallery it was working on, by its number, and
  **`id:1234`** in the search box finds a gallery by it.
- **On-screen info as a text line has a dark strip behind it**, so it can be read on any page. How
  solid it is can be set (Settings → Reader); 0% is the outlined text alone, as before.
- **A link to Violentmonkey** under Install Userscript, in Settings and the setup wizard, for those
  without a userscript manager yet. Any other with the usual `GM_` functions does as well. The
  companion has PandEH's icon in the manager's list (script 1.70).
- With an empty queue, **Start** in the Lookup view goes on with background reading that **Pause** stopped.

Fixed:

- **Downloads image by image stopped too early.** The count of your image limit never went down
  for pictures downloaded since E-Hentai's My Home was read, which was once a day. My Home is now read
  when one starts, every half hour and before stopping, so the figure is your account's own.
- **Galleries waiting on E-Hentai could wait forever** while ExHentai read uploader comments in the
  background, or the other way round. That also held up the check for newer versions, which waits
  for an empty queue.
- **A wrong link taken off left the wrong gallery's tags behind**. They go with it now (yours stay),
  and with another link to the same site left, that one's tags are read again in their place.
- After **Mark for deletion** in Compare side by side, its other buttons and keys could act on the
  next group or pair instead of the one shown.
- Closing Compare side by side left the list scrolled as far as the pages had been, not at the group
  compared. The next comparison also starts at its first page now.
- With the reader in a window of its own, the open gallery slid out of sight in the library when
  downloads came in above it.
- Undoing **Not duplicates** brings the group back at once, not at the next search.
- Uploader comments weren't found for galleries linked on e-hentai.org that only ExHentai still
  shows ("HTTP 404" in the log). With ExHentai on they are now read there, and those missed are looked
  for once more. A gallery that is gone from both is said by name, and no longer as a warning.
- A gallery whose uploader comment was being read when the connection dropped was passed over for good.
- ★, ☆ and some other symbols were drawn as an empty box, in the Dupe Checker and in titles.

## 1.2.0 — Notifications, sidebars and Koakuma

- **Notifications can be chosen** (Settings → General): downloads you added, newer versions downloaded
  by themselves (off to start with), the online lookup, and bans; and whether they make a sound.
  Downloads that end one after another are said once, with how many finished and failed, when
  none has ended for 2 minutes (or as long as you set).
- **Several downloads at once**: Ctrl or Shift picks more than one on the Downloads page, and Retry,
  Pause, Resume, Remove from Downloads and Stop and delete act on all of them. Stop and delete
  asks first, for a single one too, when something was already downloaded.
- **Export library also carries your tag highlights and the choices for downloading newer
  versions by itself**, so another computer set up from it has them. Whether that is on doesn't
  come along, as it can spend GP. Import library adds the highlights a tagset here lacks.
- **AI check can be turned off, and is off unless you have set it up** (Settings → Tools → Enable AI
  check). It is experimental; while it is off it isn't on the top bar. If you already chose a
  model for it, nothing changes until you turn it off, and its suggestions and settings are kept.
- **Download settings and AI check settings are a sidebar now**, on the left as the library's is,
  shown and hidden with a button beside Back to library (or the Sidebar key). The settings no
  longer squeeze the details of the picked download, long lines aren't cut off, and their
  parts fold away. Hidden to start with on the Downloads page.
- **Newer versions on Koakuma**: Download the newest version works for Koakuma's galleries too, and
  the companion starts the download there by itself. Pages your copy already has aren't
  downloaded again, and once it's in the library the new copy replaces the old one, also when you
  click Download with PandEH on the newer version's page yourself. Update the companion for this
  (Settings → Browser companion).
- Sorting the library by title is a little faster.
- Fixed: the window stopped answering for about a second after every scan, so after each download
  too, in a library with many linked galleries.

## 1.1.2 — Image by image downloads

- Fixed: galleries downloaded image by image showed their pages in the wrong order when the
  site's file names don't sort that way. The files are numbered then, as in the site's own
  archives. Two pages with the same file name no longer make the download fail.
- Fixed: a picture linked in a gallery's comments was taken for one of its pages ("page 729
  shows no picture" in a gallery of 318).
- Image by image, a picture that doesn't come is asked for from another image server, and a
  failed download says that Retry carries on with the pages it has.
- Fixed: a download made image by image into a library folder started one scan after another
  while it ran, which made PandEH sluggish, and was listed as a gallery before it was finished.
- **Check page order** (Tools → Problems) finds the galleries downloaded image by image that show
  their pages in the wrong order, and **Fix page order** numbers their files. Nothing is
  downloaded again, and it can be undone.

## 1.1.0 — Updates, newer versions and sorting

- **Titles sort as on a shelf**: a title without a number comes before the same title with one,
  also when a translation follows it (`Title | Its translation`, then `Title Ch. 2-4`, then
  `Title Ch. 5-7`), and Ch. 2 comes before Ch. 10. Folder names sort the same way.
- **Newer versions shows every older copy of one gallery in a single row**, so Ch. 1-3, Ch. 1-5
  and Ch. 1-8 are all replaced by the newest one with one click, instead of one pair after
  another. Those the site has as versions of one gallery are listed first, with a button for
  all of them. A chapter range inside a longer one with the same title counts as an older
  version, no longer as a chapter in a bigger gallery.
- **Updates from inside PandEH**: Settings → General has **Look now**, and can look once a day
  (off unless you turn it on). A new version shows in the top bar with what's new, and is
  downloaded, checked and installed when you say so.
- **Download newer versions by itself (Experimental)**: Settings → Downloads, off by default. One
  after another, the galleries E-Hentai or ExHentai has a newer version of are downloaded and
  replace your copies. As archives, with the most GP for one gallery, and the most GP and GB
  for a day, set by you (or only free ones, for donators, with the free GB of a week counted),
  or image by image, which fetches only the pages your copy doesn't have. Or PandEH chooses for
  each gallery: image by image when only a few pages are new, else the archive.
- **Turn off updates**, in a gallery's right-click menu and the details panel: a newer version
  is no longer marked, downloaded by itself, or put in that copy's place. **How to update**
  beside it picks the archive or image by image for that gallery alone.
- **Download the newest version in the Dupe Checker**: a row of Newer versions whose copies are
  all older than the site's newest has a button for it, and what you download replaces them all.
- **Clearer names for where downloads go** (Settings → Downloads and the setup wizard):
  **Automatic** and **Set Alternate Folder**, with a warning when the folder is outside your
  library folders, as files there aren't scanned. Where downloads go is unchanged.
- **Big galleries image by image no longer stall**: carrying on with a gallery of hundreds of
  pages on a network share could take an hour before the next page was fetched, as the folder
  was listed again and again for every page already there. It is listed once now.
- **Original with PandEH** and **Resample with PandEH** (browser companion 1.68): buttons on
  E-Hentai's archive page. One click, or Tab and Enter for the original, asks for the archive
  and hands it to PandEH.
- Archive Download on ExHentai opens E-Hentai's archive page, which shows your GP and Credits
  (can be turned off in the script's options).
- **Download images with PandEH** on a newer version of a gallery you have takes the pages both
  versions share from your copy, and fetches only the rest.
- **After moving a library folder**, some things still went to its old place: Rename on disk
  (which said the gallery isn't there), renaming a finished download, the lookup's comparing
  of covers and pages by file, noticing a finished torrent, and reusing your copy's pages for
  a newer version downloaded image by image (which fetched every page).
- **Remove PandEH's data** also deletes the AI check's API key, which it left in Windows
  Credential Manager, and says that the sign-ins and the key are shared by every copy of
  PandEH on the same Windows account, portable ones too.
- **Every way of deleting files asks first**, in the same window that says where the files go:
  the delete queue (one gallery or all of it), a wrongly named file in Problems, and removing
  the copies from one gallery with doubled pages. Until now some did it on the first click.
- **The same thing is called the same everywhere**: Read, Show in the library, Open folder,
  Keep this one, Duplicate galleries and Doubled pages (in the right-click
  menu too, for Find Duplicate Galleries and Check Duplicate Images). Buttons show how many
  galleries they act on only when it is more than one, more of them say when Undo takes it
  back, and queueing the library's list for the lookup always asks.
- Deleting a collection or a tag has a Cancel beside it. A download's Cancel is now **Stop and
  delete**, as it always deleted what had been downloaded.
- **Packing galleries is ready for long runs**: it has a Stop button, waits for a network drive
  that goes away and carries on when it is back, keeps the computer from going to sleep, and
  each gallery opens from its new place as soon as it is done. Undo is there even if PandEH is
  closed or the power goes out in the middle. Pack the whole library leaves out galleries with
  videos, which play only from a folder.
- **A packed gallery keeps its date**: the archive gets its folder's date instead of today's,
  so the Dupe Checker shows the same one as before. Unpacking keeps it too, and gives the
  pages the dates noted in the archive.
- Packing could remove the new archive when the connection to a network drive was lost just as
  the original was moved to the holding area, which left the gallery only there. Now the new
  copy is removed only when the original is seen to be still in its place.
- **Remove from the list** says which list: **Remove from Downloads**, **Remove from Lookup** and
  **Take off the lookup queue**. On a finished download it is now beside the buttons for its
  file, and a **Status** line in its details says what became of the copy a newer version
  replaced.

## 1.0.0 — First public release

- **Library**: folders of images and .zip/.cbz archives, from any number of library folders,
  as a cover grid or four list views. Built for tens of thousands of galleries, also on a
  network share. Galleries are known by their contents, so moving or renaming one keeps its
  tags, rating and progress.
- **Reader**: single page, double page and continuous scroll, with pages read ahead, a page
  strip, a slideshow, animated images and optional AI upscaling through an external upscaler.
- **Tags and search**: E-Hentai style tags and your own, tag highlights, search with
  suggestions, saved searches, ratings, favorites, collections and comments.
- **Online lookup** (off until you turn it on): finds each gallery's page on E-Hentai,
  ExHentai, chaika, Koakuma or HentaiNexus and brings in its tags and title. What isn't
  certain waits for you to review.
- **AI check** (optional): a language model on your own computer suggests answers for the
  lookup's review list.
- **Browser companion**: a userscript that links and tags galleries from their pages, shows
  which ones you already have, and hands archive downloads to PandEH.
- **Dupe Checker**: duplicate galleries, newer versions and doubled pages, compared side by
  side. Galleries can be hidden instead of deleted, and nothing is deleted on its own.
- **Tools**: a delete queue, undo, renaming on disk, packing to .cbz, repairs for damaged
  images, statistics, backups, and export and import of the whole library.
