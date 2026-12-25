// SPDX-License-Identifier: GPL-3.0-or-later
//! Screen captures: `wlr-screencopy-unstable-v1` (grim, wf-recorder…),
//! shared-memory buffers (XRGB8888); and the image of the dock tiles that
//! `waystep msg dock-image FILE` asks for (the dock-app thumbnails of
//! `waystep-prefs`), written as a PNG file.
//!
//! A requested copy is made at the output's next frame: the scene is
//! rendered separately into a texture, then read back into the client's
//! buffer.
//!
//! # Protocol flow
//!
//! 1. The client asks to capture a whole output or a region
//!    (`capture_output`, `capture_output_region`); we answer with a "frame"
//!    object and the expected buffer format (`buffer`, then `buffer_done`
//!    in version 3).
//! 2. It allocates a **wl_shm** buffer (memory shared between the client and
//!    the compositor) in the right format and asks for `copy`; the copy is
//!    queued in `Waystep::screencopies`.
//! 3. After the output's next render, the backend (`udev.rs` or `winit.rs`)
//!    calls [`process`]: the scene is redrawn offscreen, read back,
//!    converted and written into the buffer, then the client receives
//!    `ready` (or `failed`).
//!
//! # Safeguards
//!
//! The global is only visible to trusted (non-sandboxed) clients, and
//! nothing is captured while the session is locked. The buffer provided by
//! the client is checked (format, size, overflow) before anything is
//! written.
//!
//! # Notions met here
//!
//! - **`AtomicBool`**: a boolean that can be modified through a shared
//!   reference, without a lock. A Wayland object's data is only reachable
//!   read-only (`&FrameData`); the atomic lets us record "already used" in
//!   it.
//! - **offscreen rendering**: drawing into a GPU texture instead of the
//!   screen, then reading its pixels back into memory.
//! - **raw pointer and `unsafe`**: the client's shared memory arrives as a
//!   pointer (`*mut u8`); turning it into a Rust slice (`&mut [u8]`) means
//!   guaranteeing its size ourselves, hence the `unsafe` block justified by
//!   a `SAFETY` comment.
//! - **coordinates**: `Logical` (scale-independent) and `Physical` (actual
//!   pixels) are distinct types in Smithay, so they cannot be mixed up;
//!   `to_physical(scale)` converts.

use std::sync::atomic::{AtomicBool, Ordering};

use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            damage::OutputDamageTracker,
            gles::{GlesRenderer, GlesTexture},
            Bind, ExportMem, Offscreen, TextureMapping,
        },
    },
    output::Output,
    reexports::{
        wayland_protocols_wlr::screencopy::v1::server::{
            zwlr_screencopy_frame_v1::{self, ZwlrScreencopyFrameV1},
            zwlr_screencopy_manager_v1::{self, ZwlrScreencopyManagerV1},
        },
        wayland_server::{
            protocol::{wl_buffer::WlBuffer, wl_shm},
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
        },
    },
    utils::{Buffer as BufferCoord, Physical, Rectangle, Size, Transform},
    wayland::shm::with_buffer_contents_mut,
};

use crate::{render, Waystep};

/// Advertised protocol version (version 3 adds `buffer_done`).
const VERSION: u32 = 3;

/// Creates the protocol's global; called once at startup.
pub fn create_global(dh: &DisplayHandle) {
    dh.create_global::<Waystep, ZwlrScreencopyManagerV1, _>(VERSION, ());
}

/// What a capture targets.
///
/// Data attached to each "frame" object; fixed when it is created.
pub struct FrameData {
    output: Output,
    /// Area of the output, in physical pixels (relative to the output).
    region: Rectangle<i32, Physical>,
    /// The client wants the cursor in the image.
    overlay_cursor: bool,
    /// `copy` already received (only one copy per object).
    used: AtomicBool,
}

