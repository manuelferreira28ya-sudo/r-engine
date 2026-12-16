mod articulated;
mod ball_socket;
mod cylindrical;
mod distance;
mod drive;
mod geometry;
mod hinge;
mod inputs;
mod pivot_pairs;
mod prismatic;
mod rope;
mod universal;
#[cfg(test)]
mod distance_tests;
#[cfg(test)]
mod tests;

use std::rc::Rc;
use mlua::Value as LuaValue;
use crate::{Engine, services::{getter, method}, world};
use articulated::{CLASSES, DistanceKind, Kind, pose};
use drive::{Coordinate, Drive, Limits};
use geometry::{Pair, Rows, Warm, angle, cross_axis, position};
use inputs::{Inputs, Keys};
pub(super) use pivot_pairs::PivotPairs;

pub(super) fn install(engine: &Rc<Engine>) {
    let keys = Rc::new(Keys::new(&engine.reflection));
    articulated::install(engine, keys.clone());
    let r = &engine.reflection;
    let mut behaviors = engine.behaviors.borrow_mut();
    for &(name, kind) in CLASSES {
        let Some(class) = r.class_id(name) else { continue };
        let coordinates: &[&str] = match kind {
            Kind::Hinge => &["CurrentAngle"],
            Kind::Slider => &["CurrentPosition"],
            Kind::Cylinder => &["CurrentAngle", "CurrentPosition"],
            Kind::Socket | Kind::Universal => &[],
            Kind::Rope | Kind::Distance(DistanceKind::Rod) => &["CurrentDistance"],
            Kind::Distance(DistanceKind::Spring) => &["CurrentLength"],
            Kind::Distance(DistanceKind::Torsion) => &["CurrentAngle"],
            Kind::Distance(DistanceKind::Plane) => &[],
            Kind::Animation => &[],
            Kind::Rotate => &[],
            Kind::DrivenRotate => &[],
        };
        for &coordinate in coordinates {
            let Some(name) = r.name_id(coordinate) else { continue };
            let keys = keys.clone();
            let linear = coordinate == "CurrentPosition";
            behaviors.add_getter(class, name, getter(move |_, engine, id| {
                let state = engine.state.borrow();
                // Studio 0.747 joint-coordinate-reads: unparenting preserves both
                // Attachment properties, but resets all four readbacks to zero.
                let root = |object| world::joints::world_root(&state, &engine.reflection, object);
                let Some(world) = root(id) else { return Ok(LuaValue::Number(0.0)) };
                let Some(ends) = keys.attachments(&state, id) else { return Ok(LuaValue::Number(0.0)) };
                // Studio 0.750: a disabled rod, spring or rope and even two ends on the same
                // part still give their actual separation before the next step.
                // Removing either part from Workspace returns zero.
                if matches!(kind, Kind::Rope | Kind::Distance(_)) {
                    if ends.iter().any(|&a| root(a) != Some(world)) { return Ok(LuaValue::Number(0.0)); }
                    let [first, second] = ends.map(|a| world::world_cframe(&state, engine, a));
                    if kind == Kind::Distance(DistanceKind::Torsion) {
                        let a = first.matrix3.y_axis;
                        let b = second.matrix3.y_axis;
                        return Ok(LuaValue::Number(f64::from(a.cross(b).length().atan2(a.dot(b)).to_degrees())));
                    }
                    let (a, b) = (first.translation, second.translation);
                    return Ok(LuaValue::Number(f64::from(a.distance(b))));
                }
                let frames = ends.map(|a| pose(world::world_cframe(&state, engine, a)));
                let value = if linear { position(frames) } else {
                    let mut reference = frames[0].rot;
                    if kind == Kind::Cylinder {
                        let input = Inputs { keys: &keys, state: &state, id };
                        reference *= cylindrical::inclination(input.number(keys.inclination));
                    }
                    angle(reference, frames[1].rot).to_degrees()
                };
                Ok(LuaValue::Number(f64::from(value)))
            }));
        }
        distance::install_writes(&mut behaviors, r, class, kind);
        // Studio 0.747, joint-membership and driven-joints: both body IDs return
        // this error for both calls, including a running, torque-limited motor.
        for text in ["GetDebugAppliedForce", "GetDebugAppliedTorque"] {
            if let Some(name) = r.name_id(text) {
                behaviors.add_method(class, name, method(|lua, engine, _, args| {
                    world::camera_moves::int_argument(lua, engine, args, 1)?;
                    crate::lua::raise("Querying applied forces is not currently supported.")
                }));
            }
        }
    }
}
