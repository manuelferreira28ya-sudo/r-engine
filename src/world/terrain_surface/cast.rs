//! Front-face entry on the same panels used for physical contacts. A ray starting inside a
//! solid does not see its back face on the way out. A sphere may first meet an edge or corner.
use glam::{DVec3, IVec3, Vec3};

use crate::meshes_collision::query::Sweep;
use crate::world::{convex::{self, Polytope}, query::{Hit, Shape}};
use super::{Face, Patch, Surface, SPAN, WATER};

pub(in crate::world) enum Trace<'a> {
    Ray(Vec3),
    Shape(&'a Sweep<'a>),
}

struct Subject {
    start: Vec3,
    reach: Vec3,
    radius: f32,
    polytope: Option<Polytope>,
}

impl Subject {
    fn new(trace: Trace<'_>) -> Self {
        let ball = |start, radius| Self { start, reach: Vec3::splat(radius), radius, polytope: None };
        let poly = |shape: Polytope| {
            let start = shape.center.as_vec3();
            let reach = shape.vertices().iter().fold(Vec3::ZERO, |r, v| r.max((v.as_vec3() - start).abs()));
            Self { start, reach, radius: 0.0, polytope: Some(shape) }
        };
        match trace {
            Trace::Ray(origin) => ball(origin, 0.0),
            Trace::Shape(Sweep::Sphere(center, r)) => ball(*center, *r),
            Trace::Shape(Sweep::Block(frame, size)) => poly(Polytope::of_box(frame, *size * 0.5)),
            Trace::Shape(Sweep::Part(part)) => match part.shape {
                Shape::Ball(r) => ball(part.frame.translation.into(), r),
                _ => poly(part.polytope()),
            },
        }
    }

    fn triangle(&self, face: &Face, points: [Vec3; 3], direction: Vec3) -> Option<Impact> {
        let [a, mut b, mut c] = points.map(|p| p.as_dvec3());
        let mut normal = (b - a).cross(c - a).try_normalize()?;
        if normal.dot(face.axis.as_dvec3()) < 0.0 {
            std::mem::swap(&mut b, &mut c);
            normal = -normal;
        }
        let start = self.start.as_dvec3();
        let delta = direction.as_dvec3();
        let speed = -normal.dot(delta);
        let height = (start - a).dot(normal);
        if speed <= 0.0 || height < -1e-8 { return None; }
        if let Some(moving) = &self.polytope {
            let target = Polytope::triangle([a, b, c], normal);
            let (time, axis) = convex::sweep(moving, direction, &target)?;
            if axis.dot(normal) < -1e-7 { return None; }
            let point = convex::contact(moving, delta, time, axis, &target);
            return Some(Impact { time, position: point, normal: axis.as_vec3() });
        }
        let radius = f64::from(self.radius);
        let edges = [(a, b), (b, c), (c, a)];
        let inside = |point: DVec3| edges.iter().all(|(p, q)| (q - p).cross(point - p).dot(normal) >= -1e-8);
        let time = (height - radius) / speed;
        if time > 1.0 { return None; }
        if time >= 0.0 && (radius == 0.0 || time > 0.0 && time < 1.0) {
            let point = start + delta * time - normal * radius;
            if inside(point) {
                return Some(Impact { time, position: point.as_vec3(), normal: normal.as_vec3() });
            }
        }
        if radius == 0.0 || height <= radius && inside(start) { return None; }

        let mut first = None;
        for (p, q) in edges {
            let axis = q - p;
            let unit = axis.try_normalize()?;
            let flat = |x: DVec3| x - x.dot(unit) * unit;
            // Each edge's finite cylinder and its first endpoint. The next edge checks the other.
            for (relative, travel, point) in [(flat(start - p), flat(delta), false), (start - p, delta, true)] {
                let b = relative.dot(travel);
                let a = travel.length_squared();
                let c = relative.length_squared() - radius * radius;
                let disc = b * b - a * c;
                if b >= 0.0 || c <= 0.0 || disc < 0.0 { continue; }
                let time = c / (disc.sqrt() - b);
                if time >= 1.0 { continue; }
                let center = start + delta * time;
                let along = if point { 0.0 } else { (center - p).dot(axis) / axis.length_squared() };
                if !(0.0..=1.0).contains(&along) { continue; }
                let witness = p + axis * along;
                let n = (center - witness).normalize_or_zero();
                if n.dot(normal) >= -1e-8 && first.is_none_or(|hit: Impact| time < hit.time) {
                    first = Some(Impact { time, position: witness.as_vec3(), normal: n.as_vec3() });
                }
            }
        }
        first
    }
}