/// Copy waiting for the next frame.
///
/// Stored in `Waystep::screencopies` by the `copy` request, consumed by
/// [`process`].
pub struct PendingCopy {
    frame: ZwlrScreencopyFrameV1,
    /// The client's wl_shm buffer, to be filled.
    buffer: WlBuffer,
    output: Output,
    region: Rectangle<i32, Physical>,
    overlay_cursor: bool,
    /// `copy_with_damage` request: the client also expects the damaged areas.
    with_damage: bool,
}

/// Physical size of an output (current mode, with its transform applied).
///
/// A screen rotated by 90° swaps width and height. `None` if the output has
/// no mode (the case of an output being removed).
fn output_size(output: &Output) -> Option<Size<i32, Physical>> {
    let mode = output.current_mode()?;
    Some(output.current_transform().transform_size(mode.size))
}

/// Binding to the global, reserved for trusted clients.
impl GlobalDispatch<ZwlrScreencopyManagerV1, (), Waystep> for Waystep {
    /// Invisible to sandboxed applications (see [`crate::state::trusted`]).
    fn can_view(client: smithay::reexports::wayland_server::Client, _: &()) -> bool {
        crate::state::trusted(&client)
    }

    fn bind(
        _: &mut Waystep,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ZwlrScreencopyManagerV1>,
        _: &(),
        data_init: &mut DataInit<'_, Waystep>,
    ) {
        data_init.init(resource, ());
    }
}

/// Capture requests: creation of the "frame" object and announcement of the
/// expected buffer.
impl Dispatch<ZwlrScreencopyManagerV1, (), Waystep> for Waystep {
    fn request(
        state: &mut Waystep,
        _: &Client,
        _: &ZwlrScreencopyManagerV1,
        request: zwlr_screencopy_manager_v1::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Waystep>,
    ) {
        // Step 1: both forms of the request are reduced to the same
        // quadruple; the region (in logical coordinates) is `None` for a
        // whole output.
        let (frame, overlay_cursor, output, region) = match request {
            zwlr_screencopy_manager_v1::Request::CaptureOutput {
                frame,
                overlay_cursor,
                output,
            } => (frame, overlay_cursor, output, None),
            zwlr_screencopy_manager_v1::Request::CaptureOutputRegion {
                frame,
                overlay_cursor,
                output,
                x,
                y,
                width,
                height,
            } => (
                frame,
                overlay_cursor,
                output,
                Some(Rectangle::<i32, smithay::utils::Logical>::new(
                    (x, y).into(),
                    (width, height).into(),
                )),
            ),
            zwlr_screencopy_manager_v1::Request::Destroy => return,
            _ => return,
        };
        // Step 2: target output. The protocol requires creating the frame
        // object even on failure; it then gets dummy data
        // (`FrameData::failed`) and the `failed` event.
        let output = Output::from_resource(&output);
        let size = output.as_ref().and_then(output_size);
        let (Some(output), Some(size)) = (output, size) else {
            // Unknown output (unplugged): the capture fails.
            let frame = data_init.init(frame, FrameData::failed());
            frame.failed();
            return;
        };
        // Step 3: region in physical pixels, clipped to the output. A region
        // that is empty after clipping makes the capture fail.
        let full = Rectangle::from_size(size);
        let region = match region {
            None => Some(full),
            Some(r) => {
                let scale = output.current_scale().fractional_scale();
                r.to_f64()
                    .to_physical(scale)
                    .to_i32_round()
                    .intersection(full)
                    .filter(|r| r.size.w > 0 && r.size.h > 0)
            }
        };
        let Some(region) = region else {
            let frame = data_init.init(frame, FrameData::failed());
            frame.failed();
            return;
        };
        // Step 4: creation of the frame object. While the session is locked,
        // it is born "already used" and fails right away.
        // Nothing must be capturable while the session is locked.
        let locked = state.is_locked();
        let frame = data_init.init(
            frame,
            FrameData {
                output,
                region,
                overlay_cursor: overlay_cursor != 0,
                used: AtomicBool::new(locked),
            },
        );
        if locked {
            frame.failed();
            return;
        }
        // Step 5: expected format, 4 bytes per pixel, contiguous rows.
        let (w, h) = (region.size.w as u32, region.size.h as u32);
        frame.buffer(wl_shm::Format::Xrgb8888, w, h, w * 4);
        if frame.version() >= 3 {
            frame.buffer_done();
        }
    }
}

