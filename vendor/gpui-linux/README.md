# GPUI Linux patches

Source: the `gpui-pre-linux` 0.3.12 crates.io package. Its Apache license is
preserved in `LICENSE-APACHE`.

Rexia carries four patches. Keep the remaining upstream code unchanged, and
remove each patch when a GPUI release includes its fix.

## Fractional scale

`src/linux/wayland/window.rs` changes the output Enter/Leave fallback to use
integer output scaling only when neither fractional scaling nor
`wl_surface.preferred_buffer_scale` is available. Previously, on a compositor
advertising an older `wl_surface`, Enter could overwrite an already-received
fractional scale: a 150% window rendered at 200% and was downsampled. This made
braille and other pixel-aligned terminal content blurry under umbriel.

Run its policy test with:

```sh
cargo test --test fractional_scale
```

Verification: an isolated umbriel compositor at 150%, DepartureMono Nerd Font
11 pt, and identical `⣿` rows in Rexia and Ghostty 1.4.1-dev+6d95777. Before the
patch, Wayland tracing showed `preferred_scale(180)` followed by
`set_buffer_scale(2)` and a 1736 × 2520 buffer for an 868 × 1260 window. After
the patch, the buffer stays 1302 × 1890. White, yellow, blue and red rows match
Ghostty's foreground and edge pixels in each 401 × 27 sample. Sway was not a
sufficient reproduction: its newer surface version avoided the faulty fallback.

## Copied files

Upstream reads only text and images from the clipboard on Linux, so files a
file manager copied arrive as `file://` text. Rexia can't tell that text from
text a terminal program wrote with OSC 52, and a remote program could use it to
make a paste upload a local file. `src/linux/wayland/clipboard.rs` and
`src/linux/x11/clipboard.rs` read the clipboard's `text/uri-list` first, parsed
by `src/linux/file_list.rs`, and return its local files as
`ClipboardEntry::ExternalPaths`. A list with no local files falls back to text.
The primary selection is unchanged.

Run its parser test with:

```sh
cargo test --test clipboard_file_list
```

## Touchpad lift

Upstream ignores `wl_pointer.axis_stop`, so an app can't tell when fingers
leave a touchpad and has no point to start inertial scrolling from.
`src/linux/wayland/client.rs` records a stop from a finger source and, on that
pointer frame, sends a zero `ScrollDelta::Pixels` scroll with
`TouchPhase::Ended`. Mouse wheels and other sources send no stop. X11 has no
equivalent event, so it's unchanged.

## X11 window visual

Upstream gives every X11 window an ARGB visual. Mesa 23.2's software Vulkan
driver (llvmpipe, as on Ubuntu 22.04 under Xvfb) presents such a window all
black, so the AppImage catalog's test saw an empty window. `src/linux/x11/window.rs`
now uses the ARGB visual only when a compositing manager owns the screen's
`_NET_WM_CM_S<n>` selection; without one, transparency can't show anyway, so the
window gets the opaque 24-bit visual. Upstream's own compositor check also counts
any EWMH window manager and names the selection after the root window, so it
isn't used here. A compositing manager started after a window opens doesn't make
that window transparent.

Verification: the v0.6.0 AppImage in an `ubuntu:22.04` container with Xvfb,
IceWM and `mesa-vulkan-drivers` drew a black window; with this patch, the same
setup draws the sidebar and "Connecting…".
