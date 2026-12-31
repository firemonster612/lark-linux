# Lark

Run `make check` before handoff. CI runs the same command. It needs FFmpeg, ffprobe, pdftoppm and jq. The final link needs `libxkbcommon-x11-dev`. Install the development package before linking, or set `LIBRARY_PATH` to a directory with the matching `libxkbcommon-x11.so` link. Use `make quick` during development to skip the tool check and final build.

`scripts/check-structure.sh` runs first in `make quick`. It fails a source file over 1,200 lines, a module named for a kind (`helper`, `utils`, `common`, `manager`), and any `#[allow(...)]`. Split by job, name files for what they export, and fix lints at the cause. It then runs `scripts/check-banned-calls.sh`, which bans calls in product code; each error names the replacement, and `scripts/bans/` lists the exceptions with their reasons.

Property tests (proptest) guard pending tag edits, undo history, archive extraction and offline publish: the `properties.rs` beside `src/browse/tags.rs`, `src/ops/history.rs`, `src/archive.rs` and `src/ui/cloud/offline.rs`. A `sync.json` beside each lists the files it covers with their SHA-256 hashes, and `scripts/check-property-sync.sh` fails when a covered file's contents change. Update the test to match, run it, then record the new hashes with `scripts/check-property-sync.sh update <dir>/sync.json`. `PROPTEST_CASES=20000` runs deeper, and a failure's `PROPTEST_RNG_SEED` replays it.

Read SPEC.md for intended behavior. README.md is the user guide and lists optional helpers. ROADMAP.md separates shipped from planned work. Update all three when behavior changes, and don't claim testing that didn't happen.

The library in src/lib.rs owns file operations, archives and previews. Keep blocking calls off the GPUI thread. Never pass user input through a shell. Test filesystem changes on disposable directories and verify the resulting files on disk.

Release by fast-forwarding the public `stable` branch to a checked commit from public `main`. Installed updaters reject rewritten history.

## Design

The design is Canopy. Exact values are in `designs/CANOPY-SPEC.md`. Verify UI changes in the native window, including the desktop theme and window controls. The rebuild settled these rules:

- New motion uses `Spring`, `SpringRect` and `Presence`. A surface appears at rest on first render; only a change animates.
- Selection is ink (`theme.fg`). The accent belongs to the user: folder icons, the current place's glyph, focus rings, progress and a dialog's main action.
- The window shows no app name or logo.
- Mark what is active with a filled paper chip and weight 650. Accent bars and edge stripes are reserved for focus rings, progress, and drop and insertion marks.
- Every icon comes from the desktop theme. To add one, add a key and its theme names to `LINE_ICONS` in `src/assets.rs`.
- The preview is a window of its own, above its Lark window. Its keys go to the folder until a click or F6 gives them to the viewer. Escape hands them back before a second Escape closes the preview.

## Where to start