impl FrameData {
    /// Dummy data of a capture doomed to fail: fake output, empty region,
    /// and already "used" so that a later `copy` is rejected.
    fn failed() -> Self {
        FrameData {
            output: Output::new(
                "invalid".into(),
                smithay::output::PhysicalProperties {
                    size: (0, 0).into(),
                    subpixel: smithay::output::Subpixel::Unknown,
                    make: String::new(),
                    model: String::new(),
                },
            ),
            region: Rectangle::default(),
            overlay_cursor: false,
            used: AtomicBool::new(true),
        }
    }
}

/// The client's `copy` request: buffer check, then queuing.
impl Dispatch<ZwlrScreencopyFrameV1, FrameData, Waystep> for Waystep {
    fn request(
        state: &mut Waystep,
        _: &Client,
        frame: &ZwlrScreencopyFrameV1,
        request: zwlr_screencopy_frame_v1::Request,
        data: &FrameData,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Waystep>,
    ) {
        let (buffer, with_damage) = match request {
            zwlr_screencopy_frame_v1::Request::Copy { buffer } => (buffer, false),
            zwlr_screencopy_frame_v1::Request::CopyWithDamage { buffer } => (buffer, true),
            _ => return,
        };
        // `swap(true)` writes `true` and returns the previous value, in a
        // single operation: true = a copy was already requested (or the
        // capture is doomed to fail).
        if data.used.swap(true, Ordering::SeqCst) {
            frame.post_error(
                zwlr_screencopy_frame_v1::Error::AlreadyUsed,
                "copy already requested for this capture",
            );
            return;
        }
        // The buffer must match what was announced.
        // `with_buffer_contents_mut` fails if it is not a wl_shm buffer.
        let (w, h) = (data.region.size.w, data.region.size.h);
        let valid = with_buffer_contents_mut(&buffer, |_, len, b| {
            b.format == wl_shm::Format::Xrgb8888
                && b.width == w
                && b.height == h
                && b.stride >= w * 4
                && (b.offset as usize + (b.stride * h) as usize) <= len
        })
        .unwrap_or(false);
        if !valid {
            frame.post_error(
                zwlr_screencopy_frame_v1::Error::InvalidBuffer,
                "buffer expected: wl_shm XRGB8888 at the advertised size",
            );
            return;
        }
        state.screencopies.push(PendingCopy {
            frame: frame.clone(),
            buffer,
            output: data.output.clone(),
            region: data.region,
            overlay_cursor: data.overlay_cursor,
            with_damage,
        });
        // On-demand rendering must produce a frame.
        // `full_redraw` is used by the nested backend; on the TTY, the loop
        // wakes idle screens up after each batch of client requests.
        state.full_redraw = state.full_redraw.max(1);
    }
}

