//! Where a Blockcast or a Shapecast touches a box or a wedge, as a playing client reports the hit Position: the
//! witness of a GJK ray cast in the shape of Bullet's btSubsimplexConvexCast. Measured (Studio 0.747, client and server:
//! tools/parity/probes/query_edges.luau, 30 Blockcasts onto and beside a box's faces, axis-aligned, turned 15, 30 and 45 degrees,
//! onto a turned box, with negative sides down and sideways): this cast reproduces all 30 Positions to four decimals, where the
//! ratio of the centres (each centre divided by its projected half extents) matches only the axis-aligned ones.
//!
//! The cast box A moves along r against the still box B. The first v is A's support against r less B's along r; each step takes
//! w = A's support against v less B's along v, moved with A to the cast so far (lambda r), advances lambda by -v.w / v.r when
//! v.w > 0, adds w's start to the simplex and reduces the simplex to the subset whose hull holds the point closest to the origin
//! (Johnson's sub-algorithm). It stops at |v|^2 <= 1e-4. The Position is that subset's B supports weighted by its barycentric
//! weights. A box's support takes its + half extent on an axis square to the direction (a - tie misses 5 of the 30).
//!
//! The cast only places the Position. The hit, its Distance and its Normal stay with the separating-axis sweep (query.rs
//! sweep_boxes or convex.rs sweep). A wedge starts the simplex on the opposite side (convex.rs contact).

use glam::DVec3;

/// A box: its centre, unit axes and half extents (0 along a flat side)
pub(super) struct CastBox {
    pub centre: DVec3,
    pub axes: [DVec3; 3],
    pub half: DVec3,
}

impl CastBox {
    /// Its corner furthest along `d`, + on an axis square to it
    pub(super) fn support(&self, d: DVec3) -> DVec3 {
        let mut corner = DVec3::ZERO;
        for (i, axis) in self.axes.iter().enumerate() {
            let sign = if axis.dot(d) < 0.0 { -1.0 } else { 1.0 };
            corner += *axis * (sign * self.half[i]);
        }
        self.centre + corner
    }
}

/// The client's hit Position for `a` cast along `motion` onto `b` (see the module); None when the cast leaves no simplex (it
/// starts within the stop distance) or turns away from `b`.
pub(super) fn witness(a: &CastBox, motion: DVec3, b: &CastBox) -> Option<DVec3> {
    cast_witness(|d| a.support(d), motion, |d| b.support(d), -motion, 1e-4)
}

/// Cast two convex shapes given their support mappings. The first direction and squared stop distance matter when several
/// points touch at once: they determine which supports remain in the final simplex.
pub(super) fn cast_witness(a: impl Fn(DVec3) -> DVec3, r: DVec3, b: impl Fn(DVec3) -> DVec3, first: DVec3, stop: f64) -> Option<DVec3> {
    let mut lambda = 0.0;
    let mut v = a(first) - b(-first);
    // (each vertex: its supports' difference at the start, and B's support)
    let mut simplex = [(DVec3::ZERO, DVec3::ZERO); 4];
    let mut weights = [0.0; 4];
    let mut count = 0;
    let mut distance = v.length_squared();
    let mut steps = 0;
    while distance > stop && steps < 32 {
        steps += 1;
        let on_b = b(v);
        let q = a(-v) - on_b;
        if lambda > 1.0 {
            return None;
        }
        let vw = v.dot(q + r * lambda);
        if vw > 0.0 {
            let vr = v.dot(r);
            if vr >= -1e-14 {
                return None;
            }
            lambda -= vw / vr;
        }
        if !simplex[..count].iter().any(|&(p, _)| close(q, p)) {
            // A full 3D simplex either encloses the origin or reduces to a face. If rounding leaves four
            // supports above the stop distance, the witness is degenerate. Keep the sweep's fallback.
            if count == simplex.len() {
                return None;
            }
            simplex[count] = (q, on_b);
            count += 1;
        }
        let points = simplex.map(|(p, _)| p + r * lambda);
        let closest = closest_on_hull(&points[..count])?;
        distance = closest.squared;
        v = closest.point;
        weights = closest.weights;
        count = closest.subset.len();
        // Subset indices increase, so moving them to the front cannot overwrite an unread vertex.
        for (i, &source) in closest.subset.iter().enumerate() {
            simplex[i] = simplex[source];
        }
    }
    if count == 0 {
        return None;
    }
    Some(simplex[..count].iter().zip(weights).fold(DVec3::ZERO, |sum, (&(_, on_b), weight)| sum + on_b * weight))
}

/// numpy's allclose: every component within 1e-8 + 1e-5 |p| of `p`
fn close(q: DVec3, p: DVec3) -> bool {
    (q - p).abs().cmple(DVec3::splat(1e-8) + p.abs() * 1e-5).all()
}

/// The 15 non-empty subsets of a 3D simplex in size then lexicographic order. A smaller simplex skips any
/// subset whose last index lies outside it. This keeps the enumeration and its normal equations on the stack.
const SUBSETS: [&[usize]; 15] = [
    &[0], &[1], &[2], &[3],
    &[0, 1], &[0, 2], &[0, 3], &[1, 2], &[1, 3], &[2, 3],
    &[0, 1, 2], &[0, 1, 3], &[0, 2, 3], &[1, 2, 3],
    &[0, 1, 2, 3],
];

struct Closest {
    squared: f64,
    point: DVec3,
    weights: [f64; 4],
    subset: &'static [usize],
}

