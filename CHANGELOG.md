# Changelog

All notable changes to FindForge are listed here, newest first.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the version numbers follow [Semantic Versioning](https://semver.org/).

## [1.3.1] - 2026-12-20

### Added

- **The sidebar can be unpinned.** It stays pinned open by default. Unpin it with the pin at the bottom of the sidebar, the ☰ button at the top left, View › Unpin the sidebar, Settings › Appearance › Pin the sidebar, or **Ctrl+Shift+B**: it folds to a 52-point strip of icons and the results use the room. Clicking an icon on the strip goes straight to that page; resting the mouse on the strip (or clicking ›) slides the full sidebar out over the results, and it folds away again when the mouse leaves, a page is picked or Esc is pressed. The choice is remembered. Works in the dark and light themes.
- **Show in folder**: right-click a result › **Show in folder** (a new item at the top of the Explorer menu), the ⋯ menu, the preview pane, **Ctrl+Shift+E** or Ctrl+Enter opens File Explorer at the folder with the item selected. Several selected items in one folder are all selected in one Explorer window; items in different folders open one window per folder (up to eight, with a note about the rest); a folder is shown selected in its parent, a drive in This PC. It uses the Windows shell (`SHOpenFolderAndSelectItems` with `ILCreateFromPathW`, then `SHParseDisplayName`, then the short form of very long paths), never an `explorer /select,` command line, so odd names (quotes, commas, leading dashes), Unicode names and long paths are safe. The demo never opens Explorer: it says what would be shown. In the demo, the right-click menu is FindForge's own list of actions (with Show in folder) since the files are invented.
- **The full path on hover**, in every view (Details, List, Tiles, Content and the icon views): the name on the first line, the full path below it, wrapped at the backslashes (cut in the middle only beyond 640 characters), and the size (or “Folder”) and date modified. Right-to-left folder and file names are drawn by Windows, joined, and kept in path order. The tooltip is only drawn; its text is not logged or copied anywhere.

### Fixed

- A search made of thousands of `!` in a row could overflow the stack and close FindForge; a run of `!` is now read in one go (two cancel out).

### Changed

- “Open containing folder” is now called **Show in folder**, with Ctrl+Shift+E (Ctrl+Enter still works). Ctrl+B still adds a bookmark.
- Dependencies updated.

## [1.3.0] - 2026-12-20

### Added

- **Views, as in File Explorer**: Details (as before, still the default), List, Tiles, Content, and Small, Medium, Large and Extra large icons. Switch with the View button above the results, the ⋯ menu, a right-click on empty space, or Ctrl+Shift+1…8 (Explorer's keys). The choice is remembered.
- **Zoom with Ctrl+mouse wheel in every view**, in Explorer's order: Details → List → Small icons → Medium → Large → Extra large, with smooth sizes inside the icon range, and back again. Ctrl+Plus and Ctrl+Minus do the same, Ctrl+0 goes back to Details, and a zoom slider sits in the status bar. The item under the mouse stays where it is. The size is remembered.
- **Thumbnails from Windows**, the same ones File Explorer shows: video frames, photos (also HEIC, WebP and camera RAW when a codec is installed), PDF and Office pages, fonts. Files without a thumbnail, and folders, show their Shell icon at the right size. Thumbnails are made in the background on a few worker threads, only for the items on screen (what scrolls away is dropped from the queue), kept in a memory cache with a size cap, and made again when the live index sees the file change. Network folders are never touched for thumbnails, and files kept online (OneDrive placeholders, offline files) only show what Windows already has in its thumbnail cache, so nothing is downloaded. Switch them off in Settings › Results and history › Show thumbnails.
- **The preview pane shows the thumbnail of any file** that has one, large (768 pixels): videos, documents and every picture type. Pictures FindForge reads itself are still shown at full quality, now turned the way the camera's EXIF says. Videos also show their length and frame size, pictures their dimensions.
- The icon views handle a million results smoothly: only what is visible is laid out, read and given a thumbnail. Arrow keys, Home/End and Page Up/Down move in two dimensions; Ctrl/Shift multi-select, rubber-band selection on empty space, double-click, the right-click menu, dragging out, rename and ratings work in every view. Names wrap to two lines with an ellipsis, right-to-left names included. Tiles and Content show name, type, size, date and rating.
- **Sort by several columns**, for example rating, then size. Click a column header to sort by it (again to flip); **Shift+click** another header to add it as the next level (again to flip it), **Ctrl+Shift+click** to remove it. Headers show the direction and the level number. The **Sort by…** dialog (Sort button, ⋯ menu, right-click on empty space) lists the levels with their direction, up to five, to add, remove and reorder; it works in every view. In the search box: `sort:rating-desc,size-desc`. Every level is computed once before sorting, so it stays fast on big result sets; unrated files always come last in rating levels; ties end by name, then folder. The levels are remembered.
- **A size limit without typing syntax**: the Size button above the results offers ≥ 1 MB, ≥ 100 MB, ≥ 200 MB, ≥ 1 GB, or a custom minimum and maximum with a unit. It combines with the search and the filter, works on the sizes in the index (instant on millions of files), and shows as a removable chip (“≥ 200 MB ✕”). Folders stay visible unless you tick “Hide folders too”. “Remember this limit” keeps it for the next start (the chip shows it); otherwise it lasts until you close FindForge.
- **Help while you type**: suggestions for operators (`si` → `size:` with examples) and their values (sizes and units, ratings, date words, kinds, the extensions of the results, sort fields), taken with Tab or Enter. Operators are coloured softly in the search box.
- **Clear messages for terms that are wrong**: the bad part is underlined in red and explained right above the results (“size:abc — size: expects something like >10mb …”), and the rest of the search still runs. When nothing matches, FindForge lists the filters that are on and offers **Clear filters**.
- **Recent searches** under the search box when it is empty (on focus or Down arrow, or with the ▾ button), with Clear history; it follows Settings › Keep search history.
- Clicking an example in the syntax help adds it to what is typed.

### Fixed

- **Searching as you type could stall** when the results were sorted by rating (or the search used `rating:`): the list waited until the rating of every file was read, so it seemed not to follow the typing at all. Now the list updates at once with the ratings already known, while the rest are read in the background (with progress and Stop), and then settles.
- **Clearing the search box could leave the list empty** after such a search, because the empty search (all files) was waiting for all their ratings. Clearing now shows everything at once, also after a search with a syntax error, after `content:`, after nothing was found, and with the ✕ button, Backspace or Esc.
- With the preview pane open, a search with no results no longer leaves a grey strip next to the list.
- The build script no longer writes into the source folder (`docs/assets`); everything it makes stays in the build folder.

### Changed

- Dependencies updated.

## [1.2.0] - 2026-12-19

### Added

- **File ratings**, the star ratings File Explorer shows and writes (the Windows Rating property, stored in JPEG, TIFF, HEIC and camera RAW pictures, MP3, WMA, MP4 and M4A files, Office documents and more).
- **A Rating column** with stars. It is off by default: right-click a column header, or use the ⋯ menu, to show it. Ratings are read in the background for the rows on screen and remembered until a file changes; the change journal and the folder watcher tell FindForge when that happens.
- **Sort by rating**: five stars first, unrated files last, ties by name. The ratings of the whole result set are read in the background, with progress and a Stop button in the status bar. Only file types that can store a rating are read, so folders and other files cost nothing.
- **Search by rating**: `rating:5`, `rating:>=4`, `rating:3..5`, `rated:` for any rating, and `rating:none` or `rating:0` for none. The other words of the search narrow the results first, then only those files are read. Works on the command line too.
- **Set a rating**: right-click › Rating › 0 to 5 stars, on one file or many (also in the ⋯ menu). FindForge tells you when a file cannot store a rating, is read-only or is open in another program.
- **Keep ratings in the index** (Settings › Ratings): ratings in the folders you choose are read ahead of time at low priority, can be paused, and are kept between runs, so rating searches there are instant.
- The demo (`--demo`) shows invented ratings.

### Changed

- Dependencies updated.

## [1.1.0] - 2026-11-24

### Added

- **Look inside files.** Add `content:invoice` (or `content:"total due"`) to a search and FindForge opens the plain-text files that match the rest of the search and keeps the ones that contain the text. It only happens when you ask for it, so ordinary searches stay instant. It also works from the command line: `FindForge.exe -s "content:invoice ext:txt;csv"`.
- While files are being read the status bar says so, and afterwards it tells how many files were looked into and how many were skipped. The index keeps following your drives in the meantime.
- The preview pane marks the text that `content:` found.
- **Matches are highlighted in Kurdish, Arabic, Persian and Hebrew names**, just as in other names.
- **Open with…** in the actions menu (the ⋯ button), to pick the program a result opens in.
- The window remembers its size, and whether it was maximized, for the next start.

### Changed

- Searches that take more than a second show their time in seconds instead of thousands of milliseconds.
- Right-to-left names are no longer drawn again while you resize a column, unless they have to be cut shorter.
- The packaging script works with a build folder outside the project (`CARGO_TARGET_DIR`).

### Fixed

- **Kurdish and Arabic text typed in the search box is now shown joined and in the right order.** The caret, the selection and mouse clicks land on the right letters. The same goes for the rename box, the filter and bookmark boxes and the lists in Settings.

## [1.0.1] - 2026-11-17

### Fixed

- Names and paths in Kurdish, Arabic, Persian, Hebrew and other right-to-left scripts were drawn left to right with the letters apart. They are now drawn by Windows' own text engine: letters joined, and mixed names ordered the way File Explorer shows them, in the results, the path column and the preview pane.

## [1.0.0] - 2026-11-17

First release.

### Added

- A live index of every file and folder name on your drives, saved to disk so the next start is instant.
- Results while you type, with the matched part of each name highlighted; sortable columns and a column chooser.
- A search language: AND, OR, NOT, phrases, wildcards, regular expressions, and filters by extension, size, date, type, folder, drive, depth, name length, duplicates, empty folders and attributes.
- Ready-made filters (Audio, Video, Pictures, Documents, Compressed, Executables, Folders) and your own.
- Actions on results: open, open the containing folder, copy the file, name or path, rename, move to the Recycle Bin, properties, the Explorer right-click menu, and dragging results into other programs.
- A preview pane for pictures and text files.
- Bookmarks, search history, and export of the results to CSV or text.
- A global hotkey, a tray icon, start with Windows, and "keep running when the window is closed".
- A command line: `FindForge.exe -s "query"` prints results as paths or CSV.
- Two ways to index: a parallel walk of the folders with live updates (no administrator rights needed), and a faster read of the NTFS file table and change journal when run as administrator.
- Dark and light themes; an installer and a portable version.

[1.2.0]: https://github.com/zheerkhalid/findforge/releases/tag/v1.2.0
[1.1.0]: https://github.com/zheerkhalid/findforge/releases/tag/v1.1.0
[1.0.1]: https://github.com/zheerkhalid/findforge/releases/tag/v1.0.1
[1.0.0]: https://github.com/zheerkhalid/findforge/releases/tag/v1.0.0
