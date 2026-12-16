//! Smooth Terrain as seen by queries and the solver. Voxel writes are readable immediately but the
//! surface changes at simulation time (Studio 0.751.0.7511587, server Play: a new Grass slab missed
//! immediately, hit at Y=2 on the next step, and still hit directly after Clear).
//!
//! A vertex lies at the average of the crossings on the twelve edges connecting adjacent voxel
//! centres around a grid point. A crossing is `occupancy * 4` studs from the filled centre. This
//! reproduces the isolated-cell 2/3..10/3 extents, the 1:2 bevel on a Grass slab and the fractions
//! measured on partial layers. This is a geometric fit, not Studio's material-by-material noise.
//! Each solid cell owns its outward quads. Liquid has a separate surface lowered by two studs.
//! Only edited chunks and their neighbours can change. Coalesce flat rectangles inside each chunk
//! so a broad floor needs one query panel and one fixed contact box per patch, not one per cell.
use std::collections::{BTreeMap, BTreeSet};

use glam::{IVec3, Vec3};

use crate::{Engine, InstanceId};
use super::terrain::{CHUNK, Voxels};

mod cast;
pub(super) use cast::{Trace, trace, touches};
#[cfg(test)]
mod tests;

const WATER: u8 = 1;
const SIDE: usize = CHUNK as usize;
const PAD: usize = SIDE + 2;
const WIDTH: f32 = 4.0;
const SPAN: f32 = CHUNK as f32 * WIDTH;
// A deliberately fragmented grid must not exhaust the host by producing millions of convex pieces.
// Report the limit through the ordinary missing-feature path and invalidate the surface as a whole.
const MAX_PANELS: usize = 131_072;

#[derive(Default)]
pub(crate) struct Surface {
    pub(super) part: Option<InstanceId>,
    chunks: BTreeMap<[i32; 3], Patch>,
    count: usize,
    limited: bool,
}

#[derive(Default)]
struct Patch {
    faces: Vec<Face>,
    solids: std::cell::OnceCell<Vec<super::physics::terrain::Piece>>,
}

#[derive(Clone, Copy)]
pub(super) struct Face {
    pub(super) points: [Vec3; 4],
    pub(super) material: u8,
    /// Centre of an adjoining filled cell, used to close an irregular face on the inside.
    pub(super) inside: Vec3,
    pub(super) axis: Vec3,
}

impl Face {
    pub(super) fn triangles(&self) -> [[Vec3; 3]; 2] {
        let [a, b, c, d] = self.points;
        // A shorter diagonal avoids a long narrow fold where only one corner is pushed in.
        if a.distance_squared(c) <= b.distance_squared(d) { [[a, b, c], [c, d, a]] } else { [[a, b, d], [b, c, d]] }
    }
}

impl Surface {
    pub(super) fn pieces(&self) -> impl Iterator<Item = &super::physics::terrain::Piece> {
        self.chunks.values().flat_map(|patch| patch.solids.get_or_init(|| {
            // Scratch::build emits every solid before any liquid.
            let len = patch.faces.partition_point(|face| face.material != WATER);
            super::physics::terrain::make_pieces(&patch.faces[..len])
        }))
    }

    pub(super) fn is_empty(&self) -> bool { self.count == 0 }

    fn refresh(&mut self, voxels: &Voxels, reset: bool, edits: impl Iterator<Item = IVec3>) -> bool {
        if reset { *self = Self::default(); }
        if self.limited { return false; }
        let mut keys = BTreeSet::new();
        for change in edits {
            for x in -1..=1 {
                for y in -1..=1 {
                    for z in -1..=1 {
                        let key = change + IVec3::new(x, y, z);
                        if voxels.has_chunk(key) || self.chunks.contains_key(&key.to_array()) { keys.insert(key.to_array()); }
                    }
                }
            }
        }
        // Remove the old patches before applying the budget: moving a large piece should not count it twice.
        for key in &keys {
            if let Some(old) = self.chunks.remove(key) { self.count -= old.faces.len(); }
        }
        let mut scratch = Scratch::new();
        for key in keys {
            let at = IVec3::from_array(key);
            if !voxels.has_chunk(at) { continue; }
            let patch = scratch.build(voxels, at * CHUNK);
            if patch.faces.is_empty() { continue; }
            self.count += patch.faces.len();
            if self.count > MAX_PANELS {
                *self = Self { limited: true, ..Self::default() };
                return true;
            }
            self.chunks.insert(key, patch);
        }
        false
    }
}

