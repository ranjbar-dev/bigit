//! Avatar uploads (docs/SECURITY.md, "Uploads"). Nothing a user uploads is stored or
//! served: images are fully decoded within fixed limits and new files are encoded from
//! the pixels, so metadata, extensions, comments and trailing data never survive.
//!
//! - PNG stills: at most [`PNG_BYTES`], [`SIDE`] px per side, never animated (APNG).
//! - Animated GIFs: at most [`GIF_BYTES`] encoded, a [`SIDE`] px canvas, [`MAX_FRAMES`]
//!   frames, [`MAX_PIXELS`] frame pixels in total and [`MAX_DURATION_CS`] of playback;
//!   frame delays are raised to [`MIN_DELAY_CS`]. Frames are composited on the canvas
//!   (disposal applied) and written as a new looping GIF; the first frame is also kept as
//!   a PNG still. A single-frame GIF becomes a plain PNG.
use std::io::Cursor;
use std::time::{Duration, Instant};

/// Largest PNG accepted and stored (also the still frame of an animated avatar).
pub const PNG_BYTES: usize = 512 * 1024;
/// Largest GIF accepted and stored.
pub const GIF_BYTES: usize = 2 * 1024 * 1024;
/// Largest width and height.
pub const SIDE: u32 = 512;
/// Most frames in an animated avatar.
pub const MAX_FRAMES: usize = 120;
/// Most frame pixels decoded in total (frames × frame area): 64 full 512 × 512 frames.
pub const MAX_PIXELS: u64 = 64 * 512 * 512;
/// Shortest frame delay kept, in hundredths of a second (browsers slow faster ones anyway).
pub const MIN_DELAY_CS: u16 = 2;
/// Longest playback of one loop, in hundredths of a second (60 s).
pub const MAX_DURATION_CS: u32 = 6000;
/// Wall-clock budget for decoding and re-encoding one GIF.
pub const TIME_BUDGET: Duration = Duration::from_secs(8);

const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

/// Why an upload was refused. `TooLarge` maps to 413, everything else to 400.
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// More encoded bytes than allowed.
    TooLarge,
    /// Not a well-formed image of the expected type (corrupt, truncated, trailing data).
    Invalid,
    /// Wider or taller than [`SIDE`], or empty.
    Dimensions,
    /// Over [`MAX_FRAMES`], [`MAX_PIXELS`] or [`MAX_DURATION_CS`].
    TooManyFrames,
    /// The re-encoded result does not fit the stored size, or took too long.
    TooComplex,
}

/// A re-encoded avatar: always a PNG (the still), plus the animation when there is one.
#[derive(Debug)]
pub struct Avatar {
    pub png: Vec<u8>,
    pub gif: Option<Vec<u8>>,
}

/// Strictly validate an uploaded PNG and re-encode its pixels into a fresh file.
/// Only IHDR, IDAT and IEND survive, so metadata and ancillary chunks are dropped.
/// Declared dimensions are checked before any pixel data is inflated, and the
/// decoder allocation budget is capped, so compression bombs are rejected early.
pub fn reencode_png(input: &[u8]) -> Option<Vec<u8>> {
    if input.len() > PNG_BYTES
        || input.len() < 33
        || &input[..8] != PNG_SIGNATURE
        || &input[8..16] != b"\0\0\0\x0dIHDR"
    {
        return None;
    }
    let side = |at: usize| {
        input
            .get(at..at + 4)?
            .try_into()
            .ok()
            .map(u32::from_be_bytes)
    };
    let (width, height) = (side(16)?, side(20)?);
    if !(1..=SIDE).contains(&width) || !(1..=SIDE).contains(&height) {
        return None;
    }
    // Largest legitimate need: one 16-bit RGBA frame plus row buffers.
    let budget = (SIDE * SIDE * 8) as usize + (1 << 20);
    let mut decoder =
        png::Decoder::new_with_limits(Cursor::new(input), png::Limits { bytes: budget });
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    let mut reader = decoder.read_info().ok()?;
    let info = reader.info();
    if info.width != width || info.height != height || info.animation_control.is_some() {
        return None;
    }
    let size = reader.output_buffer_size()?;
    if size > (SIDE * SIDE * 4) as usize {
        return None;
    }
    let mut pixels = vec![0; size];
    let frame = reader.next_frame(&mut pixels).ok()?;
    reader.finish().ok()?;
    if frame.bit_depth != png::BitDepth::Eight || frame.width != width || frame.height != height {
        return None;
    }
    encode_png(
        width,
        height,
        frame.color_type,
        pixels.get(..frame.buffer_size())?,
    )
}

