type Segment = (i16, i16, i16, i16);

pub(super) fn design(_name: &str) -> ([u8; 3], &'static [Segment]) {
    let color = [94, 226, 219];
    let lines: &[Segment] = &[
        (12, 19, 16, 15),
        (16, 15, 25, 13),
        (25, 13, 39, 13),
        (39, 13, 48, 15),
        (48, 15, 52, 19),
        (52, 19, 48, 23),
        (48, 23, 39, 25),
        (39, 25, 25, 25),
        (25, 25, 16, 23),
        (16, 23, 12, 19),
        (12, 19, 12, 45),
        (12, 45, 17, 49),
        (17, 49, 27, 51),
        (27, 51, 37, 51),
        (37, 51, 47, 49),
        (47, 49, 52, 45),
        (52, 45, 52, 19),
        (12, 32, 17, 36),
        (17, 36, 27, 38),
        (27, 38, 37, 38),
        (37, 38, 47, 36),
        (47, 36, 52, 32),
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
