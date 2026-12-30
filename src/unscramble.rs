//! CPU port of the Sketchfab texture scramble shader that ModHUB decodes on the GPU.
//!
//! The shader is a pure pixel permutation: destination pixel `y` reads source pixel
//! `inverse(lookup(y, offset))`. Grid coordinates are `(width/8, height/8)` and both
//! dimensions must be multiples of 8 — anything else is refused rather than guessed at.

fn imod(i: i32, u: i32) -> i32 {
    let y = i / u;
    i - y * u
}

fn imin(i: i32, t: i32) -> i32 {
    if i < t {
        i
    } else {
        t
    }
}

fn imax(i: i32, u: i32) -> i32 {
    if i < u {
        u
    } else {
        i
    }
}

/// Triangular index of (y, t, f): the diagonal numbering the shader uses.
fn tri(y: i32, t: i32, f: i32) -> i32 {
    let x = imin(y, t);
    let n = imax(y, t);
    if f < x {
        return f * (f + 1) / 2;
    }
    if f < n {
        return x * (x + 1) / 2 + x * (f - x);
    }
    let r = f - n;
    x * (x + 1) / 2 + x * (n - x) + (x - 1) * r - (r - 1) * r / 2
}

/// Grid cell index for cell (cx, cy) on a (y, t) grid.
fn cell_index(y: i32, t: i32, cx: i32, cy: i32) -> i32 {
    let r = imin(y, t);
    let n = imax(y, t);
    let v = cx + cy;
    let h = imod(v, 2) == 0;
    if v < r {
        if h {
            return tri(y, t, v) + v - cy;
        }
        return tri(y, t, v) + cy;
    }
    if v < n {
        let mut s = t - cy - 1;
        if y < t {
            s = r - (y - cx);
        }
        if h {
            return tri(y, t, v) + s;
        }
        return tri(y, t, v) + r - s - 1;
    }
    let s = t - cy - 1;
    let e = r + n - v - 1;
    if h {
        return tri(y, t, v) + s;
    }
    tri(y, t, v) + e - s - 1
}

/// Grid cell position from its index.
fn cell_pos(y: i32, t: i32, mut x: i32) -> (i32, i32) {
    let v = imin(y, t);
    let r = imax(y, t);
    if x < v * (v + 1) / 2 {
        let n = (-1 + (1e-6_f64 + ((8_i64 * x as i64 + 1) as f64).sqrt()) as i32) / 2;
        let h = x - tri(y, t, n);
        if imod(n, 2) == 0 {
            return (h, n - h);
        }
        return (n - h, h);
    }
    if x < v * (v + 1) / 2 + v * (r - v) {
        x -= v * (v + 1) / 2;
        let n = v + x / v;
        let s = imod(x, v);
        let h = imod(n, 2) == 0;
        let g = n - v + s + 1;
        let e = v - s - 1;
        let big_s = n - s;
        let big_t = s;
        if y > t {
            if h {
                return (g, e);
            }
            return (big_s, big_t);
        }
        if h {
            return (big_t, big_s);
        }
        return (e, g);
    }
    let mut n = v * (v - 1) / 2 - (x - (v * (v + 1) / 2 + v * (r - v))) - 1;
    let s = (-1 + (1e-6_f64 + ((8_i64 * n as i64 + 1) as f64).sqrt()) as i32) / 2;
    n = r + v - s - 2;
    let mut h = x - tri(y, t, n);
    let g = imod(n, 2) == 0;
    let e = v + r - n - 1;
    if g {
        h = e - h - 1;
    }
    let big_s = n + h - y + 1;
    (n - big_s, big_s)
}

/// Forward scramble: pixel (vx, vy) -> index in the scrambled buffer.
fn pixel_forward(vx: i32, vy: i32, w: i32, h: i32) -> i32 {
    let gw = w / 8;
    let gh = h / 8;
    let x = cell_index(gw, gh, vx / 8, vy / 8);
    let n = imod(x, 4);
    let lx = imod(vx, 8);
    let ly = imod(vy, 8);
    let (rx, ry) = match n {
        1 => (7 - lx, ly),
        2 => (ly, lx),
        3 => (7 - ly, lx),
        _ => (lx, ly),
    };
    x * 64 + rx + ry * 8
}

/// Inverse scramble: index in the scrambled buffer -> pixel (vx, vy).
fn pixel_inverse(i: i32, w: i32, h: i32) -> (i32, i32) {
    let v = w * h;
    let mut i = i;
    if i < 0 {
        i += v;
    }
    i = imod(i, v);
    let gw = w / 8;
    let gh = h / 8;
    let cell = i / 64;
    let r = i - cell * 64;
    let s = r / 8;
    let big_s = r - s * 8;
    let e = imod(cell, 4);
    let (gx, gy) = cell_pos(gw, gh, cell);
    let mut tx = gx * 8;
    let mut ty = gy * 8;
    match e {
        0 => {
            tx += big_s;
            ty += s;
        }
        1 => {
            tx += 7 - big_s;
            ty += s;
        }
        2 => {
            tx += s;
            ty += big_s;
        }
        3 => {
            tx += s;
            ty += 7 - big_s;
        }
        _ => {}
    }
    (tx, ty)
}

