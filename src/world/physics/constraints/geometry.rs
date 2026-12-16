use glam::{Mat3, Quat, Vec3};
use super::super::{collide::Pose, rows::{BodyId, Jacobian, Row, Step}};
use super::{Coordinate, Limits};

const FREE: [f32; 2] = [f32::NEG_INFINITY, f32::INFINITY];
// Studio 0.747: before contact, both garage rollers retained -0.0000326633
// studs/s under 3.27 studs/s of gravity per step. The centered prismatic
// pusher retained -0.00003266 to -0.00003290. The blocked universal X spin
// in joint-axes fell by a factor of about 1e-5 on each subsequent step.
pub(super) const JOINT_COMPLIANCE: f32 = 1.0e-5;

#[derive(Default)]
pub(super) struct Warm {
    pub start: usize,
    pub count: usize,
    pub impulses: [f32; 5],
}

impl Warm {
    pub fn begin(&mut self, start: usize) {
        self.start = start;
        self.count = 0;
    }

    /// The constraint's ends or bodies changed: its rows start cold.
    pub fn restart(&mut self) { *self = Self::default(); }

    pub fn solved(&mut self, rows: &[Row]) {
        let rows = &rows[self.start..];
        for (impulse, row) in self.impulses.iter_mut().zip(&rows[..self.count]) { *impulse = row.impulse; }
    }

}

pub(super) struct Rows<'a> {
    pub output: &'a mut Vec<Row>,
    pub warm: &'a mut Warm,
}

impl Rows<'_> {
    pub fn push(&mut self, row: Row) { self.output.push(row); }

    fn lock(&mut self, mut row: Row, correction: f32) {
        row.compliance = JOINT_COMPLIANCE;
        row.position_target = Some(correction);
        self.structural(row);
    }

    fn structural(&mut self, mut row: Row) {
        row.impulse = self.warm.impulses[self.warm.count];
        self.warm.count += 1;
        self.push(row);
    }

}

pub(super) struct Pair {
    pub frames: [Pose; 2],
    bodies: [BodyId; 2],
    centres: [Vec3; 2],
    velocities: [(Vec3, Vec3); 2],
    prescribed: Option<usize>,
    pub dt: f32,
    pub ticks: usize,
    pose_fraction: f32,
}

impl Pair {
    pub fn new(step: &Step<'_>, bodies: [BodyId; 2], parts: [crate::InstanceId; 2], local: [Pose; 2]) -> Option<Self> {
        if bodies[0] == bodies[1] { return None; }
        let cadence = bodies.into_iter().filter(|&id| step.awake(id)).map(|id| step.cadence(id))
            .min_by(|a, b| a.dt.total_cmp(&b.dt))?;
        if !cadence.first_slice { return None; }
        let ticks = (240.0 * cadence.dt).round().max(1.0) as usize;
        let poses = [step.part_pose(parts[0])?, step.part_pose(parts[1])?];
        let frames = [poses[0].compose(local[0]), poses[1].compose(local[1])];
        let mut centres = bodies.map(|id| step.centre(id));
        let mut velocities = bodies.map(|id| step.velocities(id));
        let mut prescribed = None;
        for side in 0..2 {
            if step.inverse_mass(bodies[side]) == 0.0 && let Some(motion) = step.fixed_endpoint_motion(parts[side], poses[side].pos) {
                centres[side] = poses[side].pos;
                velocities[side] = motion;
                if motion != (Vec3::ZERO, Vec3::ZERO) { prescribed = Some(side); }
            }
        }
        Some(Self { frames, bodies, centres, velocities, prescribed,
            dt: cadence.dt, ticks, pose_fraction: 1.0 - (1.0_f32 / 9.0).powi(ticks as i32) })
    }

    pub fn apply_fixed_motion(&self, rows: &mut [Row]) {
        // Studio 0.747 hidden-attachment-ends: two distinct fixed supports
        // transmit their own written velocity, even with all geometry disabled.
        // The shared fixed slot has zero solver velocity. Move this endpoint's
        // term to the physical right-hand side. Its pose correction stays still.
        if let Some(side) = self.prescribed {
            let (linear, spin) = self.velocities[side];
            for row in rows {
                let j = row.jacobian[side];
                row.target -= j.linear.dot(linear) + j.angular.dot(spin);
            }
        }
    }

