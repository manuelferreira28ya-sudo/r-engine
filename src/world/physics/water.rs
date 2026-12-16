//! Water forces for the Workspace. Studio 0.750.0.7502041 server Play, submerged unrotated
//! blocks under gravity 196.2 and 80: terminal speed = gravity * (1 - density) * volume /
//! (11.4 * projected area). A two-stud cube of density .7 rises at 10.33 or 4.21 studs/s.
//! At diameter four a sphere rises at 13.77 and an X cylinder of length four at 16.22.
//! The partial immersion fit uses the cell columns under the part's bounds. Angular damping,
//! displaced volume at a sloping shore, and torque on welded assemblies are approximations.

use glam::{DMat3, DVec3, IVec3, Mat3, Vec3};

use crate::{InstanceId, State};
use crate::world::terrain::Voxels;
use super::{Input, Names, body::{Collider, FloorGeometry}, collide::Shape, events::Events, group_index};

const DRAG: f32 = 11.4;
const WIDTH: f32 = 4.0;

pub(super) struct Pool {
    terrain: InstanceId,
    group: u32,
    collidable: bool,
    touch: bool,
    interested: bool,
    filter_touches: bool,
}

impl Pool {
    pub fn read(state: &State, names: &Names, events: &Events) -> Option<Self> {
        if !state.terrain.has_water() { return None; }
        let terrain = state.terrain_surface.part?;
        let world = state.dom.get(terrain)?.parent?;
        let (touch, interested) = events.flags(state, terrain);
        let group = group_index(state, terrain, names.group).map_or(0, |i| 1 << i);
        let collidable = state.dom.boolean(terrain, names.participation.collide) != Some(false);
        let filter_touches = events.touch_groups(state, world) == Some(true);
        Some(Self { terrain, group, collidable, touch, interested, filter_touches })
    }

    /// The ordinary flight and contact paths both apply gravity after the initial velocity.
    /// Apply only the change due to water here, integrated with linear drag to stay bounded
    /// on a light or very small part. The assembly shares one velocity and one inverse mass.
    #[allow(clippy::too_many_arguments)]
    pub fn apply(&self, state: &State, shapes: &[Collider], events: &mut Events, origin: Vec3,
        inverse_mass: f32, inverse_inertia: Mat3, gravity: Vec3, dt: f32, input: &mut Input) {
        if dt <= 0.0 { return; }
        let mut displacement = 0.0;
        let mut area = DVec3::ZERO;
        let mut lift = DVec3::ZERO;
        let mut coupling = DMat3::ZERO;
        let mut resistance = DMat3::ZERO;
        for shape in shapes {
            if matches!(shape.floor_geometry, FloorGeometry::OtherMeshPiece) { continue; }
            let allows = self.group == 0 || shape.group == 0 || shape.mask & self.group != 0;
            let physical = self.collidable && shape.collidable && allows;
            let signal = self.touch && shape.can_touch && (self.interested || shape.interested) && (allows || !self.filter_touches);
            if !(physical || signal) { continue; }
            let rotation = shape.pose.rot;
            let (half, centre) = match &shape.floor_geometry {
                FloorGeometry::Mesh(mesh) => (mesh.half, mesh.centre),
                _ => (shape.half, shape.centre),
            };
            let pos = shape.pose.pos + rotation * centre;
            let extents = match shape.shape {
                Shape::Ball { r } => Vec3::splat(r),
                _ => rotation.abs() * half,
            };
            let fraction = immersed(&state.terrain, pos, extents);
            if fraction <= 0.0 { continue; }
            if signal {
                let (a, b) = if shape.serial <= state.dom.at(self.terrain).serial { (shape.part, self.terrain) } else { (self.terrain, shape.part) };
                events.in_water(state.sched.frame, a, b);
            }
            if !physical { continue; }
            let (volume, projection) = geometry(&shape.shape, half, rotation);
            let arm = (pos - origin).as_dvec3();
            let projected = (projection * fraction).as_dvec3();
            let volume = f64::from(volume * fraction);
            displacement += volume;
            area += projected;
            if arm != DVec3::ZERO {
                let cross = DMat3::from_cols(arm.cross(DVec3::X), arm.cross(DVec3::Y), arm.cross(DVec3::Z));
                let weighted = DMat3::from_diagonal(projected * f64::from(DRAG)) * cross;
                coupling += weighted;
                resistance += cross.transpose() * weighted;
                lift += arm.cross(-gravity.as_dvec3() * volume);
            }
        }
        if displacement <= 0.0 { return; }
        // Integrate the linear and angular drag together, implicitly. Explicit point forces can
        // reverse and amplify rotation on every step when a massless float has a long lever arm.
        // Eliminating the three linear components leaves one 3x3 angular system to solve.
        let h = f64::from(dt);
        let inv = f64::from(inverse_mass);
        let g = gravity.as_dvec3();
        let rate = area * (f64::from(DRAG) * inv);
        let scale = (DVec3::ONE + rate * h).recip();
        let base = (input.linear.as_dvec3() + g * ((1.0 - displacement * inv) * h)) * scale;
        let linear_response = DMat3::from_diagonal(scale * (inv * h)) * coupling;
        let angular_response = inverse_inertia.as_dmat3() * h;
        let spin_drag = 1.0 + rate.element_sum() * h / 3.0;
        let system = DMat3::IDENTITY * spin_drag + angular_response * (resistance - coupling.transpose() * linear_response);
        let rhs = input.spin.as_dvec3() + angular_response * (lift + coupling.transpose() * base);
        let det = system.determinant();
        if !(det > 0.0 && det.is_finite()) { return; }
        let spin = system.inverse() * rhs;
        let linear = (base + linear_response * spin - g * h).as_vec3();
        let spin = spin.as_vec3();
        if linear.is_finite() && spin.is_finite() {
            input.linear = linear;
            input.spin = spin;
        }
    }
}

