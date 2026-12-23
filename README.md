<div align="center">

<img src="docs/assets/findforge-icon.png" alt="FindForge logo" width="128" height="128" />

# FindForge

### Find any file by name, as you type.

An instant file search for Windows, written in **Rust**.
FindForge indexes the names of every file and folder on your drives, keeps the index up to date as files change, and shows results while you are still typing.

<p>
  <img alt="Platform" src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D6?style=for-the-badge&logo=windows11&logoColor=white" />
  <img alt="Rust" src="https://img.shields.io/badge/Rust-stable-B7410E?style=for-the-badge&logo=rust&logoColor=white" />
  <img alt="License" src="https://img.shields.io/badge/License-MIT-F5A623?style=for-the-badge" />
  <img alt="EXE size" src="https://img.shields.io/badge/EXE-7.2%20MB-F26B1D?style=for-the-badge" />
</p>

<p>
  <img alt="Live index" src="https://img.shields.io/badge/index-live-F5A623?style=flat-square" />
  <img alt="Query language" src="https://img.shields.io/badge/query%20language-filters%20%2B%20regex-F26B1D?style=flat-square" />
  <img alt="Setup and portable" src="https://img.shields.io/badge/setup%20%2B%20portable-no%20runtimes-10C98F?style=flat-square" />
  <img alt="No telemetry" src="https://img.shields.io/badge/telemetry-none-10C98F?style=flat-square" />
  <img alt="Tests" src="https://img.shields.io/badge/tests-226%20passing-10C98F?style=flat-square" />
  <img alt="Made by Zheer Khalid" src="https://img.shields.io/badge/made%20by-Zheer%20Khalid-FF5A4E?style=flat-square" />
</p>