    pub fn gap(&self) -> Vec3 { self.frames[1].pos - self.frames[0].pos }

    pub fn relative_spin(&self) -> Vec3 { self.velocities[1].1 - self.velocities[0].1 }

    pub fn velocity(&self, row: &Row) -> f32 {
        let [(v0, w0), (v1, w1)] = self.velocities;
        let [a, b] = row.jacobian;
        a.linear.dot(v0) + a.angular.dot(w0) + b.linear.dot(v1) + b.angular.dot(w1)
    }

    pub fn angular(&self, axis: Vec3) -> Row {
        let mut row = Row::single(self.bodies[0], Jacobian { linear: Vec3::ZERO, angular: -axis }, 0.0, FREE);
        row.bodies[1] = self.bodies[1];
        row.jacobian[1].angular = axis;
        row
    }

    pub fn rail_row(&self, axis: Vec3) -> Row {
        // d((p1-p0)·axis0)/dt includes the rotation of the reference rail.
        // Evaluating both point velocities at p1 supplies that angular Jacobian.
        let p = self.frames[1].pos;
        Row::point(self.bodies, self.centres.map(|c| p - c), axis, 0.0, FREE)
    }

    pub fn distance_row(&self, axis: Vec3) -> Row {
        let offsets = [self.frames[0].pos - self.centres[0], self.frames[1].pos - self.centres[1]];
        Row::point(self.bodies, offsets, axis, 0.0, FREE)
    }

    pub fn pin(&self, rows: &mut Rows<'_>) {
        let offsets = [self.frames[0].pos - self.centres[0], self.frames[1].pos - self.centres[1]];
        let error = self.gap();
        let target = if offsets == [Vec3::ZERO; 2] {
            // Studio 0.747: 54 centred hinge, socket and universal reads at one- and
            // two-stud gaps fit this relative travel within 1.23e-7 stud. With both
            // pivots at the centres of mass the three translation rows decouple.
            let distance = error.length();
            let speed = if distance > 0.0 && distance.is_finite() {
                let mut travelled = 0.0;
                for _ in 0..self.ticks {
                    let gap = distance - travelled;
                    let scaled = 0.01 * gap;
                    travelled += gap.min(0.3) / (1.001 * (1.0 + scaled * scaled).sqrt());
                }
                -error * ((travelled / distance) * (1.0 + JOINT_COMPLIANCE) / self.dt)
            } else { Vec3::ZERO };
            speed.to_array()
        } else {
            error.to_array().map(|gap| self.correction(gap, false))
        };
        for (row, speed) in Row::pivot(self.bodies, offsets).into_iter().zip(target) {
            rows.lock(row, speed);
        }
    }

    pub fn rail(&self, rows: &mut Rows<'_>) {
        let reference = self.frames[0].rot;
        for axis in [reference.y_axis, reference.z_axis] {
            rows.lock(self.rail_row(axis), self.correction(self.gap().dot(axis), false));
        }
    }

    pub fn correction(&self, error: f32, angular: bool) -> f32 {
        // Studio 0.747, driven-joints frame 145: a 1-stud rail offset left
        // 0.000153 stud after four ticks, with zero Y velocity. The 15-degree
        // reorientation advanced 11.96 degrees. Bound the angular pose step.
        let distance = -error * self.pose_fraction;
        if angular { self.angular_correction(distance) } else { distance / self.dt }
    }

    pub fn angular_correction(&self, distance: f32) -> f32 {
        let limit = 3.0_f32.to_radians() * self.ticks as f32;
        distance.clamp(-limit, limit) / self.dt
    }

    pub fn lock_angular(&self, axis: Vec3, error: f32, rows: &mut Rows<'_>) {
        rows.lock(self.angular(axis), self.correction(error, true));
    }

