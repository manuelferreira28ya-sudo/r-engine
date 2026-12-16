use std::{cell::RefCell, rc::Rc};
use glam::{Affine3A, Mat3};
use rustc_hash::{FxHashMap, FxHashSet};
use crate::{Engine, InstanceId, State, reflection::{ClassId, NameId}, value::Value, world::{self, frame, joints}};
use super::super::{collide::Pose, rows::{self, BodyChange, BodyChangeKind, BodyId, Connection, Row, Source, Step}};
use super::{Inputs, Keys, Pair, Rows, Warm, ball_socket::BallSocket, cylindrical::Cylindrical, hinge::Hinge,
    distance::Distance, prismatic::Prismatic, rope::Rope, universal::Universal};

/// Pair constraints without a common pivot.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum DistanceKind { Spring, Rod, Torsion, Plane }

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Kind {
    Hinge,
    Socket,
    Slider,
    Cylinder,
    Universal,
    Rope,
    Distance(DistanceKind),
    /// An AnimationConstraint, registered apart from `CLASSES`: a kinematic one is a rigid joint of world/joints.rs, any other is
    /// not simulated ([`Registry::report_unsimulated`]). It keeps world/joints.rs's Active.
    Animation,
    /// A Rotate (a legacy JointInstance; `R_ENGINE_ROTATE_HINGE`), registered apart from `CLASSES`: a free hinge
    /// between Part0 * C0 and Part1 * C1 about their Z axis, its Active this registry's as a HingeConstraint's (Studio 0.747 and
    /// 0.749: false until physics has taken it, then true while it holds two assemblies; legacy-joints/rotate-hand-hung).
    Rotate,
    /// A RotateP or RotateV, registered as a Rotate is: its hinge also holds the two parts' turn about the axis (a motor at zero
    /// speed with no torque limit). Studio 0.747 and 0.749 stop a hung RotateP's and RotateV's spin about the axis and keep a
    /// sideways arm out (make-joints-surfaces' motor cases, pairs-drop); their torque and BaseAngle were not measured. A Motor or
    /// SteppingMotor face's SurfaceInput (Constant or Sin, ParamA, ParamB) is not modelled: a RotateV whose face would spin it in
    /// Studio is held at zero speed here.
    DrivenRotate,
}

pub(super) const CLASSES: &[(&str, Kind)] = &[("HingeConstraint", Kind::Hinge), ("BallSocketConstraint", Kind::Socket),
    ("PrismaticConstraint", Kind::Slider), ("CylindricalConstraint", Kind::Cylinder), ("UniversalConstraint", Kind::Universal),
    ("RodConstraint", Kind::Distance(DistanceKind::Rod)), ("RopeConstraint", Kind::Rope),
    ("SpringConstraint", Kind::Distance(DistanceKind::Spring)), ("TorsionSpringConstraint", Kind::Distance(DistanceKind::Torsion)),
    ("PlaneConstraint", Kind::Distance(DistanceKind::Plane))];

#[derive(Clone, Copy, PartialEq)]
enum Settings {
    Hinge(Hinge),
    Socket(BallSocket),
    Slider(Prismatic),
    Cylinder(Cylindrical),
    Universal(Universal),
    Rope(Rope),
    Distance(Distance),
}

impl Kind {
    /// None for a class r-engine does not simulate.
    fn read(self, input: &Inputs<'_>) -> Option<Settings> {
        Some(match self {
            Self::Hinge => Settings::Hinge(Hinge::read(input)),
            Self::Socket => Settings::Socket(BallSocket::read(input)),
            Self::Slider => Settings::Slider(Prismatic::read(input)),
            Self::Cylinder => Settings::Cylinder(Cylindrical::read(input)),
            Self::Universal => Settings::Universal(Universal::read(input)),
            Self::Rope => Settings::Rope(Rope::read(input)),
            Self::Distance(kind) => Settings::Distance(Distance::read(input, kind)),
            Self::Animation => return None,
            Self::Rotate => Settings::Hinge(Hinge::free()),
            Self::DrivenRotate => Settings::Hinge(Hinge::held()),
        })
    }
}

#[derive(Clone, Copy)]
struct End {
    attachment: InstanceId,
    part: InstanceId,
    local: Pose,
}

impl PartialEq for End {
    fn eq(&self, other: &Self) -> bool {
        self.attachment == other.attachment && self.part == other.part && self.local.pos == other.local.pos && self.local.rot == other.local.rot
    }
}

