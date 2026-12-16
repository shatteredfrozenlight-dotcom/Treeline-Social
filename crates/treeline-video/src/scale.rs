//! Turning a decoded frame into the encoder's picture: rotate (phones store
//! portrait video sideways with a rotation flag), shrink, and pack as I420.
//! Big reductions halve first (averaging 2x2 blocks) so detail doesn't
//! shimmer, then finish with bilinear sampling.

/// A decoded YUV 4:2:0 frame.
pub struct Frame<'a> {
    pub y: &'a [u8],
    pub u: &'a [u8],
    pub v: &'a [u8],
    pub ys: usize,
    pub us: usize,
    pub vs: usize,
    pub width: usize,
    pub height: usize,
}

#[derive(Default)]
pub struct Scratch {
    a: Vec<u8>,
}

#[derive(Clone, Copy)]
struct Plane<'a> {
    d: &'a [u8],
    stride: usize,
    w: usize,
    h: usize,
}

fn halve(p: Plane<'_>, out: &mut Vec<u8>) -> (usize, usize) {
    let (nw, nh) = ((p.w / 2).max(1), (p.h / 2).max(1));
    out.clear();
    out.resize(nw * nh, 0);
    for y in 0..nh {
        let r0 = (2 * y).min(p.h - 1) * p.stride;
        let r1 = (2 * y + 1).min(p.h - 1) * p.stride;
        for x in 0..nw {
            let (c0, c1) = ((2 * x).min(p.w - 1), (2 * x + 1).min(p.w - 1));
            let s = p.d[r0 + c0] as u32 + p.d[r0 + c1] as u32 + p.d[r1 + c0] as u32 + p.d[r1 + c1] as u32;
            out[y * nw + x] = ((s + 2) / 4) as u8;
        }
    }
    (nw, nh)
}

fn resample(src: Plane<'_>, rot: u16, ow: usize, oh: usize, out: &mut [u8], scratch: &mut Scratch) {
    let rotated = rot % 180 == 90;
    let (tw, th) = if rotated { (oh, ow) } else { (ow, oh) }; // target size in source orientation
    // Halve while still at least twice the target (ping-ponging two buffers).
    let mut cur: Vec<u8> = Vec::new();
    let mut dims = (src.w, src.h);
    let mut halved = false;
    while dims.0 / 2 >= tw.max(1) && dims.1 / 2 >= th.max(1) && dims.0 >= 4 && dims.1 >= 4 {
        let from = if halved { Plane { d: &cur, stride: dims.0, w: dims.0, h: dims.1 } } else { src };
        let mut next = std::mem::take(&mut scratch.a);
        dims = halve(from, &mut next);
        scratch.a = std::mem::replace(&mut cur, next);
        halved = true;
    }
    let p = if halved { Plane { d: &cur, stride: dims.0, w: dims.0, h: dims.1 } } else { src };
    let (w, h) = (p.w, p.h);
    let (dw, dh) = if rotated { (h, w) } else { (w, h) };
    // Sample positions along each output axis, in source pixels, as
    // (first index, second index, weight of the second in 1/256ths).
    let axis = |n_out: usize, n_disp: usize, n_src: usize, flip: bool| -> Vec<(u32, u32, u32)> {
        let scale = n_disp as f32 / n_out as f32;
        (0..n_out)
            .map(|o| {
                let mut f = ((o as f32 + 0.5) * scale - 0.5).clamp(0.0, (n_disp - 1) as f32);
                if flip {
                    f = (n_src - 1) as f32 - f;
                }
                let i0 = (f as usize).min(n_src - 1);
                let i1 = (i0 + 1).min(n_src - 1);
                (i0 as u32, i1 as u32, ((f - i0 as f32) * 256.0) as u32)
            })
            .collect()
    };
    // Which output axis drives which source axis, per rotation.
    let (xs_from_ox, xs, ys) = match rot {
        90 => (false, axis(oh, dh, w, false), axis(ow, dw, h, true)),
        180 => (true, axis(ow, dw, w, true), axis(oh, dh, h, true)),
        270 => (false, axis(oh, dh, w, true), axis(ow, dw, h, false)),
        _ => (true, axis(ow, dw, w, false), axis(oh, dh, h, false)),
    };
    let d = p.d;
    let st = p.stride;
    for oy in 0..oh {
        let row = &mut out[oy * ow..(oy + 1) * ow];
        for (ox, px) in row.iter_mut().enumerate() {
            let ((x0, x1, wx), (y0, y1, wy)) = if xs_from_ox { (xs[ox], ys[oy]) } else { (xs[oy], ys[ox]) };
            let r0 = y0 as usize * st;
            let r1 = y1 as usize * st;
            let a = d[r0 + x0 as usize] as u32;
            let b = d[r0 + x1 as usize] as u32;
            let c = d[r1 + x0 as usize] as u32;
            let e = d[r1 + x1 as usize] as u32;
            let top = a * (256 - wx) + b * wx;
            let bot = c * (256 - wx) + e * wx;
            *px = ((top * (256 - wy) + bot * wy + 32_768) >> 16) as u8;
        }
    }
}