    pub fn lock_universal_angle(&self, axis: Vec3, error: f32, rows: &mut Rows<'_>) {
        // Studio 0.747: in 18 equal-free centred universal captures, four fine
        // ticks rotated each end 5.99400579 degrees. The reported spin stayed zero.
        let target = if self.frames[0].pos == self.centres[0] && self.frames[1].pos == self.centres[1] {
            let limit = (3.0_f32 / 1.001).to_radians() * self.ticks as f32;
            let turn = (-error * self.pose_fraction).clamp(-limit, limit);
            turn * (1.0 + JOINT_COMPLIANCE) / self.dt
        } else { self.correction(error, true) };
        rows.lock(self.angular(axis), target);
    }

    pub fn align_axis(&self, reference: Mat3, rows: &mut Rows<'_>) {
        let moving = self.frames[1].rot.x_axis;
        let (axis, angle) = cross_axis(reference.x_axis, moving, 1e-6, || reference.y_axis);
        let turn = axis * angle;
        for normal in [reference.y_axis, reference.z_axis] {
            self.lock_angular(normal, turn.dot(normal), rows);
        }
    }

    pub fn lock_rotation(&self, rows: &mut Rows<'_>) {
        let reference = self.frames[0].rot;
        let mut delta = Quat::from_mat3(&(self.frames[1].rot * reference.transpose())).normalize();
        if delta.w < 0.0 { delta = -delta; }
        // Studio 0.747 skew-joint-recovery: axial and oblique 120° errors
        // both turned 20.88746° at r1, then 11.98254° on four fine steps.
        // The 8° control retained 0.181724° at the first callback and
        // 0.054645° after the next coarse step. Physical spin stayed zero.
        let (axis, angle) = delta.to_axis_angle();
        let cap = 3.0_f32.to_radians() * self.ticks as f32;
        let travel = if angle > cap { cap.sin() } else { 0.7 * angle.sin() };
        let speed = -axis * (travel * (1.0 + JOINT_COMPLIANCE) / (1.001 * self.dt));
        for normal in [reference.x_axis, reference.y_axis, reference.z_axis] {
            rows.lock(self.angular(normal), speed.dot(normal));
        }
    }

    pub fn cone(&self, maximum: f32, restitution: f32, rows: &mut Rows<'_>) {
        // Studio 0.747, joint-axes: for both the socket and the universal joint
        // a 30-degree cone settled at 31 degrees; restitution .75 returned .750.
        if maximum >= std::f32::consts::PI { return; }
        let a = self.frames[0].rot;
        let b = self.frames[1].rot;
        let (axis, angle) = cross_axis(a.x_axis, b.x_axis, 1e-6, || {
            a.y_axis
        });
        if maximum == 0.0 {
            for normal in [a.y_axis, a.z_axis] {
                let mut row = self.angular(normal);
                row.position_target = Some(self.correction((axis * angle).dot(normal), true));
                rows.push(row);
            }
            return;
        }
        if angle >= maximum {
            let at = Coordinate { row: self.angular(axis), value: angle, angular: true };
            Limits::stop(&at, self, angle - maximum, 1.0, restitution, rows);
        }
    }
}

pub(super) fn cross_axis(a: Vec3, b: Vec3, min_sine: f32, fallback: impl FnOnce() -> Vec3) -> (Vec3, f32) {
    let cross = a.cross(b);
    let sine = cross.length();
    let axis = if sine > min_sine { cross / sine } else { fallback() };
    (axis, sine.atan2(a.dot(b)))
}

// In both 0.747 driven-joints takes, projection of Y1 into A0's YZ plane
// tracked CurrentAngle within 0.00002 degrees even while the joint was disabled.
pub(super) fn angle(reference: Mat3, other: Mat3) -> f32 {
    other.y_axis.dot(reference.z_axis).atan2(other.y_axis.dot(reference.y_axis))
}

pub(super) fn position(frames: [Pose; 2]) -> f32 {
    (frames[1].pos - frames[0].pos).dot(frames[0].rot.x_axis)
}
