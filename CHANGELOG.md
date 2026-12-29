# Changelog

Versions are `MAJOR.MINOR.PATCH`: a minor version for new features, a patch version for
fixes alone.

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
