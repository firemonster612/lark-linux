# Lark feature roadmap

The window follows the Canopy design in [designs/CANOPY-SPEC.md](designs/CANOPY-SPEC.md). This is a proposed order of work, with no release dates. "Available" means the code exists. It doesn't mean every case has been tested on real hardware or servers.

## Available in the native build

- Per-user source installs with a copyable agent prompt or manual build instructions. A systemd user timer can build stable updates daily for the next launch.
- The Canopy window: a glass window with a full-height places column and a top strip of desks, Settings and Find over the board, and paper tiles on a board. No toolbar, status bar or title bar. Window controls sit at the end of the top strip, and the glass turns opaque where the compositor can't blur.
- Desks (Lark's tabs) share the strip and shrink before scrolling. Pinned desks take one icon each. Hover for full folder paths, drag to reorder, or jump by number with Alt+1 through Alt+9. A mouse close holds desk widths for repeated clicks. Closing a new desk returns to its opener. Ctrl+Shift+T reopens closed desks. Desks come back after a restart with their folders, selection, scroll position, split and companions. Each desk holds up to four tiles: one or two folders, details and the transfer queue, with draggable dividers. Folder tiles have separate history, selection, scrolling and filters.
- Icons, sortable list and Miller columns, with optional per-folder views. Settings → General → Folders first switches between grouped and mixed sorting. List columns resize, reorder, show and hide, with optional Type, Created, Accessed, Permissions, Owner, Tags and Path, saved per folder or globally. Selection as a soft ink tint with the name in weight 600, a second line with size or item count, and names cut in the middle. Decimal sizes across the window. Draggable scrollbars and separate trackpad and wheel settings. Trackpad speed defaults to Qt Widgets' conversion, with optional momentum. Wheel distance defaults to Plasma's lines per notch, with optional easing.
- Tile headers with the location trail, the tile's tools and a count that opens the selection's menu. Editable trail, keyboard navigation and hidden files.
- Places on the glass with icons from the desktop theme, drive rings of used space, six color tags shared with Dolphin through extended attributes, and favorites pinned by menu, Ctrl+D or dragging folders to the places column.
- Its own app icon, a mint document folded into a lark, installed to the hicolor theme.
- The Plasma accent color on folder icons, the current place, focus rings and progress. Desktop theme icons everywhere, KDE color schemes and optional translucency.
- Spring motion for tiles, the desk chip, menus and dialogs. Animations turn off under the desktop's reduced-motion setting or `LARK_REDUCE_MOTION=1`.
- Selectable text and clickable web links in dialogs, notices, Properties, details and text previews.
- Configurable shortcuts in Settings, with a filter, clash warnings and reset; menus and the field show the chosen keys.
- A Recent place that follows `recently-used.xbel` changes and defaults to most recently opened first. Lark records its own opens in the same file.
- One field that opens on typing or Ctrl+F. It filters the folder and lists matching files, folders to go to, a search of all of Home and the window's commands. Find Files by name, glob, kind, tags, size, dates and content, matching every filled field, with saved searches in the places column.
- Space opens the preview in its own window over the folder, and it follows the selection. Arrows browse, a click or F6 focuses the viewer, and Escape returns to the folder before closing the preview on the next press. Ctrl+I opens details in its own tile. Escape from details also returns focus to the folder.
- Viewers for photos (zoom, markup and Save copy as a new PNG), video and audio playback, every page of PDFs and office documents, OBJ, STL and glTF models, and folders, archives and CSV or TSV files as sortable tables. WordCraft converts DOCX, with LibreOffice and plain text as fallbacks. Other office formats use LibreOffice. Other files show text, hex or their icon. Enter opens files through the desktop. Open with lists matching desktop apps and offers the portal chooser. Open terminal here finds the user's terminal.
- New folders, rename, batch rename with a preview, copy, cut, Wayland clipboard exchange, drops from other apps, dragging files and folders out to other apps on Wayland, new files from templates, relative links, Trash across mounted drives, Put back, confirmed permanent deletion and Empty Trash.
- A per-window tray to hold files with Ctrl+Shift+C and copy them with Ctrl+Shift+V, or move them by dragging with Shift. It skips files that changed or disappeared.
- Transfer progress and Undo on the destination drive's row in the places, with a queue tile for pause, Keep both, Skip, Replace, Merge, and recently finished transfers. Conflict choices can apply to the rest of a job.
- Context menus as paper sheets that grow from the pointer, each command led by its desktop-theme icon. Every dialog opens on one paper sheet over a light scrim, with shared buttons, text boxes, switches, check boxes, sliders and segmented choices, and keeps Tab, Enter and Escape inside it. Settings can hide each menu command and folder header tool.
- ZIP, tar and tar.gz compression. Browsing and extraction for ZIP, tar and compressed tar, plus single-file decompression. 7z and RAR extraction through an optional helper. Properties with editable permissions.
- Icon tiles for the common item and background actions. Menus for drives, servers, saved searches and desks.
- Move selected items into a new folder through the transfer queue, then rename it. Copy paths, names, quoted paths or file URIs. Forget selected files from Recent and reveal symlink targets.
- Open image markup and rotate from the item menu. Animated GIF and WebP keep their frames, delays and loop counts. Mount ISO images read-only through UDisks2. Hand administrative paths to Dolphin via kio-admin.
- KDE service menus and Lark `.action` files, each one hideable in Settings.
- SMB, SFTP and WebDAV servers through KIOFuse or GVFS, with saved locations and local discovery. Google Drive, OneDrive, Dropbox and WebDAV accounts through rclone, mounted under `~/Cloud`.
- Dropbox desktop socket actions and folder selective sync. Provider menus, browser links, web trash, upload controls, sync badges, quota rings, optional Google places and manual offline mirrors for rclone accounts. Tested with disposable storage and a simulated socket only.
- KDE Connect peers in places, SFTP browsing and sending files by menu or drop. USB phone access over MTP through GVFS or KIOFuse.
- Set an image as the Plasma desktop or lock screen wallpaper from its menu.
- Automatic refresh for open folders, drive discovery, mount and eject controls.
- Undo and redo for transfers, Trash, renames, creation, extraction, permission changes and image rotation. Items changed since the recorded operation stay where they are.
- Cancellable folder sizes, shown in Details and the list, and a disk usage table ordered by child size.

## Window and input

- Evaluate [GPUI Kit's unstyled `gpui-base` layer](https://github.com/longbridge/gpui-kit/tree/v1.0.0/crates/base) with the location editor first. Check long paths, IME input, keyboard focus and accessibility while preserving Lark's appearance. The default engine in Kit 1.0.0 pins GPUI 0.3.0, so test the upgrade from Lark's 0.2.2 separately before adopting it.
- Add compact spacing alongside the current 40 px rows and adjustable icon size. Save other layout choices per folder.
- Finish text editing, including Unicode input methods, bidirectional selection and path completion. Add a shortcut reference and check keyboard focus, contrast and screen reader access on Plasma.

## Everyday file operations

- Add clipboard sharing and dragging files out to other apps on X11.

## Finding and organizing files

- Add regex matching and a choice of whether to cross mount points or follow links.
- Add custom tags, bookmark management, selection by pattern, type-ahead navigation and saved tile layouts. Restore window sizes with desks, and let Settings record key chords.
- Add checksum comparison.

## Remote work and automation

- Verify every provider action on live Dropbox, Google Drive and OneDrive accounts. Check localized Dropbox verbs and exclusions, shared Google drives and document IDs, OneDrive business URLs, expiry policies, quota, throttling and conflicted edits. Confirm backend support before offering link removal. Investigate account matching for native Dropbox quota and file-level offline actions.
- Verify MTP on physical phones and KDE Connect with a paired Android device. Add encrypted and removable volume workflows. Test reconnects, unavailable servers and interrupted transfers on network and cloud mounts.
- Support two-folder comparison, synchronization with a dry run, an embedded terminal and Git status.

## Release checks

Exercise each feature on disposable files in the native window on Plasma Wayland, in both themes, in a narrow window and with the keyboard alone. Check resulting bytes, names and permissions independently. Include read-only targets, symlinks, non-UTF-8 names, collisions, failed transfers and concurrent external changes. Check selection and scrolling in a 10,000-entry folder while thumbnails load. Preview an image, Unicode text, a PDF, a video, audio, an office file with and without LibreOffice, a 3D model, an archive, a CSV, an unsupported file and a broken link. Mark up a photo, save a copy twice and confirm the original's bytes are unchanged and both copies are new files. Relaunch and verify saved state. Test physical removable drives, real SMB, SFTP and WebDAV servers and each cloud provider. Measure startup, scrolling, memory and search latency on large directories before making performance claims.