#[derive(Clone, Copy)]
struct Impact {
    time: f64,
    position: Vec3,
    normal: Vec3,
}

/// A sweep against a single triangle can catch its artificial edges. Test a point just beyond
/// such an edge, towards the approaching shape. If the surface continues there in the same plane
/// the edge is internal. Keep exposed edges, material boundaries with a step, and tilted faces.
fn internal_edge(surface: &Surface, face: &Face, triangle: [Vec3; 3], hit: &Impact) -> bool {
    let [a,b,c] = triangle.map(|p| p.as_dvec3());
    let Some(normal) = (b-a).cross(c-a).try_normalize() else { return false };
    let axis = hit.normal.as_dvec3();
    let across = axis - normal * axis.dot(normal);
    if across.length_squared() < 1e-10 { return false; }
    let test = hit.position.as_dvec3() + across.normalize() * 0.01;
    let low = ((test - 4.0) / f64::from(SPAN)).floor().as_ivec3();
    let high = ((test + 4.0) / f64::from(SPAN)).floor().as_ivec3();
    for x in low.x..=high.x {
        for y in low.y..=high.y {
            for z in low.z..=high.z {
                let Some(patch) = surface.chunks.get(&[x,y,z]) else { continue };
                for other in &patch.faces {
                    if (other.material == WATER) != (face.material == WATER) || other.axis != face.axis { continue; }
                    let [p,q,r,s] = other.points;
                    let here = test.as_vec3();
                    if here.cmplt(p.min(q).min(r.min(s)) - 0.001).any()
                        || here.cmpgt(p.max(q).max(r.max(s)) + 0.001).any() { continue; }
                    for candidate in other.triangles() {
                        if candidate == triangle { continue; }
                        let [p,q,r] = candidate.map(|p| p.as_dvec3());
                        let Some(n) = (q-p).cross(r-p).try_normalize() else { continue };
                        if n.dot(normal).abs() < 0.999999 || (p-a).dot(normal).abs() > 0.0001 { continue; }
                        if [(p,q),(q,r),(r,p)].iter().all(|(u,v)| (v-u).cross(test-u).dot(n) >= -1e-7) {
                            return true;
                        }
                    }
                }
            }
        }
    }
    false
}

/// Slabs of an AABB expanded by the cast subject. Clip at the current best hit.
fn crosses(start: Vec3, delta: Vec3, lo: Vec3, hi: Vec3, mut end: f32) -> bool {
    let mut begin = 0.0_f32;
    for i in 0..3 {
        if delta[i] == 0.0 {
            if start[i] < lo[i] || start[i] > hi[i] { return false; }
        } else {
            let (a, b) = ((lo[i] - start[i]) / delta[i], (hi[i] - start[i]) / delta[i]);
            begin = begin.max(a.min(b));
            end = end.min(a.max(b));
            if begin > end + 1e-6 { return false; }
        }
    }
    true
}