/// Johnson's sub-algorithm by enumeration. Keep the first closest point with no weight below -1e-12.
fn closest_on_hull(points: &[DVec3]) -> Option<Closest> {
    let mut best: Option<Closest> = None;
    for subset in SUBSETS {
        if subset[subset.len() - 1] >= points.len() {
            continue;
        }
        let Some(weights) = affine_weights(points, subset) else { continue };
        if weights.iter().any(|&w| w < -1e-12) {
            continue;
        }
        let point = subset.iter().zip(weights).fold(DVec3::ZERO, |sum, (&i, w)| sum + points[i] * w);
        let squared = point.dot(point);
        if best.as_ref().is_none_or(|b| squared < b.squared - 1e-15) {
            best = Some(Closest { squared, point, weights, subset });
        }
    }
    best
}

/// The weights, summing to one, of the closest point on the subset's affine hull.
fn affine_weights(points: &[DVec3], subset: &[usize]) -> Option<[f64; 4]> {
    let n = subset.len() - 1;
    if n == 0 {
        return Some([1.0, 0.0, 0.0, 0.0]);
    }
    let base = points[subset[0]];
    let mut edges = [DVec3::ZERO; 3];
    for (edge, &i) in edges.iter_mut().zip(&subset[1..]) {
        *edge = points[i] - base;
    }
    // The normal equations g mu = -e . p0, solved by elimination with partial pivoting.
    let mut g = [[0.0; 4]; 3];
    for i in 0..n {
        for j in 0..n {
            g[i][j] = edges[i].dot(edges[j]);
        }
        g[i][n] = -edges[i].dot(base);
    }
    for col in 0..n {
        let pivot = (col..n).max_by(|&a, &b| g[a][col].abs().total_cmp(&g[b][col].abs()))?;
        if g[pivot][col] == 0.0 {
            return None;
        }
        g.swap(col, pivot);
        let (above, below) = g.split_at_mut(col + 1);
        let pivot_row = &above[col];
        for row in below.iter_mut() {
            let factor = row[col] / pivot_row[col];
            for (x, top) in row[col..=n].iter_mut().zip(&pivot_row[col..=n]) {
                *x -= factor * top;
            }
        }
    }
    let mut mu = [0.0; 3];
    for row in (0..n).rev() {
        let tail: f64 = (row + 1..n).map(|k| g[row][k] * mu[k]).sum();
        mu[row] = (g[row][n] - tail) / g[row][row];
    }
    Some([1.0 - mu[..n].iter().sum::<f64>(), mu[0], mu[1], mu[2]])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turned(centre: [f64; 3], size: [f64; 3], degrees: f64) -> CastBox {
        let (s, c) = degrees.to_radians().sin_cos();
        CastBox { centre: DVec3::from(centre), axes: [DVec3::new(c, 0.0, -s), DVec3::Y, DVec3::new(s, 0.0, c)], half: DVec3::from(size) / 2.0 }
    }

    #[test]
    fn a_turned_box_lands_where_a_client_reports_it() {
        // query_edges.luau "turned box 30": a 2 x 1 x 1 box turned 30 degrees about Y, cast down 20 from (302, 100, 301) onto a
        // 10 x 1 x 10 wall at y 90; the client reports 301.1091 90.5000 301.3576 (the centre ratio put it at 301.6350, 300.8427)
        let wall = turned([300.0, 90.0, 300.0], [10.0, 1.0, 10.0], 0.0);
        let at = witness(&turned([302.0, 100.0, 301.0], [2.0, 1.0, 1.0], 30.0), DVec3::new(0.0, -20.0, 0.0), &wall).unwrap();
        assert!((at - DVec3::new(301.1091, 90.5, 301.3576)).abs().max_element() < 5e-5, "{at}");
    }

    #[test]
    fn subsets_come_by_size_then_in_order() {
        let combinations = |n, size| SUBSETS.into_iter().filter(|s| s.len() == size && s[s.len() - 1] < n).collect::<Vec<_>>();
        assert_eq!(combinations(4, 2), [[0, 1], [0, 2], [0, 3], [1, 2], [1, 3], [2, 3]]);
        assert_eq!(combinations(3, 3), [[0, 1, 2]]);
        // Every non-empty subset of a tetrahedron appears exactly once.
        let mut masks = SUBSETS.map(|set| set.iter().fold(0usize, |bits, i| bits | (1 << i)));
        masks.sort_unstable();
        assert_eq!(masks, std::array::from_fn(|i| i + 1));
    }

    #[test]
    fn closest_on_full_and_degenerate_simplices() {
        let tetrahedron = [DVec3::X, DVec3::Y, DVec3::Z, -DVec3::ONE];
        let inside = closest_on_hull(&tetrahedron).unwrap();
        assert_eq!(inside.subset, [0, 1, 2, 3]);
        assert!(inside.squared < 1e-28);
        assert!(inside.weights.iter().all(|w| (w - 0.25).abs() < 1e-14));

        // Four collinear supports, two identical. Their closest point lies on the first spanning edge.
        let line = [DVec3::Y - DVec3::X, DVec3::Y + DVec3::X, DVec3::Y + DVec3::X, DVec3::Y + 2.0 * DVec3::X];
        let edge = closest_on_hull(&line).unwrap();
        assert_eq!(edge.subset, [0, 1]);
        assert_eq!(edge.point, DVec3::Y);
        assert_eq!(edge.weights, [0.5, 0.5, 0.0, 0.0]);
    }
}
