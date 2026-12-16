// The app icon: a mint tile with four dark level bars. Drawn in code so the window, the tray,
// the header and the exe all show the same picture. build.rs includes this file to write the .ico.

// each pixel is the average of SAMPLES x SAMPLES points, for smooth edges
const SAMPLES: u32 = 4;
// how far the tile's rounded corners bulge, 2 is a circle and higher gets squarer
const CORNER_POWER: f32 = 4.5;
const TILE: f32 = 0.47;
const BAR_WIDTH: f32 = 0.105;
const BAR_GAP: f32 = 0.062;
const BAR_HEIGHTS: [f32; 4] = [0.30, 0.54, 0.72, 0.42];
const TOP: [f32; 3] = [118.0, 242.0, 186.0];
const BOTTOM: [f32; 3] = [52.0, 196.0, 138.0];
const INK: [f32; 3] = [17.0, 18.0, 20.0];

fn in_tile(x: f32, y: f32) -> bool {
    ((x - 0.5).abs() / TILE).powf(CORNER_POWER) + ((y - 0.5).abs() / TILE).powf(CORNER_POWER) <= 1.0
}

fn in_bar(x: f32, y: f32) -> bool {
    let left = 0.5 - (BAR_WIDTH * 4.0 + BAR_GAP * 3.0) / 2.0;
    let r = BAR_WIDTH / 2.0;
    BAR_HEIGHTS.iter().enumerate().any(|(i, height)| {
        let cx = left + r + i as f32 * (BAR_WIDTH + BAR_GAP);
        let reach = (height / 2.0 - r).max(0.0);
        let dy = ((y - 0.5).abs() - reach).max(0.0);
        (x - cx).powi(2) + dy * dy <= r * r
    })
}

/// The icon as RGBA rows, `size` pixels square, alpha not premultiplied.
pub fn draw(size: u32) -> Vec<u8> {
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    let step = 1.0 / (size * SAMPLES) as f32;
    for py in 0..size {
        for px in 0..size {
            let mut sum = [0.0f32; 3];
            let mut covered = 0.0;
            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    let x = (px * SAMPLES + sx) as f32 * step + step / 2.0;
                    let y = (py * SAMPLES + sy) as f32 * step + step / 2.0;
                    if !in_tile(x, y) {
                        continue;
                    }
                    let color = if in_bar(x, y) { INK } else { [0, 1, 2].map(|c| TOP[c] + (BOTTOM[c] - TOP[c]) * y) };
                    for c in 0..3 {
                        sum[c] += color[c];
                    }
                    covered += 1.0;
                }
            }
            if covered == 0.0 {
                rgba.extend_from_slice(&[0, 0, 0, 0]);
            } else {
                let alpha = covered / (SAMPLES * SAMPLES) as f32;
                rgba.extend(sum.map(|s| (s / covered).round() as u8));
                rgba.push((alpha * 255.0).round() as u8);
            }
        }
    }
    rgba
}
