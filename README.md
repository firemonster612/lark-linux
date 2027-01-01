# Lark

A file manager for Linux, written in Rust with GPUI. KDE Plasma on Wayland is the first target. [SPEC.md](SPEC.md) describes intended behavior. [ROADMAP.md](ROADMAP.md) lists what exists and what is planned.

## Install

Both options build Lark from source and install it for your Linux user. They leave your default file manager alone. The automatic updater needs a systemd user session.

### A. Copy this prompt for your agent

```text
Install Lark from https://github.com/firemonster612/lark-linux.git for my Linux user.
Clone the stable branch into a fresh directory. Check the README for build
dependencies and use stable Rust. Ask before making system-wide changes.
Run make install-auto as my user. If there's no systemd user session, use
make install and tell me updates are manual. Verify ~/.local/bin/lark, the
desktop entry and, when enabled, the lark-update.timer user timer.
Leave my default file manager unchanged.
```

### B. Build it yourself

Install [stable Rust](https://rustup.rs/) and the build dependencies. On Debian or Ubuntu, run

```sh
sudo apt install build-essential git pkg-config libfontconfig-dev libfreetype-dev \
  libwayland-dev libxkbcommon-x11-dev libx11-xcb-dev
```

Then run these as your ordinary user

```sh
git clone --branch stable https://github.com/firemonster612/lark-linux.git
cd lark-linux
make install-auto
~/.local/bin/lark
```

For a manual install, including desktops without systemd, use `make install` in place of `make install-auto`. To upgrade a clean stable checkout manually, run `git pull --ff-only && make install`. Run `make uninstall` from the checkout to remove Lark and its updater. Your settings stay in place.

### Automatic updates

The user timer checks GitHub daily and catches up after login. It trusts this repository's `stable` branch to run code as your user. Keep Rust and the build dependencies installed. On a new revision, it builds with the locked dependencies in a temporary directory, then replaces the executable for your next launch. It leaves running windows and your checkout alone. A failed build keeps the previous executable and the timer retries the next day.

```sh
systemctl --user list-timers lark-update.timer      # next check
systemctl --user start lark-update.service          # check now
journalctl --user -u lark-update.service            # build log
systemctl --user disable --now lark-update.timer    # turn off automatic checks
```

## Dependencies

`make check` also needs `jq`, `ffmpeg`, `ffprobe` and `pdftoppm` (packages `jq`, `ffmpeg` and `poppler-utils`).

Why `libxkbcommon-x11-dev` on a Wayland desktop? GPUI builds both its Wayland and X11 backends into one binary and turns on the `x11` feature of the `xkbcommon` crate, so the binary always links `libxkbcommon-x11`. The `-dev` package provides the `libxkbcommon-x11.so` link. Without it the build fails at the final link with `unable to find library -lxkbcommon-x11`. Running a built binary only needs the runtime library (`libxkbcommon-x11-0`), which desktop systems already have.

### Desktop helpers

Local browsing, file operations, Trash, ZIP and tar archives and Properties need none of these. Each one turns on a feature. Without it, only that feature is unavailable.

| Feature | Programs | Debian package |
| --- | --- | --- |
| Open files in their default app | `xdg-open` | `xdg-utils` |
| Open with and Other application | `xdg-mime`, desktop portal, `kioclient` fallback | `xdg-utils`, `xdg-desktop-portal`, `xdg-desktop-portal-kde`, `kde-cli-tools` |
| Wireless devices | KDE Connect with sharing and remote browsing enabled | `kdeconnect`, `sshfs` |
| USB phones | GVFS MTP and FUSE, or KIO MTP and KIOFuse | `gvfs-backends`, `gvfs-fuse`, or `kio-extras`, `kio-fuse`, `kde-cli-tools` |
| PDF, video, audio and office previews | see [Preview helpers](#preview-helpers) | |
| Copy and paste with other apps | `wl-copy`, `wl-paste` | `wl-clipboard` |
| Drives in the places column, mount and eject | `lsblk`, `udisksctl` | `util-linux`, `udisks2` |
| Network servers | KIOFuse, or GVFS's `gio` | `kio-fuse`, or `gvfs-backends` |
| Network discovery | GVFS, or `avahi-browse` | `gvfs-backends`, or `avahi-utils` |
| Cloud accounts | rclone 1.75.2 or newer recommended for Unix socket control, VFS queue and bisync, plus FUSE | `rclone`, `fuse3` |
| Dropbox desktop integration | Official Dropbox Linux app, signed in and running | [Dropbox for Linux](https://www.dropbox.com/install-linux) |
| Extract 7z and RAR | 7-Zip with support for the format, or `unar` and `lsar`. Linux Landlock confines the helper. | `7zip`, or `unar` |
| Find files tagged in Dolphin | `baloosearch6` and an active Baloo index | `baloo6` |

### Preview helpers

Images, text, folders, ZIP and tar archives, CSV and TSV tables and 3D models preview in Rust with no helper. The rest need these:

| Preview | Programs | Debian and Ubuntu | Fedora |
| --- | --- | --- | --- |
| PDF and DOCX pages, PDF thumbnails | `pdftoppm`, `pdfinfo` | `poppler-utils` | `poppler-utils` |
| Video playback and stills, audio | `ffmpeg`, `ffprobe`, `ffplay` | `ffmpeg` | `ffmpeg-free`, or `ffmpeg` from RPM Fusion |
| Legacy Word (.doc), Excel, PowerPoint, OpenDocument and RTF | `soffice` or `libreoffice`, plus the PDF tools | `libreoffice-writer`, `libreoffice-calc`, `libreoffice-impress` | the same names |

Lark bundles WordCraft for DOCX conversion. LibreOffice is optional for DOCX. If WordCraft fails, Lark tries LibreOffice when installed, then shows plain text if the full layout is unavailable. `unshare` from `util-linux` lets Lark run LibreOffice without network access where the system allows unprivileged user namespaces.

Fedora's `ffmpeg-free` leaves out some patent-encumbered codecs, so some videos won't play with it. RPM Fusion's `ffmpeg` replaces it.

## Development

```sh
cargo run              # opens your home folder
cargo run -- ~/Music   # opens a folder, or a file's folder with the file selected
make check             # format, lint, tests and build, the same gate CI runs
```

For packaging, use `make install`. The default install writes `$PREFIX/bin/lark` and `$PREFIX/share/applications/lark.desktop`. `PREFIX` defaults to `~/.local`. `DESTDIR` stages the files under another root, for example `make install PREFIX=/usr DESTDIR=/tmp/stage`. `PROFILE=dev` installs the debug build instead. The installed launcher uses the absolute path under `PREFIX`, so it works even when the session leaves `~/.local/bin` out of `PATH`.

## Opening folders with Lark

Installing Lark leaves your default file manager alone. The desktop entry declares no file types. To make Lark the default for folders, note the current default first so you can switch back:

```sh
xdg-mime query default inode/directory    # e.g. org.kde.dolphin.desktop
xdg-mime default lark.desktop inode/directory
```

To undo it, run `xdg-mime default` again with the name you noted. Both commands only edit `~/.config/mimeapps.list`.

## Keyboard shortcuts

These are the defaults. Settings → Shortcuts changes any of them; menus and the find field show the keys you chose.

| Action | Keys |
| --- | --- |
| Open selection, preview, dismiss | Enter, Space, Esc |
| Open a folder in a second tile | Ctrl+Enter |
| Step through a preview, focus the viewer | Left or Right, F6 |
| Properties | Alt+Enter |
| Icons, list, columns | Ctrl+1, Ctrl+2, Ctrl+3 |
| Back, forward, parent folder | Alt+Left or Backspace, Alt+Right, Alt+Up |
| Edit location, find, show hidden files | Ctrl+L, type or Ctrl+F, Ctrl+H |
| Find Files | Ctrl+Shift+F |
| Reload | F5 or Ctrl+R |
| New desk, close desk, reopen closed desk | Ctrl+T, Ctrl+W, Ctrl+Shift+T |
| Next desk | Ctrl+Tab or Ctrl+Page Down |
| Previous desk | Ctrl+Shift+Tab or Ctrl+Page Up |
| Desks 1 through 8, last desk | Alt+1 through Alt+8, Alt+9 |
| Open or close a second folder tile | F3 |
| Next or previous region, focus controls, open menu | F6 or Shift+F6, Tab, Shift+F10 or Menu |
| Copy or move to the other folder tile | Ctrl+Alt+C, Ctrl+Shift+X |
| Hold in tray, drop a copy here | Ctrl+Shift+C, Ctrl+Shift+V |
| Show or hide details, switch light and dark | Ctrl+I, Ctrl+Shift+L |
| Pin or unpin a folder, toggle a tag | Ctrl+D, Ctrl+Alt+1 through Ctrl+Alt+6 |
| New folder, rename | Ctrl+Shift+N, F2 |
| Copy, cut, paste | Ctrl+C, Ctrl+X, Ctrl+V |
| Move to Trash, delete permanently | Delete, Shift+Delete |
| Undo, redo | Ctrl+Z, Ctrl+Shift+Z or Ctrl+Y |
| Settings | Ctrl+Comma |
| Quit | Ctrl+Q |

## Browsing

The window has the places column at the left, running its full height, and the top strip above the board of tiles. Lark shows no title bar: drag empty space in the top strip, or the empty space above and below the places, to move the window, and double-click the strip to maximize.

The top strip holds desks (Lark's tabs), Settings, Find and the window controls. Click **+** or press Ctrl+T to open the current folder on a new desk. Drag a desk past its neighbor to swap them. Desks narrow as you open more, then scroll sideways. Hover over a desk to see the full paths of its folders. Right-click a desk to pin it as an icon on the left. Unpin it before closing it.

Middle-click a desk or click its × to close it. The × stays visible on the current desk and appears on hover on other desks with enough room. The last desk stays open. You can click the same spot to close several desks in succession. Move the pointer off the strip to let the remaining desks widen.

Close a new desk to return to the one you opened it from. If you have switched desks or browsed to another folder, Lark picks the desk to the right, or the one to the left at the end. Ctrl+Shift+T brings back up to 20 closed desks, most recent first, with their folders, split and details.

Desks come back when Lark starts again, with their folders, selection, scroll position, split and open details and queue. Lark also restores the window size and maximized state. Close a window while another stays open to remove it from the saved session. A folder that has gone opens at its nearest parent. `lark FOLDER` opens that folder on a new desk beside them. Turn this off with **Reopen desks from last time** in Settings → General.

A desk holds up to four tiles: one or two folders, details and the transfer queue. Drag the gap between tiles to resize them. F3, Ctrl+Enter on a folder or **Open beside** opens a second folder tile. **Close tile** in its header closes it, and **Open beside** or F3 in the other tile does too. Each folder tile has its own history, selection and filter.

A folder tile's header shows Back, the folder's location, the tile's tools and a count. Click a folder in the location to open it. Click the current folder or blank space beside it, or press Ctrl+L, to type a path. Right-click a folder in the location for actions on that folder. Every menu row starts with its icon from your icon theme, the same icon the command has in the find field. The tools switch between icons and list, open sort and view options (where columns live), open a folder beside, and show details. With items selected, the count shows their number and total size, and clicking it opens their menu. Sizes use decimal units across the window.

The places column lists favorites, drives, devices, cloud accounts and servers, saved searches, then the tag dots and Trash, with space between the groups. Each drive shows a ring of used space and how much of it is used, such as "412 of 1000 GB"; hover it for the free space. Trash shows how many items it holds.

Selected files sit on a gray plate in every view. Long names are cut in the middle and keep their extension; hover one to see the whole name. Folders show how many items they hold and files their size.

In the list view, drag a column header's left edge to resize it, drag a header onto another to move it, and right-click the header row to show or hide columns such as Type, Created, Accessed, Permissions, Owner and Tags. Search results, tags and Recent also offer Path. With **Remember view per folder** on, each folder keeps its own columns.

**Recent**, under Home in the places, lists up to 200 files you opened lately in Lark or in Plasma and GTK apps, from `~/.local/share/recently-used.xbel`. It defaults to newest opened first and updates when the file changes. You can apply your own sort. Lark adds the files it opens to that list.

Lists and grids have draggable scrollbars. The touchpad scrolls at KDE speed by default. Lift your fingers during a swipe and the page glides on, slows evenly and stops. Rest two fingers on the touchpad to stop it sooner. Mouse wheel notches ease to their destination by default.

To copy a path from Properties or text from a dialog, notice, preview or details tile, drag over it and press Ctrl+C. Double-click selects a word, triple-click selects a paragraph and Ctrl+A selects the whole text block. Click a web link to open it in your browser, or right-click it for Copy link.

## Opening files in another app

Right-click a selection and hover over **Open with**, click it or press Right. The submenu lists up to eight apps that can open every selected type. The default comes first. An app that opens one file at a time asks before it starts more than five times. Choose **Other application…** for the desktop chooser. It asks once per file. Without the portal Lark tries the KDE chooser, then the desktop default. For folders and supported archives, Enter browses inside Lark and a separate row opens the desktop app.

The icon tiles at the top of item and background menus show their shortcuts on hover. Use Left and Right to move across the tiles and Up and Down to switch rows. Hold Shift to move files to the other tile instead of copying them.

- **Copy as** copies paths, names, shell-quoted paths or file URIs. **Show link target** opens the linked file's folder and selects it. **Forget** removes an item from Recent.
- **Move to new folder** moves several selected files into a newly named folder and opens inline rename. The Undo tile on the background menu shows the action Ctrl+Z will take back.
- Right-click a drive, server, saved search, desk or location crumb for its actions. **Close others** and **Close to the right** keep pinned desks.
- A photo's menu opens **Mark up** or rotates the file left or right. **Undo Rotate** restores the original file, and Redo reapplies the same rotated bytes. Animated GIF and WebP keep their frames, timing and loops. Lossy animated WebP files may grow because Lark writes the rotated frames losslessly. **Mount ISO** needs UDisks2. **Open as administrator** needs Dolphin and kio-admin.

## Finding files

Start typing in a folder, or press Ctrl+F, to open the find field over the top strip. The folder filters to names containing the text as you type, and the list below offers matching files in the folder, folders to go to, **Search all of Home** for filenames, and commands such as New folder or Show hidden files with their shortcuts. Type a path starting with `/` or `~` to jump to a folder. Up and Down pick a result and Enter runs it. Picking a file in a search of Home keeps those results visible. Enter with nothing picked keeps the filter. Escape closes the field and restores the selection, its lead and range anchor, and the scroll position.

**Find files with more options** in the field, Ctrl+Shift+F or **More filters** on a search opens Find Files, which matches part of the name, a filename glob, kind, tags, size, modification dates and text in the first 256 KiB of each file. Name, glob and text ignore case. A file must match every field you fill in, and every tag you pick. Tab and Shift+Tab move between the controls, Enter searches, and saves the search too once Save as has a new name. Escape closes. It searches this folder, its subfolders or all of Home. It skips hidden files and folders unless hidden files are shown, and it doesn't follow symlinked folders. Give a search a name to save it in the places column. A new search can't take the name of another saved one.

## Previewing files

Press Space to preview a file in a window of its own, over the folder. The folder keeps its keys: use the arrows to browse, or Left and Right to cycle through a selection. Enter opens the current file, Delete moves it to the Trash and Ctrl+Z brings it back. Space or Escape closes the preview. Click another file in the folder and the preview follows, on any desk.

Click the preview or use F6 to give the viewer the keyboard, and Enter and Delete stop acting on the file. Escape returns the keys to the folder and a second Escape closes the preview. Tab moves through the window's controls. The preview steps aside while a dialog is open.

Press Ctrl+I or click the details tool in the folder header to open details in its own tile. Click the permissions value to edit it in Properties. With several items selected, details shows the count and total size. Escape in details returns the keyboard to the folder and leaves the tile open.

Some files get an interactive viewer inside the preview:

- **Photos** (PNG, JPEG, GIF, WebP). Scroll to zoom around the pointer, scroll sideways to pan, or use the zoom buttons, Actual size and Fit. Mark up the photo with a marker, highlighter, arrow, curved arrow, rectangle, ellipse or magnifier, in six colors and three widths. Undo and Redo cover the marks. **Save copy** writes a full-size PNG beside the original, named `<name> annotated.png`, then `<name> annotated 2.png` and so on. The original is never changed and no existing file is replaced. Marks are dropped when the preview closes or moves to another file, so save first. GIFs show their first frame.
- **Video and audio**. Plays inline. Click the video or the play button to play or pause, and use the seek bar, mute and volume below it. Video shows at up to 1280 × 720 and 30 frames per second.
- **PDFs and office documents**. Every page, with page buttons, zoom from 10% to 400% and scrolling. Lark converts a private copy of each DOCX to PDF with WordCraft. LibreOffice converts other office files and serves as a DOCX fallback, with macros disabled.
- **3D models** (OBJ, STL, glTF and GLB). Drag to turn, Shift-drag, middle-drag or right-drag to move, scroll to zoom, double-click or **Reset** to start over. **Wireframe** shows the mesh.
- **Folders, archives and tables** (ZIP, tar, compressed tar, CSV, TSV). A read-only table you can sort by clicking a column. Click a folder row to open it, and the up button to go back, never above the item you previewed.

With the viewer focused, Space plays or pauses media and Page Up and Page Down turn document pages. While marking a photo, Ctrl+Z undoes, Ctrl+Shift+Z or Ctrl+Y redoes, Delete removes the selected mark, Ctrl+D duplicates it, Ctrl+] and Ctrl+[ move it forward or back, and Ctrl+S saves a copy. Close the preview to stop playback. In the Trash, photos and documents have a read-only preview and Enter cannot open the previewed file.

Other files show bounded text, a hex dump of the first 16 KiB, or their icon and size. Lark recognizes files by extension, so a file with an unusual extension may get only the plain preview. If a helper is missing or a file can't be decoded, the preview says so and the file stays browsable.

Preview limits:

- Photos to edit: up to 256 MB, 16,384 pixels on a side and 64 megapixels.
- Documents: office files up to 256 MB, 2,000 pages, 90 seconds to convert.
- 3D models: up to 96 MB, including glTF buffers, and 750,000 triangles. A glTF reads buffers only from its own folder and never from the network.
- Tables: up to 10,000 rows. CSV and TSV files are read up to 4 MiB, 64 columns and 200 characters per cell.
- Text: the first 64 KiB, with lines over 400 characters cut.

## Working with files

- Drag to a folder or the other folder tile to copy. Hold Shift while dropping to move. Files dropped in from other apps land the same way.
- On Wayland, drag files or folders from a tile into another app or onto the desktop. Lark offers a copy and keeps the originals. If Plasma asks, choose **Copy Here**.
- Drag folders onto the "Drop to pin" slot that opens below the favorites to pin them last, or onto the line between two favorites to pin them there. Pinning never copies or moves anything, and files are left out.
- Press Ctrl+Shift+C or choose **Hold in tray** to collect files across folders. You can also drag them to **Hold here** at the foot of Places. The tray lasts until you empty it, drop its contents or close the window. Your clipboard stays separate.
- Open a destination folder and press Ctrl+Shift+V to copy the tray there. The tray has **Drop here**, **Move here** and a button that empties it. The folder background menu has both drop commands. Drag the stack onto a folder, tile or place to copy, or hold Shift to move. Lark skips files that changed or went missing and tells you how many. **Move here** leaves files in the tray if they already sit in that folder.
- The destination drive shows progress and the estimated time left. Click the drive to open or close the queue. Transfers run one at a time. Pause, resume or cancel there. When a name is taken, choose **Keep both**, **Skip** or, for items of the same kind, **Replace**. Replace sends the existing item to Trash. Choose **Merge** for two folders, and the queue asks about their clashing children. **Apply to all remaining** repeats your choice wherever it applies in that transfer. A failed transfer offers Retry. After a successful transfer the drive offers **Undo** for six seconds. If another transfer starts on that drive, the finished job and **Undo** appear above it in the queue. Close the queue to find **Undo** on the drive's progress line.
- Ctrl+Z cancels the newest transfer if it is still running. Undo and redo cover copies, moves, Trash, renames, file and folder creation, extraction, permissions and rotation. Undoing a copy, creation or extraction moves the results to Trash. Undo and redo skip items that have changed since Lark last acted on them.
- Select several items and choose **Batch rename** to rename them by find and replace or by numbering, with a preview of every new name.
- Trash combines the home Trash with those on mounted drives. Right-click a trashed item and choose **Put back**. If the original name is taken, Lark keeps both. Hold Shift in the item menu for **Delete permanently**, or press Shift+Delete. Both ask for confirmation. **Empty Trash** is in the Trash place menu, the Trash background menu and the one field. Files added or changed after the confirmation opens stay on disk. Lark reports how many entries it kept. Permanent deletion cannot be undone.
- **Disk usage** shows a folder's children in order of size and fills the total in Details and the list's Size column. You can also calculate the total from Details.
- In a folder's background menu, **New file** offers a blank file, a text file and the files in your XDG Templates directory. The new name opens for editing. **Create link** makes a relative symlink next to a selected item. Hold Alt to choose a destination for **Create link**.
- **Compress** writes ZIP, tar or tar.gz. **Browse archive** opens ZIP, tar and tar compressed with gzip, xz, Zstandard or bzip2. **Extract archive** extracts those formats to a new folder beside the archive. For a single `.gz`, `.xz`, `.zst` or `.bz2` file, it removes the compression suffix. 7z and RAR extraction needs an optional helper. Lark refuses unsafe entries and chooses a free name if the destination already exists.
- **Properties** shows type, location, size, owner and dates, and edits read, write and execute permissions. A permission change applies at once to every selected item.
- **Open terminal here**, or **Open in** → **Terminal** on a folder, starts your terminal. Lark uses Plasma's configured terminal, then `$TERMINAL`, then `xdg-terminal-exec`, then the first common terminal it finds, such as Konsole, GNOME Terminal, Ptyxis, kitty, foot or xterm.

Moves need a filesystem that supports `renameat2` with `RENAME_NOREPLACE`. Lark uses it to protect existing names. Copying to and from FUSE mounts, such as network servers and cloud accounts, works: Lark writes each copy straight under its final name. Moving to or from a FUSE mount is refused, and Lark suggests copying instead.

## Servers and cloud accounts

Pair a device in KDE Connect. While it is reachable, its name appears in places with the battery level if available. Click to browse its shared folders over SFTP. To send files, drag them onto its row or right-click and choose **Send to ⟨device⟩**, or **Send via KDE Connect** when several devices are reachable. Lark reports when KDE Connect accepts the files. KDE Connect handles delivery.

On Plasma, right-click one image and choose **Set as wallpaper**, then **Desktop**, **Lock screen** or **Both**. Lark sets every desktop of the current activity, as Dolphin does.

For USB, unlock the phone and select file transfer (MTP). Click its row to browse. **Eject** unmounts a GVFS phone. With KIOFuse, **Disconnect** leaves the folder and lets the desktop expire it. Hide both kinds of devices in **Settings → Places → Devices**.

**Connect to server…**, at the end of the servers in the places column, opens SMB, SFTP and WebDAV addresses. Lark doesn't talk to servers itself. KIOFuse mounts the server as a local folder, or GVFS when KIOFuse isn't installed, and the desktop asks for any password. Saved locations keep the name and address only, never a password. The dialog also lists servers that GVFS or Avahi already found on the local network.

**Add account**, at the end of the cloud accounts, sets up Google Drive, OneDrive, Dropbox or WebDAV through rclone. rclone runs the sign-in, opening your browser for the first three, and stores every token. Connecting mounts the account at `~/Cloud/<name>`. Lark only mounts on a missing or empty folder and only unmounts what it mounted there.

### Dropbox, Google Drive and OneDrive

Right-click one file or folder in a Lark mount and open the provider submenu. **Copy public link** can give anyone with the link access. Dropbox and OneDrive also offer **Request 7-day public link**. Check the expiry on the website before sending it. A plan may disallow expiry, or the provider may return an existing link. To stop sharing, use the website or a sharing control offered by Dropbox. The rclone backends checked in 1.76.1 ignore `--unlink` and can create a public link instead.

**Open on website** and the history command use the item's web page. Dropbox also has a history page. OneDrive opens the parent or home page with a notice if the item ID lacks a usable personal OneDrive address. Google Docs, Sheets and Slides in the default rclone export formats open in the browser. Regular Office files open with the desktop app. The browser uses its own signed-in account.

Right-click an account to open its cloud trash, manage accounts or pause and resume uploads. Pause limits that mount to one upload byte per second. It doesn't stop downloads or separate sync commands. Google accounts can show **Shared with me**, **Starred** and individual **Shared drives**. Disconnect a place before hiding it. Where rclone reports the quota, the account shows a storage ring. Reconnect older mounts to enable the private control socket.

If Dropbox is running, its local folders appear separately. The app supplies its own actions, including link sharing and pause when available. For a synced folder, **Online-only (exclude folder)** uses Dropbox selective sync. The folder disappears from disk. Right-click the account and choose **Include** to get it back. For individual files or clients without selective sync, use a Dropbox rclone account for offline controls. Lark cannot tell whether two Dropbox logins belong to the same person, so it only shows rclone quota on the rclone row.

### Offline copies

A cloud badge means online-only, arrows mean syncing, a check means synced, a download mark means available offline and a warning means a sync error. **Make available offline** downloads a file or folder into Lark's local data folder, normally `~/.local/share/lark/offline`. Open the copy below the account even while disconnected. Opening the pinned item in the mounted folder also uses that copy.

After editing, reconnect and choose **Sync offline copy** on the original item. This is a manual two-way sync. Close editors first. A conflict keeps both versions with “conflicted copy” in their names. If rclone refuses a large change, inspect both locations before reconciling. **Online-only** checks the remote bytes again and removes the verified local copy. Pending uploads, extra files or different bytes block release. Checking can download the whole item again.

These integrations have been exercised with disposable storage and a simulated Dropbox socket. All three live providers remain untested.

## Customizing

Settings (Ctrl+, or the gear button in the top strip) has these sections, each a list of switches and choices that apply and save at once:

- **Appearance**: translucency (blurred on Wayland compositors that support it; on by default, and an older `translucent_sidebar` or `translucent_window` value in the settings file is ignored), icon size, the built-in schemes, installed KDE color schemes, and System, which uses Plasma's colors on KDE and follows light or dark mode elsewhere.
- **Places**: width, and whether drives, space used, devices and tags show.
- **General**: default view, remembering a view per folder, hidden files, reopening desks from last time, and whether Tab switches between two folder tiles. By default a view change applies to every folder. Turn off **Folders first** to sort folders and files together in every view and in folder and archive previews. Size uses the directory entry’s size on disk, excluding its contents.
- **Scrolling** controls the trackpad and mouse wheel separately. Set trackpad speed from 25% to 300%. The 100% default matches other KDE apps, and momentum starts on. Set the wheel to 1 to 10 lines per notch or move the slider all the way left to follow Plasma, which falls back to three lines when no value is set. Smooth scrolling starts on. Reduced motion turns off both animations.
- **Menus** and **Folder header**: show or hide each context menu command and each tool beside a folder's name.
- **Extensions**: show or hide each KDE service menu and Lark action.
- **Shortcuts**: every command and its keys. Type to filter, click a command and press the new keys. Lark names a command that already uses them; press them again to move them. **Reset** restores one command and **Reset all** every one.

Lark turns off its animations when Plasma's animation speed is set to instant (`AnimationDurationFactor=0`), when GNOME's `enable-animations` is off, or when you start it with `LARK_REDUCE_MOTION=1`. The desktop setting is read just after startup, so the first frames may still animate.

### Extensions

Lark reads compatible KDE service menus from `kio/servicemenus` under the XDG data directories. User entries must be executable, as KDE requires. Dolphin's binary plugins are not supported.

A Lark action is a `*.action` file in `~/.local/share/lark/actions/` (or `lark/actions/` under any `$XDG_DATA_DIRS` entry):

```ini
[Lark Action]
Name=Make Executable
Exec=chmod u+x %F
Icon=document-edit
```

`Exec` needs exactly one of `%f` (one file), `%F` (all selected files), `%u` or `%U` as a whole word. Each path becomes its own argument, and no shell runs. An optional `MimeType=` line such as `image/png;` or `image/*;` limits the action to matching files. An optional `Icon=` names a theme icon for the menu row, as a service menu's does; Lark shows it when the theme has a one-color (`-symbolic` or action) version, and leaves the slot empty otherwise. Lark skips action files that anyone but you or root can change.

## Saved data

Lark shares the Urgent, Print, Ideas, Portfolio, Work and Personal tags with Dolphin through each file's extended attributes. Baloo helps fill the tag locations with files tagged outside Lark. Lark also checks paths it has tagged itself, including when Baloo is unavailable. On upgrade, Lark copies tags already in settings to the files that still exist. It keeps tags in settings for files whose filesystem refuses them.

Preferences, fallback tags, the tag path cache, favorites and saved searches live in `~/.config/lark/settings.json`. Saved servers live in `~/.config/lark/network.json`, the Google places you show in `~/.config/lark/google-places.json`, and desks for the next start in `~/.config/lark/session.json`. Each window saves only what it changed, so windows open at once keep each other's changes, down to single favorites and folders. If two change the same one, the later change wins. Opened files are added to `~/.local/share/recently-used.xbel`, shared with other apps. Thumbnails live in `~/.cache/lark/thumbnails`. `$XDG_CONFIG_HOME` and `$XDG_CACHE_HOME` move them.

## Portability limits

- Lark builds for Linux only. It links Wayland libraries directly.
- Clipboard exchange with other apps and window blur work on Wayland only. On X11, copy and paste stay inside Lark.
- You can drop files into Lark from other apps on Wayland and X11. Dragging out works only on Wayland.
- KDE color schemes, the Plasma terminal setting, service menus and KIOFuse are KDE features. Elsewhere Lark falls back to its own schemes, `$TERMINAL`, Lark actions and GVFS.

## License and credits

Lark is available under the [MIT License](LICENSE). The vendored [GPUI](vendor/gpui/LARK-PATCH.md) keeps its [Apache 2.0 license](vendor/gpui/LICENSE-APACHE). Noto Sans is distributed under the [SIL Open Font License](src/ui/preview/photo/labels/OFL.txt).

DOCX conversion uses [WordCraft](https://github.com/storytold/wordcraft), licensed under MIT or Apache 2.0.
