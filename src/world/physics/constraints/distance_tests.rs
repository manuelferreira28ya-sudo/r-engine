use crate::{Engine, Options, RunContext, lua, scheduler, world::tests::run};

fn scene() -> (mlua::Lua, std::rc::Rc<Engine>) {
    let opts = Options { physics: true, mode: "play".into(),
        run_context: RunContext::Server, ..Options::default() };
    let engine = Engine::new(opts).unwrap();
    let vm = mlua::Lua::new();
    lua::start(&vm, &engine).unwrap();
    super::super::set_test_clock(&engine, Some(1), None);
    (vm, engine)
}

fn frame(vm: &mlua::Lua, engine: &std::rc::Rc<Engine>) {
    scheduler::step(vm, engine, Some(1.0 / 60.0)).unwrap();
}

/// Issue 102: keep the diagnostic for an active, unimplemented non-kinematic joint,
/// without flagging simulated springs or disabled, detached and out-of-world joints.
#[test]
fn a_run_lists_the_constraints_it_does_not_simulate() {
    let listed = || {
        let (vm, engine) = scene();
        run(&vm, &engine, r#"
            local function made(kind, x, enabled, parent)
                local p, a = Instance.new("Part"), Instance.new("Part")
                p.Size, p.Position, p.CanCollide = Vector3.one, Vector3.new(x, 100, 2), false
                a.Size, a.Position, a.Anchored, a.CanCollide = Vector3.one, Vector3.new(x, 100, 0), true, false
                local j = Instance.new(kind)
                j.Attachment0, j.Attachment1 = Instance.new("Attachment", a), Instance.new("Attachment", p)
                if kind == "AnimationConstraint" then j.IsKinematic = false end
                j.Enabled = enabled
                j.Parent = p
                a.Parent, p.Parent = parent or workspace, parent or workspace
                return j
            end
            for i, kind in { "SpringConstraint", "SpringConstraint", "RodConstraint", "RopeConstraint", "TorsionSpringConstraint", "PlaneConstraint" } do
                made(kind, 3 * i, true)
            end
            made("AnimationConstraint", 22, true)
            made("AnimationConstraint", 25, false)
            made("AnimationConstraint", 27, true, game:GetService("ReplicatedStorage"))
            made("AnimationConstraint", 29, true, Instance.new("WorldModel", workspace))
            made("SpringConstraint", 30, false)
            made("SpringConstraint", 33, true, game:GetService("ReplicatedStorage"))
            made("SpringConstraint", 36, true, Instance.new("WorldModel", workspace))
            shared.spring = workspace:FindFirstChildWhichIsA("SpringConstraint", true)
        "#);
        frame(&vm, &engine);
        run(&vm, &engine, "shared.spring.Stiffness = 50");
        frame(&vm, &engine);
        let used = engine.state.borrow().output.unemulated();
        used.into_iter().map(|used| (used.member, used.count)).collect::<Vec<_>>()
    };
    assert_eq!(listed(), [("Constraint.Active (an AnimationConstraint, which the physics does not simulate)".to_string(), 1)]);
}

#[test]
fn rope_corrects_overstretch_without_launching_the_load() {
    let (vm, engine) = scene();
    run(&vm, &engine, r#"
        local a, b = Instance.new("Part"), Instance.new("Part")
        a.Anchored, a.Position, b.Position = true, Vector3.new(0, 60, 0), Vector3.new(0, 55, 0)
        a.Parent, b.Parent = workspace, workspace
        local r = Instance.new("RopeConstraint")
        r.Length, r.Attachment0, r.Attachment1, r.Parent = 4, Instance.new("Attachment", b), Instance.new("Attachment", a), a
        function shared.measure(expected)
            assert(math.abs(r.CurrentDistance - expected) < 0.0001, r.CurrentDistance)
            assert(math.abs(b.AssemblyLinearVelocity.Y) < 0.001)
        end
    "#);
    // Studio 0.750, first two 240 Hz updates with 196.2 studs/s² gravity.
    for expected in [4.33566, 4.13590] {
        scheduler::step(&vm, &engine, Some(1.0 / 240.0)).unwrap();
        run(&vm, &engine, &format!("shared.measure({expected})"));
    }
    assert!(engine.state.borrow().output.unemulated().is_empty());
}

fn check(source: &str) {
    let setup = r#"
        workspace.Gravity = 0
        local RS = game:GetService("RunService")
        local function waitSteps(n)
            for _ = 1, n do RS.PostSimulation:Wait() end
        end
        local function near(v, goal, tolerance)
            assert(math.abs(v-goal) <= tolerance, tostring(v) .. " expected " .. tostring(goal))
        end
        local function pair(kind, offset, opts)
            local a, b = Instance.new("Part"), Instance.new("Part")
            for _, p in {a, b} do
                p.Size = Vector3.one
                p.CustomPhysicalProperties = PhysicalProperties.new(1,0,0)
                p.CanCollide = false
                p.Parent = workspace
            end
            a.Anchored, a.Position = true, Vector3.new(0,200,0)
            b.Position = a.Position + offset
            local u, v = Instance.new("Attachment", a), Instance.new("Attachment", b)
            local c = Instance.new(kind .. "Constraint")
            c.Attachment0, c.Attachment1 = u, v
            for k, x in opts or {} do c[k] = x end
            c.Parent = workspace
            return c, b, u, v, a
        end
    "#;
    crate::world::tests::check_with(Options { physics: true, mode: "play".into(), run_context: RunContext::Server, ..Options::default() }, &format!("{setup}\n{source}"), 4.0);
}

#[test]
fn distance_and_angle_reads_are_live_even_when_disabled() {
    check(r#"
        for kind, prop in {Rod = "CurrentDistance", Spring = "CurrentLength", Rope = "CurrentDistance", TorsionSpring = "CurrentAngle"} do
            local c,b,u,v,a = pair(kind, Vector3.new(3,4,0))
            v.CFrame = CFrame.Angles(0,0,math.rad(35))
            local value = if kind == "TorsionSpring" then 35 else 5
            near(c[prop], value, .0001)
            c.Enabled = false
            near(c[prop], value, .0001)
            b.Parent = nil
            near(c[prop], 0, .0001)
            b.Parent = workspace
            near(c[prop], value, .0001)
            c.Parent = nil
            assert(c[prop] == 0)
            c.Parent = workspace
            local alt = Instance.new("Attachment", a)
            alt.CFrame = CFrame.new(1,2,2) * CFrame.Angles(math.rad(60),0,0)
            c.Attachment1 = alt
            near(c[prop], if kind == "TorsionSpring" then 60 else 3, .0001)
            c.Enabled = true
            waitSteps(1)
            assert(not c.Active)
            c.Attachment1 = nil
            assert(c[prop] == 0)
            local ok, err = pcall(c.GetDebugAppliedForce, c, 0)
            assert(not ok and string.find(err, "Querying applied forces is not currently supported.", 1, true))
        end
        local t = Instance.new("TorsionSpringConstraint")
        t.MaxAngle, t.Restitution, t.Coils, t.Damping = 0, 3, 10, -5
        near(t.MaxAngle, 0.1, 1e-6)
        assert(t.Restitution == 1 and t.Coils == 8 and t.Damping == 0)
        local s = Instance.new("SpringConstraint")
        s.FreeLength, s.MinLength, s.MaxLength, s.Stiffness, s.MaxForce = 0, 7, 4, -12, -1
        near(s.FreeLength, 0.1, 1e-6)
        assert(s.MinLength == 7 and s.MaxLength == 4 and s.Stiffness == 0 and s.MaxForce == 0)
        local r = Instance.new("RodConstraint")
        r.Length, r.LimitAngle0, r.LimitAngle1 = -10, -1, 500
        near(r.Length, 0.2, 1e-6)
        assert(r.LimitAngle0 == 0 and r.LimitAngle1 == 180)
    "#);
}

#[test]
fn rod_recovers_from_either_side_and_honours_cones_and_live_edits() {
    check(r#"
        local r,b,u,v = pair("Rod", Vector3.new(6,0,0), {Length=5})
        local s,p = pair("Rod", Vector3.new(4,0,0), {Length=5})
        local cone,w,start,finish = pair("Rod", Vector3.new(5,0,0), {Length=5, LimitsEnabled=true, LimitAngle0=30, LimitAngle1=180})
        start.Axis = Vector3.yAxis
        waitSteps(25)
        assert(r.Active and s.Active and cone.Active)
        near(r.CurrentDistance, 5, 0.001)
        near(s.CurrentDistance, 5, 0.001)
        near(b.AssemblyLinearVelocity.Magnitude, 0, 0.001)
        near(p.AssemblyLinearVelocity.Magnitude, 0, 0.001)
        r.Length = 3
        s.Enabled = false
        p.AssemblyLinearVelocity = Vector3.xAxis * 6
        waitSteps(50)
        near(r.CurrentDistance, 3, 0.001)
        assert(not s.Active and s.CurrentDistance > 8)
        local dir = (finish.WorldPosition - start.WorldPosition).Unit
        near(cone.CurrentDistance, 5, 0.01)
        assert(dir:Dot(start.WorldAxis) > 0.83)
        r.Attachment0 = nil
        assert(not r.Active and r.CurrentDistance == 0)
    "#);
}

#[test]
fn plane_tracks_the_first_attachment_normal_and_leaves_tangential_motion_free() {
    check(r#"
        local plane,b,u,v = pair("Plane", Vector3.new(2,0,0))
        b.AssemblyLinearVelocity = Vector3.new(8,3,2)
        waitSteps(12)
        assert(plane.Active)
        near((v.WorldPosition - u.WorldPosition):Dot(u.WorldAxis), 0, 0.001)
        near(b.AssemblyLinearVelocity.X, 0, 0.001)
        near(b.AssemblyLinearVelocity.Y, 3, 0.001)
        near(b.AssemblyLinearVelocity.Z, 2, 0.001)
        u.Axis = Vector3.yAxis
        waitSteps(18)
        near((v.WorldPosition - u.WorldPosition):Dot(u.WorldAxis), 0, 0.001)
        near(b.AssemblyLinearVelocity.Y, 0, 0.001)
        near(b.AssemblyLinearVelocity.Z, 2, 0.001)
        plane:Destroy()
        b.AssemblyLinearVelocity = Vector3.yAxis * 5
        waitSteps(6)
        assert(b.AssemblyLinearVelocity.Y > 4.99)
    "#);
}

#[test]
fn linear_springs_bound_impulses_damp_motion_and_respect_both_stops() {
    check(r#"
        local s,b = pair("Spring", Vector3.xAxis*6, {FreeLength=5, Stiffness=80, Damping=10})
        local capped,p = pair("Spring", Vector3.xAxis*6, {FreeLength=5, Stiffness=100, MaxForce=1})
        local low = pair("Spring", Vector3.xAxis, {MinLength=2, MaxLength=5, LimitsEnabled=true})
        local high = pair("Spring", Vector3.xAxis*6, {MinLength=2, MaxLength=5, LimitsEnabled=true})
        local expanding,e = pair("Spring", Vector3.xAxis*4, {FreeLength=5, Stiffness=10})
        local damping,d = pair("Spring", Vector3.xAxis*4, {Damping=5})
        d.AssemblyLinearVelocity = Vector3.xAxis*10
        waitSteps(12)
        assert(s.Active and capped.Active and low.Active and high.Active)
        assert(b.AssemblyLinearVelocity.X < -0.5 and e.AssemblyLinearVelocity.X > 1)
        near(p.AssemblyLinearVelocity.X, -0.2, 0.025)
        near(low.CurrentLength, 1.95, 0.001)
        near(high.CurrentLength, 5.05, 0.001)
        near(d.AssemblyLinearVelocity.X, 3.6, 0.25)
        waitSteps(72)
        near(s.CurrentLength, 5, 0.01)
        s.FreeLength = 6
        waitSteps(60)
        near(s.CurrentLength, 6, 0.03)
        s.Stiffness, s.Damping, s.FreeLength = 1e7, 1e4, 5
        waitSteps(25)
        near(s.CurrentLength, 5, 0.02)
    "#);
}

#[test]
fn torsional_springs_align_secondary_axes_and_respect_torque_and_stops() {
    check(r#"
        local function twist(rot, props)
            local s,b,u,v = pair("TorsionSpring", Vector3.xAxis*3, props)
            v.CFrame = rot
            return s,b
        end
        local a,p = twist(CFrame.Angles(math.rad(60),0,0), {Stiffness=1,Damping=0})
        local b,q = twist(CFrame.Angles(math.rad(-30),0,0), {Stiffness=1,Damping=0})
        local c,r = twist(CFrame.Angles(0,math.rad(50),0), {Stiffness=100})
        local d,t = twist(CFrame.Angles(math.rad(90),0,0), {Stiffness=100,MaxTorque=1,Damping=0})
        local stop = twist(CFrame.Angles(math.rad(60),0,0), {Stiffness=0, Damping=0, LimitsEnabled=true, MaxAngle=20})
        near(a.CurrentAngle, 60, .001)
        near(b.CurrentAngle, 30, .001)
        near(c.CurrentAngle, 0, .001)
        waitSteps(10)
        assert(a.Active and b.Active and c.Active and stop.Active)
        assert(p.AssemblyAngularVelocity.X < -0.5 and q.AssemblyAngularVelocity.X > 0.25)
        near(t.AssemblyAngularVelocity.X, -1, 0.06)
        near(r.AssemblyAngularVelocity.Magnitude, 0, .001)
        waitSteps(25)
        near(stop.CurrentAngle, 21, .03)
        near((q.Position - Vector3.new(0,200,0)).Magnitude, 3, .001)
    "#);
}

// Studio 0.751.0.7511587, server Play, unit cubes with density one. The suspension checks bound
// energy and long-run stability. Exact trajectories vary with the mechanism's step rate.
#[test]
fn moving_cables_and_long_rods_finish_even_without_load_velocity() {
    check(r#"
        local short = pair("Rod", Vector3.xAxis*100, {Length=5})
        local long = pair("Rod", Vector3.xAxis*5, {Length=100})
        local opposite,b = pair("Rod", -Vector3.xAxis*5, {Length=5, LimitsEnabled=true, LimitAngle0=30})
        local function cable(length, goal)
            return pair("Rope", Vector3.xAxis*5, {Length=length, WinchEnabled=true, WinchTarget=goal, WinchSpeed=2, WinchForce=10000})
        end
        local take = cable(7,3)
        local give = cable(5,12)
        local loose = cable(8,12)
        local moving,p = cable(5,12)
        p.AssemblyLinearVelocity = Vector3.xAxis
        waitSteps(60)
        near(short.CurrentDistance, 28.072, 1.4)
        near(long.CurrentDistance, 76.928, 1.4)
        near(take.Length, 5, 0.06)
        near(give.Length, 5, 0.001)
        near(loose.Length, 10, 0.06)
        near(moving.Length, 6, 0.06)
        waitSteps(36)
        near(short.CurrentDistance, 5, 0.01)
        near(long.CurrentDistance, 100, 0.01)
        assert(take.CurrentDistance < 4 and loose.Length > 10.8)
        near(opposite.CurrentDistance, 5, 0.001)
        near(b.Position.X, -5, 0.001)
        give.WinchTarget = 2
        waitSteps(30)
        assert(give.Length < 4.1 and give.CurrentDistance < 4.1)
    "#);
}

#[test]
fn coupled_suspension_dissipates_energy_instead_of_launching_the_load() {
    check(r#"
        local function suspension(count, stiffness, damping)
            local spring,b,u,v,a = pair("Spring",-Vector3.yAxis*6,{FreeLength=5, Stiffness=stiffness, Damping=damping})
            local sockets = {Vector3.new(.1,0,.1),Vector3.new(.1,0,-.1),Vector3.new(-.1,0,.1),Vector3.new(-.1,0,-.1)}
            for i = 1,count do
                local c = if i == 1 then spring else spring:Clone()
                if i ~= 1 then
                    c.Attachment0 = Instance.new("Attachment",a)
                    c.Attachment1 = Instance.new("Attachment",b)
                end
                local offset=sockets[(i-1)%4+1]
                c.Attachment0.Position, c.Attachment1.Position = offset, offset
                c.Parent = workspace
            end
            return spring,b
        end
        local c,b = suspension(4,50,80)
        local weak,p = suspension(4,10,1)
        local stiff,q = suspension(8,5000,100)
        for i = 1,160 do
            waitSteps(1)
            assert(b.AssemblyLinearVelocity.Magnitude < 15 and math.abs(c.CurrentLength - 5) <= 1.01)
            assert(p.AssemblyLinearVelocity.Magnitude < 6.5 and q.AssemblyLinearVelocity.Magnitude < 205)
        end
        near(c.CurrentLength, 5, 0.25)
        near(weak.CurrentLength, 5, 0.06)
        near(stiff.CurrentLength, 5, 0.03)
    "#);
}

#[test]
fn constraint_properties_keep_their_measured_nonfinite_bounds() {
    check(r#"
        local c = pair("Rope",Vector3.xAxis*5,{Length=5,WinchEnabled=true,WinchSpeed=math.huge,WinchTarget=math.huge})
        waitSteps(2)
        assert(c.Length == c.Length and c.CurrentDistance == c.CurrentDistance)
        c.WinchSpeed, c.WinchForce, c.WinchTarget, c.Length = 0/0, 0/0, 0/0, 0/0
        assert(c.WinchSpeed == 0 and c.WinchForce == 0 and c.WinchTarget == 0 and c.Length == 0)
        c.Restitution = 0/0
        assert(c.Restitution ~= c.Restitution)
        local spring = Instance.new("SpringConstraint")
        spring.Stiffness, spring.FreeLength, spring.MaxLength = 0/0, 0/0, 0/0
        assert(spring.Stiffness == 0)
        near(spring.FreeLength, 0.1, 0.00001)
        near(spring.MaxLength, 0.1, 0.00001)
    "#);
}


#[test]
fn winch_updates_length_honours_force_and_keeps_slack() {
    check(r#"
        workspace.Gravity = 10
        local function cable(d, length, goal, force)
            return pair("Rope", -Vector3.yAxis*d, {Length=length, WinchEnabled=true, WinchTarget=goal, WinchForce=force, WinchSpeed=2})
        end
        local a,b = cable(5,5,3,10000)
        local low,p = cable(5,5,3,1)
        local zero,z = cable(5,5,3,0)
        local more,q = cable(5,5,7,10000)
        local slack,t = cable(5,7,3,10000)
        local changes = 0
        a:GetPropertyChangedSignal("Length"):Connect(function() changes += 1 end)
        waitSteps(12)
        assert(a.Active and changes > 0)
        assert(a.Length < 5 and a.CurrentDistance < 4.8 and b.AssemblyLinearVelocity.Y > 0)
        near(p.AssemblyLinearVelocity.Y, -1.8, 0.12)
        near(z.AssemblyLinearVelocity.Y, -2, 0.16)
        near(t.AssemblyLinearVelocity.Y, -2, 0.16)
        assert(zero.Length < 5 and more.Length > 5)
        waitSteps(105)
        near(a.Length, 3, 0.01)
        near(a.CurrentDistance, 3, 0.12)
        near(more.CurrentDistance, 7, 0.12)
        assert(low.CurrentDistance > 12 and zero.CurrentDistance > low.CurrentDistance)
        a.WinchTarget = 9
        waitSteps(5)
        a.WinchEnabled = false
        local held = a.Length
        assert(held > 3 and a:Clone().Length == held)
        waitSteps(18)
        assert(a.Length == held)
        near(a.CurrentDistance, held, 0.065)
    "#);
}
