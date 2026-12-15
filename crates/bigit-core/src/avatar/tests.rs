use super::*;

/// A GIF with `frames` solid frames of `w` × `h`, each `delay` hundredths, with a comment
/// extension so the tests can check metadata is dropped.
pub(crate) fn animated(w: u16, h: u16, frames: usize, delay: u16) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut e = gif::Encoder::new(&mut out, w, h, &[]).unwrap();
        e.set_repeat(gif::Repeat::Infinite).unwrap();
        for i in 0..frames {
            let shade = (i * 37 % 256) as u8;
            let pixels = vec![0u8; usize::from(w) * usize::from(h)];
            let mut f =
                gif::Frame::from_palette_pixels(w, h, pixels, [shade, 255 - shade, 80], None);
            f.delay = delay;
            e.write_frame(&f).unwrap();
        }
    }
    with_comment(out, b"secret metadata")
}

/// Inserts a comment extension after the header and logical screen (and global palette).
fn with_comment(gif: Vec<u8>, text: &[u8]) -> Vec<u8> {
    let packed = gif[10];
    let palette = if packed & 0x80 != 0 {
        3 * (1usize << ((packed & 7) + 1))
    } else {
        0
    };
    let at = 13 + palette;
    let mut out = gif[..at].to_vec();
    out.extend_from_slice(&[0x21, 0xfe, text.len() as u8]);
    out.extend_from_slice(text);
    out.push(0);
    out.extend_from_slice(&gif[at..]);
    out
}

