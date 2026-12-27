<img src="assets/ferrofiles.png" width="96" alt="FerroFiles logo">

# FerroFiles

[Deutsch](README.de.md)

A fast file manager for Windows, written in Rust (egui/wgpu).

![Two folders side by side, compared](assets/compare.png)

## Requirements

* Windows 10 / 11 (x64)
* Windows Server 2016, 2019, 2022, 2025, even without a graphics card (RDP, VMs)
* Works without installation, no Visual C++ Redistributable needed (statically linked)

## Download

Get it from the [latest release](https://github.com/chrxscode/ferrofiles/releases/latest):

* **`FerroFiles-Setup-<version>.exe`** installs FerroFiles for your user account, with a Start menu entry and an uninstaller. No administrator rights needed
* **`FerroFiles.exe`** runs without installation
* **`FerroFiles-portable-<version>.zip`** also keeps its settings next to the EXE

The files are not signed, so Windows may ask for confirmation the first time you run it.

**Portable version:** Unpack `FerroFiles-portable-<version>.zip` and run `FerroFiles.exe`.
If `portable.txt` is next to the EXE, all settings are kept in the `data` folder beside it, for example on a USB stick.
Without that file, FerroFiles uses `%APPDATA%\FerroFiles`.

## Why is it faster than Windows Explorer?

* **Parallel copying:** 8 threads copy small files at the same time (adjustable, 1–32).
  This helps most on network shares (SMB) and SSDs.
* **Large files unbuffered:** From 64 MiB (adjustable), files bypass the file system cache with `COPY_FILE_NO_BUFFERING`.
  Throughput stays steady and memory is not flooded.
* **One question instead of many:** Conflicts are counted first and decided once
  (replace, replace older only, skip, keep both).
* **Moving within a drive** is just a rename.
* **Nothing blocks the window:** Loading folders, searching and copying run in background threads.
* **ZIP files are extracted in parallel.**

## Features

* Tabs in each pane, dual-pane view
* Breadcrumb address bar (click beside it to type a path; `%USERPROFILE%` and similar are resolved)
* Sortable details view with natural sorting, instant filter, search in subfolders (`*`/`?`)
* **⚡ Instant search** (Ctrl+Shift+F): matches from the whole drive as you type, or from all drives when started at “This PC”.
  Several words narrow the results. Needs administrator rights and local NTFS drives
* **“Glass” style** (Settings): dark, translucent window with tabs in the title bar. The blurred background needs Windows 11 (22H2 or later)
* **English and German:** FerroFiles follows the Windows language. Change it in the settings
* Open ZIP archives like folders; open, copy and extract files from them
* Copy and paste works together with Windows Explorer (clipboard)
* **Drag and drop** between panes, onto folders, tabs, the address bar and the sidebar, and to and from other programs.
  Same drive moves, another drive copies; Ctrl forces copying, Shift forces moving, Esc cancels.
  Files from other programs are copied (Shift moves them). ZIP contents can only be dragged within FerroFiles
* **Undo** (Ctrl+Z, up to 50 steps per session): rename, move, copy, extract, Recycle Bin, new folder.
  Never overwrites anything, and copies changed since then are kept. Replaced and permanently deleted files do not come back
* **Windows context menu** (Shift+right-click or “Windows menu …”): 7-Zip, Send to, virus scanners and other programs
* **File preview** (🖼 Preview or Alt+P): text, PDFs with page turning, pictures and anything Windows has a thumbnail for.
  Files that are only in the cloud are not downloaded for it
* **Rename several files** (select them, then F2): find and replace, or new names with number and date, and letter case.
  Shows the new names first, never overwrites anything, and Ctrl+Z undoes it
* Recycle Bin or permanent deletion, rename, new folder, properties, “Open with”
* Refreshes automatically when a folder changes
* Sidebar with quick access, pinned folders, and drives with their fill level
* Dark mode, light mode, or follow Windows
* **Folder comparison** (⚖ Compare): both panes are color-coded, including subfolders. Bring them in line with one click (only replaces older files)
* **Storage analysis** (📊 Storage, or right-click a folder or drive): like TreeSize, with a folder tree by size,
  largest files and file types. Delete the selection to the Recycle Bin or permanently.
  Junctions are not followed. Run as administrator to include restricted system folders
* **Cleanup suggestions** (💡 Suggestions tab in the storage analysis): temporary files, caches, Recycle Bin,
  crash reports and old logs, Windows Update leftovers (green = safe), plus build folders of your own projects
  (`node_modules`, Rust `target`, Unity `Library` …), old installers in Downloads, large old files and
  **duplicate files** (same contents by checksum, the oldest copy is kept; program and game folders are left out).
  Yellow = check first, never preselected. Nothing is deleted without asking

## Command line options

| Option | Effect |
|---|---|
| `FerroFiles.exe D:\Data` | Opens a folder right away |
| `FerroFiles.exe D:\Source \\server\target --compare` | Opens two folders side by side and compares them |
| `--tab D:\Data` | Opens the folder as a tab in the running FerroFiles |
| `--set-default` | Makes FerroFiles the default file manager |
| `--remove-default` | Stops being the default file manager |
| `--software` | Forces the CPU renderer (WARP), for example when graphics fail over RDP |
| `WGPU_BACKEND=vulkan` | Chooses another graphics backend (default: DX12) |

## Updates

When it starts, FerroFiles checks for a new version in the background (GitHub releases of this project).
You can also check yourself under **ℹ → Check for updates**. If there is one, FerroFiles shows what is new and asks.
Only after you agree does it download the new `FerroFiles.exe`, check its size and SHA-256 checksum, replace itself and restart.
Settings and tabs are kept. If FerroFiles is in a folder you can’t write to (such as Program Files), run it as administrator once for the update.
To turn the check off: ℹ or ⚙ → “Check at start”.

## Default file manager

Turn on “Use as default file manager” in the settings to open folders and drives from the desktop and from other programs in FerroFiles.
If it is already running, the folder opens as a new tab. This applies to your user account only and needs no administrator rights.

* “Open” in the Windows context menu still uses File Explorer. Programs that start `explorer.exe` themselves do too
* In recent versions of Windows 11, Windows+E still opens File Explorer
* Turn the option off before you delete `FerroFiles.exe`, otherwise double-clicking folders stops working.
  The uninstaller does this for you, and `FerroFiles.exe --remove-default` does the same. After moving the EXE, start it once

## Administrator rights

Without administrator rights, FerroFiles asks at start whether it should restart as administrator (UAC prompt).
Otherwise, changes in system folders or cleaning up Windows Update leftovers are not possible.
“Don’t ask again” turns the question off; you can turn it back on under ℹ.
As administrator, dragging files from the normal Explorer does not work (Windows security).

## Keyboard shortcuts

| Key | Action |
|---|---|
| Ctrl+T / Ctrl+W | Open / close tab |
| Ctrl+Tab | Next tab |
| Ctrl+L | Type an address |
| Ctrl+Shift+F | Instant search on/off |
| Ctrl+F | Filter; Enter searches subfolders, Esc ends the search |
| Ctrl+C / X / V | Copy / cut / paste |
| Ctrl+Z | Undo the last operation |
| F5 / F6 | Copy / move to the other pane (dual pane), otherwise F5 = refresh |
| Tab | Switch panes |
| F2 | Rename; with several items selected, all at once |
| F7, Ctrl+Shift+N | New folder |
| Del / Shift+Del | Recycle Bin / delete permanently |
| Alt+← / → / ↑, Backspace | Back / forward / up one folder |
| Alt+P | File preview on/off |
| Type letters | Jump to the matching item |

## Building

```powershell
cargo build --release              # target\release\FerroFiles.exe
.\build-portable.ps1                # dist\FerroFiles-portable-<version>.zip
.\build-installer.ps1               # dist\FerroFiles-Setup-<version>.exe (needs Inno Setup 6.7)
cargo test --release                # tests, including the copy engine
```

Sister project: [FerroTasks](https://github.com/chrxscode/ferrotasks), a task manager with the same design.
