# Changelog

All notable changes to FindForge are listed here, newest first.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the version numbers follow [Semantic Versioning](https://semver.org/).

## [1.5.1] - 2026-12-23

### Fixed

- **FindForge closed by itself right after starting when the PC had been on for less than an hour**, for example when it starts together with Windows. A timer for the star ratings was set to one hour before now, a moment before the PC was switched on, which Windows' clock cannot express.

## [1.5.0] - 2026-12-23

### Added

- **Drives are noticed as they come and go.** A USB drive that you plug in while FindForge is running is indexed within a few seconds (when removable drives are switched on in Settings), and the files of a drive you unplug leave the results. Before, this took a restart.
- **Your selection survives a rescan.** When a drive is scanned again, the selected files (up to 500) and the focused file are found again by their path.

### Fixed

- **An action could reach the wrong file.** After a drive was scanned again, or after a file was deleted and a new one took its place in the index, a selection made before could stand for other files for a moment, so Delete, Rename or Open could act on a file you had not chosen. A result now belongs to one file for good: if that file is gone, nothing happens.
- With more than 50,000 files selected, a new search with fewer results selected all of those results. Now only files that were selected before stay selected.
- **Delete could remove files for good without asking** on drives that have no Recycle Bin (network folders, many USB drives) or for files too large for it. Windows now asks first.
- **Settings are no longer lost when their file is damaged.** Everything that can still be read (bookmarks and filters included) is kept, the damaged file is saved as `settings.damaged.json`, and FindForge says so. Settings are also written in one step, so a crash or a full disk cannot leave half a file.
- **Enter pressed right after typing** opened the first result of the previous search. It now waits for the results of what you typed, in the main window and in the quick search popup.
- Del, Enter, the arrow keys and Ctrl+A acted on the results while you were typing in the Size box or had the Sort dialog open. Esc now closes these first and leaves the search alone.
- A new main-window hotkey typed in Settings was not taken over when the text was not a valid hotkey for a moment while typing.
- The preview pane downloaded OneDrive files that are kept online only. It now shows a cached thumbnail or a note instead.
- Cancelling a delete in the Explorer menu hid the file from the results on drives without live updates. Renaming on such drives now shows the new name at once.
- “Remember this limit” (Size) was switched off when the limit was removed with ✕.
- The tray icon comes back after File Explorer restarts.
- Quick search popup: Ctrl+Shift+Tab goes back a tab instead of forward, and Rename, which did nothing there, is no longer offered in its right-click menu.
- A folder that lies inside another indexed folder was indexed twice when it had been added first.
- An old “the last rescan failed” note stayed on the Index page after a later scan had worked.
- A network or DVD drive that does not answer no longer holds up FindForge, and a failed export no longer destroys the older file of the same name.

## [1.4.0] - 2026-12-21

### Added

Everything in this release is **off until you turn it on**, in the new **Settings › Windows integration** page. Each switch says in plain words what it does and what it changes on the PC; all of it is per user (no administrator rights), and **Remove all integration** (or the uninstaller, or `FindForge.exe --remove-integration`) takes it all out again.

- **Quick search popup.** A small, borderless search window next to the taskbar, opened from anywhere with a key combination (suggested: **Ctrl+Alt+Space**; pick your own with **Record** or by typing it). Type and the results come from the same live index, on a search thread of its own, so the main window's search is left as it was. Tabs narrow it to **All, Files, Folders, Documents, Pictures, Videos, Audio or Programs** (Ctrl+Tab, or Ctrl+1…8). **Enter** opens, **Ctrl+Enter** or **Ctrl+Shift+E** shows the item in its folder, a **right-click** gives the Explorer menu, double-click opens, and **Esc** or a click elsewhere closes it. Results show the Windows icon, the name, the folder, the size and the date; right-to-left names are drawn joined. The **Open in FindForge** button carries the search over to the main window. The popup sits against the taskbar of the screen the mouse is on, wherever that taskbar is (bottom, top, left or right, also auto-hidden), lines up with the taskbar button it was opened from, is scaled for that screen's DPI, and can be resized from the corner away from the taskbar; the size is remembered.
- **The popup opens fast.** When FindForge runs in the tray, its own window is given the popup's shape and place while still hidden and then shown: no new window and no new drawing context are made. Closing it gives the main window back its size, place and state.
- **Hotkey checks.** The key combination is checked against the shortcuts Windows keeps for itself (Win+letter, Win+Alt+R and others, Alt+Space, Alt+F4…), combinations that usually get in the way (Ctrl+Alt+letter types characters through AltGr on many keyboard layouts, Ctrl+letter, Alt+letter, Ctrl+Space…) and FindForge's own main-window hotkey. **Check if it is free** asks Windows whether another running program holds it.
- **Taskbar button.** **Add to Start menu** creates “FindForge Quick Search” in your Start menu; right-click it in Start › **Pin to taskbar** for a button that opens the popup. FindForge never pins anything itself. The shortcut has an application ID of its own, so a pinned button stays separate from FindForge's window button. It runs `FindForge.exe --popup`, which hands the request to the running FindForge (or starts one).
- **“Search with FindForge” in File Explorer.** An optional item in the right-click menu of folders, drives and the empty space in a folder window: the popup opens searching only that folder (shown as a chip; click it to search everywhere). On Windows 11 it is under “Show more options”.
- **Search the open folder.** Optionally, pressing the popup's key while File Explorer is in front searches only the folder that window shows (active tab), read through the shell's documented list of open folder windows.
- **Open FindForge instead of Windows search (experimental).** When you press Win+S, or open Start and start typing, Windows search closes and the popup opens with what you typed. FindForge only watches which window is in front; just while Start or Windows search is open, it reads the keyboard, keeps the typed keys back and types them again into the popup. Keys with Ctrl, Alt or Win pass through and leave Start alone; if the popup does not get the keyboard within 1.5 seconds the keys are given back, so nothing typed is lost. No system setting is changed and no program is modified.
- **First start:** a one-time, dismissable note offers these options. Nothing is turned on by it.
- Command line: `--popup [--in <folder>]` and `--remove-integration`.

### Changed

- Settings has two pages: **General** and **Windows integration**. The hotkey, tray, start-with-Windows and administrator settings moved to the new page. “Start with Windows” starts hidden in the tray, ready for the popup.
- The uninstaller also removes the Explorer menu item and the launcher shortcut.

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
