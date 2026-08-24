//! `effects`: pure CPU pixel kernels operating on RGBA8 premultiplied-alpha buffers.
//!
//! Renderer-agnostic and WASM-safe: no `tiny-skia`, no `ir`, no fs/env/FFI. The only
//! dependency is `expr` (for `mulberry32`, used to seed the deterministic `glitch` RNG).
//! Every kernel is a pure function of `(pixels, w, h, params...)` — no wall-clock, no
//! hidden state — so the same inputs always produce byte-identical output.

use expr::gen::mulberry32;

/// Separable box blur, applied 3x (horizontal then vertical each pass) to approximate a
/// Gaussian. `radius` is in pixels (rounded to the nearest whole pixel per pass window).
/// Uses an O(pixels) running-sum ("moving average") algorithm per row/column so cost does
/// not depend on `radius`.
pub fn blur(pixels: &mut [u8], w: usize, h: usize, radius: f32) {
    let r = radius.round().max(0.0) as i32;
    if r <= 0 || w == 0 || h == 0 {
        return;
    }
    for _ in 0..3 {
        box_blur_horizontal(pixels, w, h, r);
        box_blur_vertical(pixels, w, h, r);
    }
}

/// One horizontal box-blur pass using a running sum: for each row, maintain a sliding
/// window sum of the `2r+1`-wide neighborhood (pixels outside the row are clamped to the
/// row's edge pixel, i.e. edge-clamped rather than wrapped or zero-padded) and divide by
/// the window's pixel count to get the average. O(w) per row, not O(w*r).
fn box_blur_horizontal(pixels: &mut [u8], w: usize, h: usize, r: i32) {
    let window = (2 * r + 1) as f32;
    let mut out = vec![0u8; pixels.len()];
    for y in 0..h {
        let row_off = y * w * 4;
        for c in 0..4 {
            let mut sum = 0f32;
            // Prime the window centered at x=0: pixels [-r, r] clamped to [0, w-1].
            for dx in -r..=r {
                let sx = dx.clamp(0, w as i32 - 1) as usize;
                sum += pixels[row_off + sx * 4 + c] as f32;
            }
            for x in 0..w {
                out[row_off + x * 4 + c] = (sum / window).round().clamp(0.0, 255.0) as u8;
                // Slide the window: drop the pixel leaving on the left, add the one
                // entering on the right (both edge-clamped).
                let leaving = (x as i32 - r).clamp(0, w as i32 - 1) as usize;
                let entering = (x as i32 + r + 1).clamp(0, w as i32 - 1) as usize;
                sum += pixels[row_off + entering * 4 + c] as f32 - pixels[row_off + leaving * 4 + c] as f32;
            }
        }
    }
    pixels.copy_from_slice(&out);
}

/// Vertical counterpart of [`box_blur_horizontal`]: same running-sum approach, sliding
/// down each column instead of across each row.
fn box_blur_vertical(pixels: &mut [u8], w: usize, h: usize, r: i32) {
    let window = (2 * r + 1) as f32;
    let mut out = vec![0u8; pixels.len()];
    for x in 0..w {
        for c in 0..4 {
            let mut sum = 0f32;
            for dy in -r..=r {
                let sy = dy.clamp(0, h as i32 - 1) as usize;
                sum += pixels[(sy * w + x) * 4 + c] as f32;
            }
            for y in 0..h {
                out[(y * w + x) * 4 + c] = (sum / window).round().clamp(0.0, 255.0) as u8;
                let leaving = (y as i32 - r).clamp(0, h as i32 - 1) as usize;
                let entering = (y as i32 + r + 1).clamp(0, h as i32 - 1) as usize;
                sum += pixels[(entering * w + x) * 4 + c] as f32 - pixels[(leaving * w + x) * 4 + c] as f32;
            }
        }
    }
    pixels.copy_from_slice(&out);
}

fn luma(r: u8, g: u8, b: u8) -> f32 {
    0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32
}

/// Neon-glow: copy the buffer, zero out everything below `threshold*255` luma (keep only
/// bright pixels), blur the bright-only copy by `radius`, then additively composite it
/// back onto the original at `intensity` strength: `out = clamp(original + blurred * intensity, 0, 255)`.
/// All four channels (including alpha) are boosted this way, which keeps the result a
/// valid premultiplied-alpha pixel (color channels never exceed the boosted alpha).
pub fn glow(pixels: &mut [u8], w: usize, h: usize, radius: f32, intensity: f32, threshold: f32) {
    if w == 0 || h == 0 {
        return;
    }
    let mut bright = pixels.to_vec();
    let cut = (threshold.clamp(0.0, 1.0) * 255.0).round();
    for px in bright.chunks_exact_mut(4) {
        let l = luma(px[0], px[1], px[2]);
        if l < cut {
            px[0] = 0;
            px[1] = 0;
            px[2] = 0;
            px[3] = 0;
        }
    }
    blur(&mut bright, w, h, radius);
    for (dst, src) in pixels.chunks_exact_mut(4).zip(bright.chunks_exact(4)) {
        for c in 0..4 {
            let v = dst[c] as f32 + src[c] as f32 * intensity;
            dst[c] = v.round().clamp(0.0, 255.0) as u8;
        }
    }
}