/// GetTouchingParts sees a solid Terrain surface crossing the part. On Studio 0.750 a block
/// overlapping a Grass plane by .001 reports Terrain. A block wholly below it and water do not.
pub(in crate::world) fn touches(surface: &Surface, own: &crate::world::query::Solid) -> bool {
    if surface.is_empty() { return false; }
    let body = Subject::new(Trace::Shape(&Sweep::Part(own)));
    let low = body.start - body.reach;
    let high = body.start + body.reach;
    let from = ((low - 2.0) / SPAN).ceil().as_ivec3().saturating_sub(IVec3::ONE);
    let to = ((high + 2.0) / SPAN).floor().as_ivec3();
    let intersects = |patch: &Patch| patch.faces.iter().any(|face| {
        if face.material == WATER { return false; }
        let [a, b, c, d] = face.points;
        if a.min(b).min(c.min(d)).cmpgt(high).any() || a.max(b).max(c.max(d)).cmplt(low).any() {
            return false;
        }
        face.triangles().into_iter().any(|points| {
            let [a, b, c] = points.map(|p| p.as_dvec3());
            let Some(normal) = (b-a).cross(c-a).try_normalize() else { return false };
            let n = if normal.dot(face.axis.as_dvec3()) < 0.0 { -normal } else { normal };
            let epsilon = f64::from(crate::world::query::QUERY_OVERLAP);
            if let Some(poly) = &body.polytope {
                let (lo, hi) = poly.interval(n);
                let plane = a.dot(n);
                return lo < plane - epsilon && hi >= plane && convex::depth(poly, &Polytope::triangle([a,b,c], normal)) >= -1e-7;
            }
            let center = body.start.as_dvec3();
            let radius = f64::from(body.radius);
            let height = (center - a).dot(n);
            // Studio counts a sphere tangent to the plane on either side, unlike a flush block.
            if height.abs() > radius { return false; }
            let edges = [(a,b), (b,c), (c,a)];
            edges.iter().all(|(p, q)| (q - p).cross(center - p).dot(normal) >= 0.0)
                || edges.iter().any(|(p, q)| {
                    let edge = q - p;
                    let t = (center - p).dot(edge) / edge.length_squared();
                    center.distance(*p + edge * t.clamp(0.0, 1.0)) <= radius
                })
        })
    });
    let count = to.as_dvec3() - from.as_dvec3() + DVec3::ONE;
    if count.x * count.y * count.z >= surface.chunks.len() as f64 {
        return surface.chunks.iter().any(|(&key, patch)| {
            let cell = IVec3::from_array(key);
            cell.cmpge(from).all() && cell.cmple(to).all() && intersects(patch)
        });
    }
    for x in from.x..=to.x {
        for y in from.y..=to.y {
            for z in from.z..=to.z {
                if surface.chunks.get(&[x,y,z]).is_some_and(intersects) { return true; }
            }
        }
    }
    false
}

pub(in crate::world) fn trace(surface: &Surface, moving: Trace<'_>, direction: Vec3, ignore_water: bool, limit: f32) -> Option<(Hit, u8)> {
    let part = surface.part?;
    let length = direction.length();
    if length <= 0.0 || !length.is_finite() || surface.is_empty() { return None; }
    let body = Subject::new(moving);
    let mut until = (limit / length).min(1.0);
    let mut answer = None;
    let last = body.start + direction * until;
    // The corner of a displaced cell is within two studs of the lattice. Water can be two lower.
    let margin = body.reach + Vec3::new(2.0, 4.0, 2.0);
    let from = ((body.start.min(last) - margin) / SPAN).floor().as_ivec3().saturating_sub(IVec3::ONE);
    let to = ((body.start.max(last) + margin) / SPAN).floor().as_ivec3();
    let mut visit = |key: [i32; 3], patch: &Patch| {
        let low = IVec3::from_array(key).as_vec3() * SPAN;
        if !crosses(body.start, direction, low - margin, low + SPAN + margin, until) { return; }
        for face in &patch.faces {
            if ignore_water && face.material == WATER { continue; }
            let [a, b, c, d] = face.points;
            let lo = a.min(b).min(c.min(d)) - body.reach;
            let hi = a.max(b).max(c.max(d)) + body.reach;
            if !crosses(body.start, direction, lo, hi, until) { continue; }
            for triangle in face.triangles() {
                let Some(hit) = body.triangle(face, triangle, direction) else { continue };
                let distance = (hit.time * f64::from(length)) as f32;
                if distance >= limit || answer.is_some_and(|(previous, _): (Hit, u8)| distance >= previous.distance) { continue; }
                if (body.radius > 0.0 || body.polytope.is_some()) && internal_edge(surface, face, triangle, &hit) { continue; }
                until = hit.time as f32;
                answer = Some((Hit { part, position: hit.position, normal: hit.normal, distance }, face.material));
            }
        }
    };
    let size = to.as_dvec3() - from.as_dvec3() + DVec3::ONE;
    if size.x * size.y * size.z < surface.chunks.len() as f64 {
        for x in from.x..=to.x {
            for y in from.y..=to.y {
                for z in from.z..=to.z {
                    if let Some(patch) = surface.chunks.get(&[x, y, z]) { visit([x, y, z], patch); }
                }
            }
        }
    } else {
        for (&key, patch) in &surface.chunks { visit(key, patch); }
    }
    answer
}