/// The frame rotated by `rot` degrees clockwise and scaled to `ow`x`oh`
/// (both even), packed as I420 (Y, then U, then V).
pub fn convert(f: &Frame<'_>, rot: u16, ow: usize, oh: usize, scratch: &mut Scratch) -> Vec<u8> {
    let mut out = vec![0u8; ow * oh * 3 / 2];
    let (cw, ch) = (f.width.div_ceil(2), f.height.div_ceil(2));
    let (y, rest) = out.split_at_mut(ow * oh);
    let (u, v) = rest.split_at_mut(ow * oh / 4);
    resample(Plane { d: f.y, stride: f.ys, w: f.width, h: f.height }, rot, ow, oh, y, scratch);
    resample(Plane { d: f.u, stride: f.us, w: cw, h: ch }, rot, ow / 2, oh / 2, u, scratch);
    resample(Plane { d: f.v, stride: f.vs, w: cw, h: ch }, rot, ow / 2, oh / 2, v, scratch);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(w: usize, h: usize, f: impl Fn(usize, usize) -> u8) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let y: Vec<u8> = (0..h).flat_map(|r| (0..w).map(move |c| (r, c))).map(|(r, c)| f(c, r)).collect();
        (y, vec![128; w * h / 4], vec![128; w * h / 4])
    }

    #[test]
    fn rotates_the_right_way() {
        // A 4x2 frame, bright in its top-left corner only.
        let (y, u, v) = frame(4, 2, |x, yy| if x == 0 && yy == 0 { 250 } else { 10 });
        let f = Frame { y: &y, u: &u, v: &v, ys: 4, us: 2, vs: 2, width: 4, height: 2 };
        let mut s = Scratch::default();
        // Rotated 90° clockwise it's 2x4, and the bright corner moves to the top-right.
        let out = convert(&f, 90, 2, 4, &mut s);
        assert!(out[1] > 200 && out[0] < 50, "{:?}", &out[..8]);
        let out = convert(&f, 270, 2, 4, &mut s);
        assert!(out[2 * 3] > 200, "bottom-left after 270: {:?}", &out[..8]);
        let out = convert(&f, 180, 4, 2, &mut s);
        assert!(out[7] > 200);
    }

    #[test]
    fn shrinking_keeps_average_brightness() {
        let (y, u, v) = frame(1920, 1080, |x, yy| if (x / 3 + yy / 3) % 2 == 0 { 200 } else { 40 });
        let f = Frame { y: &y, u: &u, v: &v, ys: 1920, us: 960, vs: 960, width: 1920, height: 1080 };
        let out = convert(&f, 0, 640, 360, &mut Scratch::default());
        let avg = out[..640 * 360].iter().map(|&b| b as u64).sum::<u64>() / (640 * 360);
        assert!((110..130).contains(&avg), "average {avg}");
    }
}