- `src/browse/pane.rs` owns history, sorting and selection. `src/browse/view.rs` holds the `View` and `Sort` values that settings save, so `browse` modules can name them without the pane. `src/browse/search.rs` owns search criteria. Both test without a display.
- `src/ui/browser.rs` defines `Browser`, the window's root entity, and renders it. Its `impl Browser` blocks live by job in `browser/`: `navigation.rs` moves between and reads folders, `selection.rs` selects and opens items, and `drives.rs` loads drives and mounts them.
- `src/ui/panes.rs` holds desks: in code a desk is a `Tab`, with up to two folder panes, details and queue. Capture the pane ID for delayed results and discard stale directory generations. Name tabs by key, since a queued event can arrive after a tab closed.
- `src/ui/tiles.rs` lays out the board: at most four tiles (`LIMIT`), each a `SpringRect`, with dividers. `tiles/page.rs` and `tiles/switch.rs` paint departing pages and view switches from the last painted cells, because the virtual list already holds the new listing.
- `src/ui/chrome.rs` draws tile headers, the tally that opens the selection menu, and empty states. `src/ui/chrome/trail.rs` draws the crumbs and decides what folds into "…".
- `src/ui/sidebar.rs` draws the places on the glass, drive rings, tag dots, the "Drop to pin" slot and transfer progress on drive rows. Server and cloud rows come from `src/ui/network.rs` and `src/ui/cloud/sidebar.rs`.
- `src/ui/panes/strip.rs` draws the top strip: desks, the sliding chip, the search glyph and window controls. `src/ui/frame.rs` handles client-side decorations and the glass both kinds of window are drawn on.
- `src/ui/grid.rs`, `list.rs` and `columns.rs` draw the three views. Shared names, row frames and marks live in `src/ui/widgets.rs`, so change a selection look there once.
- `src/ui/preview.rs` decides what the preview shows. `preview/window.rs` is its window: it draws the viewer and sends the folder's keys to the Lark window. Viewers live in `preview/photo`, `player`, `document`, `model` and `collection`, and each bounds what it reads. Helpers stop when the preview moves on.
- `src/ui/preview/inspector.rs` draws details. It shares the preview's metadata load (`preview/details.rs`) instead of reading the file again.
- `src/ui/field.rs` is the one field. `field/results.rs` builds its groups without a window. Add a command to `field/commands.rs` and the field offers it.
- `src/ui/keymap.rs` holds every key binding as one table of commands. Settings' Shortcuts section and menu labels read it. `src/browse/session.rs` saves desks for the next start, `src/browse/recent.rs` reads and writes `recently-used.xbel`, and `src/browse/list_columns.rs` lays out List columns.
- `src/ui/menu.rs` opens and places menus. `menu/sheet.rs` draws and animates them, `menu/keys.rs` moves the highlight, and `menu/rows.rs` defines their commands. `src/ui/glyphs.rs` names each command's icon for the menus and the field alike. Hideable ids live in `src/ui/preferences/controls.rs`; keep them stable once released.
- `src/ui/tray.rs` holds files per window, apart from the clipboard. `src/ops.rs` records each held item's device, inode, size and time, and a drop skips items that changed.
- `src/ops/transfer.rs` plans and runs copy and move, `ops/copy.rs` copies a tree and removes a move's unchanged originals, and `ops/placed.rs` fingerprints what undo may take back.
- `src/ui/actions.rs` connects the clipboard, drag, Trash and undo to `src/ops.rs`. `actions/transfer.rs` queues copies and moves and settles their results, and `actions/trash.rs` trashes and puts back. `actions/queue.rs` runs one transfer at a time, and `actions/transfers.rs` draws the queue tile and resolves the destination drive. Keep failures available for retry.
- `src/ui/widgets/nav_row.rs` is the row of the places column and of Settings' section list; build any list of places to go from it. `widgets/icon_button.rs` is the 30 px glyph button of the strip, window controls, tile headers and viewer toolbars. Every tooltip uses `widgets::tip` or `tip_below`; GPUI keeps them warm (see `vendor/gpui/LARK-PATCH.md`).
- `src/ui/widgets/body_text.rs` renders selectable read-only text and web links. Give each block a stable ID. Text previews use `scroll_lines` to keep one selection across virtual rows. The context menu uses `TextMenu` in `src/ui/menu.rs`.
- `src/ui/widgets/dialog.rs` is the frame every dialog opens in, and `widgets/controls.rs` the controls they share. A closed dialog stays drawn until `Modal::tick` returns `None`.
- `src/ui/motion/` holds `Spring`, `SpringRect` and `Presence`. `motion::enabled` is false under reduced motion; draw the final frame then.
- `src/ui/surface.rs` holds the shadows (`sheet`, `raise`, `float`, `print`) and `ring`, the outline of hairlines and focus rings.
- `src/ui/theme.rs` holds the palettes and `glass(blurred)`, which turns opaque when the compositor can't blur. `theme/kde.rs` reads KDE schemes and Plasma's `AccentColor`, and `src/assets/accent.rs` recolors folder icons with it.
- `src/assets.rs` and `src/assets/freedesktop.rs` index the freedesktop theme's icons on a thread while the window opens. The first frame waits for them.
- `src/ui/blur.rs` asks the compositor for blur through ext-background-effect, sharing GPUI's Wayland display.
- `src/ui/regions.rs` moves the keyboard between regions with F6. `src/ui/scroll.rs` draws scrollbars and applies the touchpad glide and wheel easing that `scroll/kinetic.rs` computes.
- `src/ui/preferences.rs` renders Settings and owns its keyboard. `preferences/sections.rs` lists each section's rows and controls. The saved format and defaults live in `src/browse/settings.rs`. Test both global and per-folder views.
- `src/archive.rs` reads and writes ZIP and tar in Rust. `src/ui/properties.rs` edits permissions.
- `src/ui/app_actions.rs` loads service menus and `.action` files. `src/ui/menu/desktop.rs` resolves the terminal and Open With. Check the actual target folder and file contents when testing them.
- `src/ui/network/` mounts servers through KIOFuse or GVFS. `src/ui/cloud/` drives rclone; `cloud/setup.rs` adds an account. Neither may read or store passwords or tokens.