[**Features**](#-features) ·
[**Quick search popup**](#-quick-search-popup-and-windows-integration) ·
[**Search syntax**](#-search-syntax) ·
[**Screenshots**](#%EF%B8%8F-screenshots) ·
[**Download**](#-download) ·
[**Speed**](#-speed) ·
[**Changelog**](CHANGELOG.md) ·
[**Developer**](#-developer)

<img src="docs/screenshots/search.png" alt="FindForge search" width="900" />

</div>

---

> [!NOTE]
> FindForge has two ways to build its index. The standard way (a parallel walk of your folders, with live updates) has been run on a real drive with 5.9 million files. The fastest way (reading the NTFS file table and change journal as administrator) is included but has so far been tested only against synthetic data, not on a real drive.

## ✨ Features

<table>
<tr>
<td width="50%" valign="top">

### ⚡ Search as you type
- Results appear while you type
- Matches highlighted in every name, in any script
- Name, path, size, dates and type; sortable columns and a column chooser
- Ready-made filters: Audio, Video, Pictures, Documents, Compressed, Executables, Folders, and your own
- Views like File Explorer: Details, List, Tiles, Content and Small to Extra large icons, with Windows thumbnails; Ctrl+mouse wheel zooms
- Optional preview pane with big thumbnails of videos, documents and pictures, and video length and frame size
- Sort by several columns (rating, then size…), and a size limit picked with two clicks
- Suggestions while you type, and clear messages for terms that are wrong
- Look inside plain-text files when you ask for it: `content:invoice`
- File ratings: a Rating column with stars, sort by rating, `rating:>=4`, and set ratings yourself
- Kurdish, Arabic, Persian and Hebrew shown properly, in the results and while you type: letters joined, right to left

</td>
<td width="50%" valign="top">

### 🔄 A live index
- Indexes file and folder names on all your drives
- Stays up to date as files are created, renamed, moved and deleted
- Saved to disk, so the next start is instant
- Exclude lists, and a choice of which drives to index
- An index page showing entries, memory and last update

</td>
</tr>
<tr>
<td valign="top">

### 🧰 Act on results
- Open, open with, **Show in folder** (Explorer opens with the files selected), copy name or path
- Hover a result for its full path, size and date
- Drag results into other programs; right-click for the Explorer menu
- Rename and delete (to the Recycle Bin)
- Multi-select, keyboard-first
- Export results to CSV or text
- Bookmarks and search history

</td>
<td valign="top">

### 🖥️ Always at hand
- **Quick search popup** next to the taskbar, from a hotkey, a taskbar button or Explorer's folder menu (all optional, off by default)
- Global hotkey to bring the window up
- Tray icon; closing hides to the tray
- Optional start with Windows
- Command line: `FindForge.exe -s "query"` prints results
- Dark and light themes; the window opens the size you left it
- A sidebar you can pin open or fold to a strip of icons (Ctrl+Shift+B)

</td>
</tr>
</table>

## 🪟 Quick search popup and Windows integration

New in 1.4.0. **Everything here is off until you turn it on** in **Settings › Windows integration**, where each switch says what it does and what it changes on the PC. All of it is for your Windows account only (no administrator rights), and **Remove all integration**, the uninstaller or `FindForge.exe --remove-integration` take it out again.

| | What it does | What it changes on the PC |
|---|---|---|
| ⌨️ **Quick search popup** | A small search window next to the taskbar of the screen the mouse is on (any taskbar side, any DPI), opened from anywhere with a key combination (suggested **Ctrl+Alt+Space**; record your own; clashes with Windows shortcuts, AltGr typing and FindForge's other hotkey are pointed out). Tabs: All, Files, Folders, Documents, Pictures, Videos, Audio, Programs (Ctrl+Tab, Ctrl+1…8). **Enter** opens, **Ctrl+Enter** / **Ctrl+Shift+E** shows in folder, right-click gives the Explorer menu, **Esc** or a click elsewhere closes it. Resizable; the size is remembered. | Nothing stored. The key combination is reserved only while FindForge runs. |
| 📌 **Taskbar button** | “FindForge Quick Search” in your Start menu; right-click it in Start › **Pin to taskbar**. FindForge never pins anything itself. | Creates `%APPDATA%\Microsoft\Windows\Start Menu\Programs\FindForge Quick Search.lnk` (`FindForge.exe --popup`). |
| 📁 **“Search with FindForge” in Explorer** | Right-click a folder, a drive or the empty space in a folder window: the popup searches only that folder. On Windows 11 under “Show more options”. | `HKCU\Software\Classes\Directory\shell\FindForge.Search`, `…\Directory\Background\shell\FindForge.Search`, `…\Drive\shell\FindForge.Search`. |
| 🔍 **Search the open folder** | With File Explorer in front, the popup's key searches the folder that window shows. | Nothing. |
| 🧪 **Instead of Windows search** (experimental) | Win+S, or Start and typing: Windows search closes and the popup opens with what you typed. Shortcuts with Ctrl, Alt or Win are left alone. | Nothing stored. Only while Start or Windows search is open does FindForge read the keyboard (a low-level keyboard hook in its own process), and the typed keys are handed over, never kept. |
| 🚀 **Start with Windows (in the tray)** | Ready the moment you sign in; the popup then appears at once. | The value `FindForge` in `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`. |

The popup is fast because it is not a new window: when FindForge runs in the tray, its own (hidden) window is given the popup's shape and place and then shown, and it searches on a search thread of its own, so the main window's results stay as they were. A one-time note on first start points to these options; nothing is turned on by it.

> [!NOTE]
> **Not tested yet on a real desktop:** the global hotkey popping the popup up, placement on real taskbars and monitors (the placement arithmetic is unit-tested for every taskbar side, auto-hide, negative coordinates and 100–300 % DPI), the real Explorer menu item and taskbar pin, reading the folder of an Explorer window, and the take-over of Windows search. The registry entries were tested in a throwaway test key, the shortcut in a temporary folder; nothing was registered on the PC it was built on.

<table>
<tr>
<td width="50%" align="center"><b>Quick search popup</b><br><img src="docs/screenshots/quick-popup.png" alt="The quick search popup with results" /></td>
<td width="50%" align="center"><b>…searching one folder, Documents tab (light)</b><br><img src="docs/screenshots/quick-popup-scoped-light.png" alt="The popup searching one folder" /></td>
</tr>
<tr>
<td width="50%" align="center"><b>Settings › Windows integration (all off)</b><br><img src="docs/screenshots/integration.png" alt="The Windows integration settings page" /></td>
<td width="50%" align="center"><b>…what each option changes (light)</b><br><img src="docs/screenshots/integration-more-light.png" alt="Explorer menu and Windows search options" /></td>
</tr>
</table>

## 🔎 Search syntax

| Type | Meaning |
|---|---|
| `report 2026` | Both words (AND) |
| `report \| invoice` | Either word (OR) |
| `report !draft` | Not containing "draft" |
| `"annual report"` | Exact phrase |
| `*.pdf`, `img_????.jpg` | Wildcards |
| `ext:jpg;png` | By extension |
| `size:>10mb` | By size |
| `dm:today`, `dc:2026` | By date modified or created |
| `type:folder` | Folders or files only |
| `parent:Downloads`, `drive:D` | By location |
| `dupe:` | Names that appear more than once |
| `content:invoice ext:txt;csv` | Text files that contain "invoice" (reads the files, so narrow the search first) |
| `empty:` | Empty files and folders |
| `rating:5`, `rating:>=4`, `rating:3..5` | Files rated with that many stars |
| `rated:`, `rating:none` | Files with any rating, or with none |
| `sort:rating-desc,size-desc` | Sort by rating, then by size (also name, path, type, modified, created; `-asc` or `-desc`) |

Buttons next to the search box switch on match case, whole word, match path and regular expressions. The **?** button shows the full list; click an example to add it to the search.

While you type, FindForge suggests operators and their values (`si` → `size:`, then `>200mb`, `1mb..5mb`…); Tab or Enter takes one. A term it cannot understand is underlined in red and explained above the results, and the rest of the search still runs.

<p align="center"><img src="docs/screenshots/autocomplete.png" alt="Suggestions while typing" width="49%" /> <img src="docs/screenshots/bad-term.png" alt="A term that is wrong, explained" width="49%" /></p>

## 🗂️ Views and thumbnails

Results can be shown the way File Explorer shows a folder: **Details** (the table, the default), **List**, **Tiles**, **Content**, and **Small**, **Medium**, **Large** and **Extra large icons**. Pick one with the **View** button above the results, the **⋯** menu, a right-click on empty space, or **Ctrl+Shift+1…8** like Explorer. **Ctrl+mouse wheel** zooms in every view, from Details through List and Small icons to Extra large icons (smoothly inside the icon sizes); Ctrl+Plus, Ctrl+Minus and Ctrl+0, and the slider in the status bar, do the same.

<p align="center"><img src="docs/screenshots/large-icons.png" alt="Large icons with video thumbnails and the preview pane" width="820" /></p>

<table>
<tr>
<td width="50%" align="center"><b>Tiles</b><br><img src="docs/screenshots/tiles.png" alt="Tiles" /></td>
<td width="50%" align="center"><b>Details, with a video in the preview</b><br><img src="docs/screenshots/details-video.png" alt="Details view with a video thumbnail, its length and frame size" /></td>
</tr>
<tr>
<td width="50%" align="center"><b>Extra large icons</b><br><img src="docs/screenshots/extra-large-icons.png" alt="Extra large icons" /></td>
<td width="50%" align="center"><b>Content</b><br><img src="docs/screenshots/content.png" alt="Content view" /></td>
</tr>
<tr>
<td width="50%" align="center"><b>List, with a picture in the preview</b><br><img src="docs/screenshots/list.png" alt="List view" /></td>
<td width="50%" align="center"><b>Right-to-left names in Large icons</b><br><img src="docs/screenshots/rtl-icons.png" alt="Kurdish and Arabic names in Large icons" /></td>
</tr>
</table>

- **Thumbnails come from Windows**, exactly as in Explorer: video frames, photos (HEIC, WebP and RAW too when the codec is installed), PDF and Office pages, fonts. Everything else, and folders, gets its Shell icon at the right size. They are made in the background for the items on screen only, cached in memory and refreshed when a file changes.
- **Nothing slow, nothing downloaded**: network folders are skipped, and OneDrive files that are online-only show a thumbnail only if Windows already has one cached. Switch thumbnails off in Settings › Results and history.
- **The preview pane** shows the thumbnail of any file, large; for videos also the length and frame size, for pictures the dimensions.
- Every view is virtualised (a million results scroll smoothly), and keyboard (arrows in two dimensions, Home/End, Page Up/Down), multi-select, rubber-band selection, the right-click menu, dragging out, rename and ratings work everywhere. Long names wrap to two lines, right-to-left names included.

## ↕️ Sorting by several columns

Click a column header to sort by it; **Shift+click** another to sort by it next (“rating, then size”); Shift+click again flips it, **Ctrl+Shift+click** removes it. The headers show the order (↓1, ↓2…). The **Sort by…** dialog does the same in every view, with up to five levels; `sort:rating-desc,size-desc` in the search box works too. Unrated files always come last; ties end by name and folder, so the order never jumps.

<p align="center"><img src="docs/screenshots/sort.png" alt="The Sort by dialog: rating, then size" width="820" /></p>

## 📏 Size limit

“Don't show files under 200 MB”, without typing `size:`: the **Size** button above the results has ≥ 1 MB, ≥ 100 MB, ≥ 200 MB, ≥ 1 GB and a custom minimum and maximum. The limit adds to the search and the filter, shows as a chip you can remove with one click, keeps folders visible unless you say otherwise, and can be remembered for the next start.

<p align="center"><img src="docs/screenshots/size-limit.png" alt="Videos of at least 200 MB" width="820" /></p>

## ⭐ Ratings

FindForge reads the same star ratings File Explorer shows and writes: the Windows **Rating** property, stored inside pictures (JPEG, TIFF, HEIC, camera RAW), music and video (MP3, WMA, MP4, M4A, MOV) and Office documents.

<p align="center"><img src="docs/screenshots/rating.png" alt="The Rating column, sorted by rating" width="820" /></p>

- **Rating column.** Off by default: right-click a column header (or use the **⋯** menu) to show it. Ratings are read for the rows on screen, in the background, and remembered until a file changes.
- **Sort by rating.** Click the column header: five stars first, unrated files last, ties by name (Shift+click Size to sort equal ratings by size). The list appears at once with the ratings already known; FindForge reads the rest in the background, with progress in the status bar and a **Stop** button. Only types that can store a rating are read, never folders or other files.
- **Search by rating.** `rating:5`, `rating:>=4`, `rating:3..5`, `rated:` (any rating) and `rating:none` (or `rating:0`). The rest of the search narrows the results first, so `holiday ext:jpg rating:>=4` only reads the holiday photos. `rating:<3` means one or two stars; `rating:` cannot be combined with `|` or `!`.
- **Set a rating.** Right-click › **Rating** › 0 to 5 stars, on one file or many (also in the **⋯** menu). FindForge says so when a file cannot store a rating, is read-only or is open in another program.
- **Keep ratings in the index.** In Settings › Ratings, choose folders whose ratings are read ahead of time, slowly and at low priority (pausable), so rating searches there are instant. Empty by default.

## 🧭 Sidebar, Show in folder and full paths

- **Pin or unpin the sidebar.** The pin at the bottom of the sidebar, the ☰ button at the top left, View › Unpin the sidebar, Settings › Appearance, or **Ctrl+Shift+B**. Unpinned, the sidebar folds to a thin strip of icons and the results get the room; point at the strip for a moment (or click ›) and the full sidebar slides out over the results, then folds away when the mouse leaves (Esc closes it too). Pinned is the default, and the choice is remembered.
- **Show in folder.** Right-click a result › **Show in folder** (at the top of the Explorer menu), the ⋯ menu, the preview pane, **Ctrl+Shift+E** or Ctrl+Enter: File Explorer opens at the folder with the file selected. With several results selected, all the ones in the same folder are selected in one window (one window per folder, up to eight); a folder opens its parent with it selected. It goes through the Windows shell (`SHOpenFolderAndSelectItems`), not an `explorer /select,` command line, so names with quotes, commas or leading dashes, Unicode names and long paths all work.
- **Full path on hover.** Point at a result in any view: the tooltip shows the name, the full path below it (wrapped at the backslashes; cut in the middle only when extremely long), and the size and date modified. Kurdish, Arabic and Hebrew folder names are drawn joined and in path order.

<table>
<tr>
<td width="50%" align="center"><b>Sidebar unpinned: a strip of icons</b><br><img src="docs/screenshots/sidebar-unpinned.png" alt="The sidebar folded to a strip of icons" /></td>
<td width="50%" align="center"><b>…that slides out when you point at it</b><br><img src="docs/screenshots/sidebar-flyout.png" alt="The full sidebar slid out over the results" /></td>
</tr>
<tr>
<td width="50%" align="center"><b>Show in folder (the demo's own menu)</b><br><img src="docs/screenshots/context-menu.png" alt="The actions menu with Show in folder" /></td>
<td width="50%" align="center"><b>The full path on hover</b><br><img src="docs/screenshots/path-tooltip.png" alt="Tooltip with the name, the full path, size and date" /></td>
</tr>
</table>

## 🖼️ Screenshots

<table>
<tr>
<td width="50%" align="center"><b>Filters</b><br><img src="docs/screenshots/filter.png" alt="Filters" /></td>
<td width="50%" align="center"><b>Preview pane</b><br><img src="docs/screenshots/preview.png" alt="Preview" /></td>
</tr>
<tr>
<td width="50%" align="center"><b>Syntax help</b><br><img src="docs/screenshots/syntax.png" alt="Syntax help" /></td>
<td width="50%" align="center"><b>Index status</b><br><img src="docs/screenshots/index.png" alt="Index status" /></td>
</tr>
<tr>
<td width="50%" align="center"><b>Bookmarks</b><br><img src="docs/screenshots/bookmarks.png" alt="Bookmarks" /></td>
<td width="50%" align="center"><b>History</b><br><img src="docs/screenshots/history.png" alt="History" /></td>
</tr>
<tr>
<td width="50%" align="center"><b>Settings</b><br><img src="docs/screenshots/settings.png" alt="Settings" /></td>
<td width="50%" align="center"><b>Light theme</b><br><img src="docs/screenshots/light-theme.png" alt="Light theme" /></td>
</tr>
<tr>
<td colspan="2" align="center"><b>Kurdish, Arabic and other right-to-left names, joined and in the right order</b><br><img src="docs/screenshots/kurdish-arabic.png" alt="Right-to-left names" width="640" /></td>
</tr>
</table>

<sub>Screenshots use the built-in demo mode (<code>FindForge.exe --demo</code>), with an invented index.</sub>

## 📥 Download

Get it from the [**latest release**](https://github.com/zheerkhalid/findforge/releases/latest). What changed in each version is in the [**changelog**](CHANGELOG.md).

| File | What it is |
|---|---|
| `FindForge-Setup.exe` | Installer with shortcuts and an uninstaller |
| `FindForge-x.y.z-portable-x64.zip` | Portable: unzip and run |
| `FindForge.exe` | The bare 7.2 MB EXE |

FindForge works without administrator rights. **Restart as administrator** (or the "always run as administrator" setting) switches to the fastest indexing method and includes folders your account cannot open.

## 🚀 Speed

Measured on a real system drive with **5.9 million** files and folders, without administrator rights, while the PC was busy:

| | |
|---|---|
| First index | 87 seconds |
| Later starts | under a second to load the saved index |
| Memory | 377 MB (about 67 bytes per entry) |
| Typical word search, sorted | about 43 ms |
| Listing and sorting everything | about half a second |

Good to know:

- FindForge searches **names and paths**. File contents are read only when a search says `content:…`, and then only plain-text files of up to 32 MB among the files the rest of the search matched (at most 100,000 of them). Word, PDF and other binary formats are not read.
- Right-to-left text is drawn by Windows itself, so letters join and mixed names are ordered as in File Explorer. In text boxes the caret does not blink while such text is shown, and a double-click selects everything rather than one word.
- The fastest indexing method (administrator rights) is still tested only against synthetic data, not on a real drive.
- Without administrator rights, folders your account cannot open are not indexed.
- FAT, exFAT and network drives are rescanned on a timer rather than watched live.
- A background service, so the fast method works without an administrator prompt, is not part of this version.

## 🏗️ Build from source

Requires Rust (stable, MSVC toolchain) on Windows.

```powershell
git clone https://github.com/zheerkhalid/findforge
cd findforge
cargo build --release
# -> target\release\FindForge.exe
cargo test
# installer + portable zip + EXE in .\dist (honours CARGO_TARGET_DIR):
powershell -ExecutionPolicy Bypass -File scripts\package.ps1
```

| Command | What it does |
|---|---|
| `FindForge.exe --demo` | An invented index |
| `FindForge.exe -s "query" [--limit N] [--csv]` | Search from the command line |
| `FindForge.exe --bench [drive]` | Measure indexing on a drive (run as administrator for the fast method) |
| `FindForge.exe --selftest` | Index a temp folder, change files, and check the index follows |

The icon is drawn in code at build time. The C runtime is linked statically, so the EXE runs on a clean Windows install.

## 👨‍💻 Developer

<table>
<tr>
<td align="center" width="140">
  <a href="https://zheer.dev">
    <img src="docs/assets/zheer-logo.png" alt="Zheer Khalid logo" width="110" />
  </a>
</td>
<td>

**Designed and developed by [Zheer Khalid](https://zheer.dev)**

🌐 Website: **[zheer.dev](https://zheer.dev)**  
🐙 GitHub: **[@zheerkhalid](https://github.com/zheerkhalid)**  
🧩 Also by Zheer: **[SnapForge](https://github.com/zheerkhalid/snapforge)**, **[ReelForge](https://github.com/zheerkhalid/reelforge)**, **[UnForge](https://github.com/zheerkhalid/unforge)**, **[KeepForge](https://github.com/zheerkhalid/keepforge)**, **[ShredForge](https://github.com/zheerkhalid/shredforge)**, **[BootForge](https://github.com/zheerkhalid/bootforge)**, **[WireForge](https://github.com/zheerkhalid/wireforge)**, **[TwinForge](https://github.com/zheerkhalid/twinforge)**, **[SpaceForge](https://github.com/zheerkhalid/spaceforge)** and **[RescueForge](https://github.com/zheerkhalid/rescueforge)**

If FindForge is useful to you, a ⭐ on the repo is appreciated.

</td>
</tr>
</table>

## 📄 License

MIT © 2026 [Zheer Khalid](https://zheer.dev). See [`LICENSE`](LICENSE).

<div align="center">
<sub>Built with 🦀 Rust and ❤️ by <a href="https://zheer.dev">zheer.dev</a></sub>
</div>
