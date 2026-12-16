use super::{Inputs, Pair, Rows, geometry::JOINT_COMPLIANCE};

#[derive(Clone, Copy, PartialEq)]
struct Winch {
    target: f32,
    speed: f32,
    force: f32,
    response: f32,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Rope {
    pub length: f32,
    restitution: f32,
    winch: Option<Winch>,
}

impl Rope {
    pub fn read(input: &Inputs<'_>) -> Self {
        let keys = input.keys;
        let winch = (input.state.dom.boolean(input.id, keys.winch_enabled) == Some(true)).then(|| Winch {
            target: input.number(keys.winch_target).max(0.0), speed: input.number(keys.winch_speed).max(0.0),
            force: input.number(keys.winch_force).max(0.0), response: input.number(keys.winch_response).clamp(5.0, 200.0),
        });
        Self { length: input.number(keys.length).max(0.0), restitution: input.number(keys.hinge_stops.bounce).clamp(0.0, 1.0), winch }
    }

    pub fn emit(&mut self, pair: &Pair, rows: &mut Rows<'_>) {
        if let Some(winch) = self.winch {
            self.wind(pair, rows, winch);
            return;
        }
        // https://create.roblox.com/docs/physics/constraints/rope
        // Only tension along the two attachment points. A negative impulse
        // opposes separation, leaving closing motion and free spin alone.
        let gap = pair.gap();
        let distance = gap.length();
        if distance < self.length || !distance.is_finite() || distance == 0.0 { return; }
        let mut row = pair.distance_row(gap / distance);
        row.max_impulse = 0.0;
        row.target = -self.restitution * pair.velocity(&row).max(0.0);
        row.compliance = JOINT_COMPLIANCE;
        // Studio 0.747, machines/pendulum-bricks frames 11–24: after
        // subtracting the bob's velocity step, its radial pose correction
        // recovered 0.69929–0.69936 of the excess beyond 0.05 stud.
        // Studio 0.750: a 4-stud rope initially 5 studs apart recovered
        // to 4.33566 and then 4.13590, with negligible vertical speed.
        let excess = (distance - self.length - 0.05).max(0.0);
        row.position_target = Some(-(0.7 / 1.001) * excess / pair.dt);
        rows.push(row);
    }

    fn wind(&mut self, pair: &Pair, rows: &mut Rows<'_>, winch: Winch) {
        // Studio 0.750: changing the goal alone does not pull a slack rope. The property Length
        // changes even at zero force. A 5-stud line, gravity 10 and a unit mass fall at 10 with
        // WinchForce=0, at 9 with 1. An unlimited line pays out at 2 studs/s toward a 7-stud goal.
        let gap = pair.gap();
        let distance = gap.length();
        let previous = self.length;
        if !distance.is_finite() || !previous.is_finite() || !winch.target.is_finite() { return; }
        let travel = winch.speed * pair.dt;
        let change = (winch.target - previous).clamp(-travel, travel);
        // Studio 0.751, gravity zero: a taut, motionless cable stays at 5 when its goal
        // becomes 12. One paying out behind a load at 1 stud/s grows at 1, even with
        // speed 2. A cable that is already slack can still wind and unwind unloaded.
        self.length = previous + if change > 0.0 && distance >= previous { change.min(distance - previous) } else { change };
        if winch.force == 0.0 || distance < previous.min(self.length) || distance == 0.0 || !winch.response.is_finite() { return; }
        let mut row = pair.distance_row(gap / distance);
        let h = pair.dt / pair.ticks as f32;
        let mut speed = pair.velocity(&row);
        let mut remaining = winch.target - distance;
        for _ in 0..pair.ticks {
            let acceleration = winch.response * (0.25 * winch.response * remaining - speed);
            speed = (speed + h * acceleration).clamp(-winch.speed, winch.speed);
            remaining -= h * speed;
        }
        row.target = speed;
        row.min_impulse = -winch.force * pair.dt;
        row.max_impulse = 0.0;
        rows.push(row);
    }
}
