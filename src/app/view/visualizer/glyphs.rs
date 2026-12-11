//! Meadow's glyphs: 5×7 cells of text, drawn as bits for its program
//! (`super::styles::MEADOW`). First a density ramp, darkest to brightest,
//! for cells where no strand clearly shows; then strokes, 12 angles × 4
//! weights (a twelfth of a half turn apart: as fine as 5×7 pixels tell
//! apart), turned in small steps as the grass turns. Each weight lights
//! about the same number of pixels at every angle, so that a horizontal
//! stroke reads no darker than a diagonal one. A glyph keeps its last
//! column and bottom row blank (the strokes their last two columns' worth
//! of the box, as the font), so that neighbours never join into lines.

/// A glyph's cell, in pixels.
pub(super) const WIDTH: usize = 5;
pub(super) const HEIGHT: usize = 7;
/// The strokes' angles, over half a turn.
pub(super) const BINS: usize = 12;
/// Each weight's stroke: its half length, in pixels, and the pixels it
/// lights; light to heavy.
const WEIGHTS: [(f32, usize); 4] = [(1.6, 3), (3.6, 6), (3.6, 10), (3.6, 14)];
/// The ramp, darkest to brightest, top row first (the bottom one blank).
const RAMP: [[&str; 6]; 10] = [
    [".....", ".....", ".....", ".....", ".....", "....."],
    [".....", ".....", ".....", ".....", ".....", "..#.."],
    [".....", ".....", "..#..", ".....", ".....", "..#.."],
    [".....", ".....", ".....", ".###.", ".....", "....."],
    [".....", ".....", "..#..", ".###.", "..#..", "....."],
    [".....", ".....", ".###.", ".....", ".###.", "....."],
    [".....", ".....", "..##.", ".#..#", ".#..#", "..##."],
    [".....", "..#..", "#.#.#", ".###.", "#.#.#", "..#.."],
    [".....", ".#.#.", "#####", ".#.#.", "#####", ".#.#."],
    ["..##.", ".#..#", ".#.##", ".#.##", ".#...", "..###"],
];

/// A glyph's pixel at `row` (from the top) and `column`: its bit.
fn bit(row: usize, column: usize) -> u32 {
    1 << (row * WIDTH + column)
}

/// The stroke through the middle of the box at `angle` (radians up from
/// the right), `half_length` long either side and `half_thick` thick
/// either side: the pixels at least 5 of whose 16 samples it covers.
fn stroke(angle: f32, half_length: f32, half_thick: f32) -> u32 {
    let (dx, dy) = (angle.cos(), angle.sin());
    let mut glyph = 0;
    // Rows counted up from the bottom; centred on a pixel, so that a line
    // one pixel wide stays one pixel wide.
    for y in 1..HEIGHT {
        for x in 0..WIDTH - 1 {
            let mut hits = 0;
            for sy in 0..4 {
                for sx in 0..4 {
                    let px = x as f32 + (sx as f32 + 0.5) / 4.0 - 1.5;
                    let py = y as f32 + (sy as f32 + 0.5) / 4.0 - 3.5;
                    let along = px * dx + py * dy;
                    let across = (py * dx - px * dy).abs();
                    if across <= half_thick && along.abs() <= half_length {
                        hits += 1;
                    }
                }
            }
            if hits >= 5 {
                glyph |= bit(HEIGHT - 1 - y, x);
            }
        }
    }
    glyph
}

/// The stroke at `angle` that lights nearest `target` pixels while still
/// reading as a line (never thicker than half as long), as near
/// `half_length` long as it can.
fn fit(angle: f32, half_length: f32, target: usize) -> u32 {
    let mut best = (f32::INFINITY, 0);
    for tenths in 8..=46 {
        let length = tenths as f32 / 10.0;
        let mut twentieths = 4;
        while twentieths as f32 * 0.05 <= length * 0.5 + 1e-6 {
            let thick = twentieths as f32 * 0.05;
            let glyph = stroke(angle, length, thick);
            let lit = glyph.count_ones() as usize;
            let cost =
                lit.abs_diff(target) as f32 * 10.0 + (length - half_length).abs() + thick * 0.1;
            if cost < best.0 {
                best = (cost, glyph);
            }
            twentieths += 1;
        }
    }
    best.1
}