fn decode(gif: &[u8]) -> Vec<(u16, u16, u16)> {
    let mut o = gif::DecodeOptions::new();
    o.set_color_output(gif::ColorOutput::RGBA);
    let mut d = o.read_info(gif).unwrap();
    let mut frames = vec![];
    while let Some(f) = d.read_next_frame().unwrap() {
        frames.push((f.width, f.height, f.delay));
    }
    frames
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

#[test]
fn animation_round_trips_without_metadata() {
    let input = animated(16, 12, 5, 1);
    assert!(contains(&input, b"secret metadata"));
    let out = reencode_gif(&input).unwrap();
    let gif = out.gif.unwrap();
    assert!(!contains(&gif, b"secret metadata"));
    assert_ne!(gif, input);
    let frames = decode(&gif);
    assert_eq!(frames.len(), 5);
    // Delays below 20 ms are raised to the minimum; frames are full canvases.
    assert!(frames.iter().all(|f| *f == (16, 12, MIN_DELAY_CS)));
    // The still is the first frame as a PNG.
    assert!(out.png.starts_with(PNG_SIGNATURE));
    assert!(reencode_png(&out.png).is_some());
}

#[test]
fn single_frame_gif_becomes_a_png() {
    let out = reencode_gif(&animated(8, 8, 1, 10)).unwrap();
    assert!(out.gif.is_none());
    assert!(out.png.starts_with(PNG_SIGNATURE));
}

#[test]
fn limits_are_enforced() {
    let mut big = animated(4, 4, 2, 10);
    big.resize(GIF_BYTES + 1, 0);
    assert_eq!(reencode_gif(&big).unwrap_err(), Refusal::TooLarge);
    // Huge logical screen: refused from the header, before decoding.
    let mut wide = animated(4, 4, 2, 10);
    wide[6..8].copy_from_slice(&5000u16.to_le_bytes());
    assert_eq!(reencode_gif(&wide).unwrap_err(), Refusal::Dimensions);
    let mut empty = animated(4, 4, 2, 10);
    empty[8..10].copy_from_slice(&0u16.to_le_bytes());
    assert_eq!(reencode_gif(&empty).unwrap_err(), Refusal::Dimensions);
    assert_eq!(
        reencode_gif(&animated(513, 4, 2, 10)).unwrap_err(),
        Refusal::Dimensions
    );
    // Too many frames, even tiny ones.
    assert_eq!(
        reencode_gif(&animated(2, 2, MAX_FRAMES + 1, 2)).unwrap_err(),
        Refusal::TooManyFrames
    );
    // Too long a playback.
    assert_eq!(
        reencode_gif(&animated(2, 2, 3, 3000)).unwrap_err(),
        Refusal::TooManyFrames
    );
    // Too many pixels in total (a generous time budget: debug builds are slow).
    assert_eq!(
        reencode_gif_within(&animated(512, 512, 65, 2), Duration::from_secs(600)).unwrap_err(),
        Refusal::TooManyFrames
    );
}

#[test]
fn corrupt_streams_are_refused() {
    let good = animated(8, 8, 3, 10);
    assert!(reencode_gif(&good).is_ok());
    // Truncated anywhere after the header.
    for cut in [14, 20, good.len() / 2, good.len() - 1] {
        assert!(reencode_gif(&good[..cut]).is_err(), "cut at {cut}");
    }
    // Data after the trailer.
    let mut trailing = good.clone();
    trailing.extend_from_slice(b"<script>");
    assert_eq!(reencode_gif(&trailing).unwrap_err(), Refusal::Invalid);
    // Not a GIF.
    assert_eq!(
        reencode_gif(b"\x89PNG\r\n\x1a\n").unwrap_err(),
        Refusal::Invalid
    );
    assert_eq!(reencode_gif(&[]).unwrap_err(), Refusal::Invalid);
    // Random bytes behind a valid header never panic.
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    for len in [20usize, 100, 1000, 5000] {
        let mut junk = good[..13].to_vec();
        for _ in 0..len {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            junk.push(seed as u8);
        }
        assert!(reencode_gif(&junk).is_err());
    }
}

/// A frame placed partly outside the canvas, and one of zero size.
#[test]
fn frames_must_fit_the_canvas() {
    let good = animated(8, 8, 2, 10);
    // Move the first image descriptor's left edge (bytes 1..3 after 0x2c) past the canvas.
    let at = good.iter().position(|b| *b == 0x2c).unwrap();
    let mut outside = good.clone();
    outside[at + 1..at + 3].copy_from_slice(&6u16.to_le_bytes());
    assert!(reencode_gif(&outside).is_err());
    let mut zero = good.clone();
    zero[at + 5..at + 7].copy_from_slice(&0u16.to_le_bytes());
    assert!(reencode_gif(&zero).is_err());
}

/// An image whose LZW data expands far beyond its frame is refused or cut at the frame
/// size: memory stays bounded either way.
#[test]
fn lzw_bomb_is_bounded() {
    let mut out = Vec::new();
    out.extend_from_slice(b"GIF89a");
    out.extend_from_slice(&4u16.to_le_bytes());
    out.extend_from_slice(&4u16.to_le_bytes());
    out.extend_from_slice(&[0x80, 0, 0]); // global palette of two colours
    out.extend_from_slice(&[0, 0, 0, 255, 255, 255]);
    out.extend_from_slice(&[0x2c, 0, 0, 0, 0, 4, 0, 4, 0, 0, 2]);
    // 200 full sub-blocks of LZW data for a 16-pixel frame.
    for _ in 0..200 {
        out.push(255);
        out.extend(std::iter::repeat_n(0u8, 255));
    }
    out.extend_from_slice(&[0, 0x3b]);
    let _ = reencode_gif(&out);
}

#[test]
fn disposal_methods_compose_frames() {
    // Frame 1 fills the canvas, frame 2 (dispose: background) paints a corner, frame 3 is
    // transparent: the third output frame must show frame 1 without the corner.
    let mut out = Vec::new();
    {
        let mut e = gif::Encoder::new(&mut out, 4, 4, &[]).unwrap();
        let mut full: Vec<u8> = (0..16).flat_map(|_| [10, 20, 30, 255]).collect();
        e.write_frame(&gif::Frame::from_rgba_speed(4, 4, &mut full, 30))
            .unwrap();
        let mut corner: Vec<u8> = (0..4).flat_map(|_| [200, 0, 0, 255]).collect();
        let mut f = gif::Frame::from_rgba_speed(2, 2, &mut corner, 30);
        f.dispose = gif::DisposalMethod::Background;
        e.write_frame(&f).unwrap();
        let mut clear: Vec<u8> = vec![0; 16 * 4];
        e.write_frame(&gif::Frame::from_rgba_speed(4, 4, &mut clear, 30))
            .unwrap();
    }
    let gif = reencode_gif(&out).unwrap().gif.unwrap();
    let mut o = gif::DecodeOptions::new();
    o.set_color_output(gif::ColorOutput::RGBA);
    let mut d = o.read_info(gif.as_slice()).unwrap();
    let mut last = vec![];
    while let Some(f) = d.read_next_frame().unwrap() {
        last = f.buffer.to_vec();
    }
    // Pixel (0,0) was cleared by the background disposal, (3,3) kept frame 1.
    assert_eq!(last[3], 0);
    assert_eq!(&last[15 * 4..15 * 4 + 4], &[10, 20, 30, 255]);
}

#[test]
fn time_budget_is_enforced() {
    assert_eq!(
        reencode_gif_within(&animated(64, 64, 4, 10), Duration::ZERO).unwrap_err(),
        Refusal::TooComplex
    );
}

/// A canvas with more than 256 colours (two frames with different palettes side by side)
/// is quantised rather than refused.
#[test]
fn many_colours_are_quantised() {
    let mut out = Vec::new();
    {
        let mut e = gif::Encoder::new(&mut out, 32, 16, &[]).unwrap();
        for (left, base) in [(0u16, 0u8), (16, 128)] {
            let palette: Vec<u8> = (0..=255u8).flat_map(|i| [i, base, 255 - i]).collect();
            let pixels: Vec<u8> = (0..=255u8).collect();
            let mut f = gif::Frame::from_palette_pixels(16, 16, pixels, palette, None);
            f.left = left;
            f.delay = 5;
            e.write_frame(&f).unwrap();
        }
    }
    let gif = reencode_gif(&out).unwrap().gif.unwrap();
    assert_eq!(decode(&gif), vec![(32, 16, 5), (32, 16, 5)]);
}