pub(super) fn pose(frame: Affine3A) -> Pose { Pose { pos: frame.translation.into(), rot: Mat3::from(frame.matrix3) } }

fn attachment_part(state: &State, engine: &Engine, attachment: InstanceId) -> Option<InstanceId> {
    let mut parent = state.dom.parent_of(attachment)?;
    loop {
        let class = state.dom.at(parent).class;
        if engine.reflection.is_a(class, "BasePart") { return Some(parent); }
        if engine.reflection.is_a(class, "WorldRoot") { return None; }
        parent = state.dom.parent_of(parent)?;
    }
}

impl Keys {
    pub fn attachments(&self, state: &State, joint: InstanceId) -> Option<[InstanceId; 2]> {
        let find = |name| match state.dom.raw_get(joint, name) {
            Some(Value::Instance(id)) if state.dom.get(*id).is_some() => Some(*id),
            _ => None,
        };
        Some([find(self.ends[0])?, find(self.ends[1])?])
    }

    /// A Rotate's ends: its two parts while it is active (world/joints.rs `rotate_parts`: Enabled, in their world or in
    /// JointsService), at C0 and C1 turned so that the hinge's axis, a HingeConstraint attachment's X, is the joint frame's Z,
    /// the axis a legacy Motor turns about.
    fn rotate_ends(&self, state: &State, engine: &Engine, joint: InstanceId) -> Option<[End; 2]> {
        let parts = joints::rotate_parts(state, &engine.reflection, joint)?;
        let world = joints::world_root(state, &engine.reflection, parts[0])?;
        if !state.dom.is_descendant_of(world, engine.world().game) { return None; }
        let turn = Mat3::from_cols(glam::Vec3::Z, glam::Vec3::Y, -glam::Vec3::X);
        let end = |part, frame| {
            let local = pose(frame::affine_of(state.dom.raw_get(joint, frame)));
            End { attachment: joint, part, local: Pose { pos: local.pos, rot: local.rot * turn } }
        };
        Some([end(parts[0], self.rotate[2]), end(parts[1], self.rotate[3])])
    }

    fn endpoints(&self, state: &State, engine: &Engine, joint: InstanceId) -> Option<[End; 2]> {
        if state.dom.boolean(joint, self.enabled) == Some(false) { return None; }
        let world = joints::world_root(state, &engine.reflection, joint)?;
        if !state.dom.is_descendant_of(world, engine.world().game) { return None; }
        let endpoint = |attachment| {
            let part = attachment_part(state, engine, attachment)?;
            if joints::world_root(state, &engine.reflection, part) != Some(world) { return None; }
            let local = if state.dom.parent_of(attachment) == Some(part) {
                frame::affine_of(state.dom.raw_get(attachment, self.cframe))
            } else {
                world::world_cframe(state, engine, part).inverse() * world::world_cframe(state, engine, attachment)
            };
            Some(End { attachment, part, local: pose(local) })
        };
        let [a, b] = self.attachments(state, joint)?;
        let ends = [endpoint(a)?, endpoint(b)?];
        (ends[0].part != ends[1].part).then_some(ends)
    }
}

struct Joint {
    id: InstanceId,
    ends: [End; 2],
    settings: Settings,
    active: bool,
    warm: Warm,
    bodies: [Option<BodyId>; 2],
    running_slot: Option<usize>,
    pending_bind: bool,
}

impl Joint {
    fn is_pivot(&self) -> bool {
        matches!(self.settings, Settings::Hinge(_) | Settings::Socket(_) | Settings::Universal(_))
    }

    fn edit_pivot(&self, state: &mut State, added: bool) {
        // Studio 0.747 joint-pair-free-axes and joint-welded-contact: direct
        // pivots suppress contact. A welded neighbour or a rail still collides.
        if self.is_pivot() && let Some(scene) = &mut state.physics {
            scene.broad.pivots.edit(self.ends.map(|end| end.part), added);
        }
    }

    fn check_active(&mut self, state: &mut State, engine: &Engine) -> bool {
        // Studio 0.747 joint-coordinate-reads, two takes: disabling or clearing
        // an end acts immediately. A new or restored connection first reports
        // Active after physics has registered it. A sleeping connection persists.
        if self.active {
            let roots = self.ends.map(|end| joints::root_part(state, &engine.reflection, end.part));
            self.active = matches!(roots, [Some(a), Some(b)] if a != b &&
                !(joints::is_anchored(state, a) && joints::is_anchored(state, b)));
        }
        self.active
    }