/// Every glyph: the ramp, then each weight's strokes by angle.
pub(super) fn table() -> Vec<u32> {
    let ramp = RAMP.iter().map(|rows| {
        let mut glyph = 0;
        for (row, line) in rows.iter().enumerate() {
            for (column, pixel) in line.bytes().enumerate() {
                if pixel == b'#' {
                    glyph |= bit(row, column);
                }
            }
        }
        glyph
    });
    let strokes = WEIGHTS.iter().flat_map(|&(half_length, target)| {
        (0..BINS).map(move |angle| {
            fit(
                angle as f32 / BINS as f32 * std::f32::consts::PI,
                half_length,
                target,
            )
        })
    });
    ramp.chain(strokes).collect()
}

/// The glyphs as the program reads them: their bits, the share of the
/// cell each lights, and their counts.
pub(super) fn wgsl() -> String {
    let table = table();
    let count = table.len();
    let bits: Vec<String> = table.iter().map(|glyph| format!("{glyph}u")).collect();
    let covers: Vec<String> = table
        .iter()
        .map(|glyph| format!("{:?}", glyph.count_ones() as f32 / (WIDTH * HEIGHT) as f32))
        .collect();
    format!(
        "const GLYPH_WIDTH: i32 = {WIDTH};\nconst GLYPH_HEIGHT: i32 = {HEIGHT};\n\
         const GLYPH_BINS: i32 = {BINS};\nconst GLYPH_RAMP: i32 = {};\n\
         var<private> GLYPHS: array<u32, {count}> = array<u32, {count}>({});\n\
         var<private> GLYPH_COVERS: array<f32, {count}> = array<f32, {count}>({});\n",
        RAMP.len(),
        bits.join(", "),
        covers.join(", "),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_weight_lights_about_as_much_at_every_angle() {
        let table = table();
        for (weight, &(_, target)) in WEIGHTS.iter().enumerate() {
            let start = RAMP.len() + weight * BINS;
            let lit: Vec<usize> = table[start..start + BINS]
                .iter()
                .map(|glyph| glyph.count_ones() as usize)
                .collect();
            for &count in &lit {
                assert!(count.abs_diff(target) <= 2, "weight {weight}: {lit:?}");
            }
            let heavier = WEIGHTS
                .get(weight + 1)
                .map_or(usize::MAX, |&(_, next)| next);
            assert!(
                lit.iter().all(|&count| count < heavier),
                "weight {weight}: {lit:?}"
            );
        }
    }

    #[test]
    fn the_strokes_turn_with_their_angle() {
        let table = table();
        let heavy = RAMP.len() + 2 * BINS;
        let rows = |glyph: u32| {
            (0..HEIGHT - 1)
                .filter(|&row| (0..WIDTH).any(|column| glyph & bit(row, column) != 0))
                .count()
        };
        let columns = |glyph: u32| {
            (0..WIDTH)
                .filter(|&column| (0..HEIGHT - 1).any(|row| glyph & bit(row, column) != 0))
                .count()
        };
        // Flat: wider than tall; upright: taller than wide.
        let flat = table[heavy];
        let upright = table[heavy + BINS / 2];
        assert!(columns(flat) >= rows(flat), "{flat:030b}");
        assert!(rows(upright) > columns(upright), "{upright:030b}");
        // Nothing lights the blank column or row.
        for &glyph in &table {
            assert_eq!(glyph >> ((HEIGHT - 1) * WIDTH), 0);
        }
        for &glyph in &table[RAMP.len()..] {
            assert!((0..HEIGHT - 1).all(|row| glyph & bit(row, WIDTH - 1) == 0));
        }
    }
}