/// Bounds of one published panel for the single-level path planner. Only an upward,
/// horizontal rectangle is guaranteed to support every point of its footprint.
pub(crate) struct WalkPanel {
    pub lo: Vec3,
    pub hi: Vec3,
    pub floor: Option<&'static str>,
    pub water: bool,
}

impl Surface {
    /// A staged join temporarily detaches Workspace children during ReplicatedFirst startup.
    /// The cached geometry is visible only while its Terrain belongs to the queried world.
    pub(crate) fn part_in(&self, state: &crate::State, world: InstanceId) -> Option<InstanceId> {
        self.part.filter(|&id| state.dom.get(id).is_some_and(|node| node.parent == Some(world)))
    }

    pub(crate) fn walk_panels(&self, lo: Vec3, hi: Vec3) -> Option<impl Iterator<Item = WalkPanel> + '_> {
        if self.limited { return None; }
        let first = ((lo - WIDTH) / SPAN).floor().as_ivec3();
        let last = ((hi + WIDTH) / SPAN).floor().as_ivec3();
        let span = [first.x, i32::MIN, i32::MIN]..=[last.x, i32::MAX, i32::MAX];
        Some(self.chunks.range(span).filter(move |&(&[_, y, z], _)| {
            (first.y..=last.y).contains(&y) && (first.z..=last.z).contains(&z)
        }).flat_map(|(_, patch)| &patch.faces).filter_map(move |face| {
            let min = face.points.into_iter().reduce(Vec3::min)?;
            let max = face.points.into_iter().reduce(Vec3::max)?;
            if !min.cmple(hi).all() || !max.cmpge(lo).all() { return None; }
            let water = face.material == WATER;
            let floor = (!water && face.axis == Vec3::Y && face.points == [
                min, Vec3::new(min.x, min.y, max.z), max, Vec3::new(max.x, min.y, min.z),
            ] && min.y == max.y && min.x < max.x && min.z < max.z).then(|| super::terrain::material_enum(face.material));
            Some(WalkPanel { lo: min, hi: max, floor, water })
        }))
    }
}

pub(crate) fn update(engine: &Engine) {
    let mut state = engine.state.borrow_mut();
    let (reset, edits) = state.terrain.take_edits();
    if !reset && edits.is_empty() { return; }
    let Some(class) = engine.reflection.class_id("Terrain") else { return };
    let workspace = engine.world().workspace;
    let Some(part) = state.dom.find_child_of_class(workspace, class) else { return };
    let mut surface = std::mem::take(&mut state.terrain_surface);
    let solids = state.terrain.take_solid_changes();
    let limited = surface.refresh(&state.terrain, reset, edits.iter().copied());
    surface.part = Some(part);
    state.terrain_surface = surface;
    if let Some(physics) = state.physics.as_mut() {
        physics.terrain_changed(workspace, part, reset || limited, solids, edits.into_iter());
    }
    if limited { engine.missing_unprompted_in(&mut state, "Terrain", "surface exceeds the 131072 panel limit, Clear to rebuild"); }
}

#[derive(Clone, Copy, Default)]
struct Sample {
    material: u8,
    solid: f32,
    liquid: f32,
}

impl Sample {
    fn level(self, water: bool) -> f32 { if water { self.liquid } else { self.solid } }
}

struct Scratch {
    // Includes one neighbour on every side. This avoids hash lookups when four faces use the same vertex.
    samples: Vec<Sample>,
    vertices: Vec<Option<Vec3>>,
    row: Vec<Option<Face>>,
}

fn index(p: IVec3) -> usize {
    let a = (p + IVec3::ONE).as_uvec3();
    (a.x as usize * PAD + a.y as usize) * PAD + a.z as usize
}

impl Scratch {
    fn new() -> Self {
        Self { samples: vec![Sample::default(); PAD.pow(3)], vertices: vec![None; PAD.pow(3)], row: vec![None; SIDE * SIDE] }
    }

