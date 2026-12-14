//! Reqster: one text size setting for the whole app.
//!
//! Components ask for their text size through [`text_px`], which adds the
//! step chosen in the app's settings (0 is the smallest size).

use std::sync::atomic::{AtomicU32, Ordering};

use gpui::{Pixels, px};

static DELTA: AtomicU32 = AtomicU32::new(0);

/// Sets how many pixels are added to every text size.
pub fn set_text_delta(delta: f32) {
    DELTA.store(delta.to_bits(), Ordering::Relaxed);
}

/// Pixels added to every text size.
pub fn text_delta() -> f32 {
    f32::from_bits(DELTA.load(Ordering::Relaxed))
}

/// A text size: the base size plus the chosen step.
pub fn text_px(base: f32) -> Pixels {
    px(base + text_delta())
}