/// Performs the pending copies for `output` (called after a frame is rendered).
///
/// A single capture of the output serves every pending copy (cursor
/// included if at least one asks for it). Each copy then receives `ready`
/// with the timestamp, or `failed` if its buffer cannot be filled. Session
/// locked: they all fail.
pub fn process(state: &mut Waystep, renderer: &mut GlesRenderer, output: &Output) {
    dock_images(state, renderer, output);
    if !state.screencopies.iter().any(|c| c.output == *output) {
        return;
    }
    // Step 1: separate the copies for this output (`partition` splits the
    // elements into two lists according to the condition) from the others,
    // which stay pending.
    let (copies, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut state.screencopies)
        .into_iter()
        .partition(|c| c.output == *output);
    state.screencopies = rest;
    if state.is_locked() {
        for copy in copies {
            copy.frame.failed();
        }
        return;
    }
    // Step 2: capture of the whole output.
    let cursor = copies.iter().any(|c| c.overlay_cursor);
    let pixels = match capture(state, renderer, output, cursor) {
        Ok(p) => p,
        Err(err) => {
            tracing::warn!(%err, "screen capture failed");
            for copy in copies {
                copy.frame.failed();
            }
            return;
        }
    };
    // Step 3: write each copy's region into its buffer.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    for copy in copies {
        let written = with_buffer_contents_mut(&copy.buffer, |ptr, len, b| {
            write_region(&pixels, copy.region, ptr, len, b)
        });
        if !matches!(written, Ok(true)) {
            copy.frame.failed();
            continue;
        }
        copy.frame.flags(zwlr_screencopy_frame_v1::Flags::empty());
        // No damage tracking between captures: the whole region is declared
        // damaged.
        if copy.with_damage {
            copy.frame
                .damage(0, 0, copy.region.size.w as u32, copy.region.size.h as u32);
        }
        // The protocol splits the seconds (64 bits) into two 32-bit words.
        let secs = now.as_secs();
        copy.frame
            .ready((secs >> 32) as u32, secs as u32, now.subsec_nanos());
    }
}

/// Writes the requested dock images (`Waystep::dock_images`) if the dock is
/// on `output`: the output is rendered offscreen without the cursor, each
/// dock tile is cut out and the tiles are stacked into one column, in dock
/// order (logo, Clip, launchers, dock-apps) whatever the number of dock
/// columns on screen, so tile `i` is the square at `i × width`. The PNG
/// file is written next to its destination then renamed, so a reader
/// never sees half a file. Nothing is captured while the session is
/// locked.
fn dock_images(state: &mut Waystep, renderer: &mut GlesRenderer, output: &Output) {
    if state.dock_images.is_empty() {
        return;
    }
    let (Some(dock), Some(out_geo)) = (state.dock_region(), state.space.output_geometry(output))
    else {
        return;
    };
    if !out_geo.contains_rect(dock) {
        return;
    }
    let paths = std::mem::take(&mut state.dock_images);
    if state.is_locked() {
        return;
    }
    let scale = output.current_scale().fractional_scale();
    let count = state.dock.len() + state.dockapps.len();
    let tiles: Vec<Rectangle<i32, Physical>> = (0..count)
        .filter_map(|i| state.dock_tile_rect(i))
        .map(|r| {
            Rectangle::new(
                (r.loc - out_geo.loc).to_physical_precise_round(scale),
                r.size.to_physical_precise_round(scale),
            )
        })
        .collect();
    let pixels = match capture(state, renderer, output, false) {
        Ok(p) => p,
        Err(err) => {
            tracing::warn!(%err, "dock image: capture failed");
            return;
        }
    };
    let Some((side, rgba)) = column(&pixels, &tiles) else {
        return;
    };
    let size = waystep_render::tiny_skia::IntSize::from_wh(side, side * tiles.len() as u32);
    let Some(image) = size.and_then(|s| waystep_render::Pixmap::from_vec(rgba, s)) else {
        return;
    };
    for path in paths {
        let partial = path.with_extension("png.part");
        let saved = image
            .save_png(&partial)
            .map_err(|e| e.to_string())
            .and_then(|()| std::fs::rename(&partial, &path).map_err(|e| e.to_string()));
        if let Err(err) = saved {
            tracing::warn!(%err, path = %path.display(), "dock image");
        }
    }
}

/// The `tiles` of the image stacked from top to bottom, all cut to the
/// side of the first one (rounding may differ by a pixel between tiles):
/// the side and the opaque RGBA rows. `None` without tiles or if one goes
/// outside the image.
fn column(pixels: &Pixels, tiles: &[Rectangle<i32, Physical>]) -> Option<(u32, Vec<u8>)> {
    let side = tiles.first()?.size.w;
    let mut out = Vec::new();
    for tile in tiles {
        out.extend(crop(pixels, Rectangle::new(tile.loc, (side, side).into()))?);
    }
    Some((side as u32, out))
}