    fn build(&mut self, voxels: &Voxels, base: IVec3) -> Patch {
        let (mut solid, mut wet) = (false, false);
        for x in -1..=CHUNK {
            for y in -1..=CHUNK {
                for z in -1..=CHUNK {
                    let p = IVec3::new(x, y, z);
                    let cell = voxels.get(base + p);
                    let material = cell.material;
                    let level = if material == 0 || material == WATER { 0.0 } else { cell.read() as f32 };
                    let water = voxels.liquid(base + p);
                    let liquid = if material == WATER { cell.read() as f32 } else if water == 255 { 1.0 } else { water as f32 / 256.0 };
                    self.samples[index(p)] = Sample { material, solid: level, liquid };
                    solid |= level > 0.0;
                    wet |= liquid > 0.0;
                }
            }
        }
        let mut patch = Patch::default();
        for water in [false, true] {
            if !(if water { wet } else { solid }) { continue; }
            self.vertices.fill(None);
            for (normal, across, up) in [
                (IVec3::X, IVec3::Y, IVec3::Z), (IVec3::NEG_X, IVec3::Z, IVec3::Y),
                (IVec3::Y, IVec3::Z, IVec3::X), (IVec3::NEG_Y, IVec3::X, IVec3::Z),
                (IVec3::Z, IVec3::X, IVec3::Y), (IVec3::NEG_Z, IVec3::Y, IVec3::X),
            ] {
                for layer in 0..CHUNK {
                    let mut any = false;
                    for v in 0..CHUNK {
                        for u in 0..CHUNK {
                            let cell = normal.abs() * layer + across * u + up * v;
                            let sample = self.samples[index(cell)];
                            if sample.level(water) == 0.0 { continue; }
                            let next = self.samples[index(cell + normal)];
                            if next.level(water) > 0.0 || water && next.solid > 0.0 { continue; }
                            let start = cell + normal.max(IVec3::ZERO);
                            let points = [start, start + across, start + across + up, start + up].map(|p| {
                                let key = index(p);
                                if let Some(vertex) = self.vertices[key] { return vertex; }
                                let vertex = (base + p).as_vec3() * WIDTH + self.displacement(p, water);
                                self.vertices[key] = Some(vertex);
                                vertex
                            });
                            let inside = (base + cell).as_vec3() * WIDTH + Vec3::splat(WIDTH * 0.5);
                            let face = Face { points, inside, material: if water { WATER } else { sample.material }, axis: normal.as_vec3() };
                            self.row[(v * CHUNK + u) as usize] = Some(face);
                            any = true;
                        }
                    }
                    if any { self.rectangles(&mut patch, across.as_vec3() * WIDTH, up.as_vec3() * WIDTH); }
                }
            }
        }
        patch
    }

    fn displacement(&self, at: IVec3, water: bool) -> Vec3 {
        let mut sum = Vec3::ZERO;
        let (mut crossings, mut square, mut cobble) = (0, false, false);
        for (axis, u, v) in [(IVec3::X, IVec3::Y, IVec3::Z), (IVec3::Y, IVec3::Z, IVec3::X), (IVec3::Z, IVec3::X, IVec3::Y)] {
            for side in [IVec3::ZERO, u, v, u + v] {
                let left = side - IVec3::ONE;
                let a = self.samples[index(at + left)];
                let b = self.samples[index(at + left + axis)];
                let (low, high) = (a.level(water), b.level(water));
                if (low > 0.0) == (high > 0.0) { continue; }
                let (amount, material) = if low > 0.0 { (low, a.material) } else { (1.0 - high, b.material) };
                square |= matches!(material, 5 | 7); // Brick, WoodPlanks
                cobble |= material == 17;
                sum += left.as_vec3() + Vec3::splat(0.5) + axis.as_vec3() * amount;
                crossings += 1;
            }
        }
        let offset = sum * (WIDTH / crossings.max(1) as f32);
        if water { offset - Vec3::Y * 2.0 }
        else if square { Vec3::ZERO }
        else if cobble { (offset / 0.6).round() * 0.6 }
        else { offset }
    }

    /// The occupied side of each rectangle is unchanged. Only neighbouring unit squares in the
    /// same plane, with the same material and a shared edge, may be merged.
    fn rectangles(&mut self, patch: &mut Patch, u: Vec3, v: Vec3) {
        for index in 0..self.row.len() {
            let Some(mut face) = self.row[index].take() else { continue };
            let start = face.points[0];
            let square = |p| [p, p + u, p + u + v, p + v];
            if face.points == square(start) {
                let same = |dx: usize, dy: usize| {
                    let p = start + u * dx as f32 + v * dy as f32;
                    self.row[index + dy * SIDE + dx].is_some_and(|other| other.material == face.material && other.points == square(p))
                };
                let (mut w, mut h) = (1, 1);
                while index % SIDE + w < SIDE && same(w, 0) { w += 1; }
                while index / SIDE + h < SIDE && (0..w).all(|x| same(x, h)) { h += 1; }
                for y in 0..h {
                    let first = index + y * SIDE;
                    self.row[first..first + w].fill(None);
                }
                let (a, b) = (u * w as f32, v * h as f32);
                face.inside += ((a - u) + (b - v)) * 0.5;
                face.points = [start, start + a, start + a + b, start + b];
            }
            patch.faces.push(face);
        }
    }
}
