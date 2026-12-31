# Canopy native design specification

Coordinates and dimensions are unscaled CSS pixels in the 1280 × 800 window (#app). Coordinates are window-relative unless a section names another origin. Functions and selectors in parentheses name where each value came from in the HTML mockup, which is no longer kept. "Not in the mockup" marks what the mockup left undecided. Theme differences follow the token table.

## 1. Colors

| Token or use | Light | Dark | Applied to |
|---|---|---|---|
| `--glass` | `linear-gradient(170deg,#fbfbfacc,#f3f3f2c4)` | `linear-gradient(170deg,#161618eb,#111113e6)` | Translucent window background and scrim (#app, #app.dark). |
| `--paper` | `#fdfdfc` | `#2f2f33` | Active folder sheet, current desk/place chips, floating menu/field/results/popover, navigation overlay, selected filename foreground, tray photo border, inner menu tag ring (#app, #app.dark, .tile.sheet.active, #desks [data-desk].current, .place.chosen, #menu, #field, #results, #popover, renderFolder, .file.selected .name, .stack img.art:not(.icon), .mtags button.on .dot). |
| `--paperLow` | `#f5f5f4` | `#252528` | Inactive folder sheet (#app, #app.dark, .tile.sheet). |
| `--ink` | `#1c1d1f` | `#ecebe8` | Primary text, selection outline and chip background, hovered glyphs, current desk, active title, selection tally, live drive detail, highlighted drop borders and tag outlines (#app, #app.dark, .file.selected .thumb, .file.selected .name, .glyph:hover:not(:disabled), #desks [data-desk].current, .head .crumb.here, .head button.count, .drive.live small, #tray.over .hold, .edge, .tags button.chosen, .mtags button.on .dot). |
| `--pencil` | `#5d6066` | `#b4b5b8` | Secondary text and glyphs, used-space arc, divider mark, tray target border (#app, #app.dark, .glyph, .gauge .arc, .divider:after, #tray.target .hold). |
| `--hover` | `#1c1d1f12` | `#ecebe81a` | Enabled button hover, keyboard-hot menu row, selected field result, rename input, tray hover target and tile edge target (#app, #app.dark, button:hover:not(:disabled), .mi.hot, .result.focus, #popover input, #tray.over .hold, .edge). |
| `--rule` | `#1c1d1f1f` | `#ecebe824` | Hairlines on floating sheets, menu separators, drive/meter tracks, unselected thumbnail hover outline and result focus inset (#app, #app.dark, #menu, #field, #results, #popover, .mrule, renderPlaces, .meter, .file:hover:not(.selected) .thumb, .result.focus). |
| `--edge` | `transparent` | `#ecebe82e` | Hairline around raised paper in dark palettes: every sheet, chip, menu, dialog and tile that takes `--sheet`, `--raise` or `--float`. Shadows vanish on dark glass, so dark surfaces separate by a lightness step plus this edge. Photos (`--print`) take no edge. Native token `Theme::edge`. |
| `--accent` | Blue `#3daee9` by default | Same | Folder art receives the accent through `LARK_ICONS.image(name, accentNow)`. Chosen place's direct SVG, focus outline and live copy progress use the accent (accents, accent, picture, .place.chosen>svg, :focus-visible, .live .gauge .arc, .meter b). |
| Place/drive glyph mix | `color-mix(in srgb,var(--ink) 78%,transparent)` | Same formula with dark ink | Direct place glyphs and glyphs within drive rings (.place>svg, .ring>svg.pg). |
| Scrollbar | `#80808060` thumb, `transparent` track | Same | File page (.page). |
| Tag fill | `tag(id).color` | Same | Tag dots in places, files, captions, details and menus. Tag colors live in `Tag::color` in `src/browse/tags.rs`. |
| Clear fill | `transparent` | Same | Resting tray border, gauge track's interior uses SVG `fill="none"`, base buttons and inputs use `background:none` (#tray .hold, renderPlaces, button,input). |

All four choices are Blue `#3daee9`, Violet `#926ee4`, Orange `#e9643a` and Green `#2fb15a` (accents). The controls just outside the window keep a `#f4f4f3` background, `#1c1d1f` primary text, `#5d6066` secondary text, `#1c1d1f12` hover, `#1c1d1f10` pressed theme fill and `#3daee9` focus accent in both themes. Swatch fills come from `--c` (.lab, .lab .switch button, .lab .switch button[aria-pressed=true], .lab small, .lab small b, .lab .swatch i, accents).

Shadow tuples are `(x offset, y offset, blur, spread, color)`. CSS resolves an omitted spread to zero. Layers are in source order.

| Shadow | Light layers | Dark layers | Applied to |
|---|---|---|---|
| `--sheet` | `(0,1,1,0,#1c1d1f17)`, `(0,2,4,-2,#1c1d1f24)` | `(0,1,1,0,#0008)`, `(0,2,5,-2,#0009)`, `(0,0,0,1,var(--edge))` | Inactive sheet, active desk chip, chosen place chip (#app, #app.dark, .tile.sheet, #desks [data-desk].current, .place.chosen). |
| `--raise` | `(0,1,1,0,#1c1d1f14)`, `(0,4,7,-3,#1c1d1f24)`, `(0,14,24,-12,#1c1d1f4d)` | `(0,1,1,0,#0009)`, `(0,4,8,-3,#0009)`, `(0,14,26,-12,#000d)`, `(0,0,0,1,var(--edge))` | Active sheet (#app, #app.dark, .tile.sheet.active). |
| `--float` | `(0,1,2,0,#1c1d1f24)`, `(0,16,32,-12,#1c1d1f5c)` | `(0,1,2,0,#0009)`, `(0,16,32,-12,#000e)`, `(0,0,0,1,var(--edge))` | Menu, field, results, rename/create popover (#app, #app.dark, #menu, #field, #results, #popover). |
| `--print` | `(0,1,2,0,#00000030)`, `(0,22,34,-18,#00000085)` | `(0,1,2,0,#0009)`, `(0,24,36,-18,#000)` | Photo preview and details sample art (#app, #app.dark, .flight.photo, .info .sample img.art). |
| Window rim and drop shadow | inset `(0,0,0,1,#ffffffa0)`, `(0,24,60,0,#0a0f1a52)`, `(0,2,8,0,#0a0f1a33)` | inset `(0,0,0,1,#ffffff24)`, `(0,24,60,0,#0008)` | Window (#app, #app.dark). |
| Floating sheet hairline | `(0,0,0,1,var(--rule))` | None; `--float` already ends in the `--edge` hairline | Layer appended to `--float` (#menu, #field, #results, #popover). |
| Thumbnail | `(0,1,1,0,#0000001f)`, `(0,2,4,-2,#0000003d)` | Same | Photo art. Icon art suppresses this shadow (img.art, img.art.icon). |
| Tray photo | `(0,1,1,0,#0003)`, `(0,4,6,-3,#0006)` | Same | Replaces the thumbnail shadow (.stack img.art:not(.icon)). |
| Tag dot | inset `(0,0,0,1,#0000001a)` | Same | Default dot (.dot). |
| Chosen place tag | inset `(0,0,0,1.5,var(--ink))` | Same token | Button around the dot (.tags button.chosen). |
| Active menu tag | `(0,0,0,2,var(--paper))`, `(0,0,0,3.5,var(--ink))` | Same tokens | Replaces default dot inset (.mtags button.on .dot). |
| Active field result | inset `(0,0,0,1,var(--rule))` | Same token | On top of hover-colored fill (.result.focus). |
| Active accent swatch | inset `(0,0,0,1.5,#1c1d1f)` | Same | Demo controls only (.lab .switch .swatch[aria-pressed=true]). |

Dark surface rule. Each dark palette steps glass, then `--paperLow`, then `--paper`, each lighter than the last, and edges raised paper with `--edge`. Graphite's steps are `#161618`, `#252528` and `#2f2f33`. `--pencil` holds at least `6:1` on `--paper` in dark palettes and `4.5:1` in light ones. A KDE dark scheme maps the same way: the darker of its View and Window backgrounds becomes the glass at `92%`/`90%` alpha (the bottom stop `20%` toward black), `--paperLow` and `--paper` are that color mixed `8%` and `12%` toward the View text, `--rule` is the text at `14%`, `--hover` at `10%`, `--edge` at `18%`, and `ForegroundInactive` moves toward the text color until it reaches the ratio above. Light KDE schemes keep View as paper and Window as glass.

Selection colors are `--ink` for the outline and name chip and `--paper` for selected text (.file.selected .thumb, .file.selected .name). Global keyboard focus is an `--accent` solid outline, width `2` and offset `-2` (:focus-visible). Disabled buttons render at opacity `.38` (button:disabled). Divider mark, breadcrumb separator and destination drop state have their own treatment in §§4–6. The native build replaces the inverted name chip and row: a selected row or name chip fills with `--ink` at `16%` (`9%` when idle), the name takes weight `600` and keeps `--ink` text; the thumbnail outline stays `--ink`.

## 2. Type

Use `system-ui,sans-serif` with a `14px` base. `button,input` inherit the font. In the table, `normal` is the inherited CSS default weight (400) or line height, and `normal` letter spacing is the default. Fixed control heights are box heights. All rows inherit `tabular-nums`, including shortcut text with `font:inherit` (body, button,input, #app, .mi kbd).

| Text role | Size | Weight | Line height | Color | Letter spacing | Numerals | Source |
|---|---:|---|---|---|---|---|---|
| Desk name | 14 | normal / 650 current | normal | `--pencil` / `--ink` current | normal | tabular-nums | (#desks [data-desk], #desks [data-desk].current) |
| Place name | 14 favorites, 13.5 other | normal | normal | `--ink` | normal | tabular-nums | (.place, .place.fav) |
| Current place | 14 favorites, 13.5 other | 650 | normal | `--ink` | normal | tabular-nums | (.place, .place.fav, .place.chosen) |
| Drive name | 13.5 | normal / 650 chosen | normal | `--ink` | normal | tabular-nums | (.place, .drive, .place.chosen) |
| Drive detail | 12 | 400 | normal | `--pencil` / `--ink` live | normal | tabular-nums | (.drive small, .drive.live small) |
| Network protocol / Trash count | 12 | 400 | normal | `--pencil` | normal | tabular-nums | (.place .aside) |
| Ancestor crumb / slash | 13 | normal | normal | `--pencil`, slash opacity `.55` | normal | tabular-nums | (.head, .head .crumb, .head .sep) |
| Folder title | 18 active, 16 inactive | 700 active, 650 inactive | normal | `--ink` | normal | tabular-nums | (.head .crumb.here, .sheet:not(.active) .head .crumb.here) |
| Tile tool | Visible text not in the mockup. Button inherits 13, tooltip typography not in the mockup. | normal | normal | Glyph `--pencil` / `--ink` on hover | normal | tabular-nums | (.head, .glyph, .glyph:hover:not(:disabled), btn, renderHeader) |
| File name | 13.5 | normal | 20 | `--ink` / `--paper` selected | normal | tabular-nums | (.tile, .file .label, .file.selected .name) |
| File second line | 12 | normal | 16 | `--pencil` | normal | tabular-nums | (.file .sub) |
| List heading / metadata | 12 / 12.5 | normal | normal | `--pencil` | normal | tabular-nums | (.file .meta,.columns, .columns) |
| Item count / selection count | 12 / 12.5 | normal / 600 | normal | `--pencil` / `--ink` | normal | tabular-nums | (.head .count, .head button.count) |
| Caption title | 15 | 650 | normal | `--ink` | normal | tabular-nums | (.tile, .caption strong) |
| Caption detail / step count | 12.5 / 12 | normal | normal | `--pencil` | normal | tabular-nums | (.caption .facts, .caption .steps) |
| Details and queue title | 15 | 650 | normal | `--ink` | normal | tabular-nums | (.tile, .info h2) |
| Details label | 13 | normal | normal | `--pencil` | normal | tabular-nums | (.fileInfo, .fileInfo>span:first-child) |
| Details value | 13 | normal | normal | `--ink` | normal | tabular-nums | (.tile, .fileInfo, .fileInfo>span:last-child) |
| Menu row | 13.5 | normal / 650 current sort menu row | normal | `--ink`, disabled opacity `.38` | normal | tabular-nums | (#menu, .mi, .mi.on, button:disabled) |
| Menu shortcut | 12 | inherits row | normal | `--pencil` | normal | tabular-nums | (.mi kbd) |
| Inline sort options | 12 | normal / 650 selected | normal | `--pencil` / `--ink` selected | normal | tabular-nums | (.msort button, .msort button.on) |
| Field input | 14.5 | normal | normal | `--ink`, placeholder color not in the mockup | normal | tabular-nums | (#field input,#popover input) |
| Field result / group and hint | 13.5 / 12 | normal | normal | `--ink` / `--pencil` | normal | tabular-nums | (#results, .result, #results .group, .result small) |
| Notices / Undo | 13 | normal / 650 Undo | normal | `--ink` | normal | tabular-nums | (#notice, #notice button) |
| Tray count / hint / verbs | 13.5 / 13 / 12 | 600 / normal / normal | normal | `--ink` / `--pencil` / `--pencil`, hovered verb `--ink` | normal | tabular-nums | (#tray, #tray strong, #tray .hint, #tray .verbs button, #tray .verbs button:hover) |
| Queue file/remaining and controls | 13 | normal / 600 controls | normal | `--ink`, remaining `--pencil` | normal | tabular-nums | (.tile, .queue .now, .queue .now span:last-child, .queue .controls button) |
| Drive Undo | 12 | 650 | normal | `--ink` | normal | tabular-nums | (#app, .driveRow .undoCopy) |
| Empty message / edge drop text | 14 / 13 | normal | normal | `--pencil` / `--ink` | normal | tabular-nums | (body, .empty, .tile, .edge) |
| Rename/create input / buttons | 13.5 / 13 | normal, last button 650 | normal | `--ink` | normal | tabular-nums | (#popover, #popover input, #popover .line button, #popover .line button:last-child) |

## 3. Window frame

- Window corner radius `12` and clipped contents. The backdrop has `blur(30px) saturate(1.15)`. Scrim opacity is in the gradient stops. Light `#fbfbfa` at `0xcc/255` and `#f3f3f2` at `0xc4/255`. Dark `#1b1b1d` at `0xda/255` and `#131315` at `0xd4/255`. Glass uses its window shadow and inset rim from §1 (#app, #app.dark).
- The top strip is `52` high. From the left it starts with empty glass, then the desk switcher at `x=208`, with `max-width:600px` and `2` gap. The native build runs the places column to the window's top and starts the strip at the board, so the first desk chip's left edge is the board's left edge at any places width. Desk names are `30` high with `0 11` padding. Each name reserves its weight-650 width through a hidden, zero-height duplicate. The current desk has `--paper`, `--sheet` and the shared `5` button radius. The `add` glyph follows the desk names. Natively, with more than one desk, each desk holds a close control at the right end of its name: a `16` `window-close-symbolic` glyph in a round `24 × 24` target with `--hover` fill on hover, `4` after the name and `3` from the desk's right edge (padding `0 3 0 11`). It shows on the current desk always and on others on hover, and the room is reserved so the name never moves. Desk and close tooltips open below the desk. Initially the first desk is active with one grid tile, Name sorting and no selection. Initial names come from `base(start.path)` and `base(home+'/Documents')`. A desk keeps the name of its starting folder as the tile navigates. See §12 for notices in the open space before the right controls (#desks,#right, #desks, #desks [data-desk], #desks [data-desk].current, #desks [data-desk] span:after, button, makeDesk, tile, renderDesks, navigate, notify).
- The right group is inset `12` from the right. It holds Settings (native only, theme `configure`/`settings-configure` icon, tooltip `Settings (Ctrl+,)`), Find, then Minimize, Maximize, Close window, with `search`, `minimize`, `maximize` and `close` glyphs. The outer gap is `4`, with `12` additional left margin on the controls group. Controls have `2` gaps. All the buttons and the add button are `30 × 30`. Natively, every glyph button (strip, window controls, tile headers, viewer toolbars) is this `30 × 30`, radius `5` button, with the `2` inset accent focus outline of §1, and window controls are tab stops. The native build draws their glyphs at `16 × 16`, requested at the theme's 16 px size with `-symbolic` names first. Window buttons are disabled at opacity `.38` (#right, #right .controls, .glyph, icon, btn, button:disabled).
- Window drag region, maximize/minimize/close actions, system menu and resize handles are not in the mockup (#app, #right, act). The simulated desktop positions the window at `(48,42)` on a `1376 × 884` stage. `zoom = frame.clientWidth / 1376`, frame height `884 * zoom`, transform origin top left. The stage takes the theme's imported wallpaper with centered cover. The demo starts in light unless the query says `theme=dark` (#stage, #app, #frame, theme, fit).

## 4. Places column

- Column bounds `(8,58,204,656)`. Natively the column runs the window's full height and scrolls from the top: the first row is level with the desks (top `8` natively), the places end `8` (the tile gap) before the board, and empty glass above and below the places moves the window. Place glyphs are `16` in their `20` box. It scrolls with the scrollbar hidden. Natively, Settings' section list uses the same row, at the same height, padding, chip and hover. Row width `100%`, height `30` (natively `36`, the desk height, with `8` between places), padding `0 8`, icon/name gap `11` and radius `6`. Align left and center vertically. Names ellipsize. Favorites use `20 × 20` Breeze glyphs `home`, `desktop`, `documents`, `downloads`, `pictures` for the matching names, then `folder` as fallback (#places, .place, .ellipsis, renderPlaces, icon).
- Order is favorites, drives, cloud and network together, saved searches, then tags and Trash together. The break between groups is `16`. Group headings are not in the mockup. Clicking a place applies it to the active folder. Matching `active().path` gives the place a `--paper` chip, `--sheet` shadow, `6` radius, weight `650` and `--accent` direct SVG. The drive ring's nested glyph keeps the `78%` ink mix. An enabled row on hover gets `--hover`, including when chosen (mixed into the chip's paper, so its shadow stays hidden). Weight and shadow persist on hover (.gap, renderPlaces, app.onclick, .place, .place.chosen, .place.chosen>svg, .ring>svg.pg, button:hover:not(:disabled)).
- A drive row has height `44`, gap `9` and padding `0 2 0 4`. The text is a flexible vertical stack with a `1` top margin on the second line. Its standard text is `usedGB + ' of ' + totalGB + ' GB'`. The gauge is `28 × 28`, track center `(14,14)`, radius `12.5`, stroke width `2.2` for track and arc, round arc cap. Track uses `--rule`, usage arc uses `--pencil`. The arc starts at the top and runs clockwise, with path `M14 1.5a12.5 12.5 0 1 1-.01 0` normalized by `pathLength="100"`. Dash array is `((usedGB/totalGB)*100).toFixed(2) + ' 100'` until the transfer overrides the fraction. Center a `16 × 16` glyph using `drive-root` for System, `sd-card` for SD card, `drive` otherwise (.drive, .drive .lines, .drive small, .ring, .ring .gauge, .gauge .arc, renderPlaces, updateProgress).
- Ejectable drives have a pencil `eject` glyph `16 × 16` in a `28 × 28` button at row right `4`, top `8`. Its tooltip and accessibility label are `Eject <name>`. Clicking removes the row and produces `Ejected <name>` with Undo. During the destination's live copy and while it offers Undo, eject is hidden (#places, .driveRow, .driveRow .eject, renderPlaces, eject, updateProgress, notify).
- A cloud row uses a `20 × 20` `cloud` glyph and the account string as its tooltip. A network row uses a `20 × 20` `server` glyph and a right-aligned `.aside` protocol. Saved search rows use a `20 × 20` `saved-search` glyph and `Saved search` tooltip. The first saved search matches every video. The second matches entries tagged `print` whose modification string starts with `2026-12` (renderPlaces, .place .aside, entries).
- The tags strip is `30` high with `0 3` padding and a `2` button gap. Circular buttons are `26 × 26` and hold `11 × 11` dots, using the imported tag order and colors. Each button opens `Tag/<name>`, has the name as its tooltip and `Tag <name>` as its accessibility label. The current tag adds the inset ink ring in §1. Trash is a regular row with a `20 × 20` `trash-full` glyph if `places.trash.items + trash.length` is nonzero, `trash` otherwise. The same sum is printed in the right-aligned `.aside` (.tags, .tags button, .tags .dot, .tags button.chosen, renderPlaces, entries, .place .aside).

## 5. Tiles

- Board origin `(218,52)` (natively, the places width plus `4`, so the places sit a tile gap away) and board and desk size `W=1050, H=736`. Tiles are clipped and use their own inline size for responsive rules. Only folder tiles use sheet surfaces, with radius `6`, `--paperLow`/`--sheet` inactive and `--paper`/`--raise` active. Details and queue use the glass (.tile, .tile.sheet, .tile.sheet.active, #board, .desk, render).
- Header is at tile left/right `8`, top `6`, height `42`, center aligned, gap `1`, z-index `4`. File page begins at `HEAD=54`. The folder header runs Back, ancestor crumb buttons alternating with slash separators, current folder icon and title button, flexible space, tools, then tally. Back is disabled when at Home and history is empty. Ancestor buttons have height `28` and padding `0 5`. Slashes have padding `0 1`. Current folder button has height `38`, padding `0 8 0 4`, internal gap `8` and left margin `2`. It can shrink, preserves the `28 × 28` icon, ellipsizes its title, and opens Find (.head, .head .crumb, .head .sep, .head .crumb.here, .head .crumb.here img, .fill, .ellipsis, renderHeader, renderFolder).
- Ancestors are built up to Home for paths at or under Home. The `max-width:480px` container rule hides all ancestor crumbs and separators except the nearest ancestor. The `max-width:380px` rule hides all ancestor crumbs and separators. For the current title, use `folder-home` for Home, the mapped special Home-child icon where present, `trash` for Trash and `folder` otherwise (renderHeader, isFolderPath, folderIcon, homeFolders, @container(max-width:480px), @container(max-width:380px)).
- Tools are View (`view-list` in grid, `view-icons` in list), Sort (`sort`), Open beside (`split`), Properties (`details`), then Close tile (`close`) when a second folder exists. These and the header's `back` use `30 × 30` buttons, `22 × 22` glyph boxes (natively `16 × 16`, preferring `view-list-icons-symbolic`, `view-app-grid-symbolic`, `view-sort-symbolic`, `documentinfo-symbolic` and `info-outline-symbolic`), `5` radius, `--pencil` at rest and `--ink` on hover. Disabled buttons dim to `.38`. Open beside disables with more than one folder. The tools group has `0` gap and `4` right margin, displayed when the tile is active, hovered, or the head has focus within. Glass companions right-align their single close tool using the same group rules (renderHeader, renderCompanion, btn, icon, .glyph, .glyph:hover:not(:disabled), button, button:disabled, .head .tools, .tile.active .tools, .tile:hover .tools, .head:focus-within .tools, .glass .head).
- Tally is `count(files(t).length)` when no selection or while Find is open. Otherwise it is a button with `<n> selected, <total>`, where `total` formats the sum of the selection's byte sizes. Both have height `28`, padding `0 8` and no wrap. The selection button is ink and opens the file context menu (renderHeader, count, total, size, .head .count, .head button.count, app.onclick).
- Gap is `8`. For multiple tiles, left width `w=round((W-8)*split)`. Right column starts at `w+8` with width `W-(w+8)`. An unsplit column gets height `H`. Where stacked, the upper tile has height `h=round((H-8)*rows[column])` and the lower starts at `h+8` with height `H-h-8`. Array slots start at zero (layout).

| Tile count | Placement by array slot (layout) |
|---|---|
| 1 | Slot `0` fills `W × H`. |
| 2 | Slot `0` left, slot `1` right, both full height. |
| 3 | Slot `0` full height left, slots `1` and `2` top to bottom right. |
| 4 | Slots `0` and `2` top to bottom left, slots `1` and `3` top to bottom right. |

- Maximum `4` tiles per desk, with at most `2` folder tiles. The last folder cannot close. New folder tiles insert at slot `1` and become active. Companions append. Invoking a companion kind that already exists closes it. A third requested folder produces `Close a tile to make room`. Defaults `split=.55`, `rows=[.5,.5]`. On creating the second tile, split is `.54` for folder, `.64` otherwise (attach, closeTile, makeDesk).
- Divider hit band occupies the whole `8` gap. The column band is `(w,0,8,H)` and uses `col-resize`. A row band is `(columnLeft,h,columnWidth,8)` and uses `row-resize`. Its line is `2 × 32` with radius `2`, at `left=3, top=50%-16` inside the column band. The row version is `32 × 2` at `left=50%-16, top=3`. The line uses `--pencil` at opacity `.4`, changing to `--ink` at `.8` on hover. Divider z-index `6` and `touch-action:none` (layout, .divider, .divider.vertical, .divider:after, .divider.vertical:after, .divider:hover:after).
- On drag, `split=clamp(((clientX-boardLeft)/zoom-4)/(W-8),.295,.705)` and `rows[i]=clamp(((clientY-boardTop)/zoom-4)/(H-8),.39,.61)` for their respective axes. Minimum column width under drag and its JS rounding is `min(round((W-8)*.295),(W-8)-round((W-8)*.705))`. A separate minimum tile width is not in the mockup (layout, clamp).

## 6. File grid and list

Coordinates in this section are local to the page unless stated otherwise. The page lies at `(0,HEAD,w,areaH)` for tile width `w` and height `h`, with `HEAD=54` and `areaH=h-HEAD-6`. It scrolls with a thin scrollbar and contained overscroll. Content height is `max(ceil(items.length/cols)*ch+margin,areaH-1)` (renderFolder, .page, .content).

| Measurement | Grid | List | Source |
|---|---|---|---|
| Horizontal pad `pad` | `w>720 ? 19 : 10` | Same | (renderFolder) |
| Number of columns `cols` | `max(1,floor((w-2*pad)/(w>800 ? 184 : 161)))` | `1` | (renderFolder) |
| Column pitch `cw` | `(w-2*pad-8)/cols` | Same formula | (renderFolder) |
| Row pitch `ch` | `max(122,floor((areaH-6)/(w>800 ? 4 : max(2,round((areaH-6)/140)))))` | `40` | (renderFolder) |
| Top margin `margin` | `6` | `33` | (renderFolder) |
| Cell origin for zero-based `i` | `(pad+(i%cols)*cw+2,margin+floor(i/cols)*ch)` | Same formula | (renderFolder) |
| Cell size and intercell gaps | `(cw-4,ch-6)`, gaps `4` horizontally and `6` vertically | `(cw-4,ch-2)`, vertical gap `2` | (renderFolder) |
| Art bounds before aspect fit | `min(170,cw-30) × min(e.img ? 104 : isDir(e) ? 100 : 92,ch-66)` | `30 × 26` | (renderFolder) |
| Thumbnail origin inside cell | `((cellW-artW)/2,(cellH-48-artH)/2+2)` | `(14,(cellH-artH)/2)` | (renderFolder) |
| Name line inside cell | `(4,cellH-42,cellW-8,20)`, centered | `(54,(cellH-20)/2,cellW-rowMeta-70,20)`, start aligned | (renderFolder, .file .label) |
| Second line inside cell | `(10,cellH-21,cellW-20,16)`, centered | Same rectangle, target opacity `0` | (renderFolder, .file .sub) |

- For image dimensions in `e.dims`, split on `' × '` and use aspect `r=width/height`. Icons use `r=1`. With the art bounds `(maxW,maxH)` from the table, both image and icon boxes use `(min(maxW,maxH*r),min(maxH,maxW/r))`. Photo art fills that box using `object-fit:cover`, radius `2` and the thumbnail shadow in §1. Icons use `object-fit:contain`, radius `0` and no shadow (aspect, contain, artwork, img.art, img.art.icon).
- Art comes from the sample image when `e.img` is present. Otherwise use the full-color Breeze asset. Home child folders map Desktop/Documents/Downloads/Music/Pictures/Videos/Cloud to `folder-desktop`/`folder-documents`/`folder-download`/`folder-music`/`folder-pictures`/`folder-videos`/`folder-cloud`, other folders to `folder`. Text uses `markdown` for `.md` or `text`. Spreadsheet uses `csv` for `.csv` or `sheet`. PDF, video, document, archive, audio, model and image map to `pdf`, `video`, `doc`, `archive`, `audio`, `model` and `image`, with `unknown` fallback (homeFolders, iconName, fileIcons, artwork, picture).
- The name chip uses `0 6` padding and radius `4`. Dot boxes are `8 × 8`, then the ellipsizing stem, then the final extension for nonfolders where the last dot index is `>0`. The flex gap is `6` and the extension offsets it with left margin `-6`. The extension cannot shrink. Hovering the cell gives a tooltip with the full filename. The second line shows `amount(e)` and ellipsizes (.file .name, .file .name .extension, .file .name .dot, .file .sub, .ellipsis, renderFolder).
- Formatting uses `n + ' item' + (n===1?'':'s')` for counts. Folder amount uses its tree entry count if present, otherwise `e.items`. File size uses bytes below `1024`, `round(n/1024) + ' KB'` below `1048576` and `(n/1048576).toFixed(1)` with trailing `.0` removed plus `' MB'` otherwise. Byte format is `n+' B'`. Date uses `en-GB` with `day:'numeric', month:'short', year:'numeric'` (count, amount, size, date).
- Selection draws an ink outline with width `2` and offset `4` around a thumbnail box with radius `3`. A separate outline radius is not in the mockup. Invert the name chip to ink background with paper text (natively the soft tint in §1). Hover of an unselected cell uses a `1` solid `--rule` outline with offset `4` on the thumb. List uses these same styles on its thumbnail and name chip; natively list and column rows fill with the soft tint in §1 instead. The focused entry is tracked for keyboard and preview, with a separate visible focused-file style not in the mockup (.file, .file .thumb, .file.selected .thumb, .file.selected .name, .file:hover:not(.selected) .thumb, renderFolder, focused, select).

List headings sit at `(pad+16,0,w-2*pad-36,30)`. The first heading is `Name` using `1fr`. Cell metadata starts at `cellW-rowMeta-10`, top `0`, width `rowMeta`, full cell height. Text in each metadata column ellipsizes. Column sizes below are the literal row sizing and the separately coded header sizing (renderFolder, .file .meta,.columns, .file .meta span,.columns span, .columns).

| Tile width `w` | Visible columns | `rowMeta` | Row metadata template | Full heading template (renderFolder) |
|---|---|---:|---|---|
| `w>=780` | Name, Kind, Size, Modified | 365 | `1fr 90px 125px` | `1fr 150px 90px 125px` |
| `520<=w<780` | Name, Size, Modified | 190 | `80px 110px` | `1fr 80px 110px` |
| `410<w<520` | Name, Size | 93 | `1fr` | `1fr 150px` |
| `w<=410` | Name | 0 | Empty template | `1fr` followed by a space |

Kind labels are Image, Folder, Video, Text, 3D model, Archive, Document, PDF, Spreadsheet and Audio (types). Sort choices apply across views. Settings → General → Folders first groups folders above files by default. Turn it off to sort folders and files together. Name uses natural order, Size uses bytes, Modified uses the timestamp and Kind uses type labels. Break ties by name.

## 7. Preview window

Natively the preview is a floating window over the Lark window, `900 × 640` and resizable, on opaque glass with a `1` `--rule` border and the window controls at the top right. The mockup's companion slot, thumbnail flight and dashed vacancy are gone.

- With the window's size `(w,h)`, use `caption=92` and `room=h-72-caption`. The art box is `contain(e,w-64,room)` for a photo, `contain(e,min(w-64,200),min(room,200))` for other art, at `x=(w-artW)/2` and `y=max(40,(h-artH-caption)/2)`. Photos get `--print` (contain).
- Caption is centered with left and right insets `20` and top at `y+artH+22`. First line is the full file name in an ellipsizing strong line. Next is a centered facts row with `5` top margin and `18` gap, dimensions when present, then file size or folder count and tag dots when present. Facts dots have `9 × 9` boxes and `0 2` margin. The steps row starts with a `10` top margin and `8` gap and consists of Back glyph, `items.indexOf(e)+1 + ' of ' + items.length` as an ordinal and total, then Forward glyph. Both controls use the shared `30 × 30` button and `22 × 22` glyph size. Steps wrap via `step`. (.caption, .caption strong, .caption .facts, .caption .facts .dot, .caption .steps, .dot, renderCompanion, previewFlights, btn, .glyph, icon, act, step).
- The preview target is the owner's focused file, falling back to its first selection, then first visible file (focused, preview).

## 8. Details on the glass

- The details companion has a right-aligned close tool and a scrollable `.info` body at inset `40 0 0`, padding `4 24 20` and a hidden scrollbar. The title uses margins `8 0 18` and can wrap anywhere. When a file record exists, there is at most one selection and tile height is `>470`, show its sample before the title. Sample height `150`, flex layout, margins `4 0 22`, artwork width `auto` and max-width `100%`. Sample images use `--print` (renderCompanion, .glass .head, .info, .info h2, .info .sample, .info .sample .art, .info .sample img.art).
- Detail rows are flex, with space between, gap `12` and margins `10 0`. Labels are `13` pencil and values `13` ink, right aligned. Tag dots are `9 × 9` and have margins `0 5 0 10` (.fileInfo, .fileInfo>span:first-child, .fileInfo>span:last-child, .fileInfo .dot, .dot).
- Use the selection if present, else a record matching the current folder's basename in its parent. Multiple selected entries produce a `<n> selected` title and `Total size` row. A single record uses its name, then `Kind`, `Contents` for a folder or `Size` otherwise, optional `Dimensions`, `Modified` and optional `Tags` with each tag's name. With no record, use the folder basename and `Contents` with its entry count. Always append `Location` using the active folder basename if anything is selected, or its parent's basename otherwise (renderCompanion, total, count, amount, date, tag).

## 9. Context menu

- The floating paper surface has radius `6`, `--float` shadow plus the `1` `--rule` hairline in §1 and z-index `16`. Clip the inner rows at the boundary during motion. The inner wrapper is `256` wide (`300` with the inline sort choices) with `5` padding, and rendered menu width `w` and height `h` are its `offsetWidth`/`offsetHeight`. Ordinary rows are full width, height `28`, padding `0 10`, radius `5`, `8` flex gap: a `16 × 16` icon slot, the left-aligned label, and shortcuts at the right via auto margin. The slot holds the command's 16 px one-color desktop-theme icon (`-symbolic` names first) in the row's text color, or stays empty, so every label starts at the same x. The inline `Sort by` and `View` rows lead with the same slot. Tag dots, separators and headings have no slot. (This replaces the earlier rule of text-only rows; the owner asked for icons back on 2026-12-15.) Separator is `1` high with margins `4 8`. Disabled rows have opacity `.38`. Keyboard-hot and hovered enabled rows use `--hover` (#menu, #menu .rows, .mi, .mi kbd, .mi.hot, .mrule, button, button:hover:not(:disabled), button:disabled, openMenu).
- For requested anchor `(x,y)`, open leftward if `x+w>1270` and upward if `y+h>792`. Final left is `x-w` when leftward, `x` otherwise. Final top is `max(8,y-h)` when upward, `y` otherwise. Anchor the rows to the same horizontal and vertical corners. Right click uses the window-local pointer. The selection-count button requests `(buttonRight-240,buttonBottom+4)`, Sort requests `(buttonLeft,buttonBottom+4)`. The menu key uses the focused filename label's center if selected and present, or `(tileLeft+tileWidth/2-120,tileTop+80)` for the empty-space menu (openMenu, toApp, app.onclick, menuAtSelection).
- The tag strip is a flex row with padding `2 4`. Every tag in the imported order gets a `30 × 26` button with a `12 × 12` dot. If every selected file already has a tag, show the selected rings in §1 and tooltip `Remove <name>`. Otherwise tooltip is `Tag <name>`. Clicking toggles that tag for the whole selection by the same test. The accessibility label is always `Tag <name>` (.mtags, .mtags button, .mtags .dot, .mtags button.on .dot, menuRows, app.onclick).
- The inline `Sort by` row is `28` high, has padding `0 2 0 10`, gap `1` and flexible space after its label. Options Name, Size, Modified and Kind are buttons `24` high, padding `0 5`. The standalone Sort menu uses the same options as ordinary radio menu rows with weight `650` on the current sort (.msort, .msort span, .msort button, .msort button.on, .mi.on, menuRows, sorters).

The file rows below follow `menuRows('file',t)`. An empty shortcut cell means the row has no displayed shortcut. A real destination means Home or a path beginning with `home+'/'` (menuRows, isFolderPath).

| File row | Shortcut | Availability (menuRows) |
|---|---|---|
| Open | Enter | Enabled |
| Open with | | Always disabled |
| Open beside | Ctrl+Enter | Shown for exactly one selected folder. Disabled when more than one folder tile exists. |
| Separator | | |
| Hold in tray | | Enabled |
| Copy | Ctrl+C | Enabled |
| Cut | Ctrl+X | Enabled |
| Rename | F2 | Disabled unless one selected item and a real destination. |
| Separator | | |
| Tag dots | | One button per tag |
| Separator | | |
| Compress | | Disabled outside a real destination. |
| Copy path | | Enabled |
| Move to Trash | Delete | Disabled in Trash. |
| Separator | | |
| Properties | Alt+Enter | Enabled |

| Empty-space row | Shortcut | Availability (menuRows) |
|---|---|---|
| New folder | Ctrl+Shift+N | Disabled outside a real destination. |
| Paste | Ctrl+V | Disabled if tray empty or outside a real destination. |
| Drop tray here | | Same availability as Paste. |
| Move tray here | | Same availability as Paste. |
| Open terminal here | | Always disabled |
| Separator | | |
| Sort by (Name, Size, Modified, Kind) | | Current option marked. |
| Show hidden files / Hide hidden files | Ctrl+H | Label reflects the tile's flag. |
| Separator | | |
| Properties | Alt+Enter | Enabled |

## 10. The one field

- Field rectangle `(218,8,560,38)`, over the left side of the top strip. Natively the field and results run from the board's left edge to `8` before the Settings button, at least `240` wide. The desk switcher fades out and stops receiving pointer events while the field is open. The field is floating paper with radius `6`, the shadow and hairline in §1, and z-index `15`. Its row is center-aligned flex with `10` gap and padding `0 6 0 12`. Left to right, use a `16 × 16` pencil search glyph, flexible `14.5` ink input, and shared `30 × 30` Close search button with `16 × 16` glyph, both one-color theme icons at the theme's 16 px size. Input border/background are reset, outline is suppressed, text is selectable, autocomplete is off, spellcheck is false. Placeholder and accessibility label are both `Find files, folders and commands` (showField, renderDesks, #field, #field input, #field input,#popover input, button,input, icon, btn, .glyph).
- Results float directly below at `(218,52,560,h)`. Their height is `min(640,choices.length*36+(here.length?3:2)*27+12)`. They use the shared floating surface, pad `6`, scroll when needed with a thin scrollbar, and lay out group labels with padding `8 10 3`. Rows are `36` high, full width, padding `0 10`, `12` gap, radius `5`. Artwork boxes are `30 × 26`, the list row's, and folder and file icons are drawn as list rows draw them. Command and search glyphs are `16 × 16` in pencil, the same icon key the command has in the menus. The title ellipsizes and the optional hint uses `12` pencil and auto left margin (#results, #results .group, .result, .result .art, .result img.icon, .result>svg, .result small, .ellipsis, button, icon, updateField).
- Filter only the active page with case-insensitive substring matching on the full name and show the filtered item count. The first group `In <folder>` appears when there are matches and shows up to `4` of the sorted matching entries with their amount. Choosing a folder navigates, choosing a file selects it. `Go to` takes recent folders, favorites and discovered folders in that order, deduplicates, excludes the current path, and shows up to `3` matching base names or paths for a query starting `/`. With no folder match, show the first `3` candidates. The hint is `in <parent>` except for Home. For nonempty query append `Search everywhere for "<query>"` with `All folders` hint, opening a virtual `Find/<query>` path with filename matches (updateField, files, matches, entries, renderHeader, pick).
- `Commands` uses the matching allowed entries in the imported command order, or all allowed commands when none match. New folder shows `Ctrl+Shift+N` and opens creation. Source command New tab displays `New desk`, hint `Ctrl+T`. Open beside shows `Ctrl+Enter`. Show hidden files shows `Ctrl+H`. Glyphs respectively `new-folder`, `new-tab`, `split`, `hidden`, from the same table as the menus. The focused result uses `--hover` fill with an inset `1` `--rule` ring. Index starts at `0`, resets on input and wraps with Up/Down. Pick dismisses the field before invoking the action. Dismissal restores the saved page scroll (updateField, focusChoice, .result.focus, key, pick, showField, hideField, renderFolder).

## 11. Tray

- Bounds `(8,724,204,62)`, at the foot of places. Show when holding an item or while dragging files. Its inner row is full height, radius `6`, gap `12`, padding `0 6 0 8`, with a transparent `1.5` border at rest. During file drag, show a `1.5` dashed pencil outline. Over the target, use an ink dashed border and hover fill. When empty during a drag, display `Hold here` centered in the available width (#tray, #tray .hold, #tray.target .hold, #tray.over .hold, #tray .hint, renderTray, app.ondragover).
- The draggable stack is `52 × 42` with grab cursor. Take the last `3` held files. A card is `38 × 29`, centered flex inside an absolutely positioned card rectangle. In order, card `i` starts at `left=i*7` and `top=(stackLength-1-i)*5`. Art fills the card with the §6 photo/icon fit. Photos inside the cards get a `1.5` paper border and tray photo shadow. The flight anchor is `(22,736,38,29)` in window coordinates (.stack, .stack .card, .stack img.art:not(.icon), .art, img.art, img.art.icon, renderTray, trayCard).
- Count is `count(held.length)`. On hover or focus within, show verbs `Drop here` and `Move here`, followed by the separate close glyph at the far right (tooltip `Empty the tray`). Verb group margin `2 0 0 -6`, gap `2`. Verb buttons have height `22` and padding `0 6`. The verbs copy or move to the active folder, respectively. Using Paste or dragging the stack uses the held mode by default. The loaded stack's title is `Drag onto a folder` (renderTray, #tray strong, #tray .verbs, #tray .verbs button, #tray .glyph, #tray:hover .verbs, #tray:hover .glyph, #tray:focus-within .verbs, #tray:focus-within .glyph, act, app.ondrop).
- Holding adds distinct entries and stores Copy or Move mode. A drop into a valid folder creates copies or moves the entries, clears the tray, selects the results, focuses the last and reveals it. These actions change the sample tree. Rejection notices are `Choose a destination folder` outside the Home tree, `Choose a different folder` for a folder dropped into itself or a descendant, and `An item with that name is already here` for name collisions. A successful drop shows `Copied <count> here` or `Moved <count> here` with Undo through the top-strip notice (hold, drop, isFolderPath, count, notify).

## 12. Transfer

- The destination drive name is the part of `S.transfer.label` after `' to '`, and the text before that delimiter is `transferWhat`. During the copy, replace the used-space fraction with `transfer.done` and use the accent arc, ink second line, and `Show the copy` tooltip. Active text is `transferWhat + ', ' + secondsLeft() + ' s left'`. Paused text is `transferWhat + ', paused'`. `secondsLeft()=ceil((1-transfer.done)*parseInt(transfer.remaining)/(1-S.transfer.done))`. Eject is hidden in this state. Clicking the live drive toggles the queue tile (transferDrive, transferWhat, updateProgress, secondsLeft, .drive.live small, .live .gauge .arc, app.onclick, attach).
- Queue tile is a glass companion using the details insets and title style. Its title is `transfer.label`. The current filename ellipsizes on the left of a `13` flex row with `12` gap. Remaining text `<seconds> s left` or `Paused` is in pencil at the right. Meter is height `3` with radius `2`, margins `12 0` and rule track. Accent bar width is `(transfer.done*100).toFixed(1)+'%'`. Controls below have gap `4` and margins `22 0 0 -8`. Buttons are `30` high with padding `0 9`, labeled Pause/Resume and Cancel. Cancel closes the queue and flashes `Copy canceled`. A queue left open on completion contains only the status heading (renderQueue, renderCompanion, .info, .info h2, .queue .now, .queue .now span:last-child, .meter, .meter b, .queue .controls, .queue .controls button, act).
- The virtual clock ticks every `250` ms. When unpaused and unfinished, set `done=min(1,done+(1-S.transfer.done)/parseInt(transfer.remaining)/4)`. At `done>=.99999`, finish with `transferWhat.replace('Copying','Copied')`. Show that text in the drive's second line, restore the standard usage arc, and show Undo at right `4`, top `20`, height `20`, padding `0 6`. The drive flash lasts `6000` ms then reverts to storage text. Undo changes the status to `Copy undone` and starts that flash timer again. This transfer and Undo are simulated (runProgress, flash, updateProgress, act, .driveRow .undoCopy).
- General notices, including tray drops, use the glass in the top strip at `(1126-w,9,w,34)`, `w=notice.scrollWidth+2` after setting `width='max-content'`. The row is nonwrapping with `10` gap, z-index `15` and an optional Undo padded `4 7`. It stays for `5200` ms, with a new notice replacing the timer and Undo callback. This is a separate mechanism from the timed drive detail (notify, clearNotice, #notice, #notice button).

## 13. Motion

The scheduler updates a critically damped spring per element/property on each animation frame. Default frequency `freq=m.freq` when truthy, otherwise `28` (aim, tick, draw).

1. `dt=clamp((time-last)/1000,.001,.04)`, `d=value-target`, `v=speed or 0`, `part=v+freq*d` and `f=exp(-freq*dt)` (tick).
2. Update `value=target+(d+part*dt)*f` and `speed=(v-freq*part*dt)*f` (tick).
3. If `abs(value-target)<.002` for opacity or `<.15` for lengths, snap to target and zero velocity. Draw opacity clamped to `[0,1]` and set lengths in CSS pixels. Stop when every property has snapped or the element has disconnected, then run its completion callback (tick, draw).

In the table, **spring** means that exact solver. **Retarget** keeps current property values and velocities, merges new targets and replaces the completion callback. Initial values passed to `aim` apply only when the element has no motion record. **Reset** calls `restart`, replacing the supplied values and clearing velocities before aiming. **Reduced** snaps non-opacity values immediately and steps opacity by `value -= clamp(value-target,-dt*10,dt*10)`, with the same snap threshold. For a full opacity change that is a nominal `1/10` second before frame quantization. `instant` at startup and `dragSizing` during divider moves snap everything, clear velocity and run completion synchronously for elements aimed in that pass (aim, restart, tick, draw, layout).

| Animation and trigger | Properties and exact endpoints or timing | Interruption | Reduced motion |
|---|---|---|---|
| Tile add / reflow (attach, render, layout) | Spring on `left,top,width,height,opacity`. A new tile starts at final right edge with width `0` and opacity `0`, grows toward its grid rect. Siblings target their new rects. | Retarget. A matching closing tile in `retired` by kind, owner and path can be reused before removal. | Reduced. |
| Tile close (closeTile, render, layout) | Spring to `left=r.left+r.width,width=0,opacity=0`. Remaining tiles reflow. Disable pointer events on closing tile and remove the element on completion. | Retarget on reuse, which restores pointer events and replaces the removal callback. | Reduced. |
| Divider appearance and layout reflow (layout) | Spring divider rect to the current gap. New column divider starts at `left=W`, new row divider at `top=H`. Obsolete dividers are removed immediately. | Retarget, or remove when its gap disappears. | Reduced. Rect opacity initializes at `1`. |
| Divider drag (layout, aim) | Capture pointer. Set split or row fraction from §5 and rerender with `dragSizing=true` during every move. Target geometry snaps while the pointer moves. | Each move replaces the split. Losing capture removes the move callback. | Same snap. |
| Desk departure (switchDesk) | Direction `sign(newIndex-oldIndex)`. Old desk springs to `left=-direction*1080,opacity=0`, immediately stops receiving input, then hides on completion. | Retarget if brought back before hiding. | Reduced. |
| Desk arrival (switchDesk, render) | Incoming desk displays immediately, springs to `left=0,opacity=1`. A new desk starts at `left=direction*1080,opacity=0`. | A previously rendered desk starts at its retained left/opacity or in-flight values. Retarget. | Reduced. |
| Desk chip / field takeover (renderDesks) | Desk chip moves between labels through immediate markup replacement. A sliding desk chip is not in the mockup. The entire switcher springs opacity to `0` while searching and `1` on dismiss. | Retarget opacity when visibility reverses. | Reduced opacity. |
| Places chip / places reflow (renderPlaces, flip) | Current chip styling changes on markup replacement. A sliding place chip is not in the mockup. Rebuilt rows start at `old offsetTop+old animated top-new offsetTop` for matching keys and spring to `top=0,opacity=1`. New keys start with `top=0,opacity=0`. Removed keys vanish with the old children. | Rebuild, seed new motion from measured keyed positions, discard old elements and velocities. | Reduced. New keys fade, existing keys begin at opacity `1`. |
| Folder page departure (navigate, renderFolder) | Spring the old page to `left=-dir*w*.65,opacity=0`, disable input immediately, then hide. `dir=-1` for Up or Back without a child path match, else `1`. | Retarget if the cached page becomes current again. | Reduced. |
| Folder page arrival / resize (navigate, renderFolder) | Spring to `(0,HEAD,w,areaH,1)`. New page starts at `left=dir*w,opacity=0`. Reopen cached pages at their retained values. | Retarget. | Reduced. |
| Folder shared overlay (navigate, renderFolder) | Spring a clipped-by-tile paper layer (radius `5`, z-index `3`) from the clicked child cell bounds, or from `(0,HEAD-3,w,h-HEAD+3)` when going up, opacity `.9`. Target a return child cell offset by `HEAD-scrollTop` when available on backward motion, otherwise `(0,HEAD-5,w,h-HEAD+5)`. Target opacity `0` then remove. | Existing layer retargets from current values and velocity. | Reduced. |
| File cell enter / reposition (renderFolder) | Spring cell rect and opacity toward §6. New cells start at `left=rect.left+18,opacity=0`. Applies on filter, sort, inserting entries, resizing and switching views. | Retarget existing cell by entry identity. | Reduced. |
| File cell exit (renderFolder) | Spring to `top=rect.top-12,opacity=0`, disabling input until removal. | Retarget the same cell if the item becomes visible again before removal. | Reduced. |
| View switch artwork / name boxes (act, renderFolder) | Spring thumbnail and name label to their §6 rectangles, and update name alignment immediately. | Retarget on view/layout changes. | Reduced geometry. |
| View switch second line (act, renderFolder) | Spring rect to §6 and opacity to `0` in list or `1` in grid. | Retarget. | Reduced. |
| View switch list metadata (act, renderFolder) | Spring its row rect and opacity to `1` in list or `0` in grid. Set grid template and text immediately. | Retarget. | Reduced. |
| View switch list column headings (act, renderFolder) | Spring heading rect and opacity to `1` in list or `0` in grid. Update template and text immediately. | Retarget. | Reduced. |
| File content height (renderFolder) | Spring `height` to `max(contentH,areaH-1)` when layout or item count changes. | Retarget. | Reduced geometry. |
| Preview stepping (step) | Select next entry immediately. Caption contents are replaced immediately and `top` springs to `y+artH+22`. | Caption position uses its existing spring. | Reduced, caption snaps. |
| Scroll to focused/previewed file (renderFolder, preview, step, select) | No spring. If reveal is set, `top=max(0,min(scrollTop,cell.top))`, `goal=max(top,cell.top+cell.height-areaH)`. On difference, set content min-height to `goal+areaH` and set `scrollTop=goal` immediately. Next animation frame clears min-height and writes `goal` again if page is still current and connected. | Reveal clears after render. Deferred write checks connectivity and page identity. | Same instantaneous scroll. |
| Menu open (openMenu) | Spring `left,top,width,height,opacity` from `(x,bottom?y:top,0,0,0)` to measured menu rect at opacity `1`, with `freq=85`. | Reset to the new anchor before aiming. | Reduced. |
| Menu close (hideCtx) | Spring the same properties back to the stored corner and zero size/opacity, frequency `85`. Disable input immediately and clear rows on completion if closed. | Reopen resets at its new corner and replaces the completion. | Reduced. |
| Field open (showField) | Spring all rect properties to `(218,8,560,38,1)`. The passed initial top/opacity are `-40`/`0`, but the live first open already has a motion record from the zero-box setup and starts from that box. | Retarget without reset. | Reduced. |
| Field close (hideField) | Spring `top=-40,opacity=0`, retain other targets. Blur input and turn off pointer events immediately. | Retarget on reopen. | Reduced. |
| Results open / update (updateField) | Spring `left,top,width,height,opacity` to `(218,52,560,h,1)`. Passed initial values `top=46,height=0,opacity=0` are bypassed on the first live open by the existing zero-box motion record. Rows replace immediately. | Retarget on requery or reopen. | Reduced. |
| Results close (hideField) | Spring to `top=46,height=0,opacity=0`, disable pointer events immediately. | Retarget on reopen. | Reduced. |
| Tray visibility (renderTray) | Spring opacity to `1` while holding items or during a file drag, otherwise `0`. Stack and text update immediately. | Retarget. | Reduced opacity. |
| File flight to tray (hold, trayCard, fly) | Independent spring per newly held file from its rendered thumbnail to `(22,736,38,29,1)` in window coordinates. Flight z-index `14`. Remove at completion. | Independent ephemeral element. Later actions leave it running. | Reduced, start opacity `0`. |
| Tray flight to drop destination (drop, cellBox, fly) | Spring from that same card rect to each new target thumb. Add window offset `(218,52)` to the desk box. Flight z-index `14`. Remove at completion. | Independent ephemeral element. Later actions leave it running. | Reduced, start opacity `0`. |
| Rename/create popover open (popup) | Reset `top=y-8,opacity=0`, then spring to calculated `(x,y,300,92,1)`. Old left/width/height values are retained until retargeted. | Reset top/opacity and clear velocities on a new open. Repeating the same kind toggles close. | Reduced. |
| Rename/create popover close (hideMenu) | Spring to `top=(prior target top or 0)-10,opacity=0`. Disable input immediately and clear on completion. | Reset and retarget on reopen. | Reduced. |
| Top-strip notice open/replace (notify) | Spring to §12 rect and opacity `1`. Passed initial `left=left+14,opacity=0` is bypassed by the existing motion record. Replace content and the `5200` ms timer immediately. | Retarget when superseded, keeping current values and velocity. | Reduced. |
| Top-strip notice close (clearNotice) | Spring to `left=(prior target left or 1100)+14,opacity=0`. Remove input and the Undo callback immediately. | Retarget if a notice replaces it. | Reduced. |
| Drive arc (updateProgress, .gauge .arc) | JS sets `stroke-dasharray`, CSS transitions it `.25s linear`. | CSS retargets on the same arc. A rebuilt places list replaces the arc. | No reduced-motion override in the mockup. |
| Queue meter (renderQueue, setHTML, .meter b) | CSS declares `width .25s linear`. A changed meter width changes the markup and replaces the bar, losing the prior element needed for interpolation. | Changed markup replaces the meter. | No reduced-motion override in the mockup. |

The common startup pass sets menu, field, results, notices and rename/create popover to `(0,0,0,0,0)` with pointer events disabled. `instant` applies to initial render and screenshot presets and is set false afterwards. View, selection and focus decisions update immediately. A separate selection chip, ring or hover animation is not in the mockup (aim, renderFolder, select, startup block before `const first=active()`, button:hover:not(:disabled)).

## 14. Keyboard and pointer map

The document keyboard handler runs outside the demo controls. Its `ctrl` test is Ctrl or Meta. With Alt it handles only ArrowUp, ArrowLeft and Enter. Open field, rename/create popover and context menu each get first claim on keys, in that order. The handler prevents the default for keys it consumes. Tab and Shift+Tab use browser focus traversal (key, button,input, :focus-visible).

| Key in browse mode | Action (key, act) |
|---|---|
| Escape | Close preview, else details, else queue, else clear selection. |
| Context Menu or Shift+F10 | Open file menu at selected label, or empty-space menu in active tile (menuAtSelection). |
| F2 | Rename if exactly one selected (act, popup). |
| Delete | Move selected source entries to Trash and offer Undo (trashSelection). |
| Alt+Enter | Properties of selection. With none, folder properties (act). |
| Backspace or Alt+Up | Go up for a Home-tree path (act, parent). |
| Alt+Left | Go back using history, or use parent if no history (act, navigate). |
| Left / Right | Step `-1` / `+1`. |
| Up / Down | Step `-t.cols` / `+t.cols` (renderFolder, step). |
| Shift with an unclaimed arrow | Extend to an inclusive range from the anchor. Without preview, stepping clamps. With the active folder's preview open, it wraps. When there is no focus index, step to first for positive direction or last for negative (step, select). |
| Enter | Open focused item. A folder opens in the tile. A file opens preview if none exists (openFile, focused). |
| Ctrl/Meta+Enter | Open focused folder beside. A focused nonfolder follows ordinary Enter behavior (openFile). |
| Space | Close existing preview, or open preview of focused item (preview). |
| Ctrl/Meta+A | Select all displayed entries, focus last and set anchor to first. |
| Ctrl/Meta+I | Toggle Properties companion. |
| Ctrl/Meta+C / X | Hold selection in tray with Copy / Move mode. |
| Ctrl/Meta+V | Drop tray using its mode into active folder. |
| Ctrl/Meta+Shift+N | Open create-folder popover for a Home-tree folder. |
| Ctrl/Meta+H | Toggle hidden-files flag and show a notice. |
| Ctrl/Meta+F or Ctrl/Meta+L | Show an empty Find field. |
| Ctrl/Meta+Z | Run current top-strip notice Undo if available and clear the notice (act, notify). |
| Ctrl/Meta+T | Add a desk starting at the active folder and switch to it. |
| Other unclaimed single-character key | Open Find seeded with that character. |

| Overlay | Handled keys |
|---|---|
| Find | Escape dismisses, Enter picks, Up/Down cycle modulo result count. Input edits update results, resetting choice to `0`. Other text editing follows input behavior (key, input.oninput, showField, pick, updateField). |
| Rename/create | Escape dismisses, Enter attempts save (key, hideMenu, saveName). |
| Context menu | Escape, Context Menu or Shift+F10 dismiss. Up/Down cycle the enabled buttons, including tag and inline sort buttons. Enter/Space click the hot button if one exists. Left/Right and other unclaimed single-character keys close the menu and re-run the key handler for the page (key, hotRow, hideCtx). |

| Pointer or drag | Action |
|---|---|
| Pointer down in a folder tile | Activate it. A pointer down outside the menu, popover or field/results dismisses that overlay (app pointerdown handler, activate). |
| Click file / empty page | Click selects the file and focuses it, or clears selection on empty space. Ctrl or Meta click toggles membership. Shift click selects an inclusive range if the anchor is visible and takes precedence over toggle in that case (app.onclick, select). |
| Double-click file or folder | Open in place. Holding Ctrl specifically sends a folder beside. Nonfolders open preview if it is closed (app.ondblclick, openFile). |
| Right-click page file | Prevent browser menu, activate the folder, select that file if needed, otherwise preserve selection and focus that file, then open the file menu at the pointer (app contextmenu handler, select, openMenu). |
| Right-click empty page / elsewhere in window | Empty page activates its folder, clears selection and opens empty-space menu at pointer. Elsewhere in the window, suppress the browser menu (app contextmenu handler). |
| Back, ancestor, title | Back uses history or parent. Ancestor navigates to its path. Title opens Find (renderHeader, app.onclick, act, navigate). |
| Tile tools / tally | View toggles grid/list and requests reveal. Sort opens standalone sort menu. Open beside opens a focused folder when there is an explicit folder focus, otherwise duplicates the active path in a second folder tile. Properties toggles details. Close removes that tile if allowed. Selected tally opens file menu. The count/Sort click handler contains a context toggle even though an outside pointer down can clear that context before click (renderHeader, app pointerdown handler, app.onclick, act, attach, closeTile). |
| Companion controls | Close removes it. Preview step buttons activate its owner and step previous or next. Queue buttons pause/resume and cancel as described in §12 (renderCompanion, renderQueue, act). |
| Desk names / add, Find, then its result and close buttons | Switch desk, add desk, show Find, pick result or dismiss (renderDesks, app.onclick, act, pick). |
| Place, tag, drive and eject | Navigate to the place or tag path. Live destination drive toggles queue. Eject removes an ejectable row and offers Undo. Drive Undo changes the transfer status (renderPlaces, app.onclick, act, eject, entries). |
| Menu options, tags and sort | A menu button dismisses context before dispatch. Tag toggles selection membership for that tag. Sort changes order. Rename/create popover buttons cancel or attempt save (app.onclick, act, saveName). |
| Start dragging a file | Close context, activate its folder and select the dragged file only if it was outside selection. With an already selected file, drag retains that selection. Transfer sets `text/plain` to the dragged file's name and `effectAllowed='copyMove'` (app.ondragstart). |
| Drop files into tray | The tray exposes a target during file drag. Drop holds the selected files in Copy mode, or Move while Shift is down (app.ondragover, app.ondrop, hold, renderTray). |
| Drag tray stack / drop on a folder tile | Drag text is tray names joined by `', '`, effect allowed copy/move. Drop activates destination tile and uses stored mode, or forces Move with Shift. Verb buttons force Copy or Move, close button empties tray (app.ondragstart, app.ondragover, app.ondrop, act, drop, renderTray). |
| Drag folder to tile's right edge | Pointer x must exceed `tileRight-75*zoom`. Overlay reads `Open beside` at inset `6 6 6 auto`, width `32%`, radius `5`, `1.5` dashed ink border, hover fill, z-index `10` and centered `13` text. Drop opens that dragged folder beside. Shift changes the native drag dropEffect to `move`, and the folder still opens beside (edgeTarget, .edge, app.ondragover, app.ondrop, openFile). |
| Drop or finish a drag | Clear drag state and edge overlay and refresh tray. A folder view accepts a drop when receiving the tray stack or the folder-edge action (app.ondragover, app.ondrop, app.ondragend, dragEnd). |
| Pointer-drag divider | Capture pointer, recalculate the relevant fraction with the formulas in §5 and follow pointer movement until capture ends (layout). |
| Scroll | File pages, places, details and Find results use native overflow scrolling. Dedicated wheel or touchpad gesture mapping is not in the mockup (.page, #places, .info, #results). |
| Demo switches outside window | Light/Dark change window palette and wallpaper, accent swatches change accent and rerender art. Switches are buttons with pressed states (theme, accent, .lab .switch button[aria-pressed=true], .lab .switch .swatch[aria-pressed=true]). |

Navigation ignores a request for the current or missing path. It records path, selection, focus and scroll when adding to that tile's history. Back uses the popped state for selection, focus and scroll. When moving to the parent, the folder just left replaces the popped focus and takes selection if found, with reveal requested. Ordinary navigation resets scroll to `0`. Ctrl/Meta toggle sets the clicked entry as anchor and focuses it if it is still selected, otherwise the last selected entry (navigate, select, renderFolder).

## 15. Gaps

- List layout includes the fixed responsive column formulas in §6. Column resizing, header-click sorting, direction indicators, alternate row styling and separate full-row selection are not in the mockup. Column view is not in the mockup (renderFolder, renderHeader, .columns, .file.selected .thumb, .file.selected .name, act).
- The empty page label is centered at `top:40%` and uses pencil. Text is `No matches in this folder` when searching, `<count of places.trash.items> in Trash` for an empty Trash sample, and `Empty folder` otherwise. Error page/retry layouts, loading, permission prompts and offline states are not in the mockup (.empty, renderFolder, drop, saveName, notify).
- Implemented name popover is paper, `300 × 92` with padding `10`. Anchor `r` is the renamed label's bounds, or `(218+t.rect.left+t.rect.width/2,52+t.rect.top+60,0,0)`. Position uses `x=clamp(r.left+r.width/2-w/2,226,1270-w)` and `y=min(r.top+r.height+8,790-h)`. Input has hover fill, padding `7 9` and radius `4`. It preselects the filename stem for Rename, the whole name for folders or names with last dot index `<1`. New folder shows `Folder name`. Cancel and Rename/Create sit in a right-aligned flex row with top margin `8`, gap `4`, button height `28` and padding `0 10`. An empty, duplicate, `/`-containing, `.` or `..` name produces `Choose a unique name`. Settings, permissions editor, file chooser, and further dialogs are not in the mockup (#popover, #popover input, #popover .line, #popover .line button, popup, saveName, act).
- Native narrow window sizing is not in the mockup. The demo scales the whole fixed-size stage. Tile width changes do have the crumb and metadata thresholds and grid size formulas above. Actual window manager drag, window state and system settings integration are not in the mockup. Desk close, rename, reorder and overflow controls are also not in the mockup (fit, #stage, #app, #right, renderDesks, renderFolder, @container(max-width:480px), @container(max-width:380px)).
- Real copy and move I/O, transfer errors, queue history, conflict resolution beyond rejection, Open With, terminal launch, server/account connection, persistent desks and tray, and native OS file drag formats are not in the mockup. Copy and Cut feed the tray, Copy path calls the optional text clipboard, and the transfer advances on a timer. Compression creates a sample ZIP entry, with size `round(sumOfSelectedBytes*.82)`, stem from the single item's name with its last extension removed or `Archive` for multiple entries, and `stem + ' ' + n + '.zip'` collision suffixes starting at `2`. Open on a nonfolder uses the companion preview. Formats without a sample photo use icon art (act, hold, drop, menuRows, renderPlaces, makeDesk, runProgress, app.ondragstart, compress, openFile, artwork).
- Picture zoom/pan, media playback, editable properties, per-file focus indicator, accessibility behavior beyond the rendered control roles/labels and browser defaults, and customizable places are not in the mockup (previewFlights, renderCompanion, renderFolder, key, renderPlaces).

The source has these discrepancies between comments, declarations and runtime behavior.

- The opening CSS plan describes flat glass at `80%` light and `85%` dark, and weight `450` for several ordinary roles. The rendered CSS uses the two-stop gradients in §1 and default normal weight in those roles (opening CSS comment before `*`, #app, #app.dark, body, #desks [data-desk], .place, .place.fav, .drive).
- `Show hidden files` and its shortcut toggle a flag and notice, while `files(t)` does not filter on `t.hidden`. The Size-only list heading allocates `150` where row metadata has `93`. The menu's Rename disabled rule also checks the path, while the F2 action checks the selection count alone (act, files, renderFolder, menuRows, key).
- Field, results and top-strip notice pass entry offsets that the earlier zero-box motion initialization overrides. The meter's declared CSS transition loses its old element on progress updates. Chip slides are not in the mockup. The screenshot presets contain layout overrides, for example transfer split `.63` versus `.64` for a live second-tile queue, and multi split `.58` with right row fraction `.55` (aim, renderDesks, renderPlaces, flip, showField, updateField, notify, .meter b, renderQueue, setHTML, attach, startup shot branches).