    fn wake(&self, state: &mut State) {
        for end in self.ends { rows::wake(state, end.part); }
    }

    fn emit(&mut self, step: &Step<'_>, output: &mut Vec<Row>, base: usize, lengths: &mut Vec<(InstanceId, f32)>, driven: &mut Vec<BodyId>) {
        self.warm.begin(output.len() - base);
        let [Some(a), Some(b)] = self.bodies else { return };
        let Some(pair) = Pair::new(step, [a, b], self.ends.map(|end| end.part), self.ends.map(|end| end.local)) else { return };
        self.active = true;
        let mut rows = Rows { output, warm: &mut self.warm };
        match self.settings {
            Settings::Hinge(j) => j.emit(&pair, &mut rows),
            Settings::Socket(j) => j.emit(&pair, &mut rows),
            Settings::Slider(j) => j.emit(&pair, &mut rows),
            Settings::Cylinder(j) => j.emit(&pair, &mut rows),
            Settings::Universal(j) => j.emit(&pair, &mut rows),
            Settings::Distance(j) => {
                // Studio 0.751.0.7511587, gravity zero: a rod closing from 100 studs to 5 still moved
                // at 1 s (28.072 studs) and reached 5 by 1.5 s despite zero linear speed.
                if j.moving(&pair) { driven.extend([a, b]); }
                j.emit(&pair, step, &mut rows);
            }
            Settings::Rope(ref mut j) => {
                let previous = j.length;
                j.emit(&pair, &mut rows);
                if previous != j.length {
                    lengths.push((self.id, j.length));
                    driven.extend([a, b]);
                }
            }
        }
        let emitted = &mut rows.output[base + rows.warm.start..];
        pair.apply_fixed_motion(emitted);
        for row in emitted { row.mechanism = Some(self.id); }
    }
}

// The editing hooks maintain the dense list used by the substep. The slot
// lookup and hierarchy walks only run when the scene or its controls change.
struct Registry {
    keys: Rc<Keys>,
    kinds: Vec<Option<Kind>>,
    classes: Vec<(ClassId, Kind)>,
    joints: Vec<Joint>,
    index: FxHashMap<InstanceId, usize>,
    pending: Vec<(InstanceId, Kind)>,
    part_users: FxHashMap<InstanceId, Vec<InstanceId>>,
    body_users: Vec<Vec<InstanceId>>,
    awake: Vec<bool>,
    binding: Vec<InstanceId>,
    changed_users: Vec<InstanceId>,
    running: Vec<usize>,
    emitted: Vec<usize>,
    lengths: Vec<(InstanceId, f32)>,
    /// The constraints this run has listed as unemulated (`Registry::report_unsimulated`), each listed once.
    unsimulated: FxHashSet<InstanceId>,
    /// The script Destroy call whose root's detach made the last pass over every constraint ([`Registry::update_all`]), with the
    /// DOM's write and direct-write versions then: while that call goes on and nothing was written since, another pass finds
    /// what that one left (`Registry::destroyed_inside`)
    fresh: Option<(u64, u64, u64)>,
}

impl Registry {
    fn connections(&mut self, step: &Step<'_>, out: &mut Vec<Connection>) {
        self.bind(step);
        for &slot in &self.running {
            let joint = &self.joints[slot];
            if let [Some(a), Some(b)] = joint.bodies { out.push(Connection { owner: joint.id, bodies: [a, b] }); }
        }
    }

    fn set_running(&mut self, slot: usize, running: bool) {
        let at = &mut self.joints[slot].running_slot;
        if running {
            if at.is_none() {
                *at = Some(self.running.len());
                self.running.push(slot);
            }
        } else if let Some(i) = at.take() {
            self.running.swap_remove(i);
            if let Some(&moved) = self.running.get(i) { self.joints[moved].running_slot = Some(i); }
        }
    }

    fn forget_ends(&mut self, state: &mut State, slot: usize) {
        let joint = &mut self.joints[slot];
        joint.edit_pivot(state, false);
        for end in joint.ends {
            if let Some(list) = self.part_users.get_mut(&end.part) {
                list.retain(|&id| id != joint.id);
                if list.is_empty() {
                    self.part_users.remove(&end.part);
                    rows::release_endpoint(state, end.part);
                }
            }
        }
        for body in joint.bodies.into_iter().flatten() { self.body_users[body].retain(|&id| id != joint.id); }
        joint.bodies = [None; 2];
        self.set_running(slot, false);
    }