fn encode_png(width: u32, height: u32, color: png::ColorType, pixels: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(color);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Balanced);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(pixels).ok()?;
    writer.finish().ok()?;
    (out.len() <= PNG_BYTES).then_some(out)
}

/// Decode an uploaded GIF within the limits above and re-encode it from its pixels.
pub fn reencode_gif(input: &[u8]) -> Result<Avatar, Refusal> {
    reencode_gif_within(input, TIME_BUDGET)
}

/// [`reencode_gif`] with an explicit time budget (tests).
pub fn reencode_gif_within(input: &[u8], budget: Duration) -> Result<Avatar, Refusal> {
    let started = Instant::now();
    if input.len() > GIF_BYTES {
        return Err(Refusal::TooLarge);
    }
    // Header and logical screen descriptor are checked before the decoder allocates.
    if input.len() < 14 || !(input.starts_with(b"GIF89a") || input.starts_with(b"GIF87a")) {
        return Err(Refusal::Invalid);
    }
    let width = u16::from_le_bytes([input[6], input[7]]);
    let height = u16::from_le_bytes([input[8], input[9]]);
    if width == 0 || height == 0 || u32::from(width) > SIDE || u32::from(height) > SIDE {
        return Err(Refusal::Dimensions);
    }
    let (w, h) = (usize::from(width), usize::from(height));
    let area = w * h;
    let mut options = gif::DecodeOptions::new();
    options.set_color_output(gif::ColorOutput::RGBA);
    // One RGBA frame of the largest canvas plus the decoder's own buffers.
    options.set_memory_limit(gif::MemoryLimit::Bytes(
        std::num::NonZeroU64::new((SIDE * SIDE * 4) as u64 + (1 << 20)).ok_or(Refusal::Invalid)?,
    ));
    options.check_frame_consistency(true);
    let mut decoder = options
        .read_info(Cursor::new(input))
        .map_err(|_| Refusal::Invalid)?;
    if decoder.width() != width || decoder.height() != height {
        return Err(Refusal::Invalid);
    }

    // Composited output frames are streamed into the encoder, so memory stays at a few
    // canvases however many frames there are.
    let mut canvas = vec![0u8; area * 4];
    let mut previous: Option<Vec<u8>> = None;
    let mut still = None;
    let mut first: Option<(Vec<u8>, u16)> = None;
    let mut encoder: Option<gif::Encoder<Vec<u8>>> = None;
    let (mut frames, mut pixels, mut duration) = (0usize, 0u64, 0u32);
    while let Some(frame) = decoder.read_next_frame().map_err(|_| Refusal::Invalid)? {
        frames += 1;
        let (fw, fh) = (usize::from(frame.width), usize::from(frame.height));
        let (left, top) = (usize::from(frame.left), usize::from(frame.top));
        pixels += (fw * fh) as u64;
        let delay = frame.delay.max(MIN_DELAY_CS);
        duration += u32::from(delay);
        if frames > MAX_FRAMES || pixels > MAX_PIXELS || duration > MAX_DURATION_CS {
            return Err(Refusal::TooManyFrames);
        }
        if fw == 0 || fh == 0 || left + fw > w || top + fh > h {
            return Err(Refusal::Invalid);
        }
        if frame.buffer.len() != fw * fh * 4 {
            return Err(Refusal::Invalid);
        }
        let dispose = frame.dispose;
        if dispose == gif::DisposalMethod::Previous {
            previous = Some(canvas.clone());
        }
        // Draw: transparent source pixels leave the canvas as it was.
        for y in 0..fh {
            let src = &frame.buffer[y * fw * 4..(y + 1) * fw * 4];
            let at = ((top + y) * w + left) * 4;
            let dst = &mut canvas[at..at + fw * 4];
            let (dst, _) = dst.as_chunks_mut::<4>();
            for (d, s) in dst.iter_mut().zip(src.as_chunks::<4>().0) {
                if s[3] != 0 {
                    d.copy_from_slice(s);
                }
            }
        }
        if still.is_none() {
            still = Some(
                encode_png(
                    u32::from(width),
                    u32::from(height),
                    png::ColorType::Rgba,
                    &canvas,
                )
                .ok_or(Refusal::TooComplex)?,
            );
        }
        // The first frame waits until a second one shows the image is animated.
        match (&mut encoder, first.take()) {
            (None, None) => first = Some((canvas.clone(), delay)),
            (None, Some((rgba, d))) => {
                let mut e = gif::Encoder::new(Vec::new(), width, height, &[])
                    .map_err(|_| Refusal::TooComplex)?;
                e.set_repeat(gif::Repeat::Infinite)
                    .map_err(|_| Refusal::TooComplex)?;
                write_frame(&mut e, width, height, rgba, d)?;
                write_frame(&mut e, width, height, canvas.clone(), delay)?;
                encoder = Some(e);
            }
            (Some(e), _) => write_frame(e, width, height, canvas.clone(), delay)?,
        }
        match dispose {
            gif::DisposalMethod::Background => {
                for y in 0..fh {
                    let at = ((top + y) * w + left) * 4;
                    canvas[at..at + fw * 4].fill(0);
                }
            }
            gif::DisposalMethod::Previous => {
                if let Some(saved) = previous.take() {
                    canvas = saved;
                }
            }
            _ => {}
        }
        if started.elapsed() > budget {
            return Err(Refusal::TooComplex);
        }
    }
    // The decoder stops at the trailer: nothing may follow it.
    let rest = decoder.into_inner();
    let unread = rest.buffer().len() as u64 + (input.len() as u64 - rest.get_ref().position());
    if unread != 0 {
        return Err(Refusal::Invalid);
    }
    let still = still.ok_or(Refusal::Invalid)?;
    let gif = match encoder {
        None => None,
        Some(e) => Some(e.into_inner().map_err(|_| Refusal::TooComplex)?),
    };
    if gif.as_ref().is_some_and(|g| g.len() > GIF_BYTES) {
        return Err(Refusal::TooComplex);
    }
    Ok(Avatar { png: still, gif })
}