/// `region` of the image as opaque RGBA rows, `None` if it goes outside.
fn crop(pixels: &Pixels, region: Rectangle<i32, Physical>) -> Option<Vec<u8>> {
    let (x, y, w, h) = (region.loc.x, region.loc.y, region.size.w, region.size.h);
    if x < 0 || y < 0 || w <= 0 || h <= 0 || x + w > pixels.width || y + h > pixels.height {
        return None;
    }
    let mut out = Vec::with_capacity(w as usize * h as usize * 4);
    for row in y..y + h {
        let start = (row as usize * pixels.width as usize + x as usize) * 4;
        out.extend_from_slice(&pixels.rgba[start..start + w as usize * 4]);
    }
    // The scene is opaque; a renderer may still leave alpha at 0.
    for px in out.chunks_exact_mut(4) {
        px[3] = 255;
    }
    Some(out)
}

/// Image of a whole output: width, height, RGBA pixels (top row first).
struct Pixels {
    width: i32,
    height: i32,
    rgba: Vec<u8>,
}

/// Renders the output into an offscreen texture and reads its pixels back.
///
/// Same elements as for the screen (`render.rs`), cursor optional. The
/// render is full (age 0) and without transform: the image is oriented the
/// way the user sees the screen. Every error is turned into text
/// (`map_err`) and propagated with `?`.
fn capture(
    state: &mut Waystep,
    renderer: &mut GlesRenderer,
    output: &Output,
    cursor: bool,
) -> Result<Pixels, String> {
    // Step 1: texture the size of the output.
    let size = output_size(output).ok_or("output without a mode")?;
    let scale = output.current_scale().fractional_scale();
    let buffer_size: Size<i32, BufferCoord> = (size.w, size.h).into();
    let mut texture: GlesTexture =
        Offscreen::<GlesTexture>::create_buffer(renderer, Fourcc::Abgr8888, buffer_size)
            .map_err(|e| e.to_string())?;
    // Step 2: scene elements, then rendering into the texture.
    let mut elements = if cursor {
        render::cursor_elements(state, renderer, output)
    } else {
        Vec::new()
    };
    elements.extend(render::output_elements(state, renderer, output));
    let mut framebuffer = renderer.bind(&mut texture).map_err(|e| e.to_string())?;
    let mut tracker = OutputDamageTracker::new(size, scale, Transform::Normal);
    tracker
        .render_output(
            renderer,
            &mut framebuffer,
            0,
            &elements,
            render::CLEAR_COLOR,
        )
        .map_err(|e| format!("{e:?}"))?;
    // Step 3: read back into memory. OpenGL may return the rows bottom to
    // top (`flipped`): they are then put back in order.
    let mapping = renderer
        .copy_framebuffer(
            &framebuffer,
            Rectangle::from_size(buffer_size),
            Fourcc::Abgr8888,
        )
        .map_err(|e| e.to_string())?;
    let flipped = mapping.flipped();
    let data = renderer.map_texture(&mapping).map_err(|e| e.to_string())?;
    let row = size.w as usize * 4;
    let mut rgba = data.to_vec();
    if flipped {
        rgba = rgba
            .chunks_exact(row)
            .rev()
            .flat_map(|r| r.iter().copied())
            .collect();
    }
    Ok(Pixels {
        width: size.w,
        height: size.h,
        rgba,
    })
}

