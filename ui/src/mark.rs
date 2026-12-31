type Segment = (i16, i16, i16, i16);

pub(super) fn design(_name: &str) -> ([u8; 3], &'static [Segment]) {
    let color = [110, 199, 255];
    let lines: &[Segment] = &[
        (9, 23, 16, 18),
        (16, 18, 24, 15),
        (24, 15, 32, 14),
        (32, 14, 40, 15),
        (40, 15, 48, 18),
        (48, 18, 55, 23),
        (16, 31, 23, 27),
        (23, 27, 32, 25),
        (32, 25, 41, 27),
        (41, 27, 48, 31),
        (23, 39, 27, 37),
        (27, 37, 32, 36),
        (32, 36, 37, 37),
        (37, 37, 41, 39),
        (30, 48, 32, 46),
        (32, 46, 34, 48),
        (34, 48, 32, 50),
        (32, 50, 30, 48),
    ];
    (color, lines)
}

pub fn pixels(name: &str) -> Vec<u8> {
    let (color, lines) = design(name);
    let mut pixels = Vec::with_capacity(64 * 64 * 4);
    for y in 0..64 {
        for x in 0..64 {
            let (x, y) = (x as f32, y as f32);
            let outside = (x - x.clamp(14., 49.)).hypot(y - y.clamp(14., 49.)) > 14.;
            let distance = lines
                .iter()
                .map(|&(x1, y1, x2, y2)| {
                    let (a, b) = (x - x1 as f32, y - y1 as f32);
                    let (dx, dy) = ((x2 - x1) as f32, (y2 - y1) as f32);
                    let p = ((a * dx + b * dy) / (dx * dx + dy * dy)).clamp(0., 1.);
                    (a - dx * p).hypot(b - dy * p)
                })
                .fold(64., f32::min);
            let coverage = (2.65 - distance).clamp(0., 1.);
            for (bg, fg) in [17u8, 26, 40].iter().zip(color) {
                pixels.push((*bg as f32 * (1. - coverage) + fg as f32 * coverage) as u8);
            }
            pixels.push(if outside { 0 } else { 255 });
        }
    }
    pixels
}