    fn mark(&mut self, id: InstanceId) {
        if let Some(&slot) = self.index.get(&id) && !self.joints[slot].pending_bind {
            self.joints[slot].pending_bind = true;
            self.binding.push(id);
        }
    }

    fn track_ends(&mut self, state: &mut State, slot: usize) {
        let joint = &self.joints[slot];
        joint.edit_pivot(state, true);
        for end in joint.ends {
            let users = self.part_users.entry(end.part).or_default();
            if users.is_empty() { rows::retain_endpoint(state, end.part); }
            users.push(joint.id);
        }
        self.mark(joint.id);
    }

    fn bind(&mut self, step: &Step<'_>) {
        let mut pending = std::mem::take(&mut self.binding);
        for id in pending.drain(..) {
            let Some(&slot) = self.index.get(&id) else { continue };
            let joint = &mut self.joints[slot];
            joint.pending_bind = false;
            let bodies = joint.ends.map(|e| step.body(e.part));
            if bodies != joint.bodies {
                for body in joint.bodies.into_iter().flatten() { self.body_users[body].retain(|&owner| owner != id); }
                for body in bodies.into_iter().flatten() {
                    if self.body_users.len() <= body { self.body_users.resize_with(body + 1, Vec::new); }
                    self.body_users[body].push(id);
                }
                joint.bodies = bodies;
                joint.warm.restart();
            }
            let valid = matches!(bodies, [Some(a), Some(b)] if a != b &&
                (step.inverse_mass(a) > 0.0 || step.inverse_mass(b) > 0.0));
            joint.active &= valid;
            let running = valid && matches!(bodies, [Some(a), Some(b)] if
                (self.awake.get(a) == Some(&true) || self.awake.get(b) == Some(&true) || step.awake(a) || step.awake(b)));
            self.set_running(slot, running);
        }
        self.binding = pending;
    }

    fn bodies_changed(&mut self, step: &Step<'_>, changes: &[BodyChange]) {
        if self.joints.is_empty() { self.awake.clear(); return; }
        if !self.binding.is_empty() || changes.iter().any(|c| matches!(c.kind, BodyChangeKind::Added | BodyChangeKind::Changed)) {
            for b in step.awake_bodies() {
                if self.awake.len() <= b { self.awake.resize(b + 1, false); }
                self.awake[b] = true;
            }
        }
        let mut affected = std::mem::take(&mut self.changed_users);
        for change in changes {
            let b = change.body;
            if self.awake.len() <= b { self.awake.resize(b + 1, false); }
            match change.kind {
                BodyChangeKind::Removed | BodyChangeKind::Slept => self.awake[b] = false,
                BodyChangeKind::Woke => self.awake[b] = true,
                BodyChangeKind::Added | BodyChangeKind::Changed => {
                    self.awake[b] |= step.awake(b);
                    for &part in step.parts(b) {
                        if let Some(users) = self.part_users.get(&part) { affected.extend_from_slice(users); }
                    }
                }
            }
            if let Some(users) = self.body_users.get(b) { affected.extend_from_slice(users); }
        }
        for id in affected.drain(..) { self.mark(id); }
        self.changed_users = affected;
        self.bind(step);
    }

    /// r-engine does not simulate a non-kinematic AnimationConstraint. One that would
    /// act (Enabled, both attachments on two parts of the Workspace's world, not a WorldModel's) holds nothing, so the run's
    /// `unemulated` report lists it, once for each constraint (r-engine public issue 102: a lone SpringConstraint let its part
    /// fall with no word of it). Kill switch `R_ENGINE_LEGACY_UNSIMULATED_REPORT=0`.
    fn report_unsimulated(&mut self, state: &mut State, engine: &Engine, id: InstanceId, kind: Kind) {
        if state.physics.is_none() || self.unsimulated.contains(&id) || !legacy_unsimulated_report() { return; }
        // (the constraints a loopback client is sent are the server's to report: counted there once)
        if engine.options.run_context == crate::RunContext::Client && engine.loopback.try_borrow().is_ok_and(|link| link.is_some()) { return; }
        // (a WorldModel's parts have no bodies)
        if joints::world_root(state, &engine.reflection, id) != Some(engine.world().workspace) { return; }
        if self.keys.endpoints(state, engine, id).is_none()
            || kind == Kind::Animation && state.dom.boolean(id, self.keys.kinematic) == Some(true) { return; }
        self.unsimulated.insert(id);
        let class = &engine.reflection.class(state.dom.at(id).class).name;
        let article = if class.starts_with(['A', 'E', 'I', 'O', 'U']) { "an" } else { "a" };
        let member = format!("Active ({article} {class}, which the physics does not simulate)");
        engine.missing_unprompted_in(state, class, &member);
    }