/// Copies `region` of the image (RGBA) into an XRGB8888 buffer (BGRX in memory).
///
/// Returns `false`, without writing anything, if the region goes outside
/// the image or if the buffer does not have the expected size. Kept apart
/// from `process` so it can be tested without a GPU or a client.
fn write_region(
    pixels: &Pixels,
    region: Rectangle<i32, Physical>,
    ptr: *mut u8,
    len: usize,
    b: smithay::wayland::shm::BufferData,
) -> bool {
    // Bounds checks, on the image side then on the buffer side.
    if region.loc.x < 0
        || region.loc.y < 0
        || region.loc.x + region.size.w > pixels.width
        || region.loc.y + region.size.h > pixels.height
    {
        return false;
    }
    // The buffer numbers (`offset`, `stride`, `width`, `height`) come from
    // the client. Smithay already validates them when the buffer is
    // created (`wl_shm_pool.create_buffer`: offset not negative, stride
    // wide enough, stride × height within `i32` and within the pool);
    // this check is defense in depth, in case that changes: everything is
    // computed in
    // `u64` with checked operations, so that a product that wraps around
    // `i32` cannot slip past the check and index the buffer out of its
    // bounds. The last byte written is at
    // `offset + (height - 1) × stride + width × 4 - 1`.
    let (offset, stride) = match (u64::try_from(b.offset), u64::try_from(b.stride)) {
        (Ok(o), Ok(s)) => (o, s),
        // A negative offset or stride is nonsense: refuse the buffer.
        _ => return false,
    };
    let rows = region.size.h.max(0) as u64;
    let width_bytes = region.size.w.max(0) as u64 * 4;
    let last_row_end = offset
        .checked_add(rows.saturating_sub(1).saturating_mul(stride))
        .and_then(|v| v.checked_add(width_bytes));
    if b.width != region.size.w || b.height != region.size.h || stride < width_bytes {
        return false;
    }
    match last_row_end {
        Some(v) if v > 0 && v <= len as u64 => {}
        _ => return false,
    }
    // SAFETY: the range [offset, offset + stride × height) lies within the
    // pool (checked above); smithay guards the access against SIGBUS.
    let dst = unsafe { std::slice::from_raw_parts_mut(ptr, len) };
    // Row-by-row copy: row `y` of the region starts at `offset + y × stride`
    // in the buffer (the stride may exceed the useful width), and each pixel
    // has its components reordered.
    let src_row = pixels.width as usize * 4;
    for y in 0..region.size.h as usize {
        let src = (region.loc.y as usize + y) * src_row + region.loc.x as usize * 4;
        let out = b.offset as usize + y * b.stride as usize;
        for x in 0..region.size.w as usize {
            let s = &pixels.rgba[src + x * 4..src + x * 4 + 4];
            let d = &mut dst[out + x * 4..out + x * 4 + 4];
            // Little-endian XRGB8888: B, G, R, X.
            d[0] = s[2];
            d[1] = s[1];
            d[2] = s[0];
            d[3] = 0xff;
        }
    }
    true
}

/// Pixel conversion tests, without a GPU: an ordinary buffer stands in for
/// shared memory.
#[cfg(test)]
mod tests {
    use super::*;

    /// Ensures that the right region is copied (offset, stride), that the
    /// RGBA → BGRX order is respected, and that a region overflowing the
    /// image is rejected.
    #[test]
    fn the_dock_is_cut_out_of_the_screen() {
        // A 4×3 image whose pixel (x, y) is [x, y, 0, 0]: the 2×2 region
        // at (1, 1) keeps its pixels, made opaque.
        let mut rgba = Vec::new();
        for y in 0..3u8 {
            for x in 0..4u8 {
                rgba.extend_from_slice(&[x, y, 0, 0]);
            }
        }
        let pixels = Pixels {
            width: 4,
            height: 3,
            rgba,
        };
        let cut = crop(&pixels, Rectangle::new((1, 1).into(), (2, 2).into())).unwrap();
        assert_eq!(
            cut,
            [1, 1, 0, 255, 2, 1, 0, 255, 1, 2, 0, 255, 2, 2, 0, 255]
        );
        assert!(crop(&pixels, Rectangle::new((3, 0).into(), (2, 1).into())).is_none());
    }

