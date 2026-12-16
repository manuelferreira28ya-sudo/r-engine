//! Solid Terrain and anything welded to it share the same fixed assembly. Cache the shapes of
//! unchanged chunks and visit only the affected sleeping bodies when a voxel changes.
use std::sync::Arc;
use glam::{IVec3, Mat3, Vec3};

use crate::{Engine, InstanceId, State};
use crate::world::{gravity, terrain, terrain_surface::Face};
use super::{
    Names, Physics, body::{Collider, FloorGeometry, Pieces}, collide::{Hull, Pose, Shape},
    collision_filter, contact::Material, events::Events,
};

impl Physics {
    pub(in crate::world) fn terrain_changed(&mut self, world: InstanceId, part: InstanceId,
        reset: bool, solids: bool, changes: impl Iterator<Item = IVec3>) {
        if solids || reset {
            // A pre-existing edit (for example CollisionGroup) can affect every contact.
            let fresh = self.pending.add(part);
            self.local_terrain = (fresh && !reset).then_some(part);
        }
        // A removed face must wake its riders even though there will no longer be a shape there.
        // Water has no rigid shapes at all, but flooding a sleeping part can lift it off its support.
        if self.dirty || !self.broad.has_resting_shapes() { return; }
        let span = 4.0 * terrain::CHUNK as f32;
        self.broad.wake.clear();
        for key in changes {
            let at = key.as_vec3() * span;
            // An edit can move vertices of the adjacent cell. Cover its corners and the solver margin.
            self.broad.wake_terrain(&self.bodies, world, at - 8.0, at + span + 8.0);
        }
        for &id in &self.broad.wake {
            self.sleep_changed |= self.sleep.wake(&mut self.bodies, id, &mut self.events);
        }
        self.broad.wake.clear();
    }
}

/// A patch owns only geometry. Group masks, contact properties and event interest belong to
/// the current assembly and are applied afresh when it is built.
pub(in crate::world) struct Piece {
    material: u8,
    shape: Shape,
    centre: Vec3,
    half: Vec3,
}

pub(in crate::world) fn make_pieces(faces: &[Face]) -> Vec<Piece> {
    let mut list = Vec::new();
    for face in faces {
        for_shape(face, |shape, centre, half| list.push(Piece { material: face.material, shape, centre, half }));
    }
    list
}

#[allow(clippy::too_many_arguments)]
pub(super) fn append(engine: &Engine, state: &State, setup: &gravity::Setup, names: &Names, events: &Events,
    masks: &[u32], pieces: &mut Pieces, part: InstanceId, index: usize, origin: Vec3) {
    let start = pieces.colliders.len();
    let (group, mask) = collision_filter(state, part, names.group, masks);
    let collidable = state.dom.boolean(part, names.participation.collide) != Some(false);
    let (can_touch, interested) = events.flags(state, part);
    let serial = state.dom.at(part).serial;
    let materials = std::array::from_fn::<_, { terrain::MATERIALS.len() }, _>(|i| {
        let item = engine.reflection.enum_item("Material", terrain::material_enum(i as u8))?;
        Some((item, Material::from_properties(gravity::material_properties(setup, Some(item)))))
    });
    if collidable || can_touch {
        for piece in state.terrain_surface.pieces() {
            let Some((item, material)) = materials[piece.material as usize] else { continue };
            let pose = Pose { pos: piece.centre, rot: Mat3::IDENTITY };
            let from_body = Pose { pos: piece.centre - origin, rot: Mat3::IDENTITY };
            pieces.colliders.push(Collider {
                body: 0, part, serial, entered: 0, part_index: index,
                shape: piece.shape.clone(), local: pose, from_body, pose, centre: Vec3::ZERO, half: piece.half,
                group, mask, material, floor_geometry: FloorGeometry::Terrain(item),
                collidable, can_touch, interested, deferred_mesh: false,
            });
        }
    }
    pieces.poses.push(Pose { pos: -origin, rot: Mat3::IDENTITY });
    pieces.ranges.push(start..pieces.colliders.len());
}

/// A rectangular surface gets a single inward-facing slab with no internal edges. Where cells
/// bevel or curve, close each of the exposed triangles back to the centre of its filled cell.
fn for_shape(face: &Face, mut emit: impl FnMut(Shape, Vec3, Vec3)) {
    let [a, b, c, d] = face.points;
    let axis = face.axis;
    let depth = (a - face.inside).dot(axis);
    if b - a == c - d && d - a == c - b && depth > 0.0
        && (b - a).dot(axis) == 0.0 && (d - a).dot(axis) == 0.0
        && (b - a).abs().dot((d - a).abs()) == 0.0
    {
        let half = ((c - a).abs() + axis.abs() * depth) * 0.5;
        if half.min_element() > 0.0 {
            emit(Shape::Box { half }, (a + c - axis * depth) * 0.5, half);
        }
        return;
    }
    for [a, b, c] in face.triangles() {
        let lo = a.min(b).min(c.min(face.inside));
        let hi = a.max(b).max(c.max(face.inside));
        let centre = (lo + hi) * 0.5;
        let points = [a, b, c, face.inside].map(|p| p - centre);
        if let Some(hull) = Hull::new(points.to_vec(), vec![vec![0,1,2], vec![0,1,3], vec![1,2,3], vec![2,0,3]]) {
            emit(Shape::Hull { hull: Arc::new(hull), scale: Vec3::ONE }, centre, (hi - lo) * 0.5);
        }
    }
}
