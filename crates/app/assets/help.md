# Welcome {#welcome}

PandEH is an all-in-one manager for downloaded E-Hentai galleries kept on your own drives. It browses, reads, tags and organizes them, finds each one's source page to fill in its tags, takes archive downloads from the browser, and keeps them named and in order.

Everything it knows lives in a local index on this computer, so lists, searches and switching galleries never wait on your library folders, even on a network share.

## Using Help

- The **Contents** on the left lists every topic. The topic you're reading opens to show its sections; click one to jump to it.
- **Search** finds topics containing all the words you type.
- **Back** returns to the topic you came from.
- **F1** opens Help on the topic for what's on screen: the reader, the Lookup view, Downloads or the library.
- A small **?** next to a setting or a section opens its topic here.

See also: [Getting started](#getting-started) [Keyboard](#keyboard)

# Getting started {#getting-started}

## The setup wizard

The first time PandEH starts on a computer with nothing set up, the **Setup wizard** window walks through the main settings: library folders and where downloads go, the browser companion (which can also bring your E-Hentai and HentaiNexus sign-ins over), online lookup (sites and languages), sign-in, and the neural upscalers, then sums up. Every step has **Skip**, which leaves it as it was; **Skip setup** closes the wizard at any point, and the list on the left goes straight to any step. What a step sets is saved straight away, as in Settings. It's always in **Tools → Setup wizard**.

**Moving from another computer?** On the first step, **Choose the export file** takes a library export (Tools → Backup & export → **Export library** on the old computer) instead of the steps: its library folders that exist on this computer are added and scanned, its settings apply from the next start, and each gallery's tags, ratings, collections and progress come in as the scan finds it. Folders at another path here (another drive letter, say) are listed; add them in Library folders. Sign-ins aren't in the file: sign in again.

## Adding your galleries

Open **Settings → Library folders** and add the folder that holds your galleries. A gallery is any folder that directly holds images, or a single .zip or .cbz archive. Folders can be flat (every gallery side by side) or nested (artist folders holding galleries); both work without setup.

Add your unread folder too and tick **Inbox**: galleries in an inbox count as unread. When you move a gallery from the inbox to the library, PandEH recognizes it by its contents and keeps its tags, rating and progress.

When a whole folder moves (to a new drive or network share), click **Change location** beside it and pick where it is now. Its galleries keep their tags, ratings, collections and progress, as long as the folders inside are laid out as before. Removing the folder and adding the new one instead would forget all of that.

## The first scan

The first scan runs in the background, and galleries appear as they're found; you can start reading straight away. Scans only list folders and file sizes. They never open images, so even a large library is indexed quickly. Later scans skip folders that haven't changed.

New galleries are noticed while PandEH is open (what PandEH downloads itself is taken in on its own, without looking through the rest), and a background rescan (Settings → Library) catches what change notifications miss on network shares. **Rescan** in the top bar runs one now.

## A suggested order for new galleries

The top bar runs left to right in this order, so each step finds what the one before it filled in:

- **Downloads**, then **Rescan**: bring the new galleries in. Finished downloads land in the library; move what you've read out of the inbox with **Move finished to library** in the sidebar.
- **Lookup**: queue them and let the search run to the end, then go through the shelves in order: **Waiting**, **To review**, **Not found**, **Failed**. A match brings the site's tags and version information, so the next step has better titles and tags to go on.
- **Dupe Checker**, tab by tab: **Duplicate galleries** (the same gallery kept twice), **Newer versions** (with **Also match renamed files** on, for chapters inside compilations), then **Doubled pages**. Doubled pages comes last because removing copies changes page counts, which the version matching uses.
- **Tools → Delete queue**: everything above only marks galleries for deletion; go through the queue once, at the end.
- Then tag, rate and file into collections, on the copies you're keeping.

To pick up where you left off, search for what is still open: `internal:never_looked_up`, `internal:lookup_review`, `internal:dupe_checker`, `internal:marked_for_deletion`. Anything done by hand along the way can be taken back in **Tools → Undo**.

## When a share is offline

If a library folder can't be reached, the library still browses from the index and thumbnails. Those galleries show as offline, not missing, and open again when the share is back.

See also: [Library](#library) [Where your data lives](#data)

# Library {#library}

## Views

**V** cycles through the views: Thumbnail (a cover grid), Minimal, Minimal+, Compact and Extended (lists with more columns). **Tile size** in the sidebar sets the cover size. In the list views, the details panel shows the selected gallery's cover.

**N** switches full names on and off: the whole folder name, or only the parts chosen under Settings → Titles.

## Sorting and jumping

**Sort** in the sidebar orders by title, artist, circle, folder, date added, last read, pages, rating, size, or a random shuffle. Titles and folder names sort as on a shelf: numbers count as numbers (Ch. 2 before Ch. 10), punctuation doesn't count, and a title without a number comes before the same title with one, whatever follows it (`Title | Its translation`, then `Title Ch. 2-4`, then `Title Ch. 5-7`). Typing letters jumps to the next gallery starting with them in the current sort (brackets and symbols are skipped). If you'd rather keep letters for shortcuts, the Quick jump toggle in Keyboard shortcuts moves jumping to Alt+letter.


**Lists** elsewhere (Downloads, Lookup, the Dupe Checker's Doubled pages, AI check, the delete queue, Undo, Problems, the activity log, the tag manager and the rest) share their headings: click one to sort by it (again to turn it round), drag the edge between two to resize them, drag a heading itself to move its column, and right-click the headings to show or hide columns (**Columns as they were** puts them back). The widest column, usually the name, is always shown. Each list keeps its own. Duplicate galleries and Newer versions, with a cover and several lines to each group, have a **Sort** menu instead.
## Selecting

Click a gallery to select it. **Shift+click** or **Shift+arrows** select a range, **Ctrl+click** and **Space** add or drop one, **Ctrl+A** selects everything shown. With several selected, the right side becomes the bulk panel: tags, collections, read state and renaming for all of them at once. Right-click opens the gallery menu with the tools that act on the selection.

## The details panel

**I** shows or hides the details panel for the selected gallery: its cover, title, pages, rating, favorite (the heart), how many times it was read through, when it was added and last opened, tags, collections, source links and path. **Shift+I** (or **Sidebar** in the top bar) shows or hides the collections and saved searches on the left. In **Downloads**, **Lookup** and **AI check** the same key shows or hides that view's own settings there (**Download settings**, **Lookup settings**, **AI check settings**, beside **Back to library**).

- **F2**, or clicking the title in the details panel, edits the shown title. It changes only what PandEH displays; the folder keeps its name. The circle, artist, language and other parts chosen under View → Title stay around the title you type, and sorting by title follows it, so adding a chapter number puts the gallery in order. A title typed with its own brackets in front is shown just as typed. Renaming the folder itself is under [Renaming](#renaming). A title typed as a whole gallery name ("[Circle] Title [English]") is read as a name is, so it sorts by its title, not under "[". **Rename on disk** shows the title read from the new name, and on a gallery linked to a site keeps it: the site's title doesn't come back with the next lookup (the next rename by hand changes it again).
- **Source links** lists the gallery's pages on the sites. A link added by hand has its tags read from that site.
- The details panel sits on the right, or along the bottom when the window is taller than it is wide (a portrait monitor), with the cover on its right; drag its edge to make it smaller or bigger, and it scrolls when there is more than fits. The Lookup, Downloads and Dupe Checker views place their details panels the same way; along the bottom, a review's titles and covers sit beside its candidates.
- **Duplicates and versions** (a gallery with a **duplicate**, **newer copy**, **older copy**, **chapter** or **has chapter** marker): what the Dupe Checker found shows under its tags, so a pair seen side by side in the library is settled there. A duplicate group shows its copies' covers (this one outlined) and each copy's pages, size and date, with **Keep this one** beside each (what is yours on the others moves to it, and they go to the delete queue), **Compare side by side** and **Not duplicates**. A newer or older copy shows the other with **Use the newer one** (or **Mark as chapter**), **Compare side by side** and **Not versions**. Click another copy's title to select it. All of it is in Tools → Undo.
- **Copy path** and **Open folder** find the gallery on disk.
- Under the title: the gallery's own titles on its site, when they differ from what is shown, and its **Description**: the uploader's first comment on E-Hentai, or HentaiNexus's description, sent by the browser companion (Send to PandEH, Download, the archive downloader), or read when you compare pages with the site in the Lookup view. The lookup itself never opens gallery pages, so it does not bring descriptions. Links in a description open in the browser; after a link to an E-Hentai or ExHentai gallery you have, **[in library]** selects your copy (handy for chapter lists).
- **Refresh** reads the gallery's files again and redoes its thumbnails. A rescan normally notices changed files by itself; use it after editing a gallery outside PandEH if something still looks stale.
- **Delete**, at the very bottom of the panel (also at the bottom of the right-click menu, for the selection), removes the gallery from disk and from the library straight away, after a confirmation that says where it goes: the Recycle Bin, or on a network share as **Tools → Delete queue** says (permanently, or into the share's hidden trash folder). To collect galleries first and delete them together, mark them with the Delete key instead.

## Hiding galleries

For translations and other releases of one gallery, a [gallery group](#groups) shows them as one instead.

**Hide**, in the right-click menu (one gallery or the whole selection) or **Shift+H**, leaves galleries out of the library without touching their files: for two releases of the same gallery, say, when you want to see only the one you prefer and keep both. The same again (**Unhide**) brings them back, and so does **Tools → Undo**.

- **View → Show hidden galleries** shows them in their places, grayed out. `internal:hidden` in the search lists only them, whether that is on or not.
- Next and previous gallery, Random and Shuffle pass over them even while they are shown (not in a search for `internal:hidden`). Hiding the gallery you are reading leaves it open, and previous gallery still goes back to it. Playlists play all they hold.
- They leave the [Dupe Checker](#dupes) too, which has buttons to hide a copy instead of deleting it.
- Rating, tags, collections and links stay on them, the lookup still looks them up, and the browser companion still says you have them.
- This is not the **Hidden** of Tag highlights ([Tags](#tags)), which leaves out every gallery with a tag.

## Read and unread

A gallery is unread until opened, in progress while being read, and finished once read to the end. **Mark read** and **Mark unread** set it by hand. With an inbox folder or **Unread** chosen above the library, a list beside them tells **New galleries** from **Newer versions** of ones you had. Galleries in an inbox folder count as unread; Settings → Library can move finished ones out of the inbox for you.

See also: [Search](#search) [Tags](#tags) [Organizing](#organizing)

# Search {#search}

Type in the search box (**Ctrl+F** or **/**). Results update as you type. Terms are combined: every one must match.

## What you can type

- `artist:name`, `female:glasses`, `language:english`: galleries with that tag.
- Short forms as on E-Hentai: `a:` artist, `f:` female, `m:` male, `g:` group (circle), `p:` parody, `c:` character, `l:` language, `x:` mixed, `o:` other, `cos:` cosplayer, `loc:` location, `r:` reclass; and `cat:` for category. Suggestions follow the short form (`f:gla` offers `female:glasses`), and tags already in the box are not offered again.
- `tag:name`: that tag in any namespace, and tags with none (HentaiNexus tags often have none). When a name is under several namespaces, the suggestions list `tag:name  any namespace` first.
- `-tag` or `-artist:name`: leave them out.
- `"two words"`: a value with spaces. `name*`: anything starting with name.
- Regular expressions, between slashes, in any case: `/^the (red|blue) book/` on titles (the shown title or the folder name), `artist:/^akane( sora)?$/` or `f:/^big (breasts|ass)$/` on tag names in that namespace, `tag:/glass(es)?/` in any namespace. `-` in front leaves them out, as with anything else. A pattern may hold spaces; write a slash inside one as `\/`. Something between slashes that is not a valid pattern is searched as plain text. Wildcards (`name*`) work as before: patterns only apply between slashes.
- `pages:>50`, `pages:<=20`: by page count.
- `id:1234`: the gallery with that number in PandEH, also when it is hidden. The number is in the details panel, and an anonymized [problem report](#tools) names galleries by it.
- `size:>100` is your copy's size, `ssize:<50` the gallery's size on its site (known once its details have been read from E-Hentai), in MB as E-Hentai and Windows count them (1,024 × 1,024 bytes). Add a unit for KB or GB: `size:<500k`, `size:>1.5g` (`kb`, `mb`, `gb` and `kib`, `mib`, `gib` work too). The details panel shows the site's size after yours, in orange when yours is noticeably smaller.
- `rating:>=4.5`: your rating when you gave one, else the site's average (what the stars show). `urating:` is only yours, `srating:` only the site's (`srating:>4.7`). Values take decimals.
- `fav:yes`, `status:unread`, `status:reading`, `status:finished`.
- `collection:name`, `folder:path`: one collection, or one folder of the library.
- `comment:word` (or `comment:"several words"`): your comment on the gallery holds it, any case. `has:comment`: you left one. The comment box is in the details panel, under the collections; it saves when you click away, and Undo covers it.
- `category:manga`, `category:uncategorized`: by E-Hentai category, or galleries without one.
- `has:link`: linked to a source page. `source:exhentai`, `source:e-hentai`, `source:chaika`, `source:koakuma`, `source:hentainexus`: linked to a page on that site (`source:` with any other word matches that word anywhere in a link). `lookup:review`, `lookup:waiting`, `lookup:matched`, `lookup:nomatch`, `lookup:failed`: by lookup state.
- `internal:` tags are PandEH's own markers, such as `internal:auto_matched`, `internal:reviewed`, `internal:linked_by_hand` and `internal:image_download` (downloaded by PandEH image by image rather than as an archive). Type them with spaces in quotes, with underscores, or run together: `internal:"auto matched"`, `internal:auto_matched` and `internal:automatched` are the same, and `peh:` is short for `internal:`.
- Status markers, always up to date, and listed among a gallery's `internal:` tags in the details panel (hover one for more, such as the site):
  - `internal:never looked up`: no source link and never queued in the lookup. Search it to queue only new ground.
  - `internal:lookup waiting`, `internal:lookup review`, `internal:not found`, `internal:lookup failed`: where it is in the lookup.
  - `internal:grouped`: in a [gallery group](#groups).
  - `internal:dupe checker`: listed by the Dupe Checker, as a duplicate gallery or for doubled pages (hover it to see which).
  - `internal:marked for deletion`: in the delete queue.
  - `internal:hidden`: galleries you hid; searching for it shows them.
  - `internal:updates off`: galleries you turned updates off for (see Newer versions).
  - `internal:update by archive`, `internal:update by images`: galleries you picked a way for under How to update (see Newer versions).
  - `internal:updated copy`: a newer version of a gallery you had, rather than a new one: it took over from an older copy (also one deleted since, or a duplicate you didn't keep), or an older version of it is still here. `-internal:updated_copy` leaves them out.
  - `internal:smaller than on site`: under 90% of the linked gallery's size on its site (pages missing, or saved resized); hover it for both sizes. Only folders and PandEH's own image downloads are compared: an archive's size varies too much (resampled or original). Archive Download of a gallery marked so isn't held as "already in your library": the archive replaces it, taking over your rating, tags, collections and reading place, and the smaller copy goes to the delete queue. **Settings → Library → Ignore file sizes** turns all this off.
- `uploader:` is who uploaded the gallery on E-Hentai or Koakuma, from the lookup or the browser companion. The first uploader usually keeps a gallery up to date, so it helps tell versions apart.
- Anything else is matched against titles.

## Suggestions

While you type a tag, suggestions show with how many galleries carry each one.

- **↑ ↓** choose a suggestion.
- **Enter**, **→** (at the end of the text) or **Tab** accept it, and the box stays ready for more typing.
- **Esc** closes the list but stays in the box; Enter then searches your text as typed. A second Esc leaves the box.

## Saved searches

**Save** in the sidebar keeps the current search under a name, and it stays pinned there. Click it to run it again; the ✖ removes it.

See also: [Tags](#tags) [Random galleries](#random)

# Tags {#tags}

## Namespaces

Tags follow E-Hentai's namespaces: `artist:`, `group:` (circle), `parody:`, `character:`, `female:`, `male:`, `mixed:`, `other:`, `language:`, `category:` and the rest, plus plain tags of your own. Each tag remembers where it came from: the folder name, a sidecar file, a site, or you.

Two namespaces are PandEH's own. `event:` is the event a gallery came out at (C105, COMIC1☆24), read from the "(…)" a name starts with, or, for a linked gallery, the one its title on the site starts with (so it comes even when your file name never had it). E-Hentai keeps that in the title only. The tag stays when the name no longer has it, so you can take the event out of your file names (with a naming template without `{event}`, say) and still search `event:c105`.

`favcat:` mirrors your favorite category on E-Hentai and ExHentai for linked galleries: a gallery in your Downloaded favorites carries `favcat:downloaded`, so `favcat:downloaded` finds them all. (`favorite:` and `fav:` are the library's own heart, as before.) It comes from what PandEH sees: results pages the lookup reads (which name your categories once the sign-in has its settings key), and, with the browser companion, gallery pages you open, favorites pages, and the favorites popup when you add, move or remove a favorite there. A gallery downloaded later gets the category it was seen with. PandEH only reads your favorites; it never changes them.

Tags read from a site or a file are kept apart from tags you add yourself, so reading a gallery's tags again never undoes your edits. When a gallery is linked to several sites, its tags come from one of them: E-Hentai or ExHentai first, then panda.chaika.moe, Koakuma, then HentaiNexus. A tag without a namespace is not added when the gallery already has the same tag under one (`glasses` beside `female:glasses`).

## Adding and removing

- In the details panel, type in the tag box and press Enter. Suggestions work as in [Search](#search).
- **Ctrl+T** adds a tag to the current gallery, in the library or the reader.
- To correct a wrong link, add the right one and remove the wrong one (✖ beside it) in the details panel, in either order. What came from the wrong gallery goes with its link: its tags, titles and uploader comment. If another link to the same site is left, its tags are read again and take their place; that needs the online lookup on, and until then the old ones stay. Your own tags, rating and title stay.
- To remove tags, click **Edit** beside **Tags** in the details panel: each tag gets a ✕ to click. **Remove site tags** clears what came from the gallery's sites (yours stay, and reading its metadata again brings them back); **Remove all tags** clears every tag, yours too. Both ask for a second click; PandEH's own `internal:` markers are never removed. Right-clicking a tag also offers Search, Copy and Remove.
- With several galleries selected, the bulk panel adds or removes a tag on all of them.
- **Re-import from folder names** reads the folder names again, for galleries whose names were tidied by hand.

## The tag manager

**Ctrl+Shift+T** opens the tag manager: every tag by namespace, with how many galleries carry it. **Rename / merge** renames a tag; if a tag with the new name exists, the two are merged. **Remove** takes a tag off every gallery.

## Tag highlights

**Tag highlights** gives tags colors, weights and hiding, as on E-Hentai's My Tags.

- **Weight** from -99 to 100: heavier tags are listed first; negative ones go after tags with no weight. 100 is one above what E-Hentai allows: categories have it, so a gallery's category is its first tag whatever an imported tagset weighs. They do even with no tagset listing them, in their usual colors, whichever tagsets are on; a new tagset starts with them in it, so you can recolor them there or change their numbers.
- **Hidden** keeps galleries with that tag out of the library.
- An entry without a namespace covers that name in every namespace. Hover it to see which tags it covers now.
- Your E-Hentai My Tags can be imported, from the site or from a saved copy of the page. A tagset imported again mirrors the site, but keeps the categories it has, as you set them.

- **From the browser**: with the companion, your My Tags page on E-Hentai or ExHentai has **Export to PandEH** (the tagset shown, as saved on the site) and, with several tagsets, **Export all**. PandEH comes forward with Tag highlights open and asks before importing; no sign-in in PandEH is needed.

## Categories

Galleries are colored by their E-Hentai category (Doujinshi, Manga, Artist CG and so on), and `category:uncategorized` finds those without one. Galleries from Koakuma and HentaiNexus whose page gives no category are filed as Manga, since both publish commercial works.

See also: [Search](#search) [Online lookup](#lookup)

# Organizing {#organizing}

## Favorites and ratings

**S** toggles favorite, and **1–5** rate the current gallery (**0** clears the rating), in the library and the reader. Favorites show a heart on their tile; ratings show as stars and can be clicked in the list views and the details panel, in half stars (click a star's left half for the half).

Colors follow E-Hentai: your rating is red up to 2 stars, green from 2.5 to 4 and blue from 4.5; a gallery you haven't rated shows the site's average instead, in yellow. It comes with whatever the lookup reads from E-Hentai or ExHentai anyway, and from the browser companion when you open a gallery page; nothing is requested for ratings alone, so it is as of the last time the gallery's details were read (the details panel shows it as a number, with the date on hover). The companion also brings your own rating on the site into a gallery you haven't rated here; one you gave here is never replaced.

## Collections

Collections are named groups of galleries in your own order, for reading lists or anything else. **Add to collection** in the details or bulk panel puts galleries in one; the Collections list in the sidebar shows them. Deleting a collection never deletes its galleries.

## Moving finished galleries

With **Settings → Library → Move a gallery from the inbox to the library when it is finished** on, a gallery you read to the end moves from the inbox folder to the library folder when you close it. Its rating, tags and history go with it. To move everything already finished at once, choose the inbox folder in the library's folder list: **Move finished to library** shows beside it. Off, PandEH never moves your files.

If the library already has something under the same name, the gallery stays in the inbox, with one exception: when that copy is known to be an older version of the same gallery (both linked, to versions of one gallery on the site), the older copy is renamed aside ("Name (older version)") and put in the delete queue, and the new one takes its name. Nothing is deleted until you go through the queue, and **Tools → Undo** puts both back.

See also: [Library](#library) [Random galleries](#random)

# Random galleries {#random}

**Random** in the top bar (**Ctrl+M**) opens a random gallery from what the current search and filters show.

**Shuffle** beside it (**Ctrl+Shift+M**) turns on shuffle mode: next gallery keeps drawing random ones without repeats until every gallery in the set has had its turn. It works with any search, or the whole library.

Both follow these, in **Settings → Library → Random and Shuffle**:

- **Unread only** picks only galleries you haven't opened.
- **Favor higher ratings** makes better-rated galleries likelier.
- **Skip anything opened in the last** N **days** (0 is off).

Galleries marked for deletion are passed over, unless **Settings → Reader → Skip galleries marked for deletion** is off. Hidden galleries always are.

See also: [Search](#search)

# Reader {#reader}

## Its own window

**Decode large pages at screen size** (Settings → Reader, off by default) decodes big JPEG and WebP pages at about the size they are shown instead of whole, so they open faster: about a third less time for very large pages. Zooming in reads the whole page again. Off, every page is decoded in full, as before.

**Own window** in the reader's menu bar (or **Settings → Reader → Read in a window of its own**) opens galleries in a separate window, to put on another monitor while the library stays in the main one. Keys act on the window that has the focus: the reader's in its window, the library's in the main one. Galleries that come in while you read (downloads, say) don't push the open one out of sight in the library: the list scrolls with it, unless you had scrolled away from it. Closing the reader window closes the gallery; where it was, and its size, are remembered for next time. Click **Own window** again to read in the main window.

## Animated pages

On an animated GIF or WebP, a bar below the menu bar plays and pauses it (**K**), steps a frame back or on (**,** and **.**, which pause it), seeks with the frame slider, and sets the speed (0.1× to 4×; **1×** returns to the file's own). It shows the frame's delay and how long one loop takes.

**Browser timing** or **As written**: GIF frame delays under 20 ms (0 or 10 ms are common) are shown for 100 ms by web browsers, which is why one GIF runs at different speeds in different programs. Browser timing does the same; As written shows every frame for the delay in the file, the speed it was made at. The bar says what the file wrote when the two differ.

## Turning pages

- **Right** or **Space** turn forward; **Left** or **Backspace** turn back. **Home** and **End** go to the first and last page.
- **PgDn** and **PgUp** skip ahead or back 10 pages (the number is in Settings → Reader).
- **Shift+PgDn** jumps halfway through the gallery and **Shift+PgUp** a third of the way, wrapping round: for galleries that hold the same pages in two or three versions (English, Japanese, textless), pressing it again moves on to the next version of the same page.
- **Ctrl+Right** and **Ctrl+Left** go to the next or previous gallery in the library's current list.
- Left click on the page turns back and right click turns forward; the mouse wheel turns pages too. (Settings → Reader can switch to clicking the left or right third of the page instead, with right click going back to the library.)
- **G** goes to a page by number. The progress bar along the bottom can be clicked or dragged.
- **]** goes to the start of the next chapter, and **[** back to the start of this one (pressed again, the one before), in a gallery with chapters: Koakuma marks chapters in some galleries, and a gallery linked to it gets them from there (see Online lookup). The chapter you're reading is named in the status bar; click it, or open **Go**, for the list to jump to.
- **Esc** goes back to the library. **Enter** toggles fullscreen.

The reader opens a gallery where you left off. The next few pages are read and decoded ahead, so turning to them is instant even from a slow share.

## Layout and fit

- **P**, **D** and **C**: single page, double page and continuous scroll. **R** switches double pages to right-to-left.
- **F**, **W** and **H**: fit to screen, width or height. **Ctrl+H**: original size. **+** and **-** zoom; drag to pan.
- **T** shows the page strip; **A** shows every page as thumbnails, to pick one.
- **Shift+A** starts the slideshow; its timing is in Settings → Reader.

The defaults for all of these are in Settings → Reader, along with the resampling filter used when pages are scaled.

## Upscaling

A neural upscaler enlarges small pages more cleanly than ordinary scaling. They're separate open-source programs: install one under Settings → Neural upscalers, then pick it in Settings → Reader or the reader's scaling menu. Upscaled pages are kept only as long as the setting there says.

It only runs on pages shown bigger than they are (over 100%); a page that fits at its own size or smaller is left alone, since there is nothing to gain. When a gallery opens, the whole gallery is upscaled in the background from the page you are on, a few pages per run of the program, and the page you turn to always goes first. **Noise reduction** sets how much JPEG noise waifu2x and Real-CUGAN smooth away; **Extra quality** is slightly cleaner and about eight times slower.

## Animations and videos

Animated GIF and WebP pages play in place. A video in a gallery counts as a page; **Enter** on it opens it in your default video player.

See also: [Keyboard](#keyboard) [Image formats](#formats)


## The page strip and fit width

- **T** shows the page thumbnail strip. In Settings → Reader it shows **Always** (below the page, which is fitted to the room left) or **When the pointer is near the bottom** (over the bottom of the page while the pointer is there, so the page has the whole window otherwise).
- **Fit width** keeps the bars and the strip in mind: a page that would fit the whole window at full width but would run under them is fitted into the room left instead, so nothing that is turned on hides part of it. Longer pages still run past the bottom, to scroll down.

## On-screen info and stopping at the end

- **On-screen info** (Settings → Reader): the page count (and chapter), file name, folder, title, or the page's size and zoom, in the top left or top right corner. As a **Box** (rounded, a line each, as a video player shows) or a **Text line** (one line on a dark strip, the folder and file as one path then [page/pages], as an image viewer shows; its color can be white, green or yellow). It can show only for a few seconds after each page turn and then fade, and in a window as well as in fullscreen; the text size is yours, and how solid the text and the box or strip behind it are (at 0% behind, the text stands alone, outlined). Off shows only the small page number at the bottom right in fullscreen.
- **Skip galleries marked for deletion** (Settings → Reader, on unless turned off): next and previous gallery, Random and Shuffle pass over those in the delete queue. They still show in the library and open from there; one you mark while reading it stays open, and previous gallery still goes back to it. Playlists play all they hold, and with `internal:marked_for_deletion` in the search box they are gone through as any others.
- **Stop at the start and end of a gallery** (Settings → Reader): on the last page, the next-page key (or a slideshow) stops and says so as part of the on-screen info (after the rest on the text line, a line of its own in the box; at the top when the info is off); on the first page, the previous-page key does the same. Let go of every key and press again to open the next (or previous) gallery, so holding a key down never runs into it.
# Renaming on disk {#renaming}

PandEH can rename a gallery's folder or archive on disk. Everything else follows: tags, progress, links and the download it came from. Nothing is rescanned. An archive keeps its extension.

## One gallery

**Rename on disk** in the details panel (or in Downloads, for a finished download) opens a box with the current name. **Use the title** fills in the title shown in the library. The title shown follows the new name, even for a gallery linked to a site (whose site title it otherwise keeps), unless you set the title by hand.

## Many galleries

Select galleries and choose **Rename on disk** in the bulk panel. **New names from:** picks where the names come from:

- **The title shown**: the site's title once linked, or the title you set.
- **A naming template**, filled from the names and tags.

**Preview** lists every old and new name before anything changes. Galleries already named so, names already taken, and two galleries that would get the same name are left alone, with the reason shown. **Undo** puts the last batch back.

## Naming templates

The template uses `{event}`, `{circle}`, `{artist}`, `{title}`, `{parody}`, `{language}`, `{extras}`, and `{original}` for the current name. The default follows E-Hentai's convention: `({event}) [{circle} ({artist})] {title} ({parody}) [{language}] {extras}`. Brackets left empty disappear.

Each part is taken from the name as already written (the shown title, then the folder name), and tags fill in what's missing, capitalized word by word. `parody:original`, and `translated` or `japanese` as a language, aren't written, since names don't usually carry them.

The same placeholders name downloads: see [Downloads](#downloads).

# Online lookup {#lookup}

The lookup finds each gallery on its source site by title and page count, then imports its tags, title and category. It's off until you enable it in **Tools → Online lookup**, and it's the only part of PandEH, besides downloads, that uses the network.

## Sites

**Lookup settings**, beside **Back to library** in the Lookup view, shows or hides the lookup's settings on the left; its parts fold away with a click on their heading. They are also in **Settings → Lookup**.

The lookup searches E-Hentai, ExHentai, panda.chaika.moe, HentaiNexus and Koakuma, in the order listed there: turn a site off with its checkbox, and move it with **⬆** and **⬇** to have it tried earlier or later. A gallery one site has no match for is tried on the next. Galleries already waiting follow a new order too (while the lookup runs, from its next start), except on a site that has already searched them; ones waiting on a site that's turned off move on to the sites that are on, and come back to it if none of them finds them. A signed-in ExHentai stands in for E-Hentai, since it shows all of E-Hentai's galleries and the ones E-Hentai hides.

A site that's switched off is not searched, but galleries linked to it still have their metadata read from it, at its own pace: a link you chose by hand, **Refresh linked**, and the update check.

## Queueing

Right-click galleries → **Online lookup**, or use the queue buttons in the Lookup view, to queue them. **Start** and **Pause** run the queue, and what the lookup reads in the background once the queue is empty. Galleries already linked to a source page are skipped.

## Pace and safety

Each site has its own pace (Settings → Lookup → Pace): one search every so many seconds, one metadata request every so many seconds, and a daily request limit that is off unless you tick it. These can be made slower but never faster than a built-in floor. Sister sites run by one operator share one pace and one allowance.

E-Hentai and ExHentai start at one search every 20 seconds, with no daily limit; PandaChaika and HentaiNexus keep theirs on. From four fifths of a site's daily limit, the lookup view says how many requests are left today, and the activity panel shows that site as nearly at today's limit. The browser companion's requests to panda.chaika.moe's API (for its listings' marks) count toward chaika's day, and it stops making them once the limit is reached.

- On a "too many requests" or server-busy reply, the queue waits, doubling the wait each time.
- On a ban or limit notice, or several pages in a row it doesn't recognize, that site stops completely until you resume it. The message says when it stopped, how many requests it had made since its last long break (half an hour or more without one), and when a ban ends; the site runs at half speed for a day after. A notification says when the ban is over. With **Resume by itself when a ban ends** (off unless you turn it on), the lookup also carries on then.
- Nothing is marked as not found unless the site really answered with no match.
- When a site stops, or the queue is finished, PandEH can tell you while it is not in front: see [Notifications](#settings).

## Matching

Both titles are tidied before comparing: punctuation and replaced characters are ignored, and a shortened name still matches the start of the full one. The page count is the strongest check. A match that's sure enough is accepted; anything less waits in **To review**.

Searching: first by the circle, artist and title words together; if the site has no hits, by the first few title words alone; and if still none, by the three longest title words (of the English half, when the name has a romaji and an English half), since a word spelled another way than the site has it is most often a short one. Galleries not found before this last step existed can be searched again with **Try the improved matching** on the **Not found** shelf.

- **Languages**: for galleries whose name gives no language, which languages results are accepted in. A name with [English], [Eng], [CN] and the like only matches that language.
- **Search in**: the whole site, or your favorites first or only (signed in). Results anywhere are marked **in your favorites** (and count as such) from the site's own marks, which it shows only with your sign-in's **settings key** (sk): PandEH fetches it from the site's settings page when the sign-in has none (it changes nothing in your settings), or paste it from the browser into the sign-in. Galleries seen on favorites pages (the note pass, or pages you open in the browser with the companion) count as favorites too.
- **Check linked galleries for newer versions in the background** reads up to 25 linked galleries every half hour while the lookup is idle, to find newer versions and new tags.
- **Read uploader comments in the background** (off unless chosen): when nothing else is going on (the lookup's queue empty, no downloads running), the page of each linked E-Hentai or ExHentai gallery without a description is read for the uploader's comment, one at a time at the lookup's search pace. Each gallery is looked at once. Anything you queue goes first, pausing the lookup stops it until you start it again, and it stops for the day at half the daily request limit so a lookup started later still has its allowance. With ExHentai on, one that E-Hentai no longer shows is read there; one gone from both can't be (the log names it).
- **Read favorite notes in the background** (off unless chosen; signed in to E-Hentai or ExHentai): the same way and at the same pace, after the uploader comments, your favorites list is read a page at a time (about 50 galleries each, with their notes; only read, nothing changes on the site). A note becomes your comment on that gallery here when it has none yet; yours are never replaced. A note for a gallery not downloaded yet waits for it. Once the list has been read to its end it is read again a week later, for notes added since. Notes you change come in at once through the browser companion when you press Apply Changes.
- **What a Koakuma match brings**: all the gallery's tags, its Japanese title and size, and, when Koakuma imported it from E-Hentai, the link to that gallery, whose metadata is then read too and comes first. PandEH asks Koakuma once a day when your API key expires, shows the date under Sign-in, and tells you from a week before.
- **Read Koakuma's chapters in the background** (on unless switched off; Koakuma on and its API key added): the same way, after those, Koakuma is asked for the chapters of each gallery linked to it, one request each at its pace. A gallery with none is asked again after 60 days, as chapters are added to galleries over time. A gallery matched or refreshed on Koakuma on its own gets its chapters with its metadata; several are read together (up to 48 a request), and their chapters follow here. Chapter page numbers are Koakuma's: a copy here with a page more or less than Koakuma's (a cover or credits page) has its chapters that far off.

## What is compared

Each result gets a confidence from these, and the most confident is the match:

- **Title likeness**: how close the site's title is to your folder name, after tidying. The site's Japanese title is compared too, and the closer of the two counts.
- **Page count**: the same as yours costs nothing. More pages on the site costs 20%: most likely a newer version of the gallery, so even an exact title goes to review rather than being accepted. Fewer pages halves the confidence.
- **Language**: when your folder name gives a language, a result in another language costs 60%, and a result naming no language (usually the Japanese original) costs 20% when yours is a translation. Results in a language your name doesn't give, and outside **Languages**, are left out entirely.
- **Edition**: a decensored, uncensored or colorized edition is a separate release from the original and from each other, so a result whose edition differs from your folder name's costs 50% either way round (an original folder name and a `[Decensored]` result, or a `[Colorized]` folder name and the original). Even an exact title then waits in **To review**, and the right edition, when listed, comes first. Editions are read from the names (`[Decensored]`, `(Colorized)`, `[Uncensored]`, 無修正 and the like) and from the site's tags for decensored and colorized; not uncensored, which the sites put on any gallery without censoring, originals included. "Full color" isn't an edition, since many works are released in color.
- **Circle and artist**: when both names give them in Latin letters and none agree, 30%. Spaces and punctuation don't count ("Maxwell Quinn" is "maxwellquinn"); names in other scripts aren't compared, since the sites romanize them.
- **Your favorites** (signed in): a result in your favorites, with the same page count and a title at least 60% alike, closes half the gap to certain (75% becomes 87.5%).
- **Your cover image**: when the title search is unsure or finds nothing, the site is asked once more by your cover's file fingerprint. A result found that way, with the same page count and a title at least 60% alike, closes 35% of the gap to certain. A cover is weight, not proof: covers change between uploads, and versions and translations can share one.
- **Artist or circle search** (Experimental, off unless turned on in Settings → Lookup): when nothing else found a gallery, the artist its name gives (or the circle) is searched alone, quoted, so a tag of either kind matches. That maker's newest galleries with a title at least 30% alike, or exactly your page count, go to review, where the entry says **Found by the artist or circle search**. Lookup → Statistics counts what it found apart.
- **Already uploaded**: a result with E-Hentai's tag `other:already uploaded` costs 10%, as the site already had that gallery when it was uploaded. Of two results that fit alike the other upload is the match, but a reupload isn't left out, since your copy may be one: with the same title and page count, and nothing better, it's still accepted. Its line in **To review** says **already uploaded**. **Re-check** there weighs what already waits this way too.
- **Older versions**: a result with more pages and the right title has its older versions read, one request each (up to 100), for the one with your page count; that one is linked as your copy, with a mark that a newer version exists. The same happens when you accept a result with more pages than your copy in Review (or accept an AI check suggestion of one), on E-Hentai, ExHentai and Koakuma: the version with your pages is linked, or the one you picked when no version has them. **Re-check** in Review sends reviews that stopped at the old limit of 10 back to read further.
- **Pages missing here**: a gap in a gallery's file numbering (05, 06, 08) is a page lost or deleted since it was downloaded. Review shows which, and the missing pages count as there when page counts are compared, so a copy that lost a page is compared as the full gallery rather than taken for an older version. Pages missing before the first file or after the last can't be told this way; **Compare pages** with the site shows those.

A result is accepted on its own when its confidence reaches 85%; below that it waits in **To review**, where each candidate lists its page count, its size on the site when the site gave one (with ✔ when it is within half a percent of yours, likely the same files; the size is not used in matching), category, title likeness, and whether it is in your favorites or was found by your cover. Your copy's size is on the line above the covers. On E-Hentai the size is usually known for the first candidate only, whose details are read before review; HentaiNexus gives none.

## Sign-in

Some sites need a sign-in for some things: ExHentai for everything, E-Hentai for favorites, HentaiNexus for downloads. Sign-ins are the site's cookies, pasted under **Sign-in**; "Where do I find these?" explains how. For E-Hentai, ExHentai and HentaiNexus there's a quicker way: with the browser companion installed and signed in on the site (e-hentai.org for both of the first two), click **PandEH Script Settings** in the site's own top bar (or the userscript manager's menu → PandEH companion options) and **Send sign-in to PandEH** at the top of the options; the userscript manager's menu has Send sign-in to PandEH too. The script reads the site's sign-in cookies from the page and sends them to PandEH on this computer, which saves them as if pasted (from E-Hentai, for ExHentai too, fetching its own cookie). It's only ever sent on that click (a real one: a page's script pressing the button gets nothing). They're kept in Windows Credential Manager, never in the index, exports or logs, and are sent only to their own site.

## Carrying on after a restart

With **Settings → When PandEH starts → Carry on with the online lookup** on, a lookup still running when PandEH closed starts again once the startup scan is done. A lookup you paused, or a site stopped by a ban or a lost sign-in, stays stopped.

See also: [The Lookup view](#lookup-view) [Newer versions](#versions)

# The Lookup view {#lookup-view}

**Lookup** in the top bar shows the queue in place of the library, sorted onto shelves, with the selected gallery on the right. The **Searched** column says when each gallery was searched (on Waiting, **Queued**: when it was queued). Click a column heading to sort by it, and again to turn the order round; switching shelves goes back to the shelf's own order. The **Dupe Checker** column notes a gallery that is in the Dupe Checker (doubled pages, or a duplicate gallery once Find Duplicate Galleries has run); the details say so too, with **Show** to go there.

## The shelves

- Each shelf's list sorts by any column heading you click (again to turn it round); columns resize, move and hide as in every list (see [Sorting and jumping](#library)).
- **To review**: candidates the lookup wasn't sure enough about. Sorted by confidence, highest first.
- A gallery marked for deletion leaves every shelf and their counts, and is not searched; taken off the delete queue, it is back where it was.
- **Waiting**: queued and not searched yet, or found and waiting for its tags to be read.
- **Matched**: linked, with tags imported.
- **Not found**: the site was searched properly and had no match. **Search them all again** sends them back, worth it after matching improves. If you know where a gallery is, paste its link in the box on the right and press **Link**: it counts as matched, and its tags are read from that page. After PandEH's matching improves, **Try the improved matching** (on Not found and Failed) searches again just the galleries searched before the improvement.
- **Failed**: the lookup couldn't get a proper answer: a page it couldn't read, three network errors in a row, or a match whose details the site didn't return. The Note column says which. These are worth trying again later with **Search again**. Trouble across a whole site (rate limits, bans) stops the queue instead, so it never fills this list.
- **Statistics**: how often the matching gets it right, and what review makes of the rest, with a CSV export.
- **Other edition** (after Statistics, shown while there are any): linked galleries whose folder name and link name different editions, such as an original folder linked to a `[Decensored]` gallery, or a `[Colorized]` folder linked to the original. Each edition is a separate release, so these links are most likely wrong, made before the lookup told editions apart (see **Edition** above). Editions are read as the matching reads them: from the folder name, and from the linked gallery's titles and tags (uncensored from titles only; 無修正 next to Decensored is the Japanese title's word for that decensored edition, not a second one). Click **Edition** or **There** to sort by both editions, so each kind (original linked to decensored, say) is one run: click its first row and Shift-click its last to pick them all. The list shows each one's edition and the link's, how many other copies of the same work you have (**Copies**), and whether the lookup linked it on its own or someone did by hand. Click its title at the side, **Pages**, or double-click the row to look through its pages in the reader as thumbnails; closing the reader comes back to the list. Below it, **Other copies here** lists the other galleries of the same work (the same title and circle or artist once brackets are left aside, or linked to the same gallery): each one's edition (in red when it differs), pages and link, with a click for its pages. Often the right edition is there too, linked to the same gallery. **Search again** (or Enter) takes the link off and searches for the gallery again on that site, where the right edition now comes first; what it finds goes through To review as usual. A gallery with another link left keeps it and isn't searched. **Right as it is** keeps the link (when the folder name is what's wrong) and marks it `internal:edition_checked`, so it isn't listed again. Both work on several picked at once (Ctrl or Shift click, Ctrl+A) and are in Tools → Undo. A link whose site title isn't known yet isn't checked; **Read the metadata again** on the Matched shelf fetches it.

## Reviewing

On To review, each gallery shows its candidates' covers and details next to yours.

With the reader in a window of its own, **Open the clicked gallery in the reader window** (in the Lookup view's toolbar, and in Settings → Reader and Settings → Lookup) opens each gallery you click on any shelf, move to with the arrow keys, or come to after a decision, in that window on its page thumbnails, without taking the keys from the list: the list, your copy and the site side by side.

- **↑ ↓** move. **1–9**, in the number row or on the number pad, accept that candidate; **← →** look at the others first, and **Enter** accepts the one shown.
- **Q** says it is none of these (the same as **Skip**), and **N** opens **None of these** to paste the right link. After each decision the next gallery is picked; holding a key down decides only one. With several picked, the numbers and Q do nothing. **Tools → Undo** takes a decision back.
- **Search again** asks the site again with the current matching; **Re-check** above the list only weighs again what was found before.
- **Ctrl+click** and **Shift+click** pick several, as on the other shelves: **Search again** then sends them all back to Waiting, **Remove from Lookup** takes them off the Lookup view's lists (the galleries, their links and tags stay).
- **Right-click** a gallery for **Skip**, **Search again** and **Doubled pages** (lists it in Dupe Checker → Doubled pages, saying why if it isn't listed; it stays in To review). On a picked gallery they act on all the picked ones.
- **Pages** shows every page of your copy as thumbnails; comparing with a candidate page by page settles close calls. Reading the site's page list for it also picks up the uploader's comment there, kept as the gallery's description.
- **Re-check** scores the list again with the current matching, without asking the site, and accepts what now passes.

## Picking several

On Waiting, Matched, Not found and Failed, **Ctrl+click** adds or drops one, **Shift+click** picks a range, **Shift+↑ ↓** extends, **Ctrl+A** picks the whole shelf and **Esc** lets go. The right side then offers **Search again**, **Take off the lookup queue** (or **Remove from Lookup**), and **Select in the library**, which goes back to the library with them selected for tagging or renaming.

Double-click a row to show that gallery in the library. **Copy title** and **Copy folder name** under a gallery's name copy it for pasting into a site's search or anywhere else; the folder name is copied without .zip or .cbz.

See also: [Online lookup](#lookup)

# AI check {#ai}

**AI check** is experimental and off to start with: **Settings → Tools → Enable AI check** turns it on, and while it is off it isn't on the top bar. (Where it was already set up before this switch came, it stays on until you turn it off.) Turning it off stops it at once; its suggestions, instructions and model server are kept for when it is on again.

**AI check** on the top bar (after the Dupe Checker; its number is the suggestions waiting for you) has a language model go through what is waiting for your decision and suggest what to do with each. It runs on your own computer (or any server you point it at), and nothing changes until you accept a suggestion.

**AI check settings**, beside **Back to library**, shows or hides the settings on the left: the model server and the instructions. They are shown until a model is chosen.

- **Model server**: any server with the OpenAI chat API: **Ollama** (its address is filled in; it only has to be running in the notification area), llama.cpp's server, LM Studio, vLLM, or a hosted one with an API key (kept in the system's credential store). **Find models** lists what the server has; pick one. A model that reads pictures (Qwen2.5-VL, Qwen3-VL, Gemma 3) is shown the gallery's cover and the search results' covers with **Send covers** on; a text-only model gets the titles, page counts and tags alone, so turn it off for one. **Let the model think first** is for models that reason before answering (Qwen3 and others): much slower, and in trials no better, so it's off. Some models think whatever they're asked: Qwen3-VL's plain tag in Ollama (`qwen3-vl:8b`) is its thinking version, which spends hundreds to thousands of tokens on each question; pick its instruct version (`qwen3-vl:8b-instruct`) instead. The progress line warns when a model thinks unasked, and an answer is cut off at 1,024 tokens (8,192 with Let the model think first), so a model that runs away fails that question rather than holding the run for minutes. **What each question sends** tunes speed against detail: **Cover size** (the covers' longer side, 448 px by default; a model that reads pictures in detail, as Qwen3-VL does, is much quicker with smaller ones), **Results' covers** (how many of the search results go with their covers, 3), **Page from inside** and its size (the duplicates' page for reading the language, 768 px), and **Search results** (how many the model chooses from, 6). **As they were** brings back PandEH's own; Statistics → by model shows whether a change costs accuracy. When the address isn't on this computer, the page says so: titles, file names and covers go to it.
- **Instructions** (under Model server) are what the model goes by in the step shown. PandEH's own are the baseline; write your own to look for or prefer something else (only the uncensored edition, say), **Save**, and run the step: suggestions still waiting are asked again with them, ones you accepted or dismissed stay. Each gallery's facts and how to answer are added on their own, so the instructions need neither. **Built-in instructions** goes back to PandEH's. **Editions are separate releases** (on) holds a pick of another edition than the gallery's at 45% at most; turn it off with instructions that prefer one edition, and the reason still says the editions differ. The Dupe Checker never groups look-alike copies of different editions, so only copies with the same files reach the Duplicate galleries step whatever the instructions say.
- **1. Lookup review**: **Check with the model** asks about every gallery waiting for review that it hasn't answered for yet (a few seconds each, in the background; **Stop** keeps what it has). For each, the model sees the folder name, page count and first file names, and up to six search results with their titles, page counts, language, artist and circle, and whether each is in your favorites on the site or was found by your cover (the same signs the lookup goes by; nothing else of your favorites, ratings or reading is sent), and says which is the same release (the same work, part, language and edition, about the same pages), or none of them, how sure it is, and why. When neither its pick nor any result is right, paste the right gallery's link under **Accept** and **Save link**: linked and its tags fetched, as **None of these** in the Review list.
- **Page counts**: a copy with fewer pages than the result, or a series that stops at an earlier chapter, is taken for an older version of it. A copy with more pages is still matched by its title and maker, but at 80% at most, so it waits for you to look; the model is also told how many of its pages are there twice (two downloads in one folder, see [Doubled pages](#doubles)).
- **Write searches when none fits** (Experimental, off unless turned on in AI check settings, under Instructions): when the model says none of the results is the gallery, and none has nearly its title, it writes up to three searches of its own, from the names, the cover and other spellings. The lookup makes them one at a time, at its usual pace, so it has to be turned on; meanwhile the gallery is on the Waiting shelf. It comes back to review with what they find on top, and the model judges it again in the same run (or in the next, when stopped before). Once for each gallery, on E-Hentai and ExHentai.
- **Editions are separate releases**: a decensored, uncensored or colorized edition is never taken for the original, or for each other. The model is told each gallery's and each result's edition where the name or the site's tags show one ("[Decensored]", "[Colorized]", 無修正 and the like; "full color" isn't one, as many works are released in color), and that a gallery showing no edition is the original. When it picks a result of another edition anyway, the suggestion is held at 45% at most, with **Edition differs** at the start of its reason, so Accept all never takes it. The same goes for keeping one of duplicate copies of different editions (step 3), and a name suggested for a gallery not found keeps its edition (step 2). Suggestions still waiting from before this rule are asked again on the next Check with the model.
- **The suggestions**: one line each, with columns as the Review list has them: **Sure** (how sure the model is: green when very sure, red when unsure), **Yours**, **Pages** (yours, and the proposed result's when they differ, in red), **Proposed** (the result the model picked, or none of the results) and **Lookup** (the lookup's own score for its best match). Click a heading to sort by it, again to turn it round; drag an edge to resize; right-click the headings for **Model** (hidden at first: the model each suggestion came from, for comparing models). **Show** narrows them: **All**; **Waiting for you**, which is split in two by the lines under it (**A result picked** and **None of the results**: each waiting one is in exactly one of them); and **Decided** (accepted ✔, dismissed ✖, or settled elsewhere –, shown dimmed). The picked one is at the side with both covers, the model's reason, and all the search results (open; closing the list keeps it closed for the next ones).
- **Picking several**: Ctrl+click adds or drops one, Shift+click (or Shift with the arrow keys) picks a run, **Ctrl+A** all shown, **Esc** clears. The side then offers Accept and Dismiss for all of them, as does the right-click menu (with Show in the library). **↑ ↓** (Page Up, Page Down, Home, End) go through the list, **Enter** (or a double click) accepts, **Delete** dismisses, the picked ones or the one shown, and the next one is picked. To decide otherwise yourself, **1–9** links that search result or keeps that copy, and **Q** says it is none of them; the suggestion counts as dismissed then, or as accepted when it said the same.
- **Accept** does what the Review list's own buttons do: links the result and fetches its tags, or, for none of them, skips it as Skip does. **Dismiss** leaves it for you. **Accept N** takes every suggestion shown at the confidence chosen or more at once. Each accepted one is in Tools → Undo. A suggestion whose gallery you decided meanwhile goes away by itself.
- **While it runs**, the progress line shows the pace since the run started: how fast the model writes (tokens/s, thinking included), how fast it reads each question with its pictures (when the server counts tokens; otherwise the wait before each answer starts), the time per gallery (covers fetched and all) as seconds each, per second and per minute, and about how long the rest of the step will take at that pace. Hover it for what each means.
- **Statistics** (after the steps): for each step, the suggestions made, accepted, dismissed and decided elsewhere; for Not found, what the accepted names found (matched, waiting for review, still not found); and for Lookup review, how the model's suggestions compare with what you decided yourself in the Lookup view's Review list after it answered, side by side with the lookup's own top pick on the same galleries: how often each was right (where you picked a result, and where you said none of them), where only one of them was, and, by the model's confidence, how often it was right at each level or above, for choosing **Accept all at**. Suggestions accepted here aren't your judgment, so they're left out of it, and out of the Lookup view's own Statistics too. A suggestion whose gallery you decide in Review is kept for this (shown under Decided).
- **2. Not found**: galleries no site found (and still without a link). The model sees the folder name, page count, first file names and the sites searched (and the cover with Send covers on), and suggests the name the gallery most likely has on the sites, in their convention (`(Event) [Circle (Artist)] Title (Parody) [Language]`), taken only from what it was shown, or says there is no better name. The picked one is at the side with its cover and the name, which you can change before accepting. **Search by this name** keeps it as the name the lookup searches by (the folder isn't renamed) and searches again on the sites that found nothing, starting the lookup; what it finds comes back through **1. Lookup review**. Tools → Undo takes it back. Columns: Sure, Folder name, Pages, Search by, Not found on.
- **3. Duplicate galleries**: the Dupe Checker's groups of galleries (found now when it hasn't looked yet), last on purpose: the earlier steps link more galleries, which helps here. For each copy the model sees the folder name, pages, size, archive or folder, the files' date, when it was added, and, for a linked copy, the site's title and page count and whether the site has a newer version of it; for two copies, what the site's version history says of the pair; and their covers with Send covers on. It says which copy to keep (the newest version, then the most complete, then the better quality), or that they aren't duplicates (another language, translation, chapter, volume or edition). Most galleries are linked to only their newest version, so for copies that aren't linked, or not to the same gallery's versions, it goes by the file dates, page counts and the titles' tags; those are less sure, and its confidence says so. The side shows the copies' covers side by side with the one to keep marked; **Compare** opens the group in the Dupe Checker. **Keep that copy** does the Dupe Checker's Keep (the others' tags, collections and links move to it, and they go to the delete queue), **Not duplicates** its Not duplicates; both are in Tools → Undo. Columns: Sure, Copies, How many, Keep, Why.
- **Languages in duplicate groups**: a raw Japanese copy is seldom tagged, and its translation usually has the same cover, so look-alike copies are told apart by more than the cover. The model is given each copy's language (from its tags, or *not stated*) and, with Send covers on, a page from a third of the way into each copy as well, where the speech shows the language. Keeping one of look-alike copies whose languages aren't known to be the same (stated differently, or stated for one and not another) is held at 45% at most, marked *Language differs or isn't stated*, so Accept N leaves it for you. Copies with the same files are one release whatever their tags: the model isn't shown their pictures (it only misread them), and its *not duplicates* for them is held at 45% too.
- Each step has its own **Check with the model**, list, columns and **Show** (all, waiting, the two kinds of answer that waiting splits into, decided), and its number on the steps row is what it has to ask about. A suggestion whose gallery or group was decided elsewhere meanwhile goes away by itself (kept under Decided). **Ask again** (beside Check with the model, or right-click a row or a selection) forgets suggestions and asks the model about them afresh (while another step is being asked about, once that run is done: the steps waiting their turn show beside the progress, and Stop lets them go), after a change of model or settings: the picked ones, or all waiting in the step. Accepted suggestions always stay, and dismissed ones go only when picked, as they're your verdicts on the model for the Statistics. Asking again only makes new suggestions: nothing changes until you accept one. A review suggestion you accepted and then took back with **Tools → Undo** (its gallery back in Review) waits for you again by itself.

# Newer versions {#versions}

Galleries are often uploaded again with more pages. PandEH spots these in two ways:

- **In your library**: a gallery holding all of another gallery's files plus more is a newer copy. **Dupe Checker → Newer versions** lists these (**Find newer versions**, or **Of the selection**), with every older copy one newest copy replaces in a single row: `Title Ch. 1-3`, `Ch. 1-5` and `Ch. 1-8` all under the finished `Title`. Copies are listed as in Duplicate galleries, each with its number, **Keep this one** and **Hide**: the newest first, as number 1, then the older ones. Keeping the newest does all the older copies of the row at once. Keeping an older copy instead sends the others to the delete queue, the newest too; what is yours on them moves to it, but not their site links, which are to other versions. (If that older copy is linked itself, **Turn off updates** on it keeps a newer version from being downloaded again by itself.) When there are several older copies, each also has its own **Compare side by side** and **Not versions**. Each copy is shown with its date (its files' date on disk; hover for when it was added to the library) and what is yours on each (rating, favorite, tags you added, collections, site links, reading place, an edited title): that is what moves. Click a title to show it in the library. The list is in parts. **Versions on the site too** are those the site bears out: both copies linked to versions of one gallery, or both to the same gallery (an earlier download of it), or **probably an earlier version from the site**: the newest copy's gallery took the place of earlier uploads there, and the older copy is linked to nothing (a replaced upload no longer comes up in the site's search), so it's most likely one of them. **Use the newer one for all** there does the whole part at once (Tools → Undo takes each back). **Matched by their pages alone** are the rest: the site says nothing of them, or has the copies as separate galleries, or has them the other way round. **In a bigger gallery** comes last (below). To have it done without asking, tick **Use the newer copy by itself where the site agrees** (beside the search buttons, or Settings → Dupe Checker): every few minutes and after each search, each copy linked to an older version of a gallery than another copy here gets Use the newer one, going by the site's version history alone (no search needed). Each is noted in the activity log and Tools → Undo, the old copies wait in the delete queue, and a pair taken back with Undo, or called Not versions, is left alone after that. **Compare side by side** (or a double-click) shows the two in columns, pages lined up by file name: pages only in the newer copy are marked **new page**, and the pages they share are read and marked **identical file** or **different file**, as for duplicates. **Keep this one** on the newer copy there (or **Use the newest copy** in the details panel) moves your tags, rating, collections, links and reading place over to it, and puts the old copy in the delete queue.
- **Chapters in a compilation**: when the bigger gallery has at least twice the pages and another title, the pair is shown as **In a bigger gallery** (a chapter in a tankoubon, say) rather than a newer version. With the same title but for its chapter or volume numbers, it's a newer version however much longer it is. **Mark as chapter** tags the smaller one `internal:in_a_compilation` and takes the pair off the list; nothing is moved or deleted, so both stay as they are. **Not related** never pairs them again.
- **Show** above the list picks one kind: versions on the site too, newer versions, galleries in a bigger one, pairs matched by content, or pairs whose older copy is gone from disk.
- **Renamed files**: pairs are found by file names and sizes, which needs no reading. A compilation often renumbers a chapter's pages, so tick **Also match renamed files** to compare pages by their contents as well: only pages whose size matches a page in another gallery are read, and what is read is remembered, so later searches are quick. Pairs found this way say **matched by content**, and line up by content side by side.
- **Taking it back**: every Not versions, Not related, Mark as chapter, Keep this one and Use the newer one is kept in **Tools → Undo**, where Undo puts things back exactly as they were.
- **On the site**: a linked gallery whose site page points to a newer upload is marked with the newer-version marker, and searches can find it as `internal:newer_version`; a newer copy already in your library is `internal:newer_copy`.
- **Download the newest version** (details panel, on a gallery the site has a newer version of): opens the newest version in your browser, where the companion goes straight on to the site's archive choices. Pick one (nothing is spent before you do), then **Download with PandEH**. Once it's in the library it replaces the copy you started from, as below, however many versions lie between; a version uploaded since PandEH last looked is taken instead. On **Koakuma** there is no archive to pick: the companion starts the download by itself (when Koakuma wants a quick browser check first, it says so: pass it, then click **Download with PandEH**). With the companion off, the page opens and the download is yours to start.
- **For copies compared**: the same button is in **Dupe Checker → Newer versions**, on a row whose newest copy isn't the site's newest (also in the right-click menu and in **Compare side by side**). What you download replaces all the copies of the row, the newest one here too, or the two compared side by side: what is yours on them moves to it and they go to the delete queue, also a copy that isn't linked to the site or has updates turned off. Not on chapters in a bigger gallery, which are works of their own.
- **Turn off updates** (right-click a gallery in the library, or the details panel; also for a selection) leaves a gallery as it is: a newer version on the site isn't marked or downloaded by itself, and one you download yourself comes in beside it instead of taking its place. `internal:updates_off` in the search lists these galleries, and **Turn on updates** takes it back. **Use the newer one** in the Dupe Checker still works on them, as that is you saying so. The browser companion still marks the newer version on the site.
- **How to update** (in the same places) picks how one gallery's newer versions are downloaded when that happens by itself (below): **Archive**, **Image by image**, or **As in Settings**. It goes before the way chosen in Settings, within the limits set there, and the newer version keeps it. Image by image suits a gallery that often gets a few pages more; Archive one whose pages are often replaced. `internal:update_by_images` and `internal:update_by_archive` in the search list them. **Download the newest version** isn't changed by it: that opens your browser as before.
- **Download newer versions by itself (Experimental)** (Settings → Downloads, off until you tick it) does this for every gallery the site has a newer version of, one at a time, the newest uploads first (E-Hentai and ExHentai). They're found by the background update check, so that has to be on (Settings → Lookup). Each replaces your copy as below, and the older copy goes to the delete queue; hidden galleries and those already in the delete queue are left alone.
  - **Archive** asks for the original archive with your sign-in, which costs GP: about 20 GP per MiB, and three times that when the gallery is over a year old and nobody downloaded it lately (EHWiki). You set the most for **one gallery** and for **a day** (any 24 hours), and how many **GB a day** it gets (2 to start with, in any 24 hours; those you start yourself don't count toward it). A gallery larger than that is passed over until you raise it. The price is read off the site's page first, and written down before the archive is asked for. A price over the limit is passed over (raise the limit and it's tried again). It never pays with Credits, and stops rather than guess when a price can't be read, no answer comes, or an archive that was paid for doesn't download; **Carry on** goes on from there.
  - Archives are asked for on E-Hentai, whose page shows how much GP you have. One that only ExHentai has is taken from there when it's free. When it costs GP it's passed over: without your GP shown, PandEH can't be sure of staying out of your Credits.
  - **Only free ones** is for the free archive downloads donators get: it never pays GP. Set **Free archives** to what your donation tier gives (Bronze Star 5 GB a week, Silver 10, Gold 20, Tri 40, Quint 60, Septua 80, Honorary Catgirl 100). PandEH counts the E-Hentai archives in Downloads over the last seven days, those you start yourself too, also once they're off the list, and waits when the next one doesn't fit; set it lower to keep some for yourself. An archive the browser downloads isn't counted. Galleries posted over a year ago aren't covered (EHWiki), so they're left alone. The price on the site still decides: one that isn't free after all is passed over and looked at again a day later, and after three in a row it rests for six hours. With Free archives on 0 nothing is counted, and only the site's price tells.
  - Keep **Archiver Settings** in your E-Hentai settings on **Manual Select**. The other choices skip the page with the price, so just opening it buys the archive. PandEH can't see that setting, so it asks: click **Yes, I checked** once you have. Without that, and until it has seen a price in the last seven days, it only tries a gallery whose highest possible price is within your limits (with Only free ones, none); if the page turns out to be skipped, it counts that price and stops.
  - **Image by image** costs no GP and fetches only the pages your copy doesn't have, at the pace and up to the share of the image limit set under **Image by image**; when that is reached it pauses and goes on by itself when there is room again (half a day later, when the site itself said the limit was used up). The new copy is a new archive under the newer version's name, and yours isn't changed. Pages are matched by the site's own fingerprint of each original file, not by name or format: old JPEGs stay as they are beside new WebP pages, while a page uploaded again as WebP is another file and is fetched. So it works for copies from an archive and for those PandEH downloaded image by image. For others (resized or re-saved elsewhere) every page is fetched. New pages come as the site shows them to your account: originals with **Original Images** turned on in your settings on the site, else resized unless **Original files** is on here, so a copy from an archive can end up with both kinds. **Download images with PandEH** on a newer version's page reuses your pages the same way.
  - **Choose for each gallery** compares the newest version's page list with your copy first, once for each gallery: image by image when at most a quarter of its pages are new, the archive when more are. It reads your copy's files for that, no more of them than it takes to tell. The limits of both ways count, and when one is reached the other goes on. An archive passed over for a limit isn't fetched image by image instead; pick **How to update → Image by image** on that gallery for that.
- **When you download one**: once a newer version you downloaded (with PandEH or in the browser with the companion) is scanned and linked, what you gave the copy it replaces moves to it, as **Use the newer one** does (rating, favorite, tags you added, collections, links, comment, reading place; nothing the new copy already has is replaced), and that copy is put in the delete queue: the version its page names as **Parent**, and older versions of it the library knows of. **Tools → Undo** takes the move back and the old copy off the queue. Nothing is removed until you go through **Tools → Delete queue**, where it can be taken off again. The status bar and the activity log say which.
- **Koakuma**: its API names each gallery's previous version and its newest, read with its metadata and by the background update check, and the browser companion learns them too when you open a gallery page. Two copies here that a page says are an older and a newer version are remembered, and **Use the newer copy by itself where the site agrees** goes by those too, as by E-Hentai's version history. A newer version's page names its **Parent**: the companion says "A newer version of …, which is in your library", and downloading it puts the old copy in the delete queue as above. Pages your copy already has aren't downloaded again: Koakuma's list of a gallery's pictures says each file's fingerprint, so a page here that is the very same file is taken from your copy, whatever it is called. A copy resized or re-saved elsewhere has none of those, and every page is fetched. This also goes for **Download with PandEH** on the newer version's page. Koakuma's newer versions aren't downloaded by themselves, as that list is only on its own pages. An older version's page lists **There are newer versions of this gallery available**: the companion says whether you have the newer one, and marks your copy `internal:newer_version` (not in your library) or `internal:newer_copy` (you have it too).

The browser companion warns you on a gallery page when you already have it or an older version of it.

# Browser companion {#companion}

The companion is a userscript for your browser. It adds buttons to gallery pages on E-Hentai, ExHentai, Koakuma, HentaiNexus and panda.chaika.moe (its archive and gallery pages: Send to PandEH, and on an archive page Download with PandEH, two at a time as the site allows; a gallery linked to its E-Hentai original is recognized there too; an archive's Reason, when it names a publisher, becomes a `publisher:` tag as HentaiNexus's Publisher does, kept alongside E-Hentai's tags). On Koakuma, the publisher a gallery page links to (its links row under the tags) becomes a `publisher:` tag the same way.

## Installing

A userscript manager is required: try **Violentmonkey** (linked under the button there), or any other one of your choosing that has the usual `GM_` functions. Greasemonkey no longer has them since its version 4, so the script doesn't work in it. When you change managers, remove the script from the old one, or it runs twice. Then use **Install Userscript** under Settings → Browser companion; with several browsers installed, choose the one you use for these sites. From version 1.51 the script updates itself: your userscript manager checks PandEH for a newer one now and then (its own check for updates does it at once) and offers it, as long as PandEH is running then. Install it again by hand after changing the port or the key, since the script asks the address it was installed from. **Listen for the browser companion** must be on; the port only needs changing if another program already uses it (**Random port** picks a free one; install the script again after).

The status bar's **Script** shows it from PandEH's side: **armed** (green) while PandEH is listening for the script, which doesn't mean a browser is connected (hover for when a gallery page last checked in); **offline** in gray when switched off, in red when it should listen but can't, the port being taken (hover says why), and **wrong key** when the script last reached it with an old key, which installing it again fixes; **out of date** (orange) when the script that last checked in is older than the one that comes with this PandEH (scripts before 1.33 count as older, as they don't say their version). The gallery page says so too, after its status. Installing it again fixes both; the port and key stay the same.

## What it does

- **Marks on listing pages**: on search results, the front page, a tag's or uploader's page, favorites and other lists of galleries (on every site it works with), each gallery you have is outlined in green with **In library**, and one you most likely have in amber with **Likely**. In library means a gallery here is linked to it (E-Hentai and ExHentai count as one; so do Koakuma's addresses). Koakuma has numbered its galleries anew, so a link from before that only counts for that same old gallery; PandEH replaces those links with Koakuma's new ones by itself (in the background after it starts, one request every 2 seconds, noted in the activity log). On panda.chaika.moe's archive lists, an archive kept from E-Hentai is In library when its E-Hentai gallery is linked here, even one since expunged there: the script reads each archive's Source URL where the page shows it (the extended view), and otherwise asks chaika's API which gallery each archive came from (one request for the page, and each answer is remembered in the browser; none once chaika's daily lookup limit is reached, or for an hour after the site asks to slow down). On Koakuma, a Likely gallery whose copy here is linked to E-Hentai is checked: with Koakuma's API key (under the lookup's sign-in), PandEH asks Koakuma which of its galleries were kept from that E-Hentai gallery (one search, every 5 seconds at most, shared with the online lookup's pace), and one that was becomes **In library**, with its Koakuma link added to the gallery here, so next time it's known by the link. The marks change by themselves as the answers come in. Each answer is kept, so a gallery is asked about once; one Koakuma keeps nothing from is asked about again after a month. A Koakuma gallery page whose links row names its E-Hentai original says **Already in your library** the same way. Likely means a gallery here has the same title, near enough, and the same page count where the listing shows one (a linked gallery is compared by its site's title as well as its folder's name; a title by another artist, or one that only starts the same, such as a sequel's, doesn't count); that's how copies of a gallery on the other sites show up, since most of them copy E-Hentai's. A gallery that's a newer version of one here is outlined in blue with **Newer version**: the site's newest version of a gallery linked here (on E-Hentai, once PandEH knows the gallery's version chain), or, like Likely, the same title with more pages than a copy here that the site has more pages of (one PandEH notes as having a newer version). Hover over a mark to see which gallery here it is; click it to open that gallery in PandEH (1.53). On a gallery's own page, the status line saying **Already in your library** (or that you have an older version) does the same when clicked (1.54). With nothing here linked to the gallery, that line says when one is **Likely in your library**, or an older version of it likely is, by the page's title and page count as on a listing (1.65). A gallery marked for deletion counts as gone everywhere: no mark, nothing on its page, and downloading it again isn't held back. Turn the marks off under **Settings → Browser companion → Mark the galleries you have on listing pages**, or only the Likely or Newer version ones in the script's options (below). The first listing after the library changes takes a moment longer while PandEH reads its titles.
- **Send to PandEH** links the gallery you're looking at to your copy and imports its tags. It tells you when you already have it, or an older version.
- **Rating it on the page** (E-Hentai, ExHentai) rates your copy the same in PandEH at once, replacing a rating given there before (Tools → Undo takes it back). Nothing happens for a gallery you don't have.
- **Options**: in your userscript manager's menu (its toolbar button, on any of these sites), **PandEH companion options** opens a small panel: turn the script off or on for each of its sites, from a list of them all (the one you're on is marked; a site turned off gets nothing from the script, and sends nothing to PandEH), hide the **Likely** or **Newer version** marks, and set the **port**. Set the port here after changing it in PandEH, rather than installing the script again (**Test** checks that PandEH answers on it); left empty, it's the port PandEH had when it installed the script, and installing the script again from a PandEH with another port uses that one. **Save and reload** applies them.
- When it is not sure which gallery here it is, it lists the closest ones under **Which one is it?**: click a name to link it. **[open in PandEH]** beside each shows that gallery's pages as thumbnails in PandEH, brought to the front, to compare with the site; the first guess opens there at once, behind the browser. (Reinstall the userscript from **Settings → Browser companion** after updating PandEH to get this.)
- **Send torrent to PandEH** (E-Hentai and ExHentai's torrent popup, Koakuma's torrents) hands a torrent to your own torrent client through PandEH, which links its download to the gallery once it's done: see **Torrents** under Downloads.
- **Download with PandEH** hands the gallery's archive to PandEH's downloads instead of the browser. The site's own download button is left alone, so you can still download by hand.
- **Original with PandEH** and **Resample with PandEH** (E-Hentai and ExHentai) are on the page Archive Download opens, above the site's own buttons, when **Archiver Settings** in your E-Hentai settings are on **Manual Select, Manual Start**. One click asks the site for that archive, as its own button does (and at the price shown above it), and hands it to PandEH once it's ready. Tab goes to the original first, so Tab and Enter is enough.
- **Archive Download on ExHentai opens E-Hentai's page** (unless you turn that off in the script's options): the same archives, with your GP and Credits shown, which ExHentai's page doesn't do. A gallery only ExHentai has goes back to ExHentai's page by itself.
- **Download images with PandEH** (E-Hentai and ExHentai, a link of its own under Send to PandEH; not the usual way) downloads the gallery one picture at a time instead of as an archive, for when Archive Download won't do (no GP, no archive). It reads the gallery's page list, then each image page and the picture it shows, about one every three seconds (scraping is meant to be slow), one such download at a time (archive downloads run alongside as usual), and packs them into an archive like any other download; pausing or a retry carries on where it stopped. **Settings → Downloads** sets the pace (3 seconds or slower) and where it pauses (70% of the limit or less), and shows where the limit stands. **Resized or original** is the site's choice first: PandEH is signed in as you, so it gets what your account is shown. That is a resized picture, unless **Original Images** is turned on in your settings on the site (it needs a Hath perk there); very big files are still shown resized then (over 10 MB, or 4 MB in galleries more than a year old, says EHWiki). **Original files** (off unless chosen) is for the pages shown resized: it takes the page's original file (its "Download original" link) instead, under its own name and format. **Mind the hit rate:** an original got that way costs about 10 hits of the image limit per MB (EHWiki), against about 1 for a resized picture, so the limit is reached far sooner (a 3 MB page is about 30 hits); PandEH counts it so and still pauses at its ceiling. The site may also ask for GP for originals instead: then the download stops and says so, spending nothing. Archive Download is the cheaper way to get originals. Each picture counts as one against your **image limit**, whatever its size: signed in, PandEH reads your account's limit and how much of it is used from E-Hentai's My Home when such a download starts, every half hour while one runs, and again before it pauses. So the limit is the one your donation star or Hath perks give, with nothing to set. In between it counts the pictures itself (allowing for the few a minute it regenerates). At **70% of the limit** it pauses (**Paused: image limit**), leaving the rest for browsing and as a margin against a limit ban; My Home is looked at again an hour later, and it goes on by itself when there is room. **Resume** looks right away, and **Keep paused** leaves it until you resume it. The free archives donators get each week are for Archive Download only: pictures count against the image limit all the same, though donators aren't asked for GP for originals (EHWiki). Where My Home gives no number (an account on IP-based limits, without a Bronze Star or the More Pages hathperk), it says so, and downloads stop only at the site's limit picture or a temporary ban; the message then says how far it got: the pictures in that download, and about how many hits of PandEH's were still counting against the limit (the limit has no daily reset; it regenerates a few a minute, counted here at 3). Settings → Downloads keeps the last such stop, so over a few of them the real limit shows. Signed out the limit is your IP address's, and neither its size nor how much is used can be read; either way it stops when the site shows its "limit reached" picture. ExHentai needs its sign-in.
- **Favorite notes** (E-Hentai and ExHentai): **Apply Changes** in a gallery's favorites popup also sends what is in its Favorite Note box to PandEH, as your comment on the gallery linked to it (Undo covers it); clicking the selected category again, the popup's own way to save, sends it too. Favorited before it's downloaded: the note is kept and comes in when the gallery is linked (after Archive Download, once the download is scanned). An empty note leaves your comment as it is. This is your own comment, not the uploader's, which stays under Description. Opening a **favorites page** sends the notes shown on it too, but those only fill galleries with no comment yet, as the background note pass does.

## Safety

The script talks only to PandEH on your own computer (`127.0.0.1`), and only with a key that PandEH gives it. PandEH never requests archives from E-Hentai itself; you start each download in the browser.

See also: [Downloads](#downloads)

# Downloads {#downloads}

**Downloads** in the top bar lists the archives handed over by the browser companion, or pasted in as a link.

## How they run

- Click a column heading to sort the list by it (again to turn it round); drag the edge between two headings to resize them, drag a heading to move its column, and right-click the headings to show or hide columns. The list keeps all of it.
- **Download settings**, beside **Back to library**, shows or hides the settings on the left; its parts fold away with a click on their heading. They are also in **Settings → Downloads**.
- A few run at once (Download settings, at most 10). HentaiNexus downloads run 2 at a time, as the site expects.
- An interrupted download resumes from where it stopped. A download that keeps failing gets two tries, then asks you to download it by hand. Image by image, a picture that doesn't come is asked for from another image server first, and Retry carries on with the pages that are missing. Pages keep the site's file names; when those don't sort in the gallery's order, each gets its page number in front, as in the site's own archives.
- A finished download lands in the folder from Download settings. Inside a library folder, the next scan picks it up and links it to its gallery page with its tags.
- A gallery you already have waits, held, until you decide. A newer version of one you have is noted, and once it has replaced your copy the note says so.
- When your downloads have ended, or a ban stops one, PandEH can tell you while it is not in front, once for all of them: see [Notifications](#settings).

## Names

Every download is named from the gallery's title through the naming template in Download settings (placeholders as in [Renaming](#renaming)); `{original}` keeps the title as it is. What the title leaves out (the circle and artist, the parody, the language) comes from the site's tags the browser sent with it. HentaiNexus downloads take the file name the site gives them, through the template too. Downloads already in the library keep their names; [Renaming](#renaming) can bring them in line with the same template. **Rename** on a download changes its name, before or after it finishes. **Save as .cbz** saves archives as .cbz instead of .zip.

## Buttons

- Click a download to pick it; Ctrl+click adds or drops one, Shift+click picks a range, Ctrl+A picks them all and Esc clears. With several picked, the buttons on the right and in the right-click menu act on all of them, each on those it fits: **Retry (3)**, **Pause (2)**.
- **Retry** gives a failed download another try. Image by image, it carries on with the pages that are missing; for an archive, each try counts against the archive server's allowance.
- **Stop and delete** takes an unfinished download off the list and deletes what was downloaded so far. It asks first if there is anything to delete.
- **Resume all** starts every paused download again, except those held because you already have the gallery.
- The **Source** column says which site each download comes from (its gallery page's site).
- **Remove from Downloads** takes a finished download off this list; the file and the gallery in your library stay. **Clear finished** does it for every finished, linked download. **Clear finished downloads after N days** in Download settings does the same by itself, for those finished at least that long ago (off unless you turn it on; 30 days to start with).
- **Open folder** shows the download folder.
- **Where downloads go** (Download settings → Save to): **Automatic** (the first inbox folder, else the first library folder, so a scan finds them; it follows the library folders as they change), or **Set Alternate Folder** for one you choose yourself. Files saved outside your library folders aren't scanned into the library, and a line under the folder says so. With no library folder and no alternate folder, downloads are refused (from the browser, and links pasted here) rather than saved inside PandEH's data folder.

## Torrents

PandEH doesn't download torrents itself: it hands them to your own torrent client, and links what the client downloads to its gallery page.

- **Sending one**: **Send torrent to PandEH** beside each torrent in E-Hentai's and ExHentai's torrent popup (the gallery's **Torrent Download** link; on a torrent's Information page, beside **Personalized Torrent**), and on Koakuma: on the gallery's own page, under its title with the other PandEH buttons when its Torrents tab counts any (it reads the tab in the background; with several, it lists them to pick from), beside **Download torrent** in each torrent's menu on the **Torrents** tab, and on a torrent's own page. The browser fetches the .torrent signed in as you, as clicking it would: on E-Hentai and ExHentai that's the personalized torrent, so your stats are recorded. E-Hentai's come from ehtracker.org, which your userscript manager asks you to allow once.
- **Handing it over** (Settings → Downloads → **Torrents**, either or both):
  - **Watched folder**: the .torrent is written into a folder your client adds new torrents from (qBittorrent's "Monitored folder", Transmission's "Automatically add .torrent files from", and so on).
  - **RSS feed for your torrent client**: subscribe your client to the address shown (Copy), with "download automatically" on. It's served by the browser companion on 127.0.0.1 only, so the companion has to be on, and the address carries the companion's key, so give it to your client only. A torrent stays on the feed until its download is linked, or 30 days.
- **Where the client saves**: into a library or inbox folder, so a scan finds the download (your download folder is one). A download is linked once every file the torrent lists is there at its full size and every piece reads back as the torrent's checksum for it says, so one still being written is left until it's done, even with a client that makes each file its full size at the start (checked in the background, stopping at the first piece that isn't there yet). Setting the client to keep unfinished downloads in another folder, or to add an extension to unfinished files (qBittorrent: **Append .!qB extension to incomplete files**), is tidier still: the library doesn't see the gallery half-downloaded. The link is to the gallery page it was sent from, with its metadata read as for any linked gallery (Koakuma's tags come straight from its page).
- **Outdated torrents**: when E-Hentai says there are no up-to-date torrents, the ones listed were made for an older version of the gallery, and may have fewer or other pages. Sending one says so, and it's still linked to the gallery whose page you were on.
- **Privacy**: a personalized torrent carries your tracker key. PandEH keeps no tracker address or torrent link: only the torrent's info hash, name, files and sizes, and its gallery page. The file itself is only in the watched folder, and (for the feed) in PandEH's data folder until linked.
- The Downloads view lists the torrents waiting for their download; **✖** or **Clear the list** stops waiting (your client isn't touched).

## After a restart

With **Settings → When PandEH starts → Carry on with unfinished downloads** on, downloads that were running or waiting carry on. Off, they wait, paused, until you resume them.

HentaiNexus downloads need its sign-in: see [Online lookup](#lookup).

# Dupe Checker: duplicate galleries {#dupes}

**Dupe Checker** in the top bar has four tabs: **Duplicate galleries** (a gallery kept twice), **Doubled pages** (pages twice inside one gallery, see [Doubled pages](#doubles)) **Newer versions** (a gallery downloaded again with more pages, see [Newer versions](#versions)) and **Gallery groups** (translations and other releases shown as one, see [Gallery groups](#groups)). The number on the button counts galleries with doubled pages.

In all three tabs, click a row to pick it, Ctrl+click or Shift+click to pick more, and right-click for what can be done with the picked ones: in Duplicate galleries, keep the copy with the most pages in each group, **Not duplicates**, or select every copy in the library; in Newer versions, **Use the newer one**, **Mark as chapter**, **Not related** or select the copies; in Doubled pages, open, show, **Not doubled**, select, or **Remove copies** for the picked folder galleries alone.

In the library, a gallery in one of the three lists has a marker saying which, at the cover's top right (in Minimal and Compact, by the page count: one marker, or **N markers** for several, each shown on the details panel's cover), under a **new version** marker when there is one:

- **duplicate**: in Duplicate galleries.
- **doubled**: in Doubled pages.
- **newer copy** / **older copy**: in Newer versions, the older copy (a newer one is in the library) and the newer one (an older one is).
- **chapter** / **has chapter**: in Newer versions, a chapter held by a bigger gallery, and the bigger gallery.

Click a marker to open its list in the Dupe Checker with the gallery's group, pair or row chosen and scrolled to (hover it to see where it goes). A single **N markers** pill opens the first of them. **new version** is the site's, not a list here: click it to pick the gallery, and its Details has the link. A marker goes when the gallery leaves the list: **Not duplicates**, **Not related**, the other copies marked for deletion, or the pages fixed.

A gallery marked for deletion, here or anywhere else, leaves all three lists: a group of duplicates keeps the others (and goes once one is left), a version pair goes, and so does a gallery with doubled pages. Taken off the delete queue, it shows again at the next search.

**Hiding instead of deleting**: **Hide** beside a copy (in the list, side by side, and in the library's details panel) leaves that copy out of the library and of these lists, and nothing is moved or deleted. A group with one copy left is settled. For many groups at once, pick them and right-click: **Hide all but the copy with the most pages** or **Hide all but the preferred copy** (the one marked ★, see below); in Newer versions, **Hide the older one**. **Show hidden**, beside the tabs, lists hidden copies again, grayed out, with **Unhide**. **Use the newer copy by itself where the site agrees** leaves pairs with a hidden copy alone. See Hiding galleries in [Library](#library).


## Which copy to keep

Settings → Dupe Checker → **Which copy to keep** sets rules, in this order, for which copy of a duplicate group to keep:

- **Language**: keep copies in one language (English, say) over the others; copies with no language tag come next, other languages last.
- **Uncensored or decensored** copies over censored ones (read from the name and title).
- **Color**: colorized copies over black and white, or the other way.
- **Not tagged already uploaded**: a copy without E-Hentai's `other:already uploaded` tag over one that has it, even if that one has more pages.
- Then the copy with the most pages, then the biggest.

Each rule is off until you set it. While the first three are off, copies they would tell apart (another language, another edition) are separate releases and are never grouped as duplicates; once on, look-alike copies that differ in just that are grouped, so the rule can choose. Two other languages (Japanese and Chinese, say) are never grouped. The copy chosen has a **★** in Duplicate galleries and the details panel (its hover says which rule chose it), and the right-click menu's **Keep the preferred copy** keeps it in each picked group, leaving alone groups where nothing tells the copies apart. Nothing happens until you click; Tools → Undo takes it back.
## How duplicates are found

- **Same names and sizes**: every file has the same name and size in each gallery. Finding them reads only the index, so it is fast; **Compare side by side** then reads the files to say whether they are really byte for byte identical.
- **Look-alike**: a look-alike cover (their picture hashes are close) and a similar page count. The files themselves may differ: re-saved, resized or converted. Copies whose names give different editions (decensored, uncensored, colorized, or none: the original) are never look-alikes of each other, however alike their covers: each edition is a separate release. Groups found before this are split by edition when shown; **Find duplicates** again redoes them. Copies with the same files are still duplicates, whatever their names say. Titles numbered differently (`Title 1` and `Title 2`, `Vol.3`: chapters and volumes of one series often share a cover and a length) aren't look-alikes either. Nor are copies that state different languages (by their language tags, from the name's `[English]` and the like or the site's): a translation isn't a copy of the original. A gallery that states no language, as many names don't, goes with any, and so does one without words (textless, speechless). Then, when **Find duplicates** runs, a few pages inside each look-alike pair are compared by picture as well (about a third and two thirds of the way in, each with the pages around the same place in the other copy, so a page more or less doesn't matter): copies whose pages are all clearly different are split apart, and a group where they match says **pages inside alike**. Pages that can't be read leave a pair as found. This reads two pages or so per gallery in look-alike groups, so the first search takes a while, more so from a network share; the activity line shows how far it is. What it found is remembered: later searches read only pairs that are new or whose files have changed. Only **Compare side by side** goes through every page.
- **already uploaded** after a copy: its gallery has E-Hentai's tag `other:already uploaded`, so the site already had it under another upload, and the copies are almost certainly duplicates. The group's score goes up for it, unless it holds another language or edition. It comes from the tags a lookup reads, so only linked galleries have it, and it shows without searching again. It doesn't change which copy is kept unless you set that rule (above), and on its own it makes no group: the covers or files still have to match.
- **Find duplicates** looks through the whole library; **Duplicates of the selection** finds those of the galleries selected in the library, wherever they are. Look-alike covers need covers made first: scroll the library once.
- What was found is kept, like Doubled pages' results: it is listed again when PandEH starts, marks each gallery `internal:dupe checker`, and fills the duplicates column in the Lookup view. A gallery whose files change, go missing or are deleted drops out of its group, and a group left with one gallery is gone. **Find duplicates** again replaces the whole list; **Duplicates of the selection** replaces only the groups those galleries were in.

## The list

- Most likely first, with what each rests on (same cover or covers alike, the page counts).
- A folder name ending in **(1)**, **(2)** … ranks a pair higher: that is usually a gallery saved twice.
- The list shows each group's copies with their date (the files' on disk; hover for when each was added to the library), pages, size and what is yours on each (as Newer versions does), and a copy's site link with whether the other copies have the same one; click a title to show it in the library. **↑ ↓** move through the list (in all three tabs) and **Enter** compares; in **Compare side by side**, **← →** go to the previous and next, **Esc** back to the list. Each copy has a number: **1–9** (number row or number pad) keeps that one in the group picked, and **Q** says they are not duplicates (look-alike groups only), in the list and side by side; a copy the list has no room for is kept from side by side. Newer versions works the same way: each copy has its number, **1** always the newest, and **Q** says they are not versions. For galleries in a bigger one, **1** is **Mark as chapter** and **Q** is **Not related**. **Ctrl** with a number hides that copy instead (see Hiding instead of deleting), in both lists, side by side and on AI check's duplicate groups; where hidden copies are shown it unhides it. With several rows picked these keys do nothing. **Keep this one** keeps that copy: what is yours on the others (rating, favorite, tags you added, collections, site links, reading place) moves to it, as **Use the newer one** does for versions, and the others go to the delete queue. Tools → Undo takes it back.
- **Compare side by side** (or a double-click) shows the galleries in columns, their pages next to each other row by row, with each one's size, place, **Read**, **Open folder**, **Keep this one** and **Mark for deletion**. **Previous** and **Next** step through the list.
- While it is open, the shown galleries' files are read and compared byte for byte: each row of pages is marked **identical file** (green) or **different file**, and the line above says how many pages are identical. Different files can still be the same picture saved again; compare those by eye.
- **Page size** sets how big the pages are drawn (kept for next time). **Full resolution** reads the pages on screen from their files at full size instead of using the thumbnails, for a close look; the setting is shared with Doubled pages.
- **Not duplicates** takes a pair off the list for good.
- Nothing is deleted on its own: marking one puts it in the delete queue (see [Tools](#tools)).

See also: [Doubled pages](#doubles), [Newer versions](#versions)

# Gallery groups {#groups}

A **gallery group** shows several copies of one gallery as one in the library: translations, the work of different translators, or a censored and an uncensored edition. The copy ranked first opens and stands for the group, with an **N copies** marker. Nothing is moved, changed or deleted, and each copy keeps its own rating, tags, collections and reading place.

## In the library

- Next and previous gallery in the reader pass a group once, and Random and Shuffle draw it as one.
- **The details panel** lists the copies under the tags (**One of N copies**), each with **Read**, so another translation is one click away.
- A search that only another copy matches shows that copy: `language:japanese` finds a Japanese copy even when the English one opens.
- When the first copy is hidden or marked for deletion, the next one stands for the group.
- **View → Show every copy of a group** lists each copy by itself. `internal:grouped` in the search finds the galleries in groups.

## Making groups

- **From a selection** in the library: right-click → **Group galleries**, or **Group these** in the panel on the right (Ctrl+G).
- **Dupe Checker → Gallery groups → Suggested** lists galleries that look like versions of one another: the same title by the same artist or circle, with about as many pages, in another language, by another translator or in another edition. **Group these** (G) groups a row by the ranking; **Group, this first** (or the copy's number) groups it with that copy first. **Leave out** drops one copy from the row, and **Not the same gallery** (Q) the whole row, for good. Pick several rows and right-click to do them together.
- **In Duplicate galleries**, and in Compare side by side there: **Group these** (G) keeps every copy, as one. Grouped copies are no longer duplicates or newer versions of one another, and lose those markers. G does the same on a duplicate group in AI check.

Grouping a gallery that is in a group already adds the others to that group. A newer version that takes an older copy's place takes its place in the group too.

## Which copy opens

- **For every group**: Settings → Library → **Gallery groups** is a ranked list, at first English, Japanese, uncensored or decensored, the most pages. The first line that tells two copies apart decides. Move lines up and down, remove them, and add languages, translators and other rules. A copy with no language tag counts as Japanese, as on E-Hentai.
- **For one group**: **Put first** and **Move up** (in the details panel, or Dupe Checker → Gallery groups → **Groups**, where a number puts that copy first) give it an order of its own, whatever Settings say. **Rank as Settings say** drops that order.
- **Translators** are read from the gallery's name, as E-Hentai has no tag for them. Where the name doesn't say or was read wrong, **Translator** sets it; it is kept as a tag, `translator:name`, which the search finds.

**Take out** takes one copy out of its group and **Ungroup** ends the group. All of it is in Tools → Undo, and groups go with a library export.

# Doubled pages {#doubles}

The **Doubled pages** tab of the **Dupe Checker** lists galleries with their pages in them twice. That usually means two copies of a download merged into one folder: a gallery whose files were renamed on the site (long names shortened, say), unpacked over the old copy. Besides showing every page twice, it throws off the lookup, which compares page counts.

## How they are found

- In three steps, each shown as soon as it is done and kept for the next launch. The **Checked** column says what was found, not whether to remove anything. **Same size**: pages of exactly the same file size within one gallery, straight from the index, listed at once. **Partly the same**: the start, middle and end of those files are the same, which clears most pictures that only share a size (a CG set's variants with other text or another expression). **Identical files**: the whole files are byte-for-byte the same.
- Copies can be removed once they are identical files. Identical files can still be a set that repeats a picture on purpose: the details say which way it looks, but that is a guess from names and times, so look before removing. Folders that are offline are checked when they are back.
- **Sets that repeat pictures on purpose** are kept apart: a CG set holding JP, EN and textless versions repeats every frame without text. When the copies share one naming scheme (`012.jpg` and `045.jpg`), or differ only by a word like JP, EN or textless (`jp_012` and `en_012`, or `EN/` and `Textless/` folders), the gallery is marked **on purpose?**, left out of the count and of **Remove copies in all folders**, and listed only with **Show sets that repeat pictures on purpose**. Two merged downloads pair two naming schemes instead (`001 [Circle] Long name.jpg` and `001.jpg`).
- **Times** help too: each copy shows when it was saved. In a folder, copies saved at different times are two downloads merged even with one naming scheme; copies saved together (within 2 seconds) are a set's own repeats. (Pages inside an archive all carry the archive's time, so there it is the names alone.)
- **The site's page count** settles it for a linked gallery: as many pages on the site as here means the repeats are part of the gallery as uploaded (**as uploaded**), and the site having about the copies' worth fewer means two downloads merged. The **Site** column shows the count; it is kept whenever a gallery's metadata is read from its site.
- A gallery is listed when at least three pages, or a quarter of it, are identical copies. A blank page or two that match do not count.
- The list is made again after every scan. **Look again** checks right away.
- **Doubled pages** in the library's right-click menu checks the chosen galleries now and shows only them, listed with any copies at all (the full list needs 3 or a quarter of a gallery). One that is still not listed says why: no two pages the same size, compared and found different, too few copies, marked Not doubled, or not checked yet. **Show every gallery** goes back to the full list. (**Duplicate galleries** beside it looks for galleries kept twice.)
- It also compares the **pictures** of the chosen galleries, for copies that are not the same files: pages a site re-saved, resized or converted. Look-alike pages (a perceptual hash of each, from its thumbnail when there is one) are marked **look alike**; they are kept when they find more copies than the exact check. Check each set side by side before removing them; **Remove copies, keep largest files** usually keeps the better one. This only runs when you ask: it reads every page of those galleries.

## Fixing one

- Select a gallery to see its sets of copies, with their file names. Hover a set to see its pictures; click it to compare them side by side, over every page of the gallery as thumbnails: the set has a bold outline, the other copies a faint one, and clicking one of those moves to its set. **Previous set** and **Next set** step through them; **Back to the list** (or Esc) returns. (Only here: the reader marks nothing.)
- **Full resolution** (beside the set's buttons) shows the compared pages read from their files at full size instead of from the thumbnails. They are kept in memory only while shown and never added to the thumbnail cache. (The page thumbnails below are the usual ones.)
- Click a column heading to sort the list by it, again to turn the order round; drag the edge between two headings to make a column wider or narrower. The list keeps its widths and order.
- **Remove copies…** asks in a window first, with how many files go, and its buttons wait for you to tick **Yes, remove the copies**. They say which copy of each picture stays: **Remove copies, keep shorter names**, longer names, oldest files, newest files (by the time each file was saved, read from the disk at that moment) or largest files. It keeps one file of each picture and removes the others. Only files that are byte-for-byte the same as the one kept are removed: pages the same size but different pictures stay.
- Removed files go to the Recycle Bin, or on a network share as the delete queue does (see [Tools](#tools)).
- A rescan follows. If the gallery is not linked yet, it is searched again with its right page count.
- **Remove copies in all folders** does the same for every folder gallery whose copies are identical files and that looks like two merged downloads. The same window asks first.
- Pages inside an archive are not changed: unpack it first (**Tools → Pack**), or fix it by hand with **Open folder**.
- **Not doubled** takes a gallery off the list until its files change.

See also: [Library](#library), [The Lookup view](#lookup-view)

# Tools {#tools}

**Tools** (**F9**) holds the jobs that work on many galleries at once. Several also act on just the selected galleries, from the right-click menu. They are listed down the left, as the pages of Settings are, with the same search box ([Settings](#settings)) above them; **Activity log**, **Setup wizard** and **Help** are at the bottom of that list.

Duplicate galleries, doubled pages and newer versions have their own view: see [Dupe Checker](#dupes) and [Newer versions](#versions).

## Undo

Every change you make by hand, newest first, each with **Undo**: tags, ratings, favorites, read or unread, titles, covers, collections (adding, removing, creating, deleting), the lookup's decisions (accepting a match, linking or unlinking, skipping, searching again, taking off the lookup), marking for deletion, Dupe Checker decisions, and changes on disk (renaming, moving out of the inbox, packing and unpacking). Deleting galleries is the one thing that can't be undone.

- **Undo** puts things back exactly as they were before that change: files are moved, renamed or packed back, and the galleries' tags, links, collections and the rest return to their earlier state.
- **Ctrl+Z** takes back the last change you made by hand, in every view and in the reader; press it again for the one before. The message at the bottom left says what was undone. In the Dupe Checker, the group or pair it brings back is picked again. It passes over what PandEH does by itself (your rating and tags moved when a newer version is downloaded, say): those are undone in this list. It asks first when the change was made before PandEH was started, or when files have to be moved or renamed back. In a text box, Ctrl+Z undoes typing as usual. There is no redo.
- A change can't be undone while a later change to the same galleries stands: undo the later one first.
- Click a change to pick it, Ctrl+click or Shift+click to pick more, and right-click for **Undo** (the picked ones, newest first), **Select the galleries in the library** and **Copy as text**.
- **Keep the last** sets how many changes are kept (500 at first); the line beside it says how much space they take.
- **Pairs never shown again** lists galleries marked not duplicates, not versions or as a chapter of each other, older ones too: **Pair again** shows them at the next search.
- The command-line tool does the same: `peh --db <library.db> undo list`, `undo run <number>`, `undo pairs` and `undo unpair <a> <b>`.

## Delete queue

**Delete** marks a gallery for deletion; nothing is removed until you review the queue here and confirm: the button under the list deletes everything in it, **Delete** at a row's end only that gallery, and both ask first, saying where the files go. On a local drive galleries go to the Recycle Bin. On a network share, Windows can only delete them permanently, and the confirmation says so; alternatively, they can be moved to a hidden trash folder on the share that's emptied after 30 days. While marked, a gallery is left out of the online lookup (it stays waiting, not searched or read), is not offered as a match by the browser companion, and leaves the Doubled pages list; unmarking brings it back to all three. It still shows among Duplicate galleries, where it can be unmarked.

**Delete galleries that have waited in the queue for … days** (off unless turned on; 30 days at first) deletes them by itself, as the Delete button would, when PandEH starts and every hour after. A gallery open in the reader waits for the next check.

## Problems

Files are always opened by what they contain, so a picture with the wrong extension or a damaged file still shows. They're listed here as they're noticed while reading, and **Check every file for a wrong extension** looks through the library (or the selection) at once. It runs on its own, so the library and the other tools stay usable meanwhile; **Stop** ends it early, keeping what it found. **Rename file** gives a file its real extension, and **Repair** saves the readable part of a damaged image as a clean file, keeping the original beside it as `.bak`. Both are opt-in. When a file's right name is another file's already (most likely the same page twice, `001.jpg` and `001.png`), it can't be renamed: it's listed as **name is taken** instead, with **Delete file** to remove that wrongly named copy, after asking (to the Recycle Bin, or as the delete queue does on a network share), and rescan.

To fix many at once, **Fix all** renames and repairs every file listed, and **Dismiss all** takes them off the list without touching the files. Pick rows first (click, Ctrl or Shift for more; Esc clears) and the buttons act on just those, which right-click also offers along with Read and selecting the galleries in the library. Pages inside a .zip or .cbz are checked and fixed too: the archive is written again beside itself with the new names (the pages are copied as they are, nothing is recompressed), read back in full, and only then put in place of the original, keeping its date. A page whose right name is already taken in the archive is left as it is. Damaged pages inside an archive can't be repaired there; unpack the gallery first. Any that couldn't be fixed are named in the activity log.

**Check page order** looks for galleries PandEH downloaded image by image whose pages show in the wrong order: up to version 1.1.1 their files weren't numbered when the site's names don't sort in page order. **Fix page order** then puts the page number in front of each file's name (`01_005.jpg`, as in the site's own archives). No page is missing or downloaded again: each archive is written again with the new names and checked, as above. The place you stopped reading and the cover you picked move along with their pages. **Stop** ends it after the gallery it is at, and Tools → Undo takes it back.

## Pack / unpack

Packing turns a folder of images into one uncompressed archive: one file to open per gallery instead of one per page, which helps most on network shares. Unpacking turns it back into a folder. The gallery keeps its tags and progress either way.

**Packing makes** sets the kind of archive: **like the gallery's site** (the default: .zip for galleries from E-Hentai, ExHentai, chaika and HentaiNexus, whose archive downloads are .zip, and .cbz for Koakuma and galleries linked to no site), or always **.cbz** or **.zip**. The two are the same inside; only the name differs.

In the library's right-click menu it is **Pack gallery** for a folder and **Unpack gallery** for an archive. A selection with both asks whether to pack the folders, unpack the archives, or both.

The archive gets its folder's date, and a folder the date of its archive, so the Dupe Checker and **Date added** show the same as before.

A long run can be left alone, and the galleries already done open as usual meanwhile:

- **Stop** ends it at once. The gallery being worked on stays as it was; the ones already done are kept.
- If a network drive goes away (its server restarts, or the computer comes back from hibernation), PandEH waits until it is back and carries on.
- The computer doesn't go to sleep by itself until it is done. Putting it to sleep or hibernating it yourself still works.
- Tools → Undo turns back all that was done as one change, also when PandEH was closed or the power went out in the middle.
- **Pack the whole library** leaves out galleries with videos, as videos play only from a folder.

Before an original is deleted, it's checked against what replaced it: the copy must still be there and hold every file, unchanged. Originals wait in the **holding area** until then.

## Backup & export

- **Export library** writes all tags, favorites, ratings and progress to one JSON file, matched to galleries by contents, so it can be imported on another computer. It also holds your tag highlights, the library folders and the settings (not sign-ins, the browser companion's key or the lock password), for setting up another computer from it in the setup wizard. The limits for downloading newer versions by itself are among them, but it stays off there until you turn it on, as it can spend GP.
- **Automatic backups** are such exports, made when PandEH starts if the last one is a week old (or as many days as you set; 0 is off), the latest 10 kept. They go in the data folder, or in a folder you choose with **Set Alternate Folder** (here, or Settings → Tools): on another drive, they are still there if this one fails. A first one is saved there right away, and those made before stay where they are. When the folder can't be reached, the backup is saved in the data folder instead and the status bar says so. **Import library** reads them.
- **Import library** reads such a file back. It only adds: a tagset you already use gets the tags it lacks, and the ones it has stay as they are. **Export the selection's data** writes just the selected galleries.
- **Export with metadata** writes copies of the selected galleries, as folders or .cbz, with `ComicInfo.xml` and `info.json` inside. The originals aren't touched.

## Statistics

The library at a glance: galleries, pages, size on disk, artists, favorites and pages read, with a bar of how much is finished, in progress and unread.

- **Galleries added per month** draws every month, empty ones included, with the years along the bottom; point at a month and its count shows under the chart. **Total** shows the library's size over time instead. A gallery's date added is its folder's date when it was first found (a rescan moves it back if the folder's date is set earlier). Dates before July 2005 aren't drawn, since they're almost always a broken folder date; a line under the chart counts them.
- **Pages read per day** covers the last 60 days; point at a day and its pages show under the chart.
- **Most read**: click a title to open it. **Most used tags**: click a tag to search the library for it.


**Gone from disk** counts galleries whose folder or archive was deleted or moved outside PandEH (what PandEH deletes itself leaves nothing behind). They stay in the index in case they come back, so their tags, rating and progress are not lost, and they are not counted with the rest. **Forget the ones without your data** removes those that hold nothing of yours: no rating, favorite, reading progress, tags you added, collections, site links or edited title.

## Benchmark

How fast PandEH runs on this computer, for a quick check. It lists the library's size, the graphics card drawing the window, the page cache in use and the last frame's work, and has two runs; each drives the app by itself for a little while, with Tools out of the way, then comes back here with a table of results. Each run's last results stay (with when it ran) until that run is done again, also after a restart; **Copy** puts them on the clipboard as Markdown text.

- **Run all** does both, one after the other (about a minute).
- **Library scrolling** sweeps the whole list in the thumbnail view for 20 seconds, then jumps to 8 random spots: frame times, slow frames, and covers still blank.
- **Reader** opens 10 random galleries from the list and turns their pages: time to the first page, to the next gallery, and per page turn, and whether anything outside those galleries was read from disk.
  Below it, where the time to a first page goes (waiting, reading the file, decoding, drawing), and the slowest pages with their size and format.

## Problem reports

When something goes wrong, **Copy a problem report** (in the **Activity log**, which a click on the status bar opens) puts what is needed to work out why on the clipboard, to paste into a message: PandEH's version, the library's size, each lookup site's queue and any stop with its message, downloads by state, the settings, and the log's last 300 lines. Sign-ins and keys are left out, and your Windows user folder is written as `%USERPROFILE%`. Nothing is sent anywhere: it is only copied.

**Anonymize gallery data**, beside the button (on unless turned off), makes the report fit to be seen by others: titles, artists, tags, searches, links, folders and file names are replaced with labels.

- `[gallery #1234]` is a gallery of yours, by its number in PandEH. The number says nothing to anyone else; you find the gallery with `id:1234` in the search box, when someone asks what is special about it.
- `[text 3]`, `[path 4]` and `[ExHentai link 5]` are anything else, such as a title from a site or a search. The same thing has the same label wherever it comes again in that report.
- At the end, **What the names are like** says roughly how long a name is, which scripts it is written in, and its unusual characters. The words themselves are never given.
- When PandEH crashed by cutting a text in the middle of a character, that one character is named, and so is the gallery it was working on, by its number.

It works the safe way round: only PandEH's own wording, the names of the sites, small numbers and places in its code are kept, and anything else gets a label, so an unusual message may lose a word too many. **Copy all** follows it too, without the part at the end. It covers what is copied; the log file itself (**Open log folder**) keeps everything, so copy a report rather than sending that file.

If part of PandEH crashed the last time it ran, a notice says so when it starts next, with the same button. A session closed by Windows shutting down, or ended in Task Manager, is not a crash and is not mentioned.

See also: [Settings](#settings)

# Settings {#settings}

**Settings** in the top bar (**Ctrl+,**). Its pages are listed down the left, and the settings of the Downloads, Lookup, Dupe Checker and Tools views are there too, as well as in those views: **General** (links, titles, small text, startup, graphics card, privacy), **Library** (with **Library folders**), **Reader** (with the neural upscalers), **Browser** (the browser companion), **Downloads**, **Lookup**, **Dupe Checker** (renamed files, page size and full resolution side by side), **Tools** (the delete queue on network shares, how many changes Undo keeps, the pack format, automatic backups, and turning on [AI check](#ai)), **Data** (the data folder, the page cache, and the **Activity log**, which shows what PandEH is doing and has done and is also written to a log file) and **Shortcuts** (every key; also **Shift+F1** in a window of its own). **Remove data**, at the bottom apart from the rest, removes PandEH's own files.

**Search**, above the pages (**Ctrl+F** or **/** while the window is open), finds a setting, tool or keyboard shortcut in both Settings and Tools, by its name or by other words for it: "tray", "gpu" or "backup folder", say. **↑ ↓** and **Enter**, or a click, open its page with it lit for a moment. One that shows only once something else is switched on opens the part it belongs to.

## Links

Which browser opens links from PandEH.

## Titles

What gallery titles show besides the title itself: event, circle, artist, parody, language and extras. Only what's shown changes; folders and files are never renamed. Sorting by title follows what's shown. **N** switches between this and the full name. **Japanese title, when the site has one** shows the Japanese title from the gallery's site (E-Hentai, Koakuma) in place of the folder name's, with the chosen parts taken from it; galleries without one keep their usual title. It stays as chosen when **N** switches.

**Small text**: the smallest text (the path under a gallery's title, notes, counts on tiles) is hard to read on large, sharp screens. **Automatic** (the default) makes it 2 points larger on a monitor 1440 pixels tall or more, and normal below, following the monitor the window is on; **Normal**, **+1** and **+2** set it yourself. Buttons and other text keep their size.

## Browser companion

Installing the userscript, and which browser has it. See [Browser companion](#companion).

## When PandEH starts

- **Remember your place** (off at first): what PandEH goes back to when it starts. **Library position and filters only** brings back the library as you left it: the search, filters, collection or folder, the selected gallery and how far it was scrolled. **Everything** also reopens the view that was open (Lookup, Downloads, the Dupe Checker or AI check) and the gallery you were reading, at its page and in fullscreen if it was. It is kept every few seconds, so it survives a crash or a power cut too. A gallery deleted since is not opened, and a launch password is asked for before any of it shows. **No** forgets it.
- **Carry on with the online lookup**: a lookup still running at close starts again once the startup scan is done.
- **Carry on with unfinished downloads**: downloads running or waiting at close carry on; off, they wait paused.
- **Show what's new after an update**: the first start of a new version opens Help on the **Changelog** (below About PandEH in the contents), with the versions since the one you ran before marked **New**. **Changelog** beside it opens that page at any time.
- **Look for new versions of PandEH once a day** (off until you tick it) asks GitHub for the newest release; **Look now** asks at once. A new version shows as **Update to …** in the top bar, with what's new in it. **Download and install** gets the release, checks that it's the file GitHub lists (its SHA-256) and puts its `pandeh.exe` in the place of yours; it runs from the next start, or with **Restart now**. The version before is kept beside it as `pandeh.exe.old` until the new one has started. Nothing is downloaded or replaced without that click, and nothing else in the folder is touched. A PandEH you built yourself is told of new versions but not replaced.

The two that carry on and what's new are on unless you switch them off.

**Graphics card** (used from the next start) lists the computer's cards by name. **Automatic** (with the name of the card it stands for) draws with the card your main monitor is plugged into, which is the integrated graphics on most laptops and the dedicated card on a desktop whose monitor is connected to it. Drawing on the other card makes every frame be copied across to the monitor's card, which can cost more than the drawing itself (an animated GIF especially). Pick a card by name to choose one yourself, for instance if you read on a second monitor connected to the other card.

## Notifications

For when PandEH is not in front and something happens. Rescans and other routine work never count.

- **Flash the taskbar button** (on unless you switch it off): until you come back. A ban or a stopped lookup flashes the window too.
- **Show a Windows notification** (off unless you switch it on): in the corner of the screen and in Windows' notification list, with **Test** to see one. Windows shows them from an icon in the notification area by the clock, which PandEH adds with the first one and removes when it closes; nothing is written to the registry. They leave out gallery names, and Windows' Do not disturb holds them back. **With a sound** can be turned off, so that it only shows.

**Notify about** picks what those two are for:

- **Downloads you added**: once they have finished or failed, in one notification with how many of each, however many there were. It waits until none has ended for a while (2 minutes unless you change it, at most 60; 0 is as soon as none is left in the list), so downloads that end faster than you add the next are still said together.
- **Newer versions downloaded by themselves** (off unless you switch it on): those that **Download newer versions by itself** gets. They come one after another, sometimes hundreds. Switched on, they are gathered in the same way.
- **The online lookup finishing**: its queue is finished (after a minute or more of work), or it stops for the day.
- **Bans and stops**: a site stops the lookup or the downloads with a ban (said at once), a ban has ended, the lookup failed, or Koakuma's API key needs renewing.

Either way the status bar at the bottom says what it was about, kept until you have been back for a few seconds.

The left of the status bar is for what you started (a rescan, a lookup, a download, a tool), how it ended, and anything that went wrong. The **✖** before a message or warning clears it, and so does opening the activity log, where it stays. What PandEH does by itself is the **Background** state on the right, beside the lookup's sites: **running**, **paused** (you paused the lookup, downloads go first, today's share of requests is used up, or it goes on in a few minutes), **stopped** (a site stopped the lookup, or downloading newer versions needs a look) or **idle**. Hover over it for what is going on and how much is left. That covers the rescans in the background, covers, newer versions, and what the lookup reads with an empty queue. Everything is still written to the activity log.

## Closing the window

**Keep running in the notification area** (off unless you switch it on): closing the window hides it instead of quitting, and downloads, the online lookup and its schedule carry on, as do the notifications above. PandEH's icon by the clock stays while it runs:

- **Click it** (or a notification from it) to open the window again.
- **Right-click it** for **Open PandEH**, **Pause the online lookup** (while it runs) and **Quit PandEH**, which closes it as the close button otherwise would.
- **Quit** at the right end of the top bar does the same from the window.

The first time, a notification says PandEH is still running there. A reader open in its own window closes with the main one. Only on Windows.

PandEH runs once: starting it again (from the Start menu or its shortcut) brings the running window forward, from the notification area too, rather than opening a second copy.

## Privacy

Blur thumbnails, the panic key and the launch password. See [Privacy](#privacy).

## Reader

The reader's defaults: fit, page layout, resampling filter, upscaler, right-to-left, page strip, progress bar, what mouse clicks on the page do, how many pages PgDn/PgUp skip, and slideshow timing.

## Neural upscalers

Install or remove the upscaler programs, how long upscaled pages are kept, whether only the page on screen is upscaled (on: less work; off: the whole gallery is upscaled ahead), noise reduction, extra quality, and how long to wait on a page.

## Library

Moving finished galleries out of the inbox, what Random and Shuffle pick from (unread only, favor higher ratings, skip recently opened), and how often the library is rescanned in the background (0 is off). Change notifications are unreliable on network shares, so a periodic rescan catches what they miss.

**Ignore file sizes** is for a library mostly of scraped images rather than archives, whose sizes say little: galleries are then not compared with their size on the site (no `internal:smaller than on site`, no orange size in the details panel), and Archive Download of a gallery you have is held for you to decide, as for any other.

## Local page cache

Keeps recently read pages from network shares on this computer, so reopening a gallery never waits for the share. Set a size limit, or clear it. **Prefetch the current list** and **Prefetch the inbox** copy galleries into it ahead of time, for reading while the share is slow or away.

## Memory

The pages you read stay in memory, up to about 670 MB, so turning back to them is instant. With **Free memory when not reading** (on by default) they are let go 3 minutes after you close the reader, or 10 seconds after the window is minimized or closed to the notification area. Opening one of those galleries again then reads its pages again, from the page cache if they are there. A gallery left open in a minimized window keeps the pages around the one you are on. Below the setting is what PandEH holds now: pages, and graphics memory with the thumbnails' part of it.

# Privacy {#privacy}

- **Launch password**: asked for before anything is shown. It gates the app only; it doesn't encrypt your library or the index.
- **Panic key** (**F12**): hides the window at once.
- **Blur thumbnails** (**Ctrl+B**).
- **Recent files**: nothing PandEH picks or opens is added to Windows' Recent items. Its file dialogs are told not to, and videos go straight to your player instead of through Windows. Your player may keep its own history.
- **Sign-ins** are kept in Windows Credential Manager and sent only to their own site.
- **Offline by default**: no telemetry. The network is used only by what you switch on or start: the lookup, downloads, the AI check, installing an upscaler, and looking for a new version of PandEH (off until you turn it on; it asks GitHub for the newest release, and nothing about you or your library goes along).
- **Your files**: nothing is written into your gallery folders except by tools you run yourself (delete, rename, pack and unpack, fix and repair). Tags and progress live in the index.

# Image formats {#formats}

JPEG, PNG, GIF, WebP, BMP, TIFF, TGA, ICO, JPEG XL and PSD are opened by PandEH itself.

**AVIF** and **HEIC** are opened by Windows, once Microsoft's free extensions are installed from the Microsoft Store: **HEIF Image Extensions**, plus **AV1 Video Extension** for AVIF or **HEVC Video Extensions** for HEIC. Without them, those pages say what to install.

Files are recognized by their contents, never their extension, so a PNG named .jpg simply opens. A damaged image shows whatever part can be read and is marked as damaged; see Tools → Problems.

Videos (.mp4, .webm, .mkv, .mov) count as pages and open in your default player.

# Where your data lives {#data}

The index, thumbnails, settings, backups, logs and the page cache live in `%LOCALAPPDATA%\PandEH`. Nothing is written to the registry.

**Moving it**: Settings → **Data folder** shows where it is and on what kind of drive (a hard disk is pointed out: an SSD makes the library, searching and thumbnails a good deal faster). **Move** chooses another folder; everything moves there when PandEH starts next (**Restart now** does that at once), and it is found there from then on. **Back to the standard folder** returns it. A `PANDEH_DATA` environment variable, when set, decides instead.

**Portable mode**: an empty file named `portable` beside `pandeh.exe` keeps all of it in a `data` folder there instead, so PandEH can live on a USB or second drive. Library folders can be pointed at a different place on each computer.

**The page cache** keeps pages read from slow drives on this computer: in **Library folders**, each folder says whether its pages are cached. **Automatic** caches folders on a network share or a hard disk, not on an SSD; **Always** and **Never** decide for it. The kind of drive each folder is on is shown beside it.

Sign-ins and the AI check's API key are always in Windows Credential Manager, also in portable mode: every copy of PandEH on the same Windows account shares them, and they don't travel with a portable copy to another computer. To move your tags and progress to another computer, use Tools → Backup & export.

**Removing PandEH**: there is nothing to uninstall. **Settings → Remove PandEH's data** (always the last setting) deletes the data folder (the database, thumbnails, page cache, logs, backups, upscalers), the saved sign-ins, the AI check's API key and the note of where the data folder is, after you type "remove"; it offers to export your tags and progress first. PandEH closes and the data goes once it has; then delete pandeh.exe yourself. Other copies of PandEH on the same Windows account lose the sign-ins and the key too, so to remove only a portable copy, delete its folder instead. Library folders and galleries are never touched, and it refuses outright when the data folder and a library folder overlap.

**Keep the inbox prefetched** (under Local page cache) prefetches the inbox's galleries after every scan, newest first. When the inbox is bigger than the cache, the newest that fit in three quarters of it are kept, so there is room left for everything else.

# Keyboard {#keyboard}

Every key can be changed: **Shift+F1** (or Settings → Keyboard shortcuts…) lists them all and rebinds any of them. These are the defaults; they follow IrfanView where it has an equivalent.

## Anywhere

- **F1** Help · **Shift+F1** keyboard shortcuts · **F9** Tools · **F12** hide the window
- **S** favorite · **0–5** rating · **N** full names · **Ctrl+B** blur thumbnails
- **Ctrl+M** random gallery · **Ctrl+Shift+M** shuffle mode · **Delete** mark for deletion · **Shift+H** hide or unhide

## Library

- **Arrows**, **Home**/**End**, **PgUp**/**PgDn** move · **Enter** opens
- **Shift+arrows**, **Space**, **Ctrl+A** select
- **Ctrl+F** or **/** search · **I** details · **Shift+I** sidebar · **F2** edit title · **V** next view
- **Ctrl+L** Lookup · **Ctrl+D** Downloads · **Ctrl+Shift+D** Dupe Checker · **Ctrl+,** Settings · **F5** rescan
- **Ctrl+T** add a tag · **Ctrl+Shift+T** tag manager · **Ctrl+Z** undo the last change

## Reader

- **Right**/**Space** next page · **Left**/**Backspace** previous · **Home**/**End**
- **PgDn**/**PgUp** skip 10 pages · **Shift+PgDn** halfway · **Shift+PgUp** a third
- **Ctrl+Right**/**Ctrl+Left** next or previous gallery · **Esc** back · **Enter** fullscreen
- In Lookup, Downloads, the Dupe Checker and AI check, **Esc** goes back one step, once it has nothing of its own to do there (rows picked are let go, a side-by-side compare or a question closed, first): to the view you came from, and from there to the library. A compare opened from AI check goes back to AI check when it closes, by Esc or by deciding the group, and the Dupe Checker's Back button says so.
- **F**/**W**/**H** fit screen, width, height · **Ctrl+H** original size · **+**/**-** zoom
- **P**/**D**/**C** single, double, continuous · **R** right-to-left
- **T** page strip · **A** page thumbnails · **G** go to page · **Shift+A** slideshow

## Lookup view

- **↑ ↓** move · **← →** look at the other candidates · **1–9** accept that one · **Enter** accept the one shown · **Q** none of these · **N** paste the right link
- **Ctrl+click**, **Shift+click**, **Shift+↑ ↓**, **Ctrl+A** pick several · **Esc** let go

## Dupe Checker

- **↑ ↓** move · **Enter** compare side by side · **← →** the previous and next there · **Esc** back
- Duplicate galleries: **1–9** keep that copy · **Ctrl+1–9** hide it · **Q** not duplicates
- Newer versions: **1–9** keep that copy (**1** the newest), or **1** mark as chapter · **Ctrl+1–9** hide it · **Q** not versions, or not related