    /// Whether `id`, which a script's Destroy just took from `old_parent` (itself destroyed and taken out by the same call), moved
    /// where no pass over every constraint can find anything new: the call's root was taken out by a pass of its own and nothing
    /// was written since. Every instance of the subtree was out of the DataModel since then and stays out, so no constraint of it
    /// or with an end in it can join the solve, and no other constraint read anything that changed: the pass would find each
    /// constraint as the last one left it. (A Model's PrimaryPart let go, an engine write during the call, moves the versions
    /// on: the next move makes a pass again.)
    fn destroyed_inside(&self, state: &State, id: InstanceId, old_parent: Option<InstanceId>, new_parent: Option<InstanceId>) -> bool {
        let Some(call) = state.dom.destroy_call else { return false };
        new_parent.is_none()
            && self.fresh == Some((call, state.dom.write_version, state.dom.direct_version))
            && state.dom.at(id).has(crate::dom::flags::DESTROYED)
            && old_parent.and_then(|parent| state.dom.get(parent)).is_some_and(|parent| parent.has(crate::dom::flags::DESTROYED) && parent.parent.is_none())
            && destroy_reuses_pass()
    }

    /// After a pass over every constraint ([`Registry::update_all`]) that a script's Destroy made as it took `id` out: what the
    /// moves of the rest of its subtree may reuse ([`Registry::destroyed_inside`])
    fn note_pass(&mut self, state: &State, id: InstanceId, new_parent: Option<InstanceId>) {
        self.fresh = match state.dom.destroy_call {
            Some(call) if new_parent.is_none() && state.dom.at(id).has(crate::dom::flags::DESTROYED) => Some((call, state.dom.write_version, state.dom.direct_version)),
            _ => None,
        };
    }

    fn remove(&mut self, state: &mut State, id: InstanceId) {
        let Some(slot) = self.index.remove(&id) else { return };
        self.joints[slot].wake(state);
        self.forget_ends(state, slot);
        self.joints.swap_remove(slot);
        if let Some(other) = self.joints.get(slot) {
            self.index.insert(other.id, slot);
            if let Some(at) = other.running_slot { self.running[at] = slot; }
        }
    }

    fn update(&mut self, state: &mut State, engine: &Engine, id: InstanceId, kind: Kind) {
        if kind == Kind::Animation {
            self.remove(state, id);
            self.report_unsimulated(state, engine, id, kind);
            return;
        }
        let ends = if matches!(kind, Kind::Rotate | Kind::DrivenRotate) { self.keys.rotate_ends(state, engine, id) } else { self.keys.endpoints(state, engine, id) };
        let Some(ends) = ends else {
            self.remove(state, id);
            return;
        };
        let Some(settings) = kind.read(&Inputs { keys: &self.keys, state, id }) else {
            self.remove(state, id);
            return;
        };
        if let Some(&slot) = self.index.get(&id) {
            let changed_ends = self.joints[slot].ends != ends;
            if !changed_ends && self.joints[slot].settings == settings { return; }
            self.joints[slot].wake(state);
            let changed_parts = self.joints[slot].ends.map(|e| e.part) != ends.map(|e| e.part);
            if changed_parts { self.forget_ends(state, slot); }
            let joint = &mut self.joints[slot];
            if changed_ends { joint.warm.restart(); }
            if joint.ends.map(|e| (e.part, e.attachment)) != ends.map(|e| (e.part, e.attachment)) {
                joint.active = false;
            }
            joint.ends = ends;
            joint.settings = settings;
            joint.wake(state);
            if changed_parts { self.track_ends(state, slot); }
            else if changed_ends { self.mark(id); }
        } else {
            self.index.insert(id, self.joints.len());
            let joint = Joint { id, ends, settings, active: false, warm: Warm::default(),
                bodies: [None; 2], running_slot: None, pending_bind: false };
            joint.wake(state);
            self.joints.push(joint);
            self.track_ends(state, self.joints.len() - 1);
        }
    }