/// A large odd multiplier used to decorrelate the per-row RNG seed from `seed` itself
/// (mirrors the "seed * large + row" pattern the spec calls for). Chosen arbitrarily but
/// fixed — determinism only requires it never changes between runs.
const GLITCH_ROW_SEED_MULT: u32 = 747_796_405;

/// Per-row horizontal "glitch" shift + RGB channel split, magnitude proportional to
/// `intensity` (0..1). Deterministic: row `y`'s shift is drawn from
/// `mulberry32(seed.wrapping_mul(GLITCH_ROW_SEED_MULT).wrapping_add(y as u32))`, so the
/// same `(seed, intensity, buffer)` always produces the same output bytes.
///
/// At `intensity == 0` this is the identity (no allocation-driven rounding differences —
/// the shift/channel-offset amounts are all `0` and the row is copied back unchanged).
///
/// Shift convention: each row is shifted horizontally by an integer pixel amount in
/// `[-max_shift, max_shift]` where `max_shift = round(intensity * w * 0.08)` (up to ~8% of
/// the row width at `intensity=1`); out-of-bounds source pixels are edge-clamped (not
/// wrapped) to avoid visible seam artifacts wrapping content from the opposite edge.
/// On top of the row shift, R and B are additionally split by small per-row offsets
/// (`+round(intensity*4)` px for R, `-round(intensity*4)` px for B, G unchanged) to produce
/// the classic RGB-split glitch look.
pub fn glitch(pixels: &mut [u8], w: usize, h: usize, intensity: f32, seed: u32) {
    let intensity = intensity.max(0.0);
    if w == 0 || h == 0 || intensity == 0.0 {
        return;
    }
    let max_shift = (intensity * w as f32 * 0.08).round() as i32;
    let channel_split = (intensity * 4.0).round() as i32;
    let src = pixels.to_vec();
    for y in 0..h {
        let mut rng = mulberry32(seed.wrapping_mul(GLITCH_ROW_SEED_MULT).wrapping_add(y as u32));
        // Draw in [-1, 1] then scale, so a shift of 0 is possible (identity-ish rows still occur).
        let shift = ((rng() * 2.0 - 1.0) * max_shift as f32).round() as i32;
        let row_off = y * w * 4;
        for x in 0..w {
            let sample = |channel_off: i32, c: usize| -> u8 {
                let sx = (x as i32 + shift + channel_off).clamp(0, w as i32 - 1) as usize;
                src[row_off + sx * 4 + c]
            };
            let out_off = row_off + x * 4;
            pixels[out_off] = sample(channel_split, 0); // R, shifted further by +channel_split
            pixels[out_off + 1] = sample(0, 1); // G, row-shift only
            pixels[out_off + 2] = sample(-channel_split, 2); // B, shifted further by -channel_split
            pixels[out_off + 3] = sample(0, 3); // alpha follows the row shift (no channel split)
        }
    }
}

