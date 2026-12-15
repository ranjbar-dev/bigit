//! Avatar uploads: arbitrary bytes as a PNG and as a GIF. Decoding must never panic, and
//! whatever is accepted must come out as a fresh image within the documented limits: a
//! PNG of at most 512 × 512 and 512 KiB, and a looping GIF of at most 120 frames and
//! 2 MiB whose frames are whole canvases.
#![no_main]

use bigit_core::avatar;
use libfuzzer_sys::fuzz_target;
use std::time::Duration;

fn check_png(bytes: &[u8]) {
    assert!(bytes.len() <= avatar::PNG_BYTES);
    let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    let reader = decoder.read_info().expect("own PNG decodes");
    let info = reader.info();
    assert!(info.width <= avatar::SIDE && info.height <= avatar::SIDE);
    assert!(info.animation_control.is_none());
    assert!(info.uncompressed_latin1_text.is_empty() && info.utf8_text.is_empty());
}

fuzz_target!(|data: &[u8]| {
    if let Some(png) = avatar::reencode_png(data) {
        check_png(&png);
    }
    // A short budget keeps each run fast; the limits must hold whatever the budget.
    if let Ok(out) = avatar::reencode_gif_within(data, Duration::from_millis(500)) {
        check_png(&out.png);
        if let Some(gif) = out.gif {
            assert!(gif.len() <= avatar::GIF_BYTES);
            let mut options = gif::DecodeOptions::new();
            options.set_color_output(gif::ColorOutput::RGBA);
            let mut decoder = options.read_info(gif.as_slice()).expect("own GIF decodes");
            let (w, h) = (decoder.width(), decoder.height());
            let mut frames = 0;
            while let Some(frame) = decoder.read_next_frame().expect("own GIF frames decode") {
                frames += 1;
                assert_eq!(
                    (frame.width, frame.height, frame.left, frame.top),
                    (w, h, 0, 0)
                );
                assert!(frame.delay >= avatar::MIN_DELAY_CS);
            }
            assert!((2..=avatar::MAX_FRAMES).contains(&frames));
        }
    }
});