    /// Tiles laid out in two columns on screen come out as one column, in
    /// dock order; a tile outside the image refuses the whole image.
    #[test]
    fn dock_tiles_are_stacked_into_one_column() {
        // A 4×2 image whose pixel (x, y) is [x, y, 0, 0]; 2×2 tiles at
        // (2, 0) then (0, 0), as a second column opening to the left.
        let mut rgba = Vec::new();
        for y in 0..2u8 {
            for x in 0..4u8 {
                rgba.extend_from_slice(&[x, y, 0, 0]);
            }
        }
        let pixels = Pixels {
            width: 4,
            height: 2,
            rgba,
        };
        let tile = |x: i32| Rectangle::new((x, 0).into(), (2, 2).into());
        let (side, out) = column(&pixels, &[tile(2), tile(0)]).unwrap();
        assert_eq!(side, 2);
        let red: Vec<u8> = out.chunks_exact(4).map(|px| px[0]).collect();
        assert_eq!(red, [2, 3, 2, 3, 0, 1, 0, 1]);
        assert!(column(&pixels, &[tile(0), tile(3)]).is_none());
        assert!(column(&pixels, &[]).is_none());
    }

    #[test]
    fn region_is_copied_as_bgrx() {
        // 3×2 image: pixel (x, y) = (R=x, G=y, B=9).
        let mut rgba = Vec::new();
        for y in 0..2u8 {
            for x in 0..3u8 {
                rgba.extend([x, y, 9, 255]);
            }
        }
        let pixels = Pixels {
            width: 3,
            height: 2,
            rgba,
        };
        let region = Rectangle::new((1, 1).into(), (2, 1).into());
        let mut buf = vec![0u8; 4 + 8];
        let b = smithay::wayland::shm::BufferData {
            offset: 4,
            width: 2,
            height: 1,
            stride: 8,
            format: wl_shm::Format::Xrgb8888,
        };
        let len = buf.len();
        assert!(write_region(&pixels, region, buf.as_mut_ptr(), len, b));
        assert_eq!(&buf[4..], &[9, 1, 1, 255, 9, 1, 2, 255]);
        // Area outside the image: rejected.
        let outside = Rectangle::new((2, 1).into(), (2, 1).into());
        assert!(!write_region(&pixels, outside, buf.as_mut_ptr(), len, b));
    }

    /// A hostile `BufferData` is refused without a panic and without
    /// writing: the client controls `offset`, `stride`, `width` and
    /// `height`, and the old `i32` arithmetic wrapped around on products
    /// like `stride × (height - 1)`.
    #[test]
    fn hostile_buffer_geometry_is_refused() {
        let pixels = Pixels {
            width: 2,
            height: 2,
            rgba: vec![7u8; 4 * 4],
        };
        let region = Rectangle::new((0, 0).into(), (2, 2).into());
        let mut buf = vec![0u8; 64];
        let len = buf.len();
        // `offset + stride × (height - 1)` overflows `i32`: the old
        // math wrapped around and indexed the buffer out of its bounds;
        // the checked `u64` math refuses it.
        let overflow = smithay::wayland::shm::BufferData {
            offset: 1 << 30,
            width: 2,
            height: 2,
            stride: 1 << 30,
            format: wl_shm::Format::Xrgb8888,
        };
        assert!(!write_region(
            &pixels,
            region,
            buf.as_mut_ptr(),
            len,
            overflow
        ));
        // A stride below the useful width (8 bytes for a 2-pixel row).
        let narrow = smithay::wayland::shm::BufferData {
            offset: 0,
            width: 2,
            height: 2,
            stride: 4,
            format: wl_shm::Format::Xrgb8888,
        };
        assert!(!write_region(
            &pixels,
            region,
            buf.as_mut_ptr(),
            len,
            narrow
        ));
        // A negative offset or stride: refused as well.
        let negative = smithay::wayland::shm::BufferData {
            offset: -8,
            width: 2,
            height: 2,
            stride: 8,
            format: wl_shm::Format::Xrgb8888,
        };
        assert!(!write_region(
            &pixels,
            region,
            buf.as_mut_ptr(),
            len,
            negative
        ));
        // Nothing was written by any of the refused calls.
        assert!(buf.iter().all(|&b| b == 0));
    }
}
