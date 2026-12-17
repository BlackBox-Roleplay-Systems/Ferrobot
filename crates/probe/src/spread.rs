//! Where each bot teleports to: its own spot near the scenario's, so that bots running at once
//! don't land on each other. Avatars landing on one spot push each other metres apart, and the
//! teleport is then judged DRIFTED though the region did nothing wrong.
//!
//! Bot 0 (the first, `--user`) keeps the scenario's spot, so a run with one bot is unchanged.

use glam::Vec3;

/// Metres between two bots' spots: avatars are about half a metre wide, and one that lands a little
/// off still keeps clear of the next.
pub const SPACING: f32 = 5.0;
/// The nearest a spot may come to a region's edge (a 256 m region).
pub const MARGIN: f32 = 8.0;
const FAR_EDGE: f32 = 256.0 - MARGIN;

/// The cell of bot `index` on a square spiral around (0, 0): 0 is (0, 0), then (1, 0), (1, 1),
/// (0, 1), (-1, 1), (-1, 0), … so the first bots stay closest to the scenario's spot.
pub fn cell(index: usize) -> (i32, i32) {
    if index == 0 {
        return (0, 0);
    }
    // ring r holds the 8r cells at Chebyshev distance r; it starts after (2r-1)^2 cells
    let mut r = 1i32;
    while ((2 * r + 1) * (2 * r + 1)) as usize <= index {
        r += 1;
    }
    let k = (index - ((2 * r - 1) * (2 * r - 1)) as usize) as i32; // 0..8r
    let side = 2 * r;
    match k / side {
        // up the east side, from (r, -r+1) to (r, r)
        0 => (r, -r + 1 + k),
        // west along the north side, to (-r, r)
        1 => (r - 1 - (k - side), r),
        // down the west side, to (-r, -r)
        2 => (-r, r - 1 - (k - 2 * side)),
        // east along the south side, to (r, -r)
        _ => (-r + 1 + (k - 3 * side), -r),
    }
}

/// Bot `index`'s spot around `base`, on the spiral, kept inside the region.
pub fn around(base: Vec3, index: usize) -> Vec3 {
    let (dx, dy) = cell(index);
    Vec3::new(
        clamp(base.x + dx as f32 * SPACING),
        clamp(base.y + dy as f32 * SPACING),
        base.z,
    )
}

/// Bot `index`'s spot on a north-south line through `base`: the same x, for a crossing's start,
/// so every bot walks the same distance to the border, on its own parallel path. 0, then +1, -1,
/// +2, -2, … spacings.
pub fn along_y(base: Vec3, index: usize) -> Vec3 {
    let step = index.div_ceil(2) as f32;
    let dy = if index % 2 == 1 { step } else { -step };
    Vec3::new(base.x, clamp(base.y + dy * SPACING), base.z)
}

fn clamp(v: f32) -> f32 {
    v.clamp(MARGIN, FAR_EDGE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn the_spiral_starts_at_the_middle_and_walks_out() {
        let first: Vec<_> = (0..10).map(cell).collect();
        assert_eq!(
            first,
            vec![
                (0, 0),
                (1, 0),
                (1, 1),
                (0, 1),
                (-1, 1),
                (-1, 0),
                (-1, -1),
                (0, -1),
                (1, -1),
                (2, -1)
            ]
        );
    }

    #[test]
    fn every_bot_has_its_own_cell_next_to_the_last() {
        let cells: Vec<_> = (0..200).map(cell).collect();
        assert_eq!(cells.iter().collect::<HashSet<_>>().len(), cells.len());
        for w in cells.windows(2) {
            let ((a, b), (c, d)) = (w[0], w[1]);
            assert!(
                (a - c).abs().max((b - d).abs()) == 1,
                "{:?} to {:?}",
                w[0],
                w[1]
            );
        }
        // the first 9 fill ring 1, the first 25 ring 2
        assert!(cells[..9].iter().all(|(x, y)| x.abs().max(y.abs()) <= 1));
        assert!(cells[..25].iter().all(|(x, y)| x.abs().max(y.abs()) <= 2));
    }

    #[test]
    fn bot_zero_keeps_the_scenarios_spot() {
        let base = Vec3::new(128.0, 128.0, 30.0);
        assert_eq!(around(base, 0), base);
        assert_eq!(along_y(base, 0), base);
    }

    #[test]
    fn thirty_two_bots_are_spacing_apart_and_inside_the_region() {
        for base in [
            Vec3::new(128.0, 128.0, 30.0),
            Vec3::new(60.0, 60.0, 30.0),
            Vec3::new(100.0, 100.0, 30.0),
        ] {
            let spots: Vec<Vec3> = (0..32).map(|k| around(base, k)).collect();
            for (i, a) in spots.iter().enumerate() {
                assert!((MARGIN..=FAR_EDGE).contains(&a.x) && (MARGIN..=FAR_EDGE).contains(&a.y));
                assert_eq!(a.z, base.z);
                for b in &spots[i + 1..] {
                    assert!(
                        (a.x - b.x).abs().max((a.y - b.y).abs()) >= SPACING,
                        "{a} and {b}"
                    );
                }
            }
            // 32 bots stay within 3 rings (15 m) of the spot
            assert!(
                spots
                    .iter()
                    .all(|s| (s.x - base.x).abs() <= 15.0 && (s.y - base.y).abs() <= 15.0)
            );
        }
    }

    #[test]
    fn a_crossing_start_moves_only_north_or_south() {
        let base = Vec3::new(230.0, 128.0, 40.0);
        let ys: Vec<f32> = (0..5).map(|k| along_y(base, k).y).collect();
        assert_eq!(ys, vec![128.0, 133.0, 123.0, 138.0, 118.0]);
        let spots: Vec<Vec3> = (0..32).map(|k| along_y(base, k)).collect();
        assert!(spots.iter().all(|s| s.x == base.x && s.z == base.z));
        assert_eq!(
            spots
                .iter()
                .map(|s| s.y as i32)
                .collect::<HashSet<_>>()
                .len(),
            32
        );
    }

    #[test]
    fn a_spot_near_the_edge_stays_inside() {
        let s = around(Vec3::new(250.0, 3.0, 30.0), 6); // cell (-1, -1)
        assert_eq!((s.x, s.y), (245.0, MARGIN));
        assert_eq!(along_y(Vec3::new(240.0, 250.0, 30.0), 1).y, FAR_EDGE);
    }
}