    fn update_all(&mut self, state: &mut State, engine: &Engine) {
        #[cfg(test)]
        PASSES.with(|passes| passes.set(passes.get() + 1));
        self.fresh = None;
        let mut pending = std::mem::take(&mut self.pending);
        for &(class, kind) in &self.classes {
            if let Some(slots) = state.dom.tracked_slots(class) {
                pending.extend(slots.iter().filter_map(|&slot| Some((state.dom.id_at_slot(slot)?, kind))));
            }
        }
        for (id, kind) in pending.drain(..) { self.update(state, engine, id, kind); }
        self.pending = pending;
    }

    /// Reads again each Rotate, RotateP and RotateV whose Part0 or Part1 is `part` (none unless `R_ENGINE_ROTATE_HINGE` registered them).
    /// It looks at every one of them, a property read each, for each part that enters or leaves the tree alone.
    fn update_rotates(&mut self, state: &mut State, engine: &Engine, part: InstanceId) {
        let mut pending = std::mem::take(&mut self.pending);
        for &(class, kind) in &self.classes {
            if !matches!(kind, Kind::Rotate | Kind::DrivenRotate) { continue; }
            if let Some(slots) = state.dom.tracked_slots(class) {
                let ends = [self.keys.rotate[0], self.keys.rotate[1]];
                let holds = |id: InstanceId| ends.iter().any(|&end| matches!(state.dom.raw_get(id, end), Some(Value::Instance(held)) if *held == part));
                pending.extend(slots.iter().filter_map(|&slot| state.dom.id_at_slot(slot)).filter(|&id| holds(id)).map(|id| (id, kind)));
            }
        }
        for (id, kind) in pending.drain(..) { self.update(state, engine, id, kind); }
        self.pending = pending;
    }

    fn moved_part(&mut self, state: &mut State, part: InstanceId) {
        if self.joints.is_empty() || state.dom.home(part).is_none() { return; }
        let body = state.physics.as_ref().and_then(|scene| scene.bodies.find(part));
        let mut affected = std::mem::take(&mut self.changed_users);
        if let Some(users) = body.and_then(|id| self.body_users.get(id)) { affected.extend_from_slice(users); }
        if let Some(users) = self.part_users.get(&part) { affected.extend_from_slice(users); }
        // Hidden fixed parts share one inertial slot. Only wake users of the
        // authored part or a retained welded member on its actual assembly.
        for end in rows::retained_parts_at_root(state, part) {
            if *end != part && let Some(users) = self.part_users.get(end) { affected.extend_from_slice(users); }
        }
        affected.sort_unstable();
        affected.dedup();
        for id in affected.drain(..) {
            if let Some(&slot) = self.index.get(&id) { self.joints[slot].wake(state); }
        }
        self.changed_users = affected;
    }

    fn moved_attachment(&mut self, state: &mut State, engine: &Engine, attachment: InstanceId) {
        let Some(part) = attachment_part(state, engine, attachment) else { return };
        let Some(users) = self.part_users.get(&part) else { return };
        let nested = !state.dom.at(attachment).children.is_empty();
        let mut affected = std::mem::take(&mut self.changed_users);
        for &owner in users {
            let joint = &self.joints[self.index[&owner]];
            if joint.ends.iter().any(|e| e.part == part && (e.attachment == attachment ||
                nested && state.dom.get(e.attachment).is_some() && state.dom.is_descendant_of(e.attachment, attachment))) {
                affected.push(owner);
            }
        }
        for owner in affected.drain(..) {
            if let Some(kind) = state.dom.get(owner).and_then(|i| self.kinds[i.class as usize]) { self.update(state, engine, owner, kind); }
        }
        self.changed_users = affected;
    }

    fn changed(&mut self, state: &mut State, engine: &Engine, id: InstanceId, name: NameId) {
        self.fresh = None;
        let Some(instance) = state.dom.get(id) else { return };
        let class = instance.class;
        if let Some(kind) = self.kinds[class as usize] {
            self.update(state, engine, id, kind);
            return;
        }
        if self.joints.is_empty() { return; }
        if name == self.keys.anchored && joints::is_anchored(state, id) {
            let body = state.physics.as_ref().and_then(|scene| scene.bodies.find(id));
            let users = body.and_then(|b| self.body_users.get(b)).filter(|u| !u.is_empty()).or_else(|| self.part_users.get(&id));
            for owner in users.into_iter().flatten() {
                if let Some(&slot) = self.index.get(owner) { self.joints[slot].check_active(state, engine); }
            }
        } else if (name == self.keys.cframe || name == self.keys.transform) && engine.reflection.is_a(class, "Attachment") {
            self.moved_attachment(state, engine, id);
        } else if (name == self.keys.cframe || self.keys.part_motion.contains(&name)) && engine.reflection.is_a(class, "BasePart") {
            self.moved_part(state, id);
        }
    }
}