/// Chromatic aberration: shift the R channel `+amount` px horizontally and the B channel
/// `-amount` px horizontally; G (and alpha) are left untouched. `amount` is rounded to the
/// nearest whole pixel. Out-of-bounds source pixels are edge-clamped. Channels are shifted
/// independently without un-premultiplying alpha first — the simplest correct option per
/// the spec, since un-premultiplying/re-premultiplying would only matter at partially
/// transparent edges, which this kernel does not specially guarantee.
pub fn chromatic(pixels: &mut [u8], w: usize, h: usize, amount: f32) {
    if w == 0 || h == 0 || amount == 0.0 {
        return;
    }
    let shift = amount.round() as i32;
    let src = pixels.to_vec();
    for y in 0..h {
        let row_off = y * w * 4;
        for x in 0..w {
            let sample = |dx: i32, c: usize| -> u8 {
                let sx = (x as i32 + dx).clamp(0, w as i32 - 1) as usize;
                src[row_off + sx * 4 + c]
            };
            let out_off = row_off + x * 4;
            pixels[out_off] = sample(shift, 0); // R shifted +amount
            pixels[out_off + 1] = sample(0, 1); // G unchanged
            pixels[out_off + 2] = sample(-shift, 2); // B shifted -amount
                                                      // alpha (index 3) left as-is
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blank(w: usize, h: usize) -> Vec<u8> {
        vec![0u8; w * h * 4]
    }

    fn set_px(buf: &mut [u8], w: usize, x: usize, y: usize, rgba: [u8; 4]) {
        let o = (y * w + x) * 4;
        buf[o..o + 4].copy_from_slice(&rgba);
    }

    fn get_px(buf: &[u8], w: usize, x: usize, y: usize) -> [u8; 4] {
        let o = (y * w + x) * 4;
        [buf[o], buf[o + 1], buf[o + 2], buf[o + 3]]
    }

    #[test]
    fn blur_spreads_single_white_pixel_to_neighbors() {
        let (w, h) = (16, 16);
        let mut buf = blank(w, h);
        set_px(&mut buf, w, 8, 8, [255, 255, 255, 255]);
        let sum_before: u64 = buf.iter().map(|&b| b as u64).sum();

        blur(&mut buf, w, h, 3.0);

        let center = get_px(&buf, w, 8, 8);
        let neighbor = get_px(&buf, w, 9, 8);
        assert!(center[0] < 255, "center should dim after blur, got {:?}", center);
        assert!(neighbor[0] > 0, "neighbor should brighten after blur, got {:?}", neighbor);

        let sum_after: u64 = buf.iter().map(|&b| b as u64).sum();
        let tolerance = (sum_before as f64 * 0.15) as u64;
        assert!(
            (sum_after as i64 - sum_before as i64).unsigned_abs() <= tolerance,
            "sum should be approximately conserved: before={sum_before} after={sum_after}"
        );
    }

    #[test]
    fn glow_adds_halo_outside_bright_dot() {
        let (w, h) = (32, 32);
        let mut buf = blank(w, h);
        // A small bright 2x2 dot in the center.
        for dy in 0..2 {
            for dx in 0..2 {
                set_px(&mut buf, w, 15 + dx, 15 + dy, [255, 255, 255, 255]);
            }
        }
        glow(&mut buf, w, h, 6.0, 1.5, 0.5);

        // A pixel a few px outside the dot's original footprint should now be non-zero.
        let halo = get_px(&buf, w, 20, 15);
        assert!(halo[0] > 0 || halo[3] > 0, "expected halo outside dot footprint, got {:?}", halo);
    }

    #[test]
    fn glitch_zero_intensity_is_identity() {
        let (w, h) = (20, 10);
        let mut buf: Vec<u8> = (0..w * h * 4).map(|i| (i % 256) as u8).collect();
        let original = buf.clone();
        glitch(&mut buf, w, h, 0.0, 42);
        assert_eq!(buf, original, "intensity=0 must be identity");
    }

    #[test]
    fn glitch_positive_intensity_changes_at_least_one_row() {
        let (w, h) = (20, 10);
        let mut buf: Vec<u8> = (0..w * h * 4).map(|i| ((i * 7) % 256) as u8).collect();
        let original = buf.clone();
        glitch(&mut buf, w, h, 0.8, 42);
        let mut any_row_diff = false;
        for y in 0..h {
            let row_off = y * w * 4;
            if buf[row_off..row_off + w * 4] != original[row_off..row_off + w * 4] {
                any_row_diff = true;
                break;
            }
        }
        assert!(any_row_diff, "expected at least one row to differ at intensity>0");
    }

    #[test]
    fn glitch_is_deterministic_for_same_seed() {
        let (w, h) = (24, 12);
        let base: Vec<u8> = (0..w * h * 4).map(|i| ((i * 13) % 256) as u8).collect();

        let mut a = base.clone();
        glitch(&mut a, w, h, 0.6, 99);
        let mut b = base.clone();
        glitch(&mut b, w, h, 0.6, 99);

        assert_eq!(a, b, "same seed + intensity + input must be byte-identical");
    }

    #[test]
    fn chromatic_separates_r_and_b_across_a_vertical_edge() {
        let (w, h) = (32, 8);
        let mut buf = blank(w, h);
        // Left half black, right half white -> a vertical edge at x=16.
        for y in 0..h {
            for x in 16..w {
                set_px(&mut buf, w, x, y, [255, 255, 255, 255]);
            }
        }
        chromatic(&mut buf, w, h, 3.0);

        // R shifts +3 (toward larger x): so just left of the edge (which used to be pure
        // black), R should now show white bleeding in from the right at x=15 (since R's
        // source sample for x=15 is x=18, which was white).
        // B shifts -3 (toward smaller x): at x=18 (originally white), B's source sample is
        // x=21 (also white) so no change there, but on the *right* side just past the edge
        // the two channels diverge: check R and B differ from one another near the edge.
        let px_15 = get_px(&buf, w, 15, 4);
        let px_18 = get_px(&buf, w, 18, 4);
        assert_ne!(px_15[0], px_15[2], "R and B should differ near the edge (x=15), got {:?}", px_15);
        assert_ne!(px_18[0], px_18[2], "R and B should differ near the edge (x=18), got {:?}", px_18);
    }
}