fn write_frame(
    e: &mut gif::Encoder<Vec<u8>>,
    width: u16,
    height: u16,
    mut rgba: Vec<u8>,
    delay: u16,
) -> Result<(), Refusal> {
    let mut frame = match exact_palette(&rgba) {
        Some((indices, palette, transparent)) => {
            gif::Frame::from_palette_pixels(width, height, indices, palette, transparent)
        }
        // More than 256 colours after compositing: quantise. Speed 30 is NeuQuant's
        // fastest sampling.
        None => gif::Frame::from_rgba_speed(width, height, &mut rgba, 30),
    };
    frame.delay = delay;
    // Every output frame is a whole canvas: clear it before the next one, so pixels made
    // transparent by disposal do not show the previous frame through.
    frame.dispose = gif::DisposalMethod::Background;
    e.write_frame(&frame).map_err(|_| Refusal::TooComplex)
}

/// Indices and palette when the canvas has at most 256 colours (transparent pixels share
/// one entry), which is the usual case for frames that came from a GIF.
fn exact_palette(rgba: &[u8]) -> Option<(Vec<u8>, Vec<u8>, Option<u8>)> {
    let mut colours: std::collections::HashMap<[u8; 3], u8> = std::collections::HashMap::new();
    let mut palette = Vec::with_capacity(256 * 3);
    let mut transparent = None;
    let mut indices = Vec::with_capacity(rgba.len() / 4);
    for px in rgba.as_chunks::<4>().0 {
        let index = if px[3] == 0 {
            match transparent {
                Some(i) => i,
                None => {
                    let i = u8::try_from(palette.len() / 3).ok()?;
                    palette.extend_from_slice(&[0, 0, 0]);
                    transparent = Some(i);
                    i
                }
            }
        } else {
            let key = [px[0], px[1], px[2]];
            match colours.get(&key) {
                Some(i) => *i,
                None => {
                    let i = u8::try_from(palette.len() / 3).ok()?;
                    palette.extend_from_slice(&key);
                    colours.insert(key, i);
                    i
                }
            }
        };
        indices.push(index);
    }
    Some((indices, palette, transparent))
}

#[cfg(test)]
mod tests;