struct Articulations {
    registry: Rc<RefCell<Registry>>,
    engine: std::rc::Weak<Engine>,
    driven: Vec<BodyId>,
}

impl Source for Articulations {
    fn active(&self) -> bool {
        let registry = self.registry.borrow();
        !registry.running.is_empty() || !registry.binding.is_empty()
    }

    fn bodies_changed(&mut self, step: &Step<'_>, changes: &[BodyChange]) { self.registry.borrow_mut().bodies_changed(step, changes); }

    fn endpoints_changed(&mut self, step: &Step<'_>, parts: &[InstanceId]) {
        let mut registry = self.registry.borrow_mut();
        let mut affected = std::mem::take(&mut registry.changed_users);
        for part in parts {
            if let Some(users) = registry.part_users.get(part) { affected.extend_from_slice(users); }
        }
        for id in affected.drain(..) { registry.mark(id); }
        registry.changed_users = affected;
        registry.bind(step);
    }

    fn connections(&mut self, step: &Step<'_>, out: &mut Vec<Connection>) {
        self.driven.clear();
        self.registry.borrow_mut().connections(step, out);
    }

    fn driven_bodies(&self) -> &[BodyId] { &self.driven }

    fn emit(&mut self, step: &Step<'_>, rows: &mut Vec<Row>) {
        let base = rows.len();
        let mut registry = self.registry.borrow_mut();
        registry.bind(step);
        let Registry { running, joints, emitted, lengths, .. } = &mut *registry;
        emitted.clear();
        for &slot in running.iter() {
            let joint = &mut joints[slot];
            joint.emit(step, rows, base, lengths, &mut self.driven);
            if joint.warm.count > 0 { emitted.push(slot); }
        }
    }

    fn end_frame(&mut self, state: &mut State) {
        // The winch's output is an ordinary property. The frame has borrowed the physics scene
        // out of State here, so the published lengths notify listeners without editing the solve.
        let mut registry = self.registry.borrow_mut();
        if registry.lengths.is_empty() { return; }
        let Some(engine) = self.engine.upgrade() else { return };
        let name = registry.keys.length;
        let hooks = engine.hooks.borrow();
        for (id, length) in registry.lengths.drain(..) {
            if state.dom.get(id).is_some() {
                crate::instance::raw_set(state, &engine.reflection, &hooks, id, name, Value::Number(f64::from(length)));
            }
        }
    }

    fn solved(&mut self, rows: &[Row]) {
        if rows.is_empty() { return; }
        let mut registry = self.registry.borrow_mut();
        let Registry { joints, emitted, .. } = &mut *registry;
        for slot in emitted.drain(..) {
            let joint = &mut joints[slot];
            joint.warm.solved(rows);
        }
    }
}

pub(super) fn install(engine: &Rc<Engine>, keys: Rc<Keys>) {
    let reflection = &engine.reflection;
    let mut classes: Vec<_> = CLASSES.iter().filter_map(|&(name, kind)| Some((reflection.class_id(name)?, kind))).collect();
    if let Some(base) = reflection.class_id("PlaneConstraint") {
        for class in &reflection.classes {
            if class.id != base && class.is_a(base) { classes.push((class.id, Kind::Distance(DistanceKind::Plane))); }
        }
    }
    if let Some(class) = reflection.class_id("AnimationConstraint") { classes.push((class, Kind::Animation)); }
    if rotate_hinge() {
        classes.extend([("Rotate", Kind::Rotate), ("RotateP", Kind::DrivenRotate), ("RotateV", Kind::DrivenRotate)].iter()
            .filter_map(|&(name, kind)| Some((reflection.class_id(name)?, kind))));
    }
    let mut kinds = vec![None; reflection.classes.len()];
    let mut state = engine.state.borrow_mut();
    for &(class, kind) in &classes {
        kinds[class as usize] = Some(kind);
        state.dom.count_of_class(class);
    }
    let properties = keys.properties();
    let registry = Rc::new(RefCell::new(Registry { keys, kinds, classes, joints: Vec::new(), index: FxHashMap::default(),
        pending: Vec::new(), part_users: FxHashMap::default(), body_users: Vec::new(), awake: Vec::new(), binding: Vec::new(),
        changed_users: Vec::new(), running: Vec::new(), emitted: Vec::new(), lengths: Vec::new(),
        unsimulated: FxHashSet::default(), fresh: None }));
    registry.borrow_mut().update_all(&mut state, engine);
    drop(state);
    if let Some(active) = reflection.name_id("Active") {
        let mut behaviors = engine.behaviors.borrow_mut();
        for &(class, kind) in &registry.borrow().classes {
            // (an AnimationConstraint keeps world/joints.rs's Active)
            if kind == Kind::Animation { continue; }
            let registry = registry.clone();
            behaviors.add_getter(class, active, crate::services::getter(move |_, engine, id| {
                let mut state = engine.state.borrow_mut();
                let mut registry = registry.borrow_mut();
                let active = registry.index.get(&id).copied().is_some_and(|i| registry.joints[i].check_active(&mut state, engine));
                Ok(mlua::Value::Boolean(active))
            }));
        }
    }
    rows::register(engine, Articulations { registry: registry.clone(), engine: Rc::downgrade(engine), driven: Vec::new() });
    let mut hooks = engine.hooks.borrow_mut();
    let weak = Rc::downgrade(engine);
    let edits = registry.clone();
    let watched = properties.clone();
    // Edits are queued only with the physics scene present.
    hooks.add_non_motion_hook(&properties, Box::new(move |state, id, name| {
        if state.physics.is_some() && watched.binary_search(&name).is_ok() && let Some(engine) = weak.upgrade() {
            edits.borrow_mut().changed(state, &engine, id, name);
        }
    }));
    let weak = Rc::downgrade(engine);
    let tree = registry.clone();
    hooks.hierarchy_changed.push(Box::new(move |state, id, old_parent, new_parent| {
        if state.physics.is_none() { return; }
        let (Some(engine), Some(obj)) = (weak.upgrade(), state.dom.get(id)) else { return };
        let mut registry = tree.borrow_mut();
        if obj.children.is_empty() {
            if let Some(kind) = registry.kinds[obj.class as usize] {
                registry.update(state, &engine, id, kind);
                return;
            }
            // (a Rotate's ends are parts, not attachments: a part that enters or leaves alone can start or end one)
            if engine.reflection.is_a(obj.class, "BasePart") {
                registry.update_rotates(state, &engine, id);
                return;
            }
            if !engine.reflection.is_a(obj.class, "Attachment") { return; }
        }
        if registry.destroyed_inside(state, id, old_parent, new_parent) { return; }
        registry.update_all(state, &engine);
        registry.note_pass(state, id, new_parent);
    }));
    hooks.instance_freed.push(Box::new(move |state, id| {
        let mut registry = registry.borrow_mut();
        registry.remove(state, id);
        registry.unsimulated.remove(&id);
    }));
}

// (tests: how many passes over every constraint this thread made, Registry::update_all)
#[cfg(test)]
thread_local! {
    pub(super) static PASSES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Whether the moves inside a script's Destroy reuse the constraint pass its root's detach made (`Registry::destroyed_inside`;
/// `R_ENGINE_DESTROY_CONSTRAINT_PASS`, on unless `0`). Off, each move that carries instances makes a pass of its own, as before.
fn destroy_reuses_pass() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    crate::env_track::cached(crate::env_track::Key::R_ENGINE_DESTROY_CONSTRAINT_PASS, &ON, |value| value != Some("0"))
}

/// Whether a run lists the constraints it leaves unsimulated as unemulated (`Registry::report_unsimulated`;
/// `R_ENGINE_LEGACY_UNSIMULATED_REPORT`, on unless `0`).
fn legacy_unsimulated_report() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    crate::env_track::cached(crate::env_track::Key::R_ENGINE_LEGACY_UNSIMULATED_REPORT, &ON, |value| value != Some("0"))
}

/// Whether a Rotate holds its parts as a free hinge (`Kind::Rotate`; `R_ENGINE_ROTATE_HINGE`, on unless `0`). Off, a Rotate holds
/// nothing, as before.
pub(super) fn rotate_hinge() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    crate::env_track::cached(crate::env_track::Key::R_ENGINE_ROTATE_HINGE, &ON, |value| value != Some("0"))
}

