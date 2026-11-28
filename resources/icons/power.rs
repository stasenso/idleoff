pub const SIDE: usize = 32;

pub fn pixels(color: u32, ink: u32, crossed: bool) -> [u32; SIDE * SIDE] {
    let mut result = [0; SIDE * SIDE];
    for y in 0..SIDE {
        for x in 0..SIDE {
            let dx = x as i32 - 16;
            let dy = y as i32 - 16;
            let radius = dx * dx + dy * dy;
            if radius > 14 * 14 {
                continue;
            }
            let ring = (49..=90).contains(&radius) && (dy > -6 || dx.abs() > 4);
            let bar = dx.abs() <= 1 && (-10..=0).contains(&dy);
            let slash = crossed && (dx - dy).abs() <= 1;
            let outline = crossed && (dx - dy).abs() <= 3;
            let rgb = if slash || ((ring || bar) && !outline) {
                ink
            } else {
                color
            };
            result[y * SIDE + x] = 0xff00_0000 | rgb;
        }
    }
    result
}