fn geometry(shape: &Shape, half: Vec3, rotation: Mat3) -> (f32, Vec3) {
    use std::f32::consts::PI;
    match *shape {
        Shape::Ball { r } => {
            let area = PI * r * r;
            (4.0 / 3.0 * r * area, Vec3::splat(area))
        }
        Shape::Cylinder { r, half_len } => {
            let area = PI * r * r;
            let axis = rotation.x_axis.abs();
            let side = (Vec3::ONE - axis * axis).max(Vec3::ZERO);
            let side = Vec3::new(side.x.sqrt(), side.y.sqrt(), side.z.sqrt());
            (2.0 * half_len * area, axis * area + side * (4.0 * half_len * r))
        }
        _ => {
            let size = half * 2.0;
            let factor = match shape { Shape::Wedge { .. } => 0.5, Shape::CornerWedge { .. } => 1.0/3.0, _ => 1.0 };
            let faces = Vec3::new(size.y * size.z, size.z * size.x, size.x * size.y);
            (faces.x * size.x * factor, rotation.abs() * faces)
        }
    }
}

/// Integrate the submerged height in a column. For a very tall part limit work independently
/// of its size. Large footprints sample nine columns, small parts on open water need just one.
fn immersed(voxels: &Voxels, centre: Vec3, half: Vec3) -> f32 {
    if !centre.is_finite() || !half.is_finite() || half.min_element() <= 0.0 { return 0.0; }
    let bottom = centre.y - half.y;
    let top = centre.y + half.y;
    let first = (bottom / WIDTH).floor() as i32;
    let last = (top / WIDTH).floor() as i32;
    let column = |x: f32, z: f32| {
        let x = (x / WIDTH).floor() as i32;
        let z = (z / WIDTH).floor() as i32;
        if last.saturating_sub(first) > 24 {
            let mut wet = 0;
            for k in 0..24 {
                let y = bottom + (k as f32 + 0.5) * (half.y / 12.0);
                let cell = (y / WIDTH).floor() as i32;
                let liquid = voxels.liquid(IVec3::new(x, cell, z));
                if y - cell as f32 * WIDTH < f32::from(liquid) * (WIDTH / 255.0) { wet += 1; }
            }
            return wet as f32 / 24.0;
        }
        let mut height = 0.0;
        for y in first..=last {
            let liquid = voxels.liquid(IVec3::new(x, y, z));
            if liquid != 0 {
                let base = y as f32 * WIDTH;
                let level = base + f32::from(liquid) * (WIDTH / 255.0);
                height += (level.min(top) - base.max(bottom)).max(0.0);
            }
        }
        (height / (2.0 * half.y)).clamp(0.0, 1.0)
    };
    if half.x.max(half.z) <= 2.0 {
        return column(centre.x, centre.z);
    }
    let mut total = 0.0;
    for x in [-2.0/3.0, 0.0, 2.0/3.0] {
        for z in [-2.0/3.0, 0.0, 2.0/3.0] {
            total += column(centre.x + x * half.x, centre.z + z * half.z);
        }
    }
    total / 9.0
}
