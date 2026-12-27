// Zeichnet das Programmsymbol: zwei Fensterhälften, eine davon aktiv.
// Wird von build.rs (Exe-Symbol) und vom Programm (Fenstersymbol) benutzt.

/// RGBA-Bild mit `size` x `size` Punkten, oben links beginnend.
pub fn draw(size: usize) -> Vec<u8> {
    const SAMPLES: usize = 4;
    let mut out = Vec::with_capacity(size * size * 4);
    for y in 0..size {
        for x in 0..size {
            let mut sum = [0u32; 4];
            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    let at = |p: usize, s: usize| {
                        (p as f32 + (s as f32 + 0.5) / SAMPLES as f32) / size as f32
                    };
                    let c = sample(at(x, sx), at(y, sy));
                    // Mit Deckkraft gewichten, sonst werden die Ränder dunkel.
                    for i in 0..3 {
                        sum[i] += u32::from(c[i]) * u32::from(c[3]) / 255;
                    }
                    sum[3] += u32::from(c[3]);
                }
            }
            let alpha = sum[3] / (SAMPLES * SAMPLES) as u32;
            for value in &sum[..3] {
                let weighted = (value * 255).checked_div(sum[3]).unwrap_or(0);
                out.push(weighted.min(255) as u8);
            }
            out.push(alpha as u8);
        }
    }
    out
}

fn sample(x: f32, y: f32) -> [u8; 4] {
    const BACK: [u8; 4] = [18, 62, 70, 255];
    const ACTIVE: [u8; 4] = [242, 165, 65, 255];
    const PASSIVE: [u8; 4] = [214, 228, 229, 255];
    const CLEAR: [u8; 4] = [0, 0, 0, 0];
    if !rounded(x, y, [0.03, 0.03, 0.97, 0.97], 0.2) {
        return CLEAR;
    }
    let (inside, color) = if x < 0.5 {
        (rounded(x, y, [0.17, 0.2, 0.47, 0.8], 0.06), ACTIVE)
    } else {
        (rounded(x, y, [0.53, 0.2, 0.83, 0.8], 0.06), PASSIVE)
    };
    if !inside {
        return BACK;
    }
    let left = if x < 0.5 { 0.23 } else { 0.59 };
    let on_line = [0.32, 0.46, 0.60]
        .iter()
        .any(|line| (y - line).abs() < 0.03);
    if on_line && x > left && x < left + 0.18 {
        BACK
    } else {
        color
    }
}

fn rounded(x: f32, y: f32, [x0, y0, x1, y1]: [f32; 4], radius: f32) -> bool {
    let dx = (x0 + radius - x).max(x - (x1 - radius)).max(0.0);
    let dy = (y0 + radius - y).max(y - (y1 - radius)).max(0.0);
    dx * dx + dy * dy <= radius * radius
}
