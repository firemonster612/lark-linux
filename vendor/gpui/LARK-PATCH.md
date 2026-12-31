# Lark's GPUI 0.2.2 backport

Base: [gpui 0.2.2 on crates.io](https://crates.io/crates/gpui/0.2.2), SHA-256
`979b45cfa6ec723b6f42330915a1b3769b930d02b2d505f9697f8ca602bee707`.
Keep the library, build script, resources, README and Apache license. Omit
examples, standalone tests, docs, registry metadata, the original workspace
manifest and the crate's own lockfile. The normalized Cargo.toml omits the
example and test targets. Lark's Cargo.lock pins the dependencies.

[Zed PR #61947](https://github.com/zed-industries/zed/pull/61947) supplied the
Wayland backend. Its supporting GPUI APIs come from [GPUI 0.3.0](https://github.com/zed-industries/gpui/tree/531fd5df2f7fb9c6f8406f885c5254dfa5755ba9/crates/gpui/src).
The following paths are relative to this crate.

- `src/interactive.rs` takes ExternalDragPayload, FileDragPaths and the Ended
  event from GPUI 0.3.0's interactive.rs.
- `src/elements/div.rs` and `src/app.rs` adapt the same files in 0.3.0.
  The fluent external_drag_payload callback travels with AnyDrag. It reads
  the existing drag value once, when the pointer leaves the window.
- `src/platform.rs` adds the two default platform hooks from 0.3.0's
  platform.rs. Only Wayland opts in. The start hook takes ownership of the paths.
- `src/window.rs` adapts promotion and re-entry from 0.3.0's window.rs and
  app.rs. The source window parks its own drag, restores it on return and
  releases it on drop or cancellation.
- `src/platform/linux/wayland/window.rs` passes the origin surface to the
  client as in the PR's `crates/gpui_linux/src/linux/wayland/window.rs`.
- `src/platform/linux/wayland/client.rs` adapts the PR's sibling client.rs.
  It starts a data source with the mouse press serial, sends CRLF-delimited
  file URLs and handles completion and cancellation. Lark adds plain paths
  separated by LF and advertises only Copy. Each source owns its paths and
  uses a separate typed dispatch. A worker encodes and writes each request,
  so the PR's clipboard.rs change is unnecessary. Local re-entry uses those
  paths directly to avoid waiting on a pipe. Drop releases the pointer state
  while late requests can still read their original source.

Lark's tooltip change:

- `src/elements/div.rs` keeps tooltips warm. Lines marked `Lark:` record
  when a tooltip was last painted in a thread-local. A tooltip shows with no
  delay while another is on screen or within `TOOLTIP_WARM_FOR` (1.5 s) of
  the last one; otherwise `TOOLTIP_SHOW_DELAY` applies. A click or scroll
  that dismisses a tooltip cools them down.

Lark's scrolling changes:

- `src/platform/linux/platform.rs` holds the live Linux scroll settings.
  `src/interactive.rs` adds `ContinuousLines` so GPUI converts touchpad
  motion with the same line height as wheel motion and keeps the source distinct.
- In `src/platform/linux/wayland/client.rs`, ten finger or continuous units
  equal one notch before applying the trackpad speed. Wheel frames use the
  notch count, with `axis_value120` divided by 120 for partial notches.
- `wl_pointer.axis_stop` becomes a zero-delta `ScrollWheelEvent` with
  `TouchPhase::Ended`, sent after any motion in the same frame. A finger
  touch's first motion carries `TouchPhase::Started`.
- A `zwp_pointer_gesture_hold_v1` begin with two or more fingers becomes a
  zero-delta `ScrollWheelEvent` with `TouchPhase::Started`.
- `src/platform/linux/x11/client.rs` uses each XI2 device's scroll increment
  as one notch. With libinput or Synaptics touchpad properties it emits
  `ContinuousLines`, and Lark detects lift by timing the pause.

Lark's idle and startup changes:

- GPUI requested the next Wayland frame callback from each callback, so an
  idle window woke up and committed on every refresh. Now `finish_update` in
  `src/app.rs` calls `schedule_frame_if_needed` (`src/window.rs`), which asks
  the platform for a frame when the window is dirty, unpresented or has a
  next-frame callback. `schedule_frame` in
  `src/platform/linux/wayland/window.rs` requests one callback at a time. A
  configure event also schedules one, which commits the acknowledged state.
  `frame` commits once at its end, which replaces `completed_frame`, so nothing
  is committed between a resize and the buffer drawn for it. For the same
  reason `set_buffer_scale` follows `rescale`. GPUI's extra second of
  presents after input no longer happens on Wayland.
  X11 keeps its refresh timer, and `schedule_frame` does nothing there.
- `src/platform/linux/wayland/client.rs` opens the GPU on a thread while the
  main thread scans fonts.

Lark's X11 fix:

- `src/platform/linux/x11/window.rs` returns the window's XCB handles. GPUI
  left both methods unimplemented, and `src/ui/blur.rs` in Lark asks every
  window for its display handle, so Lark panicked at startup on X11.
