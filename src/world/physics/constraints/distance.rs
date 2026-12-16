//! Attachment separations, angular springs and sliding on a plane. See docs/engine.md for the
//! Studio 0.750 measurements. All rows participate in the same solve as contacts and motors.

use std::rc::Rc;
use glam::Vec3;
use crate::{Value, lua, reflection::{ClassId, Reflection}, services::Behaviors};
use super::super::rows::{Row, Step};
use super::{Coordinate, DistanceKind, Inputs, Kind, Limits, Pair, Rows, cross_axis, geometry::JOINT_COMPLIANCE};

/// Studio 0.750.0.7502041: write -10, 0, .001 and 999999, then read the property immediately.
/// MinLength and MaxLength keep their separate values even when written in reverse order.
pub(super) fn install_writes(behaviors: &mut Behaviors, reflection: &Reflection, class: ClassId, kind: Kind) {
    const INF: f64 = f64::INFINITY;
    let ranges: &[(&str, f64, f64)] = match kind {
        Kind::Rope => &[("Length", 0.0, INF), ("Restitution", 0.0, 1.0), ("WinchSpeed", 0.0, INF),
            ("WinchForce", 0.0, INF), ("WinchTarget", 0.0, INF), ("WinchResponsiveness", 5.0, 200.0), ("Thickness", 0.0, INF)],
        Kind::Distance(DistanceKind::Rod) => &[("Length", 0.2, INF), ("LimitAngle0", 0.0, 180.0), ("LimitAngle1", 0.0, 180.0), ("Thickness", 0.0, INF)],
        Kind::Distance(DistanceKind::Spring) => &[("Damping", 0.0, INF), ("Stiffness", 0.0, INF), ("MaxForce", 0.0, INF),
            ("FreeLength", 0.1, INF), ("MinLength", 0.0, INF), ("MaxLength", 0.1, INF),
            ("Radius", 0.0, INF), ("Thickness", 0.0, INF), ("Coils", 0.0, 8.0)],
        Kind::Distance(DistanceKind::Torsion) => &[("Damping", 0.0, INF), ("Stiffness", 0.0, INF), ("MaxTorque", 0.0, INF),
            ("MaxAngle", 0.1, 180.0), ("Restitution", 0.0, 1.0), ("Radius", 0.0, INF), ("Coils", 0.0, 8.0)],
        _ => return,
    };
    for &(name, low, high) in ranges {
        let Some(key) = reflection.name_id(name) else { continue };
        let Some(info) = reflection.class_property(class, key).cloned() else { continue };
        behaviors.add_setter(class, key, Rc::new(move |vm, engine, id, value| {
            let Value::Number(n) = lua::convert::coerce(vm, engine, &info, &value)? else { return Ok(()) };
            // Studio 0.751, script reads after NaN: properties with a lower bound alone
            // return that minimum. Those with both bounds retain NaN.
            let stored = if high.is_infinite() { n.max(low) } else { n.clamp(low, high) };
            lua::instance::set_property(engine, id, key, Value::Number(f64::from(stored as f32)));
            Ok(())
        }));
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Spring {
    stiffness: f32,
    damping: f32,
    maximum: f32,
}

impl Spring {
    fn read(input: &Inputs<'_>, torque: bool) -> Self {
        let keys = input.keys;
        Self { stiffness: input.number(keys.stiffness).max(0.0), damping: input.number(keys.damping).max(0.0),
            maximum: input.number(if torque { keys.max_torque } else { keys.max_force }).max(0.0) }
    }

    fn emit(&self, pair: &Pair, step: &Step<'_>, rows: &mut Rows<'_>, mut row: Row, error: f32) {
        if self.maximum == 0.0 || (self.stiffness == 0.0 && self.damping == 0.0) { return; }
        let dt = pair.dt;
        let mut inverse = 0.0;
        for (body, j) in row.bodies.into_iter().zip(row.jacobian) {
            inverse += step.inverse_mass(body) * j.linear.length_squared() + j.angular.dot(step.inverse_inertia(body) * j.angular);
        }
        if !(inverse > 0.0 && inverse.is_finite() && error.is_finite()) { return; }
        let k = self.stiffness;
        let d = self.damping;
        let softness = dt * (d + dt * k);
        // Solve F = -k*(x + dt*v') - d*v' against the final velocity v'. Even a weak spring
        // can be coupled to several others. Freezing their individual impulses from the initial
        // speed let a four-corner suspension add energy to a stationary load.
        let budget = self.maximum * dt;
        row.min_impulse = -budget;
        row.max_impulse = budget;
        row.target = if k == 0.0 || d.is_infinite() { 0.0 } else { -error / (dt + d / k) };
        row.compliance = (softness * inverse).recip();
        if !row.target.is_finite() || !row.compliance.is_finite() { return; }
        rows.push(row);
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Distance {
    Rod { length: f32, cones: Option<[f32; 2]> },
    Spring { force: Spring, rest: f32, bounds: Option<[f32; 2]> },
    Torsion { torque: Spring, stop: Option<(f32, f32)> },
    Plane,
}

impl Distance {
    pub fn read(input: &Inputs<'_>, kind: DistanceKind) -> Self {
        let keys = input.keys;
        let limits = input.state.dom.boolean(input.id, keys.limits_enabled) == Some(true);
        match kind {
            DistanceKind::Rod => Self::Rod { length: input.number(keys.length).max(0.2),
                cones: limits.then(|| keys.rod_angles.map(|name| input.number(name).clamp(0.0, 180.0).to_radians())) },
            DistanceKind::Spring => Self::Spring { force: Spring::read(input, false), rest: input.number(keys.free_length).max(0.1),
                bounds: limits.then(|| [input.number(keys.min_length).max(0.0), input.number(keys.max_length).max(0.1)]) },
            DistanceKind::Torsion => Self::Torsion { torque: Spring::read(input, true), stop: input.cone(keys.max_angle) },
            DistanceKind::Plane => Self::Plane,
        }
    }

    pub fn moving(&self, pair: &Pair) -> bool {
        match *self {
            Self::Rod { length, .. } => (length - pair.gap().length()).abs() > 0.01,
            Self::Spring { force, rest, .. } if force.stiffness > 0.0 && force.maximum > 0.0 => {
                // A heavily damped suspension can still be closing at a steady sub-sleep speed.
                // A stationary spring supporting a load can sleep even while extended.
                let gap = pair.gap();
                let error = gap.length() - rest;
                let Some(axis) = gap.try_normalize() else { return false };
                let speed = pair.velocity(&pair.distance_row(axis));
                error.abs() > 0.05 && speed.abs() > 0.05 && error * speed < 0.0
            }
            _ => false,
        }
    }

    pub fn emit(&self, pair: &Pair, step: &Step<'_>, rows: &mut Rows<'_>) {
        let [a, b] = pair.frames;
        match *self {
            Self::Plane => {
                // Attachment0's primary axis is the plane normal. Nothing resists tangential motion.
                let axis = a.rot.x_axis;
                let mut row = pair.rail_row(axis);
                row.compliance = JOINT_COMPLIANCE;
                row.position_target = Some(pair.correction(pair.gap().dot(axis), false));
                rows.push(row);
            }
            Self::Torsion { torque, stop } => {
                // Roblox's torsion spring aligns the secondary axes. The reading is unsigned.
                let (axis, angle) = cross_axis(a.rot.y_axis, b.rot.y_axis, 1e-6, || a.rot.x_axis);
                let row = pair.angular(axis);
                if angle > 1e-6 { torque.emit(pair, step, rows, row, angle); }
                if let Some((limit, restitution)) = stop && angle >= limit && limit < std::f32::consts::PI {
                    let at = Coordinate { row, value: angle, angular: true };
                    Limits::stop(&at, pair, angle - limit, 1.0, restitution, rows);
                }
            }
            Self::Rod { length, cones } => {
                let separation = pair.gap().length();
                let axis = pair.gap().try_normalize().unwrap_or(a.rot.x_axis);
                let mut row = pair.distance_row(axis);
                // Studio's centred 5-stud rod at 4 or 6 studs recovered 0.59940 in two fine ticks
                // with zero speed. Limit only the pose solve, without accelerating the endpoints.
                let travel = 0.3 * pair.ticks as f32;
                row.compliance = JOINT_COMPLIANCE;
                row.position_target = Some((length - separation).clamp(-travel, travel) / (1.001 * pair.dt));
                rows.push(row);
                if let Some(limits) = cones && separation > 1e-6 {
                    for (side, limit) in limits.into_iter().enumerate() {
                        rod_limit(pair, rows, axis, separation, side, limit);
                    }
                }
            }
            Self::Spring { force, rest, bounds } => {
                let distance = pair.gap().length();
                let axis = pair.gap().try_normalize().unwrap_or(a.rot.x_axis);
                let row = pair.distance_row(axis);
                force.emit(pair, step, rows, row, distance - rest);
                if let Some([low, high]) = bounds {
                    let at = Coordinate { row, value: distance, angular: false };
                    let upper = high.max(low);
                    if distance >= upper { Limits::stop(&at, pair, distance - upper, 1.0, 0.0, rows); }
                    if distance <= low { Limits::stop(&at, pair, low - distance, -1.0, 0.0, rows); }
                }
            }
        }
    }
}

/// Constrain the angle between a rod end's primary axis and its direction to the other end.
/// The direction itself rotates at (axis x relative endpoint velocity) / length. Each cone
/// therefore needs both a point impulse and a reaction torque at the end that owns the axis.
fn rod_limit(pair: &Pair, rows: &mut Rows<'_>, axis: Vec3, length: f32, side: usize, limit: f32) {
    if limit >= std::f32::consts::PI { return; }
    let reference = pair.frames[side].rot.x_axis;
    let ray = if side == 0 { axis } else { -axis };
    let (normal, angle) = cross_axis(reference, ray, 1e-6, || Vec3::ZERO);
    if angle < limit || normal == Vec3::ZERO { return; }
    let mut row = pair.distance_row(normal.cross(axis) / length);
    row.jacobian[side].angular -= normal;
    let at = Coordinate { row, value: angle, angular: true };
    Limits::stop(&at, pair, angle - limit, 1.0, 0.0, rows);
}