/// `t(y, offset)`: index lookup with wrap. Negative results mark missing pixels,
/// which the shader paints red. `-1`/`-2` are its two error codes.
fn lookup(x: i32, y: i32, off: i32, w: i32, h: i32) -> i32 {
    let v = w * h;
    let mut n = pixel_forward(x, y, w, h) + off;
    if n > v {
        n -= v;
    }
    if n < 0 {
        n += v;
    }
    if n > v {
        return -1;
    }
    if n < 0 {
        return -2;
    }
    n
}

/// Decode an RGBA8 texture in place.
///
/// `offset` is the per-model scramble key (`-1` is the shader's own passthrough
/// sentinel). `flip_y` mirrors `uY` in the shader for textures stored bottom-up.
pub fn unscramble(src: &mut [u8], width: usize, height: usize, offset: i32, flip_y: bool) -> Result<(), String> {
    if width == 0 || height == 0 {
        return Err("texture has zero dimension".into());
    }
    if width % 8 != 0 || height % 8 != 0 {
        return Err(format!(
            "texture {width}x{height} is not a multiple of 8; the 8x8 cipher grid is undefined"
        ));
    }
    if src.len() != width * height * 4 {
        return Err(format!(
            "pixel buffer is {} bytes, expected {} for {width}x{height} RGBA",
            src.len(),
            width * height * 4
        ));
    }
    if offset == -1 {
        return Ok(());
    }
    let (wi, hi) = (width as i32, height as i32);
    let mut dst = vec![0u8; src.len()];
    for py in 0..height {
        // gl_FragCoord.y counts from the bottom; uY flips back for bottom-up storage.
        let fy = if flip_y { height - 1 - py } else { py } as i32;
        for px in 0..width {
            let dst_off = (py * width + px) * 4;
            let n = lookup(px as i32, fy, offset, wi, hi);
            if n < 0 {
                dst[dst_off..dst_off + 4].copy_from_slice(&[255, 0, 0, 255]);
                continue;
            }
            let (sx, sy) = pixel_inverse(n, wi, hi);
            if sx < 0 || sy < 0 || sx >= wi || sy >= hi {
                dst[dst_off..dst_off + 4].copy_from_slice(&[255, 0, 0, 255]);
                continue;
            }
            let src_off = (sy as usize * width + sx as usize) * 4;
            dst[dst_off..dst_off + 4].copy_from_slice(&src[src_off..src_off + 4]);
        }
    }
    src.copy_from_slice(&dst);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forward_and_inverse_are_exact_inverses() {
        for (w, h) in [(8, 8), (16, 16), (40, 40), (64, 64), (128, 64), (96, 72)] {
            let total = w * h;
            let mut seen = vec![false; total as usize];
            for y in 0..h {
                for x in 0..w {
                    let f = pixel_forward(x, y, w, h);
                    assert!((0..total).contains(&f), "forward out of range for {w}x{h}");
                    let (ix, iy) = pixel_inverse(f, w, h);
                    assert_eq!((ix, iy), (x, y), "roundtrip failed at ({x},{y}) for {w}x{h}");
                    assert!(!seen[f as usize], "forward collision for {w}x{h}");
                    seen[f as usize] = true;
                }
            }
        }
    }

    #[test]
    fn cell_index_and_pos_are_exact_inverses() {
        for (gw, gh) in [(1, 1), (5, 5), (8, 8), (16, 12)] {
            let total = gw * gh;
            for cy in 0..gh {
                for cx in 0..gw {
                    let idx = cell_index(gw, gh, cx, cy);
                    assert!((0..total).contains(&idx));
                    let (px, py) = cell_pos(gw, gh, idx);
                    assert_eq!((px, py), (cx, cy), "cell roundtrip for {gw}x{gh}");
                }
            }
        }
    }

    #[test]
    fn unscramble_places_each_source_pixel_where_the_shader_reads_it() {
        let (w, h) = (32usize, 24usize);
        let mut src = vec![0u8; w * h * 4];
        for i in 0..w * h {
            src[i * 4] = (i % 251) as u8;
            src[i * 4 + 1] = ((i * 7) % 253) as u8;
            src[i * 4 + 2] = ((i * 13) % 255) as u8;
            src[i * 4 + 3] = 255;
        }
        for off in [0, 1, 7, 1234] {
            let mut out = src.clone();
            unscramble(&mut out, w, h, off, false).unwrap();
            for y in 0..h as i32 {
                for x in 0..w as i32 {
                    let n = lookup(x, y, off, w as i32, h as i32);
                    let expected: [u8; 4] = if n < 0 {
                        [255, 0, 0, 255]
                    } else {
                        let (sx, sy) = pixel_inverse(n, w as i32, h as i32);
                        let o = (sy as usize * w + sx as usize) * 4;
                        [src[o], src[o + 1], src[o + 2], src[o + 3]]
                    };
                    let d = (y as usize * w + x as usize) * 4;
                    assert_eq!(&out[d..d + 4], &expected, "offset {off} at ({x},{y})");
                }
            }
            if off == 0 {
                assert_eq!(out, src, "offset 0 must be the identity permutation");
            }
        }
    }

    #[test]
    fn refuses_non_multiple_of_eight() {
        let mut buf = vec![0u8; 10 * 10 * 4];
        assert!(unscramble(&mut buf, 10, 10, 0, false).is_err());
    }

    #[test]
    fn minus_one_is_passthrough() {
        let mut buf = vec![9u8; 16 * 16 * 4];
        let before = buf.clone();
        unscramble(&mut buf, 16, 16, -1, false).unwrap();
        assert_eq!(buf, before);
    }
}
