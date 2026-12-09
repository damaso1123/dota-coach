//! accept.rs - finds the green ACCEPT button of Dota's "match found" window in a screenshot.
//!
//! Pure picture maths (no Windows calls), so it is fully testable here. The Windows exe feeds it a screenshot of the screen
//! and clicks where this says. It never touches the game: it only looks at pixels, the way you look at your own monitor.

/// A screenshot as Windows hands it over: 4 bytes per pixel in B, G, R, unused order, rows from top to bottom.
pub struct Shot<'a> {
    pub w: usize,
    pub h: usize,
    pub bgra: &'a [u8],
}

const STEP: usize = 2; // look at every 2nd pixel: fast enough to run every second and plenty to see a button

fn is_green(b: u8, g: u8, r: u8) -> bool {
    let (b, g, r) = (b as u32, g as u32, r as u32);
    g >= 110 && g * 100 >= r * 140 && g * 100 >= b * 160
}

/// Where to click (x, y in screenshot pixels) if an ACCEPT-shaped green button is in the middle of the screen.
/// The button must be a wide, mostly green rectangle of a sensible size; icons, health bars and green scenery do not qualify.
pub fn find_accept_button(s: &Shot) -> Option<(usize, usize)> {
    if s.w < 640 || s.h < 360 || s.bgra.len() < s.w * s.h * 4 {
        return None;
    }
    let (x0, x1) = (s.w / 4, s.w * 3 / 4);
    let (y0, y1) = (s.h * 3 / 10, s.h * 4 / 5);
    let (gw, gh) = ((x1 - x0) / STEP, (y1 - y0) / STEP);
    let mut mask = vec![false; gw * gh];
    for gy in 0..gh {
        let row = (y0 + gy * STEP) * s.w;
        for gx in 0..gw {
            let i = (row + x0 + gx * STEP) * 4;
            mask[gy * gw + gx] = is_green(s.bgra[i], s.bgra[i + 1], s.bgra[i + 2]);
        }
    }
    // connected blobs of green (flood fill, 4 neighbours), keep the first one that looks like a button
    let mut seen = vec![false; gw * gh];
    let mut stack = Vec::new();
    for start in 0..gw * gh {
        if !mask[start] || seen[start] {
            continue;
        }
        let (mut minx, mut maxx, mut miny, mut maxy, mut count) = (usize::MAX, 0usize, usize::MAX, 0usize, 0usize);
        seen[start] = true;
        stack.push(start);
        while let Some(p) = stack.pop() {
            let (px, py) = (p % gw, p / gw);
            count += 1;
            minx = minx.min(px);
            maxx = maxx.max(px);
            miny = miny.min(py);
            maxy = maxy.max(py);
            let mut push = |q: usize| {
                if mask[q] && !seen[q] {
                    seen[q] = true;
                    stack.push(q);
                }
            };
            if px > 0 { push(p - 1); }
            if px + 1 < gw { push(p + 1); }
            if py > 0 { push(p - gw); }
            if py + 1 < gh { push(p + gw); }
        }
        let (bw, bh) = ((maxx - minx + 1) * STEP, (maxy - miny + 1) * STEP);
        let fill = (count * STEP * STEP) as f64 / (bw * bh) as f64;
        let aspect = bw as f64 / bh as f64;
        let wide_enough = bw * 100 >= s.w * 4 && bw * 100 <= s.w * 30;
        let tall_enough = bh * 100 >= s.h * 25 / 10 && bh * 100 <= s.h * 12;
        if wide_enough && tall_enough && (2.0..=8.0).contains(&aspect) && fill >= 0.5 {
            return Some((x0 + (minx + maxx) / 2 * STEP, y0 + (miny + maxy) / 2 * STEP));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canvas(w: usize, h: usize) -> Vec<u8> {
        let mut v = vec![0u8; w * h * 4];
        for p in v.chunks_mut(4) {
            p.copy_from_slice(&[40, 30, 25, 255]); // dark blue-grey game background
        }
        v
    }
    fn rect(v: &mut [u8], w: usize, x: usize, y: usize, rw: usize, rh: usize, bgr: [u8; 3]) {
        for yy in y..y + rh {
            for xx in x..x + rw {
                let i = (yy * w + xx) * 4;
                v[i..i + 3].copy_from_slice(&bgr);
            }
        }
    }

    #[test]
    fn finds_a_green_button_and_clicks_its_middle() {
        let (w, h) = (1920, 1080);
        let mut v = canvas(w, h);
        rect(&mut v, w, 820, 600, 280, 70, [50, 160, 70]);
        rect(&mut v, w, 900, 620, 100, 25, [240, 240, 240]); // white text on the button
        let (x, y) = find_accept_button(&Shot { w, h, bgra: &v }).expect("button");
        assert!((x as i32 - 960).abs() <= 4 && (y as i32 - 635).abs() <= 4, "{x},{y}");
    }

    #[test]
    fn ignores_things_that_are_not_the_button() {
        let (w, h) = (1920, 1080);
        let mut none = canvas(w, h);
        assert!(find_accept_button(&Shot { w, h, bgra: &none }).is_none(), "empty screen");
        rect(&mut none, w, 900, 500, 30, 30, [50, 160, 70]);
        assert!(find_accept_button(&Shot { w, h, bgra: &none }).is_none(), "small green icon");
        let mut bar = canvas(w, h);
        rect(&mut bar, w, 600, 600, 700, 12, [50, 160, 70]);
        assert!(find_accept_button(&Shot { w, h, bgra: &bar }).is_none(), "thin bar");
        let mut field = canvas(w, h);
        rect(&mut field, w, 0, 0, 1920, 1080, [50, 160, 70]);
        assert!(find_accept_button(&Shot { w, h, bgra: &field }).is_none(), "all green screen");
        let mut red = canvas(w, h);
        rect(&mut red, w, 820, 600, 280, 70, [60, 60, 200]);
        assert!(find_accept_button(&Shot { w, h, bgra: &red }).is_none(), "red button (decline)");
    }

    #[test]
    fn works_at_other_resolutions() {
        for (w, h) in [(1280usize, 720usize), (2560, 1440), (3440, 1440)] {
            let mut v = canvas(w, h);
            let (bw, bh) = (w * 15 / 100, h * 65 / 1000);
            rect(&mut v, w, w / 2 - bw / 2, h * 55 / 100, bw, bh, [50, 160, 70]);
            assert!(find_accept_button(&Shot { w, h, bgra: &v }).is_some(), "{w}x{h}");
        }
    }
}
